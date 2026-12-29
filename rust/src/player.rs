//! Playback of a macro in its own thread: steps with their waits, blocks (If/While/Repeat/When,
//! Else), "Go to" and variables. Whatever the macro left pressed is released at the end.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::ddocr::{Ocr, Profiles, Region};
use crate::hooks::{Msg, Outbox};
use crate::i18n::trf;
use crate::macros::{Button, Cond, Kind, Macro, MouseMode, ReadMode, Senses, Step, block_pairs, else_map, eval_cond, uses_ocr, var_key};
use crate::paths::log_error;
use crate::text::{format_number, pick_text, to_number};
use crate::win::{Bgra, Output};

/// What playback reads from the screen. A trait so the tests don't need a screen.
pub trait Screen: Send + Sync {
    fn colors(&self, points: &[(i32, i32)]) -> Vec<Option<(u8, u8, u8)>>;
    fn read_text(&self, r: &Region, profile: Option<&str>, digits: bool) -> Option<String>;
    fn grab(&self, r: &Region) -> Option<Bgra>;
}

pub struct RealScreen {
    pub ocr: Arc<Ocr>,
    pub profiles: Arc<Profiles>,
}

impl Screen for RealScreen {
    fn colors(&self, points: &[(i32, i32)]) -> Vec<Option<(u8, u8, u8)>> {
        crate::win::screen_colors(points)
    }

    fn read_text(&self, r: &Region, profile: Option<&str>, digits: bool) -> Option<String> {
        let prof = profile.and_then(|p| self.profiles.load(p));
        self.ocr.read_region(r, prof.as_deref(), digits)
    }

    fn grab(&self, r: &Region) -> Option<Bgra> {
        crate::win::grab_region(r.x, r.y, r.w, r.h)
    }
}

/// Variables of a run: lower-case name -> text, in creation order.
#[derive(Debug, Default, Clone)]
pub struct Vars(pub Vec<(String, String)>);

impl Vars {
    pub fn get(&self, key: &str) -> &str {
        self.0.iter().find(|(k, _)| k == key).map_or("", |(_, v)| v)
    }

    pub fn set(&mut self, key: String, value: String) {
        match self.0.iter_mut().find(|(k, _)| *k == key) {
            Some(e) => e.1 = value,
            None => self.0.push((key, value)),
        }
    }
}

struct Look<'a> {
    screen: &'a dyn Screen,
    vars: &'a Vars,
}

impl Senses for Look<'_> {
    fn colors(&self, points: &[(i32, i32)]) -> Vec<Option<(u8, u8, u8)>> {
        self.screen.colors(points)
    }
    fn read_text(&self, region: &Region, profile: Option<&str>) -> Option<String> {
        self.screen.read_text(region, profile, false)
    }
    fn var(&self, key: &str) -> String {
        self.vars.get(key).to_string()
    }
}

pub struct Player {
    steps: Vec<Step>,
    repeat: i64,
    repeat_wait: Duration,
    start_wait: Duration,
    mouse_mode: MouseMode,
    out: Box<dyn Output>,
    screen: Arc<dyn Screen>,
    msgs: Option<Outbox>,
    pub stop: Arc<AtomicBool>,
    last_xy: Option<(i32, i32)>,
    held_keys: Vec<(u16, u16, bool)>,
    held_buttons: Vec<Button>,
    runs_done: i64,
    pairs: Vec<Option<usize>>,
    elses: HashMap<usize, usize>,
    else_end: HashMap<usize, usize>,
    pub vars: Vars,
    last_jump: Instant,
}

impl Player {
    pub fn new(m: &Macro, extra_start_ms: i64, out: Box<dyn Output>, screen: Arc<dyn Screen>, msgs: Option<Outbox>) -> Player {
        let steps = m.steps.clone();
        let (pairs, _) = block_pairs(&steps);
        let elses = else_map(&steps);
        let else_end = elses.iter().filter_map(|(i, e)| pairs[*i].map(|end| (*e, end))).collect();
        Player {
            repeat: m.repeat,
            repeat_wait: Duration::from_millis(m.repeat_wait_ms.max(0) as u64),
            start_wait: Duration::from_millis((m.start_wait_ms + extra_start_ms).max(0) as u64),
            mouse_mode: m.mouse_mode,
            out,
            screen,
            msgs,
            stop: Arc::new(AtomicBool::new(false)),
            last_xy: None,
            held_keys: Vec::new(),
            held_buttons: Vec::new(),
            runs_done: 0,
            pairs,
            elses,
            else_end,
            vars: Vars::default(),
            last_jump: Instant::now(),
            steps,
        }
    }

    pub fn uses_ocr(&self) -> bool {
        uses_ocr(&self.steps)
    }

    fn send(&self, m: Msg) {
        if let Some(o) = &self.msgs {
            o.send(m);
        }
    }

    fn stopped(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }

    fn wait_until(&self, deadline: Instant) -> bool {
        loop {
            if self.stopped() {
                return false;
            }
            let now = Instant::now();
            if now >= deadline {
                return true;
            }
            std::thread::sleep((deadline - now).min(Duration::from_millis(50)));
        }
    }

    /// The whole playback (start wait, repetitions). Sends progress, error and done messages.
    pub fn run(&mut self) {
        // SAFETY: plain call; undone below with timeEndPeriod.
        let period = unsafe { windows_sys::Win32::Media::timeBeginPeriod(1) } == 0;
        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.run_inner()));
        let err = match res {
            Ok(Ok(())) => None,
            Ok(Err(e)) => Some(e),
            Err(_) => Some("panic".to_string()),
        };
        if let Some(e) = err {
            log_error("reprodução", &e);
            self.send(Msg::PlayError(e));
        }
        self.release_all();
        if period {
            // SAFETY: matches the timeBeginPeriod above.
            unsafe { windows_sys::Win32::Media::timeEndPeriod(1) };
        }
        self.send(Msg::PlayDone { stopped: self.stopped(), runs: self.runs_done });
    }

    fn run_inner(&mut self) -> Result<(), String> {
        if self.steps.is_empty() {
            return Ok(());
        }
        self.vars = Vars::default(); // reset each playback (kept between repetitions)
        self.post_vars();
        if !self.wait_until(Instant::now() + self.start_wait) {
            return Ok(());
        }
        let mut n = 0;
        while self.repeat == 0 || n < self.repeat {
            n += 1;
            self.send(Msg::PlayProgress(n, self.repeat));
            if !self.run_once()? {
                return Ok(());
            }
            self.runs_done = n;
            if self.repeat != 0 && n >= self.repeat {
                break;
            }
            if !self.wait_until(Instant::now() + self.repeat_wait) {
                return Ok(());
            }
        }
        Ok(())
    }

    fn eval(&self, c: &Cond) -> bool {
        eval_cond(c, &Look { screen: &*self.screen, vars: &self.vars }).0
    }

    /// One run of the macro. Ok(false) = interrupted.
    pub fn run_once(&mut self) -> Result<bool, String> {
        let mut t = Instant::now();
        self.last_jump = t;
        let (mut pc, mut from_loop) = (0usize, false);
        let mut counters: HashMap<usize, i64> = HashMap::new();
        let len = self.steps.len();
        while pc < len {
            let st = self.steps[pc].clone();
            t += Duration::from_millis(st.wait.max(0) as u64);
            if !self.wait_until(t) {
                return Ok(false);
            }
            match &st.kind {
                k if k.is_block_start() => {
                    let end = self.pairs[pc].unwrap_or(len - 1);
                    let enter = match k {
                        Kind::When { cond, every, limit, .. } => {
                            let Some(e) = self.wait_cond(cond, *every, *limit) else { return Ok(false) };
                            t = t.max(Instant::now()); // the time waited counts: the rest goes on from here
                            e
                        }
                        Kind::If(_, c) | Kind::While(_, c) => {
                            let e = self.eval(c);
                            t = t.max(Instant::now()); // a slow read (OCR) doesn't "squeeze" the next steps
                            e
                        }
                        Kind::For(_, count) => {
                            if !from_loop {
                                counters.insert(pc, 0);
                            }
                            let cnt = counters.get(&pc).copied().unwrap_or(0);
                            let e = *count == 0 || cnt < *count;
                            counters.insert(pc, if e { cnt + 1 } else { 0 });
                            e
                        }
                        _ => true,
                    };
                    from_loop = false;
                    pc = if enter {
                        pc + 1
                    } else if let Some(e) = self.elses.get(&pc) {
                        e + 1 // false If with Else: runs what is after the Else
                    } else {
                        end + 1
                    };
                }
                Kind::End => {
                    let start = self.pairs[pc].unwrap_or(pc);
                    if matches!(self.steps[start].kind, Kind::While(..) | Kind::For(..)) {
                        pc = start; // back to the start to check again
                        from_loop = true;
                        t = self.loop_tick(t);
                    } else {
                        pc += 1;
                    }
                }
                Kind::Else => pc = self.else_end.get(&pc).copied().unwrap_or(pc) + 1,
                k if k.is_var() => {
                    self.exec_var(&st.kind);
                    if matches!(k, Kind::ReadVar(_)) {
                        t = t.max(Instant::now());
                    }
                    pc += 1;
                }
                Kind::Goto { target } => {
                    if !(1..=len as i64).contains(target) {
                        return Err(trf(
                            "o passo #{v0} manda ir para o #{v1}, que não existe (a macro tem {v2} passos).",
                            &[("v0", &(pc + 1).to_string()), ("v1", &target.to_string()), ("v2", &len.to_string())],
                        ));
                    }
                    pc = (*target - 1) as usize;
                    from_loop = false;
                    t = self.loop_tick(t);
                }
                _ => {
                    self.exec(&st.kind);
                    pc += 1;
                }
            }
        }
        Ok(true)
    }

    /// When block: checks every `every` ms until true (Some(true)) or `limit` passes (Some(false);
    /// the last check is at the limit). None = interrupted.
    fn wait_cond(&self, cond: &Cond, every: i64, limit: i64) -> Option<bool> {
        let (every, limit) = (Duration::from_millis(every.max(0) as u64), Duration::from_millis(limit.max(0) as u64));
        let t0 = Instant::now();
        let mut next = t0;
        loop {
            if self.stopped() {
                return None;
            }
            if self.eval(cond) {
                return Some(true);
            }
            let now = Instant::now();
            if now - t0 >= limit {
                return Some(false);
            }
            next = (next + every).max(now).min(t0 + limit); // slow read: checks again right away
            if !self.wait_until(next) {
                return None;
            }
        }
    }

    fn post_vars(&self) {
        self.send(Msg::Vars(self.vars.0.clone()));
    }

    fn exec_var(&mut self, k: &Kind) {
        match k {
            Kind::SetVar { name, value } => self.vars.set(var_key(name), value.clone()),
            Kind::AddVar { name, amount } => {
                let key = var_key(name);
                let cur = to_number(self.vars.get(&key), true).unwrap_or(0.0);
                self.vars.set(key, format_number(cur + amount));
            }
            Kind::ReadVar(r) => {
                let mut got = None;
                if r.region.w > 0 && r.region.h > 0 {
                    if r.mode.is_ocr() {
                        got = self.screen.read_text(&r.region, r.profile.as_deref(), r.mode == ReadMode::Digits);
                        if let Some(g) = &got
                            && (r.pick.is_some() || r.roman) {
                                got = pick_text(g, r.pick.as_deref().unwrap_or(""), r.roman);
                            }
                    } else if let Some(look) = r.look.as_ref().filter(|l| l.full.is_some()) {
                        got = self.screen.grab(&r.region).map(|g| crate::imaging::read_image_value(r.mode == ReadMode::Icons, &g, look));
                    }
                }
                let v = got.unwrap_or_default().split_whitespace().collect::<Vec<_>>().join(" ");
                self.vars.set(var_key(&r.name), v);
            }
            _ => return,
        }
        self.post_vars();
    }

    /// Each loop turn: at least 1 ms per turn (a loop without waits doesn't freeze the PC and Stop
    /// keeps working) and no "catching up" of a big delay.
    fn loop_tick(&mut self, mut t: Instant) -> Instant {
        let now = Instant::now();
        if t + Duration::from_millis(50) < now {
            t = now;
        }
        if t < self.last_jump + Duration::from_millis(1) {
            t = self.last_jump + Duration::from_millis(1);
        }
        self.last_jump = t;
        t
    }

    fn relative(&self, cam: bool) -> bool {
        match self.mouse_mode {
            MouseMode::Rel => true,
            MouseMode::Auto => cam,
            MouseMode::Abs => false,
        }
    }

    fn exec(&mut self, k: &Kind) {
        let rel = k.is_mouse() && self.relative(k.cam());
        match *k {
            Kind::Move { x, y, rel: d, .. } => {
                if rel {
                    let (dx, dy) = d.unwrap_or_else(|| {
                        // step without recorded movement
                        let (px, py) = self.last_xy.unwrap_or((x, y));
                        (x - px, y - py)
                    });
                    if dx != 0 || dy != 0 {
                        self.out.move_rel(dx, dy);
                    }
                } else {
                    self.out.set_cursor(x, y);
                }
                self.last_xy = Some((x, y));
            }
            Kind::MouseDown { x, y, button, .. } | Kind::MouseUp { x, y, button, .. } => {
                if !rel {
                    self.out.set_cursor(x, y); // with the camera, click wherever the crosshair is
                }
                let up = matches!(k, Kind::MouseUp { .. });
                self.out.button(button, up);
                self.held_buttons.retain(|b| *b != button);
                if !up {
                    self.held_buttons.push(button);
                }
            }
            Kind::Wheel { x, y, delta, horizontal, .. } => {
                if !rel {
                    self.out.set_cursor(x, y);
                }
                self.out.wheel(delta, horizontal);
            }
            Kind::KeyDown { vk, scan, ext } | Kind::KeyUp { vk, scan, ext } => {
                let up = matches!(k, Kind::KeyUp { .. });
                self.out.key(vk, scan, ext, up);
                self.held_keys.retain(|(v, _, _)| *v != vk);
                if !up {
                    self.held_keys.push((vk, scan, ext));
                }
            }
            _ => {}
        }
    }

    /// When it ends or stops, releases whatever the macro left pressed.
    fn release_all(&mut self) {
        for (vk, scan, ext) in std::mem::take(&mut self.held_keys) {
            self.out.key(vk, scan, ext, true);
        }
        for b in std::mem::take(&mut self.held_buttons) {
            self.out.button(b, true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::macros::Pixel;
    use std::sync::Mutex;

    #[derive(Clone, Default)]
    struct Log(Arc<Mutex<Vec<String>>>);

    impl Output for Log {
        fn set_cursor(&mut self, x: i32, y: i32) {
            self.0.lock().unwrap().push(format!("at {x},{y}"));
        }
        fn move_rel(&mut self, dx: i32, dy: i32) {
            self.0.lock().unwrap().push(format!("rel {dx},{dy}"));
        }
        fn button(&mut self, b: Button, up: bool) {
            self.0.lock().unwrap().push(format!("{} {}", b.key(), if up { "up" } else { "down" }));
        }
        fn wheel(&mut self, d: i32, _: bool) {
            self.0.lock().unwrap().push(format!("wheel {d}"));
        }
        fn key(&mut self, vk: u16, _: u16, _: bool, up: bool) {
            self.0.lock().unwrap().push(format!("key {vk} {}", if up { "up" } else { "down" }));
        }
    }

    struct Red;
    impl Screen for Red {
        fn colors(&self, p: &[(i32, i32)]) -> Vec<Option<(u8, u8, u8)>> {
            p.iter().map(|_| Some((255, 0, 0))).collect()
        }
        fn read_text(&self, _: &Region, _: Option<&str>, _: bool) -> Option<String> {
            Some("HP 30/100".into())
        }
        fn grab(&self, _: &Region) -> Option<Bgra> {
            None
        }
    }

    fn play(steps: Vec<Step>, mode: MouseMode) -> (Vec<String>, Vars, Result<bool, String>) {
        let mut m = Macro::new("t", steps, None);
        m.mouse_mode = mode;
        let log = Log::default();
        let mut p = Player::new(&m, 0, Box::new(log.clone()), Arc::new(Red), None);
        let r = p.run_once();
        p.release_all();
        let out = log.0.lock().unwrap().clone();
        (out, p.vars.clone(), r)
    }

    fn s(kind: Kind) -> Step {
        Step::new(0, kind)
    }

    #[test]
    fn repeat_block_and_release_at_end() {
        let steps = vec![
            s(Kind::For(Default::default(), 3)),
            s(Kind::AddVar { name: "N".into(), amount: 1.0 }),
            s(Kind::End),
            s(Kind::KeyDown { vk: 65, scan: 30, ext: false }),
        ];
        let (out, vars, r) = play(steps, MouseMode::Auto);
        assert_eq!(r, Ok(true));
        assert_eq!(vars.get("n"), "3");
        assert_eq!(out, ["key 65 down", "key 65 up"]);
    }

    #[test]
    fn if_else_by_pixel_and_var() {
        let red = Cond::Image { op: crate::macros::CondOp::And, tol: 0, pixels: vec![Pixel { x: 0, y: 0, color: "#FF0000".into() }] };
        let steps = vec![
            s(Kind::If(Default::default(), red)),
            s(Kind::SetVar { name: "a".into(), value: "yes".into() }),
            s(Kind::Else),
            s(Kind::SetVar { name: "a".into(), value: "no".into() }),
            s(Kind::End),
            s(Kind::If(Default::default(), Cond::Var { name: "a".into(), op: crate::macros::VarOp::Eq, value: "no".into() })),
            s(Kind::SetVar { name: "b".into(), value: "x".into() }),
            s(Kind::Else),
            s(Kind::SetVar { name: "b".into(), value: "y".into() }),
            s(Kind::End),
        ];
        let (_, vars, _) = play(steps, MouseMode::Auto);
        assert_eq!((vars.get("a"), vars.get("b")), ("yes", "y"));
    }

    #[test]
    fn camera_moves_are_relative_and_goto_checks_target() {
        let steps = vec![
            s(Kind::Move { x: 10, y: 10, rel: None, cam: false }),
            s(Kind::Move { x: 15, y: 12, rel: None, cam: true }),
            s(Kind::MouseDown { x: 1, y: 1, button: Button::Left, cam: true }),
        ];
        let (out, _, _) = play(steps, MouseMode::Auto);
        assert_eq!(out, ["at 10,10", "rel 5,2", "left down", "left up"]);
        let (_, _, r) = play(vec![s(Kind::Goto { target: 9 })], MouseMode::Abs);
        assert!(r.unwrap_err().contains("#9"));
    }

    #[test]
    fn read_var_picks_text() {
        let mut rv = crate::macros::ReadVar {
            name: "HP".into(),
            region: Region { x: 0, y: 0, w: 5, h: 5 },
            mode: ReadMode::Text,
            profile: None,
            pick: Some("HP *".into()),
            roman: false,
            look: None,
        };
        let (_, vars, _) = play(vec![s(Kind::ReadVar(rv.clone()))], MouseMode::Auto);
        assert_eq!(vars.get("hp"), "30/100");
        rv.region.w = 0;
        let (_, vars, _) = play(vec![s(Kind::ReadVar(rv))], MouseMode::Auto);
        assert_eq!(vars.get("hp"), "");
    }

    #[test]
    fn when_times_out_then_runs_else() {
        let never = Cond::Var { name: "x".into(), op: crate::macros::VarOp::Eq, value: "1".into() };
        let steps = vec![
            s(Kind::When { block: Default::default(), cond: never, every: 100, limit: 150 }),
            s(Kind::SetVar { name: "r".into(), value: "in".into() }),
            s(Kind::Else),
            s(Kind::SetVar { name: "r".into(), value: "timeout".into() }),
            s(Kind::End),
        ];
        let t = Instant::now();
        let (_, vars, _) = play(steps, MouseMode::Auto);
        assert_eq!(vars.get("r"), "timeout");
        assert!(t.elapsed() >= Duration::from_millis(140));
    }
}
