//! Thin, safe wrappers over the Windows calls the program needs: cursor, SendInput, screen capture,
//! key names, DPI. Every `unsafe` block in the program that is not hooks or the Tesseract DLL is here.

use std::mem::size_of;
use std::ptr::null_mut;

use windows_sys::Win32::Foundation::{HWND, POINT};
use windows_sys::Win32::Graphics::Gdi::{
    BITMAPINFO, BITMAPINFOHEADER, BitBlt, CLR_INVALID, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC,
    DeleteObject, GetDC, GetDIBits, GetPixel, HDC, ReleaseDC, SRCCOPY, SelectObject,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyNameTextW, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP,
    MOUSEINPUT, MapVirtualKeyW, SendInput,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CURSOR_SHOWING, CURSORINFO, GetCursorInfo, GetCursorPos, GetForegroundWindow, GetSystemMetrics,
    GetWindowThreadProcessId, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
    SetCursorPos,
};

use crate::i18n::tr;
use crate::macros::Button;

/// The virtual screen (all monitors): x, y, width, height.
pub fn virtual_screen() -> (i32, i32, i32, i32) {
    // SAFETY: GetSystemMetrics has no preconditions.
    unsafe {
        (
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
        )
    }
}

pub fn cursor_pos() -> (i32, i32) {
    let mut pt = POINT { x: 0, y: 0 };
    // SAFETY: pt is a valid out-pointer.
    if unsafe { GetCursorPos(&mut pt) } != 0 { (pt.x, pt.y) } else { (0, 0) }
}

/// True when the active window belongs to this program.
pub fn app_window_in_front() -> bool {
    // SAFETY: plain queries; pid is a valid out-pointer.
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_null() {
            return false;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        pid == std::process::id()
    }
}

/// True when the cursor is hidden (a game with the camera following the mouse).
pub fn cursor_hidden() -> bool {
    let mut ci: CURSORINFO = unsafe { std::mem::zeroed() };
    ci.cbSize = size_of::<CURSORINFO>() as u32;
    // SAFETY: ci is sized and valid.
    if unsafe { GetCursorInfo(&mut ci) } == 0 {
        return false;
    }
    ci.flags & CURSOR_SHOWING == 0 || ci.hCursor.is_null()
}

pub fn map_vk_to_scan(vk: u16) -> u16 {
    // SAFETY: no preconditions (MAPVK_VK_TO_VSC = 0).
    (unsafe { MapVirtualKeyW(u32::from(vk), 0) } & 0xFFFF) as u16
}

/// Real input sent to Windows. A trait so the player can be tested without moving the mouse.
pub trait Output: Send {
    fn set_cursor(&mut self, x: i32, y: i32);
    fn move_rel(&mut self, dx: i32, dy: i32);
    fn button(&mut self, button: Button, up: bool);
    fn wheel(&mut self, delta: i32, horizontal: bool);
    fn key(&mut self, vk: u16, scan: u16, ext: bool, up: bool);
}

pub struct WinOutput;

fn send(inp: INPUT) {
    // SAFETY: one valid INPUT, with its real size.
    unsafe { SendInput(1, &inp, size_of::<INPUT>() as i32) };
}

fn mouse(dx: i32, dy: i32, data: u32, flags: u32) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 { mi: MOUSEINPUT { dx, dy, mouseData: data, dwFlags: flags, time: 0, dwExtraInfo: 0 } },
    }
}

impl Output for WinOutput {
    fn set_cursor(&mut self, x: i32, y: i32) {
        // SAFETY: no preconditions.
        unsafe { SetCursorPos(x, y) };
    }

    /// Relative move: reaches the game as if the mouse had moved.
    fn move_rel(&mut self, dx: i32, dy: i32) {
        send(mouse(dx, dy, 0, 0x0001)); // MOUSEEVENTF_MOVE
    }

    fn button(&mut self, button: Button, up: bool) {
        let (down_f, up_f) = button.send_flags();
        let data = match button {
            Button::X1 => 1,
            Button::X2 => 2,
            _ => 0,
        };
        send(mouse(0, 0, data, if up { up_f } else { down_f }));
    }

    fn wheel(&mut self, delta: i32, horizontal: bool) {
        send(mouse(0, 0, delta as u32, if horizontal { 0x01000 } else { 0x0800 }));
    }

    fn key(&mut self, vk: u16, scan: u16, ext: bool, up: bool) {
        let scan = if scan == 0 { map_vk_to_scan(vk) } else { scan };
        let flags = if ext { KEYEVENTF_EXTENDEDKEY } else { 0 } | if up { KEYEVENTF_KEYUP } else { 0 };
        send(INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: vk, wScan: scan, dwFlags: flags, time: 0, dwExtraInfo: 0 } },
        });
    }
}

/// A BGRA image, rows top to bottom.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Bgra {
    pub w: usize,
    pub h: usize,
    pub px: Vec<u8>,
}

impl Bgra {
    pub fn rgb_at(&self, x: usize, y: usize) -> (u8, u8, u8) {
        let o = (y * self.w + x) * 4;
        (self.px[o + 2], self.px[o + 1], self.px[o])
    }

    pub fn crop(&self, x: usize, y: usize, w: usize, h: usize) -> Bgra {
        let mut px = Vec::with_capacity(w * h * 4);
        for row in y..y + h {
            let o = (row * self.w + x) * 4;
            px.extend_from_slice(&self.px[o..o + w * 4]);
        }
        Bgra { w, h, px }
    }
}

const MAX_GRAB_PIXELS: i64 = 4_000_000; // largest area copied at once (~16 MB)
const MAX_SHOT_PIXELS: i64 = 40_000_000; // whole-screen print: up to ~160 MB (several 4K monitors)

struct ScreenDc(HDC);

impl ScreenDc {
    fn get() -> Option<Self> {
        // SAFETY: GetDC(null) returns the screen DC or null.
        let dc = unsafe { GetDC(null_mut() as HWND) };
        (!dc.is_null()).then_some(ScreenDc(dc))
    }
}

impl Drop for ScreenDc {
    fn drop(&mut self) {
        // SAFETY: the DC came from GetDC(null).
        unsafe { ReleaseDC(null_mut() as HWND, self.0) };
    }
}

/// Copies a screen rectangle in one go (BGRA, top to bottom). None if it fails.
fn grab_box(hdc: HDC, x0: i32, y0: i32, w: i32, h: i32) -> Option<Bgra> {
    // SAFETY: every handle is checked, selected back and deleted; the buffer is w*h*4 bytes and the
    // header asks for 32-bit top-down rows, which is exactly that size.
    unsafe {
        let mdc = CreateCompatibleDC(hdc);
        let bmp = CreateCompatibleBitmap(hdc, w, h);
        let mut result = None;
        if !mdc.is_null() && !bmp.is_null() {
            let old = SelectObject(mdc, bmp);
            let ok = BitBlt(mdc, 0, 0, w, h, hdc, x0, y0, SRCCOPY);
            SelectObject(mdc, old);
            if ok != 0 {
                let mut bi: BITMAPINFO = std::mem::zeroed();
                bi.bmiHeader = BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h,
                    biPlanes: 1,
                    biBitCount: 32,
                    ..std::mem::zeroed()
                };
                let mut buf = vec![0u8; w as usize * h as usize * 4];
                if GetDIBits(mdc, bmp, 0, h as u32, buf.as_mut_ptr().cast(), &mut bi, 0) == h {
                    result = Some(Bgra { w: w as usize, h: h as usize, px: buf });
                }
            }
        }
        if !bmp.is_null() {
            DeleteObject(bmp);
        }
        if !mdc.is_null() {
            DeleteDC(mdc);
        }
        result
    }
}

/// Screen colours at the points; None where it couldn't read. Reads the screen ONCE (the rectangle
/// that holds every point): reading pixel by pixel costs ~17 ms each, much more with a game running.
pub fn screen_colors(points: &[(i32, i32)]) -> Vec<Option<(u8, u8, u8)>> {
    if points.is_empty() {
        return Vec::new();
    }
    let (vx, vy, vw, vh) = virtual_screen();
    let inside = |&(x, y): &(i32, i32)| vx <= x && x < vx + vw && vy <= y && y < vy + vh;
    let Some(dc) = ScreenDc::get() else { return vec![None; points.len()] };
    let ok: Vec<(i32, i32)> = points.iter().copied().filter(inside).collect();
    if ok.is_empty() {
        return vec![None; points.len()];
    }
    let x0 = ok.iter().map(|p| p.0).min().unwrap_or(0);
    let y0 = ok.iter().map(|p| p.1).min().unwrap_or(0);
    let x1 = ok.iter().map(|p| p.0).max().unwrap_or(0);
    let y1 = ok.iter().map(|p| p.1).max().unwrap_or(0);
    let (w, h) = (x1 - x0 + 1, y1 - y0 + 1);
    let shot = if i64::from(w) * i64::from(h) <= MAX_GRAB_PIXELS { grab_box(dc.0, x0, y0, w, h) } else { None };
    points
        .iter()
        .map(|p| {
            if !inside(p) {
                return None;
            }
            match &shot {
                Some(img) => Some(img.rgb_at((p.0 - x0) as usize, (p.1 - y0) as usize)),
                None => {
                    // points far apart: one pixel at a time
                    // SAFETY: the DC is valid for this call.
                    let c = unsafe { GetPixel(dc.0, p.0, p.1) };
                    (c != CLR_INVALID).then_some(((c & 0xFF) as u8, ((c >> 8) & 0xFF) as u8, ((c >> 16) & 0xFF) as u8))
                }
            }
        })
        .collect()
}

/// A print of the whole screen (all monitors): (x0, y0, image) or None.
pub fn screen_capture() -> Option<(i32, i32, Bgra)> {
    let (vx, vy, vw, vh) = virtual_screen();
    if vw <= 0 || vh <= 0 || i64::from(vw) * i64::from(vh) > MAX_SHOT_PIXELS {
        return None;
    }
    let dc = ScreenDc::get()?;
    grab_box(dc.0, vx, vy, vw, vh).map(|img| (vx, vy, img))
}

/// A region of the screen, or None when it is empty or too big.
pub fn grab_region(x: i32, y: i32, w: i32, h: i32) -> Option<Bgra> {
    if w <= 0 || h <= 0 || i64::from(w) * i64::from(h) > MAX_GRAB_PIXELS {
        return None;
    }
    let dc = ScreenDc::get()?;
    grab_box(dc.0, x, y, w, h)
}

/// `{"x","y","w","h","dpi"}` of the screen, saved in each recording.
pub fn screen_info() -> serde_json::Map<String, serde_json::Value> {
    let (x, y, w, h) = virtual_screen();
    let mut m = serde_json::Map::new();
    m.insert("x".into(), x.into());
    m.insert("y".into(), y.into());
    m.insert("w".into(), w.into());
    m.insert("h".into(), h.into());
    // SAFETY: no preconditions (Windows 10 1607+).
    let dpi = unsafe { windows_sys::Win32::UI::HiDpi::GetDpiForSystem() };
    m.insert("dpi".into(), dpi.into());
    m
}

/// Coordinates in physical pixels, the same while recording and playing.
pub fn set_dpi_awareness() {
    use windows_sys::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext};
    // SAFETY: called once at startup, before any window.
    unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
}

/// Name shown for a key: our own list first, then letters/digits, then Windows' name.
pub fn key_name(vk: u16, scan: u16, ext: bool) -> String {
    if vk == 0x0D && ext {
        return tr("Enter (numérico)");
    }
    if let Some(n) = crate::hotkeys::fixed_key_name(vk) {
        return n;
    }
    if (0x30..=0x39).contains(&vk) || (0x41..=0x5A).contains(&vk) {
        return char::from(vk as u8).to_string();
    }
    let scan = if scan == 0 { map_vk_to_scan(vk) } else { scan };
    if scan != 0 {
        let mut buf = [0u16; 64];
        let lp = (i32::from(scan & 0xFF) << 16) | if ext { 1 << 24 } else { 0 };
        // SAFETY: buf holds 64 UTF-16 units, as passed.
        let n = unsafe { GetKeyNameTextW(lp, buf.as_mut_ptr(), 64) };
        if n > 0 {
            return String::from_utf16_lossy(&buf[..n as usize]);
        }
    }
    format!("VK 0x{vk:02X}")
}

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// The sound of an event (`sounds\*.wav`), without freezing the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sound {
    Start,
    Save,
    Discard,
    Done,
    Stop,
}

pub fn beep(kind: Sound, enabled: bool) {
    if !enabled {
        return;
    }
    let name = match kind {
        Sound::Start => "Record.wav",
        Sound::Save => "Save.wav",
        Sound::Discard => "Trash.wav",
        Sound::Done => "Done.wav",
        Sound::Stop => "Stop.wav",
    };
    let path = crate::paths::base_dir().join("sounds").join(name);
    if !path.is_file() {
        return;
    }
    let w = wide(&path.to_string_lossy());
    // SND_FILENAME | SND_ASYNC | SND_NODEFAULT. SAFETY: w is NUL-terminated and alive for the call
    // (with SND_ASYNC the system copies the name).
    unsafe { windows_sys::Win32::Media::Audio::PlaySoundW(w.as_ptr(), std::ptr::null_mut(), 0x0002_0000 | 0x0001 | 0x0002) };
}
