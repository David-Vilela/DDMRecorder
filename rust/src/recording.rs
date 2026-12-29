//! A recording in progress: what the keyboard and mouse hooks saw, turned into steps at the end.

use std::collections::HashSet;
use std::time::Instant;

use crate::macros::{Button, Kind, Step};

pub const WM_MOUSEMOVE: u32 = 0x0200;
pub const WM_MOUSEWHEEL: u32 = 0x020A;
pub const WM_MOUSEHWHEEL: u32 = 0x020E;

/// Mouse button message -> (button, pressed). X buttons are told apart by mouseData.
fn button_msg(msg: u32, mouse_data: u32) -> Option<(Button, bool)> {
    let x = if (mouse_data >> 16) & 0xFFFF == 1 { Button::X1 } else { Button::X2 };
    Some(match msg {
        0x0201 => (Button::Left, true),
        0x0202 => (Button::Left, false),
        0x0204 => (Button::Right, true),
        0x0205 => (Button::Right, false),
        0x0207 => (Button::Middle, true),
        0x0208 => (Button::Middle, false),
        0x020B => (x, true),
        0x020C => (x, false),
        _ => return None,
    })
}

pub struct Recording {
    t0: Instant,
    /// (seconds since t0, step) in the order they happened.
    events: Vec<(f64, Kind)>,
    down_keys: Vec<u16>,
    down_buttons: HashSet<Button>,
    clicks_only: bool,
    min_move: f64,
    start_pos: (i32, i32),
    start_cam: bool,
    /// True when Raw Input is on (relative mouse movement is recorded).
    pub raw_ok: bool,
    pending: (i32, i32),
    /// Is the cursor hidden (3D camera)? Swappable in the tests.
    pub cam_fn: fn() -> bool,
    /// Modifiers of the hotkey that ended the recording (e.g. the Ctrl of Ctrl+E): their press goes.
    pub strip_mod_vks: Vec<u16>,
}

impl Recording {
    pub fn new(clicks_only: bool, min_move_ms: i64) -> Recording {
        Recording {
            t0: Instant::now(),
            events: Vec::new(),
            down_keys: Vec::new(),
            down_buttons: HashSet::new(),
            clicks_only,
            min_move: min_move_ms.max(0) as f64 / 1000.0,
            start_pos: crate::win::cursor_pos(),
            start_cam: crate::win::cursor_hidden(),
            raw_ok: false,
            pending: (0, 0),
            cam_fn: crate::win::cursor_hidden,
            strip_mod_vks: Vec::new(),
        }
    }

    fn now(&self) -> f64 {
        self.t0.elapsed().as_secs_f64()
    }

    /// Raw mouse movement (Raw Input). Added to the last recorded move: the Windows hook reports
    /// the move before Raw Input does.
    pub fn add_raw(&mut self, dx: i32, dy: i32) {
        if self.clicks_only || (dx == 0 && dy == 0) {
            return;
        }
        if let Some((_, Kind::Move { rel: Some((ldx, ldy)), .. })) = self.events.last_mut() {
            *ldx += dx;
            *ldy += dy;
        } else {
            self.pending.0 += dx;
            self.pending.1 += dy;
        }
    }

    pub fn add_mouse(&mut self, msg: u32, x: i32, y: i32, mouse_data: u32) {
        let t = self.now();
        self.add_mouse_at(t, msg, x, y, mouse_data);
    }

    pub fn add_mouse_at(&mut self, t: f64, msg: u32, x: i32, y: i32, mouse_data: u32) {
        let cam = (self.cam_fn)();
        if msg == WM_MOUSEMOVE {
            if self.clicks_only {
                return;
            }
            if let Some((lt, Kind::Move { x: lx, y: ly, cam: lcam, .. })) = self.events.last_mut()
                && t - *lt < self.min_move && *lcam == cam {
                    (*lx, *ly) = (x, y);
                    return;
                }
            let rel = Some(std::mem::take(&mut self.pending));
            self.events.push((t, Kind::Move { x, y, rel, cam }));
        } else if let Some((button, down)) = button_msg(msg, mouse_data) {
            if down {
                self.down_buttons.insert(button);
            } else if !self.down_buttons.remove(&button) {
                return; // released a button pressed before the recording started
            }
            let k = if down { Kind::MouseDown { x, y, button, cam } } else { Kind::MouseUp { x, y, button, cam } };
            self.events.push((t, k));
        } else if msg == WM_MOUSEWHEEL || msg == WM_MOUSEHWHEEL {
            let delta = i32::from(((mouse_data >> 16) & 0xFFFF) as u16 as i16);
            self.events.push((t, Kind::Wheel { x, y, delta, horizontal: msg == WM_MOUSEHWHEEL, cam }));
        }
    }

    pub fn add_key(&mut self, down: bool, vk: u16, scan: u32, ext: bool) {
        let t = self.now();
        self.add_key_at(t, down, vk, scan, ext);
    }

    pub fn add_key_at(&mut self, t: f64, down: bool, vk: u16, scan: u32, ext: bool) {
        if down {
            if !self.down_keys.contains(&vk) {
                self.down_keys.push(vk);
            }
        } else if let Some(i) = self.down_keys.iter().position(|&k| k == vk) {
            self.down_keys.remove(i);
        } else {
            return; // e.g. releasing the key of the hotkey that started the recording
        }
        let scan = (scan & 0xFFFF) as u16;
        self.events.push((t, if down { Kind::KeyDown { vk, scan, ext } } else { Kind::KeyUp { vk, scan, ext } }));
    }

    /// The events as steps, with the wait (ms) before each one.
    /// Events so far (for the status line while recording).
    pub fn event_count(&self) -> usize {
        self.events.len()
    }

    /// Time since the recording started.
    pub fn elapsed(&self) -> std::time::Duration {
        self.t0.elapsed()
    }

    pub fn finish(&self, strip_last_click: bool) -> Vec<Step> {
        let mut evs = self.events.clone();
        // a modifier still held that is part of the save/discard hotkey (the Ctrl of Ctrl+E): goes
        for vk in &self.down_keys {
            if self.strip_mod_vks.contains(vk)
                && let Some(i) = evs.iter().rposition(|(_, k)| matches!(k, Kind::KeyDown { vk: v, .. } if v == vk)) {
                    evs.remove(i);
                }
        }
        // stopped by the app's button: the click on that button goes
        if strip_last_click
            && let Some(i) = evs.iter().rposition(|(_, k)| matches!(k, Kind::MouseDown { button: Button::Left, .. })) {
                evs.truncate(i);
            }
        let mut steps = Vec::with_capacity(evs.len() + 1);
        if !self.clicks_only && !evs.is_empty() {
            let (x, y) = self.start_pos;
            steps.push(Step::new(0, Kind::Move { x, y, rel: self.raw_ok.then_some((0, 0)), cam: self.start_cam }));
        }
        let mut prev = 0.0;
        for (t, mut k) in evs {
            let wait = (((t - prev) * 1000.0).round_ties_even() as i64).max(0);
            prev = t;
            if let Kind::Move { rel, .. } = &mut k
                && !self.raw_ok {
                    *rel = None; // without Raw Input, playback works it out from the positions
                }
            steps.push(Step::new(wait, k));
        }
        steps
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(clicks_only: bool) -> Recording {
        let mut r = Recording::new(clicks_only, 10);
        r.start_pos = (5, 6);
        r.start_cam = false;
        r.cam_fn = || false;
        r
    }

    #[test]
    fn moves_merge_and_carry_raw_movement() {
        let mut r = rec(false);
        r.raw_ok = true;
        r.add_raw(3, 4); // before any move: waits for the next move
        r.add_mouse_at(0.100, WM_MOUSEMOVE, 10, 10, 0);
        r.add_mouse_at(0.105, WM_MOUSEMOVE, 11, 12, 0); // < 10 ms: same step
        r.add_raw(1, 1);
        r.add_mouse_at(0.200, 0x0201, 11, 12, 0);
        r.add_mouse_at(0.250, 0x0202, 11, 12, 0);
        r.add_mouse_at(0.300, 0x0202, 11, 12, 0); // released without press: ignored
        r.add_mouse_at(0.400, WM_MOUSEWHEEL, 1, 2, 0xFF88_0000);
        let s = r.finish(false);
        assert_eq!(s[0], Step::new(0, Kind::Move { x: 5, y: 6, rel: Some((0, 0)), cam: false }));
        assert_eq!(s[1], Step::new(100, Kind::Move { x: 11, y: 12, rel: Some((4, 5)), cam: false }));
        assert_eq!(s[2].wait, 100);
        assert_eq!(s.len(), 5);
        assert_eq!(s[4].kind, Kind::Wheel { x: 1, y: 2, delta: -120, horizontal: false, cam: false });
    }

    #[test]
    fn finish_strips_hotkey_modifier_and_last_click() {
        let mut r = rec(true);
        r.add_key_at(0.01, true, 0x41, 30, false);
        r.add_key_at(0.02, false, 0x41, 30, false);
        r.add_key_at(0.03, false, 0x42, 48, false); // release without press: ignored
        r.add_key_at(0.04, true, 0xA2, 29, false); // Ctrl of Ctrl+E, still held
        r.add_mouse_at(0.05, 0x0201, 0, 0, 0);
        r.strip_mod_vks = vec![0x11, 0xA2, 0xA3];
        let s = r.finish(true);
        let types: Vec<&str> = s.iter().map(|x| x.kind.type_key()).collect();
        assert_eq!(types, ["key_down", "key_up"]); // clicks only: no initial move
        assert_eq!(s[0].wait, 10);
    }

    #[test]
    fn x_buttons_by_mouse_data() {
        let mut r = rec(false);
        r.add_mouse_at(0.0, 0x020B, 0, 0, 1 << 16);
        r.add_mouse_at(0.0, 0x020B, 0, 0, 2 << 16);
        let s = r.finish(false);
        assert!(matches!(s[1].kind, Kind::MouseDown { button: Button::X1, .. }));
        assert!(matches!(s[2].kind, Kind::MouseDown { button: Button::X2, .. }));
        assert_eq!(s[1].kind.xy(), Some((0, 0)));
        assert!(matches!(s[0].kind, Kind::Move { rel: None, .. })); // no Raw Input
    }
}
