//! Configurable hotkeys (Options > Hotkeys) and key names.

use serde_json::{Map, Value, json};

use crate::i18n::{tr, trf};

pub const VK_ESCAPE: u16 = 0x1B;
pub const VK_F1: u16 = 0x70;
pub const VK_F12: u16 = 0x7B;
pub const CTRL_VKS: [u16; 3] = [0x11, 0xA2, 0xA3];
pub const SHIFT_VKS: [u16; 3] = [0x10, 0xA0, 0xA1];
pub const ALT_VKS: [u16; 3] = [0x12, 0xA4, 0xA5];
pub const WIN_VKS: [u16; 2] = [0x5B, 0x5C];

pub fn is_modifier(vk: u16) -> bool {
    CTRL_VKS.contains(&vk) || SHIFT_VKS.contains(&vk) || ALT_VKS.contains(&vk) || WIN_VKS.contains(&vk)
}

/// Keys that need KEYEVENTF_EXTENDEDKEY.
pub const EXT_VKS: [u16; 25] = [
    0x21, 0x22, 0x23, 0x24, 0x25, 0x26, 0x27, 0x28, 0x2C, 0x2D, 0x2E, 0x5B, 0x5C, 0x5D, 0x6F, 0x90, 0xA3, 0xA5, 0xAD,
    0xAE, 0xAF, 0xB0, 0xB1, 0xB2, 0xB3,
];

/// With Num Lock off, the numeric keypad keys arrive as these (without the "extended" flag).
fn numpad_nav(vk: u16) -> Option<u16> {
    Some(match vk {
        0x60 => 0x2D,
        0x61 => 0x23,
        0x62 => 0x28,
        0x63 => 0x22,
        0x64 => 0x25,
        0x65 => 0x0C,
        0x66 => 0x27,
        0x67 => 0x24,
        0x68 => 0x26,
        0x69 => 0x21,
        _ => return None,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Mods {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub win: bool,
}

impl Mods {
    pub fn any(self) -> bool {
        self.ctrl || self.shift || self.alt || self.win
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Hotkey {
    pub vk: u16,
    pub mods: Mods,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Action {
    Record,
    Save,
    Discard,
    Stop,
    Timer,
    TimerProg,
}

impl Action {
    pub const ALL: [Action; 6] =
        [Action::Record, Action::Save, Action::Discard, Action::Stop, Action::Timer, Action::TimerProg];

    pub fn key(self) -> &'static str {
        match self {
            Action::Record => "record",
            Action::Save => "save",
            Action::Discard => "discard",
            Action::Stop => "stop",
            Action::Timer => "timer",
            Action::TimerProg => "timer_prog",
        }
    }

    pub fn label(self) -> String {
        tr(match self {
            Action::Record => "Gravar",
            Action::Save => "Salvar gravação",
            Action::Discard => "Descartar gravação",
            Action::Stop => "Interromper reprodução",
            Action::Timer => "Cronômetro simples",
            Action::TimerProg => "Cronômetro programado",
        })
    }

    /// Ctrl+R, Ctrl+E, Ctrl+J, Ctrl+K (leaves Esc free for macros), Ctrl+Alt+T, Ctrl+Alt+Y
    /// (on ABNT2 keyboards AltGr+T/Y type no character).
    pub fn default_hotkey(self) -> Hotkey {
        let ctrl = Mods { ctrl: true, ..Mods::default() };
        let ctrl_alt = Mods { ctrl: true, alt: true, ..Mods::default() };
        match self {
            Action::Record => Hotkey { vk: 0x52, mods: ctrl },
            Action::Save => Hotkey { vk: 0x45, mods: ctrl },
            Action::Discard => Hotkey { vk: 0x4A, mods: ctrl },
            Action::Stop => Hotkey { vk: 0x4B, mods: ctrl },
            Action::Timer => Hotkey { vk: 0x54, mods: ctrl_alt },
            Action::TimerProg => Hotkey { vk: 0x59, mods: ctrl_alt },
        }
    }
}

impl Hotkey {
    /// From the config's `{"vk": int, "ctrl": bool, ...}`.
    pub fn from_json(v: &Value) -> Result<Hotkey, String> {
        let Some(obj) = v.as_object() else { return Err(tr("atalho inválido")) };
        let vk = match obj.get("vk") {
            Some(Value::Number(n)) => n.as_i64().filter(|v| (1..=254).contains(v)),
            _ => None,
        };
        let Some(vk) = vk else { return Err(tr("tecla inválida")) };
        let vk = vk as u16;
        if is_modifier(vk) {
            return Err(tr("Ctrl, Shift, Alt e Win sozinhos não podem ser atalho"));
        }
        let flag = |k: &str| obj.get(k).is_some_and(truthy);
        Ok(Hotkey { vk, mods: Mods { ctrl: flag("ctrl"), shift: flag("shift"), alt: flag("alt"), win: flag("win") } })
    }

    pub fn to_json(self) -> Value {
        json!({"vk": self.vk, "ctrl": self.mods.ctrl, "shift": self.mods.shift, "alt": self.mods.alt, "win": self.mods.win})
    }

    pub fn name(self) -> String {
        let m = self.mods;
        let mut parts: Vec<String> = [(m.ctrl, "Ctrl"), (m.shift, "Shift"), (m.alt, "Alt"), (m.win, "Win")]
            .iter()
            .filter(|(on, _)| *on)
            .map(|(_, n)| (*n).to_string())
            .collect();
        parts.push(crate::win::key_name(self.vk, 0, false));
        parts.join("+")
    }

    /// The numeric keypad matches with Num Lock on or off. `extra_mods_ok` accepts more modifiers
    /// than asked (used by Stop: the macro may be holding Shift etc.).
    pub fn matches(self, vk: u16, extended: bool, mods: Mods, extra_mods_ok: bool) -> bool {
        let need = self.mods;
        if extra_mods_ok {
            if (need.ctrl && !mods.ctrl) || (need.shift && !mods.shift) || (need.alt && !mods.alt) || (need.win && !mods.win)
            {
                return false;
            }
        } else if need != mods {
            return false;
        }
        vk == self.vk || (numpad_nav(self.vk) == Some(vk) && !extended)
    }
}

/// Python-style truthiness for JSON values that should be booleans.
pub fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hotkeys(pub Vec<(Action, Hotkey)>);

impl Hotkeys {
    pub fn defaults() -> Hotkeys {
        Hotkeys(Action::ALL.iter().map(|a| (*a, a.default_hotkey())).collect())
    }

    pub fn get(&self, a: Action) -> Hotkey {
        self.0.iter().find(|(x, _)| *x == a).map(|(_, h)| *h).unwrap_or_else(|| a.default_hotkey())
    }

    pub fn set(&mut self, a: Action, hk: Hotkey) {
        if let Some(slot) = self.0.iter_mut().find(|(x, _)| *x == a) {
            slot.1 = hk;
        }
    }

    pub fn to_json(&self) -> Value {
        let mut m = Map::new();
        for (a, hk) in &self.0 {
            m.insert(a.key().into(), hk.to_json());
        }
        Value::Object(m)
    }

    /// Checks all hotkeys together. A missing one (config from an older version) gets its default.
    pub fn validate(keys: &Map<String, Value>) -> Result<Hotkeys, String> {
        let mut out = Vec::new();
        for a in Action::ALL {
            let label = a.label();
            let hk = match keys.get(a.key()) {
                Some(v) => Hotkey::from_json(v).map_err(|e| format!("{label}: {e}"))?,
                None => a.default_hotkey(),
            };
            Self::check_one(a, hk)?;
            out.push((a, hk));
        }
        let hk = Hotkeys(out);
        hk.check_unique()?;
        Ok(hk)
    }

    fn check_one(a: Action, hk: Hotkey) -> Result<(), String> {
        let label = a.label();
        let plain = !hk.mods.any();
        if hk.vk == VK_ESCAPE && plain && a != Action::Stop {
            return Err(trf("{label}: Esc sozinho só pode ser usado em \"Interromper reprodução\".", &[("label", &label)]));
        }
        if (VK_F1..=VK_F12).contains(&hk.vk) && plain {
            return Err(trf("{label}: F1–F12 sozinhas são das macros. Use com Ctrl, Shift ou Alt.", &[("label", &label)]));
        }
        Ok(())
    }

    /// Validation of a set built in the options window (same rules as [`Hotkeys::validate`]).
    pub fn check(&self) -> Result<(), String> {
        for (a, hk) in &self.0 {
            Self::check_one(*a, *hk)?;
        }
        self.check_unique()
    }

    fn check_unique(&self) -> Result<(), String> {
        for (i, (a, hk)) in self.0.iter().enumerate() {
            if let Some((b, _)) = self.0[..i].iter().find(|(_, other)| other == hk) {
                return Err(trf(
                    "\"{label}\" e \"{v1}\" estão com o mesmo atalho.",
                    &[("label", &a.label()), ("v1", &b.label())],
                ));
            }
        }
        Ok(())
    }
}

/// Names from the program's own list (translated); None for keys Windows names.
pub fn fixed_key_name(vk: u16) -> Option<String> {
    let pt = match vk {
        0x08 => "Backspace",
        0x09 => "Tab",
        0x0D => "Enter",
        0x10 => "Shift",
        0x11 => "Ctrl",
        0x12 => "Alt",
        0x13 => "Pause",
        0x14 => "Caps Lock",
        0x1B => "Esc",
        0x20 => "Espaço",
        0x21 => "Page Up",
        0x22 => "Page Down",
        0x23 => "End",
        0x24 => "Home",
        0x25 => "Seta ←",
        0x26 => "Seta ↑",
        0x27 => "Seta →",
        0x28 => "Seta ↓",
        0x2C => "Print Screen",
        0x2D => "Insert",
        0x2E => "Delete",
        0x5B => "Windows",
        0x5C => "Windows dir.",
        0x5D => "Menu",
        0x6A => "Num *",
        0x6B => "Num +",
        0x6D => "Num -",
        0x6E => "Num ,",
        0x6F => "Num /",
        0x90 => "Num Lock",
        0x91 => "Scroll Lock",
        0xA0 => "Shift esq.",
        0xA1 => "Shift dir.",
        0xA2 => "Ctrl esq.",
        0xA3 => "Ctrl dir.",
        0xA4 => "Alt esq.",
        0xA5 => "Alt dir. (AltGr)",
        0xAD => "Mudo",
        0xAE => "Volume -",
        0xAF => "Volume +",
        0xB0 => "Próxima faixa",
        0xB1 => "Faixa anterior",
        0xB2 => "Parar mídia",
        0xB3 => "Play/Pause",
        0x60..=0x69 => return Some(format!("Num {}", vk - 0x60)),
        0x70..=0x87 => return Some(format!("F{}", vk - 0x70 + 1)),
        _ => return None,
    };
    Some(tr(pt))
}

/// (name, vk) for the editor's key list: the named keys, then A–Z, then 0–9.
pub fn key_choice_list() -> Vec<(String, u16)> {
    let mut items: Vec<(String, u16)> = (1u16..=0xFE).filter_map(|v| fixed_key_name(v).map(|n| (n, v))).collect();
    items.extend((0x41u16..0x5B).map(|v| (char::from(v as u8).to_string(), v)));
    items.extend((0x30u16..0x3A).map(|v| (char::from(v as u8).to_string(), v)));
    items
}

#[cfg(test)]
mod tests {
    use super::*;

    fn obj(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn validate_fills_missing_with_defaults() {
        let hk = Hotkeys::validate(&obj(json!({"record": {"vk": 82, "ctrl": true}}))).unwrap();
        assert_eq!(hk, Hotkeys::defaults());
    }

    #[test]
    fn validate_rejects_bad_keys() {
        assert!(Hotkeys::validate(&obj(json!({"record": {"vk": 0x11}}))).is_err()); // Ctrl alone
        assert!(Hotkeys::validate(&obj(json!({"record": {"vk": 0x1B}}))).is_err()); // Esc alone, not Stop
        assert!(Hotkeys::validate(&obj(json!({"stop": {"vk": 0x1B}}))).is_ok());
        assert!(Hotkeys::validate(&obj(json!({"save": {"vk": 0x70}}))).is_err()); // F1 alone
        assert!(Hotkeys::validate(&obj(json!({"save": {"vk": 82, "ctrl": true}}))).is_err()); // same as record
        assert!(Hotkeys::validate(&obj(json!({"save": {"vk": true}}))).is_err());
    }

    #[test]
    fn matches_numpad_and_extra_mods() {
        let hk = Hotkey { vk: 0x61, mods: Mods { ctrl: true, ..Mods::default() } };
        let ctrl = Mods { ctrl: true, ..Mods::default() };
        assert!(hk.matches(0x61, false, ctrl, false));
        assert!(hk.matches(0x23, false, ctrl, false)); // Num 1 with Num Lock off = End
        assert!(!hk.matches(0x23, true, ctrl, false)); // the real End key
        let both = Mods { ctrl: true, shift: true, ..Mods::default() };
        assert!(!hk.matches(0x61, false, both, false));
        assert!(hk.matches(0x61, false, both, true));
    }
}
