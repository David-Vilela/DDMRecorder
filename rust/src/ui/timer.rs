//! Stopwatch windows (simple: Ctrl+Alt+T; programmed: Ctrl+Alt+Y) and the Variables window.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui::{self, RichText, Stroke, ViewportCommand, vec2};
use serde_json::{Map, Value, json};

use super::cond::{CondDialog, kind_items};
use super::{APP_NAME, Done, Pal, Shared, chip, combo, muted};
use crate::config::Config;
use crate::ddocr::{Ocr, Profiles, Region};
use crate::hotkeys::Action;
use crate::i18n::{tr, trf};
use crate::macros::{Cond, Senses, eval_cond, var_key};
use crate::win::{Sound, screen_colors};

/// 12.345 -> "00:12.34"; with 1 hour or more: "1:02:03.45".
pub fn fmt_timer(sec: f64) -> String {
    let cs = (sec.max(0.0) * 100.0 + 1e-6) as u64;
    let (h, rem) = (cs / 360_000, cs % 360_000);
    let (m, rem) = (rem / 6000, rem % 6000);
    let (s, c) = (rem / 100, rem % 100);
    if h > 0 { format!("{h}:{m:02}:{s:02}.{c:02}") } else { format!("{m:02}:{s:02}.{c:02}") }
}

/// The screen and the live variables, for the conditions checked outside a macro.
pub struct LiveSenses {
    pub ocr: Arc<Ocr>,
    pub profiles: Arc<Profiles>,
    pub vars: Arc<Mutex<Vec<(String, String)>>>,
}

impl Senses for LiveSenses {
    fn colors(&self, points: &[(i32, i32)]) -> Vec<Option<(u8, u8, u8)>> {
        screen_colors(points)
    }
    fn read_text(&self, region: &Region, profile: Option<&str>) -> Option<String> {
        let p = profile.and_then(|n| self.profiles.load(n));
        self.ocr.read_region(region, p.as_deref(), false)
    }
    fn var(&self, key: &str) -> String {
        let v = self.vars.lock().unwrap_or_else(|e| e.into_inner());
        v.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone()).unwrap_or_default()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum St {
    Idle,
    Config,
    Running,
    Stopped,
    Done,
    Limit,
    Cancel,
}

/// The stopwatch window: no Windows frame, the blue band (drag it; ✕ closes). Stays over the game
/// without taking the focus, or hides while counting ("Show over the game" off) and comes back with the result.
pub struct TimerWindow {
    pub prog: bool,
    id: egui::ViewportId,
    title: String,
    st: St,
    t0: Instant,
    secs: f64,
    stop: Option<Arc<AtomicBool>>,
    outcome: Arc<Mutex<Option<(St, f64)>>>,
    on_top: bool,
    sound: bool,
    cond: Cond,
    conds: Vec<Cond>,
    every: String,
    limit: String,
    status: String,
    pos: Option<egui::Pos2>,
    noact: Option<bool>,
    cond_dlg: Option<CondDialog>,
    pub closed: bool,
}

fn num(s: &str, default: f64, lo: f64, hi: f64) -> f64 {
    s.replace(',', ".").trim().parse::<f64>().map_or(default, |v| v.clamp(lo, hi))
}

fn num_json(v: f64) -> Value {
    if v.fract() == 0.0 { json!(v as i64) } else { json!(v) }
}

impl TimerWindow {
    pub fn new(prog: bool, cfg: &Config) -> TimerWindow {
        let st = cfg.timer.get(if prog { "prog" } else { "simple" }).and_then(Value::as_object).cloned().unwrap_or_default();
        let cond = st.get("cond").and_then(|c| Cond::from_json(c).ok()).unwrap_or_default();
        let pos = st.get("pos").and_then(Value::as_array).and_then(|a| match a.as_slice() {
            [Value::Number(x), Value::Number(y)] => Some(egui::pos2(x.as_i64()? as f32, y.as_i64()? as f32)),
            _ => None,
        });
        let title = if prog { tr("Cronômetro programado") } else { tr("Cronômetro") };
        TimerWindow {
            prog,
            id: egui::ViewportId::from_hash_of(if prog { "timer_prog" } else { "timer" }),
            title,
            st: St::Idle,
            t0: Instant::now(),
            secs: 0.0,
            stop: None,
            outcome: Arc::new(Mutex::new(None)),
            on_top: st.get("on_top").and_then(Value::as_bool) != Some(false),
            sound: st.get("sound").and_then(Value::as_bool) != Some(false),
            conds: vec![cond.clone()],
            cond,
            every: st.get("every").map_or_else(|| "50".into(), |v| v.to_string()),
            limit: st.get("limit").map_or_else(|| "20".into(), |v| v.to_string()),
            status: String::new(),
            pos,
            noact: None,
            cond_dlg: None,
            closed: false,
        }
    }

    fn save(&self, cfg: &mut Config) {
        let key = if self.prog { "prog" } else { "simple" };
        let mut st: Map<String, Value> = cfg.timer.get(key).and_then(Value::as_object).cloned().unwrap_or_default();
        st.insert("on_top".into(), self.on_top.into());
        if self.prog {
            st.insert("sound".into(), self.sound.into());
            st.insert("cond".into(), self.cond.to_json());
            st.insert("every".into(), num_json(num(&self.every, 50.0, 10.0, 60000.0)));
            st.insert("limit".into(), num_json(num(&self.limit, 20.0, 0.0, 86400.0)));
        }
        if let Some(p) = self.pos {
            st.insert("pos".into(), json!([p.x as i64, p.y as i64]));
        }
        cfg.timer.insert(key.into(), Value::Object(st));
        cfg.save_now();
    }

    /// Programmed, 1st hotkey: shows the settings (you can type, so this window may take the focus).
    pub fn open_config(&mut self) {
        self.st = St::Config;
        self.noact = None;
    }

    pub fn hotkey(&mut self, sh: &Shared, cfg: &mut Config) {
        if self.st == St::Running {
            if self.prog {
                self.finish(St::Cancel, self.t0.elapsed().as_secs_f64(), sh);
            } else {
                self.st = St::Stopped;
                self.secs = self.t0.elapsed().as_secs_f64();
            }
        } else {
            self.start(sh, cfg);
        }
    }

    pub fn start(&mut self, sh: &Shared, cfg: &mut Config) {
        if self.prog {
            self.save(cfg);
            if !self.cond.ready() {
                self.status = tr("Escolha a condição primeiro (Editar condição).");
                self.st = St::Config;
                return;
            }
            self.status.clear();
        }
        *self.outcome.lock().unwrap_or_else(|e| e.into_inner()) = None;
        self.t0 = Instant::now();
        self.secs = 0.0;
        self.st = St::Running;
        if self.prog {
            let stop = Arc::new(AtomicBool::new(false));
            self.stop = Some(Arc::clone(&stop));
            let every = Duration::from_secs_f64(num(&self.every, 50.0, 10.0, 60000.0) / 1000.0);
            let limit = num(&self.limit, 20.0, 0.0, 86400.0);
            let senses = LiveSenses { ocr: Arc::clone(&sh.ocr), profiles: Arc::clone(&sh.profiles), vars: Arc::clone(&sh.live_vars) };
            let (cond, t0, out) = (self.cond.clone(), self.t0, Arc::clone(&self.outcome));
            std::thread::spawn(move || {
                // checks the condition every "every" until it is true or the time limit passes
                let mut next = t0;
                while !stop.load(Ordering::Relaxed) {
                    let t = Instant::now();
                    let ok = eval_cond(&cond, &senses).0;
                    if stop.load(Ordering::Relaxed) {
                        return;
                    }
                    if ok {
                        *out.lock().unwrap_or_else(|e| e.into_inner()) = Some((St::Done, (t - t0).as_secs_f64()));
                        return;
                    }
                    let now = Instant::now();
                    let gone = (now - t0).as_secs_f64();
                    if limit > 0.0 && gone >= limit {
                        *out.lock().unwrap_or_else(|e| e.into_inner()) = Some((St::Limit, limit));
                        return;
                    }
                    next = (next + every).max(now);
                    let mut wait = next - now;
                    if limit > 0.0 {
                        wait = wait.min(Duration::from_secs_f64((limit - gone).max(0.0)));
                    }
                    let end = Instant::now() + wait;
                    while Instant::now() < end && !stop.load(Ordering::Relaxed) {
                        std::thread::sleep((end - Instant::now()).min(Duration::from_millis(20)));
                    }
                }
            });
        }
    }

    fn finish(&mut self, how: St, secs: f64, sh: &Shared) {
        if let Some(s) = &self.stop {
            s.store(true, Ordering::Relaxed);
        }
        self.st = how;
        self.secs = secs;
        if how != St::Cancel && self.sound {
            crate::win::beep(Sound::Done, true);
        }
        let _ = sh;
    }

    pub fn close(&mut self, cfg: &mut Config) {
        if let Some(s) = &self.stop {
            s.store(true, Ordering::Relaxed);
        }
        self.save(cfg);
        self.closed = true;
    }

    /// WS_EX_NOACTIVATE: the window shows and takes clicks without taking the focus from the game.
    fn set_noactivate(&mut self, on: bool) {
        if self.noact == Some(on) {
            return;
        }
        use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowW, GWL_EXSTYLE, GetWindowLongW, SetWindowLongW, WS_EX_NOACTIVATE};
        let t = crate::win::wide(&format!("{APP_NAME} — {}", self.title));
        // SAFETY: a window of ours found by its title.
        unsafe {
            let h = FindWindowW(std::ptr::null(), t.as_ptr());
            if h.is_null() {
                return;
            }
            let ex = GetWindowLongW(h, GWL_EXSTYLE);
            let nx = if on { ex | WS_EX_NOACTIVATE as i32 } else { ex & !(WS_EX_NOACTIVATE as i32) };
            SetWindowLongW(h, GWL_EXSTYLE, nx);
        }
        self.noact = Some(on);
    }

    pub fn show(&mut self, ctx: &egui::Context, sh: &mut Shared, cfg: &mut Config, var_names: &[String]) {
        let p = sh.pal.clone();
        if self.st == St::Running {
            ctx.request_repaint_after(Duration::from_millis(31));
            let out = self.outcome.lock().unwrap_or_else(|e| e.into_inner()).take();
            match out {
                Some((how, secs)) if self.prog => self.finish(how, secs, sh),
                _ => self.secs = self.t0.elapsed().as_secs_f64(),
            }
        }
        // the condition window is a dialog of the main window
        if let Some(d) = &mut self.cond_dlg {
            match d.show(ctx, sh) {
                Done::Open => {}
                Done::Cancel => self.cond_dlg = None,
                Done::Ok(c) => {
                    self.cond_dlg = None;
                    self.conds.retain(|x| x.kind() != c.kind());
                    self.conds.push(c.clone());
                    self.cond = c;
                    self.status.clear();
                    self.save(cfg);
                }
            }
        }
        let hidden = self.st == St::Running && !self.on_top;
        let editing = self.cond_dlg.is_some();
        let size = match (self.prog, self.st) {
            (true, St::Idle | St::Config) => vec2(330.0, 330.0 + if self.status.is_empty() { 0.0 } else { 40.0 }),
            (true, St::Running) => vec2(320.0, 210.0),
            (true, _) => vec2(300.0, 190.0),
            (false, _) => vec2(300.0, 230.0),
        };
        let mut b = egui::ViewportBuilder::default()
            .with_icon(super::window_icon())
            .with_title(format!("{APP_NAME} — {}", self.title))
            .with_decorations(false)
            .with_resizable(false)
            .with_taskbar(false)
            .with_inner_size(size)
            .with_visible(!hidden)
            .with_window_level(if editing { egui::WindowLevel::Normal } else { egui::WindowLevel::AlwaysOnTop });
        b = b.with_position(self.pos.unwrap_or_else(|| {
            let (sw, _) = super::viewer::screen_size();
            egui::pos2(sw - size.x - 40.0, 80.0)
        }));
        let mut close = false;
        let mut want_cond = false;
        let mut start = false;
        let mut changed = false;
        ctx.show_viewport_immediate(self.id, b, |ctx, _| {
            if ctx.input(|i| i.viewport().close_requested()) {
                close = true;
            }
            egui::CentralPanel::default().frame(egui::Frame::new().fill(p.bg).stroke(Stroke::new(1.0, p.line))).show(ctx, |ui| {
                // band: drag to move, ✕ closes
                egui::Frame::new().fill(p.primary).inner_margin(egui::Margin::symmetric(12, 5)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        let t = ui.add(egui::Label::new(RichText::new(self.title.to_uppercase()).color(p.on_primary).size(14.5).family(egui::FontFamily::Name("bahn".into()))).sense(egui::Sense::drag()));
                        if t.drag_started() {
                            ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.add(egui::Button::new(RichText::new("✕").color(p.on_primary)).frame(false)).clicked() {
                                close = true;
                            }
                        });
                    });
                });
                egui::Frame::new().inner_margin(egui::Margin::symmetric(14, 12)).show(ui, |ui| {
                    ui.vertical_centered_justified(|ui| self.body(ui, &p, sh, &mut want_cond, &mut start, &mut changed));
                });
            });
            if let Some(r) = ctx.input(|i| i.viewport().outer_rect)
                && self.pos != Some(r.min) && !ctx.input(|i| i.pointer.any_down()) {
                    let first = self.pos.is_none();
                    self.pos = Some(r.min);
                    if !first {
                        changed = true;
                    }
                }
        });
        let act = matches!(self.st, St::Config) || editing;
        self.set_noactivate(!act);
        if want_cond && self.st != St::Running {
            self.cond_dlg = Some(CondDialog::open(&self.cond, var_names, sh));
            ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, ViewportCommand::Focus);
        }
        if start {
            self.start(sh, cfg);
        }
        if changed {
            self.save(cfg);
        }
        if close {
            self.close(cfg);
        }
    }

    fn body(&mut self, ui: &mut egui::Ui, p: &Pal, sh: &Shared, want_cond: &mut bool, start: &mut bool, changed: &mut bool) {
        let big = |t: String| RichText::new(t).font(egui::FontId::monospace(30.0)).strong();
        let result = |ui: &mut egui::Ui, bg, ink, t: String| {
            egui::Frame::new().fill(bg).inner_margin(egui::Margin::symmetric(18, 4)).show(ui, |ui| {
                ui.vertical_centered(|ui| ui.label(big(t).color(ink)));
            });
        };
        let hint = if self.prog {
            trf("{hk} inicia · de novo cancela", &[("hk", &sh.hk_name(Action::TimerProg))])
        } else {
            trf("{hk} inicia. Aperte de novo para encerrar e mais uma vez para medir de novo.", &[("hk", &sh.hk_name(Action::Timer))])
        };
        let opts = |ui: &mut egui::Ui, me: &mut TimerWindow| -> bool {
            egui::Frame::new()
                .fill(p.primary)
                .inner_margin(egui::Margin::symmetric(10, 4))
                .show(ui, |ui| {
                    ui.visuals_mut().override_text_color = Some(p.on_primary);
                    let a = me.prog && ui.checkbox(&mut me.sound, tr("Som ao terminar")).changed();
                    a | ui.checkbox(&mut me.on_top, tr("Mostrar por cima do jogo")).changed()
                })
                .inner
        };
        if !self.prog {
            if self.st == St::Stopped {
                result(ui, p.ok_bg, p.ok_ink, fmt_timer(self.secs));
            } else {
                ui.label(big(fmt_timer(self.secs)).color(p.ink));
            }
            ui.add_space(10.0);
            *changed |= opts(ui, self);
            ui.add_space(10.0);
            chip(ui, p.chip_bg, p.ink2, &hint);
            return;
        }
        match self.st {
            St::Running => {
                ui.label(big(fmt_timer(self.secs)).color(p.ink));
                muted(ui, p, &trf("Esperando: {c}", &[("c", &self.cond.summary())]));
                ui.add_space(10.0);
                chip(ui, p.chip_bg, p.ink2, &hint);
            }
            St::Done | St::Limit | St::Cancel => {
                let (bg, ink) = match self.st {
                    St::Done => (p.ok_bg, p.ok_ink),
                    St::Limit => (p.bad_bg, p.bad_ink),
                    _ => (p.chip_bg, p.ink2),
                };
                result(ui, bg, ink, fmt_timer(self.secs));
                if self.st == St::Cancel {
                    muted(ui, p, &tr("Cancelado"));
                }
                ui.add_space(10.0);
                if ui.button(tr("Medir de novo")).clicked() {
                    *start = true;
                }
            }
            _ => {
                ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                    ui.horizontal(|ui| {
                        ui.label(tr("Terminar quando:"));
                        let mut kind = self.cond.kind();
                        if combo(ui, "timer_kind", &mut kind, &kind_items(), 180.0) {
                            let c = self.conds.iter().find(|c| c.kind() == kind).cloned().unwrap_or_else(|| Cond::empty_of(kind));
                            if !self.conds.iter().any(|x| x.kind() == kind) {
                                self.conds.push(c.clone());
                            }
                            self.cond = c;
                            *changed = true;
                            *want_cond = true;
                        }
                    });
                    if ui.button(tr("Editar condição")).clicked() {
                        *want_cond = true;
                    }
                    ui.label(RichText::new(self.cond.summary()).color(p.ink2));
                    for (label, s, unit) in [(tr("Checar a cada"), &mut self.every, tr("ms")), (tr("Tempo máximo"), &mut self.limit, tr("s (0 = sem limite)"))] {
                        ui.horizontal(|ui| {
                            ui.label(label);
                            let r = ui.add(egui::TextEdit::singleline(s).desired_width(60.0));
                            *changed |= r.lost_focus();
                            muted(ui, p, &unit);
                        });
                    }
                });
                ui.add_space(10.0);
                *changed |= opts(ui, self);
                if !self.status.is_empty() {
                    ui.add_space(10.0);
                    chip(ui, p.bad_bg, p.bad_ink, &self.status);
                }
                ui.add_space(10.0);
                chip(ui, p.chip_bg, p.ink2, &hint);
            }
        }
    }
}

/// Variables of the selected macro (or of the one playing) with their current value. Stays over the
/// other windows and updates live; after playing, shows the values of the end.
pub struct VarsWindow {
    pub open: bool,
}

impl VarsWindow {
    pub fn show(&mut self, ctx: &egui::Context, p: &Pal, macro_name: Option<&str>, names: &[String], vals: &[(String, String)]) {
        let b = egui::ViewportBuilder::default()
            .with_icon(super::window_icon())
            .with_title(trf("Variáveis — {app}", &[("app", APP_NAME)]))
            .with_inner_size(vec2(400.0, 320.0))
            .with_min_inner_size(vec2(320.0, 220.0))
            .with_always_on_top();
        ctx.request_repaint_after(Duration::from_millis(700));
        ctx.show_viewport_immediate(egui::ViewportId::from_hash_of("vars"), b, |ctx, _| {
            if ctx.input(|i| i.viewport().close_requested() || i.key_pressed(egui::Key::Escape)) {
                self.open = false;
            }
            egui::CentralPanel::default().frame(egui::Frame::new().fill(p.bg).inner_margin(8)).show(ctx, |ui| {
                super::band_panel(ui, p, &tr("Variáveis"), |ui| {
                    muted(ui, p, &tr("Valor de cada variável durante a reprodução (fica o da última vez)."));
                    ui.add_space(6.0);
                    let keys: Vec<String> = names.iter().map(|n| var_key(n)).collect();
                    let mut rows: Vec<(String, Option<String>)> =
                        names.iter().map(|n| (n.clone(), vals.iter().find(|(k, _)| *k == var_key(n)).map(|(_, v)| v.clone()))).collect();
                    rows.extend(vals.iter().filter(|(k, _)| !keys.contains(k)).map(|(k, v)| (k.clone(), Some(v.clone()))));
                    egui::ScrollArea::vertical().auto_shrink(false).max_height(ui.available_height() - 30.0).show(ui, |ui| {
                        egui::Grid::new("vars_g").num_columns(2).striped(true).min_col_width(130.0).show(ui, |ui| {
                            ui.label(RichText::new(tr("Variável")).strong().color(p.head_ink));
                            ui.label(RichText::new(tr("Valor")).strong().color(p.head_ink));
                            ui.end_row();
                            for (n, v) in &rows {
                                ui.label(n);
                                match v {
                                    None => muted(ui, p, &tr("(sem valor)")),
                                    Some(v) if v.is_empty() => ui.label("\"\""),
                                    Some(v) => ui.label(v),
                                };
                                ui.end_row();
                            }
                        });
                    });
                    let mut t = macro_name.map_or_else(|| tr("Nenhuma macro selecionada."), |m| trf("Macro: {m}", &[("m", m)]));
                    if rows.is_empty() {
                        t += "  ";
                        t += &tr("(esta macro não usa variáveis)");
                    }
                    ui.label(RichText::new(t).color(p.ink2));
                });
            });
        });
    }
}
