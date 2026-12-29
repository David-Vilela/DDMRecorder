//! The macro file format ("gravador-macros/1"): steps, conditions, blocks, and reading/writing them.
//!
//! A file is JSON with a header and one step per line. Reading is lenient the same way the Python
//! version was: numbers may come as text, unknown keys are dropped, a broken block structure is
//! repaired, and each bad value is reported with the step number and the field.

use serde_json::{Map, Value, json};

use crate::ddocr::{MAX_TEXT, Region};
use crate::hotkeys::{EXT_VKS, truthy};
use crate::i18n::{tr, trf};
use crate::imaging::{ICON_STEPS, Look, hex_rgb, rgb_hex};
use crate::text::{fold_text, to_number};

pub const FILE_FORMAT: &str = "gravador-macros/1";
pub const MAX_PIXELS: usize = 64;
pub const WHEN_EVERY_MIN: i64 = 100;
pub const WHEN_EVERY_DEFAULT: i64 = 100;
pub const WHEN_LIMIT_DEFAULT: i64 = 5000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Button {
    Left,
    Right,
    Middle,
    X1,
    X2,
}

impl Button {
    pub const ALL: [Button; 5] = [Button::Left, Button::Right, Button::Middle, Button::X1, Button::X2];

    pub fn key(self) -> &'static str {
        match self {
            Button::Left => "left",
            Button::Right => "right",
            Button::Middle => "middle",
            Button::X1 => "x1",
            Button::X2 => "x2",
        }
    }

    pub fn from_key(s: &str) -> Option<Button> {
        Button::ALL.into_iter().find(|b| b.key() == s)
    }

    pub fn label(self) -> String {
        tr(match self {
            Button::Left => "esquerdo",
            Button::Right => "direito",
            Button::Middle => "do meio",
            Button::X1 => "lateral 1",
            Button::X2 => "lateral 2",
        })
    }

    /// (press flag, release flag) for SendInput.
    pub fn send_flags(self) -> (u32, u32) {
        match self {
            Button::Left => (0x0002, 0x0004),
            Button::Right => (0x0008, 0x0010),
            Button::Middle => (0x0020, 0x0040),
            Button::X1 | Button::X2 => (0x0080, 0x0100),
        }
    }
}

/// How to combine the pixels of an image condition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CondOp {
    And,
    Or,
    Xor,
    Xand,
    Not,
}

impl CondOp {
    pub const ALL: [CondOp; 5] = [CondOp::And, CondOp::Or, CondOp::Xor, CondOp::Xand, CondOp::Not];

    pub fn key(self) -> &'static str {
        match self {
            CondOp::And => "and",
            CondOp::Or => "or",
            CondOp::Xor => "xor",
            CondOp::Xand => "xand",
            CondOp::Not => "not",
        }
    }

    pub fn from_key(s: &str) -> Option<CondOp> {
        CondOp::ALL.into_iter().find(|o| o.key() == s)
    }

    pub fn label(self) -> String {
        tr(match self {
            CondOp::And => "E (AND): todos os pixels batem",
            CondOp::Or => "OU (OR): pelo menos um bate",
            CondOp::Xor => "XOR: exatamente um bate",
            CondOp::Xand => "XAND: todos iguais (todos batem ou nenhum bate)",
            CondOp::Not => "NÃO (NOT): nenhum bate",
        })
    }

    pub fn short(self) -> String {
        tr(match self {
            CondOp::And => "E",
            CondOp::Or => "OU",
            CondOp::Xor => "XOR",
            CondOp::Xand => "XAND",
            CondOp::Not => "NÃO",
        })
    }

    fn holds(self, hits: usize, total: usize) -> bool {
        match self {
            CondOp::And => hits == total,
            CondOp::Or => hits > 0,
            CondOp::Xor => hits == 1,
            CondOp::Xand => hits == total || hits == 0,
            CondOp::Not => hits == 0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VarOp {
    Eq,
    Ne,
    Lt,
    Gt,
    Le,
    Ge,
    Contains,
}

impl VarOp {
    pub const ALL: [VarOp; 7] = [VarOp::Eq, VarOp::Ne, VarOp::Lt, VarOp::Gt, VarOp::Le, VarOp::Ge, VarOp::Contains];

    pub fn key(self) -> &'static str {
        match self {
            VarOp::Eq => "==",
            VarOp::Ne => "!=",
            VarOp::Lt => "<",
            VarOp::Gt => ">",
            VarOp::Le => "<=",
            VarOp::Ge => ">=",
            VarOp::Contains => "contains",
        }
    }

    pub fn from_key(s: &str) -> Option<VarOp> {
        VarOp::ALL.into_iter().find(|o| o.key() == s)
    }

    pub fn label(self) -> String {
        match self {
            VarOp::Eq => "=".into(),
            VarOp::Ne => "≠".into(),
            VarOp::Lt => "<".into(),
            VarOp::Gt => ">".into(),
            VarOp::Le => "≤".into(),
            VarOp::Ge => "≥".into(),
            VarOp::Contains => tr("contém"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pixel {
    pub x: i32,
    pub y: i32,
    /// "#RRGGBB"
    pub color: String,
}

/// A condition of a Se/Enquanto/Quando block (and of the programmed timer).
#[derive(Debug, Clone, PartialEq)]
pub enum Cond {
    /// Colour of pixels on the screen (the old format, without "kind").
    Image { op: CondOp, tol: i64, pixels: Vec<Pixel> },
    /// Text in a screen region, read by OCR.
    Text { region: Region, text: String, not: bool, profile: Option<String>, fuzzy: Option<u8> },
    /// A macro variable compared with a value.
    Var { name: String, op: VarOp, value: String },
}

impl Default for Cond {
    fn default() -> Self {
        Cond::Image { op: CondOp::And, tol: 8, pixels: Vec::new() }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CondKind {
    Image,
    Text,
    Var,
}

impl CondKind {
    pub const ALL: [CondKind; 3] = [CondKind::Image, CondKind::Text, CondKind::Var];

    pub fn label(self) -> String {
        tr(match self {
            CondKind::Image => "Imagem (cor de pixels)",
            CondKind::Text => "Texto na tela (OCR)",
            CondKind::Var => "Variável",
        })
    }
}

impl Cond {
    pub fn kind(&self) -> CondKind {
        match self {
            Cond::Image { .. } => CondKind::Image,
            Cond::Text { .. } => CondKind::Text,
            Cond::Var { .. } => CondKind::Var,
        }
    }

    pub fn empty_of(kind: CondKind) -> Cond {
        match kind {
            CondKind::Image => Cond::default(),
            CondKind::Text => Cond::Text { region: Region::default(), text: String::new(), not: false, profile: None, fuzzy: None },
            CondKind::Var => Cond::Var { name: String::new(), op: VarOp::Eq, value: String::new() },
        }
    }

    pub fn from_json(v: &Value) -> Result<Cond, String> {
        let empty = Map::new();
        let c = v.as_object().unwrap_or(&empty);
        let s = |k: &str| c.get(k).filter(|v| truthy(v)).map(py_str).unwrap_or_default();
        match c.get("kind").and_then(Value::as_str) {
            Some("text") => {
                let profile = normalize_profile_name(&s("profile"));
                let fuzzy = match c.get("fuzzy") {
                    Some(Value::Number(n)) => n.as_i64().filter(|f| (1..=3).contains(f)).map(|f| f as u8),
                    _ => None,
                };
                Ok(Cond::Text {
                    region: region_from_json(c.get("region"))?,
                    text: s("text").chars().take(MAX_TEXT).collect(),
                    not: c.get("not") == Some(&Value::Bool(true)),
                    profile: (!profile.is_empty()).then_some(profile),
                    fuzzy,
                })
            }
            Some("var") => Ok(Cond::Var {
                name: s("name").split_whitespace().collect::<Vec<_>>().join(" ").chars().take(40).collect(),
                op: c.get("op").and_then(Value::as_str).and_then(VarOp::from_key).unwrap_or(VarOp::Eq),
                value: s("value").chars().take(MAX_TEXT).collect(),
            }),
            _ => {
                let op = c.get("op").and_then(Value::as_str).and_then(CondOp::from_key).unwrap_or(CondOp::And);
                let tol = to_int(c.get("tol").unwrap_or(&json!(8)), &tr("tolerância"), Some(0), Some(255))?;
                let mut pixels = Vec::new();
                let list = c.get("pixels").filter(|v| truthy(v));
                for p in list.and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[]).iter().take(MAX_PIXELS) {
                    let Some(p) = p.as_object() else { return Err(tr("pixel inválido na condição")) };
                    let null = Value::Null;
                    pixels.push(Pixel {
                        x: to_int(p.get("x").unwrap_or(&null), "x", None, None)? as i32,
                        y: to_int(p.get("y").unwrap_or(&null), "y", None, None)? as i32,
                        color: rgb_hex(hex_rgb(&p.get("color").map(py_str).unwrap_or_default())?),
                    });
                }
                Ok(Cond::Image { op, tol, pixels })
            }
        }
    }

    pub fn to_json(&self) -> Value {
        match self {
            Cond::Image { op, tol, pixels } => json!({
                "op": op.key(), "tol": tol,
                "pixels": pixels.iter().map(|p| json!({"x": p.x, "y": p.y, "color": p.color})).collect::<Vec<_>>()
            }),
            Cond::Text { region, text, not, profile, fuzzy } => {
                let mut m = Map::new();
                m.insert("kind".into(), "text".into());
                m.insert("region".into(), region_to_json(region));
                m.insert("text".into(), text.clone().into());
                m.insert("not".into(), (*not).into());
                if let Some(p) = profile {
                    m.insert("profile".into(), p.clone().into());
                }
                if let Some(f) = fuzzy {
                    m.insert("fuzzy".into(), (*f).into());
                }
                Value::Object(m)
            }
            Cond::Var { name, op, value } => json!({"kind": "var", "name": name, "op": op.key(), "value": value}),
        }
    }

    /// The condition in words.
    pub fn summary(&self) -> String {
        match self {
            Cond::Text { region, text, not, profile, fuzzy } => {
                if text.is_empty() {
                    return tr("texto: nada para procurar (sempre falso)");
                }
                let key = if *not { "texto: NÃO tem \"{t}\" em {r}" } else { "texto: \"{t}\" em {r}" };
                let mut extra = Vec::new();
                if let Some(p) = profile {
                    extra.push(trf("perfil {p}", &[("p", p)]));
                }
                if fuzzy.is_some() {
                    extra.push(tr("aceita parecido"));
                }
                let base = trf(key, &[("t", text), ("r", &region_summary(region))]);
                if extra.is_empty() { base } else { format!("{base}  ({})", extra.join(", ")) }
            }
            Cond::Var { name, op, value } => {
                if name.is_empty() {
                    return tr("variável: sem nome (sempre falso)");
                }
                let v = if value.is_empty() { "\"\"" } else { value };
                trf("variável: {name} {op} {value}", &[("name", name), ("op", &op.label()), ("value", v)])
            }
            Cond::Image { op, tol, pixels } => {
                let s = match pixels.as_slice() {
                    [] => return tr("imagem: nenhum pixel (sempre falso)"),
                    [p] => {
                        let (x, y) = (p.x.to_string(), p.y.to_string());
                        let key = if *op == CondOp::Not { "imagem: NÃO ({x}, {y}) = {color}" } else { "imagem: ({x}, {y}) = {color}" };
                        trf(key, &[("x", &x), ("y", &y), ("color", &p.color)])
                    }
                    _ => trf("imagem: {n} pixels, {op}", &[("n", &pixels.len().to_string()), ("op", &op.short())]),
                };
                if *tol != 0 { s + &trf(", tol. {tol}", &[("tol", &tol.to_string())]) } else { s }
            }
        }
    }

    /// Ready to be checked (not one that is always false for lack of data).
    pub fn ready(&self) -> bool {
        match self {
            Cond::Image { pixels, .. } => !pixels.is_empty(),
            Cond::Text { region, text, .. } => region.chosen() && !text.trim().is_empty(),
            Cond::Var { name, .. } => !name.trim().is_empty(),
        }
    }
}

pub fn region_summary(r: &Region) -> String {
    if !r.chosen() {
        return tr("região não escolhida");
    }
    trf("({x}, {y}) {w}×{h}", &[("x", &r.x.to_string()), ("y", &r.y.to_string()), ("w", &r.w.to_string()), ("h", &r.h.to_string())])
}

/// Compares the variable's current value with the condition's. Numbers when the condition's value
/// is a number; else text (ignoring case and accents).
pub fn var_compare(cur: &str, op: VarOp, want: &str) -> bool {
    if op == VarOp::Contains {
        return fold_text(cur).contains(&fold_text(want));
    }
    let b = to_number(want, false);
    let a = if b.is_some() { to_number(cur, true) } else { None };
    if let (Some(a), Some(b)) = (a, b) {
        return match op {
            VarOp::Eq => a == b,
            VarOp::Ne => a != b,
            VarOp::Lt => a < b,
            VarOp::Gt => a > b,
            VarOp::Le => a <= b,
            VarOp::Ge => a >= b,
            VarOp::Contains => unreachable!(),
        };
    }
    match op {
        VarOp::Eq => fold_text(cur) == fold_text(want),
        VarOp::Ne => fold_text(cur) != fold_text(want),
        _ => false,
    }
}

/// What a condition check found, for the windows that show it.
#[derive(Debug, Clone, PartialEq)]
pub enum CondDetail {
    /// Image: matched? per pixel.
    Pixels(Vec<bool>),
    /// Text: what was read (None if the OCR failed).
    Read(Option<String>),
    /// Variable: its current value.
    Value(String),
}

/// What a condition check needs from the outside world.
pub trait Senses {
    fn colors(&self, points: &[(i32, i32)]) -> Vec<Option<(u8, u8, u8)>>;
    fn read_text(&self, region: &Region, profile: Option<&str>) -> Option<String>;
    fn var(&self, key: &str) -> String;
}

/// (result, detail). Image without pixels = false (an empty "While" doesn't repeat forever).
pub fn eval_cond(cond: &Cond, senses: &dyn Senses) -> (bool, CondDetail) {
    match cond {
        Cond::Text { region, text, not, profile, fuzzy } => {
            if fold_text(text).is_empty() || !region.chosen() {
                return (false, CondDetail::Read(None));
            }
            let got = senses.read_text(region, profile.as_deref());
            let found = got.as_deref().is_some_and(|g| crate::text::text_found(g, text, fuzzy.unwrap_or(0)));
            let res = if *not && got.is_some() { !found } else { found };
            (res, CondDetail::Read(got))
        }
        Cond::Var { name, op, value } => {
            let cur = senses.var(&var_key(name));
            (var_compare(&cur, *op, value), CondDetail::Value(cur))
        }
        Cond::Image { op, tol, pixels } => {
            if pixels.is_empty() {
                return (false, CondDetail::Pixels(Vec::new()));
            }
            let got = senses.colors(&pixels.iter().map(|p| (p.x, p.y)).collect::<Vec<_>>());
            let hits: Vec<bool> = pixels
                .iter()
                .zip(got)
                .map(|(p, g)| {
                    let want = hex_rgb(&p.color).unwrap_or((0, 0, 0));
                    g.is_some_and(|g| {
                        (i64::from(g.0) - i64::from(want.0)).abs() <= *tol
                            && (i64::from(g.1) - i64::from(want.1)).abs() <= *tol
                            && (i64::from(g.2) - i64::from(want.2)).abs() <= *tol
                    })
                })
                .collect();
            let n = hits.iter().filter(|&&h| h).count();
            (op.holds(n, hits.len()), CondDetail::Pixels(hits))
        }
    }
}

pub fn var_key(name: &str) -> String {
    name.trim().to_lowercase()
}

pub fn normalize_profile_name(name: &str) -> String {
    name.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(40).collect()
}

/// str(value) as Python prints it, for the few fields that accept any type.
fn py_str(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => "None".into(),
        Value::Bool(b) => if *b { "True".into() } else { "False".into() },
        other => other.to_string(),
    }
}

/// An integer field: accepts numbers and numeric text (rounded); rejects booleans and null.
pub fn to_int(v: &Value, field: &str, min: Option<i64>, max: Option<i64>) -> Result<i64, String> {
    let bad = || trf("'{field}' precisa ser um número inteiro", &[("field", field)]);
    let f = match v {
        Value::Null | Value::Bool(_) => return Err(trf("'{field}' inválido", &[("field", field)])),
        Value::Number(n) => n.as_f64().ok_or_else(bad)?,
        Value::String(s) => s.trim().parse::<f64>().map_err(|_| bad())?,
        _ => return Err(bad()),
    };
    if !f.is_finite() {
        return Err(bad());
    }
    let n = f.round_ties_even() as i64;
    if let Some(lo) = min.filter(|lo| n < *lo) {
        return Err(trf("'{field}' precisa ser no mínimo {minimum}", &[("field", field), ("minimum", &lo.to_string())]));
    }
    if let Some(hi) = max.filter(|hi| n > *hi) {
        return Err(trf("'{field}' precisa ser no máximo {maximum}", &[("field", field), ("maximum", &hi.to_string())]));
    }
    Ok(n)
}

fn get_int(m: &Map<String, Value>, k: &str, default: Value, field: &str, min: Option<i64>, max: Option<i64>) -> Result<i64, String> {
    to_int(m.get(k).unwrap_or(&default), field, min, max)
}

/// {"x","y","w","h"} (w/h 0 = region not chosen yet).
pub fn region_from_json(v: Option<&Value>) -> Result<Region, String> {
    let empty = Map::new();
    let r = v.and_then(Value::as_object).unwrap_or(&empty);
    Ok(Region {
        x: get_int(r, "x", json!(0), "x", None, None)? as i32,
        y: get_int(r, "y", json!(0), "y", None, None)? as i32,
        w: get_int(r, "w", json!(0), &tr("largura"), Some(0), Some(20000))? as i32,
        h: get_int(r, "h", json!(0), &tr("altura"), Some(0), Some(20000))? as i32,
    })
}

pub fn region_to_json(r: &Region) -> Value {
    json!({"x": r.x, "y": r.y, "w": r.w, "h": r.h})
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadMode {
    Text,
    Digits,
    Icons,
    Bar,
}

impl ReadMode {
    pub const ALL: [ReadMode; 4] = [ReadMode::Text, ReadMode::Digits, ReadMode::Icons, ReadMode::Bar];

    pub fn key(self) -> &'static str {
        match self {
            ReadMode::Text => "text",
            ReadMode::Digits => "digits",
            ReadMode::Icons => "icons",
            ReadMode::Bar => "bar",
        }
    }

    pub fn label(self) -> String {
        tr(match self {
            ReadMode::Text => "Texto (OCR)",
            ReadMode::Digits => "Só números (OCR)",
            ReadMode::Icons => "Ícones, ex.: corações (cheios/total)",
            ReadMode::Bar => "Barra, ex.: vida (porcentagem)",
        })
    }

    pub fn is_ocr(self) -> bool {
        matches!(self, ReadMode::Text | ReadMode::Digits)
    }
}

pub fn look_from_json(v: Option<&Value>, icons: bool) -> Result<Look, String> {
    let empty = Map::new();
    let l = v.and_then(Value::as_object).unwrap_or(&empty);
    let col = |k: &str| -> Result<Option<String>, String> {
        match l.get(k).filter(|v| truthy(v)) {
            Some(v) => Ok(Some(rgb_hex(hex_rgb(&py_str(v))?))),
            None => Ok(None),
        }
    };
    let step = l.get("step").and_then(Value::as_f64).unwrap_or(0.5);
    Ok(Look {
        full: col("full")?,
        empty: if icons { col("empty")? } else { None },
        tol: get_int(l, "tol", json!(40), &tr("tolerância"), Some(0), Some(255))? as i32,
        step: if icons && ICON_STEPS.contains(&step) { step } else { 0.5 },
        reference: get_int(l, "ref", json!(0), "ref", Some(0), Some(10_000_000))?,
    })
}

pub fn look_to_json(l: &Look, icons: bool) -> Value {
    let mut m = Map::new();
    m.insert("full".into(), l.full.clone().map_or(Value::Null, Value::from));
    m.insert("tol".into(), l.tol.into());
    m.insert("ref".into(), l.reference.into());
    if icons {
        m.insert("empty".into(), l.empty.clone().map_or(Value::Null, Value::from));
        m.insert("step".into(), l.step.into());
    }
    Value::Object(m)
}

/// "Variable: read from the screen".
#[derive(Debug, Clone, PartialEq)]
pub struct ReadVar {
    pub name: String,
    pub region: Region,
    pub mode: ReadMode,
    pub profile: Option<String>,
    pub pick: Option<String>,
    pub roman: bool,
    pub look: Option<Look>,
}

/// Name and fold state of a block.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Block {
    pub name: String,
    pub collapsed: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Kind {
    Move { x: i32, y: i32, rel: Option<(i32, i32)>, cam: bool },
    MouseDown { x: i32, y: i32, button: Button, cam: bool },
    MouseUp { x: i32, y: i32, button: Button, cam: bool },
    Wheel { x: i32, y: i32, delta: i32, horizontal: bool, cam: bool },
    KeyDown { vk: u16, scan: u16, ext: bool },
    KeyUp { vk: u16, scan: u16, ext: bool },
    Wait,
    /// Only organizes.
    Group(Block),
    /// Enters when the condition is true, else skips the block.
    If(Block, Cond),
    /// Repeats the block while the condition is true.
    While(Block, Cond),
    /// Repeats the block `count` times (0 = without stopping).
    For(Block, i64),
    /// Checks the condition every `every` ms for up to `limit` ms; enters as soon as it is true.
    When { block: Block, cond: Cond, every: i64, limit: i64 },
    End,
    Goto { target: i64 },
    /// Optional marker straight inside an If or When.
    Else,
    SetVar { name: String, value: String },
    AddVar { name: String, amount: f64 },
    ReadVar(ReadVar),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Step {
    pub wait: i64,
    pub kind: Kind,
}

pub const STEP_TYPES: [&str; 18] = [
    "move", "mouse_down", "mouse_up", "wheel", "key_down", "key_up", "wait", "group", "if", "while", "for", "when",
    "end", "goto", "else", "set_var", "add_var", "read_var",
];

impl Kind {
    pub fn type_key(&self) -> &'static str {
        match self {
            Kind::Move { .. } => "move",
            Kind::MouseDown { .. } => "mouse_down",
            Kind::MouseUp { .. } => "mouse_up",
            Kind::Wheel { .. } => "wheel",
            Kind::KeyDown { .. } => "key_down",
            Kind::KeyUp { .. } => "key_up",
            Kind::Wait => "wait",
            Kind::Group(_) => "group",
            Kind::If(..) => "if",
            Kind::While(..) => "while",
            Kind::For(..) => "for",
            Kind::When { .. } => "when",
            Kind::End => "end",
            Kind::Goto { .. } => "goto",
            Kind::Else => "else",
            Kind::SetVar { .. } => "set_var",
            Kind::AddVar { .. } => "add_var",
            Kind::ReadVar(_) => "read_var",
        }
    }

    pub fn is_block_start(&self) -> bool {
        matches!(self, Kind::Group(_) | Kind::If(..) | Kind::While(..) | Kind::For(..) | Kind::When { .. })
    }

    pub fn is_mouse(&self) -> bool {
        matches!(self, Kind::Move { .. } | Kind::MouseDown { .. } | Kind::MouseUp { .. } | Kind::Wheel { .. })
    }

    pub fn is_key(&self) -> bool {
        matches!(self, Kind::KeyDown { .. } | Kind::KeyUp { .. })
    }

    pub fn is_var(&self) -> bool {
        matches!(self, Kind::SetVar { .. } | Kind::AddVar { .. } | Kind::ReadVar(_))
    }

    /// If and When can have an Else.
    pub fn takes_else(&self) -> bool {
        matches!(self, Kind::If(..) | Kind::When { .. })
    }

    pub fn block(&self) -> Option<&Block> {
        match self {
            Kind::Group(b) | Kind::If(b, _) | Kind::While(b, _) | Kind::For(b, _) | Kind::When { block: b, .. } => Some(b),
            _ => None,
        }
    }

    pub fn block_mut(&mut self) -> Option<&mut Block> {
        match self {
            Kind::Group(b) | Kind::If(b, _) | Kind::While(b, _) | Kind::For(b, _) | Kind::When { block: b, .. } => Some(b),
            _ => None,
        }
    }

    pub fn cond(&self) -> Option<&Cond> {
        match self {
            Kind::If(_, c) | Kind::While(_, c) | Kind::When { cond: c, .. } => Some(c),
            _ => None,
        }
    }

    pub fn cond_mut(&mut self) -> Option<&mut Cond> {
        match self {
            Kind::If(_, c) | Kind::While(_, c) | Kind::When { cond: c, .. } => Some(c),
            _ => None,
        }
    }

    pub fn xy(&self) -> Option<(i32, i32)> {
        match self {
            Kind::Move { x, y, .. } | Kind::MouseDown { x, y, .. } | Kind::MouseUp { x, y, .. } | Kind::Wheel { x, y, .. } => {
                Some((*x, *y))
            }
            _ => None,
        }
    }

    pub fn cam(&self) -> bool {
        matches!(self, Kind::Move { cam: true, .. } | Kind::MouseDown { cam: true, .. } | Kind::MouseUp { cam: true, .. } | Kind::Wheel { cam: true, .. })
    }

    /// Name of the variable of a variable step.
    pub fn var_name(&self) -> Option<&str> {
        match self {
            Kind::SetVar { name, .. } | Kind::AddVar { name, .. } => Some(name),
            Kind::ReadVar(r) => Some(&r.name),
            _ => None,
        }
    }

    /// Block names in the interface.
    pub fn block_label(&self) -> Option<String> {
        Some(tr(match self {
            Kind::Group(_) => "Grupo",
            Kind::If(..) => "Se",
            Kind::While(..) => "Enquanto",
            Kind::For(..) => "Repetir",
            Kind::When { .. } => "Quando",
            _ => return None,
        }))
    }
}

fn normalize_var_name(v: Option<&Value>) -> Result<String, String> {
    let s = v.filter(|v| truthy(v)).map(py_str).unwrap_or_default();
    let n: String = s.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(40).collect();
    if n.is_empty() { Err(tr("Dê um nome à variável.")) } else { Ok(n) }
}

impl Step {
    pub fn new(wait: i64, kind: Kind) -> Step {
        Step { wait, kind }
    }

    pub fn from_json(v: &Value) -> Result<Step, String> {
        let Some(st) = v.as_object() else { return Err(tr("passo não é um objeto")) };
        let t = st.get("type").and_then(Value::as_str).filter(|t| STEP_TYPES.contains(t));
        let Some(t) = t else {
            let shown = st.get("type").map(|v| match v {
                Value::String(s) => s.clone(),
                other => py_str(other),
            });
            return Err(trf("tipo de passo desconhecido: {t!r}", &[("t", &shown.unwrap_or_else(|| "None".into()))]));
        };
        let null = Value::Null;
        let int = |k: &str, field: &str, min: Option<i64>, max: Option<i64>| to_int(st.get(k).unwrap_or(&null), field, min, max);
        let wait = get_int(st, "wait", json!(0), "wait", Some(0), None)?;
        let cam = st.get("cam").is_some_and(truthy);
        let xy = || -> Result<(i32, i32), String> { Ok((int("x", "x", None, None)? as i32, int("y", "y", None, None)? as i32)) };
        let button = || -> Result<Button, String> {
            match st.get("button") {
                None => Ok(Button::Left),
                Some(v) => v.as_str().and_then(Button::from_key).ok_or_else(|| {
                    trf("botão desconhecido: {b!r}", &[("b", &v.as_str().map(String::from).unwrap_or_else(|| py_str(v)))])
                }),
            }
        };
        let block = || Block {
            name: st.get("name").filter(|v| truthy(v)).map(py_str).unwrap_or_default().trim().chars().take(80).collect(),
            collapsed: st.get("collapsed").is_some_and(truthy),
        };
        let cond = || Cond::from_json(st.get("cond").unwrap_or(&null));
        let key = || -> Result<(u16, u16, bool), String> {
            let vk = int("vk", "vk", Some(1), Some(254))? as u16;
            let scan = match st.get("scan") {
                Some(v) if !v.is_null() => to_int(v, "scan", Some(0), Some(0xFFFF))? as u16,
                _ => crate::win::map_vk_to_scan(vk),
            };
            let ext = st.get("ext").map_or(EXT_VKS.contains(&vk), truthy);
            Ok((vk, scan, ext))
        };
        let kind = match t {
            "move" => {
                let (x, y) = xy()?;
                let has = |k: &str| st.get(k).is_some_and(|v| !v.is_null());
                let rel = if has("dx") || has("dy") {
                    Some((get_int(st, "dx", json!(0), "dx", None, None)? as i32, get_int(st, "dy", json!(0), "dy", None, None)? as i32))
                } else {
                    None
                };
                Kind::Move { x, y, rel, cam }
            }
            "mouse_down" | "mouse_up" => {
                let (x, y) = xy()?;
                let button = button()?;
                if t == "mouse_down" { Kind::MouseDown { x, y, button, cam } } else { Kind::MouseUp { x, y, button, cam } }
            }
            "wheel" => {
                let (x, y) = xy()?;
                Kind::Wheel {
                    x,
                    y,
                    delta: get_int(st, "delta", json!(120), "delta", Some(-32768), Some(32767))? as i32,
                    horizontal: st.get("horizontal").is_some_and(truthy),
                    cam,
                }
            }
            "key_down" | "key_up" => {
                let (vk, scan, ext) = key()?;
                if t == "key_down" { Kind::KeyDown { vk, scan, ext } } else { Kind::KeyUp { vk, scan, ext } }
            }
            "wait" => Kind::Wait,
            "group" => Kind::Group(block()),
            "if" => Kind::If(block(), cond()?),
            "while" => Kind::While(block(), cond()?),
            "for" => Kind::For(block(), get_int(st, "count", json!(2), &tr("vezes"), Some(0), None)?),
            "when" => {
                let b = block();
                let c = cond()?;
                // an old macro under the minimum goes up to the minimum (no error on opening)
                let every = get_int(st, "every", json!(WHEN_EVERY_DEFAULT), &tr("checar a cada (ms)"), Some(1), Some(3_600_000))?
                    .max(WHEN_EVERY_MIN);
                let limit = get_int(st, "limit", json!(WHEN_LIMIT_DEFAULT), &tr("tempo máximo (ms)"), Some(0), Some(86_400_000))?;
                Kind::When { block: b, cond: c, every, limit }
            }
            "end" => Kind::End,
            "goto" => Kind::Goto { target: get_int(st, "target", json!(1), &tr("passo de destino"), Some(1), None)? },
            "else" => Kind::Else,
            "set_var" => {
                let name = normalize_var_name(st.get("name"))?;
                let value = st.get("value").filter(|v| !v.is_null()).map(py_str).unwrap_or_default();
                Kind::SetVar { name, value: value.chars().take(MAX_TEXT).collect() }
            }
            "add_var" => {
                let name = normalize_var_name(st.get("name"))?;
                let amount = st.get("amount").unwrap_or(&json!(1)).clone();
                let n = match &amount {
                    Value::Number(n) => n.as_f64(),
                    Value::Null => None,
                    other => to_number(&py_str(other), false),
                };
                let Some(n) = n else { return Err(trf("'{field}' precisa ser um número", &[("field", &tr("somar"))])) };
                Kind::AddVar { name, amount: n }
            }
            _ => {
                let name = normalize_var_name(st.get("name"))?;
                let region = region_from_json(st.get("region"))?;
                let mode = st.get("mode").and_then(Value::as_str).and_then(|m| ReadMode::ALL.into_iter().find(|r| r.key() == m)).unwrap_or(ReadMode::Text);
                let s = |k: &str| st.get(k).filter(|v| truthy(v)).map(py_str).unwrap_or_default();
                let (mut profile, mut pick, mut roman, mut look) = (None, None, false, None);
                if mode.is_ocr() {
                    let p = normalize_profile_name(&s("profile"));
                    profile = (!p.is_empty()).then_some(p);
                    let pk: String = s("pick").split_whitespace().collect::<Vec<_>>().join(" ").chars().take(80).collect();
                    pick = (!pk.is_empty()).then_some(pk);
                    roman = st.get("roman").is_some_and(truthy);
                } else {
                    look = Some(look_from_json(st.get("look"), mode == ReadMode::Icons)?);
                }
                Kind::ReadVar(ReadVar { name, region, mode, profile, pick, roman, look })
            }
        };
        Ok(Step { wait, kind })
    }

    /// The step as JSON, keys in the file's order.
    pub fn to_json(&self) -> Value {
        let mut m = Map::new();
        m.insert("wait".into(), self.wait.into());
        m.insert("type".into(), self.kind.type_key().into());
        let mut put = |k: &str, v: Value| {
            m.insert(k.into(), v);
        };
        match &self.kind {
            Kind::Move { x, y, rel, cam } => {
                put("x", (*x).into());
                put("y", (*y).into());
                if let Some((dx, dy)) = rel {
                    put("dx", (*dx).into());
                    put("dy", (*dy).into());
                }
                if *cam {
                    put("cam", true.into());
                }
            }
            Kind::MouseDown { x, y, button, cam } | Kind::MouseUp { x, y, button, cam } => {
                put("x", (*x).into());
                put("y", (*y).into());
                if *cam {
                    put("cam", true.into());
                }
                put("button", button.key().into());
            }
            Kind::Wheel { x, y, delta, horizontal, cam } => {
                put("x", (*x).into());
                put("y", (*y).into());
                if *cam {
                    put("cam", true.into());
                }
                put("delta", (*delta).into());
                put("horizontal", (*horizontal).into());
            }
            Kind::KeyDown { vk, scan, ext } | Kind::KeyUp { vk, scan, ext } => {
                put("vk", (*vk).into());
                put("scan", (*scan).into());
                put("ext", (*ext).into());
            }
            Kind::Wait | Kind::End | Kind::Else => {}
            Kind::Group(b) | Kind::If(b, _) | Kind::While(b, _) | Kind::For(b, _) | Kind::When { block: b, .. } => {
                put("name", b.name.clone().into());
                if b.collapsed {
                    put("collapsed", true.into());
                }
                if let Some(c) = self.kind.cond() {
                    put("cond", c.to_json());
                }
                match &self.kind {
                    Kind::For(_, count) => put("count", (*count).into()),
                    Kind::When { every, limit, .. } => {
                        put("every", (*every).into());
                        put("limit", (*limit).into());
                    }
                    _ => {}
                }
            }
            Kind::Goto { target } => put("target", (*target).into()),
            Kind::SetVar { name, value } => {
                put("name", name.clone().into());
                put("value", value.clone().into());
            }
            Kind::AddVar { name, amount } => {
                put("name", name.clone().into());
                put("amount", number_value(*amount));
            }
            Kind::ReadVar(r) => {
                put("name", r.name.clone().into());
                put("region", region_to_json(&r.region));
                put("mode", r.mode.key().into());
                if let Some(p) = &r.profile {
                    put("profile", p.clone().into());
                }
                if let Some(p) = &r.pick {
                    put("pick", p.clone().into());
                }
                if r.roman {
                    put("roman", true.into());
                }
                if let Some(l) = &r.look {
                    put("look", look_to_json(l, r.mode == ReadMode::Icons));
                }
            }
        }
        Value::Object(m)
    }
}

/// An integer stays an integer in the file (2, not 2.0).
pub fn number_value(v: f64) -> Value {
    if v.fract() == 0.0 && v.abs() < 9e15 { Value::from(v as i64) } else { Value::from(v) }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseMode {
    /// Screen position, but relative movement in stretches recorded with the cursor hidden (3D camera).
    Auto,
    Abs,
    Rel,
}

impl MouseMode {
    pub const ALL: [MouseMode; 3] = [MouseMode::Auto, MouseMode::Abs, MouseMode::Rel];

    pub fn key(self) -> &'static str {
        match self {
            MouseMode::Auto => "auto",
            MouseMode::Abs => "abs",
            MouseMode::Rel => "rel",
        }
    }

    pub fn label(self) -> String {
        tr(match self {
            MouseMode::Auto => "Automático",
            MouseMode::Abs => "Posição na tela",
            MouseMode::Rel => "Relativo (câmera 3D)",
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Macro {
    pub name: String,
    pub created: String,
    pub repeat: i64,
    pub repeat_wait_ms: i64,
    pub start_wait_ms: i64,
    pub mouse_mode: MouseMode,
    /// Two beeps when it ends (default: no).
    pub done_sound: bool,
    pub screen: Option<Map<String, Value>>,
    pub steps: Vec<Step>,
}

pub fn now_iso() -> String {
    chrono::Local::now().format("%Y-%m-%dT%H:%M:%S").to_string()
}

impl Macro {
    pub fn new(name: &str, steps: Vec<Step>, screen: Option<Map<String, Value>>) -> Macro {
        Macro {
            name: name.into(),
            created: now_iso(),
            repeat: 1,
            repeat_wait_ms: 0,
            start_wait_ms: 0,
            mouse_mode: MouseMode::Auto,
            done_sound: false,
            screen,
            steps,
        }
    }

    pub fn from_json(d: &Value) -> Result<Macro, String> {
        let Some(d) = d.as_object() else { return Err(tr("o arquivo não contém uma macro")) };
        let Some(steps) = d.get("steps").and_then(Value::as_array) else { return Err(tr("a macro não tem a lista 'steps'")) };
        let unnamed = tr("Macro sem nome");
        let name = d.get("name").filter(|v| truthy(v)).map(py_str).unwrap_or_else(|| unnamed.clone());
        let name = if name.trim().is_empty() { unnamed } else { name.trim().to_string() };
        let created = d.get("created").filter(|v| truthy(v)).map(py_str).unwrap_or_else(now_iso);
        let screen = d.get("screen").and_then(Value::as_object).and_then(|s| {
            let mut out = Map::new();
            for (k, v) in s {
                if ["x", "y", "w", "h", "dpi"].contains(&k.as_str()) {
                    let n = match v {
                        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f.trunc() as i64)),
                        Value::Bool(b) => Some(i64::from(*b)),
                        Value::String(s) => s.trim().parse().ok(),
                        _ => None,
                    }?;
                    out.insert(k.clone(), n.into());
                }
            }
            Some(out)
        });
        let mut norm = Vec::with_capacity(steps.len());
        for (i, st) in steps.iter().enumerate() {
            norm.push(Step::from_json(st).map_err(|e| trf("passo {i}: {e}", &[("i", &(i + 1).to_string()), ("e", &e)]))?);
        }
        repair_blocks(&mut norm);
        Ok(Macro {
            name,
            created,
            repeat: get_int(d, "repeat", json!(1), "repeat", Some(0), None)?,
            repeat_wait_ms: get_int(d, "repeat_wait_ms", json!(0), "repeat_wait_ms", Some(0), None)?,
            start_wait_ms: get_int(d, "start_wait_ms", json!(0), "start_wait_ms", Some(0), None)?,
            mouse_mode: d
                .get("mouse_mode")
                .and_then(Value::as_str)
                .and_then(|m| MouseMode::ALL.into_iter().find(|x| x.key() == m))
                .unwrap_or(MouseMode::Auto),
            done_sound: d.get("done_sound") == Some(&Value::Bool(true)),
            screen,
            steps: norm,
        })
    }

    /// Readable JSON: indented header and one step per line. `id` goes after "format" when given.
    pub fn dump(&self, id: Option<&str>) -> String {
        let mut head: Vec<(&str, Value)> = vec![("format", FILE_FORMAT.into())];
        if let Some(id) = id {
            head.push(("id", id.into()));
        }
        head.extend([
            ("name", self.name.clone().into()),
            ("created", self.created.clone().into()),
            ("repeat", self.repeat.into()),
            ("repeat_wait_ms", self.repeat_wait_ms.into()),
            ("start_wait_ms", self.start_wait_ms.into()),
            ("mouse_mode", self.mouse_mode.key().into()),
            ("done_sound", self.done_sound.into()),
        ]);
        if let Some(s) = &self.screen {
            head.push(("screen", Value::Object(s.clone())));
        }
        let mut out = String::from("{\n");
        for (k, v) in head {
            out.push_str(&format!("  {}: {},\n", Value::from(k), py_json(&v)));
        }
        out.push_str("  \"steps\": [\n");
        let steps: Vec<String> = self.steps.iter().map(|s| format!("    {}", py_json(&s.to_json()))).collect();
        out.push_str(&steps.join(",\n"));
        out.push_str("\n  ]\n}\n");
        out
    }

    pub fn duration_ms(&self) -> i64 {
        self.steps.iter().map(|s| s.wait).sum()
    }
}

/// JSON on one line with ", " and ": " separators, like Python's json.dumps.
pub fn py_json(v: &Value) -> String {
    match v {
        Value::Array(a) => format!("[{}]", a.iter().map(py_json).collect::<Vec<_>>().join(", ")),
        Value::Object(o) => {
            format!("{{{}}}", o.iter().map(|(k, v)| format!("{}: {}", Value::from(k.as_str()), py_json(v))).collect::<Vec<_>>().join(", "))
        }
        Value::Number(n) if n.is_f64() => {
            let f = n.as_f64().unwrap_or(0.0);
            if f.fract() == 0.0 && f.abs() < 1e16 { format!("{f:.1}") } else { n.to_string() }
        }
        other => other.to_string(),
    }
}

/// Variable names used in the macro (variable steps and conditions), in order of appearance.
pub fn macro_var_names(steps: &[Step]) -> Vec<String> {
    let mut seen: Vec<(String, String)> = Vec::new();
    for st in steps {
        let name = match (&st.kind.var_name(), st.kind.cond()) {
            (Some(n), _) => Some((*n).to_string()),
            (None, Some(Cond::Var { name, .. })) => Some(name.clone()),
            _ => None,
        };
        if let Some(n) = name.filter(|n| !n.is_empty())
            && !seen.iter().any(|(k, _)| *k == var_key(&n)) {
                seen.push((var_key(&n), n));
            }
    }
    seen.into_iter().map(|(_, n)| n).collect()
}

pub fn uses_ocr(steps: &[Step]) -> bool {
    steps.iter().any(|st| match &st.kind {
        Kind::ReadVar(r) => r.mode.is_ocr(),
        k => matches!(k.cond(), Some(Cond::Text { .. })),
    })
}

/// Pairs {start: end, end: start} and the steps without a pair (broken blocks, or an Else outside an
/// If, or a second Else in the same If).
pub fn block_pairs(steps: &[Step]) -> (Vec<Option<usize>>, Vec<usize>) {
    let mut stack: Vec<usize> = Vec::new();
    let mut pairs = vec![None; steps.len()];
    let mut bad = Vec::new();
    let mut with_else = std::collections::HashSet::new();
    for (i, s) in steps.iter().enumerate() {
        match &s.kind {
            k if k.is_block_start() => stack.push(i),
            Kind::End => match stack.pop() {
                Some(j) => {
                    pairs[j] = Some(i);
                    pairs[i] = Some(j);
                }
                None => bad.push(i),
            },
            Kind::Else => match stack.last() {
                Some(&top) if steps[top].kind.takes_else() && with_else.insert(top) => {}
                _ => bad.push(i),
            },
            _ => {}
        }
    }
    bad.extend(stack);
    bad.sort_unstable();
    (pairs, bad)
}

/// {If/When index: its Else index} (only the valid ones).
pub fn else_map(steps: &[Step]) -> std::collections::HashMap<usize, usize> {
    let mut stack: Vec<usize> = Vec::new();
    let mut out = std::collections::HashMap::new();
    for (i, s) in steps.iter().enumerate() {
        match &s.kind {
            k if k.is_block_start() => stack.push(i),
            Kind::End => {
                stack.pop();
            }
            Kind::Else => {
                if let Some(&top) = stack.last()
                    && steps[top].kind.takes_else() && !out.contains_key(&top) {
                        out.insert(top, i);
                    }
            }
            _ => {}
        }
    }
    out
}

/// The innermost block open at position idx (where a new step would go); None = outside.
pub fn open_block_at(steps: &[Step], idx: usize) -> Option<usize> {
    let mut stack = Vec::new();
    for (i, s) in steps.iter().take(idx).enumerate() {
        if s.kind.is_block_start() {
            stack.push(i);
        } else if s.kind == Kind::End {
            stack.pop();
        }
    }
    stack.last().copied()
}

/// Fixes broken blocks in place: an end without start goes; a start without end gets an end at the
/// end. Returns how many were broken.
pub fn repair_blocks(steps: &mut Vec<Step>) -> usize {
    let (_, bad) = block_pairs(steps);
    if bad.is_empty() {
        return 0;
    }
    let starts = bad.iter().filter(|&&i| steps[i].kind.is_block_start()).count();
    for &i in bad.iter().rev() {
        if matches!(steps[i].kind, Kind::End | Kind::Else) {
            steps.remove(i);
        }
    }
    for _ in 0..starts {
        steps.push(Step::new(0, Kind::End));
    }
    bad.len()
}

/// For copying: drops block starts/ends that lost their pair.
pub fn strip_orphans(steps: &[Step]) -> Vec<Step> {
    let (_, bad) = block_pairs(steps);
    steps.iter().enumerate().filter(|(i, _)| !bad.contains(i)).map(|(_, s)| s.clone()).collect()
}

pub fn fmt_s(ms: i64) -> String {
    let t = format!("{:.3}", ms as f64 / 1000.0);
    if crate::i18n::lang() == crate::i18n::Lang::Pt { t.replace('.', ",") } else { t }
}

pub fn fmt_dur(ms: i64) -> String {
    if ms < 60000 {
        let t = format!("{:.1} s", ms as f64 / 1000.0);
        return if crate::i18n::lang() == crate::i18n::Lang::Pt { t.replace('.', ",") } else { t };
    }
    let (mins, rest) = (ms / 60000, ms % 60000);
    format!("{mins} min {:.0} s", rest as f64 / 1000.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn steps(v: Value) -> Vec<Step> {
        v.as_array().unwrap().iter().map(|s| Step::from_json(s).unwrap()).collect()
    }

    #[test]
    fn normalize_step_defaults_and_errors() {
        let s = Step::from_json(&json!({"type": "key_down", "vk": 65, "scan": 30})).unwrap();
        assert_eq!(s, Step::new(0, Kind::KeyDown { vk: 65, scan: 30, ext: false }));
        let s = Step::from_json(&json!({"type": "key_down", "vk": "0x25"}));
        assert!(s.is_err());
        let s = Step::from_json(&json!({"type": "key_up", "vk": 37, "scan": 75})).unwrap();
        assert_eq!(s.kind, Kind::KeyUp { vk: 37, scan: 75, ext: true }); // arrows are extended
        assert!(Step::from_json(&json!({"type": "fly"})).unwrap_err().contains("'fly'"));
        assert!(Step::from_json(&json!({"type": "move", "x": true, "y": 1})).is_err());
        assert_eq!(Step::from_json(&json!({"type": "move", "x": "10.6", "y": 2, "wait": 3})).unwrap(),
                   Step::new(3, Kind::Move { x: 11, y: 2, rel: None, cam: false }));
        let w = Step::from_json(&json!({"type": "when", "every": 20})).unwrap();
        assert!(matches!(w.kind, Kind::When { every: 100, limit: 5000, .. }));
        assert!(Step::from_json(&json!({"type": "set_var", "name": "  "})).is_err());
        let a = Step::from_json(&json!({"type": "add_var", "name": "n", "amount": "2,5"})).unwrap();
        assert_eq!(a.kind, Kind::AddVar { name: "n".into(), amount: 2.5 });
    }

    #[test]
    fn step_json_round_trip_keeps_key_order() {
        let src = json!([
            {"wait": 5, "type": "move", "x": 1, "y": 2, "dx": 3, "dy": -4, "cam": true},
            {"wait": 0, "type": "mouse_down", "x": 1, "y": 2, "button": "right"},
            {"wait": 0, "type": "wheel", "x": 1, "y": 2, "delta": -120, "horizontal": false},
            {"wait": 0, "type": "if", "name": "x", "collapsed": true,
             "cond": {"kind": "text", "region": {"x": 1, "y": 2, "w": 3, "h": 4}, "text": "ok", "not": false, "fuzzy": 2}},
            {"wait": 0, "type": "else"},
            {"wait": 0, "type": "end"},
            {"wait": 0, "type": "read_var", "name": "hp", "region": {"x": 0, "y": 0, "w": 9, "h": 9}, "mode": "icons",
             "look": {"full": "#ff0000", "tol": 40, "ref": 0, "empty": null, "step": 0.25}},
            {"wait": 0, "type": "add_var", "name": "n", "amount": 2}
        ]);
        for (s, want) in steps(src.clone()).iter().zip(src.as_array().unwrap()) {
            let mut want = want.clone();
            if let Some(l) = want.pointer_mut("/look/full") {
                *l = json!("#FF0000");
            }
            assert_eq!(py_json(&s.to_json()), py_json(&want));
        }
    }

    #[test]
    fn macro_dump_and_load() {
        let m = Macro::from_json(&json!({"name": " Test ", "created": "2026-01-01T00:00:00",
            "screen": {"x": 0, "y": 0, "w": 1920, "h": 1080, "dpi": 96, "junk": 1},
            "steps": [{"type": "wait", "wait": 100}, {"type": "group"}]})).unwrap();
        assert_eq!(m.name, "Test");
        assert_eq!(m.steps.len(), 3); // the open group got its end
        let text = m.dump(Some("macro_1"));
        assert!(text.starts_with("{\n  \"format\": \"gravador-macros/1\",\n  \"id\": \"macro_1\",\n  \"name\": \"Test\","));
        assert!(text.contains("\n    {\"wait\": 100, \"type\": \"wait\"},\n"));
        let back = Macro::from_json(&serde_json::from_str(&text).unwrap()).unwrap();
        assert_eq!(back, m);
        assert!(Macro::from_json(&json!({"steps": [{"type": "x"}]})).unwrap_err().starts_with("passo 1:"));
    }

    #[test]
    fn blocks_pairs_and_repair() {
        let mut s = steps(json!([
            {"type": "end"}, {"type": "if"}, {"type": "else"}, {"type": "else"}, {"type": "while"}, {"type": "end"}
        ]));
        let (pairs, bad) = block_pairs(&s);
        assert_eq!(bad, vec![0, 1, 3]);
        assert_eq!(pairs[4], Some(5));
        assert_eq!(else_map(&s), [(1, 2)].into());
        assert_eq!(open_block_at(&s, 5), Some(4));
        assert_eq!(repair_blocks(&mut s), 3);
        let types: Vec<&str> = s.iter().map(|x| x.kind.type_key()).collect();
        assert_eq!(types, ["if", "else", "while", "end", "end"]);
    }

    struct Fake;
    impl Senses for Fake {
        fn colors(&self, p: &[(i32, i32)]) -> Vec<Option<(u8, u8, u8)>> {
            p.iter().map(|&(x, _)| if x == 0 { Some((255, 0, 0)) } else { None }).collect()
        }
        fn read_text(&self, _: &Region, _: Option<&str>) -> Option<String> {
            Some("GAME OVER".into())
        }
        fn var(&self, key: &str) -> String {
            if key == "hp" { "HP 30/100".into() } else { String::new() }
        }
    }

    #[test]
    fn eval_conditions() {
        let px = |x| Pixel { x, y: 0, color: "#FA0000".into() };
        let c = Cond::Image { op: CondOp::And, tol: 8, pixels: vec![px(0)] };
        assert_eq!(eval_cond(&c, &Fake), (true, CondDetail::Pixels(vec![true])));
        let c = Cond::Image { op: CondOp::Xor, tol: 8, pixels: vec![px(0), px(1)] };
        assert!(eval_cond(&c, &Fake).0);
        assert!(!eval_cond(&Cond::default(), &Fake).0);
        let r = Region { x: 0, y: 0, w: 5, h: 5 };
        let t = Cond::Text { region: r, text: "game over".into(), not: true, profile: None, fuzzy: None };
        assert!(!eval_cond(&t, &Fake).0);
        let v = Cond::Var { name: "HP".into(), op: VarOp::Lt, value: "50".into() };
        assert!(eval_cond(&v, &Fake).0);
        assert!(var_compare("Ação", VarOp::Eq, "acao"));
        assert!(!var_compare("abc", VarOp::Lt, "x"));
    }

    #[test]
    fn var_names_and_ocr_use() {
        let s = steps(json!([
            {"type": "set_var", "name": "HP"}, {"type": "if", "cond": {"kind": "var", "name": "hp"}}, {"type": "end"},
            {"type": "add_var", "name": "Gold"}
        ]));
        assert_eq!(macro_var_names(&s), vec!["HP".to_string(), "Gold".to_string()]);
        assert!(!uses_ocr(&s));
    }
}
