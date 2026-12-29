//! DDMRecorder (David's Macro Recorder) — keyboard and mouse macro recorder for Windows.
//! Copyright (C) 2026 David. Free software under the GNU GPL v3 or later, without warranty.

#![cfg_attr(not(test), windows_subsystem = "windows")]

mod config;
mod ddocr;
mod hooks;
mod hotkeys;
mod i18n;
mod imaging;
mod library;
mod macros;
mod paths;
mod player;
mod recording;
mod text;
mod ui;
mod win;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};

use eframe::egui;

use crate::config::{Config, Theme};
use crate::i18n::{tr, trf};
use crate::ui::APP_NAME;

/// Writes to a file (JSON) what the DDOCR found: folders, Tesseract and a test read.
fn ddocr_check(out: &Path) {
    let dp = paths::data_paths();
    let (base, langs) = ddocr::ddocr_status();
    let ocr = ddocr::Ocr::default();
    let (w, h) = (120, 40);
    let white = win::Bgra { w, h, px: vec![0xff; w * h * 4] };
    let got = ocr.read(&white, None, false); // a white image: reads "" if the engine works
    let rep = serde_json::json!({
        "frozen": true,
        "base_dir": paths::base_dir().to_string_lossy(),
        "ocr_dir": ddocr::ocr_dir().to_string_lossy(),
        "profiles_dir": dp.profiles.to_string_lossy(),
        "base": base,
        "langs": langs,
        "dll": ddocr::find_tesseract_dll().map(|p| p.to_string_lossy().to_string()),
        "numpy": "n/a (Rust)",
        "read": got,
        "error": ocr.error(),
        "ok": got.is_some(),
    });
    let text = serde_json::to_string_pretty(&rep).unwrap_or_default();
    if let Err(e) = std::fs::write(out, text) {
        paths::log_error("ddocr-check", &e.to_string());
    }
}

fn message_box(text: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONINFORMATION, MessageBoxW};
    let (t, c) = (win::wide(text), win::wide(APP_NAME));
    // SAFETY: valid NUL-terminated strings.
    unsafe { MessageBoxW(std::ptr::null_mut(), t.as_ptr(), c.as_ptr(), MB_ICONINFORMATION) };
}

/// Window size and place: the saved one if it is on a monitor, else 1240×780 centred in the work area.
fn viewport(cfg: &Config) -> egui::ViewportBuilder {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::UI::HiDpi::GetDpiForSystem;
    use windows_sys::Win32::UI::WindowsAndMessaging::{SPI_GETWORKAREA, SystemParametersInfoW};
    // SAFETY: plain call.
    let scale = unsafe { GetDpiForSystem() }.max(96) as f32 / 96.0;
    let mut wa = RECT { left: 0, top: 0, right: 1280, bottom: 760 };
    // SAFETY: wa is a RECT, as SPI_GETWORKAREA wants.
    unsafe { SystemParametersInfoW(SPI_GETWORKAREA, 0, (&raw mut wa).cast(), 0) };
    let (wa_w, wa_h) = ((wa.right - wa.left) as f32, (wa.bottom - wa.top) as f32);
    let title_h = 32.0 * scale;
    let w = (1240.0 * scale).min(wa_w - 16.0);
    let h = (780.0 * scale).min(wa_h - title_h - 8.0);
    let vp = egui::ViewportBuilder::default()
        .with_title(APP_NAME)
        .with_icon(Arc::new(egui::IconData::default())) // none of eframe's: window_icon_and_titlebar sets ours
        .with_min_inner_size([(980.0 * scale).min(w) / scale, (560.0 * scale).min(h) / scale]);
    match ui::app::saved_geometry(&cfg.geometry) {
        Some((gw, gh, gx, gy)) => vp
            .with_inner_size([gw as f32 / scale, gh as f32 / scale])
            .with_position([gx as f32 / scale, gy as f32 / scale]),
        None => {
            let x = wa.left as f32 + (wa_w - w) / 2.0;
            let y = wa.top as f32 + ((wa_h - h - title_h) / 2.0).max(0.0);
            vp.with_inner_size([w / scale, h / scale]).with_position([x / scale, y / scale])
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let arg = |k: &str| args.iter().position(|a| a == k).and_then(|i| args.get(i + 1)).cloned();
    let root = arg("--data").map_or_else(|| paths::base_dir().to_path_buf(), PathBuf::from);
    let dp = paths::DataPaths::new(&root);
    paths::migrate_old_names(&root);
    paths::set_log_path(dp.log.clone());
    paths::set_data_paths(dp.clone());
    let cfg = Config::load(&dp.config, &root);
    i18n::set_language(cfg.lang);
    if let Some(out) = arg("--ddocr-check") {
        // diagnosis without a window: does the DDOCR load on this PC?
        ddocr_check(Path::new(&out));
        return;
    }
    win::set_dpi_awareness();
    let app_id = win::wide("David.DDMRecorder");
    // SAFETY: valid NUL-terminated id. Taskbar: groups as DDMRecorder (with its icon).
    unsafe { windows_sys::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID(app_id.as_ptr()) };
    if !ui::single_instance(&dp.config) {
        if !ui::bring_existing_window() {
            let exe = std::env::current_exe().ok().and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_string())).unwrap_or_default();
            message_box(
                &trf(
                    "O {app} já está aberto, mas não achei a janela dele.\n\nAbra o Gerenciador de Tarefas (Ctrl+Shift+Esc), aba Detalhes, finalize o pythonw.exe e abra o {app} de novo.",
                    &[("app", APP_NAME)],
                )
                .replace("pythonw.exe", &exe),
            );
        }
        return;
    }
    let dark = match cfg.theme {
        Theme::Auto => ui::windows_uses_dark(),
        Theme::Light => false,
        Theme::Dark => true,
    };
    let pal = ui::Pal::new(dark, cfg.colorblind);
    let opts = eframe::NativeOptions { viewport: viewport(&cfg), ..Default::default() };
    let res = eframe::run_native(
        APP_NAME,
        opts,
        Box::new(move |cc| {
            let ctx = cc.egui_ctx.clone();
            ui::install_fonts(&ctx);
            ui::apply_theme(&ctx, &pal);
            let (tx, rx) = mpsc::channel();
            let wake = ctx.clone();
            let out = hooks::Outbox::new(tx, Arc::new(move || wake.request_repaint()));
            let hk = Arc::new(hooks::InputHooks::new(out.clone()));
            {
                let mut st = hk.lock();
                st.hotkeys_enabled = cfg.hotkeys_enabled;
                st.hotkeys = cfg.hotkeys.clone();
                st.clicks_only = cfg.clicks_only;
                st.min_move_ms = cfg.min_move_ms;
            }
            let mut alerts = Vec::new();
            if let Err(e) = hk.start() {
                let e = if e.is_empty() { "tempo esgotado".to_string() } else { e };
                alerts.push(trf("Não consegui instalar a captura de teclado e mouse.\n\n{v0}", &[("v0", &e)]));
            }
            let sh = ui::Shared {
                hooks: hk,
                ocr: Arc::new(ddocr::Ocr::default()),
                profiles: Arc::new(ddocr::Profiles::new(dp.profiles.clone())),
                pal,
                beep: cfg.beep,
                hwnd: 0,
                pick_msgs: Vec::new(),
                alerts: Vec::new(),
                want_ddocr: false,
                live_vars: Arc::new(Mutex::new(Vec::new())),
            };
            Ok(Box::new(ui::app::App::new(sh, cfg, rx, out, alerts)))
        }),
    );
    if let Err(e) = res {
        paths::log_error("inicialização", &e.to_string());
        message_box(&tr("Erro ao iniciar. Detalhes em txt\\errors.log."));
    }
}
