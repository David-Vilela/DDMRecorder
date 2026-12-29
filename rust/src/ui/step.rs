//! "Insert step" / "Edit step".

use std::sync::Arc;
use std::time::Duration;

use eframe::egui::{self, RichText};
use serde_json::{Map, Value, json};

use super::cond::{CondDialog, check_cond_ready, kind_items, name_combo};
use super::ocr::{LookDialog, OcrRegionDialog, PickDialog, RegionResult, TeachDialog, Tester, need_ddocr};
use super::{Countdown, Done, Shared, combo, modal, muted, parse_int};
use crate::ddocr::Region;
use crate::hotkeys::{EXT_VKS, key_choice_list};
use crate::i18n::{tr, trf};
use crate::imaging::{Look, read_image_value};
use crate::macros::{
    Button, Cond, CondKind, ReadMode, Step, WHEN_EVERY_DEFAULT, WHEN_EVERY_MIN, WHEN_LIMIT_DEFAULT, look_to_json, region_summary,
    region_to_json,
};
use crate::text::{format_number, pick_summary, pick_text, to_marked};
use crate::win::{cursor_pos, grab_region, key_name, map_vk_to_scan};

pub fn type_label(t: &str) -> String {
    tr(match t {
        "click" => "Clique (apertar + soltar)",
        "key_press" => "Tecla (apertar + soltar)",
        "move" => "Mover o mouse",
        "mouse_down" => "Botão do mouse: apertar",
        "mouse_up" => "Botão do mouse: soltar",
        "wheel" => "Rolagem",
        "key_down" => "Tecla: apertar",
        "key_up" => "Tecla: soltar",
        "wait" => "Só esperar",
        "goto" => "Ir para o passo # (salto)",
        "group" => "Grupo (só organiza)",
        "if" => "Se (condição)",
        "while" => "Enquanto (condição)",
        "for" => "Repetir N vezes",
        "when" => "Quando (espera a condição, com tempo máximo)",
        "else" => "Senão (quando a condição do Se/Quando for falsa)",
        "set_var" => "Variável: definir valor",
        "add_var" => "Variável: somar",
        "read_var" => "Variável: ler da tela",
        other => other,
    })
}

const BLOCK_TYPES: [&str; 5] = ["group", "if", "while", "for", "when"];
const EDIT_TYPES: [&str; 11] = ["move", "mouse_down", "mouse_up", "wheel", "key_down", "key_up", "wait", "goto", "set_var", "add_var", "read_var"];
const VAR_STEPS: [&str; 3] = ["set_var", "add_var", "read_var"];

enum Child {
    Cond(Box<CondDialog>),
    Region(Box<OcrRegionDialog>),
    Look(Box<LookDialog>),
    Pick(PickDialog),
    Teach(Box<TeachDialog>),
}

pub struct StepDialog {
    insert: bool,
    types: Vec<&'static str>,
    t: &'static str,
    n_steps: usize,
    n_selected: usize,
    wait: String,
    x: String,
    y: String,
    button: Button,
    delta: String,
    horizontal: bool,
    hold: String,
    cam: bool,
    has_delta: bool,
    dx: String,
    dy: String,
    key: Option<(u16, u16, bool)>,
    key_prev: [bool; 256],
    key_choice: u16,
    name: String,
    count: String,
    target: String,
    cond: Cond,
    conds: Vec<Cond>,
    every: String,
    limit: String,
    var_names: Vec<String>,
    vname: String,
    value: String,
    amount: String,
    region: Region,
    read_mode: ReadMode,
    read_profile: Option<String>,
    read_look: Option<Look>,
    pick: String,
    roman: bool,
    wrap: bool,
    cap: Option<Countdown>,
    test: Tester<(Option<crate::win::Bgra>, Option<String>, String)>,
    read_last: Option<(crate::win::Bgra, Option<String>)>,
    result: super::ocr::Status,
    child: Option<Child>,
}

fn s(v: &Map<String, Value>, k: &str) -> Option<String> {
    v.get(k).map(|x| x.as_str().map_or_else(|| x.to_string(), String::from))
}

impl StepDialog {
    pub fn new(step: Option<&Step>, insert: bool, default_xy: (i32, i32), n_selected: usize, n_steps: usize, allow_else: bool, var_names: Vec<String>) -> StepDialog {
        let st = step.map_or_else(|| json!({"type": "click", "wait": 100}), Step::to_json);
        let st = st.as_object().cloned().unwrap_or_default();
        let ty = s(&st, "type").unwrap_or_else(|| "click".into());
        let types: Vec<&'static str> = if insert {
            let mut v = vec!["click", "key_press"];
            v.extend(EDIT_TYPES);
            v.extend(BLOCK_TYPES);
            if allow_else {
                v.push("else");
            }
            v
        } else if BLOCK_TYPES.contains(&ty.as_str()) {
            BLOCK_TYPES.to_vec()
        } else {
            EDIT_TYPES.to_vec()
        };
        let t = types.iter().copied().find(|x| *x == ty).unwrap_or(types[0]);
        let read = step.and_then(|s| if let crate::macros::Kind::ReadVar(r) = &s.kind { Some(r.clone()) } else { None });
        let cond = step.and_then(|s| s.kind.cond()).cloned().unwrap_or_default();
        let (key, kvk) = match step.map(|s| &s.kind) {
            Some(crate::macros::Kind::KeyDown { vk, scan, ext } | crate::macros::Kind::KeyUp { vk, scan, ext }) => (Some((*vk, *scan, *ext)), *vk),
            _ => (None, 0),
        };
        let is_var = VAR_STEPS.contains(&t);
        let first_var = var_names.first().cloned().unwrap_or_default();
        StepDialog {
            insert,
            t,
            n_steps,
            n_selected,
            wait: s(&st, "wait").unwrap_or_else(|| "0".into()),
            x: s(&st, "x").unwrap_or_else(|| default_xy.0.to_string()),
            y: s(&st, "y").unwrap_or_else(|| default_xy.1.to_string()),
            button: s(&st, "button").and_then(|b| Button::from_key(&b)).unwrap_or(Button::Left),
            delta: s(&st, "delta").unwrap_or_else(|| "120".into()),
            horizontal: st.get("horizontal").and_then(Value::as_bool).unwrap_or(false),
            hold: "50".into(),
            cam: st.get("cam").and_then(Value::as_bool).unwrap_or(false),
            has_delta: st.contains_key("dx"),
            dx: s(&st, "dx").unwrap_or_else(|| "0".into()),
            dy: s(&st, "dy").unwrap_or_else(|| "0".into()),
            key,
            key_prev: [false; 256],
            key_choice: kvk,
            name: if is_var { String::new() } else { s(&st, "name").unwrap_or_default() },
            count: s(&st, "count").unwrap_or_else(|| "2".into()),
            target: s(&st, "target").unwrap_or_else(|| "1".into()),
            conds: vec![cond.clone()],
            cond,
            every: s(&st, "every").unwrap_or_else(|| WHEN_EVERY_DEFAULT.to_string()),
            limit: s(&st, "limit").unwrap_or_else(|| WHEN_LIMIT_DEFAULT.to_string()),
            vname: if is_var { s(&st, "name").unwrap_or_else(|| first_var.clone()) } else { first_var },
            var_names,
            value: s(&st, "value").unwrap_or_default(),
            amount: st.get("amount").and_then(Value::as_f64).map_or_else(|| "1".into(), format_number),
            region: read.as_ref().map(|r| r.region).unwrap_or_default(),
            read_mode: read.as_ref().map_or(ReadMode::Text, |r| r.mode),
            read_profile: read.as_ref().and_then(|r| r.profile.clone()),
            read_look: read.as_ref().and_then(|r| r.look.clone()),
            pick: read.as_ref().and_then(|r| r.pick.clone()).unwrap_or_default(),
            roman: read.as_ref().is_some_and(|r| r.roman),
            wrap: n_selected > 0,
            cap: None,
            test: Tester::new(),
            read_last: None,
            result: super::ocr::Status::new(tr("Testar agora: 3 s para você ir ao jogo; depois mostra o valor que vai para a variável."), super::ocr::Tone::Plain),
            child: None,
            types,
        }
    }

    fn read_summary(&self) -> String {
        let r = region_summary(&self.region);
        if self.read_mode.is_ocr() {
            let prof = self.read_profile.clone().unwrap_or_else(|| tr("Padrão (automático)"));
            trf("Região: {r}  ·  perfil do DDOCR: {p}", &[("r", &r), ("p", &prof)])
        } else {
            match self.read_look.as_ref().and_then(|l| l.full.clone()) {
                Some(c) => trf("Região: {r}  ·  cor cheia {c}", &[("r", &r), ("c", &c)]),
                None => trf("Região: {r}  ·  falta escolher a cor", &[("r", &r)]),
            }
        }
    }

    fn set_key(&mut self, vk: u16) {
        self.key = Some((vk, map_vk_to_scan(vk), EXT_VKS.contains(&vk)));
        self.key_choice = vk;
    }

    /// While the key field has the focus: the key that was just pressed (read from Windows, so Shift,
    /// Alt and the Windows key also count).
    fn capture_key(&mut self, ctx: &egui::Context) {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
        ctx.request_repaint_after(Duration::from_millis(30));
        let mut hit = None;
        for vk in 8u16..255 {
            if matches!(vk, 0x10..=0x12) {
                continue; // the generic Shift/Ctrl/Alt: the left/right ones say which
            }
            // SAFETY: plain call.
            let down = unsafe { GetAsyncKeyState(i32::from(vk)) } as u16 & 0x8000 != 0;
            if down && !self.key_prev[vk as usize] {
                hit = Some(vk);
            }
            self.key_prev[vk as usize] = down;
        }
        if let Some(vk) = hit {
            self.set_key(vk);
        }
    }

    fn edit_region(&mut self, sh: &mut Shared) {
        need_ddocr(sh, self.read_mode.is_ocr());
        self.child = Some(match self.read_mode {
            ReadMode::Icons | ReadMode::Bar => Child::Look(Box::new(LookDialog::new(self.read_mode == ReadMode::Icons, self.region, self.read_look.clone()))),
            _ => Child::Region(Box::new(OcrRegionDialog::new(self.region, None, self.read_mode == ReadMode::Digits, self.read_profile.clone(), sh))),
        });
    }

    fn edit_cond(&mut self, sh: &mut Shared) {
        self.child = Some(Child::Cond(Box::new(CondDialog::open(&self.cond, &self.var_names, sh))));
    }

    fn start_test(&mut self, sh: &mut Shared) {
        if !need_ddocr(sh, self.read_mode.is_ocr()) {
            return;
        }
        if !self.region.chosen() {
            sh.alert(tr("Escolha a região primeiro (Configurar)."));
            return;
        }
        if !self.read_mode.is_ocr() && self.read_look.as_ref().and_then(|l| l.full.as_ref()).is_none() {
            sh.alert(tr("Escolha a cor cheia (Configurar e clique na imagem)."));
            return;
        }
        self.test.start();
    }

    fn got_read(&mut self, g: Option<crate::win::Bgra>, val: Option<String>, err: String) {
        use super::ocr::{Status, Tone};
        let text_mode = self.read_mode.is_ocr();
        self.read_last = match (&g, text_mode) {
            (Some(g), true) => Some((g.clone(), val.clone())),
            _ => None,
        };
        let Some(val) = val else {
            let e = if text_mode { err } else { tr("não consegui ler essa região da tela") };
            self.result = Status::new(trf("Não deu para ler: {e}", &[("e", &e)]), Tone::Bad);
            return;
        };
        let read = if val.trim().is_empty() { tr("(nada)") } else { to_marked(&val) };
        let pick = self.pick.trim().to_string();
        if text_mode && (!pick.is_empty() || self.roman) {
            match pick_text(&val, &pick, self.roman) {
                None => self.result = Status::new(trf("Não achei \"{p}\" no texto lido: {t}", &[("p", &pick), ("t", &read)]), Tone::Bad),
                Some(got) => {
                    let got = if got.is_empty() { tr("(nada)") } else { got };
                    self.result = Status::new(trf("A variável recebe agora: {v}", &[("v", &got)]) + "\n" + &trf("Texto lido: {t}", &[("t", &read)]), Tone::Info);
                }
            }
            return;
        }
        self.result = Status::new(trf("A variável recebe agora: {v}", &[("v", &read)]), Tone::Info);
    }

    pub fn show(&mut self, ctx: &egui::Context, sh: &mut Shared) -> Done<(Vec<Step>, bool)> {
        let p = sh.pal.clone();
        if let Some(c) = self.cap
            && c.left(ctx).is_none() {
                self.cap = None;
                let (x, y) = cursor_pos();
                self.x = x.to_string();
                self.y = y.to_string();
            }
        if self.test.due(ctx) {
            let (r, mode, look) = (self.region, self.read_mode, self.read_look.clone());
            let (ocr, profiles, prof) = (Arc::clone(&sh.ocr), Arc::clone(&sh.profiles), self.read_profile.clone());
            self.test.run(ctx, move || {
                let g = grab_region(r.x, r.y, r.w, r.h);
                let val = g.as_ref().and_then(|g| match (mode, &look) {
                    (ReadMode::Icons | ReadMode::Bar, Some(l)) => Some(read_image_value(mode == ReadMode::Icons, g, l)),
                    (ReadMode::Icons | ReadMode::Bar, None) => None,
                    _ => {
                        let pr = prof.as_deref().and_then(|n| profiles.load(n));
                        ocr.read(g, pr.as_deref(), mode == ReadMode::Digits)
                    }
                });
                (g, val, ocr.error())
            });
        }
        if let Some((g, val, err)) = self.test.take() {
            self.got_read(g, val, err);
        }
        let title = if self.insert { tr("Inserir passo") } else { tr("Editar passo") };
        let types: Vec<(&'static str, String)> = self.types.iter().map(|t| (*t, type_label(t))).collect();
        let mut key_focus = false;
        let ((), ok, cancel) = modal(ctx, &p, "step", &title, Some("OK"), |ui| {
            ui.set_min_width(620.0);
            egui::Grid::new("step_top").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
                ui.label(tr("Tipo:"));
                let before = self.t;
                combo(ui, "step_type", &mut self.t, &types, 380.0);
                if self.t != before
                    && self.insert
                    && (BLOCK_TYPES.contains(&self.t) || matches!(self.t, "goto" | "else") || VAR_STEPS.contains(&self.t))
                    && self.wait == "100"
                {
                    self.wait = "0".into(); // blocks and jumps usually don't need a wait
                }
                ui.end_row();
                ui.label(tr("Espera antes deste passo (ms):"));
                super::int_field(ui, &mut self.wait, 100.0);
                ui.end_row();
            });
            ui.add_space(6.0);
            let t = self.t;
            let show = |f: &str| -> bool {
                let set: &[&str] = match t {
                    "click" => &["pos", "btn", "hold", "cam"],
                    "key_press" => &["key", "hold"],
                    "move" => &["pos", "cam", "delta"],
                    "mouse_down" | "mouse_up" => &["pos", "btn", "cam"],
                    "wheel" => &["pos", "wheel", "cam"],
                    "key_down" | "key_up" => &["key"],
                    "goto" => &["goto"],
                    "group" => &["name", "wrap"],
                    "if" | "while" => &["name", "cond", "wrap"],
                    "for" => &["name", "count", "wrap"],
                    "when" => &["name", "cond", "when", "wrap"],
                    "set_var" => &["var", "setval"],
                    "add_var" => &["var", "add"],
                    "read_var" => &["var", "region"],
                    _ => &[],
                };
                set.contains(&f)
            };
            if show("pos") {
                ui.horizontal(|ui| {
                    ui.label("X:");
                    super::int_field(ui, &mut self.x, 70.0);
                    ui.label("Y:");
                    super::int_field(ui, &mut self.y, 70.0);
                    let label = match self.cap.and_then(|c| c.left(ui.ctx())) {
                        Some(n) => trf("Posicione o mouse: {remaining}", &[("remaining", &n.to_string())]),
                        None => tr("Capturar posição do mouse (3 s)"),
                    };
                    if ui.add_enabled(self.cap.is_none(), egui::Button::new(label)).clicked() {
                        self.cap = Some(Countdown::start());
                    }
                });
            }
            if show("cam") {
                ui.horizontal(|ui| {
                    ui.checkbox(&mut self.cam, tr("Na câmera de jogo 3D (cursor escondido)"));
                    muted(ui, &p, &tr("(no modo Automático, não posiciona o cursor)"));
                });
            }
            if show("delta") {
                ui.horizontal(|ui| {
                    ui.label(tr("Deslocamento relativo  Δx:"));
                    super::int_field(ui, &mut self.dx, 60.0);
                    ui.label("Δy:");
                    super::int_field(ui, &mut self.dy, 60.0);
                    if ui.button(tr("⇄ Inverter vetor")).clicked() {
                        for v in [&mut self.dx, &mut self.dy] {
                            let t = v.trim();
                            if let Ok(n) = if t.is_empty() { Ok(0) } else { t.parse::<i64>() } {
                                *v = (-n).to_string();
                            }
                        }
                    }
                    muted(ui, &p, &tr("(usado na câmera; + = direita/baixo)"));
                });
            }
            if show("btn") {
                ui.horizontal(|ui| {
                    ui.label(tr("Botão:"));
                    let items: Vec<(Button, String)> = Button::ALL.iter().map(|b| (*b, b.label())).collect();
                    combo(ui, "step_btn", &mut self.button, &items, 110.0);
                });
            }
            if show("wheel") {
                ui.horizontal(|ui| {
                    ui.label(tr("Valor:"));
                    super::int_field(ui, &mut self.delta, 70.0);
                    ui.checkbox(&mut self.horizontal, tr("Horizontal"));
                    muted(ui, &p, &tr("(120 = 1 clique da roda; positivo = para cima/direita)"));
                });
            }
            if show("key") {
                ui.horizontal(|ui| {
                    ui.label(tr("Tecla:"));
                    let mut shown = self.key.map(|(vk, sc, ext)| key_name(vk, sc, ext)).unwrap_or_default();
                    let r = ui.add(egui::TextEdit::singleline(&mut shown).desired_width(140.0));
                    key_focus = r.has_focus();
                    ui.label(tr("(clique no campo e aperte a tecla)  ou:"));
                    let mut items: Vec<(u16, String)> = vec![(0, String::new())];
                    items.extend(key_choice_list().into_iter().map(|(n, vk)| (vk, n)));
                    let before = self.key_choice;
                    combo(ui, "step_keys", &mut self.key_choice, &items, 140.0);
                    if self.key_choice != before && self.key_choice != 0 {
                        self.set_key(self.key_choice);
                    }
                });
            }
            if show("name") {
                ui.horizontal(|ui| {
                    ui.label(tr("Nome (aparece na coluna Grupo(s)):"));
                    ui.add(egui::TextEdit::singleline(&mut self.name).desired_width(220.0));
                });
            }
            if show("count") {
                ui.horizontal(|ui| {
                    ui.label(tr("Repetir o bloco"));
                    super::int_field(ui, &mut self.count, 70.0);
                    muted(ui, &p, &tr("vez(es)   (0 = sem parar; o Interromper para)"));
                });
            }
            if show("cond") {
                ui.horizontal(|ui| {
                    ui.label(tr("Condição:"));
                    let mut kind = self.cond.kind();
                    if super::combo(ui, "step_ckind", &mut kind, &kind_items(), 200.0) {
                        let c = match self.conds.iter().find(|c| c.kind() == kind) {
                            Some(c) => c.clone(),
                            None if kind == CondKind::Var => {
                                Cond::Var { name: self.var_names.first().cloned().unwrap_or_default(), op: crate::macros::VarOp::Eq, value: String::new() }
                            }
                            None => Cond::empty_of(kind),
                        };
                        if !self.conds.iter().any(|x| x.kind() == kind) {
                            self.conds.push(c.clone());
                        }
                        self.cond = c;
                        self.edit_cond(sh); // opens the condition window right away
                    }
                    if ui.button(tr("Editar condição")).clicked() {
                        self.edit_cond(sh);
                    }
                });
                ui.label(RichText::new(self.cond.summary()).color(p.ink2));
            }
            if show("when") {
                ui.horizontal(|ui| {
                    ui.label(tr("Checar a cada"));
                    super::int_field(ui, &mut self.every, 60.0);
                    ui.label(tr("ms, por até"));
                    super::int_field(ui, &mut self.limit, 70.0);
                    muted(ui, &p, &tr("ms (entra assim que bater; se o tempo acabar, pula o bloco)"));
                });
            }
            if show("var") {
                ui.horizontal(|ui| {
                    ui.label(tr("Variável:"));
                    name_combo(ui, "step_vname", &mut self.vname, &self.var_names);
                    muted(ui, &p, &tr("(nome livre; maiúsculas não importam)"));
                });
            }
            if show("setval") {
                ui.horizontal(|ui| {
                    ui.label(tr("Valor:"));
                    ui.add(egui::TextEdit::singleline(&mut self.value).desired_width(200.0));
                    muted(ui, &p, &tr("(número ou texto)"));
                });
            }
            if show("add") {
                ui.horizontal(|ui| {
                    ui.label(tr("Somar:"));
                    ui.add(egui::TextEdit::singleline(&mut self.amount).desired_width(80.0));
                    muted(ui, &p, &tr("(negativo subtrai; a variável começa em 0)"));
                });
            }
            if show("region") {
                ui.horizontal(|ui| {
                    ui.label(tr("Ler:"));
                    let items: Vec<(ReadMode, String)> = ReadMode::ALL.iter().map(|m| (*m, m.label())).collect();
                    if combo(ui, "step_rmode", &mut self.read_mode, &items, 260.0) {
                        self.edit_region(sh);
                    }
                    if ui.button(tr("Configurar")).clicked() {
                        self.edit_region(sh);
                    }
                });
                ui.label(RichText::new(self.read_summary()).color(p.ink2));
                if self.read_mode.is_ocr() {
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.label(tr("Pegar só:"));
                        ui.label(RichText::new(pick_summary(&self.pick)).color(p.ink2));
                    });
                    ui.horizontal(|ui| {
                        let can = self.read_last.as_ref().is_some_and(|(_, v)| v.as_deref().is_some_and(|v| !v.is_empty()));
                        if ui.add_enabled(can, egui::Button::new(tr("Escolher a parte"))).clicked()
                            && let Some((_, Some(v))) = &self.read_last {
                                self.child = Some(Child::Pick(PickDialog::new(v, &self.pick, self.roman)));
                            }
                        ui.checkbox(&mut self.roman, tr("Romanos viram número (II = 2)"));
                    });
                    muted(ui, &p, &tr("Primeiro \"Testar agora\"; depois \"Escolher a parte\" e marque no texto lido o que vai para a variável."));
                }
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if ui.add_enabled(!self.test.busy(), egui::Button::new(self.test.label(ui.ctx()))).clicked() {
                        self.start_test(sh);
                    }
                    if ui.add_enabled(self.read_last.is_some(), egui::Button::new(tr("Leu errado? Ensinar"))).clicked()
                        && let Some((g, v)) = &self.read_last {
                            let prof = self.read_profile.clone().unwrap_or_default();
                            self.child = Some(Child::Teach(Box::new(TeachDialog::new(g.clone(), v.as_deref().unwrap_or(""), &prof, sh))));
                        }
                });
                self.result.show(ui, &p);
            }
            if show("goto") {
                ui.horizontal(|ui| {
                    ui.label(tr("Ir para o passo #"));
                    super::int_field(ui, &mut self.target, 60.0);
                    muted(ui, &p, &tr("(a macro continua a partir desse passo; o # acompanha se você inserir ou mover passos)"));
                });
            }
            if show("wrap") && self.insert && self.n_selected > 0 {
                let n = self.n_selected.to_string();
                ui.checkbox(&mut self.wrap, trf("Colocar os {n_selected} passo(s) selecionado(s) dentro do bloco", &[("n_selected", &n)]));
            }
            if show("hold") {
                ui.horizontal(|ui| {
                    ui.label(tr("Segurar por (ms):"));
                    super::int_field(ui, &mut self.hold, 70.0);
                });
            }
        });
        if key_focus {
            self.capture_key(ctx);
        } else {
            self.key_prev = [false; 256];
        }
        self.show_child(ctx, sh);
        if ok {
            match self.apply() {
                Ok(v) => return Done::Ok(v),
                Err(e) => sh.error(e),
            }
        }
        if cancel && self.child.is_none() { Done::Cancel } else { Done::Open }
    }

    fn show_child(&mut self, ctx: &egui::Context, sh: &mut Shared) {
        use super::ocr::{Status, Tone};
        let Some(child) = &mut self.child else { return };
        let mut close = false;
        match child {
            Child::Cond(d) => match d.show(ctx, sh) {
                Done::Open => {}
                Done::Cancel => close = true,
                Done::Ok(c) => {
                    close = true;
                    self.conds.retain(|x| x.kind() != c.kind());
                    self.conds.push(c.clone());
                    self.cond = c;
                }
            },
            Child::Region(d) => match d.show(ctx, sh) {
                Done::Open => {}
                Done::Cancel => close = true,
                Done::Ok(res) => {
                    close = true;
                    if let RegionResult::Region { region, profile } = res {
                        self.region = region;
                        self.read_profile = profile;
                    }
                }
            },
            Child::Look(d) => match d.show(ctx, sh) {
                Done::Open => {}
                Done::Cancel => close = true,
                Done::Ok((r, l)) => {
                    close = true;
                    self.region = r;
                    self.read_look = Some(l);
                }
            },
            Child::Pick(d) => match d.show(ctx, sh) {
                Done::Open => {}
                Done::Cancel => {
                    close = true;
                    self.roman = d.roman;
                }
                Done::Ok(rule) => {
                    close = true;
                    self.roman = d.roman;
                    self.pick = rule.clone();
                    if let Some((_, Some(v))) = &self.read_last {
                        let got = pick_text(v, &rule, self.roman).filter(|g| !g.is_empty()).unwrap_or_else(|| tr("(nada)"));
                        self.result = Status::new(trf("A variável recebe agora: {v}", &[("v", &got)]) + "\n" + &trf("Texto lido: {t}", &[("t", &to_marked(v))]), Tone::Info);
                    }
                }
            },
            Child::Teach(d) => {
                if let Done::Ok(name) = d.show(ctx, sh).into_done() {
                    close = true;
                    if let Some(name) = name {
                        self.result = Status::new(trf("Perfil \"{p}\" treinado. Clique em \"Testar agora\" para conferir.", &[("p", &name)]), Tone::Info);
                        self.read_profile = Some(name);
                    }
                }
            }
        }
        if close {
            self.child = None;
        }
    }

    fn apply(&mut self) -> Result<(Vec<Step>, bool), String> {
        let t = self.t;
        let wait = parse_int(&self.wait, &tr("Espera"), Some(0), None)?;
        let mk = |v: Value| Step::from_json(&v);
        let mut pos = Map::new();
        if matches!(t, "click" | "move" | "mouse_down" | "mouse_up" | "wheel") {
            pos.insert("x".into(), parse_int(&self.x, "X", None, None)?.into());
            pos.insert("y".into(), parse_int(&self.y, "Y", None, None)?.into());
            if self.cam {
                pos.insert("cam".into(), true.into());
            }
        }
        let with = |mut m: Map<String, Value>, extra: &Map<String, Value>| {
            m.extend(extra.clone());
            Value::Object(m)
        };
        let obj = |v: Value| v.as_object().cloned().unwrap_or_default();
        let button = self.button.key();
        if matches!(t, "key_press" | "key_down" | "key_up") && self.key.is_none() {
            return Err(tr("Escolha a tecla."));
        }
        let key = self.key.map_or_else(Map::new, |(vk, scan, ext)| obj(json!({"vk": vk, "scan": scan, "ext": ext})));
        if BLOCK_TYPES.contains(&t) {
            let mut start = obj(json!({"wait": wait, "type": t, "name": self.name.trim().chars().take(80).collect::<String>()}));
            if matches!(t, "if" | "while" | "when") {
                check_cond_ready(&self.cond)?;
                start.insert("cond".into(), self.cond.to_json());
            }
            if t == "when" {
                start.insert("every".into(), parse_int(&self.every, &tr("Checar a cada (ms)"), Some(WHEN_EVERY_MIN), Some(3_600_000))?.into());
                start.insert("limit".into(), parse_int(&self.limit, &tr("Tempo máximo (ms)"), Some(0), Some(86_400_000))?.into());
            }
            if t == "for" {
                start.insert("count".into(), parse_int(&self.count, &tr("Vezes"), Some(0), None)?.into());
            }
            let start = mk(Value::Object(start))?;
            if !self.insert {
                return Ok((vec![start], false));
            }
            let wrap = self.n_selected > 0 && self.wrap;
            return Ok(if wrap { (vec![start], true) } else { (vec![start, mk(json!({"wait": 0, "type": "end"}))?], false) });
        }
        if t == "else" {
            return Ok((vec![mk(json!({"wait": wait, "type": "else"}))?], false));
        }
        if VAR_STEPS.contains(&t) {
            let mut st = obj(json!({"wait": wait, "type": t, "name": self.vname}));
            match t {
                "set_var" => {
                    st.insert("value".into(), self.value.clone().into());
                }
                "add_var" => {
                    st.insert("amount".into(), self.amount.clone().into());
                }
                _ => {
                    if !self.region.chosen() {
                        return Err(tr("Escolha a região da tela de onde ler (Configurar)."));
                    }
                    st.insert("region".into(), region_to_json(&self.region));
                    st.insert("mode".into(), self.read_mode.key().into());
                    if self.read_mode.is_ocr() {
                        if let Some(p) = &self.read_profile {
                            st.insert("profile".into(), p.clone().into());
                        }
                        st.insert("pick".into(), self.pick.clone().into());
                        st.insert("roman".into(), self.roman.into());
                    } else {
                        match &self.read_look {
                            Some(l) if l.full.is_some() => {
                                st.insert("look".into(), look_to_json(l, self.read_mode == ReadMode::Icons));
                            }
                            _ => return Err(tr("Escolha a cor cheia (Configurar e clique na imagem).")),
                        }
                    }
                }
            }
            return Ok((vec![mk(Value::Object(st))?], false));
        }
        if t == "goto" {
            let target = parse_int(&self.target, &tr("Passo de destino"), Some(1), Some((self.n_steps as i64 + 2).max(1)))?;
            return Ok((vec![mk(json!({"wait": wait, "type": "goto", "target": target}))?], false));
        }
        let out: Vec<Value> = match t {
            "click" => {
                let hold = parse_int(&self.hold, &tr("Segurar"), Some(0), None)?;
                vec![
                    with(obj(json!({"wait": wait, "type": "mouse_down", "button": button})), &pos),
                    with(obj(json!({"wait": hold, "type": "mouse_up", "button": button})), &pos),
                ]
            }
            "key_press" => {
                let hold = parse_int(&self.hold, &tr("Segurar"), Some(0), None)?;
                vec![with(obj(json!({"wait": wait, "type": "key_down"})), &key), with(obj(json!({"wait": hold, "type": "key_up"})), &key)]
            }
            "move" => {
                let dx = parse_int(&self.dx, "Δx", None, None)?;
                let dy = parse_int(&self.dy, "Δy", None, None)?;
                let mut m = with(obj(json!({"wait": wait, "type": "move"})), &pos);
                if self.has_delta || dx != 0 || dy != 0 {
                    m = with(obj(m), &obj(json!({"dx": dx, "dy": dy})));
                }
                vec![m]
            }
            "mouse_down" | "mouse_up" => vec![with(obj(json!({"wait": wait, "type": t, "button": button})), &pos)],
            "wheel" => {
                let delta = parse_int(&self.delta, &tr("Valor da rolagem"), Some(-32768), Some(32767))?;
                if delta == 0 {
                    return Err(tr("O valor da rolagem não pode ser 0."));
                }
                vec![with(obj(json!({"wait": wait, "type": "wheel", "delta": delta, "horizontal": self.horizontal})), &pos)]
            }
            "key_down" | "key_up" => vec![with(obj(json!({"wait": wait, "type": t})), &key)],
            _ => vec![json!({"wait": wait, "type": "wait"})],
        };
        Ok((out.into_iter().map(mk).collect::<Result<Vec<_>, _>>()?, false))
    }
}
