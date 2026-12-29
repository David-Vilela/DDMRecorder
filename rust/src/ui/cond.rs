//! Condition windows: "Compare image" (pixel colours), variable condition, and the print helper.

use std::time::{Duration, Instant};

use eframe::egui::{self, RichText, Sense, Stroke, StrokeKind, vec2};

use super::ocr::OcrRegionDialog;
use super::viewer::{ViewMode, Viewer, ViewerEvent, all_black};
use super::{Countdown, Done, Later, Pal, Shared, chip, combo, modal, muted, parse_int};
use crate::ddocr::Region;
use crate::hooks::Msg;
use crate::hotkeys::Action;
use crate::i18n::{tr, trf};
use crate::imaging::rgb_hex;
use crate::macros::{Cond, CondDetail, CondKind, CondOp, MAX_PIXELS, Pixel, Senses, VarOp, eval_cond};
use crate::win::{Bgra, Sound, cursor_pos, screen_capture, screen_colors};

/// "Print em 3 s": counts 3 s (time to go back to the game), hides the app's windows, prints the
/// whole screen and shows it in the viewer.
pub struct PrintShot {
    id: String,
    mode: ViewMode,
    cd: Option<Countdown>,
    job: Option<Later<Option<(i32, i32, Bgra)>>>,
    pub viewer: Option<Viewer>,
}

impl PrintShot {
    pub fn new(id: &str, mode: ViewMode) -> PrintShot {
        PrintShot { id: id.into(), mode, cd: None, job: None, viewer: None }
    }

    pub fn busy(&self) -> bool {
        self.cd.is_some() || self.job.is_some()
    }

    pub fn start(&mut self) {
        if !self.busy() {
            self.cd = Some(Countdown::start());
        }
    }

    /// Button text ("Print em 3 s" or the countdown).
    pub fn label(&self, ctx: &egui::Context, idle: &str) -> String {
        match &self.cd {
            Some(c) => c.left(ctx).map_or_else(|| idle.to_string(), |n| trf("Print em {remaining} s", &[("remaining", &n.to_string())])),
            None => idle.to_string(),
        }
    }

    pub fn poll(&mut self, ctx: &egui::Context, sh: &mut Shared) {
        if let Some(c) = self.cd {
            let left = c.left(ctx);
            if let Some(v) = &mut self.viewer {
                v.reprint_label = left.map(|n| trf("Print em {remaining} s", &[("remaining", &n.to_string())]));
            }
            if left.is_none() {
                self.cd = None;
                self.job = Some(Later::hidden(ctx, screen_capture)); // no window of the app in the print
            }
        }
        if let Some(shot) = self.job.as_ref().and_then(Later::take) {
            self.job = None;
            if let Some(v) = &mut self.viewer {
                v.reprint_label = None;
            }
            match shot {
                None => sh.alert(tr("Não consegui tirar o print da tela.")),
                Some(shot) => {
                    if all_black(&shot.2) {
                        sh.alert(tr("O print saiu todo preto. Isso acontece com jogos em tela cheia exclusiva:\ntroque o jogo para \"janela sem bordas\" (ou \"tela cheia em janela\") e tente de novo."));
                    }
                    sh.beep(Sound::Start);
                    match &mut self.viewer {
                        Some(v) => v.set_shot(shot),
                        None => self.viewer = Some(Viewer::new(&self.id, self.mode, shot)),
                    }
                }
            }
        }
    }

    pub fn show(&mut self, ctx: &egui::Context, p: &Pal, pixels: &[Pixel], region: Option<Region>) -> ViewerEvent {
        let Some(v) = &mut self.viewer else { return ViewerEvent::None };
        match v.show(ctx, p, pixels, region) {
            ViewerEvent::Close => {
                self.viewer = None;
                ViewerEvent::None
            }
            ViewerEvent::Reprint => {
                self.start();
                ViewerEvent::None
            }
            e => e,
        }
    }
}

struct Colors<'a>(&'a [Option<(u8, u8, u8)>]);

impl Senses for Colors<'_> {
    fn colors(&self, _: &[(i32, i32)]) -> Vec<Option<(u8, u8, u8)>> {
        self.0.to_vec()
    }
    fn read_text(&self, _: &Region, _: Option<&str>) -> Option<String> {
        None
    }
    fn var(&self, _: &str) -> String {
        String::new()
    }
}

/// "Compare image": list of pixels (position + colour) and how to combine them. Main way: with this
/// window open, put the mouse on the point and press the Record hotkey.
pub struct ImageCondDialog {
    pixels: Vec<Pixel>,
    op: CondOp,
    tol: String,
    old_tol: i64,
    selected: Vec<usize>,
    shot: PrintShot,
    cap: Option<Countdown>,
    next_tick: Instant,
    mouse: (i32, i32, Option<(u8, u8, u8)>),
    now: Vec<Option<(u8, u8, u8)>>,
}

impl ImageCondDialog {
    pub fn new(cond: &Cond) -> ImageCondDialog {
        let (op, tol, pixels) = match cond {
            Cond::Image { op, tol, pixels } => (*op, *tol, pixels.clone()),
            _ => (CondOp::And, 8, Vec::new()),
        };
        ImageCondDialog {
            pixels,
            op,
            tol: tol.to_string(),
            old_tol: tol,
            selected: Vec::new(),
            shot: PrintShot::new("print_pixels", ViewMode::Pixel),
            cap: None,
            next_tick: Instant::now(),
            mouse: (0, 0, None),
            now: Vec::new(),
        }
    }

    fn current(&self) -> Cond {
        let tol = parse_int(&self.tol, &tr("Tolerância"), Some(0), Some(255)).unwrap_or(self.old_tol);
        Cond::Image { op: self.op, tol, pixels: self.pixels.clone() }
    }

    fn add_pixel(&mut self, sh: &mut Shared, x: i32, y: i32, color: String) {
        if self.pixels.len() >= MAX_PIXELS {
            sh.alert(trf("Máximo de {MAX_PIXELS} pixels.", &[("MAX_PIXELS", &MAX_PIXELS.to_string())]));
            return;
        }
        self.pixels.push(Pixel { x, y, color });
        self.selected = vec![self.pixels.len() - 1];
        sh.beep(Sound::Start);
    }

    fn add_from_cursor(&mut self, sh: &mut Shared) {
        if self.pixels.len() >= MAX_PIXELS {
            sh.alert(trf("Máximo de {MAX_PIXELS} pixels.", &[("MAX_PIXELS", &MAX_PIXELS.to_string())]));
            return;
        }
        let (x, y) = cursor_pos();
        match screen_colors(&[(x, y)])[0] {
            Some(c) => self.add_pixel(sh, x, y, rgb_hex(c)),
            None => sh.alert(tr("Não consegui ler a cor nesse ponto da tela.")),
        }
    }

    pub fn show(&mut self, ctx: &egui::Context, sh: &mut Shared) -> Done<Cond> {
        sh.hooks.lock().pick_mode = true;
        let p = sh.pal.clone();
        // 4× per second: mouse position/colour and whether each pixel matches now
        if Instant::now() >= self.next_tick {
            let t0 = Instant::now();
            let (x, y) = cursor_pos();
            let mut pts: Vec<(i32, i32)> = self.pixels.iter().map(|px| (px.x, px.y)).collect();
            pts.push((x, y));
            let cols = screen_colors(&pts); // one screen read per update
            self.mouse = (x, y, cols.last().copied().flatten());
            self.now = cols[..cols.len() - 1].to_vec();
            // if reading the screen got slow (heavy game), update less often
            self.next_tick = Instant::now() + Duration::from_millis(250).max(t0.elapsed() * 4);
        }
        ctx.request_repaint_after(Duration::from_millis(250));
        let mut result = Done::Open;
        for m in std::mem::take(&mut sh.pick_msgs) {
            match m {
                Msg::PickPixel => self.add_from_cursor(sh),
                Msg::PickSave => result = self.apply().map_or_else(|e| { sh.error(e); Done::Open }, Done::Ok),
                Msg::PickCancel => result = Done::Cancel,
                _ => {}
            }
        }
        if let Some(c) = self.cap
            && c.left(ctx).is_none() {
                self.cap = None;
                self.add_from_cursor(sh);
            }
        self.shot.poll(ctx, sh);
        let (rk, sk, dk) = (sh.hk_name(Action::Record), sh.hk_name(Action::Save), sh.hk_name(Action::Discard));
        let (cur, hits) = {
            let c = self.current();
            let (res, det) = eval_cond(&c, &Colors(&self.now));
            (res, if let CondDetail::Pixels(h) = det { h } else { Vec::new() })
        };
        let save_label = trf("Salvar ({sk})", &[("sk", &sk)]);
        let ((), ok, cancel) = modal(ctx, &p, "image_cond", &tr("Comparar imagem (cor de pixels na tela)"), 660.0, Some(&save_label), |ui| {
            ui.label(trf("Ponha o mouse em cima do ponto (no jogo ou programa) e aperte {rk}: o app guarda a posição\ne a cor daquele pixel. Pode adicionar vários. A condição é checada na hora em que o passo roda.", &[("rk", &rk)]));
            ui.add_space(6.0);
            egui::Frame::new().stroke(Stroke::new(1.0, p.line)).fill(p.panel).inner_margin(egui::Margin::symmetric(10, 6)).show(ui, |ui| {
                ui.set_min_size(vec2(ui.available_width(), 140.0));
                egui::ScrollArea::vertical().max_height(170.0).show(ui, |ui| {
                    egui::Grid::new("px_grid").num_columns(5).striped(false).min_col_width(60.0).spacing([18.0, 4.0]).show(ui, |ui| {
                        for h in ["#", "X", "Y", &tr("Cor guardada"), &tr("Agora na tela")] {
                            ui.label(RichText::new(h).strong().color(p.head_ink));
                        }
                        ui.end_row();
                        for (i, px) in self.pixels.iter().enumerate() {
                            let sel = self.selected.contains(&i);
                            ui.horizontal(|ui| {
                                let (r, _) = ui.allocate_exact_size(vec2(18.0, 12.0), Sense::hover());
                                ui.painter().rect_filled(r, 0.0, super::hex(&px.color));
                                if ui.selectable_label(sel, format!(" {}", i + 1)).clicked() {
                                    if ui.input(|i| i.modifiers.ctrl) {
                                        if sel { self.selected.retain(|&s| s != i) } else { self.selected.push(i) }
                                    } else {
                                        self.selected = vec![i];
                                    }
                                }
                            });
                            ui.label(px.x.to_string());
                            ui.label(px.y.to_string());
                            ui.label(&px.color);
                            let h = hits.get(i).copied().unwrap_or(false);
                            let n = self.now.get(i).copied().flatten().map_or("—".to_string(), rgb_hex);
                            let t = if h { tr("✓ bate  ") } else { tr("✗ não bate  ") } + &n;
                            ui.label(RichText::new(t).color(if h { p.hit } else { p.miss }));
                            ui.end_row();
                        }
                    });
                });
            });
            ui.horizontal_wrapped(|ui| {
                if ui.button(trf("Adicionar pixel do mouse ({rk})", &[("rk", &rk)])).clicked() {
                    self.add_from_cursor(sh);
                }
                let cap_label = match &self.cap {
                    Some(c) => c.left(ui.ctx()).map_or_else(|| tr("Adicionar em 3 s"), |n| trf("Posicione o mouse: {remaining}", &[("remaining", &n.to_string())])),
                    None => tr("Adicionar em 3 s"),
                };
                if ui.add_enabled(self.cap.is_none(), egui::Button::new(cap_label)).clicked() {
                    self.cap = Some(Countdown::start());
                }
                let shot_label = self.shot.label(ui.ctx(), &tr("Print em 3 s"));
                if ui.add_enabled(!self.shot.busy(), egui::Button::new(shot_label)).clicked() {
                    self.shot.start();
                }
                if ui.button(tr("Pegar a cor de novo")).clicked() {
                    if self.selected.is_empty() {
                        sh.alert(tr("Selecione na lista o(s) pixel(s) para pegar a cor atual da tela."));
                    } else {
                        let mut sel = self.selected.clone();
                        sel.sort_unstable();
                        let cols = screen_colors(&sel.iter().map(|&i| (self.pixels[i].x, self.pixels[i].y)).collect::<Vec<_>>());
                        for (i, c) in sel.iter().zip(cols) {
                            if let Some(c) = c {
                                self.pixels[*i].color = rgb_hex(c);
                            }
                        }
                    }
                }
                if ui.button(tr("Remover")).clicked() || ui.input(|i| i.key_pressed(egui::Key::Delete)) {
                    let mut sel = std::mem::take(&mut self.selected);
                    sel.sort_unstable_by(|a, b| b.cmp(a));
                    for i in sel {
                        if i < self.pixels.len() {
                            self.pixels.remove(i);
                        }
                    }
                }
            });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let (x, y, c) = self.mouse;
                let ct = c.map_or("—".to_string(), rgb_hex);
                ui.label(trf("Mouse agora:  X {x}   Y {y}   cor {ctext}", &[("x", &x.to_string()), ("y", &y.to_string()), ("ctext", &ct)]));
                if let Some(c) = c {
                    let (r, _) = ui.allocate_exact_size(vec2(22.0, 14.0), Sense::hover());
                    ui.painter().rect_filled(r, 0.0, egui::Color32::from_rgb(c.0, c.1, c.2));
                    ui.painter().rect_stroke(r, 0.0, Stroke::new(1.0, p.ink), StrokeKind::Inside);
                }
            });
            egui::Grid::new("img_opts").num_columns(2).show(ui, |ui| {
                ui.label(tr("Combinar:"));
                let items: Vec<(CondOp, String)> = CondOp::ALL.iter().map(|o| (*o, o.label())).collect();
                combo(ui, "img_op", &mut self.op, &items, 360.0);
                ui.end_row();
                ui.label(tr("Tolerância de cor:"));
                ui.horizontal(|ui| {
                    super::int_field(ui, &mut self.tol, 50.0);
                    muted(ui, &p, &tr("(0 = cor exata; 8 = aceita pequenas variações de luz; máx. 255)"));
                });
                ui.end_row();
            });
            ui.add_space(6.0);
            if self.pixels.is_empty() {
                chip(ui, p.chip_bg, p.ink2, &tr("Resultado agora: FALSO (nenhum pixel na lista)"));
            } else {
                let t = tr("Resultado agora: ") + &if cur { tr("VERDADEIRO — entra no bloco (ou repete)") } else { tr("FALSO — pula o bloco (ou sai da repetição)") };
                chip(ui, if cur { p.ok_bg } else { p.info_bg }, if cur { p.ok_ink } else { p.info_ink }, &t);
            }
            ui.add_space(4.0);
            ui.label(RichText::new(trf("Terminou?  {sk} = salvar e fechar     {dk} = cancelar     (funcionam com o jogo na frente)", &[("sk", &sk), ("dk", &dk)])).color(p.link).strong());
        });
        let px = self.pixels.clone();
        match self.shot.show(ctx, &p, &px, None) {
            ViewerEvent::AddPixel(x, y, c) => self.add_pixel(sh, x, y, c),
            ViewerEvent::RemovePixel(i)
                if i < self.pixels.len() => {
                    self.pixels.remove(i);
                    self.selected.clear();
                    sh.beep(Sound::Discard);
                }
            _ => {}
        }
        if ok {
            match self.apply() {
                Ok(c) => result = Done::Ok(c),
                Err(e) => sh.error(e),
            }
        } else if cancel {
            result = Done::Cancel;
        }
        if !matches!(result, Done::Open) {
            sh.hooks.lock().pick_mode = false;
        }
        result
    }

    fn apply(&self) -> Result<Cond, String> {
        parse_int(&self.tol, &tr("Tolerância"), Some(0), Some(255))?;
        Ok(self.current())
    }
}

/// Variable condition: name, comparison and value.
pub struct VarCondDialog {
    name: String,
    op: VarOp,
    value: String,
    names: Vec<String>,
}

impl VarCondDialog {
    pub fn new(cond: &Cond, names: &[String]) -> VarCondDialog {
        let (name, op, value) = match cond {
            Cond::Var { name, op, value } => (name.clone(), *op, value.clone()),
            _ => (String::new(), VarOp::Eq, String::new()),
        };
        let name = if name.is_empty() { names.first().cloned().unwrap_or_default() } else { name };
        VarCondDialog { name, op, value, names: names.to_vec() }
    }

    pub fn show(&mut self, ctx: &egui::Context, sh: &mut Shared) -> Done<Cond> {
        let p = sh.pal.clone();
        let ((), ok, cancel) = modal(ctx, &p, "var_cond", &tr("Condição de variável"), 460.0, Some("OK"), |ui| {
            egui::Grid::new("var_cond_g").num_columns(2).show(ui, |ui| {
                ui.label(tr("Variável:"));
                name_combo(ui, "vc_name", &mut self.name, &self.names);
                ui.end_row();
                ui.label(tr("Comparação:"));
                let items: Vec<(VarOp, String)> = VarOp::ALL.iter().map(|o| (*o, o.label())).collect();
                combo(ui, "vc_op", &mut self.op, &items, 90.0);
                ui.end_row();
                ui.label(tr("Valor:"));
                ui.add(egui::TextEdit::singleline(&mut self.value).desired_width(200.0));
                ui.end_row();
            });
            ui.add_space(8.0);
            muted(ui, &p, &tr("Valor numérico: compara como número (de um texto lido da tela, usa o primeiro número). Texto: = e ≠ não diferenciam maiúsculas nem acentos; \"contém\" procura o valor dentro da variável. Variável que ainda não recebeu valor vale \"\" (vazio)."));
        });
        if ok {
            let name: String = self.name.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(40).collect();
            if name.is_empty() {
                sh.error(tr("Dê um nome à variável."));
                return Done::Open;
            }
            return Done::Ok(Cond::Var { name, op: self.op, value: self.value.trim().to_string() });
        }
        if cancel { Done::Cancel } else { Done::Open }
    }
}

/// Editable name with a list of the macro's names (like the Tk Combobox).
pub fn name_combo(ui: &mut egui::Ui, id: &str, name: &mut String, names: &[String]) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.add(egui::TextEdit::singleline(name).desired_width(170.0));
        if !names.is_empty() {
            egui::ComboBox::from_id_salt(id).selected_text("").width(18.0).show_ui(ui, |ui| {
                for n in names {
                    if ui.selectable_label(n == name, n).clicked() {
                        *name = n.clone();
                    }
                }
            });
        }
    });
}

/// The right window for the kind of condition.
pub enum CondDialog {
    Image(Box<ImageCondDialog>),
    Text(Box<OcrRegionDialog>),
    Var(VarCondDialog),
}

impl CondDialog {
    pub fn open(cond: &Cond, var_names: &[String], sh: &mut Shared) -> CondDialog {
        match cond {
            Cond::Text { region, .. } => {
                super::ocr::need_ddocr(sh, true);
                CondDialog::Text(Box::new(OcrRegionDialog::new(*region, Some(cond.clone()), false, None, sh)))
            }
            Cond::Var { .. } => CondDialog::Var(VarCondDialog::new(cond, var_names)),
            Cond::Image { .. } => CondDialog::Image(Box::new(ImageCondDialog::new(cond))),
        }
    }

    pub fn show(&mut self, ctx: &egui::Context, sh: &mut Shared) -> Done<Cond> {
        match self {
            CondDialog::Image(d) => d.show(ctx, sh),
            CondDialog::Var(d) => d.show(ctx, sh),
            CondDialog::Text(d) => match d.show(ctx, sh) {
                Done::Ok(super::ocr::RegionResult::Cond(c)) => Done::Ok(c),
                Done::Ok(_) => Done::Cancel,
                Done::Open => Done::Open,
                Done::Cancel => Done::Cancel,
            },
        }
    }
}

/// Text/variable condition not filled in yet: the error for the OK button.
pub fn check_cond_ready(c: &Cond) -> Result<(), String> {
    match c {
        Cond::Text { region, text, .. } if !region.chosen() || text.is_empty() => Err(tr("Escolha a região e o texto da condição (Editar condição).")),
        Cond::Var { name, .. } if name.is_empty() => Err(tr("Escolha a variável da condição (Editar condição).")),
        _ => Ok(()),
    }
}

pub fn kind_items() -> Vec<(CondKind, String)> {
    CondKind::ALL.iter().map(|k| (*k, k.label())).collect()
}
