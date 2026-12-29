//! Global keyboard and mouse hooks (own thread with a message loop), Raw Input for 3D camera
//! movement, and the global hotkeys. Messages go to the window through [`Outbox`].

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
use windows_sys::Win32::UI::Input::{
    GetRawInputData, RAWINPUT, RAWINPUTDEVICE, RAWMOUSE, RAWINPUTHEADER, RID_INPUT, RIDEV_INPUTSINK, RIDEV_REMOVE, RIM_TYPEMOUSE,
    RegisterRawInputDevices,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, HWND_MESSAGE,
    KBDLLHOOKSTRUCT, MSG, MSLLHOOKSTRUCT, PostThreadMessageW, RegisterClassW, SetWindowsHookExW, UnhookWindowsHookEx,
    WH_KEYBOARD_LL, WH_MOUSE_LL, WM_INPUT, WM_KEYDOWN, WM_QUIT, WM_SYSKEYDOWN, WNDCLASSW,
};

use crate::hotkeys::{ALT_VKS, Action, CTRL_VKS, Hotkeys, Mods, SHIFT_VKS, VK_F1, VK_F12, WIN_VKS};
use crate::paths::log_error;
use crate::recording::Recording;

const LLKHF_EXTENDED: u32 = 0x01;
const LLKHF_INJECTED: u32 = 0x10;
const LLMHF_INJECTED: u32 = 0x01;
const MOUSE_MOVE_ABSOLUTE: u16 = 0x01;

/// What the background threads tell the window.
pub enum Msg {
    RecStarted,
    /// The Record hotkey with the app's window in front.
    RecordKey,
    RecSave(Box<Recording>),
    RecDiscard,
    StopPlay,
    PlaySlot(u8),
    Timer(Action),
    PickPixel,
    PickSave,
    PickCancel,
    PlayProgress(i64, i64),
    PlayError(String),
    PlayDone { stopped: bool, runs: i64 },
    /// Variables of the running macro (name in lower case -> text), in creation order.
    Vars(Vec<(String, String)>),
}

/// A channel to the window that also wakes it up.
#[derive(Clone)]
pub struct Outbox {
    tx: Sender<Msg>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

impl Outbox {
    pub fn new(tx: Sender<Msg>, wake: Arc<dyn Fn() + Send + Sync>) -> Outbox {
        Outbox { tx, wake }
    }

    pub fn send(&self, m: Msg) {
        if self.tx.send(m).is_ok() {
            (self.wake)();
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Idle,
    Recording,
    Playing,
}

pub struct State {
    pub mode: Mode,
    pub rec: Option<Box<Recording>>,
    pub play_stop: Option<Arc<AtomicBool>>,
    /// The record hotkey and F1–F12 work when stopped.
    pub hotkeys_enabled: bool,
    pub hotkeys: Hotkeys,
    /// Keys whose release must also be blocked.
    swallowed: HashSet<u16>,
    /// > 0 while a dialog window is open.
    pub paused: u32,
    /// "Compare image" window open: the record hotkey picks a pixel.
    pub pick_mode: bool,
    /// VKs of F1..F12 that have a macro.
    pub slots_assigned: HashSet<u16>,
    pub clicks_only: bool,
    pub min_move_ms: i64,
    /// Raw Input registered (camera movement in games).
    pub raw_ok: bool,
    pub app_in_front: fn() -> bool,
    out: Outbox,
}

pub struct InputHooks {
    state: Mutex<State>,
    tid: Mutex<u32>,
}

static HOOKS: OnceLock<Arc<InputHooks>> = OnceLock::new();

impl InputHooks {
    pub fn new(out: Outbox) -> InputHooks {
        InputHooks {
            state: Mutex::new(State {
                mode: Mode::Idle,
                rec: None,
                play_stop: None,
                hotkeys_enabled: true,
                hotkeys: Hotkeys::defaults(),
                swallowed: HashSet::new(),
                paused: 0,
                pick_mode: false,
                slots_assigned: HashSet::new(),
                clicks_only: false,
                min_move_ms: 10,
                raw_ok: false,
                app_in_front: crate::win::app_window_in_front,
                out,
            }),
            tid: Mutex::new(0),
        }
    }

    pub fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    // -- state changes (from any thread)
    pub fn try_begin_recording(&self, mut rec: Box<Recording>) -> bool {
        let mut s = self.lock();
        if s.mode != Mode::Idle {
            return false;
        }
        rec.raw_ok = s.raw_ok;
        s.rec = Some(rec);
        s.mode = Mode::Recording;
        true
    }

    pub fn end_recording(&self) -> Option<Box<Recording>> {
        let mut s = self.lock();
        if s.mode != Mode::Recording {
            return None;
        }
        s.mode = Mode::Idle;
        s.rec.take()
    }

    pub fn try_begin_playing(&self, stop: Arc<AtomicBool>) -> bool {
        let mut s = self.lock();
        if s.mode != Mode::Idle {
            return false;
        }
        s.play_stop = Some(stop);
        s.mode = Mode::Playing;
        true
    }

    pub fn end_playing(&self) {
        let mut s = self.lock();
        if s.mode == Mode::Playing {
            s.mode = Mode::Idle;
            s.play_stop = None;
        }
    }

    pub fn mode(&self) -> Mode {
        self.lock().mode
    }

    /// Starts the hook thread. Err = why it couldn't (the window shows it).
    pub fn start(self: &Arc<Self>) -> Result<(), String> {
        if HOOKS.set(Arc::clone(self)).is_err() {
            return Err("hooks already started".into());
        }
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let me = Arc::clone(self);
        std::thread::Builder::new()
            .name("hooks".into())
            .spawn(move || me.run(&ready_tx))
            .map_err(|e| e.to_string())?;
        match ready_rx.recv_timeout(std::time::Duration::from_secs(5)) {
            Ok(r) => r,
            Err(_) => Err("tempo esgotado".into()),
        }
    }

    pub fn stop(&self) {
        let tid = *self.tid.lock().unwrap_or_else(|e| e.into_inner());
        if tid != 0 {
            // SAFETY: posting WM_QUIT to our own hook thread.
            unsafe { PostThreadMessageW(tid, WM_QUIT, 0, 0) };
        }
    }

    fn run(&self, ready: &Sender<Result<(), String>>) {
        // SAFETY: plain Win32 calls; the procs are 'static extern fns.
        unsafe {
            *self.tid.lock().unwrap_or_else(|e| e.into_inner()) = GetCurrentThreadId();
            let hmod = GetModuleHandleW(std::ptr::null());
            let hk = SetWindowsHookExW(WH_KEYBOARD_LL, Some(kb_proc), hmod, 0);
            let hm = SetWindowsHookExW(WH_MOUSE_LL, Some(ms_proc), hmod, 0);
            if hk.is_null() || hm.is_null() {
                let err = std::io::Error::last_os_error();
                for h in [hk, hm] {
                    if !h.is_null() {
                        UnhookWindowsHookEx(h);
                    }
                }
                let _ = ready.send(Err(format!("SetWindowsHookEx falhou ({err})")));
                return;
            }
            let hwnd = self.setup_raw_input(hmod);
            let _ = ready.send(Ok(()));
            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                if !msg.hwnd.is_null() {
                    DispatchMessageW(&msg);
                }
            }
            UnhookWindowsHookEx(hk);
            UnhookWindowsHookEx(hm);
            if !hwnd.is_null() {
                DestroyWindow(hwnd);
            }
        }
    }

    /// Invisible window that gets the raw mouse movement even in the background.
    unsafe fn setup_raw_input(&self, hmod: *mut core::ffi::c_void) -> HWND {
        let class = crate::win::wide("GravadorMacrosRawInput");
        let empty = crate::win::wide("");
        // SAFETY (whole block): the class name outlives the calls; wnd_proc is a 'static extern fn.
        unsafe {
            let mut wc: WNDCLASSW = std::mem::zeroed();
            wc.lpfnWndProc = Some(wnd_proc);
            wc.hInstance = hmod;
            wc.lpszClassName = class.as_ptr();
            RegisterClassW(&wc);
            let hwnd = CreateWindowExW(0, class.as_ptr(), empty.as_ptr(), 0, 0, 0, 0, 0, HWND_MESSAGE, std::ptr::null_mut(), hmod, std::ptr::null());
            if hwnd.is_null() {
                return hwnd;
            }
            // winit registers the keyboard for raw input. While a window of a program that did that is in
            // front, Windows doesn't call the program's own keyboard hook: no hotkey worked with the app
            // in front. egui doesn't use raw keys (it reads WM_KEYDOWN), so the registration goes away.
            let kbd = RAWINPUTDEVICE { usUsagePage: 0x01, usUsage: 0x06, dwFlags: RIDEV_REMOVE, hwndTarget: std::ptr::null_mut() };
            if RegisterRawInputDevices(&kbd, 1, size_of::<RAWINPUTDEVICE>() as u32) == 0 {
                log_error("raw input", "keyboard registration not removed");
            }
            // generic desktop page, mouse (takes the place of winit's)
            let rid = RAWINPUTDEVICE { usUsagePage: 0x01, usUsage: 0x02, dwFlags: RIDEV_INPUTSINK, hwndTarget: hwnd };
            let ok = RegisterRawInputDevices(&rid, 1, size_of::<RAWINPUTDEVICE>() as u32) != 0;
            self.lock().raw_ok = ok;
            hwnd
        }
    }

    /// True = block the key (it doesn't reach other programs).
    pub fn handle_key(&self, down: bool, vk: u16, scan: u32, flags: u32, mods: Mods) -> bool {
        if flags & LLKHF_INJECTED != 0 && !accept_injected() {
            return false; // keys sent by our own playback
        }
        let ext = flags & LLKHF_EXTENDED != 0;
        let mut s = self.lock();
        let s = &mut *s;
        let timer_key = |s: &mut State| -> bool {
            // timers (stopped or playing; not while recording: the key goes into the macro)
            for a in [Action::Timer, Action::TimerProg] {
                if s.hotkeys.get(a).matches(vk, ext, mods, false) {
                    if down {
                        s.swallowed.insert(vk);
                        s.out.send(Msg::Timer(a));
                    }
                    return true;
                }
            }
            false
        };

        if s.mode == Mode::Playing {
            if !down && s.swallowed.remove(&vk) {
                return true;
            }
            if s.hotkeys.get(Action::Stop).matches(vk, ext, mods, true) {
                if down
                    && let Some(stop) = &s.play_stop {
                        s.swallowed.insert(vk); // its release doesn't reach the program either
                        stop.store(true, Ordering::SeqCst);
                        s.out.send(Msg::StopPlay);
                    }
                return true;
            }
            if (VK_F1..=VK_F12).contains(&vk) && s.slots_assigned.contains(&vk) && !mods.any() {
                return true; // avoids starting it again by accident
            }
            return timer_key(s);
        }

        // release of a key whose press was blocked (the E of the Ctrl+E that saved): blocked too
        if !down && s.swallowed.remove(&vk) {
            return true;
        }

        if s.mode == Mode::Recording {
            for a in [Action::Save, Action::Discard, Action::Record] {
                let hk = s.hotkeys.get(a);
                if hk.matches(vk, ext, mods, false) {
                    if down {
                        s.swallowed.insert(vk);
                        if a != Action::Record {
                            s.mode = Mode::Idle;
                            if let Some(mut rec) = s.rec.take() {
                                let m = hk.mods;
                                for (on, vks) in [(m.ctrl, &CTRL_VKS[..]), (m.shift, &SHIFT_VKS[..]), (m.alt, &ALT_VKS[..]), (m.win, &WIN_VKS[..])] {
                                    if on {
                                        rec.strip_mod_vks.extend_from_slice(vks);
                                    }
                                }
                                s.out.send(if a == Action::Save { Msg::RecSave(rec) } else { Msg::RecDiscard });
                            }
                        }
                    }
                    return true;
                }
            }
            if let Some(rec) = &mut s.rec {
                rec.add_key(down, vk, scan, ext);
            }
            return false;
        }

        // stopped
        if s.pick_mode {
            // "Compare image": Record = pick pixel, Save = save and close, Discard = cancel
            for (a, msg) in [(Action::Record, Msg::PickPixel), (Action::Save, Msg::PickSave), (Action::Discard, Msg::PickCancel)] {
                if s.hotkeys.get(a).matches(vk, ext, mods, false) {
                    if down {
                        s.swallowed.insert(vk);
                        s.out.send(msg);
                    }
                    return true;
                }
            }
        }
        if s.paused > 0 {
            return false;
        }
        let record = s.hotkeys.get(Action::Record).matches(vk, ext, mods, false);
        if record && (s.app_in_front)() {
            // in the app's window the key goes on (it may be typed in a field) and the window decides;
            // works also with the global hotkeys off
            if down {
                s.out.send(Msg::RecordKey);
            }
            return false;
        }
        if !s.hotkeys_enabled {
            return false;
        }
        if timer_key(s) {
            return true;
        }
        if record {
            if down {
                s.swallowed.insert(vk);
                let mut rec = Box::new(Recording::new(s.clicks_only, s.min_move_ms));
                rec.raw_ok = s.raw_ok;
                s.rec = Some(rec);
                s.mode = Mode::Recording;
                s.out.send(Msg::RecStarted);
            }
            return true;
        }
        if (VK_F1..=VK_F12).contains(&vk) && s.slots_assigned.contains(&vk) && !mods.any() {
            if down {
                s.out.send(Msg::PlaySlot((vk - VK_F1 + 1) as u8));
            }
            return true;
        }
        false
    }

    fn handle_mouse(&self, msg: u32, ms: &MSLLHOOKSTRUCT) {
        let mut s = self.lock();
        if s.mode == Mode::Recording && ms.flags & LLMHF_INJECTED == 0
            && let Some(rec) = &mut s.rec {
                rec.add_mouse(msg, ms.pt.x, ms.pt.y, ms.mouseData);
            }
    }

    fn handle_raw(&self, l_param: LPARAM) {
        let mut buf = [0u8; 256];
        let mut size = buf.len() as u32;
        // SAFETY: buf has `size` bytes; the header size is the real one.
        let n = unsafe { GetRawInputData(l_param as _, RID_INPUT, buf.as_mut_ptr().cast(), &mut size, size_of::<RAWINPUTHEADER>() as u32) };
        if n == u32::MAX || (n as usize) < size_of::<RAWINPUTHEADER>() + size_of::<RAWMOUSE>() {
            return;
        }
        // SAFETY: GetRawInputData filled a RAWINPUT; read unaligned from the byte buffer.
        let ri: RAWINPUT = unsafe { std::ptr::read_unaligned(buf.as_ptr().cast()) };
        if ri.header.dwType != RIM_TYPEMOUSE || ri.header.hDevice.is_null() {
            return; // empty hDevice = movement simulated by a program
        }
        // SAFETY: dwType says the union holds a mouse.
        let m = unsafe { ri.data.mouse };
        if m.usFlags & MOUSE_MOVE_ABSOLUTE != 0 {
            return; // tablet / remote desktop: no relative movement
        }
        let mut s = self.lock();
        if s.mode == Mode::Recording
            && let Some(rec) = &mut s.rec {
                rec.add_raw(m.lLastX, m.lLastY);
            }
    }
}

/// Automatic tests press simulated keys. Debug builds only: the released exe always ignores them.
fn accept_injected() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    cfg!(debug_assertions) && *ON.get_or_init(|| std::env::var_os("DDMR_TEST_INJECTED").is_some())
}

pub fn current_mods() -> Mods {
    // SAFETY: no preconditions.
    let g = |vk: i32| unsafe { GetAsyncKeyState(vk) } as u16 & 0x8000 != 0;
    Mods { ctrl: g(0x11), shift: g(0x10), alt: g(0x12), win: g(0x5B) || g(0x5C) }
}

unsafe extern "system" fn kb_proc(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if code == 0
        && let Some(h) = HOOKS.get() {
            // SAFETY: for WH_KEYBOARD_LL, lParam points to a KBDLLHOOKSTRUCT.
            let kb = unsafe { &*(l as *const KBDLLHOOKSTRUCT) };
            let down = w as u32 == WM_KEYDOWN || w as u32 == WM_SYSKEYDOWN;
            let block = std::panic::catch_unwind(|| h.handle_key(down, kb.vkCode as u16, kb.scanCode, kb.flags, current_mods()));
            match block {
                Ok(true) => return 1,
                Ok(false) => {}
                Err(_) => log_error("gancho de teclado", "panic"),
            }
        }
    // SAFETY: passing the hook data on unchanged.
    unsafe { CallNextHookEx(std::ptr::null_mut(), code, w, l) }
}

unsafe extern "system" fn ms_proc(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if code == 0
        && let Some(h) = HOOKS.get() {
            // SAFETY: for WH_MOUSE_LL, lParam points to a MSLLHOOKSTRUCT.
            let ms = unsafe { &*(l as *const MSLLHOOKSTRUCT) };
            if std::panic::catch_unwind(|| h.handle_mouse(w as u32, ms)).is_err() {
                log_error("gancho de mouse", "panic");
            }
        }
    // SAFETY: passing the hook data on unchanged.
    unsafe { CallNextHookEx(std::ptr::null_mut(), code, w, l) }
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if msg == WM_INPUT
        && let Some(h) = HOOKS.get()
            && std::panic::catch_unwind(|| h.handle_raw(l)).is_err() {
                log_error("Raw Input", "panic");
            }
    // SAFETY: default handling of our own window's messages.
    unsafe { DefWindowProcW(hwnd, msg, w, l) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::{Receiver, channel};

    fn hooks() -> (InputHooks, Receiver<Msg>) {
        let (tx, rx) = channel();
        let h = InputHooks::new(Outbox::new(tx, Arc::new(|| {})));
        h.lock().app_in_front = || false;
        (h, rx)
    }

    const CTRL: Mods = Mods { ctrl: true, shift: false, alt: false, win: false };
    const NONE: Mods = Mods { ctrl: false, shift: false, alt: false, win: false };

    #[test]
    fn record_save_and_swallow_release() {
        let (h, rx) = hooks();
        assert!(h.handle_key(true, 0x52, 19, 0, CTRL)); // Ctrl+R
        assert!(matches!(rx.try_recv(), Ok(Msg::RecStarted)));
        assert_eq!(h.mode(), Mode::Recording);
        assert!(h.handle_key(false, 0x52, 19, 0, CTRL)); // its release is blocked too
        assert!(!h.handle_key(true, 0x41, 30, 0, NONE)); // recorded, not blocked
        assert!(h.handle_key(true, 0x45, 18, 0, CTRL)); // Ctrl+E saves
        let Ok(Msg::RecSave(rec)) = rx.try_recv() else { panic!("no save") };
        assert!(rec.strip_mod_vks.contains(&0xA2));
        assert_eq!(h.mode(), Mode::Idle);
        assert!(h.handle_key(false, 0x45, 18, 0, CTRL));
    }

    #[test]
    fn playing_stop_slots_and_injected() {
        let (h, rx) = hooks();
        h.lock().slots_assigned.insert(VK_F1);
        assert!(h.handle_key(true, VK_F1, 59, 0, NONE));
        assert!(matches!(rx.try_recv(), Ok(Msg::PlaySlot(1))));
        let stop = Arc::new(AtomicBool::new(false));
        assert!(h.try_begin_playing(Arc::clone(&stop)));
        assert!(!h.handle_key(true, 0x41, 30, LLKHF_INJECTED, NONE));
        assert!(h.handle_key(true, VK_F1, 59, 0, NONE)); // blocked, no new play
        assert!(rx.try_recv().is_err());
        let ctrl_shift = Mods { shift: true, ..CTRL };
        assert!(h.handle_key(true, 0x4B, 37, 0, ctrl_shift)); // Ctrl+K with extra Shift stops
        assert!(stop.load(Ordering::SeqCst));
        assert!(matches!(rx.try_recv(), Ok(Msg::StopPlay)));
    }

    #[test]
    fn paused_and_app_in_front_let_keys_through() {
        let (h, rx) = hooks();
        h.lock().app_in_front = || true;
        assert!(!h.handle_key(true, 0x52, 19, 0, CTRL)); // goes on to the window, which is told about it
        assert!(matches!(rx.try_recv(), Ok(Msg::RecordKey)));
        h.lock().paused = 1;
        assert!(!h.handle_key(true, 0x52, 19, 0, CTRL)); // a dialog is open: nothing
        assert!(rx.try_recv().is_err());
        h.lock().slots_assigned.insert(VK_F1);
        assert!(!h.handle_key(true, VK_F1, 59, 0, NONE));
        let mut s = h.lock();
        s.paused = 0;
        s.pick_mode = true;
        drop(s);
        assert!(h.handle_key(true, 0x52, 19, 0, CTRL)); // pick pixel even with the app in front
    }
}
