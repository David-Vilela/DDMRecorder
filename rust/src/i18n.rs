//! Interface language. Texts in the code are in Portuguese; `tr` swaps them for the entry in
//! `lang\<lang>.json` (key = Portuguese text, `{name}` = a value that goes into the text).
//! English is the default.
//!
//! The table is process-wide on purpose, like gettext: every window reads it, and it changes
//! only when the user picks another language (the main window then asks for a restart).

use std::collections::HashMap;
use std::sync::{LazyLock, RwLock};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    En,
    Pt,
}

impl Lang {
    pub const ALL: [Lang; 2] = [Lang::En, Lang::Pt];

    pub fn code(self) -> &'static str {
        match self {
            Lang::En => "en",
            Lang::Pt => "pt",
        }
    }

    pub fn from_code(code: &str) -> Lang {
        if code == "pt" { Lang::Pt } else { Lang::En }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Lang::En => "English (EN-US)",
            Lang::Pt => "Português (PT-BR)",
        }
    }
}

struct Table {
    lang: Lang,
    map: HashMap<String, String>,
}

static TABLE: LazyLock<RwLock<Table>> = LazyLock::new(|| RwLock::new(Table { lang: Lang::Pt, map: HashMap::new() }));

/// Loads `lang\<code>.json` (nothing for Portuguese, the language of the code).
pub fn set_language(lang: Lang) {
    let mut map = HashMap::new();
    if lang != Lang::Pt {
        let path = crate::paths::base_dir().join("lang").join(format!("{}.json", lang.code()));
        match std::fs::read_to_string(&path)
            .map_err(|e| e.to_string())
            .and_then(|s| serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(&s).map_err(|e| e.to_string()))
        {
            Ok(obj) => {
                for (k, v) in obj {
                    if let serde_json::Value::String(v) = v {
                        map.insert(k, v);
                    }
                }
            }
            Err(e) => crate::paths::log_error(&format!("idioma {}", lang.code()), &e),
        }
    }
    let mut t = TABLE.write().unwrap_or_else(|e| e.into_inner());
    t.lang = lang;
    t.map = map;
}

pub fn lang() -> Lang {
    TABLE.read().unwrap_or_else(|e| e.into_inner()).lang
}

/// The text in the current language.
pub fn tr(text: &str) -> String {
    let t = TABLE.read().unwrap_or_else(|e| e.into_inner());
    t.map.get(text).cloned().unwrap_or_else(|| text.to_string())
}

/// `tr` plus values: `{name}` takes the value, `{name!r}` takes it in quotes. When the translation
/// asks for a value that wasn't given, the Portuguese text is used (as in the Python version).
pub fn trf(text: &str, values: &[(&str, &str)]) -> String {
    let t = tr(text);
    fill(&t, values).or_else(|| fill(text, values)).unwrap_or(t)
}

fn fill(template: &str, values: &[(&str, &str)]) -> Option<String> {
    let mut out = String::with_capacity(template.len() + 16);
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let close = after.find('}')?;
        let field = &after[..close];
        let (name, quoted) = match field.strip_suffix("!r") {
            Some(n) => (n, true),
            None => (field, false),
        };
        let value = values.iter().find(|(k, _)| *k == name)?.1;
        if quoted {
            out.push('\'');
            out.push_str(value);
            out.push('\'');
        } else {
            out.push_str(value);
        }
        rest = &after[close + 1..];
    }
    out.push_str(rest);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fill_replaces_names_and_quotes_repr() {
        assert_eq!(fill("passo {i}: {e}", &[("i", "3"), ("e", "x")]).unwrap(), "passo 3: x");
        assert_eq!(fill("tipo {t!r}", &[("t", "abc")]).unwrap(), "tipo 'abc'");
        assert!(fill("{missing}", &[]).is_none());
    }
}
