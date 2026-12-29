//! The main window: buttons and status on top, the macro library and the F1–F12 keys on the left,
//! the editor of the selected macro on the right (fields, the steps table, the step buttons).
//! Small dialogs of this window (delete folder, adjust waits, trash reminder) are here too.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, Key, Modifiers, RichText, Sense, Stroke, vec2};
use egui_extras::{Column, TableBuilder};

use super::ask::Confirm;
use super::cond::CondDialog;
use super::ocr::DdocrDownloadDialog;
use super::options::OptionsDialog;
use super::step::StepDialog;
use super::timer::{TimerWindow, VarsWindow};
use super::tutorial::TutorialWindow;
use super::{APP_NAME, APP_VERSION, Done, Pal, Shared, band, chip, modal, muted, primary_button};
use crate::config::{Config, is_folder};
use crate::hooks::{Mode, Msg, Outbox, current_mods};
use crate::hotkeys::{Action, EXT_VKS, VK_F1};
use crate::i18n::{tr, trf};
use crate::library::{Entry, Library, TRASH_REMIND_COUNT, TRASH_REMIND_DAYS, TRASH_SNOOZE_DAYS, to_recycle_bin, trash_items};
use crate::macros::{
    Kind, Macro, MouseMode, ReadMode, Step, block_pairs, else_map, fmt_dur, fmt_s, macro_var_names, now_iso, open_block_at,
    region_summary, strip_orphans,
};
use crate::paths::{log_error, write_atomic};
use crate::player::{Player, RealScreen};
use crate::recording::Recording;
use crate::text::{fold_text, format_number};
use crate::win::{Sound, WinOutput, cursor_pos, key_name, map_vk_to_scan, screen_info};

const ROW_H: f32 = 24.0;
/// Something a menu item asks the window to do after the menu closes.
type AppCmd = Box<dyn FnOnce(&mut App)>;
type AppFn = fn(&mut App);
const LIB_ROW_H: f32 = 26.0;
const HELP_TEXT: &str = "ATALHOS (funcionam com o app aberto, mesmo em outra janela)

{rec}  começa a gravar
{save}  termina e SALVA a gravação (vai para a biblioteca e para o primeiro F livre)
{discard}  termina e DESCARTA a gravação
F1–F12  reproduz a macro encaixada nessa tecla
{stop}  interrompe a reprodução na hora (o Esc fica livre para as macros)

Para trocar esses atalhos: Opções > seção Atalhos.
{rec} e F1–F12 podem ser desligados na caixa \"Atalhos globais ligados\".
{save}, {discard} e {stop} só agem durante a gravação/reprodução.
\"Som ao concluir\" (acima da lista de passos): dois bipes quando a macro termina.

EDITOR
Duplo clique em \"Espera (ms)\", \"X\", \"Y\" ou \"Detalhe\" edita o valor direto (Enter confirma, Tab vai
para o próximo). No Detalhe de uma tecla, aperte a nova tecla; num movimento de câmera, digite Δx Δy.
Duplo clique em outra coluna ou Enter: editar o passo.  Delete: excluir.
Ctrl+Z desfaz, Ctrl+Y refaz.  Ctrl+A seleciona todos os passos.
↑/↓ do teclado: passo de cima/de baixo.  Home/End: primeiro/último.  Com Shift: seleciona até lá.
Botões ↑ ↓: mudam a ordem; segurando, continuam movendo.
Ctrl+C copia, Ctrl+X recorta e Ctrl+V cola os passos selecionados (também em outra macro).
Ctrl+M mescla movimentos do mouse seguidos num só (soma os deslocamentos e as esperas).
Tudo é salvo automaticamente na pasta \"macros\".

GRUPOS, SE, ENQUANTO, REPETIR, IR PARA
Ctrl+G (ou botão Agrupar) agrupa os passos selecionados; Ctrl+Shift+G desagrupa.
Ou: duplo clique na coluna \"Grupo(s)\" do primeiro passo e depois do último.
Setinha ao lado do nome abre/fecha o grupo. Duplo clique no nome: renomear.
A linha do grupo selecionada vale pelo grupo inteiro (copiar, mover, excluir).
Linha \"fim\": ↑/↓ muda onde o bloco termina; Delete desfaz o bloco e mantém os passos.
Inserir > Se / Enquanto / Repetir N vezes / Ir para o passo #.
Dentro de um Se, Inserir também oferece Senão: o que vem depois dele roda quando a condição é falsa.
Se e Enquanto usam \"Comparar imagem\": cor de pixels na tela. Com a janela aberta,
ponha o mouse no ponto e aperte {rec} para guardar posição e cor;
{save} salva e fecha, {discard} cancela (funcionam com o jogo na frente).
Se o mouse não serve no jogo: \"Print em 3 s\" tira um print da tela e você clica no ponto na imagem
(roda = zoom, arrastar com a roda apertada = mover, clique direito na marcação = tira o pixel).
{stop} interrompe também laços sem fim (Enquanto, Repetir 0 vezes, Ir para).

BIBLIOTECA
Arraste uma macro (ou várias selecionadas) para mudar a ordem.
Pastas: \"Nova pasta\"; arraste macros até o meio da linha da pasta para pôr dentro;
F2 renomeia; botão direito: mover para pasta, tirar da pasta, excluir pasta (as macros ficam).
Ctrl+clique / Shift+clique / Ctrl+A seleciona várias macros para Duplicar, Excluir ou Exportar de uma vez.

JOGOS 3D (câmera segue o mouse)
Campo \"Mouse\" da macro: Automático (padrão) reproduz a câmera como movimento relativo
nos trechos em que o cursor estava escondido. Se a câmera não mexer, use \"Relativo (câmera 3D)\".
Macros gravadas antes desta versão precisam ser gravadas de novo.

Guia completo e limitações: GUIA.txt, na pasta do programa.";

// ------------------------------------------------------------------ step rows

/// Kind of row: decides its colours.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Tag {
    Block,
    End,
    Else,
    Var,
    Goto,
    Move,
    Mouse,
    Wheel,
    Key,
    Wait,
}

/// Text of the "Grupo(s)" column: the block's name (or its type), "Senão", or nothing.
fn group_text(st: &Step) -> String {
    if let Some(b) = st.kind.block() {
        return if b.name.is_empty() { st.kind.block_label().unwrap_or_default() } else { b.name.clone() };
    }
    if st.kind == Kind::Else { tr("Senão") } else { String::new() }
}

fn end_label(start: &Step) -> String {
    let name = group_text(start);
    if matches!(start.kind, Kind::While(..) | Kind::For(..)) {
        trf("fim: {name}  ↺ volta ao início", &[("name", &name)])
    } else {
        trf("fim: {name}", &[("name", &name)])
    }
}

/// (steps inside, sum of the waits) of a closed block; None when it is open.
fn inner_info(steps: &[Step], i: usize, pairs: &[Option<usize>]) -> Option<(usize, i64)> {
    let b = steps[i].kind.block()?;
    let e = pairs[i]?;
    if !b.collapsed || e < i {
        return None;
    }
    Some((e - i - 1, steps[i + 1..=e].iter().map(|s| s.wait).sum()))
}

/// The columns #, Momento, Espera, Ação, X, Y, Detalhe of a step.
fn step_view(i: usize, st: &Step, t: i64, inner: Option<(usize, i64)>) -> ([String; 7], Tag) {
    let (n, ts, w) = ((i + 1).to_string(), fmt_s(t), st.wait.to_string());
    let row = |act: String, x: String, y: String, det: String| [n.clone(), ts.clone(), w.clone(), act, x, y, det];
    let (mut x, mut y, mut det) = (String::new(), String::new(), String::new());
    if let Some((px, py)) = st.kind.xy() {
        (x, y) = (px.to_string(), py.to_string());
    }
    if st.kind.is_block_start() {
        let act = match &st.kind {
            Kind::Group(_) => tr("Grupo"),
            Kind::For(_, count) => {
                if *count != 0 { trf("Repetir {n}×", &[("n", &count.to_string())]) } else { tr("Repetir sem parar") }
            }
            Kind::When { cond, every, limit, .. } => {
                det = cond.summary() + &trf("  ·  a cada {v0} ms", &[("v0", &every.to_string())]);
                trf("Quando (até {v0} ms)", &[("v0", &limit.to_string())])
            }
            Kind::If(_, c) => {
                det = c.summary();
                tr("Se (condição)")
            }
            Kind::While(_, c) => {
                det = c.summary();
                tr("Enquanto (condição)")
            }
            _ => String::new(),
        };
        if let Some((k, ms)) = inner {
            let more = trf("▸ {v0} passo(s) escondido(s), {v1} ms", &[("v0", &k.to_string()), ("v1", &ms.to_string())]);
            det = if det.is_empty() { more } else { det + "  ·  " + &more };
        }
        return (row(act, String::new(), String::new(), det), Tag::Block);
    }
    let (act, tag) = match &st.kind {
        Kind::End => return (row(tr("fim do bloco"), String::new(), String::new(), String::new()), Tag::End),
        Kind::Else => {
            let d = tr("↓ roda quando a condição for falsa (ou o tempo do Quando acabar)");
            return (row(tr("Senão"), String::new(), String::new(), d), Tag::Else);
        }
        Kind::SetVar { name, value } => {
            let v = if value.is_empty() { "\"\"".to_string() } else { value.clone() };
            return (row(tr("Variável: definir"), String::new(), String::new(), format!("{name} = {v}")), Tag::Var);
        }
        Kind::AddVar { name, amount } => {
            let sign = if *amount >= 0.0 { '+' } else { '−' };
            let d = format!("{name} {sign} {}", format_number(amount.abs()));
            return (row(tr("Variável: somar"), String::new(), String::new(), d), Tag::Var);
        }
        Kind::ReadVar(r) => {
            let key = match r.mode {
                ReadMode::Text => "{name} ← texto em {r}",
                ReadMode::Digits => "{name} ← números em {r}",
                ReadMode::Icons => "{name} ← ícones em {r}",
                ReadMode::Bar => "{name} ← barra (%) em {r}",
            };
            let mut d = trf(key, &[("name", &r.name), ("r", &region_summary(&r.region))]);
            if let Some(p) = r.profile.as_deref().filter(|p| !p.is_empty()) {
                d += &format!("  · {}", trf("perfil {p}", &[("p", p)]));
            }
            if let Some(p) = r.pick.as_deref().filter(|p| !p.is_empty()) {
                d += &format!("  · {}", trf("pega {p}", &[("p", p)]));
            }
            if r.roman {
                d += &format!("  · {}", tr("romanos → número"));
            }
            return (row(tr("Variável: ler da tela"), String::new(), String::new(), d), Tag::Var);
        }
        Kind::Goto { target } => {
            let t = target.to_string();
            let d = tr("↺ continua a partir do passo #%d").replace("%d", &t);
            return (row(trf("Ir para o passo #{v0}", &[("v0", &t)]), String::new(), String::new(), d), Tag::Goto);
        }
        Kind::Move { rel, cam, .. } => {
            if let (true, Some((dx, dy))) = (*cam, rel) {
                det = format!("Δx {dx:+}   Δy {dy:+}");
            }
            (if *cam { tr("Mover câmera") } else { tr("Mover mouse") }, Tag::Move)
        }
        Kind::MouseDown { button, .. } => (trf("Botão {b} ↓ apertar", &[("b", &button.label())]), Tag::Mouse),
        Kind::MouseUp { button, .. } => (trf("Botão {b} ↑ soltar", &[("b", &button.label())]), Tag::Mouse),
        Kind::Wheel { delta, horizontal, .. } => {
            let act = match (*horizontal, *delta > 0) {
                (true, true) => tr("Rolagem →"),
                (true, false) => tr("Rolagem ←"),
                (false, true) => tr("Rolagem ↑"),
                (false, false) => tr("Rolagem ↓"),
            };
            let clicks = format_number(f64::from(delta.abs()) / 120.0);
            det = trf("{v0:g} clique(s) da roda  (valor {d})", &[("v0:g", &clicks), ("d", &delta.to_string())]);
            (act, Tag::Wheel)
        }
        Kind::KeyDown { vk, scan, ext } => {
            det = key_name(*vk, *scan, *ext);
            (tr("Tecla ↓ apertar"), Tag::Key)
        }
        Kind::KeyUp { vk, scan, ext } => {
            det = key_name(*vk, *scan, *ext);
            (tr("Tecla ↑ soltar"), Tag::Key)
        }
        _ => (tr("Só esperar"), Tag::Wait),
    };
    if !matches!(st.kind, Kind::Move { .. }) && st.kind.cam() {
        let c = tr("na câmera (sem posicionar)");
        det = if det.is_empty() { c } else { det + "  ·  " + &c };
    }
    (row(act, x, y, det), tag)
}

/// For each step: (colour, level, is the block's start) of the group it is in, or None outside groups.
fn group_ctx(steps: &[Step], pairs: &[Option<usize>]) -> Vec<Option<(usize, usize, bool)>> {
    let (mut out, mut stack, mut n_top): (Vec<_>, Vec<(usize, usize)>, usize) = (Vec::new(), Vec::new(), 0);
    for (i, st) in steps.iter().enumerate() {
        if st.kind.is_block_start() && pairs[i].is_some() {
            let hue = match stack.last() {
                Some(&(_, h)) => h,
                None => {
                    n_top += 1;
                    (n_top - 1) % 4
                }
            };
            stack.push((i, hue));
            out.push(Some((hue, stack.len(), true)));
        } else if st.kind == Kind::End && stack.last().is_some_and(|&(s, _)| pairs[i] == Some(s)) {
            let &(_, hue) = stack.last().expect("stack");
            out.push(Some((hue, stack.len(), false)));
            stack.pop();
        } else {
            out.push(stack.last().map(|&(_, h)| (h, stack.len(), false)));
        }
    }
    out
}

/// Row colours (background, text) from the kind of row and the group it is in.
fn row_colors(p: &Pal, tag: Tag, ctx: Option<(usize, usize, bool)>) -> (Color32, Color32) {
    let (bg, fg) = match tag {
        Tag::Move => (p.field, p.move_ink),
        Tag::Mouse => (p.row_mouse, p.ink),
        Tag::Wheel => (p.row_wheel, p.ink),
        Tag::Key => (p.row_key, p.ink),
        Tag::Wait => (p.row_wait, p.ink),
        Tag::Block => (p.row_block, p.ink),
        Tag::Else => (p.row_else, p.else_ink),
        Tag::End => (p.row_end, p.end_ink),
        Tag::Goto => (p.row_goto, p.ink),
        Tag::Var => (p.row_var, p.ink),
    };
    match ctx {
        Some((hue, level, header)) if tag != Tag::Else => (p.group_tint(hue, level, header), fg),
        _ => (bg, fg),
    }
}

/// The rows of the steps table, in screen order: (step, depth). Hidden moves are left out; with
/// `all` false, so are the steps inside closed blocks. The steps of an Else hang under its line.
fn tree_rows(steps: &[Step], show_moves: bool, all: bool) -> Vec<(usize, usize)> {
    let (pairs, _) = block_pairs(steps);
    let else_ok: HashSet<usize> = else_map(steps).values().copied().collect();
    // (is an Else frame, closed)
    let mut stack: Vec<(bool, bool)> = Vec::new();
    let mut out = Vec::new();
    for (i, st) in steps.iter().enumerate() {
        if st.kind == Kind::End && stack.last().is_some_and(|f| f.0) {
            stack.pop(); // end of the If: leaves the Else, back to the If's level
        }
        let hidden = !all && stack.iter().any(|f| f.1);
        if !hidden && (show_moves || !matches!(st.kind, Kind::Move { .. })) {
            out.push((i, stack.len()));
        }
        if st.kind.is_block_start() && pairs[i].is_some() {
            stack.push((false, st.kind.block().is_some_and(|b| b.collapsed)));
        } else if st.kind == Kind::Else && else_ok.contains(&i) {
            stack.push((true, false));
        } else if st.kind == Kind::End && !stack.is_empty() {
            stack.pop();
        }
    }
    out
}

/// After steps were inserted, deleted or moved, each "Go to #n" points again to the same step as
/// before, at its new number. A target that was deleted keeps its number. `tags[k]` = old index of
/// the step now at k (None = a new step).
fn fix_gotos(steps: &mut [Step], tags: &[Option<usize>]) {
    let old_len = tags.iter().flatten().max().map_or(0, |m| m + 1);
    let mut pos = vec![None; old_len];
    for (new, t) in tags.iter().enumerate() {
        if let Some(o) = t {
            pos[*o] = Some(new);
        }
    }
    for s in steps.iter_mut() {
        if let Kind::Goto { target } = &mut s.kind
            && *target >= 1 && (*target as usize) <= old_len
                && let Some(n) = pos[*target as usize - 1] {
                    *target = n as i64 + 1;
                }
    }
}

/// Window position "WxH+X+Y" falls on some monitor? (Windows puts a minimized window at -32000.)
fn geometry_on_screen(geo: &str) -> Option<(i32, i32, i32, i32)> {
    let re = regex::Regex::new(r"^(\d+)x(\d+)\+(-?\d+)\+(-?\d+)$").expect("regex");
    let c = re.captures(geo)?;
    let n = |k: usize| c[k].parse::<i32>().ok();
    let (w, h, x, y) = (n(1)?, n(2)?, n(3)?, n(4)?);
    if x <= -30000 || y <= -30000 {
        return None;
    }
    use windows_sys::Win32::Foundation::POINT;
    use windows_sys::Win32::Graphics::Gdi::MonitorFromPoint;
    // SAFETY: plain query; 0 = MONITOR_DEFAULTTONULL.
    let mon = unsafe { MonitorFromPoint(POINT { x: x + w.min(400) / 2, y: y + 8 }, 0) };
    (!mon.is_null()).then_some((w, h, x, y))
}

pub fn saved_geometry(geo: &str) -> Option<(i32, i32, i32, i32)> {
    geometry_on_screen(geo)
}

/// The F1..F12 key: a square #2E529E block with the text in white pixels.
fn key_block(painter: &egui::Painter, rect: egui::Rect, text: &str, p: &Pal) {
    const PIX: [(char, [&str; 5]); 11] = [
        ('F', ["111", "100", "110", "100", "100"]),
        ('0', ["111", "101", "101", "101", "111"]),
        ('1', ["010", "110", "010", "010", "111"]),
        ('2', ["111", "001", "111", "100", "111"]),
        ('3', ["111", "001", "111", "001", "111"]),
        ('4', ["101", "101", "111", "001", "001"]),
        ('5', ["111", "100", "111", "001", "111"]),
        ('6', ["111", "100", "111", "101", "111"]),
        ('7', ["111", "001", "001", "001", "001"]),
        ('8', ["111", "101", "111", "101", "111"]),
        ('9', ["111", "101", "111", "001", "111"]),
    ];
    painter.rect_filled(rect, 0.0, p.primary);
    let s = 2.0;
    let n = text.chars().count() as f32;
    let tw = n * 3.0 * s + (n - 1.0) * s;
    let (x0, y0) = (rect.center().x - tw / 2.0, rect.center().y - 2.5 * s);
    for (k, ch) in text.chars().enumerate() {
        let Some((_, rows)) = PIX.iter().find(|(c, _)| *c == ch) else { continue };
        let cx = x0 + k as f32 * 4.0 * s;
        for (ry, row) in rows.iter().enumerate() {
            for (rx, bit) in row.chars().enumerate() {
                if bit == '1' {
                    let r = egui::Rect::from_min_size(egui::pos2(cx + rx as f32 * s, y0 + ry as f32 * s), vec2(s, s));
                    painter.rect_filled(r, 0.0, p.on_primary);
                }
            }
        }
    }
}

fn folder_icon(painter: &egui::Painter, at: egui::Pos2, p: &Pal) {
    let r = |x0: f32, y0: f32, x1: f32, y1: f32| egui::Rect::from_min_max(at + vec2(x0, y0), at + vec2(x1, y1));
    painter.rect_filled(r(0.0, 1.0, 8.0, 4.0), 0.0, p.on_primary);
    painter.rect_filled(r(0.0, 3.0, 16.0, 14.0), 0.0, p.on_primary);
    painter.rect_filled(r(1.0, 2.0, 7.0, 4.0), 0.0, p.primary);
    painter.rect_filled(r(1.0, 4.0, 15.0, 13.0), 0.0, p.primary);
    painter.rect_filled(r(3.0, 6.0, 13.0, 7.0), 0.0, p.on_primary);
}

/// The label without the symbol in front (✔ ✖ ▶ ▸ ■): only the ● of Gravar stays.
fn plain(text: &str) -> String {
    text.trim_start_matches(['✔', '✖', '▶', '▸', '■', ' ']).trim().to_string()
}

fn safe_name(name: &str) -> String {
    let re = regex::Regex::new(r#"[<>:"/\\|?*]+"#).expect("regex");
    let s = re.replace_all(name, "_").trim().to_string();
    if s.is_empty() { "macro".into() } else { s }
}

// ------------------------------------------------------------------ small dialogs

/// Delete folder: Sim = only the folder (macros stay); "Apagar macros dentro da pasta" = folder and
/// macros (to macros\trash); Não = nothing.
pub struct FolderDeleteDialog {
    question: String,
    n_inside: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum FolderChoice {
    Keep,
    All,
}

impl FolderDeleteDialog {
    pub fn show(&mut self, ctx: &egui::Context, p: &Pal) -> Done<FolderChoice> {
        let mut res = Done::Open;
        let m = egui::Modal::new(egui::Id::unique("folder_delete")).frame(egui::Frame::new().fill(p.bg).stroke(Stroke::new(1.0, p.line)).inner_margin(14)).show(ctx, |ui| {
            ui.set_max_width(560.0);
            ui.label(format!("{}{}", self.question, tr("\n\nAs macros de dentro NÃO são apagadas: ficam na biblioteca, fora de pasta.")));
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                let danger = trf("Apagar macros dentro da pasta ({n_inside})", &[("n_inside", &self.n_inside.to_string())]);
                if ui.add_enabled(self.n_inside > 0, egui::Button::new(danger)).clicked() {
                    res = Done::Ok(FolderChoice::All);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button(tr("Não")).clicked() {
                        res = Done::Cancel;
                    }
                    if ui.button(tr("Sim")).clicked() || ui.input(|i| i.key_pressed(Key::Enter)) {
                        res = Done::Ok(FolderChoice::Keep);
                    }
                });
            });
        });
        if m.should_close() && matches!(res, Done::Open) {
            res = Done::Cancel;
        }
        res
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum AdjOp {
    Pct,
    Set,
    Add,
}

pub struct AdjustDialog {
    op: AdjOp,
    value: String,
    sel_only: bool,
    n_selected: usize,
    moves: bool,
    error: String,
    focused: bool,
}

impl AdjustDialog {
    pub fn new(n_selected: usize) -> AdjustDialog {
        AdjustDialog { op: AdjOp::Pct, value: "50".into(), sel_only: n_selected > 0, n_selected, moves: true, error: String::new(), focused: false }
    }

    /// (operation, value, only the selected steps, include mouse moves).
    pub fn show(&mut self, ctx: &egui::Context, p: &Pal) -> Done<(AdjOp, i64, bool, bool)> {
        let ((), ok, cancel) = modal(ctx, p, "adjust", &tr("Ajustar esperas"), Some(&tr("Aplicar")), |ui| {
            ui.label(tr("O que fazer com a espera (ms) dos passos:"));
            ui.radio_value(&mut self.op, AdjOp::Pct, tr("Mudar para uma % do valor atual (50 = metade do tempo, 200 = o dobro)"));
            ui.radio_value(&mut self.op, AdjOp::Set, tr("Definir todas para o mesmo valor (ms)"));
            ui.radio_value(&mut self.op, AdjOp::Add, tr("Somar ms (use número negativo para diminuir)"));
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(tr("Valor:"));
                let r = ui.add(egui::TextEdit::singleline(&mut self.value).desired_width(90.0));
                if !self.focused {
                    r.request_focus();
                    self.focused = true;
                }
            });
            ui.separator();
            ui.add_enabled_ui(self.n_selected > 0, |ui| {
                ui.radio_value(&mut self.sel_only, true, trf("Só nos passos selecionados ({n_selected})", &[("n_selected", &self.n_selected.to_string())]));
            });
            ui.radio_value(&mut self.sel_only, false, tr("Em todos os passos"));
            ui.add_space(4.0);
            ui.checkbox(&mut self.moves, tr("Incluir os movimentos do mouse"));
            if !self.error.is_empty() {
                ui.add_space(6.0);
                chip(ui, p.bad_bg, p.bad_ink, &self.error);
            }
        });
        if cancel {
            return Done::Cancel;
        }
        if ok || ctx.input(|i| i.key_pressed(Key::Enter)) {
            let min = if self.op == AdjOp::Add { None } else { Some(0) };
            match super::parse_int(&self.value, &tr("Valor"), min, None) {
                Ok(v) => return Done::Ok((self.op, v, self.sel_only, self.moves)),
                Err(e) => self.error = e,
            }
        }
        Done::Open
    }
}

/// Reminder: macros\trash has many deleted macros (or old ones). Emptying sends them to the Windows
/// Recycle Bin (they can be restored from there).
pub struct TrashDialog {
    count: usize,
    days: i64,
    never: bool,
    status: String,
    dir: PathBuf,
}

pub enum TrashDone {
    Open,
    /// Closed; Some(n) = n files emptied. The bool = "don't remind any more".
    Closed(Option<usize>, bool),
}

impl TrashDialog {
    pub fn show(&mut self, ctx: &egui::Context, p: &Pal) -> TrashDone {
        let mut out = TrashDone::Open;
        let ((), _, cancel) = modal(ctx, p, "trash", &tr("Macros excluídas"), None, |ui| {
            ui.set_max_width(480.0);
            ui.label(trf(
                "A pasta macros\\trash tem {n} macro(s) excluída(s); a mais antiga foi excluída há {d} dia(s). Elas só servem para recuperar uma macro apagada por engano.",
                &[("n", &self.count.to_string()), ("d", &self.days.to_string())],
            ));
            ui.add_space(8.0);
            muted(ui, p, &tr("Esvaziar manda os arquivos para a Lixeira do Windows: dá para restaurar de lá, até você esvaziar a Lixeira."));
            ui.add_space(10.0);
            ui.checkbox(&mut self.never, tr("Não lembrar mais (dá para ligar de novo em Opções > Geral)"));
            if !self.status.is_empty() {
                ui.add_space(10.0);
                chip(ui, p.bad_bg, p.bad_ink, &self.status);
            }
            ui.add_space(12.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button(tr("Agora não")).clicked() {
                    out = TrashDone::Closed(None, self.never);
                }
                if ui.button(tr("Abrir a pasta")).clicked() {
                    let _ = std::fs::create_dir_all(&self.dir);
                    if let Err(e) = std::process::Command::new("explorer.exe").arg(&self.dir).spawn() {
                        self.status = e.to_string();
                    }
                }
                if ui.button(tr("Esvaziar")).clicked() || ui.input(|i| i.key_pressed(Key::Enter)) {
                    let files: Vec<PathBuf> = trash_items(&self.dir).into_iter().map(|(f, _)| f).collect();
                    if to_recycle_bin(&files) {
                        out = TrashDone::Closed(Some(files.len()), self.never);
                    } else {
                        self.status = tr("Não consegui mandar tudo para a Lixeira do Windows. Abra a pasta e veja.");
                    }
                }
            });
        });
        if cancel && matches!(out, TrashDone::Open) {
            out = TrashDone::Closed(None, self.never);
        }
        out
    }
}

// ------------------------------------------------------------------ app state

enum StepTarget {
    Edit(usize),
    Insert { idx: usize, sel: Vec<usize> },
}

enum Then {
    DeleteMacros { sel: Vec<String>, fsel: Vec<String> },
    ClearSlots,
    SwapSlot(u8),
    CloseRecording,
    Restart { lang: bool },
}

enum Dialog {
    Step { dlg: Box<StepDialog>, target: StepTarget },
    Cond { dlg: Box<CondDialog>, i: usize },
    Options(Box<OptionsDialog>),
    Adjust(AdjustDialog),
    Trash(TrashDialog),
    FolderDelete { dlg: FolderDeleteDialog, fids: Vec<String> },
    Confirm { dlg: Confirm, then: Then },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Area {
    Lib,
    Steps,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Col {
    Group,
    Wait,
    X,
    Y,
    Detail,
}

struct Inline {
    i: usize,
    col: Col,
    text: String,
    focused: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum StatusKind {
    Idle,
    Rec,
    Play,
    Warn,
}

#[derive(Clone, PartialEq, Eq)]
enum Drop {
    Before(String),
    After(String),
    Into(String),
    IntoFirst(String),
    End,
}

struct LibDrag {
    item: String,
    y: f32,
    active: bool,
    keep: bool,
    moving: Vec<String>,
    drop: Option<Drop>,
}

/// What a click in the steps table asked for (handled after the table is drawn).
enum StepEv {
    Click { i: usize, ctrl: bool, shift: bool },
    Double { i: usize, col: usize },
    Right(Option<usize>),
    Toggle(usize),
    InlineEnd { save: bool, next: bool },
}

#[derive(Default)]
struct Fields {
    name: String,
    repeat: String,
    rwait: String,
    swait: String,
}

/// What the steps table needs for the whole macro, kept until the macro changes (not redone each frame).
struct TableCache {
    key: (String, u64, bool),
    rows: Vec<(usize, usize)>,
    pairs: Vec<Option<usize>>,
    gctx: Vec<Option<(usize, usize, bool)>>,
    times: Vec<i64>,
}

impl TableCache {
    fn new(key: (String, u64, bool), steps: &[Step]) -> TableCache {
        let rows = tree_rows(steps, key.2, false);
        let (pairs, _) = block_pairs(steps);
        let gctx = group_ctx(steps, &pairs);
        let mut t = 0;
        let times = steps.iter().map(|s| {
            t += s.wait;
            t
        }).collect();
        TableCache { key, rows, pairs, gctx, times }
    }
}

pub struct App {
    sh: Shared,
    cfg: Config,
    lib: Library,
    rx: Receiver<Msg>,
    out: Outbox,
    stop: Option<Arc<AtomicBool>>,
    playing: Option<String>,
    play_warning: String,
    minimized_by_us: bool,
    cur: Option<String>,
    f: Fields,
    undo: HashMap<String, Vec<Macro>>,
    redo: HashMap<String, Vec<Macro>>,
    move_burst: Option<(String, Instant)>,
    clip: Vec<Step>,
    group_pick: Option<(String, usize)>,
    sel: BTreeSet<usize>,
    focus: Option<usize>,
    anchor: Option<usize>,
    scroll_to: Option<usize>,
    /// Frames left in which the steps table is forced to the top (after opening a macro).
    scroll_top: u8,
    /// Goes up at every possible change of a macro's steps (cur_mut, undo/redo): the table cache key.
    steps_gen: u64,
    table: Option<TableCache>,
    inline: Option<Inline>,
    key_edit: Option<(usize, Box<[bool; 256]>)>,
    find: Option<(String, String, bool)>,
    lib_sel: HashSet<String>,
    lib_focus: Option<String>,
    lib_anchor: Option<String>,
    lib_drag: Option<LibDrag>,
    lib_scroll_to: Option<String>,
    renaming: Option<(String, String, bool)>,
    slot_sel: Option<u8>,
    area: Area,
    hold: Option<(i32, Instant)>,
    page_rows: usize,
    last_msg: String,
    status: (String, StatusKind),
    title: String,
    dialog: Option<Dialog>,
    ddocr: Option<DdocrDownloadDialog>,
    timers: [Option<TimerWindow>; 2],
    vars_win: Option<VarsWindow>,
    tutorial: Option<TutorialWindow>,
    trash_at: Option<Instant>,
    rec_key_down: bool,
    close_ok: bool,
    started: bool,
    focus_name: bool,
    main_rect: Option<egui::Rect>,
}

impl App {
    pub fn new(sh: Shared, mut cfg: Config, rx: Receiver<Msg>, out: Outbox, startup_alerts: Vec<String>) -> App {
        let dp = crate::paths::data_paths();
        let mut lib = Library::new(dp.macros.clone(), dp.trash.clone());
        let load_errors = lib.load_all();
        lib.order = cfg.lib_order.clone();
        lib.folders = cfg.folders.clone();
        // file named after the macro and real folders: the 1st time the program's folders win; after that,
        // what is on disk (moving a file to another folder in Explorer moves the macro in the program)
        lib.adopt_disk_layout(cfg.disk_layout);
        match lib.sync_files() {
            Ok(()) => {
                cfg.disk_layout = true;
                cfg.lib_order = lib.order.clone();
                cfg.folders = lib.folders.clone();
                cfg.save_now();
            }
            Err(e) => log_error("organizar os arquivos das macros", &e.to_string()),
        }
        cfg.slots.retain(|(_, v)| lib.macros.contains_key(v));
        let mut app = App {
            sh,
            cfg,
            lib,
            rx,
            out,
            stop: None,
            playing: None,
            play_warning: String::new(),
            minimized_by_us: false,
            cur: None,
            f: Fields::default(),
            undo: HashMap::new(),
            redo: HashMap::new(),
            move_burst: None,
            clip: Vec::new(),
            group_pick: None,
            sel: BTreeSet::new(),
            focus: None,
            anchor: None,
            scroll_to: None,
            scroll_top: 3,
            steps_gen: 0,
            table: None,
            inline: None,
            key_edit: None,
            find: None,
            lib_sel: HashSet::new(),
            lib_focus: None,
            lib_anchor: None,
            lib_drag: None,
            lib_scroll_to: None,
            renaming: None,
            slot_sel: None,
            area: Area::Steps,
            hold: None,
            page_rows: 10,
            last_msg: String::new(),
            status: (String::new(), StatusKind::Idle),
            title: String::new(),
            dialog: None,
            ddocr: None,
            timers: [None, None],
            vars_win: None,
            tutorial: None,
            trash_at: Some(Instant::now() + Duration::from_millis(1500)),
            rec_key_down: false,
            close_ok: false,
            started: false,
            focus_name: false,
            main_rect: None,
        };
        app.update_slot_hooks();
        // opens with the 1st visible macro (a macro inside a closed folder doesn't open the folder)
        match app.lib_rows(false).into_iter().find(|(id, _)| !is_folder(id)) {
            Some((mid, _)) => app.select_macro(&mid),
            None => app.load_editor(None),
        }
        app.set_idle_status(None);
        for a in startup_alerts {
            app.sh.error(a);
        }
        if !load_errors.is_empty() {
            let list: Vec<String> = load_errors.into_iter().take(10).collect();
            app.sh.alert(tr("Algumas macros não foram abertas:\n\n") + &list.join("\n"));
        }
        app
    }

    // ------------------------------------------------------------ helpers

    fn p(&self) -> Pal {
        self.sh.pal.clone()
    }

    fn mode(&self) -> Mode {
        self.sh.hooks.mode()
    }

    fn cur_macro(&self) -> Option<&Macro> {
        self.cur.as_ref().and_then(|c| self.lib.macros.get(c))
    }

    fn cur_mut(&mut self) -> Option<&mut Macro> {
        let c = self.cur.clone()?;
        self.steps_gen += 1;
        self.lib.macros.get_mut(&c)
    }

    fn hk(&self, a: Action) -> String {
        self.sh.hk_name(a)
    }

    fn slot_of(&self, mid: &str) -> Option<u8> {
        self.cfg.slots.iter().find(|(_, v)| v == mid).map(|(k, _)| *k)
    }

    /// Order and folders of the library into config.json.
    fn save_cfg(&mut self) {
        self.cfg.lib_order = self.lib.order.clone();
        self.cfg.folders = self.lib.folders.clone();
        self.cfg.save_now();
    }

    fn save_slots(&mut self) {
        self.cfg.slots.sort_by_key(|(k, _)| *k);
        self.save_cfg();
        self.update_slot_hooks();
    }

    fn update_slot_hooks(&self) {
        let set: HashSet<u16> =
            self.cfg.slots.iter().filter(|(_, m)| self.lib.macros.contains_key(m)).map(|(n, _)| VK_F1 + u16::from(*n) - 1).collect();
        self.sh.hooks.lock().slots_assigned = set;
    }

    fn save_current(&mut self) {
        if let Some(mid) = self.cur.clone()
            && let Err(e) = self.lib.save(&mid) {
                log_error("salvar macro", &e.to_string());
                self.sh.error(trf("Não consegui salvar a macro: {e}", &[("e", &e.to_string())]));
            }
    }

    fn push_undo(&mut self) {
        let (Some(mid), Some(m)) = (self.cur.clone(), self.cur_macro().cloned()) else { return };
        let stack = self.undo.entry(mid.clone()).or_default();
        stack.push(m);
        if stack.len() > 50 {
            stack.remove(0);
        }
        self.redo.remove(&mid); // a new change: no more redo
        self.move_burst = None;
    }

    /// A change of the step list's structure: `f` gets the steps tagged with their old index (None =
    /// new step). Afterwards the "Go to" steps follow their target.
    fn restructure(&mut self, f: impl FnOnce(&mut Vec<(Option<usize>, Step)>)) {
        let Some(m) = self.cur_mut() else { return };
        let mut tagged: Vec<(Option<usize>, Step)> = std::mem::take(&mut m.steps).into_iter().enumerate().map(|(i, s)| (Some(i), s)).collect();
        f(&mut tagged);
        let (tags, mut steps): (Vec<Option<usize>>, Vec<Step>) = tagged.into_iter().unzip();
        fix_gotos(&mut steps, &tags);
        m.steps = steps;
        self.group_pick = None;
    }

    /// Selected steps. A selected block start = the whole block (up to its "end").
    fn sel_indices(&self) -> Vec<usize> {
        let mut sel = self.sel.clone();
        if let Some(m) = self.cur_macro() {
            let (pairs, _) = block_pairs(&m.steps);
            for &i in &self.sel {
                if i < m.steps.len() && m.steps[i].kind.is_block_start()
                    && let Some(e) = pairs[i] {
                        sel.extend(i..=e);
                    }
            }
            sel.retain(|&i| i < m.steps.len());
        }
        sel.into_iter().collect()
    }

    fn set_sel(&mut self, v: impl IntoIterator<Item = usize>) {
        self.sel = v.into_iter().collect();
        self.focus = self.sel.iter().next().copied();
        self.scroll_to = self.focus;
    }

    // ------------------------------------------------------------ status

    fn set_status(&mut self, text: String, kind: StatusKind) {
        self.status = (text, kind);
    }

    fn set_idle_status(&mut self, msg: Option<String>) {
        if let Some(m) = msg {
            self.last_msg = m;
        }
        let rk = self.hk(Action::Record);
        let on = self.cfg.hotkeys_enabled;
        let hint = if on {
            trf("{rk} grava · F1–F12 reproduz · {stop} interrompe", &[("rk", &rk), ("stop", &self.hk(Action::Stop))])
        } else {
            trf("Atalhos globais DESLIGADOS: {rk} e F1–F12 não funcionam fora do app", &[("rk", &rk)])
        };
        let mid = if self.last_msg.is_empty() { String::new() } else { format!("{}     ", self.last_msg) };
        let text = format!("{}   ·   {mid}{hint}", tr("PRONTO"));
        self.set_status(text, if on { StatusKind::Idle } else { StatusKind::Warn });
    }

    fn info_text(&self) -> String {
        let Some(m) = self.cur_macro() else {
            return trf("Nenhuma macro selecionada. Grave uma com {v0} ou clique em \"Nova\".", &[("v0", &self.hk(Action::Record))]);
        };
        let mut parts = vec![
            trf("{v0} passos", &[("v0", &m.steps.len().to_string())]),
            trf("{v0} por execução", &[("v0", &fmt_dur(m.duration_ms()))]),
        ];
        let moves = m.steps.iter().filter(|s| matches!(s.kind, Kind::Move { .. })).count();
        if moves > 0 && !self.cfg.show_moves {
            parts.push(trf("{moves} movimentos ocultos", &[("moves", &moves.to_string())]));
        }
        if let Some(scr) = &m.screen {
            let g = |k: &str| scr.get(k).map(|v| v.to_string()).unwrap_or_else(|| "None".into());
            let mut s = trf("tela {w}×{h}", &[("w", &g("w")), ("h", &g("h"))]);
            if let Some(d) = scr.get("dpi").filter(|d| d.as_i64().is_some_and(|v| v != 0)) {
                s += &format!(", {d} dpi");
            }
            parts.push(s);
        }
        let n = self.sel_indices().len();
        if n > 0 {
            parts.push(trf("{n} selecionado(s)", &[("n", &n.to_string())]));
        }
        parts.join("  ·  ")
    }

    // ------------------------------------------------------------ messages from the hooks / player

    fn poll(&mut self, ctx: &egui::Context) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::RecStarted => self.on_rec_started(),
                Msg::RecSave(rec) => self.save_recording(ctx, &rec, false),
                Msg::RecDiscard => self.discard_recording(ctx),
                Msg::PlaySlot(n) => {
                    if let Some(mid) = self.cfg.slot(n).map(String::from)
                        && self.lib.macros.contains_key(&mid) {
                            self.play(ctx, &mid, false);
                        }
                }
                Msg::StopPlay => {
                    if let Some(s) = &self.stop {
                        s.store(true, Ordering::SeqCst);
                    }
                }
                Msg::PlayProgress(n, total) => {
                    let name = self.playing.as_ref().and_then(|m| self.lib.macros.get(m)).map_or("?".to_string(), |m| m.name.clone());
                    let vezes = if total != 0 {
                        trf("execução {n} de {total}", &[("n", &n.to_string()), ("total", &total.to_string())])
                    } else {
                        trf("execução {n} (sem parar)", &[("n", &n.to_string())])
                    };
                    let mut t = trf("▶ REPRODUZINDO — \"{name}\" — {vezes}      {stop} interrompe", &[("name", &name), ("vezes", &vezes), ("stop", &self.hk(Action::Stop))]);
                    if !self.play_warning.is_empty() {
                        t += &format!("      {}", self.play_warning);
                    }
                    self.set_status(t, StatusKind::Play);
                }
                Msg::PlayError(e) => self.sh.error(trf("Erro na reprodução: {v0}", &[("v0", &e)])),
                Msg::PlayDone { stopped, runs } => self.on_play_done(ctx, stopped, runs),
                m @ (Msg::PickPixel | Msg::PickSave | Msg::PickCancel) => self.sh.pick_msgs.push(m),
                Msg::Timer(a) => self.timer_hotkey(a),
                Msg::Vars(v) => *self.sh.live_vars.lock().unwrap_or_else(|e| e.into_inner()) = v,
            }
        }
    }

    // ------------------------------------------------------------ recording

    fn minimize(&mut self, ctx: &egui::Context) {
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
        self.minimized_by_us = true;
    }

    fn restore_window(&mut self, ctx: &egui::Context) {
        if self.minimized_by_us {
            self.minimized_by_us = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        }
    }

    fn start_recording(&mut self, ctx: &egui::Context, from_button: bool) {
        if self.mode() != Mode::Idle {
            return;
        }
        self.commit_fields();
        if from_button && self.cfg.minimize_on_button {
            self.minimize(ctx);
        }
        let rec = Recording::new(self.cfg.clicks_only, self.cfg.min_move_ms);
        if self.sh.hooks.try_begin_recording(Box::new(rec)) {
            self.on_rec_started();
        } else {
            self.restore_window(ctx);
        }
    }

    fn on_rec_started(&mut self) {
        self.sh.beep(Sound::Start);
        let t = trf("● GRAVANDO — {v0} salva  ·  {v1} descarta", &[("v0", &self.hk(Action::Save)), ("v1", &self.hk(Action::Discard))]);
        self.set_status(t, StatusKind::Rec);
    }

    fn ui_save_recording(&mut self, ctx: &egui::Context) {
        if let Some(rec) = self.sh.hooks.end_recording() {
            self.save_recording(ctx, &rec, true);
        }
    }

    fn ui_discard_recording(&mut self, ctx: &egui::Context) {
        if self.sh.hooks.end_recording().is_some() {
            self.discard_recording(ctx);
        }
    }

    fn save_recording(&mut self, ctx: &egui::Context, rec: &Recording, strip_last_click: bool) {
        let steps = rec.finish(strip_last_click);
        self.restore_window(ctx);
        if steps.iter().all(|s| matches!(s.kind, Kind::Move { .. })) && steps.len() <= 1 {
            self.sh.beep(Sound::Discard);
            self.set_idle_status(Some(tr("Gravação vazia: nada foi salvo.")));
            return;
        }
        let m = Macro::new(&self.lib.next_name(), steps, Some(screen_info()));
        let (name, n, dur) = (m.name.clone(), m.steps.len(), m.duration_ms());
        let mid = match self.lib.add(m) {
            Ok(mid) => mid,
            Err(e) => {
                self.sh.error(trf("Não consegui salvar a macro: {e}", &[("e", &e.to_string())]));
                return;
            }
        };
        let free = (1..=12u8).find(|k| self.cfg.slot(*k).is_none());
        if let Some(k) = free {
            self.cfg.set_slot(k, Some(mid.clone()));
        }
        self.save_slots();
        self.refresh_library();
        self.select_macro(&mid);
        self.sh.beep(Sound::Save);
        let where_ = match free {
            Some(k) => trf(" na tecla F{free}", &[("free", &k.to_string())]),
            None => tr(" (todas as teclas F1–F12 já estão ocupadas)"),
        };
        self.set_idle_status(Some(trf(
            "Salva como \"{v0}\"{where}: {v2} passos, {v3}.",
            &[("v0", &name), ("where", &where_), ("v2", &n.to_string()), ("v3", &fmt_dur(dur))],
        )));
    }

    fn discard_recording(&mut self, ctx: &egui::Context) {
        self.restore_window(ctx);
        self.sh.beep(Sound::Discard);
        self.set_idle_status(Some(tr("Gravação descartada.")));
    }

    // ------------------------------------------------------------ playback

    fn ui_play(&mut self, ctx: &egui::Context) {
        match self.cur.clone() {
            Some(mid) => self.play(ctx, &mid, true),
            None => self.sh.alert(tr("Selecione uma macro na biblioteca.")),
        }
    }

    fn play(&mut self, ctx: &egui::Context, mid: &str, from_button: bool) {
        if self.mode() != Mode::Idle {
            return;
        }
        self.commit_fields();
        let Some(m) = self.lib.macros.get(mid).cloned() else { return };
        if m.steps.is_empty() {
            self.set_idle_status(Some(tr("Essa macro não tem passos.")));
            return;
        }
        let mut extra = 0;
        if from_button && self.cfg.minimize_on_button {
            self.minimize(ctx);
            extra = 400; // time for the window to get out of the way
        }
        let screen = Arc::new(RealScreen { ocr: Arc::clone(&self.sh.ocr), profiles: Arc::clone(&self.sh.profiles) });
        let mut p = Player::new(&m, extra, Box::new(WinOutput), screen, Some(self.out.clone()));
        if !self.sh.hooks.try_begin_playing(Arc::clone(&p.stop)) {
            self.restore_window(ctx);
            return;
        }
        if p.uses_ocr() {
            self.sh.ocr.warm_up(); // opens the OCR while the macro starts
        }
        self.stop = Some(Arc::clone(&p.stop));
        self.playing = Some(mid.to_string());
        self.play_warning.clear();
        let now = screen_info();
        if let Some(rec) = &m.screen {
            let differs = ["x", "y", "w", "h", "dpi"].iter().any(|k| rec.contains_key(*k) && rec.get(*k) != now.get(*k));
            if differs {
                let g = |s: &serde_json::Map<String, serde_json::Value>, k: &str| s.get(k).map(|v| v.to_string()).unwrap_or_else(|| "None".into());
                self.play_warning = trf(
                    "Atenção: tela diferente da gravação ({v0}×{v1} → {v2}×{v3}); os cliques podem errar o lugar.",
                    &[("v0", &g(rec, "w")), ("v1", &g(rec, "h")), ("v2", &g(&now, "w")), ("v3", &g(&now, "h"))],
                );
            }
        }
        let t = trf("▶ REPRODUZINDO — \"{v0}\"      {v1} interrompe", &[("v0", &m.name), ("v1", &self.hk(Action::Stop))]);
        self.set_status(t, StatusKind::Play);
        std::thread::spawn(move || p.run());
    }

    fn ui_stop(&self) {
        if let Some(s) = &self.stop {
            s.store(true, Ordering::SeqCst);
        }
    }

    fn on_play_done(&mut self, ctx: &egui::Context, stopped: bool, runs: i64) {
        self.sh.hooks.end_playing();
        let played = self.playing.take().and_then(|m| self.lib.macros.get(&m).cloned());
        let name = played.as_ref().map_or("?".to_string(), |m| m.name.clone());
        if stopped {
            self.sh.beep(Sound::Stop); // double buzzer: interrupted (also inside a loop)
        } else if played.is_some_and(|m| m.done_sound) {
            crate::win::beep(Sound::Done, true); // two beeps: finished by itself
        }
        self.stop = None;
        self.restore_window(ctx);
        let r = runs.to_string();
        self.set_idle_status(Some(if stopped {
            trf("Reprodução de \"{name}\" interrompida (execuções completas: {runs}).", &[("name", &name), ("runs", &r)])
        } else {
            trf("Reprodução de \"{name}\" concluída ({runs}×).", &[("name", &name), ("runs", &r)])
        }));
    }

    // ------------------------------------------------------------ library

    /// Rows of the library: (id, inside a folder). `all` = also the macros of closed folders.
    fn lib_rows(&self, all: bool) -> Vec<(String, bool)> {
        let mut out = Vec::new();
        for e in self.lib.layout() {
            match e {
                Entry::Macro(m) => out.push((m, false)),
                Entry::Folder(f, kids) => {
                    let open = self.lib.folder(&f).is_some_and(|x| x.open);
                    out.push((f, false));
                    if all || open {
                        out.extend(kids.into_iter().map(|k| (k, true)));
                    }
                }
            }
        }
        out
    }

    /// Selected macros of the library, in list order (no folders).
    fn lib_selection(&self) -> Vec<String> {
        self.lib_rows(true).into_iter().map(|(id, _)| id).filter(|id| !is_folder(id) && self.lib_sel.contains(id)).collect()
    }

    /// Selected macros; if none, the one in the editor.
    fn targets(&self) -> Vec<String> {
        let mut sel: Vec<String> = self.lib_selection().into_iter().filter(|m| self.lib.macros.contains_key(m)).collect();
        if sel.is_empty()
            && let Some(c) = self.cur.clone().filter(|c| self.lib.macros.contains_key(c)) {
                sel.push(c);
            }
        sel
    }

    /// Renamed a macro or folder, moved it to another folder: the file goes too. Keeps the selection valid.
    fn refresh_library(&mut self) {
        if let Err(e) = self.lib.sync_files() {
            log_error("organizar os arquivos das macros", &e.to_string());
        }
        let valid: HashSet<String> = self.lib_rows(true).into_iter().map(|(id, _)| id).collect();
        self.lib_sel.retain(|i| valid.contains(i));
        if let Some(c) = &self.cur
            && valid.contains(c) {
                self.lib_sel.insert(c.clone());
            }
    }

    fn select_macro(&mut self, mid: &str) {
        if !self.lib.macros.contains_key(mid) {
            return;
        }
        if let Some(f) = self.lib.folder_of(mid)
            && let Some(fo) = self.lib.folder_mut(&f)
                && !fo.open {
                    fo.open = true; // macro inside a closed folder: opens the folder
                    self.save_cfg();
                }
        self.lib_sel = HashSet::from([mid.to_string()]);
        self.lib_focus = Some(mid.to_string());
        self.lib_anchor = Some(mid.to_string());
        self.lib_scroll_to = Some(mid.to_string());
        self.load_editor(Some(mid.to_string()));
    }

    /// The editor shows the macro clicked last (or the first one selected).
    fn on_lib_select(&mut self) {
        let macros: Vec<String> = self.lib_sel.iter().filter(|i| !is_folder(i)).cloned().collect();
        if macros.is_empty() {
            return; // only folder(s) selected: the editor keeps the macro of before
        }
        let mid = match &self.lib_focus {
            Some(f) if macros.contains(f) => f.clone(),
            _ => match &self.cur {
                Some(c) if macros.contains(c) => c.clone(),
                _ => self.lib_selection().into_iter().next().unwrap_or_else(|| macros[0].clone()),
            },
        };
        if Some(&mid) != self.cur.as_ref() {
            self.commit_fields();
            self.load_editor(Some(mid));
        }
    }

    fn lib_click(&mut self, id: &str, ctrl: bool, shift: bool) {
        self.area = Area::Lib;
        if ctrl {
            if !self.lib_sel.remove(id) {
                self.lib_sel.insert(id.to_string());
            }
            self.lib_anchor = Some(id.to_string());
        } else if shift {
            let rows: Vec<String> = self.lib_rows(false).into_iter().map(|(i, _)| i).collect();
            let anchor = self.lib_anchor.clone().filter(|a| rows.contains(a)).unwrap_or_else(|| id.to_string());
            let (a, b) = (rows.iter().position(|r| *r == anchor).unwrap_or(0), rows.iter().position(|r| r == id).unwrap_or(0));
            self.lib_sel = rows[a.min(b)..=a.max(b)].iter().cloned().collect();
            self.lib_anchor = Some(anchor);
        } else {
            self.lib_sel = HashSet::from([id.to_string()]);
            self.lib_anchor = Some(id.to_string());
        }
        self.lib_focus = Some(id.to_string());
        self.on_lib_select();
    }

    /// Arrows, Home/End and PgUp/PgDn in the library; with Shift, selects from the anchor.
    fn lib_nav(&mut self, delta: i64, extend: bool) {
        let rows: Vec<String> = self.lib_rows(false).into_iter().map(|(i, _)| i).collect();
        if rows.is_empty() {
            return;
        }
        let foc = self.lib_focus.as_ref().and_then(|f| rows.iter().position(|r| r == f));
        let i = match (foc, delta) {
            (_, i64::MIN) => 0,
            (_, i64::MAX) => rows.len() - 1,
            (None, _) => 0,
            (Some(f), d) => (f as i64 + d).clamp(0, rows.len() as i64 - 1) as usize,
        };
        let target = rows[i].clone();
        if extend {
            self.lib_click(&target, false, true);
        } else {
            self.lib_click(&target, false, false);
        }
        self.lib_scroll_to = Some(target);
    }

    fn set_folder_open(&mut self, fid: &str, open: bool) {
        if let Some(f) = self.lib.folder_mut(fid)
            && f.open != open {
                f.open = open;
                self.save_cfg();
            }
    }

    /// Makes a folder (at the end of the list) and leaves its name ready to type. The selected macros go into it.
    fn new_folder(&mut self) {
        self.commit_fields();
        let sel = if self.lib_sel.len() > 1 { self.lib_selection() } else { Vec::new() };
        let mut order: Vec<String> = self.lib.layout().iter().map(|e| e.id().to_string()).collect();
        let fid = self.lib.new_folder(&self.lib.folder_name(None));
        let mut pos = order.len();
        if let Some(first) = sel.first() {
            // the folder is born where the 1st selected macro was
            let first = self.lib.folder_of(first).unwrap_or_else(|| first.clone());
            pos = order.iter().position(|o| *o == first).map_or(order.len(), |p| p + usize::from(is_folder(&first)));
        }
        order.retain(|o| *o != fid);
        order.insert(pos.min(order.len()), fid.clone());
        self.lib.order = order;
        for mid in &sel {
            self.lib.place(mid, Some(&fid), None);
        }
        self.save_cfg();
        self.refresh_library();
        self.lib_sel = HashSet::from([fid.clone()]);
        self.lib_focus = Some(fid.clone());
        self.lib_scroll_to = Some(fid.clone());
        self.rename_folder(Some(fid));
        self.set_idle_status(Some(if sel.is_empty() {
            tr("Pasta criada. Digite o nome e aperte Enter; depois arraste macros para dentro dela.")
        } else {
            trf("Pasta criada com {v0} macros. Digite o nome e aperte Enter.", &[("v0", &sel.len().to_string())])
        }));
    }

    fn rename_folder(&mut self, fid: Option<String>) {
        let Some(fid) = fid.or_else(|| self.lib_focus.clone()).filter(|f| is_folder(f)) else { return };
        let Some(name) = self.lib.folder(&fid).map(|f| f.name.clone()) else { return };
        self.renaming = Some((fid, name, false));
    }

    fn finish_rename(&mut self, save: bool) {
        let Some((fid, text, _)) = self.renaming.take() else { return };
        let name: String = text.trim().chars().take(80).collect();
        if save && !name.is_empty()
            && let Some(f) = self.lib.folder_mut(&fid) {
                f.name = name;
                self.save_cfg();
                self.refresh_library();
            }
    }

    fn delete_folders(&mut self, fids: Vec<String>, ask: bool) {
        let names: Vec<String> = fids.iter().filter_map(|f| self.lib.folder(f)).map(|f| f.name.clone()).collect();
        if names.is_empty() {
            return;
        }
        if ask {
            let inside = self.folder_macros(&fids).len();
            let q = if names.len() == 1 {
                trf("Excluir a pasta \"{v0}\"?", &[("v0", &names[0])])
            } else {
                trf("Excluir estas {v0} pastas?\n\n", &[("v0", &names.len().to_string())])
                    + &names.iter().take(12).map(|n| format!("  • {n}")).collect::<Vec<_>>().join("\n")
            };
            self.dialog = Some(Dialog::FolderDelete { dlg: FolderDeleteDialog { question: q, n_inside: inside }, fids });
            return;
        }
        self.apply_folder_delete(fids, FolderChoice::Keep);
    }

    fn folder_macros(&self, fids: &[String]) -> Vec<String> {
        fids.iter()
            .filter_map(|f| self.lib.folder(f))
            .flat_map(|f| f.items.iter().filter(|m| self.lib.macros.contains_key(*m)).cloned())
            .collect()
    }

    fn apply_folder_delete(&mut self, fids: Vec<String>, choice: FolderChoice) {
        let names: Vec<String> = fids.iter().filter_map(|f| self.lib.folder(f)).map(|f| f.name.clone()).collect();
        let inside = self.folder_macros(&fids);
        for f in &fids {
            self.lib.remove_folder(f);
        }
        if choice == FolderChoice::All && !inside.is_empty() {
            self.trash_macros(&inside); // the macros inside go to macros\trash too
        }
        self.save_cfg();
        self.refresh_library();
        if choice == FolderChoice::All && !inside.is_empty() {
            if !self.cur.as_ref().is_some_and(|c| self.lib.macros.contains_key(c)) {
                match self.lib_rows(false).into_iter().find(|(id, _)| !is_folder(id)) {
                    Some((m, _)) => self.select_macro(&m),
                    None => self.load_editor(None),
                }
            }
            self.set_idle_status(Some(trf("Pasta(s) excluída(s) e {v0} macro(s) enviada(s) para macros\\trash.", &[("v0", &inside.len().to_string())])));
            return;
        }
        self.set_idle_status(Some(if names.len() > 1 {
            trf("{v0} pastas excluídas (as macros continuam na biblioteca).", &[("v0", &names.len().to_string())])
        } else {
            trf("Pasta \"{v0}\" excluída (as macros continuam na biblioteca).", &[("v0", &names[0])])
        }));
    }

    /// Sends the macros to macros\trash (they can be recovered) and frees their F keys.
    fn trash_macros(&mut self, mids: &[String]) {
        for mid in mids {
            if let Err(e) = self.lib.trash(mid) {
                log_error("excluir macro", &e.to_string());
            }
            self.undo.remove(mid);
            self.redo.remove(mid);
            self.cfg.slots.retain(|(_, v)| v != mid);
        }
        if self.cur.as_ref().is_some_and(|c| mids.contains(c)) {
            self.cur = None;
        }
        self.save_slots();
    }

    /// Puts the macros in the folder (None = outside folders, right after the folder they left).
    fn move_to_folder(&mut self, fid: Option<String>, mids: Vec<String>) {
        if mids.is_empty() {
            return;
        }
        self.commit_fields();
        for mid in &mids {
            match &fid {
                Some(f) => self.lib.place(mid, Some(f), None),
                None => {
                    if let Some(old) = self.lib.folder_of(mid) {
                        self.lib.place(mid, None, Some(&old));
                    }
                }
            }
        }
        if let Some(f) = fid.as_ref().and_then(|f| self.lib.folder_mut(f)) {
            f.open = true;
        }
        self.save_cfg();
        self.refresh_library();
        self.lib_sel = mids.iter().cloned().collect();
        self.lib_scroll_to = mids.first().cloned();
        let where_ = match fid.as_ref().and_then(|f| self.lib.folder(f)) {
            Some(f) => trf("na pasta \"{v0}\"", &[("v0", &f.name)]),
            None => tr("fora de pasta"),
        };
        self.set_idle_status(Some(if mids.len() > 1 {
            trf("{v0} macros {where}.", &[("v0", &mids.len().to_string()), ("where", &where_)])
        } else {
            trf("Macro {where}.", &[("where", &where_)])
        }));
    }

    fn new_empty_macro(&mut self) {
        self.commit_fields();
        // OPEN folder selected (or the open folder of the selected macro): goes into it
        let foc = self.lib_focus.clone().unwrap_or_default();
        let fid = if is_folder(&foc) { Some(foc) } else { self.lib.folder_of(&foc) };
        let fid = fid.filter(|f| self.lib.folder(f).is_some_and(|x| x.open));
        let m = Macro::new(&self.lib.next_name(), Vec::new(), Some(screen_info()));
        let mid = match self.lib.add(m) {
            Ok(m) => m,
            Err(e) => {
                self.sh.error(trf("Não consegui salvar a macro: {e}", &[("e", &e.to_string())]));
                return;
            }
        };
        if let Some(f) = fid {
            self.lib.place(&mid, Some(&f), None);
            self.save_cfg();
        }
        self.refresh_library();
        self.select_macro(&mid);
        self.focus_name = true;
    }

    fn duplicate_macro(&mut self) {
        let sel = self.targets();
        if sel.is_empty() {
            return;
        }
        self.commit_fields();
        let mut new_ids = Vec::new();
        for src in &sel {
            let mut d = self.lib.macros[src].clone();
            d.name = format!("{}{}", d.name, tr(" (cópia)"));
            d.created = now_iso();
            match self.lib.add(d) {
                Ok(id) => {
                    self.lib.place(&id, None, Some(src)); // the copy goes right below the original
                    new_ids.push(id);
                }
                Err(e) => self.sh.error(trf("Não consegui salvar a macro: {e}", &[("e", &e.to_string())])),
            }
        }
        self.save_cfg();
        self.refresh_library();
        if let Some(first) = new_ids.first().cloned() {
            self.select_macro(&first);
        }
        if new_ids.len() > 1 {
            self.lib_sel = new_ids.iter().cloned().collect();
            self.set_idle_status(Some(trf("{v0} macros duplicadas.", &[("v0", &new_ids.len().to_string())])));
        }
    }

    fn delete_macro(&mut self) {
        let fsel: Vec<String> = self.lib_rows(true).into_iter().map(|(i, _)| i).filter(|i| is_folder(i) && self.lib_sel.contains(i)).collect();
        let sel = if fsel.is_empty() { self.targets() } else { self.lib_selection() };
        if !fsel.is_empty() && sel.is_empty() {
            self.delete_folders(fsel, true); // only folders: deletes the folders, the macros stay
            return;
        }
        if sel.is_empty() {
            return;
        }
        let names: Vec<String> = sel.iter().map(|m| self.lib.macros[m].name.clone()).collect();
        let mut q = if sel.len() == 1 {
            trf("Excluir \"{v0}\"?", &[("v0", &names[0])])
        } else {
            let mut lista = names.iter().take(12).map(|n| format!("  • {n}")).collect::<Vec<_>>().join("\n");
            if names.len() > 12 {
                lista += &trf("\n  … e mais {v0}", &[("v0", &(names.len() - 12).to_string())]);
            }
            trf("Excluir estas {v0} macros?\n\n{lista}", &[("v0", &sel.len().to_string()), ("lista", &lista)])
        };
        if !fsel.is_empty() {
            let fnames: Vec<String> = fsel.iter().filter_map(|f| self.lib.folder(f)).map(|f| f.name.clone()).collect();
            q += &trf("\n\nE {v0} pasta(s): ", &[("v0", &fsel.len().to_string())]);
            q += &fnames.join(", ");
            q += &tr(" (macros de dentro que não estão na lista acima ficam na biblioteca).");
        }
        q += &tr("\n\nOs arquivos vão para a pasta macros\\trash (dá para recuperar).");
        self.dialog = Some(Dialog::Confirm { dlg: Confirm::new("del_macros", APP_NAME, q), then: Then::DeleteMacros { sel, fsel } });
    }

    fn apply_delete_macros(&mut self, sel: Vec<String>, fsel: Vec<String>) {
        if !fsel.is_empty() {
            self.delete_folders(fsel, false);
        }
        let rows: Vec<String> = self.lib_rows(false).into_iter().map(|(i, _)| i).filter(|i| !is_folder(i)).collect();
        let idx = sel.iter().filter_map(|m| rows.iter().position(|r| r == m)).min().unwrap_or(0);
        self.trash_macros(&sel);
        self.cur = None;
        self.lib_sel.clear();
        self.refresh_library();
        // selects the nearest visible macro (doesn't open a closed folder)
        let rows: Vec<String> = self.lib_rows(false).into_iter().map(|(i, _)| i).filter(|i| !is_folder(i)).collect();
        match rows.get(idx.min(rows.len().saturating_sub(1))) {
            Some(m) if !rows.is_empty() => self.select_macro(&m.clone()),
            _ => self.load_editor(None),
        }
        if sel.len() > 1 {
            self.set_idle_status(Some(trf("{v0} macros enviadas para macros\\trash.", &[("v0", &sel.len().to_string())])));
        }
    }

    fn import_macros(&mut self) {
        self.sh.hooks.lock().paused += 1;
        let paths = rfd::FileDialog::new()
            .set_title(tr("Importar macros"))
            .add_filter(tr("Macros (JSON)"), &["json"])
            .add_filter(tr("Todos"), &["*"])
            .pick_files()
            .unwrap_or_default();
        self.sh.hooks.lock().paused -= 1;
        if paths.is_empty() {
            return;
        }
        let (mut ok, mut errs, mut last) = (0, Vec::new(), None);
        for p in &paths {
            let res = std::fs::read_to_string(p)
                .map_err(|e| e.to_string())
                .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).map_err(|e| e.to_string()))
                .and_then(|v| Macro::from_json(&v))
                .and_then(|m| self.lib.add(m).map_err(|e| e.to_string()));
            match res {
                Ok(id) => {
                    last = Some(id);
                    ok += 1;
                }
                Err(e) => errs.push(format!("{}: {e}", p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default())),
            }
        }
        self.refresh_library();
        if let Some(l) = last {
            self.select_macro(&l);
        }
        let mut msg = trf("{ok} macro(s) importada(s).", &[("ok", &ok.to_string())]);
        if !errs.is_empty() {
            msg += &tr("\n\nNão importadas:\n");
            msg += &errs.into_iter().take(10).collect::<Vec<_>>().join("\n");
        }
        self.sh.alert(msg);
    }

    fn export_macro(&mut self) {
        let sel = self.targets();
        if sel.len() > 1 {
            self.export_many(&sel);
            return;
        }
        self.commit_fields();
        let Some(m) = self.cur_macro().cloned() else { return };
        self.sh.hooks.lock().paused += 1;
        let p = rfd::FileDialog::new()
            .set_title(tr("Exportar macro"))
            .set_file_name(format!("{}.json", safe_name(&m.name)))
            .add_filter(tr("Macros (JSON)"), &["json"])
            .save_file();
        self.sh.hooks.lock().paused -= 1;
        if let Some(p) = p {
            match write_atomic(&p, &m.dump(None)) {
                Ok(()) => self.set_idle_status(Some(trf("Exportada para {p}", &[("p", &p.to_string_lossy())]))),
                Err(e) => self.sh.error(trf("Não consegui exportar: {e}", &[("e", &e.to_string())])),
            }
        }
    }

    /// Several macros: picks a folder and writes one .json per macro (without overwriting).
    fn export_many(&mut self, sel: &[String]) {
        self.commit_fields();
        self.sh.hooks.lock().paused += 1;
        let folder = rfd::FileDialog::new().set_title(trf("Exportar {v0} macros para a pasta", &[("v0", &sel.len().to_string())])).pick_folder();
        self.sh.hooks.lock().paused -= 1;
        let Some(folder) = folder else { return };
        let (mut ok, mut errs) = (0, Vec::new());
        for mid in sel {
            let m = &self.lib.macros[mid];
            let base = safe_name(&m.name);
            let (mut p, mut n) = (folder.join(format!("{base}.json")), 2);
            while p.exists() {
                p = folder.join(format!("{base} ({n}).json"));
                n += 1;
            }
            match write_atomic(&p, &m.dump(None)) {
                Ok(()) => ok += 1,
                Err(e) => errs.push(format!("{}: {e}", m.name)),
            }
        }
        if errs.is_empty() {
            self.set_idle_status(Some(trf("{ok} macros exportadas para {folder}", &[("ok", &ok.to_string()), ("folder", &folder.to_string_lossy())])));
        } else {
            let msg = trf("{ok} exportada(s). Falharam:\n", &[("ok", &ok.to_string())]) + &errs.into_iter().take(10).collect::<Vec<_>>().join("\n");
            self.sh.error(msg);
        }
    }

    // -- dragging macros in the library to change the order

    /// Where to drop: None, or the target and the place.
    fn drop_at(&self, rows: &[(String, bool, egui::Rect)], y: f32, moving: &[String]) -> Option<Drop> {
        let Some((target, child, rect)) = rows.iter().find(|(_, _, r)| y >= r.top() && y < r.bottom()) else {
            return (!rows.is_empty() && rows.last().is_some_and(|(_, _, r)| y >= r.bottom())).then_some(Drop::End);
        };
        let parent = if *child { self.lib.folder_of(target) } else { None };
        if moving.contains(target) || parent.as_ref().is_some_and(|p| moving.contains(p)) {
            return None;
        }
        let rel = (y - rect.top()) / rect.height().max(1.0);
        if is_folder(&moving[0]) {
            // a folder stays at the top level
            if let Some(p) = parent {
                return Some(Drop::After(p));
            }
            return Some(if rel < 0.5 { Drop::Before(target.clone()) } else { Drop::After(target.clone()) });
        }
        if is_folder(target) {
            if rel < 0.25 {
                return Some(Drop::Before(target.clone()));
            }
            if rel > 0.75 {
                let f = self.lib.folder(target);
                if f.is_some_and(|f| f.open && !f.items.is_empty()) {
                    return Some(Drop::IntoFirst(target.clone()));
                }
                return Some(Drop::After(target.clone()));
            }
            return Some(Drop::Into(target.clone()));
        }
        let ids: Vec<&String> = rows.iter().map(|(i, _, _)| i).collect();
        let up = match (ids.iter().position(|i| **i == moving[0]), ids.iter().position(|i| *i == target)) {
            (Some(a), Some(b)) => b < a,
            _ => false,
        };
        Some(if up { Drop::Before(target.clone()) } else { Drop::After(target.clone()) })
    }

    fn apply_drop(&mut self, moving: &[String], drop: &Drop) -> Option<String> {
        let mut lay = self.lib.layout();
        let mut taken: Vec<Entry> = Vec::new();
        for m in moving {
            if let Some(pos) = lay.iter().position(|e| e.id() == m) {
                taken.push(lay.remove(pos));
            } else {
                taken.push(Entry::Macro(m.clone()));
            }
        }
        for e in lay.iter_mut() {
            if let Entry::Folder(_, kids) = e {
                kids.retain(|k| !moving.contains(k));
            }
        }
        let mids: Vec<String> = taken.iter().map(|e| e.id().to_string()).collect();
        let mut parent = None;
        match drop {
            Drop::End => lay.extend(taken),
            Drop::Into(f) | Drop::IntoFirst(f) => {
                if let Some(Entry::Folder(_, kids)) = lay.iter_mut().find(|e| e.id() == f) {
                    let at = if matches!(drop, Drop::IntoFirst(_)) { 0 } else { kids.len() };
                    kids.splice(at..at, mids);
                }
                parent = Some(f.clone());
            }
            Drop::Before(t) | Drop::After(t) => {
                let after = matches!(drop, Drop::After(_));
                if let Some(pos) = lay.iter().position(|e| e.id() == t) {
                    let at = pos + usize::from(after);
                    lay.splice(at..at, taken);
                } else {
                    for e in lay.iter_mut() {
                        if let Entry::Folder(f, kids) = e
                            && let Some(pos) = kids.iter().position(|k| k == t) {
                                let at = pos + usize::from(after);
                                kids.splice(at..at, mids.clone());
                                parent = Some(f.clone());
                                break;
                            }
                    }
                }
            }
        }
        self.lib.set_layout(lay);
        if let Some(f) = parent.as_ref().and_then(|p| self.lib.folder_mut(p)) {
            f.open = true;
        }
        self.save_cfg();
        parent
    }

    // ------------------------------------------------------------ F1–F12

    fn on_slot_select(&mut self, n: u8) {
        self.slot_sel = Some(n);
        if let Some(mid) = self.cfg.slot(n).map(String::from) {
            self.select_macro(&mid);
        }
    }

    fn clear_selected_slot(&mut self) {
        let Some(n) = self.slot_sel else {
            self.sh.alert(tr("Clique primeiro na tecla (F1–F12) que quer liberar."));
            return;
        };
        if self.cfg.slot(n).is_some() {
            self.cfg.set_slot(n, None);
            self.save_slots();
            self.refresh_library();
        }
    }

    fn clear_all_slots(&mut self) {
        if self.cfg.slots.is_empty() {
            self.set_idle_status(Some(tr("Nenhuma tecla F1–F12 tem macro.")));
            return;
        }
        let q = trf(
            "Tirar as macros de todas as teclas F1–F12 ({v0} ocupadas)?\n\nAs macros continuam na biblioteca; só as teclas ficam livres.",
            &[("v0", &self.cfg.slots.len().to_string())],
        );
        self.dialog = Some(Dialog::Confirm { dlg: Confirm::new("clear_slots", APP_NAME, q), then: Then::ClearSlots });
    }

    /// The "Atalho" field of the editor.
    fn on_slot_combo(&mut self, n: Option<u8>) {
        let Some(mid) = self.cur.clone() else { return };
        if let Some(k) = n
            && let Some(other) = self.cfg.slot(k).filter(|o| **o != *mid).map(String::from) {
                let name = self.lib.macros.get(&other).map_or("?".to_string(), |m| m.name.clone());
                let q = trf("F{n} já está com \"{other}\". Trocar por esta macro?", &[("n", &k.to_string()), ("other", &name)]);
                self.dialog = Some(Dialog::Confirm { dlg: Confirm::new("swap_slot", APP_NAME, q), then: Then::SwapSlot(k) });
                return;
            }
        self.assign_slot(&mid, n);
    }

    fn assign_slot(&mut self, mid: &str, n: Option<u8>) {
        self.cfg.slots.retain(|(_, v)| v != mid);
        if let Some(k) = n {
            self.cfg.set_slot(k, Some(mid.to_string()));
        }
        self.save_slots();
        self.refresh_library();
    }

    // ------------------------------------------------------------ editor

    fn load_editor(&mut self, mid: Option<String>) {
        self.cur = mid;
        self.inline = None;
        self.key_edit = None;
        self.f = match self.cur_macro() {
            Some(m) => Fields { name: m.name.clone(), repeat: m.repeat.to_string(), rwait: m.repeat_wait_ms.to_string(), swait: m.start_wait_ms.to_string() },
            None => Fields::default(),
        };
        // the rows of the same numbers stay selected (as in the old window)
        let n = self.cur_macro().map_or(0, |m| m.steps.len());
        self.sel.retain(|&i| i < n);
        if self.focus.is_some_and(|f| f >= n) {
            self.focus = self.sel.iter().next().copied();
        }
        self.scroll_top = 3;
    }

    fn commit_fields(&mut self) {
        let Some(m) = self.cur_macro().cloned() else { return };
        let mut new = m.clone();
        let name = self.f.name.trim().to_string();
        if name.is_empty() {
            self.f.name = m.name.clone();
        } else {
            new.name = name;
        }
        for (key, s, field) in [
            ("repeat", &mut self.f.repeat, &mut new.repeat),
            ("repeat_wait_ms", &mut self.f.rwait, &mut new.repeat_wait_ms),
            ("start_wait_ms", &mut self.f.swait, &mut new.start_wait_ms),
        ] {
            match super::parse_int(s, key, Some(0), None) {
                Ok(v) => {
                    *s = v.to_string();
                    *field = v;
                }
                Err(_) => *s = field.to_string(),
            }
        }
        if new != m {
            let renamed = new.name != m.name;
            self.push_undo();
            if let Some(c) = self.cur_mut() {
                *c = new;
            }
            self.save_current();
            if renamed {
                self.refresh_library();
            }
        }
    }

    fn set_mouse_mode(&mut self, mm: MouseMode) {
        if self.cur_macro().is_some_and(|m| m.mouse_mode != mm) {
            self.push_undo();
            if let Some(m) = self.cur_mut() {
                m.mouse_mode = mm;
            }
            self.save_current();
        }
    }

    fn toggle_done_sound(&mut self, v: bool) {
        if self.cur_macro().is_none_or(|m| m.done_sound == v) {
            return;
        }
        self.push_undo();
        if let Some(m) = self.cur_mut() {
            m.done_sound = v;
        }
        self.save_current();
        if v {
            crate::win::beep(Sound::Done, true); // sample of the sound
        }
        self.set_idle_status(Some(if v { tr("Som ao concluir ligado nesta macro.") } else { tr("Som ao concluir desligado nesta macro.") }));
    }

    fn toggle_moves(&mut self) {
        self.cfg.save_now();
        self.scroll_top = 3;
    }

    fn toggle_hotkeys(&mut self) {
        self.sh.hooks.lock().hotkeys_enabled = self.cfg.hotkeys_enabled;
        self.cfg.save_now();
        if self.mode() == Mode::Idle {
            self.set_idle_status(None);
        }
    }

    /// Open/close a block (arrow, ← →): saved in the file, not in Undo.
    fn toggle_block(&mut self, i: usize, open: bool) {
        let Some(m) = self.cur_mut() else { return };
        let Some(b) = m.steps.get_mut(i).and_then(|s| s.kind.block_mut()) else { return };
        if b.collapsed != open {
            return;
        }
        b.collapsed = !open;
        if !open {
            // what was selected inside stops being selected (the block's line stands for all of it)
            let (pairs, _) = block_pairs(&m.steps);
            if let Some(e) = pairs[i] {
                let before = self.sel.len();
                self.sel.retain(|&k| k <= i || k > e);
                if self.sel.len() != before {
                    self.sel.insert(i);
                }
            }
        }
        self.save_current();
    }

    fn edit_step(&mut self) {
        let sel = self.sel_indices();
        let Some(m) = self.cur_macro() else { return };
        let Some(&i) = sel.first() else { return };
        let old = &m.steps[i];
        if old.kind == Kind::End {
            self.set_idle_status(Some(tr("Linha de fim do bloco: para editar o bloco, abra a linha de início dele.")));
            return;
        }
        if old.kind == Kind::Else {
            self.set_idle_status(Some(tr("Linha Senão: não tem o que editar. Para tirar o Senão, apague a linha.")));
            return;
        }
        let dlg = StepDialog::new(Some(old), false, (0, 0), 0, m.steps.len(), false, macro_var_names(&m.steps));
        self.dialog = Some(Dialog::Step { dlg: Box::new(dlg), target: StepTarget::Edit(i) });
    }

    fn insert_step(&mut self) {
        let sel = self.sel_indices();
        let Some(m) = self.cur_macro() else { return };
        let mut idx = sel.last().map_or(m.steps.len(), |l| l + 1);
        if self.sel.len() == 1 {
            let r = *self.sel.iter().next().expect("one");
            if m.steps.get(r).and_then(|s| s.kind.block()).is_some_and(|b| !b.collapsed) {
                idx = r + 1; // start line of an open block: the new step goes at its beginning
            }
        }
        let xy = sel.last().and_then(|&l| m.steps[l].kind.xy()).unwrap_or_else(cursor_pos);
        let blk = open_block_at(&m.steps, idx);
        let allow_else = blk.is_some_and(|b| m.steps[b].kind.takes_else() && !else_map(&m.steps).contains_key(&b));
        let dlg = StepDialog::new(None, true, xy, sel.len(), m.steps.len(), allow_else, macro_var_names(&m.steps));
        self.dialog = Some(Dialog::Step { dlg: Box::new(dlg), target: StepTarget::Insert { idx, sel } });
    }

    fn step_dialog_done(&mut self, target: StepTarget, res: Vec<Step>, wrap: bool) {
        let Some(first) = res.first().cloned() else { return };
        match target {
            StepTarget::Edit(i) => {
                let Some(m) = self.cur_macro() else { return };
                if m.steps[i].kind.takes_else() && !first.kind.takes_else() && else_map(&m.steps).contains_key(&i) {
                    self.sh.alert(tr(
                        "Este bloco tem um Senão, que só existe dentro de um Se ou Quando.\nApague a linha Senão antes de trocar o tipo do bloco.",
                    ));
                    return;
                }
                let was_closed = m.steps[i].kind.block().is_some_and(|b| b.collapsed);
                self.push_undo();
                let mut new = first;
                if was_closed
                    && let Some(b) = new.kind.block_mut() {
                        b.collapsed = true;
                    }
                if let Some(m) = self.cur_mut() {
                    m.steps[i] = new;
                }
                self.save_current();
                self.set_sel([i]);
                self.refresh_library();
            }
            StepTarget::Insert { idx, sel } => {
                if wrap {
                    // a block around the selected steps
                    let name = first.kind.block_label().unwrap_or_default();
                    if let (Some(&a), Some(&b)) = (sel.first(), sel.last())
                        && self.make_block(a, b, first, false) {
                            self.set_idle_status(Some(trf("{v0} criado em volta dos passos selecionados.", &[("v0", &name)])));
                        }
                    return;
                }
                self.push_undo();
                let n = res.len();
                self.restructure(|t| {
                    t.splice(idx..idx, res.into_iter().map(|s| (None, s)));
                });
                self.save_current();
                self.set_sel(idx..idx + n);
                self.refresh_library();
            }
        }
    }

    fn duplicate_steps(&mut self) {
        let sel = self.sel_indices();
        let Some(m) = self.cur_macro() else { return };
        if sel.is_empty() {
            return;
        }
        let copies = strip_orphans(&sel.iter().map(|&i| m.steps[i].clone()).collect::<Vec<_>>());
        self.push_undo();
        let idx = sel[sel.len() - 1] + 1;
        let n = copies.len();
        self.restructure(|t| {
            t.splice(idx..idx, copies.into_iter().map(|s| (None, s)));
        });
        self.save_current();
        self.set_sel(idx..idx + n);
        self.refresh_library();
    }

    /// Block start line = deletes the whole block. Only the "end" line = undoes the block (takes out
    /// its start and end and keeps the steps inside).
    fn delete_steps(&mut self) {
        let sel = self.sel_indices();
        let Some(m) = self.cur_macro() else { return };
        if sel.is_empty() {
            return;
        }
        let (pairs, _) = block_pairs(&m.steps);
        let mut dels: BTreeSet<usize> = sel.iter().copied().collect();
        let ungrouped: Vec<usize> =
            sel.iter().filter(|&&i| m.steps[i].kind == Kind::End).filter_map(|&i| pairs[i]).filter(|p| !dels.contains(p)).collect();
        dels.extend(ungrouped.iter().copied());
        let elses = else_map(&m.steps);
        dels.extend(ungrouped.iter().filter_map(|i| elses.get(i).copied())); // If undone: its Else goes too
        self.push_undo();
        let d = dels.clone();
        self.restructure(|t| {
            let mut k = 0;
            t.retain(|_| {
                k += 1;
                !d.contains(&(k - 1))
            });
        });
        self.save_current();
        let len = self.cur_macro().map_or(0, |m| m.steps.len());
        let first = *dels.iter().next().expect("dels");
        if len > 0 {
            self.set_sel([first.min(len - 1)]);
        } else {
            self.sel.clear();
        }
        self.refresh_library();
        if !ungrouped.is_empty() && dels.len() == 2 * ungrouped.len() {
            self.set_idle_status(Some(tr("Bloco desfeito: os passos de dentro continuam na macro.")));
        }
    }

    // -- step clipboard (works between macros while the app is open)

    fn copy_steps(&mut self, ctx: &egui::Context, verb: &str) -> bool {
        let sel = self.sel_indices();
        let Some(m) = self.cur_macro() else { return false };
        if sel.is_empty() {
            self.set_idle_status(Some(tr("Selecione os passos que quer copiar.")));
            return false;
        }
        self.clip = strip_orphans(&sel.iter().map(|&i| m.steps[i].clone()).collect::<Vec<_>>());
        // also as text on the Windows clipboard: Ctrl+V only reaches the window when it holds something
        let text = serde_json::Value::Array(self.clip.iter().map(Step::to_json).collect()).to_string();
        ctx.copy_text(text);
        self.set_idle_status(Some(trf(
            "{v0} passo(s) {verb}. Ctrl+V cola depois do passo selecionado (nesta ou em outra macro).",
            &[("v0", &self.clip.len().to_string()), ("verb", &tr(verb))],
        )));
        true
    }

    fn cut_steps(&mut self, ctx: &egui::Context) {
        if self.copy_steps(ctx, "recortado(s)") {
            self.delete_steps();
        }
    }

    fn paste_steps(&mut self) {
        let Some(m) = self.cur_macro() else { return };
        if self.clip.is_empty() {
            self.set_idle_status(Some(tr("Nada para colar: copie passos antes (Ctrl+C).")));
            return;
        }
        let name = m.name.clone();
        let sel = self.sel_indices();
        let idx = sel.last().map_or(m.steps.len(), |l| l + 1);
        let new = self.clip.clone();
        let n = new.len();
        self.push_undo();
        self.restructure(|t| {
            t.splice(idx..idx, new.into_iter().map(|s| (None, s)));
        });
        self.save_current();
        self.set_sel(idx..idx + n);
        self.refresh_library();
        self.set_idle_status(Some(trf("{v0} passo(s) colado(s) em \"{v1}\".", &[("v0", &n.to_string()), ("v1", &name)])));
    }

    /// ↑/↓: swaps the selected steps with the visible neighbour. A closed block (or one with its start
    /// line selected) moves whole; hidden moves stay where they are.
    fn move_steps(&mut self, direction: i32) -> bool {
        let sel = self.sel_indices();
        let Some(m) = self.cur_macro() else { return false };
        if sel.is_empty() {
            return false;
        }
        let steps = &m.steps;
        let selset: HashSet<usize> = sel.iter().copied().collect();
        let (pairs, _) = block_pairs(steps);
        let mut tokens: Vec<(Vec<usize>, bool)> = Vec::new();
        let mut i = 0;
        while i < steps.len() {
            let st = &steps[i];
            if let (Some(b), Some(e)) = (st.kind.block(), pairs[i])
                && (b.collapsed || selset.contains(&i)) {
                    tokens.push(((i..=e).collect(), true));
                    i = e + 1;
                    continue;
                }
            tokens.push((vec![i], self.cfg.show_moves || !matches!(st.kind, Kind::Move { .. })));
            i += 1;
        }
        let vis: Vec<usize> = tokens.iter().enumerate().filter(|(_, t)| t.1).map(|(k, _)| k).collect();
        let mut order = vis.clone();
        let is_sel = |k: usize| tokens[k].0.iter().all(|x| selset.contains(x));
        let mut moved = false;
        let ks: Vec<usize> = if direction < 0 { (0..order.len()).collect() } else { (0..order.len()).rev().collect() };
        for k in ks {
            if is_sel(order[k]) {
                let j = k as i64 + i64::from(direction);
                if j >= 0 && (j as usize) < order.len() && !is_sel(order[j as usize]) {
                    order.swap(k, j as usize);
                    moved = true;
                }
            }
        }
        if !moved {
            return false;
        }
        let mut new_tokens = tokens.clone();
        for (slot, src) in vis.iter().zip(order.iter()) {
            new_tokens[*slot] = tokens[*src].clone();
        }
        let new_idx: Vec<usize> = new_tokens.into_iter().flat_map(|(v, _)| v).collect();
        let new: Vec<Step> = new_idx.iter().map(|&x| steps[x].clone()).collect();
        if !block_pairs(&new).1.is_empty() {
            self.set_idle_status(Some(tr(
                "Não dá para mover assim: o fim de um bloco não vai para antes do início, e o Senão não sai de dentro do Se dele.",
            )));
            return false;
        }
        // ↑/↓ in a row (or holding the button) count as one change in Undo
        let now = Instant::now();
        let mid = self.cur.clone().unwrap_or_default();
        if !self.move_burst.as_ref().is_some_and(|(b, t)| *b == mid && now - *t < Duration::from_secs(1)) {
            self.push_undo();
        }
        self.move_burst = Some((mid, now));
        let ni = new_idx.clone();
        self.restructure(|t| {
            let old = std::mem::take(t);
            let mut slots: Vec<Option<(Option<usize>, Step)>> = old.into_iter().map(Some).collect();
            *t = ni.iter().map(|&x| slots[x].take().expect("each step once")).collect();
        });
        self.save_current();
        let new_sel: Vec<usize> = new_idx.iter().enumerate().filter(|(_, x)| selset.contains(x)).map(|(p, _)| p).collect();
        self.sel = self.sel.iter().filter_map(|s| new_idx.iter().position(|x| x == s)).collect();
        let lead = if direction < 0 { new_sel.first() } else { new_sel.last() };
        self.focus = lead.copied();
        self.scroll_to = lead.copied();
        true
    }

    // -- groups and blocks (If / While / Repeat)

    /// Widens lo..hi so it doesn't cut blocks in half. None when it can't (starts inside a block and
    /// ends outside it, or the other way round).
    fn block_range(steps: &[Step], mut lo: usize, mut hi: usize) -> Option<(usize, usize)> {
        let (pairs, _) = block_pairs(steps);
        let mut changed = true;
        while changed {
            changed = false;
            let mut i = lo;
            while i <= hi {
                if steps[i].kind.is_block_start()
                    && let Some(e) = pairs[i].filter(|&e| e > hi)
                {
                    hi = e;
                    changed = true;
                }
                i += 1;
            }
        }
        if !block_pairs(&steps[lo..=hi]).1.is_empty() {
            return None;
        }
        lo = lo.min(hi);
        Some((lo, hi))
    }

    /// Puts steps lo..hi inside a new block (start = the start step). True if it made it.
    fn make_block(&mut self, lo: usize, hi: usize, start: Step, select_name: bool) -> bool {
        let Some(m) = self.cur_macro() else { return false };
        let Some((lo, hi)) = Self::block_range(&m.steps, lo, hi) else {
            self.set_idle_status(Some(tr(
                "Não dá para agrupar assim: o trecho começa dentro de um bloco e termina fora dele. Escolha passos do mesmo nível.",
            )));
            return false;
        };
        self.push_undo();
        self.restructure(|t| {
            t.insert(hi + 1, (None, Step::new(0, Kind::End)));
            t.insert(lo, (None, start));
        });
        self.save_current();
        self.set_sel([lo]);
        self.refresh_library();
        if select_name {
            self.start_inline(lo, Col::Group);
        }
        true
    }

    fn group_steps(&mut self) {
        let sel = self.sel_indices();
        if self.cur.is_none() || sel.is_empty() {
            self.set_idle_status(Some(tr(
                "Agrupar: selecione os passos (ou dê duplo clique na coluna Grupo(s) do primeiro e depois do último passo).",
            )));
            return;
        }
        let g = Step::new(0, Kind::Group(crate::macros::Block::default()));
        if self.make_block(sel[0], sel[sel.len() - 1], g, true) {
            self.set_idle_status(Some(tr("Grupo criado. Digite o nome e Enter (Esc mantém \"Grupo\").")));
        }
    }

    /// Takes out the selected block (or the one that holds the selected step), keeping the steps inside.
    fn ungroup_steps(&mut self) {
        let Some(m) = self.cur_macro() else { return };
        let steps = &m.steps;
        let (pairs, _) = block_pairs(steps);
        let mut raw: Vec<usize> = self.sel.iter().copied().collect();
        if raw.is_empty() {
            raw.extend(self.focus);
        }
        let mut start = raw.iter().copied().find(|&i| steps[i].kind.is_block_start() && pairs[i].is_some());
        if start.is_none()
            && let Some(&r) = raw.first() {
                start = if steps[r].kind == Kind::End && pairs[r].is_some() {
                    pairs[r]
                } else {
                    // innermost block holding the step
                    (0..r).filter(|&j| steps[j].kind.is_block_start() && pairs[j].is_some_and(|k| j < r && r < k)).max()
                };
            }
        let Some(start) = start else {
            self.set_idle_status(Some(tr("Desagrupar: selecione um grupo/bloco ou um passo dentro dele.")));
            return;
        };
        let end = pairs[start].expect("paired");
        let kind = steps[start].kind.block_label().unwrap_or_default();
        let els = else_map(steps).get(&start).copied();
        self.push_undo();
        self.restructure(|t| {
            t.remove(end);
            if let Some(e) = els {
                t.remove(e); // If undone: its Else goes too (the steps stay)
            }
            t.remove(start);
        });
        self.save_current();
        let len = self.cur_macro().map_or(0, |m| m.steps.len());
        if start < len {
            self.set_sel([start]);
        } else {
            self.sel.clear();
        }
        self.refresh_library();
        self.set_idle_status(Some(trf("{kind} desfeito: os passos de dentro continuam na macro.", &[("kind", &kind)])));
    }

    /// Double click on the Grupo(s) column: on the 1st step marks the start; on the 2nd makes the group.
    /// On a block's line: renames.
    fn group_column_double(&mut self, row: usize) {
        let Some(steps) = self.cur_macro().map(|m| m.steps.clone()) else { return };
        let mid = self.cur.clone().unwrap_or_default();
        if let Some((pm, a)) = self.group_pick.take()
            && pm == mid && a < steps.len() {
                let (pairs, _) = block_pairs(&steps);
                let mut hi = a.max(row);
                if steps[hi].kind.is_block_start()
                    && let Some(e) = pairs[hi] {
                        hi = e;
                    }
                let g = Step::new(0, Kind::Group(crate::macros::Block::default()));
                if self.make_block(a.min(row), hi, g, true) {
                    self.set_idle_status(Some(tr("Grupo criado. Digite o nome e Enter (Esc mantém \"Grupo\").")));
                }
                return;
            }
        if steps[row].kind.is_block_start() {
            self.start_inline(row, Col::Group);
            return;
        }
        self.group_pick = Some((mid, row));
        self.set_idle_status(Some(trf(
            "Início do grupo no passo #{v0}. Agora dê duplo clique na coluna Grupo(s) do ÚLTIMO passo do grupo (Esc cancela).",
            &[("v0", &(row + 1).to_string())],
        )));
    }

    fn cancel_group_pick(&mut self, quiet: bool) {
        if self.group_pick.take().is_some() && !quiet {
            self.set_idle_status(Some(tr("Marcação de grupo cancelada.")));
        }
    }

    fn edit_condition(&mut self, i: usize) {
        let Some(m) = self.cur_macro() else { return };
        let Some(c) = m.steps[i].kind.cond() else { return };
        let names = macro_var_names(&m.steps);
        let dlg = CondDialog::open(&c.clone(), &names, &mut self.sh);
        self.dialog = Some(Dialog::Cond { dlg: Box::new(dlg), i });
    }

    /// Ctrl+M: joins mouse moves in a row into one (adds Δx/Δy and the waits; ends at the last position).
    fn merge_moves(&mut self) {
        let sel = self.sel_indices();
        let Some(m) = self.cur_macro() else { return };
        if sel.len() < 2 {
            self.set_idle_status(Some(tr("Mesclar: selecione 2 ou mais movimentos seguidos do mouse.")));
            return;
        }
        let steps = &m.steps;
        if sel.iter().any(|&i| !matches!(steps[i].kind, Kind::Move { .. })) {
            self.set_idle_status(Some(tr("Mesclar: só funciona com movimentos do mouse (há outro tipo de passo na seleção).")));
            return;
        }
        if sel[sel.len() - 1] - sel[0] != sel.len() - 1 {
            self.set_idle_status(Some(tr("Mesclar: os movimentos precisam estar seguidos, sem nenhum passo no meio.")));
            return;
        }
        let group: Vec<&Step> = sel.iter().map(|&i| &steps[i]).collect();
        let cams: HashSet<bool> = group.iter().map(|s| s.kind.cam()).collect();
        if cams.len() > 1 {
            self.set_idle_status(Some(tr("Mesclar: a seleção mistura movimentos de câmera e de cursor; selecione só um tipo.")));
            return;
        }
        let Kind::Move { x, y, cam, .. } = group[group.len() - 1].kind else { return };
        let any_rel = group.iter().any(|s| matches!(s.kind, Kind::Move { rel: Some(_), .. }));
        let rel = any_rel.then(|| {
            group.iter().fold((0, 0), |(a, b), s| match s.kind {
                Kind::Move { rel: Some((dx, dy)), .. } => (a + dx, b + dy),
                _ => (a, b),
            })
        });
        let merged = Step::new(group.iter().map(|s| s.wait).sum(), Kind::Move { x, y, rel, cam });
        let n = group.len();
        let (lo, hi) = (sel[0], sel[sel.len() - 1]);
        self.push_undo();
        self.restructure(|t| {
            t.splice(lo..=hi, [(None, merged)]);
        });
        self.save_current();
        self.set_sel([lo]);
        self.refresh_library();
        let det = rel.map_or(String::new(), |(dx, dy)| format!(" (Δx {dx:+}, Δy {dy:+})"));
        self.set_idle_status(Some(trf("{v0} movimentos mesclados em 1{det}. Ctrl+Z desfaz.", &[("v0", &n.to_string()), ("det", &det)])));
    }

    fn adjust_waits(&mut self) {
        if self.cur_macro().is_none_or(|m| m.steps.is_empty()) {
            return;
        }
        self.dialog = Some(Dialog::Adjust(AdjustDialog::new(self.sel_indices().len())));
    }

    fn apply_adjust(&mut self, op: AdjOp, v: i64, sel_only: bool, include_moves: bool) {
        let sel = self.sel_indices();
        let Some(m) = self.cur_macro() else { return };
        let idxs: Vec<usize> = if sel_only { sel } else { (0..m.steps.len()).collect() };
        let idxs: Vec<usize> = idxs.into_iter().filter(|&i| include_moves || !matches!(m.steps[i].kind, Kind::Move { .. })).collect();
        if idxs.is_empty() {
            return;
        }
        self.push_undo();
        if let Some(m) = self.cur_mut() {
            for &i in &idxs {
                let w = m.steps[i].wait;
                let w = match op {
                    AdjOp::Set => v,
                    AdjOp::Pct => (w as f64 * v as f64 / 100.0).round_ties_even() as i64,
                    AdjOp::Add => w + v,
                };
                m.steps[i].wait = w.max(0);
            }
        }
        self.save_current();
        self.refresh_library();
        self.set_idle_status(Some(trf("Esperas ajustadas em {v0} passo(s).", &[("v0", &idxs.len().to_string())])));
    }

    fn swap_history(&mut self, undo: bool) {
        let (empty_msg, done_msg) = if undo {
            (tr("Nada para desfazer."), tr("Alteração desfeita. Ctrl+Y refaz."))
        } else {
            (tr("Nada para refazer."), tr("Alteração refeita."))
        };
        let Some(mid) = self.cur.clone() else {
            self.set_idle_status(Some(empty_msg));
            return;
        };
        self.commit_fields(); // may have saved a pending change
        let src = if undo { &mut self.undo } else { &mut self.redo };
        let Some(prev) = src.get_mut(&mid).and_then(Vec::pop) else {
            self.set_idle_status(Some(empty_msg));
            return;
        };
        let now = self.lib.macros[&mid].clone();
        let dst = if undo { &mut self.redo } else { &mut self.undo };
        let d = dst.entry(mid.clone()).or_default();
        d.push(now);
        if d.len() > 50 {
            d.remove(0);
        }
        self.lib.macros.insert(mid.clone(), prev);
        self.steps_gen += 1;
        self.move_burst = None;
        self.save_current();
        let sel = self.sel.clone();
        let focus = self.focus;
        self.load_editor(Some(mid.clone()));
        let n = self.lib.macros[&mid].steps.len();
        self.sel = sel.into_iter().filter(|&i| i < n).collect();
        self.focus = focus.filter(|&f| f < n);
        self.refresh_library();
        self.set_idle_status(Some(done_msg));
    }

    // -- editing a cell directly

    fn cell_editable(st: &Step, col: Col) -> bool {
        match col {
            Col::Wait => true,
            Col::Group => st.kind.is_block_start(),
            Col::X | Col::Y => st.kind.is_mouse(),
            Col::Detail => matches!(st.kind, Kind::Wheel { .. } | Kind::Goto { .. } | Kind::For(..) | Kind::Move { rel: Some(_), .. }),
        }
    }

    fn start_inline(&mut self, i: usize, col: Col) {
        let Some(st) = self.cur_macro().and_then(|m| m.steps.get(i)) else { return };
        let text = match (col, &st.kind) {
            (Col::Group, _) => group_text(st),
            (Col::Wait, _) => st.wait.to_string(),
            (_, Kind::Goto { target }) => target.to_string(),
            (_, Kind::For(_, count)) => count.to_string(),
            (Col::X, k) => k.xy().map_or(String::new(), |p| p.0.to_string()),
            (Col::Y, k) => k.xy().map_or(String::new(), |p| p.1.to_string()),
            (_, Kind::Wheel { delta, .. }) => delta.to_string(),
            (_, Kind::Move { rel: Some((dx, dy)), .. }) => format!("{dx} {dy}"),
            _ => return,
        };
        self.sel = BTreeSet::from([i]);
        self.focus = Some(i);
        self.scroll_to = Some(i);
        self.inline = Some(Inline { i, col, text, focused: false });
    }

    fn finish_inline(&mut self, save: bool, next: bool) {
        let Some(Inline { i, col, text, .. }) = self.inline.take() else { return };
        let Some(m) = self.cur_macro() else { return };
        let Some(st) = m.steps.get(i).cloned() else { return };
        let n_steps = m.steps.len() as i64;
        if save {
            let parsed: Result<Step, String> = (|| {
                let mut s = st.clone();
                match (col, &mut s.kind) {
                    (Col::Group, k) => {
                        let name: String = text.trim().chars().take(80).collect();
                        let label = k.block_label().unwrap_or_default();
                        if let Some(b) = k.block_mut() {
                            b.name = if name == label { String::new() } else { name };
                        }
                    }
                    (Col::Wait, _) => s.wait = super::parse_int(&text, &tr("Espera"), Some(0), None)?,
                    (_, Kind::Goto { target }) => *target = super::parse_int(&text, &tr("Passo de destino"), Some(1), Some(n_steps))?,
                    (_, Kind::For(_, count)) => *count = super::parse_int(&text, &tr("Vezes"), Some(0), None)?,
                    (Col::X, Kind::Move { x, .. } | Kind::MouseDown { x, .. } | Kind::MouseUp { x, .. } | Kind::Wheel { x, .. }) => {
                        *x = super::parse_int(&text, "X", None, None)? as i32;
                    }
                    (Col::Y, Kind::Move { y, .. } | Kind::MouseDown { y, .. } | Kind::MouseUp { y, .. } | Kind::Wheel { y, .. }) => {
                        *y = super::parse_int(&text, "Y", None, None)? as i32;
                    }
                    (_, Kind::Wheel { delta, .. }) => {
                        let v = super::parse_int(&text, &tr("Valor da rolagem"), Some(-32768), Some(32767))?;
                        if v == 0 {
                            return Err(tr("O valor da rolagem não pode ser 0."));
                        }
                        *delta = v as i32;
                    }
                    (_, Kind::Move { rel, .. }) => {
                        let re = regex::Regex::new(r"[-+]?\d+").expect("regex");
                        let nums: Vec<i32> = re.find_iter(&text).filter_map(|m| m.as_str().parse().ok()).collect();
                        if nums.len() != 2 {
                            return Err(tr("Digite Δx e Δy separados por espaço (ex.: 15 -4)."));
                        }
                        *rel = Some((nums[0], nums[1]));
                    }
                    _ => {}
                }
                Ok(s)
            })();
            match parsed {
                Err(e) => self.set_idle_status(Some(trf("Valor não alterado: {err}", &[("err", &e)]))),
                Ok(new) if new != st => {
                    self.push_undo();
                    if let Some(m) = self.cur_mut() {
                        m.steps[i] = new;
                    }
                    self.save_current();
                    self.refresh_library();
                }
                Ok(_) => {}
            }
        }
        self.area = Area::Steps;
        if next {
            let Some(m) = self.cur_macro() else { return };
            let rows = tree_rows(&m.steps, self.cfg.show_moves, false);
            let nxt = rows.iter().position(|r| r.0 == i).and_then(|p| rows.get(p + 1)).map(|&(nx, _)| (nx, Self::cell_editable(&m.steps[nx], col)));
            if let Some((nx, editable)) = nxt {
                self.sel = BTreeSet::from([nx]);
                self.focus = Some(nx);
                self.scroll_to = Some(nx);
                if col == Col::Wait || editable {
                    self.start_inline(nx, col);
                }
                return;
            }
        }
        self.sel = BTreeSet::from([i]);
        self.focus = Some(i);
    }

    /// Changes the key of step idx and also of its press/release pair (and repeats) of the same key.
    fn set_step_key(&mut self, idx: usize, vk: u16) {
        let Some(m) = self.cur_macro() else { return };
        let steps = &m.steps;
        let old = match steps[idx].kind {
            Kind::KeyDown { vk, .. } | Kind::KeyUp { vk, .. } => vk,
            _ => return,
        };
        if vk == old {
            return;
        }
        let key_of = |s: &Step| match s.kind {
            Kind::KeyDown { vk, .. } | Kind::KeyUp { vk, .. } => Some(vk),
            _ => None,
        };
        let mut group = vec![idx];
        if matches!(steps[idx].kind, Kind::KeyDown { .. }) {
            // forward to the release of that key
            for (j, s) in steps.iter().enumerate().skip(idx + 1) {
                if key_of(s) == Some(old) {
                    group.push(j);
                    if matches!(s.kind, Kind::KeyUp { .. }) {
                        break;
                    }
                }
            }
        } else {
            // release: back to the press (repeats included)
            for j in (0..idx).rev() {
                if key_of(&steps[j]) == Some(old) {
                    if matches!(steps[j].kind, Kind::KeyUp { .. }) {
                        break;
                    }
                    group.push(j);
                }
            }
        }
        self.push_undo();
        let scan = map_vk_to_scan(vk);
        let ext = EXT_VKS.contains(&vk);
        if let Some(m) = self.cur_mut() {
            for &j in &group {
                if let Kind::KeyDown { vk: v, scan: s, ext: e } | Kind::KeyUp { vk: v, scan: s, ext: e } = &mut m.steps[j].kind {
                    (*v, *s, *e) = (vk, scan, ext);
                }
            }
        }
        self.save_current();
        let tail = if group.len() > 1 { tr(" (apertar e soltar).") } else { ".".into() };
        self.set_idle_status(Some(
            trf("Tecla trocada para {v0} em {v1} passo(s)", &[("v0", &key_name(vk, scan, ext)), ("v1", &group.len().to_string())]) + &tail,
        ));
    }

    /// While the key cell waits: the key just pressed (read from Windows; Esc cancels).
    fn poll_key_edit(&mut self, ctx: &egui::Context) {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
        let Some((idx, prev)) = &mut self.key_edit else { return };
        ctx.request_repaint_after(Duration::from_millis(30));
        let mut hit = None;
        for vk in 8u16..255 {
            if matches!(vk, 0x10..=0x12) {
                continue;
            }
            // SAFETY: plain call.
            let down = unsafe { GetAsyncKeyState(i32::from(vk)) } as u16 & 0x8000 != 0;
            if down && !prev[vk as usize] {
                hit = Some(vk);
            }
            prev[vk as usize] = down;
        }
        let idx = *idx;
        if let Some(vk) = hit {
            self.key_edit = None;
            if vk != 0x1B {
                self.set_step_key(idx, vk);
            }
        }
    }

    fn on_steps_double(&mut self, i: usize, col: usize) {
        let Some(st) = self.cur_macro().and_then(|m| m.steps.get(i)).cloned() else { return };
        self.sel = BTreeSet::from([i]);
        self.focus = Some(i);
        self.anchor = Some(i);
        match col {
            0 => self.group_column_double(i),
            3 => self.start_inline(i, Col::Wait),
            _ if st.kind == Kind::End => self.set_idle_status(Some(tr(
                "Linha de fim do bloco: use ↑/↓ para mudar onde o bloco termina, ou Delete para desfazer o bloco (os passos de dentro ficam).",
            ))),
            7 if st.kind.cond().is_some() => self.edit_condition(i),
            4 | 7 if matches!(st.kind, Kind::Goto { .. } | Kind::For(..)) => self.start_inline(i, Col::Detail),
            5 if st.kind.is_mouse() => self.start_inline(i, Col::X),
            6 if st.kind.is_mouse() => self.start_inline(i, Col::Y),
            7 if st.kind.is_key() => {
                let mut prev = Box::new([false; 256]);
                for vk in 8u16..255 {
                    // SAFETY: plain call.
                    prev[vk as usize] = unsafe { windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState(i32::from(vk)) } as u16 & 0x8000 != 0;
                }
                self.key_edit = Some((i, prev));
            }
            7 if matches!(st.kind, Kind::Wheel { .. } | Kind::Move { rel: Some(_), .. }) => self.start_inline(i, Col::Detail),
            _ => self.edit_step(),
        }
    }

    /// Selects the step that has the text (any column; without case and accents). direction: 0 = the
    /// first from the selected one, 1 = next, -1 = previous (wraps). Opens the block if needed.
    fn find_step(&mut self, direction: i32) {
        let Some((q, _, _)) = &self.find else { return };
        let q = fold_text(q);
        let Some(m) = self.cur_macro() else { return };
        if q.is_empty() {
            if let Some(f) = &mut self.find {
                f.1.clear();
            }
            return;
        }
        let steps = &m.steps;
        let (pairs, _) = block_pairs(steps);
        let mut t = 0;
        let times: Vec<i64> = steps.iter().map(|s| {
            t += s.wait;
            t
        }).collect();
        let order: Vec<usize> = tree_rows(steps, self.cfg.show_moves, true).into_iter().map(|r| r.0).collect();
        let hits: Vec<usize> = order
            .iter()
            .copied()
            .filter(|&i| {
                let (mut vals, _) = step_view(i, &steps[i], times[i], inner_info(steps, i, &pairs));
                if steps[i].kind == Kind::End
                    && let Some(s) = pairs[i] {
                        vals[3] = end_label(&steps[s]);
                    }
                fold_text(&format!("{} {}", group_text(&steps[i]), vals.join(" "))).contains(&q)
            })
            .collect();
        if hits.is_empty() {
            if let Some(f) = &mut self.find {
                f.1 = tr("nada encontrado");
            }
            return;
        }
        let pos = |i: usize| order.iter().position(|&o| o == i).unwrap_or(0);
        let c = self.focus.or_else(|| self.sel.iter().next().copied()).map_or(-1, |f| pos(f) as i64);
        let k = match direction {
            0 => hits.iter().copied().find(|&h| pos(h) as i64 >= c).unwrap_or(hits[0]),
            d if d > 0 => hits.iter().copied().find(|&h| pos(h) as i64 > c).unwrap_or(hits[0]),
            _ => hits.iter().rev().copied().find(|&h| (pos(h) as i64) < c).unwrap_or(hits[hits.len() - 1]),
        };
        // opens the closed blocks around the step
        let opens: Vec<usize> = (0..k).filter(|&j| steps[j].kind.block().is_some_and(|b| b.collapsed) && pairs[j].is_some_and(|e| e > k)).collect();
        let n_hit = hits.iter().position(|&h| h == k).unwrap_or(0) + 1;
        let total = hits.len();
        if !opens.is_empty() {
            if let Some(m) = self.cur_mut() {
                for j in opens {
                    if let Some(b) = m.steps[j].kind.block_mut() {
                        b.collapsed = false;
                    }
                }
            }
            self.save_current();
        }
        self.sel = BTreeSet::from([k]);
        self.focus = Some(k);
        self.scroll_to = Some(k);
        if let Some(f) = &mut self.find {
            f.1 = trf("{i} de {n}", &[("i", &n_hit.to_string()), ("n", &total.to_string())]);
        }
    }

    // ------------------------------------------------------------ others

    fn show_options(&mut self) {
        self.dialog = Some(Dialog::Options(Box::new(OptionsDialog::new(&self.cfg))));
    }

    fn apply_options(&mut self, r: super::options::OptionsResult) {
        let lang_changed = r.lang != self.cfg.lang;
        let theme_changed = r.theme != self.cfg.theme || r.colorblind != self.cfg.colorblind;
        self.cfg.clicks_only = r.clicks_only;
        self.cfg.min_move_ms = r.min_move_ms;
        self.cfg.minimize_on_button = r.minimize_on_button;
        self.cfg.beep = r.beep;
        self.cfg.hotkeys = r.hotkeys;
        self.cfg.lang = r.lang;
        self.cfg.theme = r.theme;
        self.cfg.colorblind = r.colorblind;
        self.cfg.trash_remind = r.trash_remind;
        self.cfg.save_now();
        {
            let mut st = self.sh.hooks.lock();
            st.hotkeys = self.cfg.hotkeys.clone();
            st.clicks_only = self.cfg.clicks_only;
            st.min_move_ms = self.cfg.min_move_ms;
        }
        self.sh.beep = self.cfg.beep;
        self.set_idle_status(Some(tr("Opções salvas.")));
        if lang_changed {
            // in both languages: who just switched may not read the old one
            let q = "Restart now to change the language?\nReiniciar agora para trocar o idioma?";
            self.dialog = Some(Dialog::Confirm { dlg: Confirm::new("restart", APP_NAME, q), then: Then::Restart { lang: true } });
        } else if theme_changed {
            let q = tr("Reiniciar agora para aplicar as cores novas?");
            self.dialog = Some(Dialog::Confirm { dlg: Confirm::new("restart", APP_NAME, q), then: Then::Restart { lang: false } });
        }
    }

    /// Closes and opens the app again (to change the language of every window).
    fn restart(&mut self, ctx: &egui::Context) {
        if self.mode() != Mode::Idle {
            self.sh.alert(tr("Termine a gravação ou a reprodução antes."));
            return;
        }
        self.shutdown(ctx);
        super::release_single_instance();
        if let Ok(exe) = std::env::current_exe()
            && let Err(e) = std::process::Command::new(exe).args(std::env::args().skip(1)).spawn() {
                log_error("reiniciar", &e.to_string());
            }
        self.close_ok = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    /// Ctrl+Alt+T (simple): opens and starts; again stops; again measures once more.
    /// Ctrl+Alt+Y (programmed): opens the settings; again starts; while counting, cancels.
    fn timer_hotkey(&mut self, a: Action) {
        let k = usize::from(a == Action::TimerProg);
        match &mut self.timers[k] {
            Some(w) if !w.closed => w.hotkey(&self.sh, &mut self.cfg),
            _ => {
                let mut w = TimerWindow::new(k == 1, &self.cfg);
                if k == 0 {
                    w.start(&self.sh, &mut self.cfg);
                } else {
                    w.open_config();
                }
                self.timers[k] = Some(w);
            }
        }
    }

    fn show_tutorial(&mut self, ctx: &egui::Context) {
        if self.tutorial.as_ref().is_some_and(|t| t.open) {
            ctx.send_viewport_cmd_to(egui::ViewportId::from_hash_of("tutorial"), egui::ViewportCommand::Focus);
            return;
        }
        match TutorialWindow::new(self.sh.pal.dark) {
            Ok(t) => self.tutorial = Some(t),
            Err(e) => {
                log_error("ler tutorial", &e);
                self.show_help();
            }
        }
    }

    fn show_help(&mut self) {
        let t = tr(HELP_TEXT)
            .replace("{rec}", &self.hk(Action::Record))
            .replace("{save}", &self.hk(Action::Save))
            .replace("{discard}", &self.hk(Action::Discard))
            .replace("{stop}", &self.hk(Action::Stop));
        let title = trf("{APP_NAME} {APP_VERSION} — Ajuda", &[("APP_NAME", APP_NAME), ("APP_VERSION", APP_VERSION)]);
        self.sh.alert(format!("{title}\n\n{t}"));
    }

    /// Reminds to empty macros\trash when it has many macros or old ones.
    fn check_trash(&mut self) {
        if !self.cfg.trash_remind || self.mode() != Mode::Idle || self.dialog.is_some() {
            return;
        }
        let items = trash_items(&self.lib.trash_dir);
        if items.is_empty() {
            return;
        }
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64());
        let oldest = items.iter().map(|(_, m)| *m).fold(f64::INFINITY, f64::min);
        let age = (now - oldest) / 86400.0;
        if items.len() < TRASH_REMIND_COUNT && age < TRASH_REMIND_DAYS {
            return;
        }
        if now - self.cfg.trash_reminded < TRASH_SNOOZE_DAYS * 86400.0 {
            return;
        }
        self.cfg.trash_reminded = now;
        self.cfg.save_now();
        self.dialog = Some(Dialog::Trash(TrashDialog { count: items.len(), days: age as i64, never: false, status: String::new(), dir: self.lib.trash_dir.clone() }));
    }

    /// Closing: stops what is running and saves the window position.
    fn shutdown(&mut self, ctx: &egui::Context) {
        self.sh.hooks.end_recording();
        for t in self.timers.iter_mut().flatten() {
            t.close(&mut self.cfg);
        }
        if let Some(s) = &self.stop {
            s.store(true, Ordering::SeqCst);
            let until = Instant::now() + Duration::from_secs(2);
            while self.mode() == Mode::Playing && Instant::now() < until {
                if let Ok(Msg::PlayDone { .. }) = self.rx.recv_timeout(Duration::from_millis(50)) {
                    self.sh.hooks.end_playing();
                }
            }
        }
        self.commit_fields();
        self.sh.hooks.stop();
        self.sh.ocr.close();
        let (inner, outer, minimized, maximized, ppp) = ctx.input(|i| {
            let v = i.viewport();
            (v.inner_rect, v.outer_rect, v.minimized, v.maximized, i.pixels_per_point())
        });
        if let (Some(inner), Some(outer), Some(false), Some(false)) = (inner, outer, minimized, maximized) {
            let g = format!(
                "{}x{}+{}+{}",
                (inner.width() * ppp).round() as i32,
                (inner.height() * ppp).round() as i32,
                (outer.min.x * ppp).round() as i32,
                (outer.min.y * ppp).round() as i32
            );
            if geometry_on_screen(&g).is_some() {
                self.cfg.geometry = g;
            }
        }
        self.save_cfg();
    }

    // ------------------------------------------------------------ keys

    fn keys(&mut self, ctx: &egui::Context) {
        if self.dialog.is_some() || self.ddocr.is_some() || !self.sh.alerts.is_empty() {
            return;
        }
        // the record hotkey with the app's window in front (outside text fields)
        let hk = self.cfg.hotkeys.get(Action::Record);
        // SAFETY: plain call.
        let down = unsafe { windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState(i32::from(hk.vk)) } as u16 & 0x8000 != 0;
        let focused = ctx.input(|i| i.viewport().focused.unwrap_or(false));
        if down && !self.rec_key_down && focused && !ctx.egui_wants_keyboard_input() && self.mode() == Mode::Idle && current_mods() == hk.mods {
            self.start_recording(ctx, false);
        }
        self.rec_key_down = down;
        if self.key_edit.is_some() || self.inline.is_some() || self.renaming.is_some() {
            return;
        }
        let typing = ctx.egui_wants_keyboard_input();
        let ctrl = Modifiers::CTRL;
        let cs = Modifiers::CTRL | Modifiers::SHIFT;
        let k = |ctx: &egui::Context, m: Modifiers, key: Key| ctx.input_mut(|i| i.consume_key(m, key));
        if k(ctx, ctrl, Key::F) && self.cur.is_some() {
            let q = self.find.as_ref().map_or(String::new(), |f| f.0.clone());
            self.find = Some((q, String::new(), true));
            self.find_step(0);
        }
        if self.find.is_some() {
            if k(ctx, Modifiers::SHIFT, Key::F3) {
                self.find_step(-1);
            } else if k(ctx, Modifiers::NONE, Key::F3) {
                self.find_step(1);
            }
        }
        if typing {
            return;
        }
        if k(ctx, cs, Key::Z) || k(ctx, ctrl, Key::Z) {
            self.swap_history(true);
            return;
        }
        if k(ctx, ctrl, Key::Y) {
            self.swap_history(false);
            return;
        }
        let (copy, cut, paste) = ctx.input(|i| {
            let mut r = (false, false, false);
            for e in &i.events {
                match e {
                    egui::Event::Copy => r.0 = true,
                    egui::Event::Cut => r.1 = true,
                    egui::Event::Paste(_) | egui::Event::PasteImage(_) => r.2 = true,
                    _ => {}
                }
            }
            r
        });
        let nav = |ctx: &egui::Context| -> Option<(i64, bool)> {
            for (key, d) in [(Key::ArrowUp, -1), (Key::ArrowDown, 1), (Key::Home, i64::MIN), (Key::End, i64::MAX), (Key::PageUp, -10), (Key::PageDown, 10)] {
                if ctx.input_mut(|i| i.consume_key(Modifiers::SHIFT, key)) {
                    return Some((d, true));
                }
                if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, key)) {
                    return Some((d, false));
                }
            }
            None
        };
        match self.area {
            Area::Steps => {
                if self.cur.is_none() {
                    return;
                }
                if k(ctx, cs, Key::G) {
                    self.ungroup_steps();
                } else if k(ctx, ctrl, Key::G) {
                    self.group_steps();
                } else if k(ctx, Modifiers::NONE, Key::Escape) {
                    self.cancel_group_pick(false);
                } else if k(ctx, Modifiers::NONE, Key::Enter) {
                    self.edit_step();
                } else if k(ctx, Modifiers::NONE, Key::Delete) {
                    self.delete_steps();
                } else if k(ctx, ctrl, Key::M) {
                    self.merge_moves();
                } else if k(ctx, ctrl, Key::A) {
                    let m = self.cur_macro().expect("macro");
                    self.sel = tree_rows(&m.steps, self.cfg.show_moves, false).into_iter().map(|r| r.0).collect();
                } else if copy {
                    self.copy_steps(ctx, "copiado(s)");
                } else if cut {
                    self.cut_steps(ctx);
                } else if paste {
                    self.paste_steps();
                } else if k(ctx, Modifiers::NONE, Key::ArrowLeft) || k(ctx, Modifiers::NONE, Key::ArrowRight) {
                    let open = ctx.input(|i| i.key_down(Key::ArrowRight));
                    if let Some(f) = self.focus {
                        self.toggle_block(f, open);
                    }
                } else if let Some((d, ext)) = nav(ctx) {
                    let d = if d.abs() == 10 { d.signum() * self.page_rows.max(1) as i64 } else { d };
                    self.steps_nav(d, ext);
                }
            }
            Area::Lib => {
                if k(ctx, Modifiers::NONE, Key::Delete) {
                    self.delete_macro();
                } else if k(ctx, Modifiers::NONE, Key::F2) {
                    self.rename_folder(None);
                } else if k(ctx, ctrl, Key::A) {
                    self.lib_sel = self.lib_rows(false).into_iter().map(|r| r.0).collect();
                    self.on_lib_select();
                } else if let Some((d, ext)) = nav(ctx) {
                    self.lib_nav(d, ext);
                }
            }
        }
    }

    fn steps_nav(&mut self, delta: i64, extend: bool) {
        let Some(m) = self.cur_macro() else { return };
        let rows: Vec<usize> = tree_rows(&m.steps, self.cfg.show_moves, false).into_iter().map(|r| r.0).collect();
        if rows.is_empty() {
            return;
        }
        let foc = self.focus.and_then(|f| rows.iter().position(|&r| r == f));
        let i = match (foc, delta) {
            (_, i64::MIN) => 0,
            (_, i64::MAX) => rows.len() - 1,
            (None, _) => 0,
            (Some(f), d) => (f as i64 + d).clamp(0, rows.len() as i64 - 1) as usize,
        };
        let target = rows[i];
        if extend {
            let anchor = self.anchor.filter(|a| rows.contains(a)).unwrap_or(target);
            let (a, b) = (rows.iter().position(|&r| r == anchor).unwrap_or(0), i);
            self.sel = rows[a.min(b)..=a.max(b)].iter().copied().collect();
            self.anchor = Some(anchor);
        } else {
            self.sel = BTreeSet::from([target]);
            self.anchor = Some(target);
        }
        self.focus = Some(target);
        self.scroll_to = Some(target);
    }

    // ------------------------------------------------------------ drawing

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        let p = self.p();
        let mode = self.mode();
        let ctx = ui.ctx().clone();
        ui.horizontal(|ui| {
            ui.spacing_mut().button_padding = vec2(10.0, 6.0);
            if primary_button(ui, &p, &trf("●  Gravar  ({v0})", &[("v0", &self.hk(Action::Record))]), mode == Mode::Idle).clicked() {
                self.start_recording(&ctx, true);
            }
            if ui.add_enabled(mode == Mode::Recording, egui::Button::new(plain(&trf("✔  Salvar gravação  ({v0})", &[("v0", &self.hk(Action::Save))])))).clicked() {
                self.ui_save_recording(&ctx);
            }
            if ui.add_enabled(mode == Mode::Recording, egui::Button::new(plain(&trf("✖  Descartar  ({v0})", &[("v0", &self.hk(Action::Discard))])))).clicked() {
                self.ui_discard_recording(&ctx);
            }
            ui.separator();
            if ui.add_enabled(mode == Mode::Idle, egui::Button::new(plain(&tr("▶  Reproduzir selecionada")))).clicked() {
                self.ui_play(&ctx);
            }
            if ui.add_enabled(mode == Mode::Playing, egui::Button::new(plain(&trf("■  Parar  ({v0})", &[("v0", &self.hk(Action::Stop))])))).clicked() {
                self.ui_stop();
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button(tr("Tutorial")).clicked() {
                    self.show_tutorial(&ctx);
                }
                if ui.button(tr("Opções")).clicked() {
                    self.show_options();
                }
                ui.add_space(10.0);
                if ui.checkbox(&mut self.cfg.hotkeys_enabled, tr("Atalhos globais ligados")).changed() {
                    self.toggle_hotkeys();
                }
            });
        });
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        let p = self.p();
        if self.mode() == Mode::Recording {
            let rec = self.sh.hooks.lock().rec.as_ref().map(|r| (r.event_count(), r.elapsed()));
            if let Some((n, el)) = rec {
                let t = trf(
                    "● GRAVANDO — {v0} eventos · {v1}      {v2} salva  ·  {v3} descarta",
                    &[("v0", &n.to_string()), ("v1", &fmt_dur(el.as_millis() as i64)), ("v2", &self.hk(Action::Save)), ("v3", &self.hk(Action::Discard))],
                );
                self.set_status(t, StatusKind::Rec);
            }
            ui.ctx().request_repaint_after(Duration::from_millis(200));
        }
        let (bg, fg) = match self.status.1 {
            StatusKind::Idle => (p.primary, p.on_primary),
            StatusKind::Rec => (p.rec, p.on_rec),
            StatusKind::Play => (p.play, Color32::WHITE),
            StatusKind::Warn => (p.warn, Color32::WHITE),
        };
        egui::Frame::new().fill(bg).inner_margin(egui::Margin::symmetric(12, 7)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add(egui::Label::new(RichText::new(&self.status.0).color(fg).size(15.0).family(egui::FontFamily::Name("bahn".into()))).truncate());
        });
        let prefix = match self.status.1 {
            StatusKind::Rec => tr("● GRAVANDO — "),
            StatusKind::Play => tr("▶ REPRODUZINDO — "),
            _ => String::new(),
        };
        let title = prefix + APP_NAME;
        if title != self.title {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.title = title;
        }
    }

    fn slots_panel(&mut self, ui: &mut egui::Ui) {
        let p = self.p();
        egui::Frame::new().stroke(Stroke::new(1.0, p.line)).show(ui, |ui| {
            band(ui, &p, &tr(" Atalhos F1–F12 "));
            egui::Frame::new().inner_margin(8).show(ui, |ui| {
                let w = (ui.available_width() - ui.spacing().item_spacing.x) / 2.0;
                ui.horizontal_top(|ui| {
                    for col in 0..2u8 {
                        ui.vertical(|ui| {
                            ui.set_width(w);
                            ui.horizontal(|ui| {
                                ui.add_sized(vec2(58.0, 18.0), egui::Label::new(RichText::new(tr("Tecla")).strong()));
                                ui.label(RichText::new(tr("Macro")).strong());
                            });
                            for n in (1 + 6 * col)..(7 + 6 * col) {
                                let (rect, r) = ui.allocate_exact_size(vec2(w, LIB_ROW_H), Sense::click());
                                let on = self.slot_sel == Some(n);
                                if on {
                                    ui.painter().rect_filled(rect, 0.0, p.primary);
                                }
                                let kb = egui::Rect::from_min_size(rect.min + vec2(12.0, 4.0), vec2(34.0, 18.0));
                                key_block(ui.painter(), kb, &format!("F{n}"), &p);
                                let mid = self.cfg.slot(n).map(String::from);
                                let name = mid.as_ref().and_then(|m| self.lib.macros.get(m)).map_or_else(|| tr("— vazio —"), |m| m.name.clone());
                                let ink = if on { p.on_primary } else if mid.is_some() { p.ink } else { p.empty };
                                let galley = ui.painter().layout(name, egui::FontId::proportional(14.0), ink, w - 70.0);
                                ui.painter().galley(rect.min + vec2(64.0, (LIB_ROW_H - galley.size().y) / 2.0), galley, ink);
                                if r.clicked() {
                                    self.on_slot_select(n);
                                }
                            }
                        });
                    }
                });
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui.add_sized(vec2(w, 26.0), egui::Button::new(tr("Tirar a macro desta tecla"))).clicked() {
                        self.clear_selected_slot();
                    }
                    if ui.add_sized(vec2(w, 26.0), egui::Button::new(tr("Tirar todas as macros"))).clicked() {
                        self.clear_all_slots();
                    }
                });
            });
        });
    }

    fn library_panel(&mut self, ui: &mut egui::Ui) {
        let p = self.p();
        let n_sel = self.lib_selection().len();
        let title = if n_sel > 1 { trf(" Biblioteca de macros — {n} selecionadas ", &[("n", &n_sel.to_string())]) } else { tr(" Biblioteca de macros ") };
        egui::Frame::new().stroke(Stroke::new(1.0, p.line)).show(ui, |ui| {
            ui.set_min_height(ui.available_height());
            band(ui, &p, &title);
            egui::Frame::new().inner_margin(8).show(ui, |ui| {
                let sp = ui.spacing().item_spacing;
                // header, at the same places as the row texts
                let (head, _) = ui.allocate_exact_size(vec2(ui.available_width(), 18.0), Sense::hover());
                let hf = egui::FontId::new(14.0, egui::FontFamily::Name("segoe_bold".into()));
                let hp = ui.painter();
                hp.text(egui::pos2(head.min.x + 44.0, head.center().y), egui::Align2::LEFT_CENTER, tr("Nome"), hf.clone(), p.ink);
                hp.text(egui::pos2(head.max.x - 78.0, head.center().y), egui::Align2::RIGHT_CENTER, tr("Passos"), hf.clone(), p.ink);
                hp.text(egui::pos2(head.max.x - 6.0, head.center().y), egui::Align2::RIGHT_CENTER, tr("Duração"), hf, p.ink);
                let list_h = (ui.available_height() - 6.0 - 2.0 * 26.0 - 2.0 * sp.y).max(60.0);
                let rows = self.lib_rows(false);
                let mut rects: Vec<(String, bool, egui::Rect)> = Vec::new();
                let mut clicked: Option<(String, bool, bool)> = None;
                let mut menu_cmd: Option<AppCmd> = None;
                let mut toggle: Option<String> = None;
                let scroll = egui::ScrollArea::vertical().id_salt("lib_list").max_height(list_h).min_scrolled_height(list_h).auto_shrink([false, false]);
                let pointer = ui.ctx().input(|i| (i.pointer.interact_pos(), i.pointer.primary_down(), i.pointer.primary_released(), i.modifiers));
                scroll.show(ui, |ui| {
                    for (id, child) in &rows {
                        let folder = is_folder(id);
                        let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), LIB_ROW_H), Sense::click_and_drag());
                        rects.push((id.clone(), *child, rect));
                        if self.lib_scroll_to.as_ref() == Some(id) {
                            ui.scroll_to_rect(rect, None);
                            self.lib_scroll_to = None;
                        }
                        let on = self.lib_sel.contains(id);
                        let drop_into = matches!(self.lib_drag.as_ref().and_then(|d| d.drop.clone()), Some(Drop::Into(ref f)) if f == id);
                        if on {
                            ui.painter().rect_filled(rect, 0.0, p.primary);
                        } else if drop_into {
                            ui.painter().rect_filled(rect, 0.0, p.drop);
                        }
                        let ink = if on { p.on_primary } else { p.ink };
                        let mut x = rect.min.x + 4.0 + if *child { 20.0 } else { 0.0 };
                        if folder {
                            let f = self.lib.folder(id);
                            let open = f.is_some_and(|f| f.open);
                            let arrow = egui::Rect::from_min_size(egui::pos2(x, rect.min.y), vec2(16.0, LIB_ROW_H));
                            ui.painter().text(arrow.center(), egui::Align2::CENTER_CENTER, if open { "▾" } else { "▸" }, egui::FontId::proportional(14.0), ink);
                            if r.clicked() && pointer.0.is_some_and(|pp| arrow.contains(pp)) {
                                toggle = Some(id.clone());
                            }
                            x += 18.0;
                            folder_icon(ui.painter(), egui::pos2(x, rect.center().y - 7.0), &p);
                            x += 22.0;
                            let n = f.map_or(0, |f| f.items.iter().filter(|m| self.lib.macros.contains_key(*m)).count());
                            if let Some((rid, text, focused)) = &mut self.renaming
                                && rid == id {
                                    let er = egui::Rect::from_min_max(egui::pos2(x, rect.min.y + 1.0), egui::pos2(rect.max.x - 4.0, rect.max.y - 1.0));
                                    let te = ui.put(er, egui::TextEdit::singleline(text));
                                    if !*focused {
                                        te.request_focus();
                                        *focused = true;
                                    }
                                    if te.lost_focus() {
                                        let esc = ui.input(|i| i.key_pressed(Key::Escape));
                                        menu_cmd = Some(Box::new(move |a: &mut App| a.finish_rename(!esc)));
                                    }
                                    continue;
                                }
                            let name = f.map_or(String::new(), |f| format!("{}  ({n})", f.name));
                            ui.painter().text(egui::pos2(x, rect.center().y), egui::Align2::LEFT_CENTER, name, egui::FontId::new(14.0, egui::FontFamily::Name("segoe_bold".into())), ink);
                            if r.double_clicked() {
                                toggle = Some(id.clone());
                            }
                        } else if let Some(m) = self.lib.macros.get(id) {
                            if let Some(n) = self.slot_of(id) {
                                key_block(ui.painter(), egui::Rect::from_min_size(egui::pos2(x, rect.min.y + 4.0), vec2(34.0, 18.0)), &format!("F{n}"), &p);
                            }
                            x += 40.0;
                            let right = rect.max.x - 130.0;
                            let galley = ui.painter().layout_no_wrap(m.name.clone(), egui::FontId::proportional(14.0), ink);
                            let clip = egui::Rect::from_min_max(egui::pos2(x, rect.min.y), egui::pos2(right, rect.max.y));
                            ui.painter().with_clip_rect(clip).galley(egui::pos2(x, rect.center().y - galley.size().y / 2.0), galley, ink);
                            let f = egui::FontId::proportional(14.0);
                            ui.painter().text(egui::pos2(rect.max.x - 78.0, rect.center().y), egui::Align2::RIGHT_CENTER, m.steps.len().to_string(), f.clone(), ink);
                            ui.painter().text(egui::pos2(rect.max.x - 6.0, rect.center().y), egui::Align2::RIGHT_CENTER, fmt_dur(m.duration_ms()), f, ink);
                        }
                        // press: maybe the start of a drag
                        if r.is_pointer_button_down_on() && self.lib_drag.is_none() && pointer.1 && !pointer.3.ctrl && !pointer.3.shift {
                            let keep = on && self.lib_sel.len() > 1;
                            self.lib_drag = Some(LibDrag { item: id.clone(), y: pointer.0.map_or(0.0, |pp| pp.y), active: false, keep, moving: Vec::new(), drop: None });
                            if !keep && toggle.is_none() {
                                clicked = Some((id.clone(), false, false));
                            }
                        }
                        if r.clicked() && (pointer.3.ctrl || pointer.3.shift) {
                            clicked = Some((id.clone(), pointer.3.ctrl, pointer.3.shift));
                        }
                        if r.secondary_clicked() && !self.lib_sel.contains(id) {
                            clicked = Some((id.clone(), false, false));
                        }
                        let (rid, rfold) = (id.clone(), folder);
                        r.context_menu(|ui| {
                            if ui.button(tr("Nova pasta")).clicked() {
                                menu_cmd = Some(Box::new(App::new_folder));
                                ui.close();
                            }
                            if rfold {
                                if ui.button(tr("Renomear pasta    F2")).clicked() {
                                    let f = rid.clone();
                                    menu_cmd = Some(Box::new(move |a: &mut App| a.rename_folder(Some(f))));
                                    ui.close();
                                }
                                if ui.button(tr("Excluir pasta (as macros ficam)")).clicked() {
                                    let mut fs: Vec<String> = self.lib_sel.iter().filter(|f| is_folder(f)).cloned().collect();
                                    if fs.is_empty() {
                                        fs.push(rid.clone());
                                    }
                                    menu_cmd = Some(Box::new(move |a: &mut App| a.delete_folders(fs, true)));
                                    ui.close();
                                }
                            }
                            let mids = self.lib_selection();
                            if !mids.is_empty() {
                                let folders: Vec<(String, String)> = self.lib.folders.iter().map(|(k, f)| (k.clone(), f.name.clone())).collect();
                                let order: Vec<String> = self.lib.order.clone();
                                let mut folders: Vec<(String, String)> = order.iter().filter_map(|o| folders.iter().find(|(k, _)| k == o).cloned()).collect();
                                folders.dedup();
                                if !folders.is_empty() {
                                    ui.menu_button(tr("Mover para a pasta"), |ui| {
                                        for (fid, name) in folders {
                                            if ui.button(name).clicked() {
                                                let ms = mids.clone();
                                                menu_cmd = Some(Box::new(move |a: &mut App| a.move_to_folder(Some(fid), ms)));
                                                ui.close();
                                            }
                                        }
                                    });
                                }
                                if mids.iter().any(|m| self.lib.folder_of(m).is_some()) && ui.button(tr("Tirar da pasta")).clicked() {
                                    let ms = mids.clone();
                                    menu_cmd = Some(Box::new(move |a: &mut App| a.move_to_folder(None, ms)));
                                    ui.close();
                                }
                            }
                        });
                    }
                    // the space below the rows (drop at the end)
                    let rest = ui.available_size();
                    if rest.y > 0.0 {
                        ui.allocate_exact_size(rest, Sense::hover());
                    }
                    // drop line
                    if let Some(d) = self.lib_drag.as_ref().filter(|d| d.active) {
                        let line = match &d.drop {
                            Some(Drop::End) => rects.last().map(|(_, _, r)| (r.bottom(), 0.0)),
                            Some(Drop::Before(t)) => rects.iter().find(|(i, _, _)| i == t).map(|(_, c, r)| (r.top(), if *c { 20.0 } else { 0.0 })),
                            Some(Drop::After(t)) => {
                                // after an open folder = after the last one inside
                                let last_kid = self.lib.folder(t).filter(|f| f.open).and_then(|f| f.items.last().cloned());
                                let at = last_kid.as_ref().and_then(|k| rects.iter().find(|(i, _, _)| i == k)).or_else(|| rects.iter().find(|(i, _, _)| i == t));
                                at.map(|(_, c, r)| (r.bottom(), if *c { 20.0 } else { 0.0 }))
                            }
                            Some(Drop::IntoFirst(t)) => rects.iter().find(|(i, _, _)| i == t).map(|(_, _, r)| (r.bottom(), 20.0)),
                            _ => None,
                        };
                        if let Some((y, x)) = line {
                            let r0 = ui.min_rect();
                            ui.painter().line_segment([egui::pos2(r0.min.x + x, y), egui::pos2(r0.max.x, y)], Stroke::new(2.0, p.primary));
                        }
                    }
                });
                // drag in progress
                let start = self.lib_drag.as_ref().filter(|d| !d.active && pointer.1 && pointer.0.is_some_and(|pp| (pp.y - d.y).abs() >= 6.0)).map(|d| d.item.clone());
                if let Some(item) = start {
                    let moving = if is_folder(&item) {
                        vec![item.clone()] // a folder: drags only it (with what it has inside)
                    } else if self.lib_sel.contains(&item) {
                        self.lib_rows(true).into_iter().map(|r| r.0).filter(|k| self.lib_sel.contains(k) && !is_folder(k)).collect()
                    } else {
                        vec![item.clone()]
                    };
                    if let Some(d) = &mut self.lib_drag {
                        d.active = true;
                        d.moving = moving;
                    }
                }
                if let Some(d) = self.lib_drag.as_ref().filter(|d| d.active) {
                    let drop = pointer.0.and_then(|pp| self.drop_at(&rects, pp.y, &d.moving));
                    ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
                    if let Some(d) = &mut self.lib_drag {
                        d.drop = drop;
                    }
                }
                if (pointer.2 || !pointer.1)
                    && let Some(d) = self.lib_drag.take() {
                        if d.active {
                            if let Some(drop) = &d.drop {
                                let before = self.lib.layout();
                                let parent = self.apply_drop(&d.moving, drop);
                                if self.lib.layout() != before {
                                    self.refresh_library();
                                    self.lib_sel = d.moving.iter().cloned().collect();
                                    self.lib_focus = Some(d.item.clone());
                                    let n = d.moving.len();
                                    let msg = if is_folder(&d.item) {
                                        tr("Pasta movida. A nova ordem fica salva.")
                                    } else if let Some(f) = parent.as_ref().and_then(|f| self.lib.folder(f)) {
                                        let where_ = trf("na pasta \"{v0}\"", &[("v0", &f.name)]);
                                        if n > 1 {
                                            trf("{n} macros {where}.", &[("n", &n.to_string()), ("where", &where_)])
                                        } else {
                                            trf("Macro {where}. A nova ordem fica salva.", &[("where", &where_)])
                                        }
                                    } else if n > 1 {
                                        trf("{n} macros movidas.", &[("n", &n.to_string())])
                                    } else {
                                        tr("Macro movida. A nova ordem fica salva.")
                                    };
                                    self.set_idle_status(Some(msg));
                                }
                            }
                        } else if d.keep {
                            // click without dragging on a selected group: only it stays, as in Explorer
                            clicked = Some((d.item.clone(), false, false));
                        }
                    }
                if let Some(t) = toggle {
                    let open = self.lib.folder(&t).is_some_and(|f| f.open);
                    self.set_folder_open(&t, !open);
                }
                if let Some((id, c, s)) = clicked {
                    self.lib_click(&id, c, s);
                }
                if let Some(f) = menu_cmd {
                    f(self);
                }
                // buttons
                ui.add_space(6.0);
                let bw = (ui.available_width() - 2.0 * sp.x) / 3.0;
                let btns: [(String, AppFn); 6] = [
                    (tr("Nova"), App::new_empty_macro),
                    (tr("Nova pasta"), App::new_folder),
                    (tr("Duplicar"), App::duplicate_macro),
                    (tr("Excluir"), App::delete_macro),
                    (tr("Importar"), App::import_macros),
                    (tr("Exportar"), App::export_macro),
                ];
                for row in btns.chunks(3) {
                    ui.horizontal(|ui| {
                        for (t, f) in row {
                            if ui.add_sized(vec2(bw, 26.0), egui::Button::new(t)).clicked() {
                                f(self);
                            }
                        }
                    });
                }
            });
        });
    }

    fn editor(&mut self, ui: &mut egui::Ui) {
        let p = self.p();
        egui::Frame::new().stroke(Stroke::new(1.0, p.line)).show(ui, |ui| {
            ui.set_min_height(ui.available_height());
            band(ui, &p, &tr(" Editor da macro selecionada "));
            egui::Frame::new().inner_margin(8).show(ui, |ui| self.editor_body(ui, &p));
        });
    }

    fn editor_body(&mut self, ui: &mut egui::Ui, p: &Pal) {
        let has = self.cur_macro().is_some();
        let commit = |r: &egui::Response| r.lost_focus();
        ui.add_enabled_ui(has, |ui| {
            ui.horizontal(|ui| {
                ui.label(tr("Nome:"));
                let r = ui.add(egui::TextEdit::singleline(&mut self.f.name).desired_width(250.0));
                if self.focus_name {
                    r.request_focus();
                    self.focus_name = false;
                }
                if commit(&r) {
                    self.commit_fields();
                }
                ui.add_space(12.0);
                ui.label(tr("Atalho:"));
                let cur_slot = self.cur.as_ref().and_then(|c| self.slot_of(c));
                let mut slot = cur_slot;
                let mut items: Vec<(Option<u8>, String)> = vec![(None, "—".into())];
                items.extend((1..=12u8).map(|n| (Some(n), format!("F{n}"))));
                if super::combo(ui, "slot_combo", &mut slot, &items, 70.0) {
                    self.on_slot_combo(slot);
                }
                ui.add_space(12.0);
                ui.label(tr("Mouse:"));
                let mut mm = self.cur_macro().map_or(MouseMode::Auto, |m| m.mouse_mode);
                let items: Vec<(MouseMode, String)> = MouseMode::ALL.iter().map(|m| (*m, m.label())).collect();
                if super::combo(ui, "mmode_combo", &mut mm, &items, 170.0) {
                    self.commit_fields();
                    self.set_mouse_mode(mm);
                }
            });
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label(tr("Executar"));
                let r = super::int_field(ui, &mut self.f.repeat, 60.0);
                if commit(&r) {
                    self.commit_fields();
                }
                ui.label(tr("vez(es)  (0 = sem parar)"));
                ui.add_space(14.0);
                ui.label(tr("Espera antes de repetir:"));
                let r = super::int_field(ui, &mut self.f.rwait, 80.0);
                if commit(&r) {
                    self.commit_fields();
                }
                ui.label(tr("ms"));
                ui.add_space(14.0);
                ui.label(tr("Espera inicial:"));
                let r = super::int_field(ui, &mut self.f.swait, 80.0);
                if commit(&r) {
                    self.commit_fields();
                }
                ui.label(tr("ms"));
            });
        });
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let info = self.info_text();
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.checkbox(&mut self.cfg.show_moves, tr("Mostrar movimentos do mouse")).changed() {
                    self.toggle_moves();
                }
                ui.add_space(12.0);
                let mut ds = self.cur_macro().is_some_and(|m| m.done_sound);
                if ui.add_enabled(has, egui::Checkbox::new(&mut ds, tr("Som ao concluir"))).changed() {
                    self.toggle_done_sound(ds);
                }
                ui.add_space(12.0);
                if ui.button(tr("Variáveis")).clicked() {
                    self.vars_win = Some(VarsWindow { open: true });
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.add(egui::Label::new(RichText::new(info).color(p.muted)).truncate());
                });
            });
        });
        // Ctrl+F: the "Achar passo" bar (shows only when used)
        let mut close_find = false;
        let mut find_dir: Option<i32> = None;
        if let Some((q, info, focus)) = &mut self.find {
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                ui.label(tr("Achar passo:"));
                let r = ui.add(egui::TextEdit::singleline(q).desired_width(230.0));
                if *focus {
                    r.request_focus();
                    *focus = false;
                }
                if r.changed() {
                    find_dir = Some(0);
                }
                let (enter, shift, esc, up, down) = ui.input(|i| (i.key_pressed(Key::Enter), i.modifiers.shift, i.key_pressed(Key::Escape), i.key_pressed(Key::ArrowUp), i.key_pressed(Key::ArrowDown)));
                if r.lost_focus() && enter {
                    find_dir = Some(if shift { -1 } else { 1 });
                    r.request_focus();
                } else if r.lost_focus() && esc {
                    close_find = true;
                } else if r.has_focus() && (up || down) {
                    find_dir = Some(if up { -1 } else { 1 });
                }
                if ui.button("↑").clicked() {
                    find_dir = Some(-1);
                }
                if ui.button("↓").clicked() {
                    find_dir = Some(1);
                }
                muted(ui, p, info);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button(tr("Fechar")).clicked() {
                        close_find = true;
                    }
                });
            });
        }
        if let Some(d) = find_dir {
            self.find_step(d);
        }
        if close_find {
            self.find = None;
            self.area = Area::Steps;
        }
        ui.add_space(4.0);
        let hint = tr("Dica: duplo clique em \"Espera\", \"X\", \"Y\" ou \"Detalhe\" muda o valor direto. Duplo clique em \"Grupo(s)\" marca o início e depois o fim de um grupo (Ctrl+G agrupa a seleção). Se/Enquanto/Repetir/Ir para: Inserir. Ctrl+F acha um passo.");
        let hint_h = ui.fonts_mut(|f| f.layout(hint.clone(), egui::FontId::proportional(14.0), p.muted, ui.available_width()).size().y);
        let table_h = (ui.available_height() - 36.0 - hint_h - 12.0).max(120.0);
        self.steps_table(ui, p, table_h);
        ui.add_space(6.0);
        self.step_buttons(ui);
        ui.add_space(4.0);
        ui.add(egui::Label::new(RichText::new(hint).color(p.muted)).wrap());
    }

    fn step_buttons(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        ui.horizontal(|ui| {
            let b = |ui: &mut egui::Ui, t: &str| ui.add(egui::Button::new(t).min_size(vec2(if t.chars().count() > 2 { 56.0 } else { 30.0 }, 26.0)));
            if b(ui, &tr("Inserir")).clicked() {
                self.insert_step();
            }
            if b(ui, &tr("Editar")).clicked() {
                self.edit_step();
            }
            if b(ui, &tr("Duplicar")).clicked() {
                self.duplicate_steps();
            }
            if b(ui, &tr("Excluir")).clicked() {
                self.delete_steps();
            }
            // ↑ ↓: holding the button repeats (once, then after 0.4 s every 60 ms)
            for (t, d) in [("↑", -1), ("↓", 1)] {
                let r = b(ui, t);
                if r.is_pointer_button_down_on() {
                    let now = Instant::now();
                    match self.hold {
                        Some((hd, next)) if hd == d => {
                            if now >= next {
                                self.hold = if self.move_steps(d) { Some((d, now + Duration::from_millis(60))) } else { Some((d, now + Duration::from_secs(3600))) };
                            }
                        }
                        _ => self.hold = if self.move_steps(d) { Some((d, now + Duration::from_millis(400))) } else { Some((d, now + Duration::from_secs(3600))) },
                    }
                    ctx.request_repaint_after(Duration::from_millis(30));
                } else if self.hold.is_some_and(|(hd, _)| hd == d) {
                    self.hold = None;
                }
            }
            if b(ui, &tr("Mesclar")).clicked() {
                self.merge_moves();
            }
            if b(ui, &tr("Agrupar")).clicked() {
                self.group_steps();
            }
            if b(ui, &tr("Desagrupar")).clicked() {
                self.ungroup_steps();
            }
            if b(ui, &tr("Esperas")).clicked() {
                self.adjust_waits();
            }
            if b(ui, &tr("Desfazer")).clicked() {
                self.swap_history(true);
            }
            if b(ui, &tr("Refazer")).clicked() {
                self.swap_history(false);
            }
        });
    }

    fn steps_table(&mut self, ui: &mut egui::Ui, p: &Pal, height: f32) {
        let Some(m) = self.cur.as_ref().and_then(|c| self.lib.macros.get(c)) else {
            ui.allocate_space(vec2(ui.available_width(), height));
            return;
        };
        let steps = &m.steps;
        let key = (self.cur.clone().unwrap_or_default(), self.steps_gen, self.cfg.show_moves);
        if self.table.as_ref().is_none_or(|t| t.key != key) {
            self.table = Some(TableCache::new(key, steps));
        }
        let Some(TableCache { rows, pairs, gctx, times, .. }) = self.table.as_ref() else { return };
        let pick = self.group_pick.as_ref().filter(|(m, _)| Some(m) == self.cur.as_ref()).map(|(_, i)| *i);
        self.page_rows = ((height / ROW_H) as usize).saturating_sub(2).max(1);
        let mut evs: Vec<StepEv> = Vec::new();
        let mods = ui.input(|i| i.modifiers);
        let headers = [tr("Grupo(s)"), "#".into(), tr("Momento (s)"), tr("Espera (ms)"), tr("Ação"), "X".into(), "Y".into(), tr("Detalhe")];
        let right = [false, true, true, true, false, true, true, false];
        let mut tb = TableBuilder::new(ui)
            .id_salt(("steps", self.cur.clone()))
            .striped(false)
            .resizable(true)
            .sense(Sense::click())
            .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
            .min_scrolled_height(height)
            .max_scroll_height(height)
            .auto_shrink([false, false])
            .column(Column::initial(110.0).at_least(40.0).clip(true))
            .column(Column::initial(45.0).at_least(30.0))
            .column(Column::initial(92.0).at_least(40.0))
            .column(Column::initial(88.0).at_least(40.0))
            .column(Column::initial(165.0).at_least(60.0).clip(true))
            .column(Column::initial(50.0).at_least(30.0))
            .column(Column::initial(50.0).at_least(30.0))
            .column(Column::remainder().at_least(80.0).clip(true));
        if self.scroll_top > 0 {
            tb = tb.vertical_scroll_offset(0.0);
            self.scroll_top -= 1;
        }
        if let Some(s) = self.scroll_to.take()
            && let Some(ri) = rows.iter().position(|r| r.0 == s) {
                tb = tb.scroll_to_row(ri, None);
            }
        let key_edit = self.key_edit.as_ref().map(|k| k.0);
        let inline = &mut self.inline;
        let sel = &self.sel;
        tb.header(22.0, |mut h| {
            for (k, t) in headers.iter().enumerate() {
                h.col(|ui| {
                    ui.painter().rect_filled(ui.max_rect().expand2(vec2(4.0, 0.0)), 0.0, p.head);
                    ui.add_space(4.0);
                    if right[k] {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.add_space(4.0);
                            ui.label(RichText::new(t).color(p.head_ink).strong());
                        });
                    } else {
                        ui.label(RichText::new(t).color(p.head_ink).strong());
                    }
                });
            }
        })
        .body(|body| {
            body.rows(ROW_H, rows.len(), |mut row| {
                let (i, depth) = rows[row.index()];
                let st = &steps[i];
                let (mut vals, tag) = step_view(i, st, times[i], inner_info(steps, i, pairs));
                if st.kind == Kind::End
                    && let Some(s) = pairs[i] {
                        vals[3] = end_label(&steps[s]);
                    }
                let selected = sel.contains(&i);
                let (mut bg, mut fg) = row_colors(p, tag, gctx[i]);
                if pick == Some(i) {
                    bg = p.pick;
                }
                if selected {
                    (bg, fg) = (p.primary, p.on_primary);
                }
                let texts = [group_text(st), vals[0].clone(), vals[1].clone(), vals[2].clone(), vals[3].clone(), vals[4].clone(), vals[5].clone(), vals[6].clone()];
                for (k, text) in texts.iter().enumerate() {
                    let (_, resp) = row.col(|ui| {
                        ui.painter().rect_filled(ui.max_rect().expand2(vec2(4.0, 1.0)), 0.0, bg);
                        let editing = inline.as_mut().filter(|e| {
                            e.i == i
                                && match e.col {
                                    Col::Group => k == 0,
                                    Col::Wait => k == 3,
                                    Col::X => k == 5,
                                    Col::Y => k == 6,
                                    Col::Detail => k == 7,
                                }
                        });
                        if let Some(e) = editing {
                            let r = ui.add(egui::TextEdit::singleline(&mut e.text).desired_width(ui.available_width().max(120.0)));
                            if !e.focused {
                                r.request_focus();
                                e.focused = true;
                            } else if r.lost_focus() {
                                let (esc, tab) = ui.input(|i| (i.key_pressed(Key::Escape), i.key_pressed(Key::Tab)));
                                evs.push(StepEv::InlineEnd { save: !esc, next: tab });
                            }
                            return;
                        }
                        if k == 7 && key_edit == Some(i) {
                            ui.add_space(4.0);
                            ui.label(RichText::new(tr("Aperte a nova tecla  (Esc cancela)")).color(fg).italics());
                            return;
                        }
                        if k == 0 {
                            ui.add_space(4.0 + depth as f32 * 14.0);
                            if st.kind.is_block_start() && pairs[i].is_some() {
                                let closed = st.kind.block().is_some_and(|b| b.collapsed);
                                let a = ui.add(egui::Label::new(RichText::new(if closed { "▸" } else { "▾" }).color(fg)).sense(Sense::click()));
                                if a.clicked() {
                                    evs.push(StepEv::Toggle(i));
                                }
                            }
                            ui.label(RichText::new(text).color(fg));
                        } else if right[k] {
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                ui.add_space(4.0);
                                ui.label(RichText::new(text).color(fg));
                            });
                        } else {
                            ui.add_space(4.0);
                            ui.add(egui::Label::new(RichText::new(text).color(fg)).truncate());
                        }
                    });
                    if resp.double_clicked() {
                        evs.push(StepEv::Double { i, col: k });
                    } else if resp.clicked() {
                        evs.push(StepEv::Click { i, ctrl: mods.ctrl, shift: mods.shift });
                    } else if resp.secondary_clicked() {
                        evs.push(StepEv::Right(Some(i)));
                    }
                }
            });
        });
        // right click on the empty area of the list: insert at the end
        let free = ui.min_rect();
        if ui.input(|i| i.pointer.secondary_clicked()) && evs.is_empty()
            && let Some(pp) = ui.input(|i| i.pointer.interact_pos())
                && free.contains(pp) && pp.y > free.min.y + 22.0 + rows.len() as f32 * ROW_H {
                    evs.push(StepEv::Right(None));
                }
        for e in evs {
            self.area = Area::Steps;
            match e {
                StepEv::Toggle(i) => {
                    let closed = self.cur_macro().and_then(|m| m.steps.get(i)).and_then(|s| s.kind.block()).is_some_and(|b| b.collapsed);
                    self.toggle_block(i, closed);
                    break;
                }
                StepEv::Click { i, ctrl, shift } => {
                    if self.inline.is_some() || self.key_edit.is_some() {
                        self.key_edit = None;
                        continue;
                    }
                    if ctrl {
                        if !self.sel.remove(&i) {
                            self.sel.insert(i);
                        }
                        self.anchor = Some(i);
                    } else if shift {
                        let vis: Vec<usize> = rows.iter().map(|r| r.0).collect();
                        let anchor = self.anchor.filter(|a| vis.contains(a)).unwrap_or(i);
                        let (a, b) = (vis.iter().position(|&r| r == anchor).unwrap_or(0), vis.iter().position(|&r| r == i).unwrap_or(0));
                        self.sel = vis[a.min(b)..=a.max(b)].iter().copied().collect();
                    } else {
                        self.sel = BTreeSet::from([i]);
                        self.anchor = Some(i);
                    }
                    self.focus = Some(i);
                }
                StepEv::Double { i, col } => {
                    self.on_steps_double(i, col);
                    break;
                }
                StepEv::Right(row) => {
                    // right button = the Insert button (after that step; in an open block, at its beginning)
                    match row {
                        Some(i) => {
                            if !self.sel.contains(&i) {
                                self.sel = BTreeSet::from([i]);
                            }
                            self.focus = Some(i);
                            self.anchor = Some(i);
                        }
                        None => self.sel.clear(),
                    }
                    self.insert_step();
                    break;
                }
                StepEv::InlineEnd { save, next } => {
                    self.finish_inline(save, next);
                    break;
                }
            }
        }
    }

    // ------------------------------------------------------------ dialogs and other windows

    fn dialogs(&mut self, ctx: &egui::Context) {
        let p = self.p();
        if let Some(mut d) = self.dialog.take() {
            let keep = match &mut d {
                Dialog::Step { dlg, .. } => match dlg.show(ctx, &mut self.sh) {
                    Done::Open => true,
                    Done::Cancel => false,
                    Done::Ok((res, wrap)) => {
                        let Dialog::Step { target, .. } = d else { unreachable!() };
                        self.step_dialog_done(target, res, wrap);
                        return;
                    }
                },
                Dialog::Cond { dlg, i } => match dlg.show(ctx, &mut self.sh) {
                    Done::Open => true,
                    Done::Cancel => false,
                    Done::Ok(c) => {
                        let i = *i;
                        let same = self.cur_macro().and_then(|m| m.steps[i].kind.cond()).is_some_and(|old| *old == c);
                        if !same {
                            self.push_undo();
                            let sum = c.summary();
                            if let Some(slot) = self.cur_mut().and_then(|m| m.steps[i].kind.cond_mut()) {
                                *slot = c;
                            }
                            self.save_current();
                            self.set_idle_status(Some(trf("Condição salva: {v0}.", &[("v0", &sum)])));
                        }
                        false
                    }
                },
                Dialog::Options(dlg) => match dlg.show(ctx, &mut self.sh) {
                    Done::Open => true,
                    Done::Cancel => false,
                    Done::Ok(r) => {
                        self.apply_options(r);
                        return;
                    }
                },
                Dialog::Adjust(dlg) => match dlg.show(ctx, &p) {
                    Done::Open => true,
                    Done::Cancel => false,
                    Done::Ok((op, v, s, mv)) => {
                        self.apply_adjust(op, v, s, mv);
                        false
                    }
                },
                Dialog::Trash(dlg) => match dlg.show(ctx, &p) {
                    TrashDone::Open => true,
                    TrashDone::Closed(n, never) => {
                        if never {
                            self.cfg.trash_remind = false;
                            self.cfg.save_now();
                        }
                        if let Some(n) = n {
                            self.set_idle_status(Some(trf("{n} macro(s) excluída(s) foram para a Lixeira do Windows.", &[("n", &n.to_string())])));
                        }
                        false
                    }
                },
                Dialog::FolderDelete { dlg, fids } => match dlg.show(ctx, &p) {
                    Done::Open => true,
                    Done::Cancel => false,
                    Done::Ok(choice) => {
                        let f = std::mem::take(fids);
                        self.apply_folder_delete(f, choice);
                        false
                    }
                },
                Dialog::Confirm { dlg, .. } => match dlg.show(ctx, &p) {
                    Done::Open => true,
                    res => {
                        let yes = matches!(res, Done::Ok(()));
                        let Dialog::Confirm { then, .. } = d else { unreachable!() };
                        self.confirmed(ctx, then, yes);
                        return;
                    }
                },
            };
            if keep && self.dialog.is_none() {
                self.dialog = Some(d);
            }
        }
        if self.sh.want_ddocr {
            self.sh.want_ddocr = false;
            if self.ddocr.is_none() {
                self.ddocr = Some(DdocrDownloadDialog::new(false));
            }
        }
        if let Some(d) = &mut self.ddocr
            && !matches!(d.show(ctx, &mut self.sh), Done::Open) {
                self.ddocr = None;
            }
    }

    fn confirmed(&mut self, ctx: &egui::Context, then: Then, yes: bool) {
        match then {
            Then::DeleteMacros { sel, fsel } if yes => self.apply_delete_macros(sel, fsel),
            Then::ClearSlots if yes => {
                self.cfg.slots.clear();
                self.save_slots();
                self.refresh_library();
                self.set_idle_status(Some(tr("Teclas F1–F12 liberadas. Para encaixar de novo: campo \"Atalho\" no editor.")));
            }
            Then::SwapSlot(n) if yes => {
                if let Some(mid) = self.cur.clone() {
                    self.assign_slot(&mid, Some(n));
                }
            }
            Then::CloseRecording if yes => {
                self.shutdown(ctx);
                self.close_ok = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Then::Restart { .. } if yes => self.restart(ctx),
            Then::Restart { lang: true } => self.set_idle_status(Some(
                "The new language applies next time the app opens. / O idioma novo vale na próxima vez que o app abrir.".into(),
            )),
            Then::Restart { lang: false } => self.set_idle_status(Some(tr("O tema novo vale na próxima vez que o app abrir."))),
            _ => {}
        }
    }

    fn windows(&mut self, ctx: &egui::Context) {
        let names: Vec<String> = self.cur_macro().map(|m| macro_var_names(&m.steps)).unwrap_or_default();
        for k in 0..2 {
            if let Some(w) = &mut self.timers[k] {
                w.show(ctx, &mut self.sh, &mut self.cfg, &names);
                if w.closed {
                    self.timers[k] = None;
                }
            }
        }
        if let Some(v) = &mut self.vars_win {
            let who = self.playing.clone().or_else(|| self.cur.clone());
            let m = who.and_then(|w| self.lib.macros.get(&w));
            let vnames = m.map(|m| macro_var_names(&m.steps)).unwrap_or_default();
            let vals = self.sh.live_vars.lock().unwrap_or_else(|e| e.into_inner()).clone();
            v.show(ctx, &self.sh.pal, m.map(|m| m.name.as_str()), &vnames, &vals);
            if !v.open {
                self.vars_win = None;
            }
        }
        if let Some(t) = &mut self.tutorial {
            t.show(ctx, self.main_rect);
            if !t.open {
                self.tutorial = None;
            }
        }
    }

    fn alerts(&mut self, ctx: &egui::Context) {
        let p = self.p();
        let Some((text, err)) = self.sh.alerts.first().cloned() else { return };
        let mut close = false;
        let m = egui::Modal::new(egui::Id::unique("alert")).frame(egui::Frame::new().fill(p.bg).stroke(Stroke::new(1.0, p.line))).show(ctx, |ui| {
            ui.set_max_width(620.0);
            band(ui, &p, APP_NAME);
            egui::Frame::new().inner_margin(14).show(ui, |ui| {
                egui::ScrollArea::vertical().max_height(ctx.content_rect().height() - 160.0).show(ui, |ui| {
                    ui.label(RichText::new(&text).color(if err { p.bad_ink } else { p.ink }));
                });
                ui.add_space(10.0);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let b = ui.add(egui::Button::new("OK").min_size(vec2(80.0, 26.0)));
                    if b.clicked() || ui.input(|i| i.key_pressed(Key::Enter)) {
                        close = true;
                    }
                });
            });
        });
        if close || m.should_close() {
            self.sh.alerts.remove(0);
        }
    }

    fn first_frame(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        if self.started {
            return;
        }
        if let Ok(h) = frame.window_handle()
            && let RawWindowHandle::Win32(w) = h.as_raw() {
                self.sh.hwnd = w.hwnd.get();
                super::window_icon_and_titlebar(self.sh.hwnd, self.sh.pal.dark);
                self.started = true;
            }
        let _ = ctx;
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.first_frame(&ctx, frame);
        self.main_rect = ctx.input(|i| i.viewport().outer_rect);
        // closing: a recording in progress asks first
        if ctx.input(|i| i.viewport().close_requested()) && !self.close_ok {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            if self.mode() == Mode::Recording {
                if self.dialog.is_none() {
                    let q = tr("Há uma gravação em andamento. Fechar e descartar?");
                    self.dialog = Some(Dialog::Confirm { dlg: Confirm::new("close_rec", APP_NAME, q), then: Then::CloseRecording });
                }
            } else {
                self.dialog = None;
                self.shutdown(&ctx);
                self.close_ok = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
        self.poll(&ctx);
        if self.trash_at.is_some_and(|t| Instant::now() >= t) {
            self.trash_at = None;
            self.check_trash();
        } else if let Some(t) = self.trash_at {
            ctx.request_repaint_after(t.saturating_duration_since(Instant::now()));
        }
        // dialogs open: the global hotkeys wait (the "Compare image" pick still works)
        let busy = self.dialog.is_some() || self.ddocr.is_some() || self.key_edit.is_some() || !self.sh.alerts.is_empty();
        self.sh.hooks.lock().paused = u32::from(busy);
        self.poll_key_edit(&ctx);
        self.keys(&ctx);
        let p = self.p();
        egui::Panel::top("bar").frame(egui::Frame::new().fill(p.bg).inner_margin(egui::Margin { left: 8, right: 8, top: 8, bottom: 4 })).show(ui, |ui| self.top_bar(ui));
        egui::Panel::top("status").frame(egui::Frame::new().fill(p.bg).inner_margin(egui::Margin::symmetric(8, 0))).show(ui, |ui| self.status_bar(ui));
        egui::Panel::left("left").resizable(true).default_size(400.0).min_size(330.0).max_size(700.0).frame(egui::Frame::new().fill(p.bg).inner_margin(egui::Margin { left: 8, right: 4, top: 6, bottom: 8 })).show(ui, |ui| {
            egui::Panel::bottom("slots").frame(egui::Frame::new().fill(p.bg).inner_margin(egui::Margin { left: 0, right: 0, top: 8, bottom: 0 })).show(ui, |ui| self.slots_panel(ui));
            egui::CentralPanel::default().frame(egui::Frame::new().fill(p.bg)).show(ui, |ui| {
                let r = ui.interact(ui.max_rect(), egui::Id::unique("lib_area"), Sense::hover());
                if r.hovered() && ui.input(|i| i.pointer.any_pressed()) {
                    self.area = Area::Lib;
                }
                self.library_panel(ui);
            });
        });
        egui::CentralPanel::default().frame(egui::Frame::new().fill(p.bg).inner_margin(egui::Margin { left: 4, right: 8, top: 6, bottom: 8 })).show(ui, |ui| self.editor(ui));
        self.dialogs(&ctx);
        self.windows(&ctx);
        self.alerts(&ctx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::macros::Button;

    /// Port of the Python `--selftest` (App._selftest_logic): the editor's own logic, without a window.
    #[test]
    fn editor_logic_like_python_selftest() {
        let root = std::env::temp_dir().join(format!("ddmr_app_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dp = crate::paths::DataPaths::new(&root);
        crate::paths::set_data_paths(dp.clone());
        let mv = |x| Step::new(15, Kind::Move { x, y: 20, rel: None, cam: false });
        let steps = vec![
            mv(10),
            Step::new(100, Kind::MouseDown { x: 10, y: 20, button: Button::Left, cam: false }),
            Step::new(80, Kind::MouseUp { x: 10, y: 20, button: Button::Left, cam: false }),
            mv(30),
            Step::new(50, Kind::KeyDown { vk: 0x41, scan: 30, ext: false }),
            Step::new(60, Kind::KeyUp { vk: 0x41, scan: 30, ext: false }),
        ];
        let mut lib = Library::new(dp.macros.clone(), dp.trash.clone());
        let mid = lib.add(Macro::new("Teste", steps, None)).expect("add");
        let mut cfg = Config::load(&dp.config, &root);
        cfg.set_slot(1, Some(mid.clone()));
        cfg.save_now();
        let (tx, rx) = std::sync::mpsc::channel();
        let out = Outbox::new(tx, Arc::new(|| {}));
        let sh = Shared {
            hooks: Arc::new(crate::hooks::InputHooks::new(out.clone())),
            ocr: Arc::new(crate::ddocr::Ocr::default()),
            profiles: Arc::new(crate::ddocr::Profiles::new(dp.profiles.clone())),
            pal: Pal::new(false, false),
            beep: false,
            hwnd: 0,
            pick_msgs: Vec::new(),
            alerts: Vec::new(),
            want_ddocr: false,
            live_vars: Arc::new(std::sync::Mutex::new(Vec::new())),
        };
        let mut app = App::new(sh, Config::load(&dp.config, &root), rx, out, Vec::new());
        assert_eq!(app.cur.as_deref(), Some(mid.as_str()));
        let n0 = app.cur_macro().expect("macro").steps.len();
        let i = app.cur_macro().expect("macro").steps.iter().position(|s| matches!(s.kind, Kind::MouseDown { .. })).expect("down");
        let original = app.cur_macro().expect("macro").steps[i].wait;

        // editing the wait directly in the table, saved to the file
        app.start_inline(i, Col::Wait);
        app.inline.as_mut().expect("inline").text = "5000".into();
        app.finish_inline(true, false);
        let on_disk: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(app.lib.path(&mid)).expect("file")).expect("json");
        assert_eq!(app.cur_macro().expect("macro").steps[i].wait, 5000);
        assert_eq!(on_disk["steps"][i]["wait"], 5000);

        // Tab confirms and opens the next row's wait
        app.start_inline(i, Col::Wait);
        app.inline.as_mut().expect("inline").text = "4000".into();
        app.finish_inline(true, true);
        assert_eq!(app.cur_macro().expect("macro").steps[i].wait, 4000);
        assert_eq!(app.inline.as_ref().map(|e| (e.i, e.col)), Some((i + 1, Col::Wait)));
        app.finish_inline(false, false); // Esc
        app.swap_history(true);
        app.swap_history(true);
        assert_eq!(app.cur_macro().expect("macro").steps[i].wait, original);

        // ↑ swaps the order
        let before = app.cur_macro().expect("macro").steps.clone();
        app.sel = BTreeSet::from([i]);
        app.move_steps(-1);
        let now = &app.cur_macro().expect("macro").steps;
        assert!(now[i - 1] == before[i] && now[i] == before[i - 1]);
        app.swap_history(true);

        // delete and undo
        app.sel = BTreeSet::from([i]);
        app.delete_steps();
        assert_eq!(app.cur_macro().expect("macro").steps.len(), n0 - 1);
        app.swap_history(true);
        assert_eq!(app.cur_macro().expect("macro").steps.len(), n0);

        // duplicate
        app.sel = BTreeSet::from([i]);
        app.duplicate_steps();
        assert_eq!(app.cur_macro().expect("macro").steps.len(), n0 + 1);
        app.swap_history(true);

        // fields: saved; an invalid value goes back to the one before
        app.f.repeat = "7".into();
        app.commit_fields();
        assert_eq!(app.cur_macro().expect("macro").repeat, 7);
        app.f.repeat = "abc".into();
        app.commit_fields();
        assert_eq!(app.f.repeat, "7");
        app.swap_history(true);

        // F key: F1 -> F2
        app.on_slot_combo(Some(2));
        assert_eq!(app.cfg.slot(2), Some(mid.as_str()));
        assert_eq!(app.slot_of(&mid), Some(2));
        let assigned = app.sh.hooks.lock().slots_assigned.clone();
        assert!(assigned.contains(&0x71) && !assigned.contains(&0x70));

        // hidden mouse moves
        app.cfg.show_moves = false;
        let m = app.cur_macro().expect("macro");
        assert!(tree_rows(&m.steps, false, false).iter().all(|&(k, _)| !matches!(m.steps[k].kind, Kind::Move { .. })));

        // a step inserted before the target: "Go to #2" now points to #3 (Python keeps the step itself)
        let mut st = vec![Step::new(0, Kind::Wait), Step::new(0, Kind::Wait), Step::new(0, Kind::Wait), Step::new(0, Kind::Goto { target: 2 })];
        fix_gotos(&mut st, &[None, Some(0), Some(1), Some(2)]);
        assert_eq!(st[3].kind, Kind::Goto { target: 3 });
        drop(app);
        let _ = std::fs::remove_dir_all(&root);
    }
}
