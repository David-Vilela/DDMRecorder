//! Reading the screen: text region (OCR), teach the DDOCR, pick a part of the text, DDOCR download,
//! DDOCR profiles, icons / bar.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use eframe::egui::{self, Color32, RichText, Sense, Stroke, StrokeKind, text::LayoutJob, vec2};

use super::ask::{AskText, Confirm};
use super::cond::PrintShot;
use super::viewer::{ViewMode, ViewerEvent};
use super::{Countdown, Done, Later, Pal, Shared, chip, combo, modal, muted, parse_int, texture};
use crate::ddocr::{
    DDOCR_LANGS, DDOCR_URL, DownloadEnd, DownloadProgress, Profile, Region, Report, ddocr_sizes, ddocr_status, download_packages,
    fmt_mb, ocr_language, train_profile, training_report,
};
use crate::i18n::{tr, trf};
use crate::imaging::{Look, color_mask, count_icons, read_image_value, rgb_hex, runs};
use crate::macros::{Cond, normalize_profile_name};
use crate::text::{
    LINE_MARK, PICK_CLOSE, PICK_OPEN, RunKind, diff_runs, from_marked, marked_from_pick, pick_from_marked, pick_summary, pick_text,
    to_marked,
};
use crate::win::{Bgra, grab_region};

pub const FUZZY_LABELS: [&str; 4] = ["Não (texto exato)", "Pouco (quase igual)", "Médio", "Muito (bem diferente)"];

/// Before reading the screen: if the DDOCR (or the app's language, for text) is missing, asks to
/// show the download window. True if reading works now.
pub fn need_ddocr(sh: &mut Shared, text: bool) -> bool {
    let (base, langs) = ddocr_status();
    let ok = base && (!text || langs.contains(&ocr_language()));
    if !ok {
        sh.want_ddocr = true;
    }
    ok
}

/// "Testar agora": 3 s to go back to the game, then runs the job with the app's windows hidden.
pub struct Tester<T> {
    cd: Option<Countdown>,
    job: Option<Later<T>>,
}

impl<T: Send + 'static> Tester<T> {
    pub fn new() -> Tester<T> {
        Tester { cd: None, job: None }
    }

    pub fn busy(&self) -> bool {
        self.cd.is_some() || self.job.is_some()
    }

    pub fn start(&mut self) {
        if !self.busy() {
            self.cd = Some(Countdown::start());
        }
    }

    pub fn label(&self, ctx: &egui::Context) -> String {
        match self.cd.and_then(|c| c.left(ctx)) {
            Some(n) => trf("Testando em {remaining} s", &[("remaining", &n.to_string())]),
            None => tr("Testar agora"),
        }
    }

    /// True once: time to call run().
    pub fn due(&mut self, ctx: &egui::Context) -> bool {
        if let Some(c) = self.cd
            && c.left(ctx).is_none() {
                self.cd = None;
                return true;
            }
        false
    }

    pub fn run(&mut self, ctx: &egui::Context, f: impl FnOnce() -> T + Send + 'static) {
        self.job = Some(Later::hidden(ctx, f));
    }

    pub fn take(&mut self) -> Option<T> {
        let v = self.job.as_ref().and_then(Later::take);
        if v.is_some() {
            self.job = None;
        }
        v
    }
}

/// X, Y, width, height typed by the user.
pub struct RegionFields {
    x: String,
    y: String,
    w: String,
    h: String,
}

impl RegionFields {
    pub fn new(r: Region) -> RegionFields {
        RegionFields { x: r.x.to_string(), y: r.y.to_string(), w: r.w.to_string(), h: r.h.to_string() }
    }

    pub fn get(&self) -> Option<Region> {
        let n = |s: &String| s.trim().parse::<i32>().ok();
        Some(Region { x: n(&self.x)?, y: n(&self.y)?, w: n(&self.w)?.max(0), h: n(&self.h)?.max(0) })
    }

    pub fn set(&mut self, r: Region) {
        *self = RegionFields::new(r);
    }

    pub fn ui(&mut self, ui: &mut egui::Ui) -> bool {
        let mut changed = false;
        ui.horizontal(|ui| {
            for (label, s) in [("X:".to_string(), &mut self.x), ("Y:".to_string(), &mut self.y), (tr("Largura:"), &mut self.w), (tr("Altura:"), &mut self.h)] {
                ui.label(label);
                changed |= ui.add(egui::TextEdit::singleline(s).desired_width(56.0)).changed();
                ui.add_space(6.0);
            }
        });
        changed
    }

    /// The region for OK: an error if width or height is 0.
    pub fn checked(&self) -> Result<Region, String> {
        let r = self.get().ok_or_else(|| tr("Escolha a região (largura e altura maiores que 0)."))?;
        if r.w <= 0 || r.h <= 0 {
            return Err(tr("Escolha a região (largura e altura maiores que 0)."));
        }
        Ok(r)
    }
}

/// Chip text and colours.
#[derive(Clone)]
pub struct Status {
    pub text: String,
    pub kind: Tone,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Plain,
    Info,
    Ok,
    Bad,
}

impl Status {
    pub fn new(text: impl Into<String>, kind: Tone) -> Status {
        Status { text: text.into(), kind }
    }

    pub fn show(&self, ui: &mut egui::Ui, p: &Pal) {
        let (bg, ink) = match self.kind {
            Tone::Plain => (p.chip_bg, p.ink2),
            Tone::Info => (p.info_bg, p.info_ink),
            Tone::Ok => (p.ok_bg, p.ok_ink),
            Tone::Bad => (p.bad_bg, p.bad_ink),
        };
        chip(ui, bg, ink, &self.text);
    }
}

/// An image you can click on: enlarges a small one (up to 8×), reduces a big one. Returns the pixel clicked.
pub fn clickable_image(ui: &mut egui::Ui, p: &Pal, tex: &egui::TextureHandle, img: &Bgra, max_w: f32, max_h: f32) -> Option<(usize, usize)> {
    let (w, h) = (img.w.max(1) as f32, img.h.max(1) as f32);
    let k = ((max_w / w).floor().min((max_h / h).floor())).clamp(1.0, 8.0);
    let k = if k > 1.0 { k } else { 1.0 / (w / max_w).max(h / max_h).ceil().max(1.0) };
    let ppp = ui.ctx().pixels_per_point();
    let size = vec2(w * k / ppp, h * k / ppp);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    ui.painter().image(tex.id(), rect, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
    ui.painter().rect_stroke(rect, 0.0, Stroke::new(1.0, p.line), StrokeKind::Outside);
    let resp = resp.on_hover_cursor(egui::CursorIcon::Crosshair);
    if resp.clicked() {
        let pos = resp.interact_pointer_pos()?;
        let x = ((pos.x - rect.min.x) * ppp / k) as usize;
        let y = ((pos.y - rect.min.y) * ppp / k) as usize;
        return (x < img.w && y < img.h).then_some((x, y));
    }
    None
}

pub fn swatch(ui: &mut egui::Ui, p: &Pal, col: Option<&str>) {
    let (r, _) = ui.allocate_exact_size(vec2(24.0, 16.0), Sense::hover());
    ui.painter().rect_filled(r, 0.0, col.map_or(p.panel, super::hex));
    ui.painter().rect_stroke(r, 0.0, Stroke::new(1.0, p.ink), StrokeKind::Inside);
}

/// Profile names for a combo: "" = Default.
pub fn profile_items(sh: &Shared) -> Vec<(String, String)> {
    let mut v = vec![(String::new(), tr("Padrão (automático)"))];
    v.extend(sh.profiles.list().into_iter().map(|n| (n.clone(), n)));
    v
}

/// The training of a profile, in a thread (the Tesseract takes a while).
pub struct Training {
    prog: Arc<(AtomicUsize, AtomicUsize)>,
    stop: Arc<AtomicBool>,
    job: Later<(Profile, Result<Report, String>)>,
}

impl Training {
    pub fn start(ctx: &egui::Context, sh: &Shared, mut prof: Profile) -> Training {
        let prog = Arc::new((AtomicUsize::new(0), AtomicUsize::new(1)));
        let stop = Arc::new(AtomicBool::new(false));
        let (ocr, profiles, pr, st) = (Arc::clone(&sh.ocr), Arc::clone(&sh.profiles), Arc::clone(&prog), Arc::clone(&stop));
        let job = Later::spawn(ctx, move || {
            let samples = profiles.samples(&prof);
            let rep = train_profile(
                &mut prof,
                &samples,
                ocr.as_ref(),
                &|i, n| {
                    pr.0.store(i, Ordering::Relaxed);
                    pr.1.store(n.max(1), Ordering::Relaxed);
                },
                &st,
            );
            (prof, rep)
        });
        Training { prog, stop, job }
    }

    pub fn pct(&self, ctx: &egui::Context) -> usize {
        ctx.request_repaint_after(Duration::from_millis(150));
        100 * self.prog.0.load(Ordering::Relaxed) / self.prog.1.load(Ordering::Relaxed).max(1)
    }

    pub fn take(&self) -> Option<(Profile, Result<Report, String>)> {
        self.job.take()
    }
}

impl Drop for Training {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn diff_job(p: &Pal, parts: &[(String, RunKind)]) -> LayoutJob {
    let mut job = LayoutJob::default();
    let font = egui::FontId::proportional(14.0);
    for (s, k) in parts {
        let mut f = egui::TextFormat { font_id: font.clone(), color: p.ink, ..Default::default() };
        match k {
            RunKind::Same => {}
            RunKind::Deleted => {
                f.background = p.bad_bg;
                f.color = p.bad_ink;
                f.strikethrough = Stroke::new(1.0, p.bad_ink);
            }
            RunKind::Inserted => {
                f.background = p.ok_bg;
                f.color = p.ok_ink;
            }
        }
        job.append(s, 0.0, f);
    }
    job
}

// ------------------------------------------------------------------ text region (OCR)

pub enum RegionResult {
    Cond(Cond),
    Region { region: Region, profile: Option<String> },
}

enum RegionChild {
    Teach(Box<TeachDialog>),
    Profiles(Box<ProfilesDialog>),
}

type ReadJob = (Option<Bgra>, Option<String>, String);

/// Region of the screen + text: for a text condition (is_cond) or for the "read variable" step.
pub struct OcrRegionDialog {
    is_cond: bool,
    digits: bool,
    fields: RegionFields,
    profile: String,
    text: String,
    not: bool,
    fuzzy: u8,
    status: Status,
    last: Option<(Bgra, Option<String>)>,
    shot: PrintShot,
    test: Tester<ReadJob>,
    child: Option<RegionChild>,
}

impl OcrRegionDialog {
    pub fn new(region: Region, cond: Option<Cond>, digits: bool, profile: Option<String>, sh: &Shared) -> OcrRegionDialog {
        let mut d = OcrRegionDialog {
            is_cond: cond.is_some(),
            digits,
            fields: RegionFields::new(region),
            profile: profile.unwrap_or_default(),
            text: String::new(),
            not: false,
            fuzzy: 0,
            status: Status::new(tr("Clique em \"Testar agora\" para ver o que o OCR lê na região."), Tone::Plain),
            last: None,
            shot: PrintShot::new("print_region", ViewMode::Region),
            test: Tester::new(),
            child: None,
        };
        if let Some(Cond::Text { text, not, profile, fuzzy, .. }) = cond {
            d.text = text;
            d.not = not;
            d.profile = profile.unwrap_or_default();
            d.fuzzy = fuzzy.unwrap_or(0);
        }
        if !sh.profiles.list().contains(&d.profile) {
            d.profile.clear();
        }
        sh.ocr.warm_up();
        d
    }

    fn profile(&self) -> Option<String> {
        (!self.profile.is_empty()).then(|| self.profile.clone())
    }

    fn cond(&self) -> Cond {
        Cond::Text {
            region: self.fields.get().unwrap_or_default(),
            text: self.text.trim().to_string(),
            not: self.not,
            profile: self.profile(),
            fuzzy: (self.fuzzy > 0).then_some(self.fuzzy),
        }
    }

    pub fn show(&mut self, ctx: &egui::Context, sh: &mut Shared) -> Done<RegionResult> {
        let p = sh.pal.clone();
        self.shot.poll(ctx, sh);
        if self.test.due(ctx)
            && let Some(r) = self.fields.get() {
                let (ocr, profiles, prof, digits) = (Arc::clone(&sh.ocr), Arc::clone(&sh.profiles), self.profile(), self.digits);
                self.test.run(ctx, move || {
                    let g = grab_region(r.x, r.y, r.w, r.h);
                    let pr = prof.as_deref().and_then(|n| profiles.load(n));
                    let got = g.as_ref().and_then(|g| ocr.read(g, pr.as_deref(), digits));
                    let err = if g.is_none() { tr("não consegui ler essa região da tela") } else { ocr.error() };
                    (g, got, err)
                });
            }
        if let Some((g, got, err)) = self.test.take() {
            self.last = g.map(|g| (g, got.clone()));
            self.status = match got {
                None => Status::new(trf("O OCR não funcionou: {e}", &[("e", if err.is_empty() { "?" } else { &err })]), Tone::Bad),
                Some(got) => {
                    let shown = if got.trim().is_empty() { tr("(nada)") } else { got.split('\n').collect::<Vec<_>>().join(" / ") };
                    let read = trf("Lido agora: {t}", &[("t", &shown)]);
                    if self.is_cond {
                        let res = crate::text::text_found(&got, &self.text, self.fuzzy) != self.not;
                        let t = read + "\n" + &if res { tr("Resultado: VERDADEIRO — entra no bloco") } else { tr("Resultado: FALSO — pula o bloco") };
                        Status::new(t, if res { Tone::Ok } else { Tone::Info })
                    } else {
                        Status::new(read, Tone::Info)
                    }
                }
            };
        }
        let title = if self.is_cond {
            tr("Texto na tela (OCR)")
        } else if self.digits {
            tr("Ler números da tela (OCR)")
        } else {
            tr("Ler texto da tela (OCR)")
        };
        let items = profile_items(sh);
        let ((), ok, cancel) = modal(ctx, &p, "ocr_region", &title, Some("OK"), |ui| {
            ui.set_max_width(580.0);
            ui.label(if self.is_cond {
                tr("Marque a região da tela onde o texto aparece: clique em \"Print em 3 s\", volte para o jogo e, no print, arraste um retângulo em volta do lugar do texto (com uma folga). A condição é verdadeira quando o texto procurado aparece dentro da região.")
            } else {
                tr("Marque a região da tela de onde ler o texto (ex.: o número de vida ou de moedas): clique em \"Print em 3 s\", volte para o jogo e, no print, arraste um retângulo em volta do texto. O texto lido vai para a variável; numa condição de variável, a comparação com número usa o primeiro número do texto.")
            });
            ui.add_space(8.0);
            self.fields.ui(ui);
            ui.horizontal(|ui| {
                let l = self.shot.label(ui.ctx(), &tr("Print em 3 s"));
                if ui.add_enabled(!self.shot.busy(), egui::Button::new(l)).clicked() {
                    self.shot.start();
                }
                if ui.add_enabled(!self.test.busy(), egui::Button::new(self.test.label(ui.ctx()))).clicked()
                    && need_ddocr(sh, true) {
                        match self.fields.get() {
                            Some(r) if r.chosen() => self.test.start(),
                            _ => sh.alert(tr("Escolha a região primeiro (Print em 3 s, ou digite X, Y, largura e altura).")),
                        }
                    }
                if ui.add_enabled(self.last.is_some(), egui::Button::new(tr("Leu errado? Ensinar"))).clicked()
                    && let Some((g, t)) = &self.last {
                        self.child = Some(RegionChild::Teach(Box::new(TeachDialog::new(g.clone(), t.as_deref().unwrap_or(""), &self.profile, sh))));
                    }
            });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(tr("Perfil do DDOCR:"));
                combo(ui, "ocr_prof", &mut self.profile, &items, 200.0);
                if ui.button(tr("Perfis")).clicked() {
                    self.child = Some(RegionChild::Profiles(Box::new(ProfilesDialog::new(&self.profile, sh))));
                }
            });
            if self.is_cond {
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.label(tr("Texto procurado:"));
                    ui.add(egui::TextEdit::singleline(&mut self.text).desired_width(260.0));
                });
                ui.checkbox(&mut self.not, tr("Verdadeiro quando o texto NÃO estiver na região"));
                ui.horizontal(|ui| {
                    ui.label(tr("Aceitar parecido:"));
                    let fz: Vec<(u8, String)> = FUZZY_LABELS.iter().enumerate().map(|(i, l)| (i as u8, tr(l))).collect();
                    combo(ui, "ocr_fuzzy", &mut self.fuzzy, &fz, 170.0);
                    muted(ui, &p, &tr("(ex.: WA5TED conta como WASTED)"));
                });
                muted(ui, &p, &tr("Não diferencia maiúsculas, acentos nem espaços. Basta o texto aparecer dentro do que foi lido."));
            }
            ui.add_space(8.0);
            self.status.show(ui, &p);
        });
        if let ViewerEvent::SetRegion(r) = self.shot.show(ctx, &p, &[], self.fields.get()) {
            self.fields.set(r);
        }
        match &mut self.child {
            Some(RegionChild::Teach(d)) => match d.show(ctx, sh).into_done() {
                Done::Open | Done::Cancel => {}
                Done::Ok(name) => {
                    self.child = None;
                    if let Some(name) = name {
                        self.profile = name.clone();
                        self.status = Status::new(trf("Perfil \"{p}\" treinado. Clique em \"Testar agora\" para conferir.", &[("p", &name)]), Tone::Info);
                    }
                }
            },
            Some(RegionChild::Profiles(d)) => {
                if !matches!(d.show(ctx, sh), Done::Open) {
                    self.child = None;
                    if !sh.profiles.list().contains(&self.profile) {
                        self.profile.clear();
                    }
                }
            }
            None => {}
        }
        if ok {
            let r = match self.fields.checked() {
                Ok(r) => r,
                Err(e) => {
                    sh.error(e);
                    return Done::Open;
                }
            };
            if !self.is_cond {
                return Done::Ok(RegionResult::Region { region: r, profile: self.profile() });
            }
            if self.text.trim().is_empty() {
                sh.error(tr("Digite o texto procurado."));
                return Done::Open;
            }
            return Done::Ok(RegionResult::Cond(self.cond()));
        }
        if cancel && self.child.is_none() { Done::Cancel } else { Done::Open }
    }
}

// ------------------------------------------------------------------ teach

/// Teach the DDOCR: the image read + the right text become a sample of the game's profile, and the
/// profile is trained again. What the user deletes from the text read becomes "not text".
pub struct TeachDialog {
    grab: Bgra,
    tex: Option<egui::TextureHandle>,
    read_raw: String,
    read_marked: String,
    text: String,
    profile: String,
    names: Vec<String>,
    color: Option<String>,
    status: Status,
    training: Option<Training>,
    done: Option<String>,
    focused: bool,
}

/// TeachDialog ends with Ok(name) or Done(name): None = nothing trained.
pub enum TeachDone {
    Open,
    Ok(Option<String>),
    Done(Option<String>),
}

use TeachDone as TD;

impl TeachDialog {
    pub fn new(grab: Bgra, read: &str, profile: &str, sh: &Shared) -> TeachDialog {
        let names = sh.profiles.list();
        let color = sh.profiles.load(profile).and_then(|p| p.color.clone());
        let read_marked = to_marked(read);
        TeachDialog {
            grab,
            tex: None,
            read_raw: read.to_string(),
            text: read_marked.clone(),
            read_marked,
            profile: if profile.is_empty() { names.first().cloned().unwrap_or_else(|| tr("Meu jogo")) } else { profile.to_string() },
            names,
            color,
            status: Status::new(tr("Uma amostra já ajuda; 3 a 5 amostras com textos diferentes ensinam mais letras da fonte do jogo."), Tone::Plain),
            training: None,
            done: None,
            focused: false,
        }
    }

    fn typed(&self) -> String {
        self.text.replace('\n', &format!(" {LINE_MARK} ")).split(' ').collect::<Vec<_>>().join(" ").trim().to_string()
    }

    pub fn show(&mut self, ctx: &egui::Context, sh: &mut Shared) -> TeachDone {
        let p = sh.pal.clone();
        if let Some((prof, res)) = self.training.as_ref().and_then(Training::take) {
            self.training = None;
            match res {
                Err(e) => self.status = Status::new(trf("O treino não deu certo: {e}", &[("e", &e)]), Tone::Bad),
                Ok(rep) => {
                    if let Err(e) = sh.profiles.save(&prof) {
                        sh.error(e.to_string());
                    }
                    self.done = Some(prof.name.clone());
                    self.status = Status::new(tr("Treino pronto.") + " " + &training_report(Some(&rep)), Tone::Ok);
                }
            }
        }
        if let Some(t) = &self.training {
            self.status = Status::new(trf("Treinando: {p}%", &[("p", &t.pct(ctx).to_string())]), Tone::Plain);
        }
        let tex = self.tex.get_or_insert_with(|| texture(ctx, "teach", &self.grab)).clone();
        let mut ok = false;
        let mut cancel = false;
        let m = egui::Modal::new(egui::Id::unique("teach")).frame(egui::Frame::new().fill(p.bg).stroke(Stroke::new(1.0, p.line))).show(ctx, |ui| {
            super::band(ui, &p, &tr("Ensinar o DDOCR"));
            egui::Frame::new().inner_margin(14).show(ui, |ui| {
                ui.set_max_width(580.0);
                ui.label(trf("Escreva o texto certo desta imagem. {m} pula linha (o Enter também põe). Apague o que não é texto (ícones e desenhos do jogo lidos como letras): o DDOCR aprende a ignorar. Se o texto tem uma cor só dele, clique numa letra da imagem para escolher essa cor (ajuda muito em jogo).", &[("m", LINE_MARK)]));
                ui.add_space(8.0);
                if let Some((x, y)) = clickable_image(ui, &p, &tex, &self.grab, 560.0, 170.0) {
                    self.color = Some(rgb_hex(self.grab.rgb_at(x, y)));
                }
                ui.add_space(6.0);
                egui::Grid::new("teach_g").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
                    ui.label(tr("O DDOCR leu:"));
                    ui.label(RichText::new(if self.read_marked.is_empty() { tr("(nada)") } else { self.read_marked.clone() }).color(p.ink2));
                    ui.end_row();
                    ui.label(tr("Texto certo:"));
                    let r = ui.add(egui::TextEdit::multiline(&mut self.text).desired_rows(2).desired_width(440.0));
                    if !self.focused {
                        r.request_focus();
                        self.focused = true;
                    }
                    if self.text.contains('\n') {
                        self.text = self.text.replace('\n', &format!(" {LINE_MARK} "));
                    }
                    ui.end_row();
                    ui.label(tr("Texto real:"));
                    let typed: String = self.typed().split_whitespace().collect::<Vec<_>>().join(" ");
                    let job = diff_job(&p, &diff_runs(&self.read_marked, &typed));
                    egui::Frame::new().fill(p.panel).stroke(Stroke::new(1.0, p.line)).inner_margin(6).show(ui, |ui| {
                        ui.set_width(428.0);
                        ui.label(job);
                    });
                    ui.end_row();
                    ui.label("");
                    muted(ui, &p, &tr("riscado = apagado (o DDOCR aprende que não é texto); verde = corrigido"));
                    ui.end_row();
                    ui.label(tr("Perfil do jogo:"));
                    super::cond::name_combo(ui, "teach_prof", &mut self.profile, &self.names);
                    ui.end_row();
                    ui.label(tr("Cor do texto:"));
                    ui.horizontal(|ui| {
                        swatch(ui, &p, self.color.as_deref());
                        ui.label(self.color.clone().unwrap_or_else(|| tr("nenhuma (o DDOCR procura sozinho)")));
                        if ui.button(tr("Limpar cor")).clicked() {
                            self.color = None;
                        }
                    });
                    ui.end_row();
                });
                ui.add_space(8.0);
                self.status.show(ui, &p);
                ui.add_space(10.0);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if self.done.is_none() && ui.button(tr("Cancelar")).clicked() {
                        cancel = true;
                    }
                    let label = if self.done.is_some() { tr("Fechar") } else { tr("Ensinar e treinar") };
                    if ui.add_enabled(self.training.is_none(), egui::Button::new(label)).clicked() {
                        ok = true;
                    }
                });
            });
        });
        if ctx.input(|i| i.modifiers.ctrl && i.key_pressed(egui::Key::Enter)) {
            ok = true;
        }
        if m.should_close() {
            cancel = true;
        }
        if cancel {
            return TD::Done(self.done.clone());
        }
        if !ok || self.training.is_some() {
            return TD::Open;
        }
        if self.done.is_some() {
            return TD::Ok(self.done.clone());
        }
        let text = from_marked(&self.typed());
        let name = normalize_profile_name(&self.profile);
        if text.is_empty() {
            sh.error(tr("Digite o texto certo da imagem."));
            return TD::Open;
        }
        if name.is_empty() || name == tr("Padrão (automático)") {
            sh.error(tr("Dê um nome ao perfil do jogo (ex.: o nome do jogo)."));
            return TD::Open;
        }
        let mut prof = sh.profiles.load(&name).map_or_else(|| Profile::new(&name), |p| (*p).clone());
        prof.color = self.color.clone();
        if let Err(e) = sh.profiles.add_sample(&mut prof, &self.grab, &text, Some(&self.read_raw)) {
            sh.error(trf("Não consegui guardar a amostra: {e}", &[("e", &e.to_string())]));
            return TD::Open;
        }
        self.status = Status::new(tr("Treinando: 0%"), Tone::Plain);
        self.training = Some(Training::start(ctx, sh, prof));
        TD::Open
    }
}

impl TeachDone {
    /// Same shape as Done, for the callers' match.
    pub fn into_done(self) -> Done<Option<String>> {
        match self {
            TD::Open => Done::Open,
            TD::Ok(n) | TD::Done(n) => Done::Ok(n),
        }
    }
}

// ------------------------------------------------------------------ pick a part

/// Pick only a part of the text read: the user marks with ;(; and ;); what goes to the variable; the
/// words around become the guide. Returns the rule ("" = the whole text).
pub struct PickDialog {
    read: String,
    marked: String,
    pub roman: bool,
    rule: Result<String, String>,
    sel: Option<(usize, usize)>,
    status: Status,
}

impl PickDialog {
    pub fn new(read: &str, pattern: &str, roman: bool) -> PickDialog {
        let read = read.replace('\r', "").trim().to_string();
        let marked = marked_from_pick(&read, pattern);
        let mut d = PickDialog { read, marked, roman, rule: Err(String::new()), sel: None, status: Status::new("", Tone::Plain) };
        d.refresh();
        d
    }

    fn refresh(&mut self) {
        let m = &self.marked;
        self.rule = pick_from_marked(m, Some(&self.read));
        match &self.rule {
            Err(e) => self.status = Status::new(e.clone(), Tone::Bad),
            Ok(rule) => {
                let got = pick_text(&self.read, rule, self.roman).filter(|s| !s.is_empty()).unwrap_or_else(|| tr("(nada)"));
                let mut msg = trf("Regra: {r}", &[("r", &pick_summary(rule))]) + "\n" + &trf("A variável recebe: {v}", &[("v", &got)]);
                let inner = match (m.find(PICK_OPEN), m.find(PICK_CLOSE)) {
                    (Some(a), Some(z)) if !rule.is_empty() && a < z => {
                        from_marked(&m[a + PICK_OPEN.len()..z]).split_whitespace().collect::<Vec<_>>().join(" ")
                    }
                    _ => String::new(),
                };
                let bad = !rule.is_empty() && pick_text(&self.read, rule, false).unwrap_or_default() != inner;
                if bad {
                    msg += "\n";
                    msg += &tr("Atenção: com essa regra o DDOCR pega outra coisa do texto lido. Deixe o texto igual ao lido e mexa só nas marcas.");
                }
                self.status = Status::new(msg, if bad { Tone::Bad } else { Tone::Info });
            }
        }
    }

    fn mark_sel(&mut self) {
        let Some((a, z)) = self.sel.map(|(a, b)| (a.min(b), a.max(b))).filter(|(a, z)| a != z) else {
            self.status = Status::new(tr("Selecione com o mouse a parte que vai para a variável."), Tone::Bad);
            return;
        };
        let mut full: Vec<char> = self.marked.chars().collect();
        let (mut a, mut z) = (a.min(full.len()), z.min(full.len()));
        for mk in [PICK_OPEN, PICK_CLOSE] {
            let mk: Vec<char> = mk.chars().collect();
            while let Some(i) = full.windows(mk.len()).position(|w| w == mk.as_slice()) {
                full.drain(i..i + mk.len());
                a -= a.saturating_sub(i).min(mk.len());
                z -= z.saturating_sub(i).min(mk.len());
            }
        }
        while a < z && full[a].is_whitespace() {
            a += 1;
        }
        while z > a && full[z - 1].is_whitespace() {
            z -= 1;
        }
        if a >= z {
            return;
        }
        let s = |r: std::ops::Range<usize>| full[r].iter().collect::<String>();
        self.marked = s(0..a) + PICK_OPEN + &s(a..z) + PICK_CLOSE + &s(z..full.len());
        self.refresh();
    }

    pub fn show(&mut self, ctx: &egui::Context, sh: &mut Shared) -> Done<String> {
        let p = sh.pal.clone();
        let mut ok = false;
        let mut cancel = false;
        let m = egui::Modal::new(egui::Id::unique("pick")).frame(egui::Frame::new().fill(p.bg).stroke(Stroke::new(1.0, p.line))).show(ctx, |ui| {
            super::band(ui, &p, &tr("Escolher a parte do texto"));
            egui::Frame::new().inner_margin(14).show(ui, |ui| {
                ui.set_max_width(600.0);
                ui.label(trf("Marque o que vai para a variável: {a} antes e {b} depois da parte que você quer (ou selecione a parte com o mouse e clique em \"Marcar a seleção\"). As palavras ao lado da parte viram o guia, então o valor pode mudar no jogo (ex.: Gold: 350 e depois Gold: 1200). {m} é onde pula linha.", &[("a", PICK_OPEN), ("b", PICK_CLOSE), ("m", LINE_MARK)]));
                ui.add_space(8.0);
                egui::Grid::new("pick_g").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
                    ui.label(tr("Texto lido:"));
                    let t = to_marked(&self.read);
                    ui.label(RichText::new(if t.is_empty() { tr("(nada)") } else { t }).color(p.ink2));
                    ui.end_row();
                    ui.label(tr("Variável desejada:"));
                    let out = egui::TextEdit::multiline(&mut self.marked).desired_rows(3).desired_width(440.0).show(ui);
                    if let Some(cr) = out.cursor_range
                        && out.response.has_focus() {
                            self.sel = Some((cr.primary.index.into(), cr.secondary.index.into()));
                        }
                    if self.marked.contains('\n') {
                        self.marked = self.marked.replace('\n', " ");
                    }
                    if out.response.changed() {
                        self.refresh();
                    }
                    ui.end_row();
                    ui.label("");
                    ui.horizontal(|ui| {
                        if ui.button(tr("Marcar a seleção")).clicked() {
                            self.mark_sel();
                        }
                        if ui.button(tr("Texto todo")).clicked() {
                            self.marked = marked_from_pick(&self.read, "");
                            self.refresh();
                        }
                    });
                    ui.end_row();
                    ui.label(tr("Valor da variável:"));
                    let m = &self.marked;
                    let mut parts: Vec<(String, RunKind)> = Vec::new();
                    match (m.find(PICK_OPEN), m.find(PICK_CLOSE)) {
                        (Some(a), Some(z)) if m.matches(PICK_OPEN).count() == 1 && m.matches(PICK_CLOSE).count() == 1 && a < z => {
                            parts.push((m[..a].to_string(), RunKind::Deleted));
                            parts.push((m[a + PICK_OPEN.len()..z].to_string(), RunKind::Inserted));
                            parts.push((m[z + PICK_CLOSE.len()..].to_string(), RunKind::Deleted));
                        }
                        _ => parts.push((m.clone(), RunKind::Same)),
                    }
                    egui::Frame::new().fill(p.panel).stroke(Stroke::new(1.0, p.line)).inner_margin(6).show(ui, |ui| {
                        ui.set_width(428.0);
                        ui.label(diff_job(&p, &parts));
                    });
                    ui.end_row();
                    ui.label("");
                    muted(ui, &p, &tr("riscado = fica de fora; verde = vai para a variável"));
                    ui.end_row();
                    ui.label("");
                    if ui.checkbox(&mut self.roman, tr("Romanos viram número (II = 2)")).changed() {
                        self.refresh();
                    }
                    ui.end_row();
                });
                ui.add_space(8.0);
                self.status.show(ui, &p);
                ui.add_space(10.0);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button(tr("Cancelar")).clicked() {
                        cancel = true;
                    }
                    if ui.add_enabled(self.rule.is_ok(), egui::Button::new(tr("Usar esta parte"))).clicked() {
                        ok = true;
                    }
                });
            });
        });
        if ctx.input(|i| i.modifiers.ctrl && i.key_pressed(egui::Key::Enter)) {
            ok = true;
        }
        if ok
            && let Ok(r) = &self.rule {
                return Done::Ok(r.clone());
            }
        if cancel || m.should_close() { Done::Cancel } else { Done::Open }
    }
}

// ------------------------------------------------------------------ DDOCR download

/// "You need the DDOCR extension": languages to tick (English first), size and download.
/// debug = shows it as if nothing were installed (and downloads nothing).
pub struct DdocrDownloadDialog {
    debug: bool,
    base_ok: bool,
    langs: Vec<(&'static str, &'static str, bool, bool)>, // code, name, installed, ticked
    sizes: std::collections::HashMap<&'static str, u64>,
    prog: Option<(Arc<DownloadProgress>, u64)>,
    status: Option<Status>,
    finished: bool,
}

impl DdocrDownloadDialog {
    pub fn new(debug: bool) -> DdocrDownloadDialog {
        let (base, have) = ddocr_status();
        let (base_ok, have) = if debug { (false, Vec::new()) } else { (base, have) };
        let want = ocr_language();
        let langs = DDOCR_LANGS.iter().map(|&(c, n)| (c, n, have.contains(&c), have.contains(&c) || c == want)).collect();
        DdocrDownloadDialog { debug, base_ok, langs, sizes: ddocr_sizes(), prog: None, status: None, finished: false }
    }

    fn packages(&self) -> Vec<String> {
        let mut out: Vec<String> = if self.base_ok { Vec::new() } else { vec!["base".into()] };
        out.extend(self.langs.iter().filter(|l| l.3 && !l.2).map(|l| l.0.to_string()));
        out
    }

    pub fn show(&mut self, ctx: &egui::Context, sh: &mut Shared) -> Done<bool> {
        let p = sh.pal.clone();
        if let Some((prog, total)) = &self.prog {
            let done = prog.done.load(Ordering::Relaxed);
            let end = prog.end.lock().unwrap_or_else(|e| e.into_inner()).clone();
            match end {
                None => {
                    ctx.request_repaint_after(Duration::from_millis(150));
                    self.status = Some(Status::new(trf("Baixando: {d} de ~{t}", &[("d", &fmt_mb(done)), ("t", &fmt_mb(*total))]), Tone::Info));
                }
                Some(e) => {
                    self.prog = None;
                    match e {
                        DownloadEnd::Ok => {
                            self.finished = true;
                            self.status = Some(Status::new(tr("DDOCR instalado. Já dá para ler a tela."), Tone::Ok));
                        }
                        DownloadEnd::Failed(e) => self.status = Some(Status::new(trf("O download não deu certo: {e}", &[("e", &e)]), Tone::Bad)),
                        DownloadEnd::Stopped => {}
                    }
                }
            }
        }
        let pk = self.packages();
        let total: u64 = pk.iter().map(|k| self.sizes.get(k.as_str()).copied().unwrap_or(0)).sum();
        let busy = self.prog.is_some();
        let mut ok = false;
        let mut cancel = false;
        let m = egui::Modal::new(egui::Id::unique("ddocr_dl")).frame(egui::Frame::new().fill(p.bg).stroke(Stroke::new(1.0, p.line))).show(ctx, |ui| {
            super::band(ui, &p, &tr("Extensão DDOCR"));
            egui::Frame::new().inner_margin(14).show(ui, |ui| {
                ui.set_max_width(460.0);
                ui.label(if self.base_ok {
                    tr("Para ler texto neste idioma o DDOCR precisa do pacote do idioma.")
                } else {
                    tr("Para ler isso você precisa da extensão DDOCR (lê texto, números, ícones e barras de vida na tela).")
                });
                ui.add_space(10.0);
                ui.horizontal_top(|ui| {
                    ui.label(tr("Idiomas:"));
                    ui.vertical(|ui| {
                        for (code, name, inst, tick) in &mut self.langs {
                            let label = if *inst {
                                trf("{n} (já instalado)", &[("n", &tr(name))])
                            } else {
                                format!("{}  (~{})", tr(name), fmt_mb(self.sizes.get(code).copied().unwrap_or(0)))
                            };
                            ui.add_enabled(!*inst && !busy, egui::Checkbox::new(tick, label));
                        }
                    });
                });
                ui.add_space(8.0);
                ui.label(RichText::new(if pk.is_empty() {
                    tr("Marque pelo menos um idioma.")
                } else {
                    trf("Download: ~{t}. O DDOCR fica na pasta ddocr, ao lado do DDMRecorder.", &[("t", &fmt_mb(total))])
                }).color(p.ink2));
                ui.add_space(8.0);
                ui.label(RichText::new(tr("Deseja fazer o download?")).strong());
                if let Some((prog, total)) = &self.prog {
                    let f = prog.done.load(Ordering::Relaxed) as f32 / (*total).max(1) as f32;
                    ui.add(egui::ProgressBar::new(f.min(1.0)).desired_width(440.0).corner_radius(0.0));
                }
                if let Some(s) = &self.status {
                    ui.add_space(6.0);
                    s.show(ui, &p);
                }
                ui.add_space(8.0);
                muted(ui, &p, &tr("Obrigado ao Tesseract OCR (código aberto, Apache-2.0) e aos seus colaboradores: o DDOCR lê a tela com ele."));
                ui.add_space(10.0);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if !self.finished && ui.button(tr("Agora não")).clicked() {
                        cancel = true;
                    }
                    let label = if self.finished { tr("Fechar") } else { tr("Baixar") };
                    if ui.add_enabled(!busy && (self.finished || !pk.is_empty()), egui::Button::new(label)).clicked() {
                        ok = true;
                    }
                });
            });
        });
        if cancel || (m.should_close() && !busy) {
            if let Some((prog, _)) = &self.prog {
                prog.stop.store(true, Ordering::Relaxed);
            }
            return if self.finished { Done::Ok(true) } else { Done::Cancel };
        }
        if !ok {
            return Done::Open;
        }
        if self.finished {
            return Done::Ok(true);
        }
        if DDOCR_URL.is_empty() {
            let extra = if self.debug { "  (debug)" } else { "" };
            self.status = Some(Status::new(tr("O download ainda não está disponível: falta o endereço do DDOCR no GitHub. Por enquanto, copie a pasta ddocr para o lado do DDMRecorder.exe.") + extra, Tone::Bad));
            return Done::Open;
        }
        if self.debug {
            self.status = Some(Status::new(tr("Modo debug: nada foi baixado."), Tone::Info));
            return Done::Open;
        }
        let prog = Arc::new(DownloadProgress::default());
        let pr = Arc::clone(&prog);
        let c = ctx.clone();
        std::thread::spawn(move || {
            download_packages(&pk, &pr);
            c.request_repaint();
        });
        self.prog = Some((prog, total.max(1)));
        Done::Open
    }
}

// ------------------------------------------------------------------ profiles

enum ProfChild {
    New(AskText),
    Delete(Confirm),
    Teach(Box<TeachDialog>),
}

/// DDOCR profiles: samples (and Add sample), text colour, game words, train again, new and delete.
pub struct ProfilesDialog {
    names: Vec<String>,
    sel: Option<usize>,
    prof: Option<Profile>,
    words: String,
    samples_sel: Vec<usize>,
    info: Status,
    shot: PrintShot,
    training: Option<Training>,
    child: Option<ProfChild>,
}

impl ProfilesDialog {
    pub fn new(select: &str, sh: &Shared) -> ProfilesDialog {
        let mut d = ProfilesDialog {
            names: Vec::new(),
            sel: None,
            prof: None,
            words: String::new(),
            samples_sel: Vec::new(),
            info: Status::new("", Tone::Plain),
            shot: PrintShot::new("print_sample", ViewMode::Region),
            training: None,
            child: None,
        };
        d.fill(select, sh);
        d
    }

    fn fill(&mut self, select: &str, sh: &Shared) {
        self.names = sh.profiles.list();
        self.sel = if self.names.is_empty() { None } else { Some(self.names.iter().position(|n| n == select).unwrap_or(0)) };
        self.select(sh);
    }

    fn select(&mut self, sh: &Shared) {
        self.prof = self.sel.and_then(|i| sh.profiles.load(&self.names[i])).map(|p| (*p).clone());
        self.samples_sel.clear();
        self.words = self.prof.as_ref().map(|p| p.words.join("\n")).unwrap_or_default();
        self.info = match &self.prof {
            None => Status::new(tr("Nenhum perfil ainda. Crie um com Novo, ou ensine pelo \"Leu errado? Ensinar\"."), Tone::Plain),
            Some(p) => Status::new(
                match &p.report {
                    Some(r) => training_report(Some(r)),
                    None => trf("Ainda não treinado ({n} amostra(s)).", &[("n", &p.samples.len().to_string())]),
                },
                Tone::Plain,
            ),
        };
    }

    fn save_words(&mut self, sh: &mut Shared) {
        let Some(p) = &mut self.prof else { return };
        let words: Vec<String> =
            self.words.lines().filter(|l| !l.trim().is_empty()).map(|l| l.split_whitespace().collect::<Vec<_>>().join(" ")).collect();
        if words != p.words {
            p.words = words.into_iter().take(500).collect();
            if let Err(e) = sh.profiles.save(p) {
                sh.error(e.to_string());
            }
        }
    }

    fn keep(&mut self, sh: &mut Shared) {
        self.save_words(sh);
        let name = self.prof.as_ref().map(|p| p.name.clone()).unwrap_or_default();
        self.fill(&name, sh);
    }

    fn delete(&mut self, sh: &mut Shared) {
        let Some(p) = &self.prof else { return };
        let trash = sh.profiles.dir.join("trash");
        let stamp = chrono::Local::now().format("%Y%m%d_%H%M%S").to_string();
        let moved = std::fs::create_dir_all(&trash).and_then(|()| {
            for src in [sh.profiles.path(&p.name), sh.profiles.sample_dir(p)] {
                if src.exists() {
                    let stem = src.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
                    let ext = src.extension().map(|s| format!(".{}", s.to_string_lossy())).unwrap_or_default();
                    std::fs::rename(&src, trash.join(format!("{stem}__excluido_{stamp}{ext}")))?;
                }
            }
            Ok(())
        });
        if let Err(e) = moved {
            sh.error(e.to_string());
        }
        self.prof = None;
        self.fill("", sh);
    }

    pub fn show(&mut self, ctx: &egui::Context, sh: &mut Shared) -> Done<()> {
        let p = sh.pal.clone();
        self.shot.poll(ctx, sh);
        if let Some((prof, res)) = self.training.as_ref().and_then(Training::take) {
            self.training = None;
            match res {
                Err(e) => self.info = Status::new(trf("O treino não deu certo: {e}", &[("e", &e)]), Tone::Bad),
                Ok(_) => {
                    if let Err(e) = sh.profiles.save(&prof) {
                        sh.error(e.to_string());
                    }
                    self.prof = Some(prof);
                    self.keep(sh);
                }
            }
        }
        if let Some(t) = &self.training {
            self.info = Status::new(trf("Treinando: {p}%", &[("p", &t.pct(ctx).to_string())]), Tone::Plain);
        }
        let mut close = false;
        let m = egui::Modal::new(egui::Id::unique("profiles")).frame(egui::Frame::new().fill(p.bg).stroke(Stroke::new(1.0, p.line))).show(ctx, |ui| {
            super::band(ui, &p, &tr("Perfis do DDOCR"));
            egui::Frame::new().inner_margin(14).show(ui, |ui| {
                ui.set_max_width(680.0);
                ui.label(tr("Cada perfil guarda o que você ensinou ao DDOCR sobre um jogo: as amostras (print + texto certo), o jeito de ler que acerta, a fonte do jogo e as palavras do jogo. Escolha o perfil na condição de texto ou no passo de ler variável. Para pôr amostras: Testar agora e depois \"Leu errado? Ensinar\"."));
                ui.add_space(8.0);
                ui.horizontal_top(|ui| {
                    ui.vertical(|ui| {
                        egui::Frame::new().fill(p.field).stroke(Stroke::new(1.0, p.line)).show(ui, |ui| {
                            ui.set_min_size(vec2(170.0, 260.0));
                            egui::ScrollArea::vertical().id_salt("prof_list").max_height(260.0).show(ui, |ui| {
                                for i in 0..self.names.len() {
                                    if ui.selectable_label(self.sel == Some(i), &self.names[i]).clicked() && self.sel != Some(i) {
                                        self.save_words(sh);
                                        self.sel = Some(i);
                                        self.select(sh);
                                    }
                                }
                            });
                        });
                        ui.horizontal(|ui| {
                            if ui.button(tr("Novo")).clicked() {
                                self.child = Some(ProfChild::New(AskText::new("prof_new", &tr("Novo perfil"), &tr("Nome do perfil (ex.: o nome do jogo):"), "")));
                            }
                            if ui.add_enabled(self.prof.is_some(), egui::Button::new(tr("Excluir"))).clicked() {
                                let name = self.prof.as_ref().map(|p| p.name.clone()).unwrap_or_default();
                                self.child = Some(ProfChild::Delete(Confirm::new("prof_del", super::APP_NAME, trf("Excluir o perfil \"{p}\"? Ele vai para ddocr\\profiles\\trash (dá para recuperar). Condições que usam esse perfil passam a ler no Padrão.", &[("p", &name)]))));
                            }
                        });
                    });
                    ui.add_space(10.0);
                    ui.vertical(|ui| {
                        ui.set_width(470.0);
                        self.info.show(ui, &p);
                        ui.add_space(6.0);
                        ui.label(RichText::new(tr("Amostras: texto certo")).strong().color(p.head_ink));
                        egui::Frame::new().fill(p.field).stroke(Stroke::new(1.0, p.line)).show(ui, |ui| {
                            ui.set_min_size(vec2(460.0, 100.0));
                            egui::ScrollArea::vertical().id_salt("samples").max_height(100.0).show(ui, |ui| {
                                if let Some(pr) = &self.prof {
                                    for (i, s) in pr.samples.iter().enumerate() {
                                        let on = self.samples_sel.contains(&i);
                                        if ui.selectable_label(on, to_marked(&s.text)).clicked() {
                                            if ui.input(|i| i.modifiers.ctrl) {
                                                if on { self.samples_sel.retain(|&j| j != i) } else { self.samples_sel.push(i) }
                                            } else {
                                                self.samples_sel = vec![i];
                                            }
                                        }
                                    }
                                }
                            });
                        });
                        ui.horizontal(|ui| {
                            let l = self.shot.label(ui.ctx(), &tr("Adicionar amostra (print em 3 s)"));
                            if ui.add_enabled(!self.shot.busy(), egui::Button::new(l)).clicked() {
                                if self.prof.is_none() {
                                    sh.alert(tr("Crie ou escolha um perfil primeiro."));
                                } else {
                                    self.save_words(sh);
                                    self.shot.start();
                                }
                            }
                            if ui.button(tr("Tirar amostra")).clicked()
                                && let Some(pr) = &mut self.prof {
                                    let mut sel = std::mem::take(&mut self.samples_sel);
                                    sel.sort_unstable_by(|a, b| b.cmp(a));
                                    if !sel.is_empty() {
                                        for i in sel {
                                            if i < pr.samples.len() {
                                                let s = pr.samples.remove(i);
                                                let _ = std::fs::remove_file(sh.profiles.sample_dir(pr).join(&s.file));
                                            }
                                        }
                                        pr.report = None;
                                        if let Err(e) = sh.profiles.save(pr) {
                                            sh.error(e.to_string());
                                        }
                                        self.keep(sh);
                                    }
                                }
                            if ui.add_enabled(self.training.is_none() && self.prof.is_some(), egui::Button::new(tr("Treinar de novo"))).clicked() {
                                self.save_words(sh);
                                if let Some(pr) = &self.prof {
                                    self.training = Some(Training::start(ui.ctx(), sh, pr.clone()));
                                }
                            }
                        });
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            ui.label(tr("Cor do texto:"));
                            let col = self.prof.as_ref().and_then(|p| p.color.clone());
                            swatch(ui, &p, col.as_deref());
                            if self.prof.is_some() {
                                ui.label(col.unwrap_or_else(|| tr("nenhuma (o DDOCR procura sozinho)")));
                            }
                            if ui.button(tr("Limpar cor")).clicked()
                                && let Some(pr) = &mut self.prof {
                                    pr.color = None;
                                    if let Err(e) = sh.profiles.save(pr) {
                                        sh.error(e.to_string());
                                    }
                                    self.keep(sh);
                                }
                        });
                        ui.add_space(6.0);
                        ui.label(tr("Palavras do jogo (uma por linha; leituras parecidas viram estas palavras):"));
                        ui.add_enabled(self.prof.is_some(), egui::TextEdit::multiline(&mut self.words).desired_rows(5).desired_width(460.0));
                    });
                });
                ui.add_space(10.0);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button(tr("Fechar")).clicked() {
                        close = true;
                    }
                });
            });
        });
        if let ViewerEvent::SetRegion(r) = self.shot.show(ctx, &p, &[], None) {
            // the region of the sample: crop the print, read it and open "Teach"
            let crop = self.shot.viewer.as_ref().and_then(|v| v.crop(r));
            self.shot.viewer = None;
            if let (Some(crop), Some(pr)) = (crop, &self.prof) {
                let prof = sh.profiles.load(&pr.name);
                let read = sh.ocr.read(&crop, prof.as_deref(), false).unwrap_or_default();
                self.child = Some(ProfChild::Teach(Box::new(TeachDialog::new(crop, &read, &pr.name, sh))));
            }
        }
        match &mut self.child {
            Some(ProfChild::New(d)) => match d.show(ctx, &p) {
                Done::Open => {}
                Done::Cancel => self.child = None,
                Done::Ok(name) => {
                    self.child = None;
                    let name = normalize_profile_name(&name);
                    if !name.is_empty() {
                        if self.names.contains(&name) || name == tr("Padrão (automático)") {
                            sh.error(tr("Já existe um perfil com esse nome."));
                        } else {
                            self.save_words(sh);
                            if let Err(e) = sh.profiles.save(&Profile::new(&name)) {
                                sh.error(e.to_string());
                            }
                            self.fill(&name, sh);
                        }
                    }
                }
            },
            Some(ProfChild::Delete(d)) => match d.show(ctx, &p) {
                Done::Open => {}
                Done::Cancel => self.child = None,
                Done::Ok(()) => {
                    self.child = None;
                    self.delete(sh);
                }
            },
            Some(ProfChild::Teach(d)) => {
                let cur = self.prof.as_ref().map(|p| p.name.clone()).unwrap_or_default();
                if let Done::Ok(name) = d.show(ctx, sh).into_done() {
                    self.child = None;
                    self.prof = None;
                    self.fill(&name.unwrap_or(cur), sh);
                }
            }
            None => {}
        }
        if (close || m.should_close()) && self.training.is_none() && self.child.is_none() {
            self.save_words(sh);
            return Done::Ok(());
        }
        Done::Open
    }
}

// ------------------------------------------------------------------ icons / bar

/// Read icons (e.g. hearts: full/total) or a bar (e.g. life in %) from the screen. Region from the
/// print; colours by clicking on the image of the region.
pub struct LookDialog {
    icons: bool,
    look: Look,
    fields: RegionFields,
    tol: String,
    crop: Option<Bgra>,
    tex: Option<egui::TextureHandle>,
    pick_empty: bool,
    shot: PrintShot,
    test: Tester<Option<Bgra>>,
}

impl LookDialog {
    pub fn new(icons: bool, region: Region, look: Option<Look>) -> LookDialog {
        let look = look.unwrap_or(Look { full: None, empty: None, tol: 40, step: 0.5, reference: 0 });
        LookDialog {
            icons,
            tol: look.tol.to_string(),
            look,
            fields: RegionFields::new(region),
            crop: None,
            tex: None,
            pick_empty: false,
            shot: PrintShot::new("print_look", ViewMode::Region),
            test: Tester::new(),
        }
    }

    fn current(&self) -> Result<Look, String> {
        let mut l = self.look.clone();
        l.tol = parse_int(&self.tol, &tr("Tolerância"), Some(0), Some(255))? as i32;
        Ok(l)
    }

    fn set_crop(&mut self, c: Option<Bgra>) {
        self.crop = c;
        self.tex = None;
    }

    fn calibrate(&mut self, sh: &mut Shared) {
        let look = match self.current() {
            Ok(l) => l,
            Err(e) => {
                sh.error(e);
                return;
            }
        };
        let (Some(crop), Some(full)) = (&self.crop, look.full.as_deref()) else {
            sh.alert(tr("Tire um print (ou Testar agora) e escolha a cor cheia antes."));
            return;
        };
        let Ok(col) = crate::imaging::hex_rgb(full) else { return };
        let m = color_mask(crop, col, look.tol);
        if self.icons {
            let (_, total) = count_icons(crop, &Look { reference: 0, ..look.clone() });
            if total == 0 {
                sh.alert(tr("Não achei ícones com essa cor na imagem."));
                return;
            }
            let rows: Vec<bool> = (0..m.h).map(|y| (0..m.w).any(|x| m.get(x, y))).collect();
            let mut best = 0i64;
            for (y0, y1) in runs(&rows, 3) {
                let cols: Vec<bool> = (0..m.w).map(|x| (y0..y1).any(|y| m.get(x, y))).collect();
                for (x0, x1) in runs(&cols, 2) {
                    let n = (y0..y1).flat_map(|y| (x0..x1).map(move |x| (x, y))).filter(|&(x, y)| m.get(x, y)).count();
                    best = best.max(n as i64);
                }
            }
            self.look.reference = best;
        } else {
            let n = if m.w >= m.h {
                (0..m.w).filter(|&x| (0..m.h).filter(|&y| m.get(x, y)).count() as f64 / m.h.max(1) as f64 >= 0.3).count()
            } else {
                (0..m.h).filter(|&y| (0..m.w).filter(|&x| m.get(x, y)).count() as f64 / m.w.max(1) as f64 >= 0.3).count()
            };
            self.look.reference = n as i64;
        }
    }

    pub fn show(&mut self, ctx: &egui::Context, sh: &mut Shared) -> Done<(Region, Look)> {
        let p = sh.pal.clone();
        self.shot.poll(ctx, sh);
        if self.test.due(ctx)
            && let Some(r) = self.fields.get() {
                self.test.run(ctx, move || grab_region(r.x, r.y, r.w, r.h));
            }
        if let Some(c) = self.test.take() {
            self.set_crop(c);
        }
        let title = if self.icons { tr("Ler ícones da tela") } else { tr("Ler barra da tela") };
        let ((), ok, cancel) = modal(ctx, &p, "look", &title, Some("OK"), |ui| {
            ui.set_max_width(580.0);
            ui.label(if self.icons {
                tr("Para contar ícones (ex.: corações de vida): marque a região com os ícones (Print em 3 s e arraste no print). Depois clique num ícone cheio na imagem abaixo para a cor cheia e num ícone vazio para a cor vazia. Vai para a variável como cheios/total, ex.: 2.75/4.")
            } else {
                tr("Para medir uma barra (ex.: vida): marque a região só com a barra, de ponta a ponta (Print em 3 s e arraste no print). Depois clique na parte cheia da barra na imagem abaixo. Vai para a variável em porcentagem, ex.: 70.")
            });
            ui.add_space(8.0);
            if self.fields.ui(ui)
                && let (Some(v), Some(r)) = (&self.shot.viewer, self.fields.get()) {
                    let c = v.crop(r);
                    self.set_crop(c);
                }
            ui.horizontal(|ui| {
                let l = self.shot.label(ui.ctx(), &tr("Print em 3 s"));
                if ui.add_enabled(!self.shot.busy(), egui::Button::new(l)).clicked() {
                    self.shot.start();
                }
                if ui.add_enabled(!self.test.busy(), egui::Button::new(self.test.label(ui.ctx()))).clicked() && need_ddocr(sh, false) {
                    match self.fields.get() {
                        Some(r) if r.chosen() => self.test.start(),
                        _ => sh.alert(tr("Escolha a região primeiro (Print em 3 s, ou digite X, Y, largura e altura).")),
                    }
                }
            });
            ui.add_space(8.0);
            egui::Frame::new().fill(p.panel).stroke(Stroke::new(1.0, p.line)).show(ui, |ui| {
                ui.set_min_size(vec2(500.0, 90.0));
                if let Some(crop) = &self.crop {
                    let tex = self.tex.get_or_insert_with(|| texture(ui.ctx(), "look", crop)).clone();
                    if let Some((x, y)) = clickable_image(ui, &p, &tex, crop, 500.0, 150.0) {
                        let col = Some(rgb_hex(crop.rgb_at(x, y)));
                        if self.pick_empty {
                            self.look.empty = col;
                        } else {
                            self.look.full = col;
                            if self.icons && self.look.empty.is_none() {
                                self.pick_empty = true;
                            }
                        }
                    }
                }
            });
            ui.horizontal(|ui| {
                if self.icons {
                    ui.label(tr("Clicar na imagem escolhe a:"));
                    ui.radio_value(&mut self.pick_empty, false, tr("cor cheia"));
                    ui.radio_value(&mut self.pick_empty, true, tr("cor vazia"));
                } else {
                    muted(ui, &p, &tr("Clique na parte cheia da barra para escolher a cor cheia."));
                }
            });
            ui.horizontal(|ui| {
                ui.label(tr("Cor cheia:"));
                swatch(ui, &p, self.look.full.as_deref());
                ui.label(self.look.full.clone().unwrap_or_else(|| tr("nenhuma")));
                if self.icons {
                    ui.add_space(16.0);
                    ui.label(tr("Cor vazia:"));
                    swatch(ui, &p, self.look.empty.as_deref());
                    ui.label(self.look.empty.clone().unwrap_or_else(|| tr("nenhuma")));
                    if ui.button(tr("Limpar")).clicked() {
                        self.look.empty = None;
                    }
                }
            });
            ui.horizontal(|ui| {
                ui.label(tr("Tolerância de cor:"));
                super::int_field(ui, &mut self.tol, 50.0);
                if self.icons {
                    ui.add_space(16.0);
                    ui.label(tr("Frações:"));
                    let steps = vec![(1.0, tr("só ícones inteiros")), (0.5, tr("meio ícone")), (0.25, tr("quarto de ícone"))];
                    combo(ui, "look_step", &mut self.look.step, &steps, 150.0);
                }
            });
            ui.horizontal(|ui| {
                if ui.button(tr("Calibrar com esta imagem")).clicked() {
                    self.calibrate(sh);
                }
                let n = self.look.reference.to_string();
                let t = match (self.icons, self.look.reference) {
                    (true, 0) => tr("Sem calibrar: o ícone mais cheio de cada leitura vale 1 (use uma imagem com um ícone cheio)"),
                    (true, _) => trf("Ícone cheio = {n} pixels", &[("n", &n)]),
                    (false, 0) => tr("Sem calibrar: a barra cheia é a região inteira (use uma imagem com a barra cheia)"),
                    (false, _) => trf("Barra cheia = {n} colunas", &[("n", &n)]),
                };
                muted(ui, &p, &t);
            });
            ui.add_space(8.0);
            let status = match (&self.crop, self.current()) {
                (None, _) => Status::new(tr("Tire um print ou clique em Testar agora para ver a região aqui."), Tone::Plain),
                (Some(_), Ok(l)) if l.full.is_none() => Status::new(tr("Clique na imagem para escolher a cor cheia."), Tone::Plain),
                (Some(c), Ok(l)) => {
                    let v = read_image_value(self.icons, c, &l) + if self.icons { "" } else { "%" };
                    Status::new(trf("Resultado nesta imagem: {v}", &[("v", &v)]), Tone::Info)
                }
                (Some(_), Err(e)) => Status::new(e, Tone::Bad),
            };
            status.show(ui, &p);
        });
        if let ViewerEvent::SetRegion(r) = self.shot.show(ctx, &p, &[], self.fields.get()) {
            self.fields.set(r);
            let c = self.shot.viewer.as_ref().and_then(|v| v.crop(r));
            self.set_crop(c);
        }
        if ok {
            let res = self.fields.checked().and_then(|r| {
                let l = self.current()?;
                if l.full.is_none() {
                    return Err(tr("Clique na imagem para escolher a cor cheia."));
                }
                Ok((r, l))
            });
            match res {
                Ok(v) => return Done::Ok(v),
                Err(e) => sh.error(e),
            }
        }
        if cancel { Done::Cancel } else { Done::Open }
    }
}
