//! Options: side bar (General, Recording, Appearance, Hotkeys) and the card's blue band on each section.

use std::time::Duration;

use eframe::egui::{self, Color32, RichText, Sense, Stroke, vec2};

use super::ask::Confirm;
use super::ocr::{DdocrDownloadDialog, ProfilesDialog};
use super::{APP_NAME, APP_VERSION, COPYRIGHT, Done, Pal, Shared, band, muted, parse_int, windows_uses_dark};
use crate::config::{Config, Theme};
use crate::ddocr::{ddocr_status, ocr_language};
use crate::hooks::current_mods;
use crate::hotkeys::{Action, Hotkey, Hotkeys, VK_ESCAPE, is_modifier};
use crate::i18n::{Lang, tr, trf};
use crate::library::{TRASH_REMIND_COUNT, TRASH_REMIND_DAYS, to_recycle_bin, trash_items};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Section {
    General,
    Recording,
    Appearance,
    Hotkeys,
}

const SECTIONS: [Section; 4] = [Section::General, Section::Recording, Section::Appearance, Section::Hotkeys];

impl Section {
    fn name(self) -> String {
        match self {
            Section::General => tr("  Geral  ").trim().to_string(),
            Section::Recording => tr("Gravação"),
            Section::Appearance => tr("Aparência"),
            Section::Hotkeys => tr("  Atalhos  ").trim().to_string(),
        }
    }
}

/// What "Save" gives back.
pub struct OptionsResult {
    pub clicks_only: bool,
    pub min_move_ms: i64,
    pub minimize_on_button: bool,
    pub beep: bool,
    pub hotkeys: Hotkeys,
    pub lang: Lang,
    pub theme: Theme,
    pub colorblind: bool,
    pub trash_remind: bool,
}

enum Child {
    Profiles(Box<ProfilesDialog>),
    Download(Box<DdocrDownloadDialog>),
    EmptyTrash(Confirm),
}

pub struct OptionsDialog {
    sec: Section,
    clicks_only: bool,
    min_move: String,
    minimize: bool,
    beep: bool,
    hk: Hotkeys,
    capturing: Option<Action>,
    key_prev: [bool; 256],
    lang: Lang,
    theme: Theme,
    colorblind: bool,
    trash_remind: bool,
    flags: Option<[egui::TextureHandle; 2]>,
    child: Option<Child>,
}

/// Small rectangular flag, drawn pixel by pixel, with a thin outline.
fn make_flag(ctx: &egui::Context, lang: Lang) -> egui::TextureHandle {
    let (w, h) = (24usize, 16usize);
    let (cx, cy) = ((w as f32 - 1.0) / 2.0, (h as f32 - 1.0) / 2.0);
    let mut img = egui::ColorImage::filled([w, h], Color32::WHITE);
    for y in 0..h {
        for x in 0..w {
            let (fx, fy) = (x as f32, y as f32);
            let col = if x == 0 || x == w - 1 || y == 0 || y == h - 1 {
                "#7a7a7a"
            } else if lang == Lang::Pt {
                // Brazil
                if (fx - cx).hypot(fy - cy) <= h as f32 * 0.21 {
                    "#002776"
                } else if (fx - cx).abs() / (w as f32 * 0.40) + (fy - cy).abs() / (h as f32 * 0.36) <= 1.0 {
                    "#ffdf00"
                } else {
                    "#009c3b"
                }
            } else if fx < w as f32 * 0.45 && fy < h as f32 * 0.55 {
                // USA
                if (x + y) % 3 == 0 && x >= 2 && y >= 2 { "#ffffff" } else { "#3c3b6e" }
            } else if ((fy - 1.0) / ((h as f32 - 2.0) / 7.0)) as i32 % 2 == 0 {
                "#b22234"
            } else {
                "#ffffff"
            };
            img[(x, y)] = super::hex(col);
        }
    }
    ctx.load_texture(format!("flag_{}", lang.code()), img, egui::TextureOptions::NEAREST)
}

impl OptionsDialog {
    pub fn new(cfg: &Config) -> OptionsDialog {
        OptionsDialog {
            sec: Section::General,
            clicks_only: cfg.clicks_only,
            min_move: cfg.min_move_ms.to_string(),
            minimize: cfg.minimize_on_button,
            beep: cfg.beep,
            hk: cfg.hotkeys.clone(),
            capturing: None,
            key_prev: [true; 256],
            lang: cfg.lang,
            theme: cfg.theme,
            colorblind: cfg.colorblind,
            trash_remind: cfg.trash_remind,
            flags: None,
            child: None,
        }
    }

    /// While "Change" waits for a key: the key pressed now, with the modifiers held.
    fn capture(&mut self, ctx: &egui::Context) {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
        let Some(a) = self.capturing else {
            self.key_prev = [true; 256];
            return;
        };
        ctx.request_repaint_after(Duration::from_millis(30));
        let mut hit = None;
        for vk in 8u16..255 {
            // SAFETY: plain call.
            let down = unsafe { GetAsyncKeyState(i32::from(vk)) } as u16 & 0x8000 != 0;
            if down && !self.key_prev[vk as usize] && !is_modifier(vk) {
                hit = Some(vk);
            }
            self.key_prev[vk as usize] = down;
        }
        let Some(vk) = hit else { return };
        if vk == VK_ESCAPE && a != Action::Stop {
            self.capturing = None;
            return;
        }
        self.hk.set(a, Hotkey { vk, mods: current_mods() });
        self.capturing = None;
    }

    fn general(&mut self, ui: &mut egui::Ui, p: &Pal) {
        let flags = self.flags.get_or_insert_with(|| [make_flag(ui.ctx(), Lang::En), make_flag(ui.ctx(), Lang::Pt)]).clone();
        let flag = |l: Lang| if l == Lang::Pt { flags[1].id() } else { flags[0].id() };
        ui.horizontal(|ui| {
            ui.label("Idioma / Language:");
            ui.add(egui::Image::new((flag(self.lang), vec2(24.0, 16.0))));
            egui::ComboBox::from_id_salt("opt_lang").selected_text(self.lang.display_name()).width(170.0).show_ui(ui, |ui| {
                for l in Lang::ALL {
                    ui.horizontal(|ui| {
                        ui.add(egui::Image::new((flag(l), vec2(24.0, 16.0))));
                        if ui.selectable_label(self.lang == l, l.display_name()).clicked() {
                            self.lang = l;
                        }
                    });
                }
            });
        });
        ui.add_space(10.0);
        ui.checkbox(&mut self.minimize, tr("Minimizar o app ao gravar/reproduzir pelos botões"));
        ui.checkbox(&mut self.beep, tr("Som ao começar, salvar e descartar gravação e ao interromper a reprodução"));
        ui.add_space(8.0);
        let (n, d) = (TRASH_REMIND_COUNT.to_string(), TRASH_REMIND_DAYS.to_string());
        ui.checkbox(&mut self.trash_remind, trf("Lembrar de esvaziar a pasta macros\\trash (com {n} macros ou depois de {d} dias)", &[("n", &n), ("d", &d)]));
        ui.horizontal(|ui| {
            ui.add_space(22.0);
            muted(ui, p, &trf("Agora: {n} macro(s) excluída(s).", &[("n", &trash_items(&self_trash_dir()).len().to_string())]));
            if ui.button(tr("Esvaziar agora")).clicked() {
                self.child = Some(Child::EmptyTrash(Confirm::new("opt_trash", APP_NAME, String::new())));
            }
        });
    }

    fn recording(&mut self, ui: &mut egui::Ui, p: &Pal, sh: &mut Shared) {
        ui.label(tr("Gravação do mouse:"));
        ui.indent("rec_mode", |ui| {
            ui.radio_value(&mut self.clicks_only, false, tr("Trajeto completo do mouse (padrão)"));
            ui.radio_value(&mut self.clicks_only, true, tr("Só as posições dos cliques e da rolagem"));
        });
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            ui.label(tr("Intervalo mínimo entre movimentos gravados (ms):"));
            super::int_field(ui, &mut self.min_move, 60.0);
        });
        muted(ui, p, &tr("(10 = até 100 movimentos por segundo; maior = arquivo menor, trajeto menos fiel)"));
        ui.add_space(12.0);
        ui.label(tr("Leitura de texto na tela (OCR):"));
        let (base, langs) = ddocr_status();
        let ok = base && langs.contains(&ocr_language());
        ui.indent("ocr", |ui| {
            if ok {
                muted(ui, p, &trf("DDOCR (Tesseract), idioma {lang}: segue o idioma do app.", &[("lang", ocr_language())]));
            } else {
                ui.label(RichText::new(tr("O DDOCR não está instalado: ler texto, números, ícones e barras na tela não vai funcionar.")).color(p.bad_ink));
            }
            ui.add_space(6.0);
            if ui.button(tr("Perfis do DDOCR")).clicked() {
                self.child = Some(Child::Profiles(Box::new(ProfilesDialog::new("", sh))));
            }
            muted(ui, p, &tr("(o que você ensinou ao DDOCR sobre cada jogo)"));
            ui.add_space(6.0);
            let label = if ok { tr("Baixar outro idioma do DDOCR") } else { tr("Baixar o DDOCR") };
            if ui.button(label).clicked() {
                self.child = Some(Child::Download(Box::new(DdocrDownloadDialog::new(false))));
            }
        });
    }

    fn appearance(&mut self, ui: &mut egui::Ui, p: &Pal) {
        let now = if windows_uses_dark() { tr("escuro") } else { tr("claro") };
        ui.label(tr("Tema:"));
        ui.indent("theme", |ui| {
            ui.radio_value(&mut self.theme, Theme::Auto, trf("Igual ao Windows (agora: {mode})", &[("mode", &now)]));
            ui.radio_value(&mut self.theme, Theme::Light, tr("Claro"));
            ui.radio_value(&mut self.theme, Theme::Dark, tr("Escuro"));
        });
        ui.add_space(12.0);
        ui.checkbox(&mut self.colorblind, tr("Modo para daltonismo (cores da Color Universal Design, CUDO)"));
        ui.indent("cb", |ui| {
            muted(ui, p, &tr("Troca as cores que têm significado (gravando, grupos, verdadeiro/falso) por um conjunto\nque dá para distinguir em todos os tipos de daltonismo."));
        });
        ui.add_space(10.0);
        muted(ui, p, &tr("Vale quando o app reiniciar (ao salvar, ele pergunta se reinicia agora)."));
    }

    fn hotkeys(&mut self, ui: &mut egui::Ui, p: &Pal) {
        ui.label(tr("Clique em \"Alterar\" e aperte a tecla (pode usar Ctrl, Shift ou Alt junto)."));
        ui.add_space(6.0);
        egui::Grid::new("opt_hk").num_columns(3).spacing([8.0, 6.0]).show(ui, |ui| {
            for a in Action::ALL {
                ui.label(a.label() + ":");
                let text = if self.capturing == Some(a) {
                    tr("Aperte a tecla  ") + &if a == Action::Stop { tr("(clique fora cancela)") } else { tr("(Esc cancela)") }
                } else {
                    self.hk.get(a).name()
                };
                let mut shown = text;
                let r = ui.add_sized([200.0, 25.0], egui::TextEdit::singleline(&mut shown));
                if self.capturing == Some(a) && r.clicked_elsewhere() && !ui.ctx().input(|i| i.pointer.any_down()) {
                    // a click on the "Change" of another line also lands here; that one takes over next
                }
                if ui.button(tr("Alterar")).clicked() {
                    self.capturing = Some(a);
                    self.key_prev = [true; 256];
                }
                ui.end_row();
            }
        });
        ui.add_space(8.0);
        if ui.button(tr("Restaurar padrão")).clicked() {
            self.capturing = None;
            self.hk = Hotkeys::defaults();
        }
        ui.add_space(10.0);
        muted(ui, p, &tr("Valem com o app aberto, mesmo em outra janela (se \"Atalhos globais ligados\" estiver marcado).\nGravar: enquanto o app está parado, essa tecla não chega aos outros programas.\nSalvar e Descartar: só são capturadas durante a gravação.\nInterromper: só é capturado durante a reprodução (funciona mesmo com \"Atalhos globais\" desmarcado).\nCronômetros: valem com o app parado ou reproduzindo uma macro (na gravação, não).\nTeclado numérico: funciona com o Num Lock ligado ou desligado.\nNão podem ser usados: F1–F12 sozinhas (macros). Esc sozinho, só no Interromper."));
    }

    pub fn show(&mut self, ctx: &egui::Context, sh: &mut Shared) -> Done<OptionsResult> {
        let p = sh.pal.clone();
        self.capture(ctx);
        let (mut save, mut cancel) = (false, false);
        let m = egui::Modal::new(egui::Id::unique("options")).frame(egui::Frame::new().fill(p.bg).stroke(Stroke::new(1.0, p.line))).show(ctx, |ui| {
            egui::Frame::new().inner_margin(14).show(ui, |ui| {
                ui.horizontal_top(|ui| {
                    // side bar: the chosen section is a blue block (like the card's keys)
                    egui::Frame::new().fill(p.panel).stroke(Stroke::new(1.0, p.line)).show(ui, |ui| {
                        ui.set_min_height(470.0);
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 0.0;
                            for s in SECTIONS {
                                let on = s == self.sec;
                                let (rect, r) = ui.allocate_exact_size(vec2(150.0, 34.0), Sense::click());
                                let bg = if on { p.primary } else if r.hovered() { p.hover } else { p.panel };
                                ui.painter().rect_filled(rect, 0.0, bg);
                                ui.painter().text(
                                    rect.left_center() + vec2(16.0, 0.0),
                                    egui::Align2::LEFT_CENTER,
                                    s.name(),
                                    egui::FontId::proportional(14.0),
                                    if on { p.on_primary } else { p.ink },
                                );
                                if r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                                    self.sec = s;
                                }
                            }
                        });
                    });
                    ui.add_space(12.0);
                    egui::Frame::new().stroke(Stroke::new(1.0, p.line)).show(ui, |ui| {
                        ui.set_width(640.0);
                        ui.set_min_height(470.0);
                        // a Frame keeps the layout of its parent (here, side by side): the rows go down
                        ui.vertical(|ui| {
                            band(ui, &p, &self.sec.name());
                            egui::Frame::new().inner_margin(10).show(ui, |ui| match self.sec {
                                Section::General => self.general(ui, &p),
                                Section::Recording => self.recording(ui, &p, sh),
                                Section::Appearance => self.appearance(ui, &p),
                                Section::Hotkeys => self.hotkeys(ui, &p),
                            });
                        });
                    });
                });
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    muted(ui, &p, &format!("{APP_NAME} {APP_VERSION}  ·  {}", tr(COPYRIGHT)));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button(tr("Cancelar")).clicked() {
                            cancel = true;
                        }
                        if ui.button(tr("Salvar")).clicked() {
                            save = true;
                        }
                    });
                });
            });
        });
        let step = ctx.input_mut(|i| {
            let fwd = i.consume_key(egui::Modifiers::CTRL, egui::Key::Tab) || i.consume_key(egui::Modifiers::CTRL, egui::Key::PageDown);
            let back = i.consume_key(egui::Modifiers::CTRL | egui::Modifiers::SHIFT, egui::Key::Tab) || i.consume_key(egui::Modifiers::CTRL, egui::Key::PageUp);
            if fwd { 1 } else if back { -1 } else { 0 }
        });
        if step != 0 {
            let i = SECTIONS.iter().position(|s| *s == self.sec).unwrap_or(0) as i32;
            self.sec = SECTIONS[(i + step).rem_euclid(4) as usize];
        }
        self.show_child(ctx, sh);
        if m.should_close() && self.capturing.is_none() && self.child.is_none() {
            cancel = true;
        }
        if save {
            if let Err(e) = self.hk.check() {
                self.sec = Section::Hotkeys;
                sh.error(e);
                return Done::Open;
            }
            match parse_int(&self.min_move, &tr("Intervalo mínimo"), Some(0), Some(1000)) {
                Err(e) => sh.error(e),
                Ok(min_move_ms) => {
                    return Done::Ok(OptionsResult {
                        clicks_only: self.clicks_only,
                        min_move_ms,
                        minimize_on_button: self.minimize,
                        beep: self.beep,
                        hotkeys: self.hk.clone(),
                        lang: self.lang,
                        theme: self.theme,
                        colorblind: self.colorblind,
                        trash_remind: self.trash_remind,
                    });
                }
            }
        }
        if cancel { Done::Cancel } else { Done::Open }
    }

    fn show_child(&mut self, ctx: &egui::Context, sh: &mut Shared) {
        let p = sh.pal.clone();
        let close = match &mut self.child {
            None => false,
            Some(Child::Profiles(d)) => !matches!(d.show(ctx, sh), Done::Open),
            Some(Child::Download(d)) => !matches!(d.show(ctx, sh), Done::Open),
            Some(Child::EmptyTrash(d)) => {
                let files: Vec<_> = trash_items(&self_trash_dir()).into_iter().map(|(f, _)| f).collect();
                if files.is_empty() {
                    sh.alert(tr("A pasta macros\\trash já está vazia."));
                    true
                } else {
                    *d = Confirm::new("opt_trash", APP_NAME, trf("Mandar as {n} macro(s) excluída(s) para a Lixeira do Windows?", &[("n", &files.len().to_string())]));
                    match d.show(ctx, &p) {
                        Done::Open => false,
                        Done::Cancel => true,
                        Done::Ok(()) => {
                            if !to_recycle_bin(&files) {
                                sh.error(tr("Não consegui mandar tudo para a Lixeira do Windows. Abra a pasta e veja."));
                            }
                            true
                        }
                    }
                }
            }
        };
        if close {
            self.child = None;
        }
    }
}

/// macros\trash of the data folder in use.
fn self_trash_dir() -> std::path::PathBuf {
    crate::paths::data_paths().trash.clone()
}
