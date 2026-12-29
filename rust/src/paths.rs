//! Folders and files. The program folder holds `lang`, `sounds`, `docs`, `icon` and `ddocr`; the data
//! folder (the same one, unless `--data` says otherwise) holds `macros`, `data\config.json`,
//! `txt\errors.log` and `ddocr\profiles`.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// Where the program's own files are: the folder of the .exe. When the .exe sits in a Cargo `target`
/// folder (running from source), the first folder above it that has `lang\en.json` is used instead.
pub fn base_dir() -> &'static Path {
    static BASE: OnceLock<PathBuf> = OnceLock::new();
    BASE.get_or_init(|| {
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .unwrap_or_else(|| PathBuf::from("."));
        exe_dir
            .ancestors()
            .take(5)
            .find(|d| d.join("lang").join("en.json").is_file())
            .map(Path::to_path_buf)
            .unwrap_or(exe_dir)
    })
}

#[derive(Debug, Clone)]
pub struct DataPaths {
    pub macros: PathBuf,
    pub trash: PathBuf,
    pub profiles: PathBuf,
    pub config: PathBuf,
    pub log: PathBuf,
}

impl DataPaths {
    pub fn new(root: &Path) -> Self {
        let macros = root.join("macros");
        DataPaths {
            trash: macros.join("trash"),
            macros,
            profiles: root.join("ddocr").join("profiles"),
            config: root.join("data").join("config.json"),
            log: root.join("txt").join("errors.log"),
        }
    }
}

static DATA: OnceLock<DataPaths> = OnceLock::new();

/// Sets the data folders (once, at startup).
pub fn set_data_paths(d: DataPaths) {
    let _ = DATA.set(d);
}

/// The data folders in use (the program folder if none was set).
pub fn data_paths() -> &'static DataPaths {
    DATA.get_or_init(|| DataPaths::new(base_dir()))
}

static LOG_PATH: OnceLock<PathBuf> = OnceLock::new();

/// Sets the error log used by [`log_error`] (once, at startup).
pub fn set_log_path(path: PathBuf) {
    let _ = LOG_PATH.set(path);
}

/// Appends an error to `txt\errors.log`. Never fails: a broken log must not break the program.
pub fn log_error(context: &str, detail: &str) {
    let Some(path) = LOG_PATH.get() else { return };
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(path) {
        let now = chrono::Local::now().format("%Y-%m-%d %H:%M:%S");
        let _ = write!(f, "\n[{now}] {context}\n{detail}\n");
    }
}

/// Old versions used Portuguese names and kept everything in the root. Renames them to the new
/// places without deleting anything; when the new one already exists, the old one stays.
pub fn migrate_old_names(path: &Path) {
    let j = |parts: &[&str]| parts.iter().fold(path.to_path_buf(), |p, s| p.join(s));
    let mut moves = vec![
        (j(&["macros", "lixeira"]), j(&["macros", "trash"])),
        (j(&["erros.log"]), j(&["txt", "errors.log"])),
        (j(&["errors.log"]), j(&["txt", "errors.log"])),
        (j(&["config.json"]), j(&["data", "config.json"])),
        (j(&["ocr_perfis"]), j(&["ddocr", "profiles"])),
        (j(&["ddocr", "perfis"]), j(&["ddocr", "profiles"])),
        (j(&["ddocr", "licencas"]), j(&["ddocr", "licenses"])),
    ];
    let is_base = path == base_dir();
    if is_base {
        moves.push((j(&["ocr", "tessdata"]), j(&["ddocr", "tessdata"])));
        moves.push((j(&["ddocr_packages.json"]), j(&["ddocr", "packages.json"])));
        moves.push((j(&["LICENSE.txt"]), j(&["licenses", "LICENSE.txt"])));
    }
    for (old, new) in moves {
        if old.exists() && !new.exists() {
            if let Some(dir) = new.parent() {
                let _ = fs::create_dir_all(dir);
            }
            let _ = fs::rename(&old, &new);
        }
    }
    let old = j(&["ddocr", "profiles", "lixeira"]);
    let new = j(&["ddocr", "profiles", "trash"]);
    if old.is_dir() && !new.exists() {
        let _ = fs::rename(old, new);
    }
    let ocr = j(&["ocr"]);
    if is_base && fs::read_dir(&ocr).is_ok_and(|mut d| d.next().is_none()) {
        let _ = fs::remove_dir(ocr); // only when it ended up empty
    }
}

/// Writes through a `.tmp` file and renames it, so a crash never leaves half a file.
pub fn write_atomic(path: &Path, text: &str) -> std::io::Result<()> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    let mut f = fs::File::create(&tmp)?;
    std::io::Write::write_all(&mut f, text.as_bytes())?;
    f.sync_all()?; // on the disk before the swap: a power cut doesn't leave an empty file
    drop(f);
    fs::rename(&tmp, path)
}
