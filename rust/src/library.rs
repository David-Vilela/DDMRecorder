//! The macro library: `macros\<name>.json`, and the ones in a program folder in
//! `macros\<folder>\<name>.json`. Each macro's id (F keys, order, folders in config.json) is stored
//! inside its file ("id").

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::config::{FOLDER_PREFIX, Folder, is_folder};
use crate::i18n::{tr, trf};
use crate::macros::Macro;
use crate::paths::write_atomic;

/// A name Windows accepts as a file or folder (no < > : " / \ | ? *, no dot or space at the end).
pub fn safe_filename(name: &str, fallback: &str) -> String {
    let s: String = name.chars().map(|c| if "<>:\"/\\|?*".contains(c) || (c as u32) < 0x20 { '_' } else { c }).collect();
    let s = s.trim().trim_end_matches(['.', ' ']);
    let s: String = s.chars().take(80).collect();
    let s = s.trim_end_matches(['.', ' ']);
    let s = if s.is_empty() { fallback.to_string() } else { s.to_string() };
    let stem = s.split('.').next().unwrap_or("").to_lowercase();
    let reserved = ["con", "prn", "aux", "nul"].contains(&stem.as_str())
        || ((stem.starts_with("com") || stem.starts_with("lpt")) && stem.len() == 4 && (b'1'..=b'9').contains(&stem.as_bytes()[3]));
    if reserved { format!("_{s}") } else { s }
}

fn same_path(a: &Path, b: &Path) -> bool {
    a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
}

/// One row of the library on screen: a loose macro, or a folder with its macros.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Entry {
    Macro(String),
    Folder(String, Vec<String>),
}

impl Entry {
    pub fn id(&self) -> &str {
        match self {
            Entry::Macro(m) | Entry::Folder(m, _) => m,
        }
    }
}

#[derive(Debug, Default)]
pub struct Library {
    pub macros_dir: PathBuf,
    pub trash_dir: PathBuf,
    pub macros: BTreeMap<String, Macro>,
    /// Order of the top level: macros and folders (config.json "lib_order").
    pub order: Vec<String>,
    /// folder -> name, open, items in order (config.json "folders").
    pub folders: Vec<(String, Folder)>,
    /// macro -> its file now.
    pub files: HashMap<String, PathBuf>,
    /// macro -> folder (inside macros) where its file was when opened ("" = macros).
    disk_dir: HashMap<String, String>,
    /// Empty folders found in macros when opening.
    empty_dirs: Vec<String>,
    /// Macros whose file must be written again (new id).
    dirty: HashSet<String>,
    /// .json files that didn't open: their names stay taken (no macro is saved over them).
    broken: Vec<PathBuf>,
}

impl Library {
    pub fn new(macros_dir: PathBuf, trash_dir: PathBuf) -> Library {
        Library { macros_dir, trash_dir, ..Library::default() }
    }

    pub fn folder(&self, fid: &str) -> Option<&Folder> {
        self.folders.iter().find(|(k, _)| k == fid).map(|(_, f)| f)
    }

    pub fn folder_mut(&mut self, fid: &str) -> Option<&mut Folder> {
        self.folders.iter_mut().find(|(k, _)| k == fid).map(|(_, f)| f)
    }

    fn trash_name(&self) -> String {
        self.trash_dir.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_else(|| "trash".into())
    }

    /// Opens every macro file. Returns the ones that couldn't be read ("file: why").
    pub fn load_all(&mut self) -> Vec<String> {
        let mut errors = Vec::new();
        let _ = fs::create_dir_all(&self.macros_dir);
        let mut found: Vec<(String, PathBuf, String)> = Vec::new();
        self.walk(&self.macros_dir.clone(), "", &mut found, &mut errors);
        self.broken.clear();
        for (top, p, fname) in found {
            let rel = p.strip_prefix(&self.macros_dir).unwrap_or(&p).to_string_lossy().into_owned();
            let raw: Value = match fs::read_to_string(&p).map_err(|e| e.to_string()).and_then(|s| serde_json::from_str(&s).map_err(|e| e.to_string())) {
                Ok(v) => v,
                Err(e) => {
                    errors.push(format!("{rel}: {e}"));
                    self.broken.push(p);
                    continue;
                }
            };
            let m = match Macro::from_json(&raw) {
                Ok(m) => m,
                Err(e) => {
                    errors.push(format!("{rel}: {e}"));
                    self.broken.push(p);
                    continue;
                }
            };
            let file_id = raw.get("id").and_then(Value::as_str).filter(|s| !s.trim().is_empty());
            let mut mid = file_id.map(String::from).unwrap_or_else(|| fname[..fname.len() - 5].to_string());
            if self.macros.contains_key(&mid) || is_folder(&mid) {
                mid = self.new_id(); // repeated id (copied file): gets a new one
                self.dirty.insert(mid.clone());
            } else if file_id != Some(mid.as_str()) {
                self.dirty.insert(mid.clone()); // old file, without the id inside
            }
            self.macros.insert(mid.clone(), m);
            self.files.insert(mid.clone(), p);
            self.disk_dir.insert(mid, top);
        }
        errors
    }

    fn walk(&mut self, dir: &Path, top: &str, found: &mut Vec<(String, PathBuf, String)>, errors: &mut Vec<String>) {
        let Ok(rd) = fs::read_dir(dir) else { return };
        let (mut dirs, mut files) = (Vec::new(), Vec::new());
        for e in rd.flatten() {
            let p = e.path();
            let name = e.file_name().to_string_lossy().into_owned();
            if p.is_dir() {
                if !same_path(&p, &self.trash_dir) && !name.starts_with('.') {
                    dirs.push((name, p));
                }
            } else {
                files.push(name);
            }
        }
        dirs.sort();
        files.sort();
        if !top.is_empty() && files.is_empty() && dirs.is_empty() && dir.parent() == Some(self.macros_dir.as_path()) {
            self.empty_dirs.push(top.to_string());
        }
        let mut names: HashSet<String> = files.iter().map(|f| f.to_lowercase()).collect();
        for f in files {
            let low = f.to_lowercase();
            if low.ends_with(".json.moving") {
                // left over from an interrupted sync_files: becomes a .json again
                let base = &f[..f.len() - ".json.moving".len()];
                let (mut new, mut n) = (format!("{base}.json"), 2);
                while names.contains(&new.to_lowercase()) {
                    new = format!("{base} ({n}).json");
                    n += 1;
                }
                if let Err(e) = fs::rename(dir.join(&f), dir.join(&new)) {
                    let rel = dir.join(&f).strip_prefix(&self.macros_dir).map(|r| r.to_string_lossy().into_owned()).unwrap_or(f.clone());
                    errors.push(format!("{rel}: {e}"));
                    continue;
                }
                names.insert(new.to_lowercase());
                found.push((top.to_string(), dir.join(&new), new));
            } else if low.ends_with(".json") {
                found.push((top.to_string(), dir.join(&f), f));
            }
        }
        for (name, p) in dirs {
            let t = if top.is_empty() { name } else { top.to_string() };
            self.walk(&p, &t, found, errors);
        }
    }

    /// program folder -> its folder name on disk (unique, never "trash").
    pub fn folder_dirs(&self) -> Vec<(String, String)> {
        let mut used: HashSet<String> = [self.trash_name()].into();
        let mut out = Vec::new();
        for (fid, f) in &self.folders {
            let base = safe_filename(&f.name, "Folder");
            let (mut name, mut n) = (base.clone(), 2);
            while used.contains(&name.to_lowercase()) {
                name = format!("{base} ({n})");
                n += 1;
            }
            used.insert(name.to_lowercase());
            out.push((fid.clone(), name));
        }
        out
    }

    /// macro -> path where its file should be (the macro's name; "(2)" if repeated in the same folder).
    pub fn plan_paths(&self) -> HashMap<String, PathBuf> {
        let dirs: HashMap<String, String> = self.folder_dirs().into_iter().collect();
        let mut used: HashMap<String, HashSet<String>> = HashMap::new();
        for p in &self.broken {
            // a file that didn't open: no macro is saved over it
            if let (Some(d), Some(stem)) = (p.parent(), p.file_stem()) {
                used.entry(d.to_string_lossy().to_lowercase()).or_default().insert(stem.to_string_lossy().to_lowercase());
            }
        }
        let mut out = HashMap::new();
        for e in self.layout() {
            let (d, kids) = match &e {
                Entry::Macro(m) => (self.macros_dir.clone(), vec![m.clone()]),
                Entry::Folder(f, kids) => (self.macros_dir.join(&dirs[f]), kids.clone()),
            };
            for mid in kids {
                let Some(m) = self.macros.get(&mid) else { continue };
                let base = safe_filename(&m.name, "Macro");
                let (mut name, mut n) = (base.clone(), 2);
                let taken = used.entry(d.to_string_lossy().to_lowercase()).or_default();
                while taken.contains(&name.to_lowercase()) {
                    name = format!("{base} ({n})");
                    n += 1;
                }
                taken.insert(name.to_lowercase());
                out.insert(mid, d.join(format!("{name}.json")));
            }
        }
        out
    }

    /// The disk wins: a macro in folder X on disk goes into program folder X (created if needed); a
    /// loose one leaves its folder. all_macros=false: only the ones in a disk folder and in no program
    /// folder (first time, coming from the old files).
    pub fn adopt_disk_layout(&mut self, all_macros: bool) {
        let dirs: HashMap<String, String> = self.folder_dirs().into_iter().collect();
        let mut by_dir: HashMap<String, String> = dirs.iter().map(|(k, v)| (v.to_lowercase(), k.clone())).collect();
        let mut dirs = dirs;
        for f in self.empty_dirs.clone() {
            if all_macros && !by_dir.contains_key(&f.to_lowercase()) {
                let fid = self.new_folder(&f);
                by_dir.insert(f.to_lowercase(), fid);
            }
        }
        let ids: Vec<String> = self.macros.keys().cloned().collect();
        for mid in ids {
            let d = self.disk_dir.get(&mid).cloned().unwrap_or_default();
            let cur = self.folder_of(&mid);
            let cur_dir = cur.as_ref().and_then(|c| dirs.get(c)).cloned().unwrap_or_default();
            if d.to_lowercase() == cur_dir.to_lowercase() || (!all_macros && (cur.is_some() || d.is_empty())) {
                continue;
            }
            if d.is_empty() {
                self.place(&mid, None, None);
            } else {
                let fid = match by_dir.get(&d.to_lowercase()) {
                    Some(f) => f.clone(),
                    None => {
                        let f = self.new_folder(&d);
                        by_dir.insert(d.to_lowercase(), f.clone());
                        dirs.insert(f.clone(), d.clone());
                        f
                    }
                };
                self.place(&mid, Some(&fid), None);
            }
        }
    }

    /// Puts each file where it should be (renamed macro or folder, moved...). Never deletes a macro
    /// file: moves it. Folders that ended up empty and belong to no program folder go.
    pub fn sync_files(&mut self) -> std::io::Result<()> {
        let plan = self.plan_paths();
        let mut moving: HashMap<String, PathBuf> = HashMap::new();
        for (mid, new) in &plan {
            let old = self.files.get(mid).cloned();
            if let Some(old) = &old {
                if old == new && !self.dirty.contains(mid) {
                    continue;
                }
                if old.exists() {
                    let mut tmp = old.as_os_str().to_owned();
                    tmp.push(".moving");
                    let tmp = PathBuf::from(tmp);
                    fs::rename(old, &tmp)?;
                    moving.insert(mid.clone(), tmp);
                }
            }
        }
        let mut dirs: HashSet<PathBuf> = plan.values().filter_map(|p| p.parent().map(Path::to_path_buf)).collect();
        dirs.extend(self.folder_dirs().into_iter().map(|(_, v)| self.macros_dir.join(v)));
        for d in dirs {
            fs::create_dir_all(d)?;
        }
        for (mid, new) in &plan {
            if moving.contains_key(mid) || self.dirty.contains(mid) || !self.files.contains_key(mid) {
                self.files.insert(mid.clone(), new.clone());
                self.save(mid)?;
                if let Some(tmp) = moving.get(mid) {
                    fs::remove_file(tmp)?;
                }
            }
        }
        self.dirty.clear();
        let mut keep: HashSet<String> = self.folder_dirs().into_iter().map(|(_, v)| v.to_lowercase()).collect();
        keep.insert(self.trash_name());
        if let Ok(rd) = fs::read_dir(&self.macros_dir) {
            for e in rd.flatten() {
                let p = e.path();
                let name = e.file_name().to_string_lossy().to_lowercase();
                if p.is_dir() && !keep.contains(&name) && fs::read_dir(&p).is_ok_and(|mut d| d.next().is_none()) {
                    let _ = fs::remove_dir(p);
                }
            }
        }
        Ok(())
    }

    /// Rows in screen order. New macros (not in the order) go to the end, by id; each macro shows once.
    pub fn layout(&self) -> Vec<Entry> {
        let mut placed: HashSet<String> = HashSet::new();
        let mut out = Vec::new();
        let folder = |fid: &str, placed: &mut HashSet<String>, out: &mut Vec<Entry>| {
            let Some(f) = self.folder(fid) else { return };
            let kids: Vec<String> = f.items.iter().filter(|m| self.macros.contains_key(*m) && !placed.contains(*m)).cloned().collect();
            placed.insert(fid.to_string());
            placed.extend(kids.iter().cloned());
            out.push(Entry::Folder(fid.to_string(), kids));
        };
        for e in &self.order {
            if placed.contains(e) {
                continue;
            }
            if is_folder(e) {
                if self.folder(e).is_some() {
                    folder(e, &mut placed, &mut out);
                }
            } else if self.macros.contains_key(e) {
                placed.insert(e.clone());
                out.push(Entry::Macro(e.clone()));
            }
        }
        for (fid, _) in &self.folders {
            if !placed.contains(fid) {
                folder(fid, &mut placed, &mut out);
            }
        }
        out.extend(self.macros.keys().filter(|m| !placed.contains(*m)).map(|m| Entry::Macro(m.clone())));
        out
    }

    /// Every macro in screen order (the ones in folders in the folder's place).
    #[cfg(test)]
    pub fn ids(&self) -> Vec<String> {
        self.layout()
            .into_iter()
            .flat_map(|e| match e {
                Entry::Macro(m) => vec![m],
                Entry::Folder(_, kids) => kids,
            })
            .collect()
    }

    pub fn set_layout(&mut self, layout: Vec<Entry>) {
        self.order = layout.iter().map(|e| e.id().to_string()).collect();
        for e in layout {
            if let Entry::Folder(fid, kids) = e
                && let Some(f) = self.folder_mut(&fid) {
                    f.items = kids;
                }
        }
    }

    pub fn folder_of(&self, mid: &str) -> Option<String> {
        self.folders.iter().find(|(_, f)| f.items.iter().any(|m| m == mid)).map(|(k, _)| k.clone())
    }

    /// Puts the macro inside the folder (at the end) or right after another macro (same folder).
    pub fn place(&mut self, mid: &str, folder: Option<&str>, after: Option<&str>) {
        let mut lay: Vec<Entry> = self
            .layout()
            .into_iter()
            .filter(|e| e.id() != mid)
            .map(|e| match e {
                Entry::Folder(f, kids) => Entry::Folder(f, kids.into_iter().filter(|x| x != mid).collect()),
                m => m,
            })
            .collect();
        if let Some(after) = after {
            let mut done = false;
            for e in &mut lay {
                if let Entry::Folder(_, kids) = e
                    && let Some(i) = kids.iter().position(|k| k == after) {
                        kids.insert(i + 1, mid.to_string());
                        done = true;
                        break;
                    }
            }
            if !done {
                let i = lay.iter().position(|e| e.id() == after).unwrap_or(lay.len().saturating_sub(1));
                lay.insert((i + 1).min(lay.len()), Entry::Macro(mid.to_string()));
            }
        } else if let Some(Entry::Folder(_, kids)) = folder.and_then(|f| lay.iter_mut().find(|e| e.id() == f)) {
            kids.push(mid.to_string());
        } else {
            lay.push(Entry::Macro(mid.to_string()));
        }
        self.set_layout(lay);
    }

    pub fn new_folder(&mut self, name: &str) -> String {
        let mut n = 1;
        while self.folder(&format!("{FOLDER_PREFIX}{n}")).is_some() {
            n += 1;
        }
        let fid = format!("{FOLDER_PREFIX}{n}");
        self.folders.push((fid.clone(), Folder { name: name.into(), open: true, items: Vec::new() }));
        fid
    }

    /// Removes only the folder: its macros stay in the same place, outside a folder.
    pub fn remove_folder(&mut self, fid: &str) {
        let mut lay = Vec::new();
        for e in self.layout() {
            match e {
                Entry::Folder(f, kids) if f == fid => lay.extend(kids.into_iter().map(Entry::Macro)),
                other => lay.push(other),
            }
        }
        self.folders.retain(|(k, _)| k != fid);
        self.set_layout(lay);
    }

    /// A folder name that isn't used yet ("New folder", "New folder 2"...).
    pub fn folder_name(&self, base: Option<&str>) -> String {
        let base = base.map(String::from).unwrap_or_else(|| tr("Nova pasta"));
        let (mut name, mut n) = (base.clone(), 2);
        while self.folders.iter().any(|(_, f)| f.name == name) {
            name = format!("{base} {n}");
            n += 1;
        }
        name
    }

    pub fn path(&mut self, mid: &str) -> PathBuf {
        if let Some(p) = self.files.get(mid) {
            return p.clone();
        }
        let p = self.plan_paths().remove(mid).unwrap_or_else(|| {
            let name = self.macros.get(mid).map(|m| m.name.clone()).unwrap_or_default();
            self.macros_dir.join(format!("{}.json", safe_filename(&name, "Macro")))
        });
        self.files.insert(mid.to_string(), p.clone());
        p
    }

    pub fn save(&mut self, mid: &str) -> std::io::Result<()> {
        let p = self.path(mid);
        if let Some(d) = p.parent() {
            fs::create_dir_all(d)?;
        }
        let Some(m) = self.macros.get(mid) else { return Ok(()) };
        write_atomic(&p, &m.dump(Some(mid)))
    }

    pub fn new_id(&self) -> String {
        let base = format!("macro_{}", chrono::Local::now().format("%Y%m%d_%H%M%S"));
        let (mut mid, mut n) = (base.clone(), 2);
        while self.macros.contains_key(&mid) || self.files.contains_key(&mid) {
            mid = format!("{base}_{n}");
            n += 1;
        }
        mid
    }

    pub fn add(&mut self, m: Macro) -> std::io::Result<String> {
        let mid = self.new_id();
        self.macros.insert(mid.clone(), m);
        self.save(&mid)?;
        Ok(mid)
    }

    /// "Macro 1", "Macro 2"... the first not used.
    pub fn next_name(&self) -> String {
        let mut n = 1;
        loop {
            let name = trf("Macro {n}", &[("n", &n.to_string())]);
            if !self.macros.values().any(|m| m.name == name) {
                return name;
            }
            n += 1;
        }
    }

    /// Doesn't delete: moves the file to macros\trash.
    pub fn trash(&mut self, mid: &str) -> std::io::Result<()> {
        fs::create_dir_all(&self.trash_dir)?;
        if let Some(src) = self.files.get(mid).filter(|p| p.exists()) {
            let name = self.macros.get(mid).map_or_else(|| mid.to_string(), |m| safe_filename(&m.name, "Macro"));
            let base = format!("{name}__deleted_{}", chrono::Local::now().format("%Y%m%d_%H%M%S"));
            let (mut dst, mut n) = (self.trash_dir.join(format!("{base}.json")), 2);
            while dst.exists() {
                // two macros with the same name deleted in the same second
                dst = self.trash_dir.join(format!("{base} ({n}).json"));
                n += 1;
            }
            fs::rename(src, dst)?;
        }
        self.files.remove(mid);
        self.macros.remove(mid);
        self.order.retain(|m| m != mid);
        for (_, f) in &mut self.folders {
            f.items.retain(|m| m != mid);
        }
        Ok(())
    }
}

pub const TRASH_REMIND_COUNT: usize = 20; // remind to empty the trash with 20 macros or more...
pub const TRASH_REMIND_DAYS: f64 = 30.0; // ...or when the oldest is 30 days old
pub const TRASH_SNOOZE_DAYS: f64 = 14.0; // "Not now": asks again only after 14 days

/// Files in macros\trash: (path, deletion time in seconds since 1970).
pub fn trash_items(trash_dir: &Path) -> Vec<(PathBuf, f64)> {
    let Ok(rd) = fs::read_dir(trash_dir) else { return Vec::new() };
    rd.flatten()
        .filter(|e| e.path().is_file())
        .map(|e| {
            let t = e
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0.0, |d| d.as_secs_f64());
            (e.path(), t)
        })
        .collect()
}

/// Sends the files to the Windows Recycle Bin (they can be restored from there). True if it worked.
pub fn to_recycle_bin(paths: &[PathBuf]) -> bool {
    use windows_sys::Win32::UI::Shell::{SHFILEOPSTRUCTW, SHFileOperationW};
    let paths: Vec<PathBuf> = paths.iter().filter(|p| p.exists()).map(|p| std::path::absolute(p).unwrap_or_else(|_| p.clone())).collect();
    if paths.is_empty() {
        return true;
    }
    let mut buf: Vec<u16> = Vec::new();
    for p in &paths {
        buf.extend(p.to_string_lossy().encode_utf16());
        buf.push(0);
    }
    buf.push(0);
    // FO_DELETE = 3; FOF_ALLOWUNDO (Recycle Bin) | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI
    let mut op: SHFILEOPSTRUCTW = unsafe { std::mem::zeroed() };
    op.wFunc = 3;
    op.pFrom = buf.as_ptr();
    op.fFlags = (0x40 | 0x10 | 0x04 | 0x400) as _;
    // SAFETY: pFrom is a double-NUL-terminated list that lives for the call.
    let ok = unsafe { SHFileOperationW(&mut op) } == 0 && op.fAnyOperationsAborted == 0;
    ok && !paths.iter().any(|p| p.exists())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::macros::{Kind, Step};

    fn temp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ddmr_lib_{tag}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn safe_filename_rules() {
        assert_eq!(safe_filename("a/b:c?", "Macro"), "a_b_c_");
        assert_eq!(safe_filename("  name. . ", "Macro"), "name");
        assert_eq!(safe_filename("", "Macro"), "Macro");
        assert_eq!(safe_filename("con.txt", "Macro"), "_con.txt");
        assert_eq!(safe_filename("COM1", "Macro"), "_COM1");
        assert_eq!(safe_filename("com10", "Macro"), "com10");
    }

    #[test]
    fn same_name_in_trash_keeps_both() {
        let root = temp("trash2");
        let mut lib = Library::new(root.join("macros"), root.join("macros").join("trash"));
        let a = lib.add(Macro::new("Farm", vec![], None)).unwrap();
        let b = lib.add(Macro::new("Farm", vec![], None)).unwrap();
        lib.sync_files().unwrap();
        lib.trash(&a).unwrap();
        lib.trash(&b).unwrap(); // same second, same name: must not replace the first
        assert_eq!(trash_items(&root.join("macros").join("trash")).len(), 2);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn interrupted_sync_is_recovered_and_broken_files_are_kept() {
        let root = temp("moving");
        let dir = root.join("macros");
        let mut lib = Library::new(dir.clone(), dir.join("trash"));
        let a = lib.add(Macro::new("Farm", vec![], None)).unwrap();
        lib.sync_files().unwrap();
        // a sync that stopped half way left the file as .moving; a hand-edited file is broken
        fs::rename(dir.join("Farm.json"), dir.join("Farm.json.moving")).unwrap();
        fs::write(dir.join("Mine.json"), "{ broken").unwrap();
        let mut lib2 = Library::new(dir.clone(), dir.join("trash"));
        let errors = lib2.load_all();
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(lib2.macros.contains_key(&a) && dir.join("Farm.json").is_file());
        // a macro renamed to the broken file's name doesn't overwrite it
        lib2.macros.get_mut(&a).unwrap().name = "Mine".into();
        lib2.sync_files().unwrap();
        assert_eq!(fs::read_to_string(dir.join("Mine.json")).unwrap(), "{ broken");
        assert!(dir.join("Mine (2).json").is_file());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn files_follow_names_and_folders() {
        let root = temp("sync");
        let mut lib = Library::new(root.join("macros"), root.join("macros").join("trash"));
        let a = lib.add(Macro::new("Farm", vec![Step::new(0, Kind::Wait)], None)).unwrap();
        let b = lib.add(Macro::new("Farm", vec![], None)).unwrap();
        lib.sync_files().unwrap();
        assert!(root.join("macros").join("Farm.json").is_file());
        assert!(root.join("macros").join("Farm (2).json").is_file());
        let f = lib.new_folder("Jogo: X");
        lib.place(&b, Some(&f), None);
        lib.sync_files().unwrap();
        assert!(root.join("macros").join("Jogo_ X").join("Farm.json").is_file());
        // reopen: ids come from inside the files, and the disk layout is adopted
        let mut lib2 = Library::new(root.join("macros"), root.join("macros").join("trash"));
        assert!(lib2.load_all().is_empty());
        lib2.adopt_disk_layout(true);
        assert!(lib2.macros.contains_key(&a) && lib2.macros.contains_key(&b));
        assert_eq!(lib2.folders.len(), 1);
        assert_eq!(lib2.folder_of(&b), Some(lib2.folders[0].0.clone()));
        lib2.trash(&a).unwrap();
        assert_eq!(trash_items(&root.join("macros").join("trash")).len(), 1);
        assert!(!lib2.macros.contains_key(&a));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn layout_and_place() {
        let mut lib = Library::default();
        for id in ["a", "b", "c"] {
            lib.macros.insert(id.into(), Macro::new(id, vec![], None));
        }
        let f = lib.new_folder("F");
        lib.order = vec!["c".into(), f.clone()];
        assert_eq!(lib.layout(), vec![Entry::Macro("c".into()), Entry::Folder(f.clone(), vec![]), Entry::Macro("a".into()), Entry::Macro("b".into())]);
        lib.place("a", Some(&f), None);
        lib.place("b", None, Some("a"));
        assert_eq!(lib.layout(), vec![Entry::Macro("c".into()), Entry::Folder(f.clone(), vec!["a".into(), "b".into()])]);
        assert_eq!(lib.ids(), vec!["c", "a", "b"]);
        lib.remove_folder(&f);
        assert_eq!(lib.ids(), vec!["c", "a", "b"]);
        assert!(lib.folders.is_empty());
        assert_eq!(lib.folder_name(None), tr("Nova pasta"));
    }
}
