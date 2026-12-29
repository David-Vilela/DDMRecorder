//! The windows (egui). Visual: "arcade instruction card": #2E529E on the bands and keys, red only
//! for RECORDING and errors, square corners. Light or dark like Windows (read when the app opens).

pub mod app;
pub mod ask;
pub mod cond;
pub mod ocr;
pub mod options;
pub mod step;
pub mod timer;
pub mod tutorial;
pub mod viewer;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, CornerRadius, RichText, Stroke};
use serde_json::Value;

use crate::ddocr::{Ocr, Profiles};
use crate::hooks::{InputHooks, Msg};
use crate::hotkeys::Action;
use crate::i18n::tr;
use crate::win::Bgra;

pub const APP_NAME: &str = "DDMRecorder";
pub const APP_VERSION: &str = "1.1";
pub const COPYRIGHT: &str = "© 2026 David — Software livre (licença GPL-3.0), sem garantia.";

pub fn hex(c: &str) -> Color32 {
    crate::imaging::hex_rgb(c).map_or(Color32::GRAY, |(r, g, b)| Color32::from_rgb(r, g, b))
}

/// The palette: light or dark, with the colour-blind (CUD) colours on top when asked.
#[derive(Clone)]
pub struct Pal {
    pub dark: bool,
    pub cb: bool,
    pub bg: Color32,
    pub panel: Color32,
    pub field: Color32,
    pub ink: Color32,
    pub ink2: Color32,
    pub muted: Color32,
    pub line: Color32,
    pub primary: Color32,
    pub on_primary: Color32,
    pub head: Color32,
    pub head_ink: Color32,
    pub hover: Color32,
    pub press: Color32,
    pub rec: Color32,
    pub on_rec: Color32,
    pub play: Color32,
    pub warn: Color32,
    pub link: Color32,
    pub ok_bg: Color32,
    pub ok_ink: Color32,
    pub bad_bg: Color32,
    pub bad_ink: Color32,
    pub info_bg: Color32,
    pub info_ink: Color32,
    pub chip_bg: Color32,
    pub row_mouse: Color32,
    pub row_wheel: Color32,
    pub row_key: Color32,
    pub row_wait: Color32,
    pub row_block: Color32,
    pub row_else: Color32,
    pub else_ink: Color32,
    pub row_end: Color32,
    pub end_ink: Color32,
    pub row_goto: Color32,
    pub row_var: Color32,
    pub move_ink: Color32,
    pub drop: Color32,
    pub empty: Color32,
    pub pick: Color32,
    pub hit: Color32,
    pub miss: Color32,
}

impl Pal {
    pub fn new(dark: bool, cb: bool) -> Pal {
        let l = |light: &str, dark_c: &str| hex(if dark { dark_c } else { light });
        let mut p = Pal {
            dark,
            cb,
            bg: l("#EEF1F6", "#14171D"),
            panel: l("#FFFFFF", "#1B1F27"),
            field: l("#FFFFFF", "#10131A"),
            ink: l("#10131A", "#E6EAF1"),
            ink2: l("#2B3240", "#C9D0DC"),
            muted: l("#5B6474", "#9AA4B5"),
            line: l("#C3CBD8", "#333A48"),
            primary: hex("#2E529E"),
            on_primary: Color32::WHITE,
            head: l("#E3E9F4", "#222A39"),
            head_ink: l("#1C2B4A", "#C9D3E6"),
            hover: l("#E6ECF6", "#252C39"),
            press: l("#D3DDEF", "#2E3748"),
            rec: hex("#C62828"),
            on_rec: Color32::WHITE,
            play: hex("#1C3770"),
            warn: l("#4A5262", "#3A4150"),
            link: l("#2E529E", "#8FB0F0"),
            ok_bg: l("#DDF1E1", "#1C3324"),
            ok_ink: l("#1B5E20", "#9BE2AC"),
            bad_bg: l("#F8DCDD", "#3A1F22"),
            bad_ink: l("#8A1C1C", "#FFA4A4"),
            info_bg: l("#E3E9F4", "#222A39"),
            info_ink: l("#1C2B4A", "#C9D3E6"),
            chip_bg: l("#E6E9EF", "#262B35"),
            row_mouse: l("#EAF0FA", "#1C273A"),
            row_wheel: l("#E2E9F6", "#202D45"),
            row_key: l("#F3F6FB", "#1A2232"),
            row_wait: l("#EEF0F3", "#20242C"),
            row_block: l("#DAE3F3", "#26324D"),
            row_else: l("#FFEFD6", "#35291A"),
            else_ink: l("#7A4A00", "#F0C27A"),
            row_end: l("#F3F5F9", "#1D2129"),
            end_ink: l("#5F6980", "#A0A9BA"),
            row_goto: l("#C9D5EC", "#2F3F63"),
            row_var: l("#E6ECF8", "#1E2A40"),
            move_ink: l("#5F6980", "#A0A9BA"),
            drop: l("#CBD9F1", "#2C3E63"),
            empty: l("#646D80", "#8A93A6"),
            pick: l("#FFE58A", "#5A4A12"),
            hit: Color32::BLACK,
            miss: Color32::BLACK,
        };
        p.hit = p.ok_ink;
        p.miss = p.bad_ink;
        if cb {
            // CUD (Color Universal Design) colours, told apart by every kind of colour blindness
            p.rec = hex("#FF4B00");
            p.on_rec = Color32::BLACK;
            if dark {
                (p.ok_bg, p.ok_ink, p.bad_bg, p.bad_ink) = (hex("#173D30"), hex("#77D9A8"), hex("#4A2A23"), hex("#FFCABF"));
                (p.row_else, p.else_ink, p.pick) = (hex("#3D3A12"), hex("#FFFF80"), hex("#5A5400"));
                (p.hit, p.miss, p.end_ink, p.move_ink) = (hex("#4DC4FF"), hex("#FF8082"), hex("#B4BCCB"), hex("#B4BCCB"));
            } else {
                (p.ok_bg, p.ok_ink, p.bad_bg, p.bad_ink) = (hex("#77D9A8"), hex("#10131A"), hex("#FFCABF"), hex("#10131A"));
                (p.row_else, p.else_ink, p.pick) = (hex("#FFFF80"), hex("#804000"), hex("#FFF100"));
                (p.hit, p.miss, p.end_ink, p.move_ink) = (hex("#005AFF"), hex("#804000"), hex("#5A6372"), hex("#5A6372"));
            }
        }
        p
    }

    /// Row background of a group: hue = colour index, level 1–3, header = the block's start line.
    pub fn group_tint(&self, hue: usize, level: usize, header: bool) -> Color32 {
        let lv = level.clamp(1, 3) - 1;
        let t = match (self.dark, header) {
            (true, true) => [0.46, 0.34, 0.25][lv],
            (true, false) => [0.26, 0.18, 0.12][lv],
            (false, true) => [0.28, 0.20, 0.14][lv],
            (false, false) => [0.13, 0.085, 0.05][lv],
        };
        let hues: [&str; 4] =
            if self.cb { ["#005AFF", "#F6AA00", "#4DC4FF", "#990099"] } else { ["#2E529E", "#0F8A7E", "#6D4BC4", "#2F8A4C"] };
        mix(hex(hues[hue % 4]), self.panel, t)
    }
}

pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let m = |x: u8, y: u8| (f32::from(x) * t + f32::from(y) * (1.0 - t)).round() as u8;
    Color32::from_rgb(m(a.r(), b.r()), m(a.g(), b.g()), m(a.b(), b.b()))
}

/// True if Windows is in dark mode for apps (Settings > Personalization > Colors).
pub fn windows_uses_dark() -> bool {
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
    let key = crate::win::wide(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
    let val = crate::win::wide("AppsUseLightTheme");
    let (mut data, mut size) = (1u32, 4u32);
    // SAFETY: data/size are valid for a DWORD.
    let r = unsafe { RegGetValueW(HKEY_CURRENT_USER, key.as_ptr(), val.as_ptr(), RRF_RT_REG_DWORD, std::ptr::null_mut(), (&raw mut data).cast(), &mut size) };
    r == 0 && data == 0
}

/// Segoe UI (+ Segoe UI Symbol for ●▶■✔) from Windows, so the app looks like a Windows program.
pub fn install_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    let dir = std::path::Path::new(r"C:\Windows\Fonts");
    let mut names = Vec::new();
    for (name, file) in [("segoe", "segoeui.ttf"), ("segoe_sym", "seguisym.ttf"), ("segoe_emoji", "seguiemj.ttf")] {
        if let Ok(bytes) = std::fs::read(dir.join(file)) {
            fonts.font_data.insert(name.into(), Arc::new(egui::FontData::from_owned(bytes)));
            names.push(name.to_string());
        }
    }
    for (name, file) in [("bahn", "bahnschrift.ttf"), ("segoe_bold", "seguisb.ttf")] {
        if let Ok(bytes) = std::fs::read(dir.join(file)) {
            // Bahnschrift's capitals sit high in the line: without this the titles look stuck to the top
            let y_offset_factor = if name == "bahn" { 0.12 } else { 0.0 };
            let data = egui::FontData::from_owned(bytes).tweak(egui::FontTweak { y_offset_factor, ..Default::default() });
            fonts.font_data.insert(name.into(), Arc::new(data));
            let fam = egui::FontFamily::Name(name.into());
            let mut list = vec![name.to_string()];
            list.extend(names.iter().cloned());
            fonts.families.insert(fam, list);
        }
    }
    for fam in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
        let list = fonts.families.entry(fam.clone()).or_default();
        if fam == egui::FontFamily::Proportional {
            for (i, n) in names.iter().enumerate() {
                list.insert(i, n.clone());
            }
        } else {
            list.extend(names.iter().cloned());
        }
    }
    for n in ["bahn", "segoe_bold"] {
        fonts.families.entry(egui::FontFamily::Name(n.into())).or_insert_with(|| vec!["Ubuntu-Light".into()]);
    }
    ctx.set_fonts(fonts);
}

/// The palette applied to every egui widget.
pub fn apply_theme(ctx: &egui::Context, p: &Pal) {
    let mut v = if p.dark { egui::Visuals::dark() } else { egui::Visuals::light() };
    v.panel_fill = p.bg;
    v.window_fill = p.bg;
    v.extreme_bg_color = p.field;
    v.faint_bg_color = p.row_key;
    v.override_text_color = Some(p.ink);
    v.hyperlink_color = p.link;
    v.selection.bg_fill = p.primary;
    v.selection.stroke = Stroke::new(1.0, p.on_primary);
    v.window_stroke = Stroke::new(1.0, p.line);
    v.window_corner_radius = CornerRadius::ZERO;
    v.menu_corner_radius = CornerRadius::ZERO;
    v.window_shadow = egui::Shadow::NONE;
    v.popup_shadow = egui::Shadow::NONE;
    let set = |w: &mut egui::style::WidgetVisuals, bg: Color32, line: Color32| {
        w.bg_fill = bg;
        w.weak_bg_fill = bg;
        w.bg_stroke = Stroke::new(1.0, line);
        w.corner_radius = CornerRadius::ZERO;
        w.fg_stroke = Stroke::new(1.0, p.ink);
    };
    set(&mut v.widgets.noninteractive, p.bg, p.line);
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, p.ink);
    set(&mut v.widgets.inactive, p.panel, p.line);
    set(&mut v.widgets.hovered, p.hover, p.primary);
    set(&mut v.widgets.active, p.press, p.primary);
    set(&mut v.widgets.open, p.press, p.primary);
    ctx.set_visuals(v);
    ctx.all_styles_mut(|s| {
        s.spacing.button_padding = egui::vec2(8.0, 4.0);
        s.spacing.item_spacing = egui::vec2(6.0, 5.0);
        s.spacing.interact_size.y = 25.0; // the height of fields and buttons: the labels beside them stay centred
        s.interaction.tooltip_delay = 0.4;
        // selectable text takes the click: clicking on the words of a row didn't select the row
        s.interaction.selectable_labels = false;
    });
}

/// Context the windows share: hooks, OCR, the palette, the main window handle.
pub struct Shared {
    pub hooks: Arc<InputHooks>,
    pub ocr: Arc<Ocr>,
    pub profiles: Arc<Profiles>,
    pub pal: Pal,
    pub beep: bool,
    pub hwnd: isize,
    /// Messages for the open "Compare image" window (pixel / save / cancel by hotkey).
    pub pick_msgs: Vec<Msg>,
    /// Message boxes waiting (title, text, is_error).
    pub alerts: Vec<(String, bool)>,
    /// Show the "DDOCR extension" download window.
    pub want_ddocr: bool,
    /// Variables of the macro playing (or of the last play), by key.
    pub live_vars: Arc<Mutex<Vec<(String, String)>>>,
}

impl Shared {
    pub fn hk_name(&self, a: Action) -> String {
        self.hooks.lock().hotkeys.get(a).name()
    }

    pub fn alert(&mut self, text: impl Into<String>) {
        self.alerts.push((text.into(), false));
    }

    pub fn error(&mut self, text: impl Into<String>) {
        self.alerts.push((text.into(), true));
    }

    pub fn beep(&self, s: crate::win::Sound) {
        crate::win::beep(s, self.beep);
    }
}

/// How a dialog frame ended.
pub enum Done<T> {
    Open,
    Ok(T),
    Cancel,
}

/// "Testar agora" / "Print em 3 s": 3 seconds to go back to the game.
#[derive(Clone, Copy)]
pub struct Countdown(pub Instant);

impl Countdown {
    pub fn start() -> Countdown {
        Countdown(Instant::now() + Duration::from_secs(3))
    }

    /// Seconds left (rounded up); None = time's up.
    pub fn left(&self, ctx: &egui::Context) -> Option<u64> {
        let now = Instant::now();
        if now >= self.0 {
            return None;
        }
        ctx.request_repaint_after(Duration::from_millis(100));
        Some((self.0 - now).as_secs_f64().ceil() as u64)
    }
}

/// A result computed in another thread (OCR, screen print, download...).
pub struct Later<T>(Arc<Mutex<Option<T>>>);

impl<T: Send + 'static> Later<T> {
    pub fn spawn(ctx: &egui::Context, f: impl FnOnce() -> T + Send + 'static) -> Later<T> {
        let slot = Arc::new(Mutex::new(None));
        let (s, c) = (Arc::clone(&slot), ctx.clone());
        std::thread::spawn(move || {
            let v = f();
            *s.lock().unwrap_or_else(|e| e.into_inner()) = Some(v);
            c.request_repaint();
        });
        Later(slot)
    }

    /// Hides every window of the app, waits a moment, runs f (it sees the game, not us), shows them again.
    pub fn hidden(ctx: &egui::Context, f: impl FnOnce() -> T + Send + 'static) -> Later<T> {
        Later::spawn(ctx, move || {
            let hidden = hide_app_windows();
            std::thread::sleep(Duration::from_millis(250));
            let v = f();
            restore_app_windows(&hidden);
            v
        })
    }

    pub fn take(&self) -> Option<T> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).take()
    }
}

/// Visible top-level windows of this process (main window, viewers, timer).
pub fn app_windows() -> Vec<isize> {
    use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{EnumWindows, GetWindowThreadProcessId, IsWindowVisible};
    unsafe extern "system" fn each(h: HWND, l: LPARAM) -> BOOL {
        // SAFETY: l is the &mut Vec passed below, alive during EnumWindows.
        let out = unsafe { &mut *(l as *mut Vec<isize>) };
        let mut pid = 0u32;
        // SAFETY: plain queries on a window handle given by Windows.
        unsafe {
            GetWindowThreadProcessId(h, &mut pid);
            if pid == std::process::id() && IsWindowVisible(h) != 0 {
                out.push(h as isize);
            }
        }
        1
    }
    let mut out: Vec<isize> = Vec::new();
    // SAFETY: the callback only touches `out`.
    unsafe { EnumWindows(Some(each), (&raw mut out) as LPARAM) };
    out
}

pub fn hide_app_windows() -> Vec<isize> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{SW_HIDE, ShowWindow};
    let w = app_windows();
    for &h in &w {
        // SAFETY: hiding our own windows.
        unsafe { ShowWindow(h as _, SW_HIDE) };
    }
    w
}

pub fn restore_app_windows(hidden: &[isize]) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{SW_SHOWNOACTIVATE, SetForegroundWindow, ShowWindow};
    for &h in hidden {
        // SAFETY: showing our own windows again.
        unsafe { ShowWindow(h as _, SW_SHOWNOACTIVATE) };
    }
    if let Some(&h) = hidden.first() {
        // SAFETY: plain call.
        unsafe { SetForegroundWindow(h as _) };
    }
}

// ------------------------------------------------------------------ small widgets

fn band_text(p: &Pal, title: &str) -> RichText {
    RichText::new(title.trim().to_uppercase()).color(p.on_primary).size(14.5).family(egui::FontFamily::Name("bahn".into()))
}

/// Card band: #2E529E with the title in condensed capitals.
pub fn band(ui: &mut egui::Ui, p: &Pal, title: &str) {
    let text = band_text(p, title);
    egui::Frame::new().fill(p.primary).inner_margin(egui::Margin::symmetric(10, 4)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(text);
    });
}

/// A panel of the card: band on top, content below with a thin border.
pub fn band_panel<R>(ui: &mut egui::Ui, p: &Pal, title: &str, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::new().stroke(Stroke::new(1.0, p.line)).show(ui, |ui| {
        band(ui, p, title);
        egui::Frame::new().inner_margin(8).show(ui, add).inner
    })
    .inner
}

/// A coloured chip with text (results, hints).
pub fn chip(ui: &mut egui::Ui, bg: Color32, ink: Color32, text: &str) {
    egui::Frame::new().fill(bg).inner_margin(egui::Margin::symmetric(8, 4)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new(text).color(ink));
    });
}

pub fn muted(ui: &mut egui::Ui, p: &Pal, text: &str) -> egui::Response {
    ui.label(RichText::new(text).color(p.muted))
}

pub fn primary_button(ui: &mut egui::Ui, p: &Pal, text: &str, enabled: bool) -> egui::Response {
    let b = egui::Button::new(RichText::new(text).color(p.on_primary)).fill(if enabled { p.primary } else { p.line });
    ui.add_enabled(enabled, b)
}

/// A text field for an integer (checked when OK is pressed, with the same messages as the file).
pub fn int_field(ui: &mut egui::Ui, s: &mut String, width: f32) -> egui::Response {
    ui.add(egui::TextEdit::singleline(s).desired_width(width))
}

pub fn parse_int(s: &str, field: &str, min: Option<i64>, max: Option<i64>) -> Result<i64, String> {
    crate::macros::to_int(&Value::String(s.trim().to_string()), field, min, max)
}

/// A combo box over a list of (value, label).
pub fn combo<T: PartialEq + Clone>(ui: &mut egui::Ui, id: &str, value: &mut T, items: &[(T, String)], width: f32) -> bool {
    let cur = items.iter().find(|(v, _)| v == value).map(|(_, l)| l.clone()).unwrap_or_default();
    let mut changed = false;
    egui::ComboBox::from_id_salt(id).selected_text(cur).width(width).show_ui(ui, |ui| {
        for (v, l) in items {
            if ui.selectable_label(v == value, l).clicked() && v != value {
                *value = v.clone();
                changed = true;
            }
        }
    });
    changed
}

/// The window of every dialog: blue band with the title and the content below. As wide as the content
/// asks (at most `max_w`; long texts wrap there). Returns (result, Esc or click outside).
pub fn dialog<R>(ctx: &egui::Context, p: &Pal, id: &str, title: &str, max_w: f32, add: impl FnOnce(&mut egui::Ui) -> R) -> (R, bool) {
    let max_w = max_w.min(ctx.content_rect().width() - 40.0);
    let m = egui::Modal::new(egui::Id::unique(id)).frame(egui::Frame::new().fill(p.bg).stroke(Stroke::new(1.0, p.line))).show(ctx, |ui| {
        ui.set_max_width(max_w);
        ui.spacing_mut().item_spacing.y = 0.0;
        let bar = ui.painter().add(egui::Shape::Noop); // painted at the end, when the width is known
        let head = egui::Frame::new().inner_margin(egui::Margin::symmetric(14, 6)).show(ui, |ui| ui.label(band_text(p, title))).response.rect;
        let r = egui::Frame::new().inner_margin(14).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = ctx.global_style().spacing.item_spacing.y;
            add(ui)
        });
        let rect = egui::Rect::from_min_max(head.min, egui::pos2(ui.min_rect().right(), head.bottom()));
        ui.painter().set(bar, egui::Shape::rect_filled(rect, 0.0, p.primary));
        r.inner
    });
    let closed = m.should_close();
    (m.inner, closed)
}

/// The last row of a dialog: buttons on the right (first one = rightmost), as wide as what is above.
pub fn buttons(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    ui.add_space(12.0);
    let size = egui::vec2(ui.min_rect().width().max(220.0), ui.spacing().interact_size.y);
    ui.allocate_ui_with_layout(size, egui::Layout::right_to_left(egui::Align::Center), add);
}

/// A dialog with scrolling content and, with `ok`, the "OK/Cancel" row.
/// Returns (result, ok pressed, cancel pressed or Esc).
pub fn modal<R>(ctx: &egui::Context, p: &Pal, id: &str, title: &str, max_w: f32, ok: Option<&str>, add: impl FnOnce(&mut egui::Ui) -> R) -> (R, bool, bool) {
    let (mut ok_hit, mut cancel_hit) = (false, false);
    let (res, closed) = dialog(ctx, p, id, title, max_w, |ui| {
        let r = egui::ScrollArea::vertical().max_height(ctx.content_rect().height() - 140.0).show(ui, add).inner;
        if let Some(ok) = ok {
            buttons(ui, |ui| {
                cancel_hit = ui.button(tr("Cancelar")).clicked();
                ok_hit = ui.button(ok).clicked();
            });
        }
        r
    });
    (res, ok_hit, cancel_hit || closed)
}

/// BGRA -> texture (cached by the caller).
pub fn texture(ctx: &egui::Context, name: &str, img: &Bgra) -> egui::TextureHandle {
    let mut rgba = Vec::with_capacity(img.w * img.h * 4);
    for p in img.px.as_chunks::<4>().0 {
        rgba.extend_from_slice(&[p[2], p[1], p[0], 255]);
    }
    let ci = egui::ColorImage::from_rgba_unmultiplied([img.w, img.h], &rgba);
    ctx.load_texture(name, ci, egui::TextureOptions::NEAREST)
}


// ------------------------------------------------------------------ main window: one copy, icon, title bar

static INSTANCE: Mutex<isize> = Mutex::new(0);

/// Holds the mutex that marks this copy as the open one (per data folder). False = another copy is open.
pub fn single_instance(config_path: &std::path::Path) -> bool {
    use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
    use windows_sys::Win32::System::Threading::CreateMutexW;
    let tag: String = config_path.to_string_lossy().chars().map(|c| if c.is_alphanumeric() || c == '_' { c } else { '_' }).collect();
    let tail: String = tag.chars().rev().take(180).collect::<Vec<_>>().into_iter().rev().collect();
    let name = crate::win::wide(&format!("Local\\DDMRecorder_{tail}"));
    // SAFETY: valid NUL-terminated name; no security attributes.
    let h = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
    // SAFETY: plain call right after CreateMutexW.
    let exists = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    *INSTANCE.lock().unwrap_or_else(|e| e.into_inner()) = h as isize;
    !exists
}

/// Lets go of the mutex (before starting the app again).
pub fn release_single_instance() {
    let mut h = INSTANCE.lock().unwrap_or_else(|e| e.into_inner());
    if *h != 0 {
        // SAFETY: the handle came from CreateMutexW.
        unsafe { windows_sys::Win32::Foundation::CloseHandle(*h as _) };
        *h = 0;
    }
}

/// Shows and brings to the front the main window of the copy already open (title = the app's name,
/// with or without a prefix like "● GRAVANDO — "). True if found.
pub fn bring_existing_window() -> bool {
    use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetClassNameW, GetWindowTextW, IsIconic, SW_RESTORE, SW_SHOW, SetForegroundWindow, ShowWindow,
    };
    unsafe extern "system" fn each(h: HWND, l: LPARAM) -> BOOL {
        let (mut cls, mut title) = ([0u16; 64], [0u16; 512]);
        // SAFETY: buffers with their real sizes; l is the &mut isize below.
        unsafe {
            let n = GetClassNameW(h, cls.as_mut_ptr(), 64).max(0) as usize;
            let c = String::from_utf16_lossy(&cls[..n]);
            if c == "CabinetWClass" || c == "ExploreWClass" {
                return 1; // an Explorer window showing the program's folder
            }
            let n = GetWindowTextW(h, title.as_mut_ptr(), 512).max(0) as usize;
            let t = String::from_utf16_lossy(&title[..n]);
            if t == APP_NAME || t.ends_with(&format!(" {APP_NAME}")) {
                *(l as *mut isize) = h as isize;
                return 0;
            }
        }
        1
    }
    let mut found: isize = 0;
    // SAFETY: the callback only writes `found`.
    unsafe { EnumWindows(Some(each), (&raw mut found) as LPARAM) };
    if found == 0 {
        return false;
    }
    // SAFETY: plain calls on a window handle Windows gave us.
    unsafe {
        ShowWindow(found as _, if IsIconic(found as _) != 0 { SW_RESTORE } else { SW_SHOW });
        SetForegroundWindow(found as _);
    }
    true
}

/// The icon for the other windows (timers, tutorial, print): the 64 px picture of icon/ddmr.ico.
pub fn window_icon() -> Arc<egui::IconData> {
    static ICON: std::sync::OnceLock<Arc<egui::IconData>> = std::sync::OnceLock::new();
    Arc::clone(ICON.get_or_init(|| {
        let ico = include_bytes!("../../../icon/ddmr.ico");
        let u32_at = |a: usize| u32::from_le_bytes([ico[a], ico[a + 1], ico[a + 2], ico[a + 3]]) as usize;
        let n = usize::from(ico[4]);
        let entry = (0..n).map(|i| 6 + 16 * i).find(|&e| ico[e] == 64);
        let img = entry.and_then(|e| {
            let mut r = png::Decoder::new(std::io::Cursor::new(&ico[u32_at(e + 12)..][..u32_at(e + 8)])).read_info().ok()?;
            let mut rgba = vec![0; r.output_buffer_size()?];
            let i = r.next_frame(&mut rgba).ok()?;
            (i.color_type == png::ColorType::Rgba).then_some(egui::IconData { rgba, width: i.width, height: i.height })
        });
        Arc::new(img.unwrap_or_default())
    }))
}

/// The icon of icon\ddmr.ico in the title bar and taskbar, and the dark title bar with the dark theme.
pub fn window_icon_and_titlebar(hwnd: isize, dark: bool) {
    use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetSystemMetrics, ICON_BIG, ICON_SMALL, IMAGE_ICON, LR_DEFAULTCOLOR, LoadImageW, SM_CXICON, SM_CXSMICON, SendMessageW, WM_SETICON,
    };
    for (which, metric) in [(ICON_BIG, SM_CXICON), (ICON_SMALL, SM_CXSMICON)] {
        // SAFETY: icon 1 of our own .exe (build.rs), at the exact size; the window keeps the handle.
        unsafe {
            let size = GetSystemMetrics(metric);
            let icon = LoadImageW(GetModuleHandleW(std::ptr::null()), 1 as _, IMAGE_ICON, size, size, LR_DEFAULTCOLOR);
            if !icon.is_null() {
                SendMessageW(hwnd as _, WM_SETICON, which as usize, icon as isize);
            }
        }
    }
    if dark {
        let val: i32 = 1;
        for attr in [20u32, 19] {
            // SAFETY: a 4-byte BOOL, as DWMWA_USE_IMMERSIVE_DARK_MODE wants (new / old number).
            let hr = unsafe { DwmSetWindowAttribute(hwnd as _, attr, (&raw const val).cast(), 4) };
            if hr == 0 {
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Dialogs are as wide as their content (they once filled the screen).
    #[test]
    fn dialog_fits_its_content() {
        let ctx = egui::Context::default();
        let p = Pal::new(true, false);
        install_fonts(&ctx);
        apply_theme(&ctx, &p);
        let mut rect = egui::Rect::NOTHING;
        for _ in 0..3 {
            let screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 900.0)));
            let mut out = ctx.run_ui(egui::RawInput { screen_rect, ..Default::default() }, |ui| {
                modal(ui.ctx(), &p, "t", "Title", 700.0, Some("OK"), |ui| {
                    ui.horizontal(|ui| ui.add(egui::Button::new("x").min_size(egui::vec2(300.0, 25.0))));
                });
                rect = ui.ctx().memory(|m| m.area_rect(egui::Id::unique("t"))).unwrap_or(rect);
            });
            out.textures_delta.clear(); // nobody paints here
        }
        assert!((320.0..345.0).contains(&rect.width()), "{rect:?}");
        assert!(rect.height() < 140.0, "{rect:?}");
    }

    /// Selectable text takes the click of the row it is in.
    #[test]
    fn row_text_does_not_take_clicks() {
        let ctx = egui::Context::default();
        apply_theme(&ctx, &Pal::new(false, false));
        assert!(!ctx.global_style().interaction.selectable_labels);
    }

    #[test]
    fn icon_of_the_other_windows() {
        let i = window_icon();
        assert_eq!((i.width, i.height, i.rgba.len()), (64, 64, 64 * 64 * 4));
    }
}
