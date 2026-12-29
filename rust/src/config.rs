//! `data\config.json`: F-key slots, hotkeys, library order and folders, options, timer settings.
//! A value of the wrong type is ignored and the default stays (as in the Python version).

use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use crate::hotkeys::Hotkeys;
use crate::i18n::Lang;
use crate::paths::{log_error, write_atomic};

pub const FOLDER_PREFIX: &str = "pasta:";

pub fn is_folder(id: &str) -> bool {
    id.starts_with(FOLDER_PREFIX)
}

#[derive(Debug, Clone, PartialEq)]
pub struct Folder {
    pub name: String,
    pub open: bool,
    pub items: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Theme {
    Auto,
    Light,
    Dark,
}

impl Theme {
    pub fn key(self) -> &'static str {
        match self {
            Theme::Auto => "auto",
            Theme::Light => "light",
            Theme::Dark => "dark",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    /// F-key number (1–12) -> macro id.
    pub slots: Vec<(u8, String)>,
    pub hotkeys_enabled: bool,
    pub clicks_only: bool,
    pub min_move_ms: i64,
    pub minimize_on_button: bool,
    pub beep: bool,
    pub show_moves: bool,
    pub geometry: String,
    pub hotkeys: Hotkeys,
    pub lib_order: Vec<String>,
    pub folders: Vec<(String, Folder)>,
    pub lang: Lang,
    pub theme: Theme,
    pub colorblind: bool,
    /// True after the files were organized the first time: from then on the disk wins.
    pub disk_layout: bool,
    pub trash_remind: bool,
    pub trash_reminded: f64,
    /// Timers: condition, times, boxes and window positions (`simple` / `prog`).
    pub timer: Map<String, Value>,
    /// Where it is saved (not in the file).
    pub path: PathBuf,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            slots: Vec::new(),
            hotkeys_enabled: true,
            clicks_only: false,
            min_move_ms: 10,
            minimize_on_button: true,
            beep: true,
            show_moves: true,
            geometry: String::new(),
            hotkeys: Hotkeys::defaults(),
            lib_order: Vec::new(),
            folders: Vec::new(),
            lang: Lang::En,
            theme: Theme::Auto,
            colorblind: false,
            disk_layout: false,
            trash_remind: true,
            trash_reminded: 0.0,
            timer: Map::new(),
            path: PathBuf::new(),
        }
    }
}

impl Config {
    pub fn slot(&self, n: u8) -> Option<&str> {
        self.slots.iter().find(|(k, _)| *k == n).map(|(_, v)| v.as_str())
    }

    pub fn set_slot(&mut self, n: u8, mid: Option<String>) {
        self.slots.retain(|(k, _)| *k != n);
        if let Some(m) = mid {
            self.slots.push((n, m));
            self.slots.sort_by_key(|(k, _)| *k);
        }
    }


    /// Reads the config (the old root `config.json` when `data\config.json` doesn't exist yet).
    pub fn load(path: &Path, data_root: &Path) -> Config {
        let mut cfg = Config { path: path.to_path_buf(), ..Config::default() };
        let mut p = path.to_path_buf();
        let old = data_root.join("config.json");
        if !p.is_file() && old.is_file() {
            p = old;
        }
        let d = match std::fs::read_to_string(&p) {
            Ok(s) => match serde_json::from_str::<Value>(&s) {
                Ok(v) => v,
                Err(e) => {
                    log_error("config.json", &e.to_string());
                    Value::Null
                }
            },
            Err(_) => Value::Null,
        };
        let Some(d) = d.as_object() else { return cfg };
        let b = |k: &str, cur: &mut bool| {
            if let Some(Value::Bool(v)) = d.get(k) {
                *cur = *v;
            }
        };
        b("hotkeys_enabled", &mut cfg.hotkeys_enabled);
        b("clicks_only", &mut cfg.clicks_only);
        b("minimize_on_button", &mut cfg.minimize_on_button);
        b("beep", &mut cfg.beep);
        b("show_moves", &mut cfg.show_moves);
        b("colorblind", &mut cfg.colorblind);
        b("disk_layout", &mut cfg.disk_layout);
        b("trash_remind", &mut cfg.trash_remind);
        if let Some(Value::Number(n)) = d.get("min_move_ms")
            && let Some(v) = n.as_i64() {
                cfg.min_move_ms = v;
            }
        if let Some(Value::String(s)) = d.get("geometry") {
            cfg.geometry = s.clone();
        }
        if let Some(Value::Number(n)) = d.get("trash_reminded") {
            cfg.trash_reminded = n.as_f64().unwrap_or(0.0);
        }
        if let Some(Value::Object(s)) = d.get("slots") {
            for (k, v) in s {
                if let (Ok(n), Value::String(v)) = (k.parse::<u8>(), v)
                    && k.chars().all(|c| c.is_ascii_digit()) && (1..=12).contains(&n) {
                        cfg.set_slot(n, Some(v.clone()));
                    }
            }
        }
        if let Some(Value::Array(a)) = d.get("lib_order") {
            cfg.lib_order = a.iter().filter_map(|v| v.as_str().map(String::from)).collect();
        }
        if let Some(Value::Object(f)) = d.get("folders") {
            for (k, v) in f {
                if let (true, Some(v)) = (is_folder(k), v.as_object()) {
                    let name = v.get("name").and_then(Value::as_str).filter(|s| !s.is_empty()).unwrap_or("Pasta");
                    cfg.folders.push((
                        k.clone(),
                        Folder {
                            name: name.chars().take(80).collect(),
                            open: v.get("open").is_none_or(crate::hotkeys::truthy),
                            items: v
                                .get("items")
                                .and_then(Value::as_array)
                                .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect())
                                .unwrap_or_default(),
                        },
                    ));
                }
            }
        }
        if let Some(Value::String(l)) = d.get("lang") {
            cfg.lang = Lang::from_code(l);
        }
        if let Some(Value::String(t)) = d.get("theme") {
            cfg.theme = match t.as_str() {
                "light" => Theme::Light,
                "dark" => Theme::Dark,
                _ => Theme::Auto,
            };
        }
        if let Some(Value::Object(h)) = d.get("hotkeys") {
            cfg.hotkeys = Hotkeys::validate(h).unwrap_or_else(|_| Hotkeys::defaults());
        }
        if let Some(Value::Object(t)) = d.get("timer") {
            cfg.timer = t.clone();
        }
        cfg
    }

    pub fn to_json(&self) -> Value {
        let mut slots = Map::new();
        for (n, m) in &self.slots {
            slots.insert(n.to_string(), m.clone().into());
        }
        let mut folders = Map::new();
        for (k, f) in &self.folders {
            folders.insert(k.clone(), json!({"name": f.name, "open": f.open, "items": f.items}));
        }
        json!({
            "slots": slots,
            "hotkeys_enabled": self.hotkeys_enabled,
            "clicks_only": self.clicks_only,
            "min_move_ms": self.min_move_ms,
            "minimize_on_button": self.minimize_on_button,
            "beep": self.beep,
            "show_moves": self.show_moves,
            "geometry": self.geometry,
            "hotkeys": self.hotkeys.to_json(),
            "lib_order": self.lib_order,
            "folders": folders,
            "lang": self.lang.code(),
            "theme": self.theme.key(),
            "colorblind": self.colorblind,
            "disk_layout": self.disk_layout,
            "trash_remind": self.trash_remind,
            "trash_reminded": self.trash_reminded,
            "timer": self.timer,
        })
    }

    /// Saves where it was loaded from.
    pub fn save_now(&self) {
        if !self.path.as_os_str().is_empty() {
            self.save(&self.path);
        }
    }

    pub fn save(&self, path: &Path) {
        let res = (|| -> std::io::Result<()> {
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            let text = serde_json::to_string_pretty(&self.to_json()).map_err(std::io::Error::other)?;
            write_atomic(path, &text)
        })();
        if let Err(e) = res {
            log_error("salvar config.json", &e.to_string());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_ignores_wrong_types_and_round_trips() {
        let dir = std::env::temp_dir().join(format!("ddmr_cfg_{}", std::process::id()));
        std::fs::create_dir_all(dir.join("data")).unwrap();
        let p = dir.join("data").join("config.json");
        std::fs::write(&p, r#"{"beep": "yes", "min_move_ms": 25, "slots": {"1": "m1", "13": "x", "a": "y", "2": 5},
            "folders": {"pasta:1": {"name": "", "items": ["m1", 3]}, "bad": {}}, "lang": "pt", "theme": "neon",
            "hotkeys": {"record": {"vk": 17}}}"#).unwrap();
        let c = Config::load(&p, &dir);
        assert!(c.beep);
        assert_eq!(c.min_move_ms, 25);
        assert_eq!(c.slots, vec![(1, "m1".to_string())]);
        assert_eq!(c.folders[0].1, Folder { name: "Pasta".into(), open: true, items: vec!["m1".into()] });
        assert_eq!((c.lang, c.theme), (Lang::Pt, Theme::Auto));
        assert_eq!(c.hotkeys, Hotkeys::defaults());
        c.save(&p);
        assert_eq!(Config::load(&p, &dir), c);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn old_root_config_is_read() {
        let dir = std::env::temp_dir().join(format!("ddmr_cfg_old_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("config.json"), r#"{"beep": false}"#).unwrap();
        assert!(!Config::load(&dir.join("data").join("config.json"), &dir).beep);
        let _ = std::fs::remove_dir_all(dir);
    }
}
