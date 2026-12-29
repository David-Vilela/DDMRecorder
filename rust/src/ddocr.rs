//! DDOCR: reads text on the screen with Tesseract 5 (open source, Apache-2.0), called straight through
//! its DLL. The language follows the app: English -> eng, Portuguese -> por.
//!
//! It is a separate extension in the `ddocr` folder next to the .exe, downloaded only by those who
//! want to read the screen: `ddocr\tesseract` (DLLs), `ddocr\tessdata` (languages) and
//! `ddocr\profiles` (what the user taught, per game). The Python version also shipped numpy in
//! `ddocr\python`; this version doesn't need it.

use std::collections::HashMap;
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use crate::i18n::{Lang, tr, trf};
use crate::imaging::{self, GlyphFeatures, Prep, Sample};
use crate::paths::{base_dir, log_error};
use crate::text::{fold_text, text_similarity};
use crate::win::Bgra;

pub const DIGIT_CHARS: &str = "0123456789/.,:%-";
pub const MAX_TEXT: usize = 200;
pub const MAX_SAMPLES: usize = 30;
pub const DDOCR_URL: &str = "https://github.com/David-Vilela/DDMRecorder/releases/download/ddocr-v1";
/// SHA-256 of the packages published at DDOCR_URL. A zip replaced on GitHub? Change it here and in Python.
pub const DDOCR_SHA256: [(&str, &str); 3] = [
    ("base", "46803a0ab30b402848f9d439bbdd85756d4fa1c5b11958e1a04621c06ddd2bff"),
    ("eng", "c70b9b52c050330f6d306facd3c6279f37426702fbebcfe9ba9778ddbd796bae"),
    ("por", "8e66f1a29fc507380fc4062539798183315a6928dfc3087ab3779febf9f27bbc"),
];
/// Download order in the window.
pub const DDOCR_LANGS: [(&str, &str); 2] = [("eng", "Inglês"), ("por", "Português")];

pub fn ocr_dir() -> PathBuf {
    base_dir().join("ddocr")
}

pub fn tessdata_dir() -> PathBuf {
    ocr_dir().join("tessdata")
}

/// The Tesseract language of the app's language.
pub fn ocr_language() -> &'static str {
    match crate::i18n::lang() {
        Lang::Pt => "por",
        Lang::En => "eng",
    }
}

/// libtesseract-5.dll: first the copy that travels with the app, then a Windows install.
pub fn find_tesseract_dll() -> Option<PathBuf> {
    let pf = std::env::var("ProgramFiles").unwrap_or_else(|_| r"C:\Program Files".into());
    let local = std::env::var("LOCALAPPDATA").unwrap_or_default();
    [ocr_dir().join("tesseract"), Path::new(&pf).join("Tesseract-OCR"), Path::new(&local).join("Programs").join("Tesseract-OCR")]
        .into_iter()
        .map(|d| d.join("libtesseract-5.dll"))
        .find(|p| p.is_file())
}

/// What of the DDOCR is on the PC: (base, installed languages).
pub fn ddocr_status() -> (bool, Vec<&'static str>) {
    let langs = DDOCR_LANGS
        .iter()
        .map(|(c, _)| *c)
        .filter(|c| tessdata_dir().join(format!("{c}.traineddata")).is_file())
        .collect();
    (find_tesseract_dll().is_some(), langs)
}

/// Size of each package (bytes), from the `ddocr\packages.json` the build writes.
pub fn ddocr_sizes() -> HashMap<&'static str, u64> {
    let mut out: HashMap<&'static str, u64> = [("base", 19_700_000), ("eng", 2_000_000), ("por", 1_000_000)].into();
    let mut p = ocr_dir().join("packages.json");
    if !p.is_file() {
        p = base_dir().join("ddocr_packages.json"); // old place
    }
    if let Some(d) = fs::read_to_string(p).ok().and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok()) {
        for (k, v) in out.iter_mut() {
            if let Some(n) = d.get(*k).and_then(serde_json::Value::as_u64).filter(|n| *n > 0) {
                *v = n;
            }
        }
    }
    out
}

pub fn fmt_mb(n: u64) -> String {
    format!("{} MB", ((n as f64 / 1e6).round_ties_even() as u64).max(1))
}

/// Extracts the zip into dest without letting any file leave that folder.
pub fn extract_zip_safe(path: &Path, dest: &Path) -> Result<(), String> {
    let f = fs::File::open(path).map_err(|e| e.to_string())?;
    let mut z = zip::ZipArchive::new(f).map_err(|e| e.to_string())?;
    for i in 0..z.len() {
        let mut entry = z.by_index(i).map_err(|e| e.to_string())?;
        let Some(rel) = entry.enclosed_name() else {
            return Err(trf("arquivo suspeito no pacote: {n}", &[("n", &entry.name_raw().iter().map(|&b| b as char).collect::<String>())]));
        };
        let target = dest.join(rel);
        if entry.is_dir() {
            fs::create_dir_all(&target).map_err(|e| e.to_string())?;
            continue;
        }
        if let Some(dir) = target.parent() {
            fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let mut out = fs::File::create(&target).map_err(|e| e.to_string())?;
        std::io::copy(&mut entry, &mut out).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// How a download ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DownloadEnd {
    Ok,
    Stopped,
    Failed(String),
}

/// Progress shared between the download thread and the window.
#[derive(Default)]
pub struct DownloadProgress {
    pub done: AtomicU64,
    pub stop: AtomicBool,
    pub end: Mutex<Option<DownloadEnd>>,
}

/// SHA-256 of a file, in lowercase hex (Windows' own BCrypt; the packages are at most ~20 MB).
pub fn file_sha256(path: &Path) -> Result<String, String> {
    use windows_sys::Win32::Security::Cryptography::{BCRYPT_SHA256_ALG_HANDLE, BCryptHash};
    let data = fs::read(path).map_err(|e| e.to_string())?;
    let len = u32::try_from(data.len()).map_err(|_| "file too big".to_string())?;
    let mut out = [0u8; 32];
    // SAFETY: the pointers and lengths are of the two live buffers above; the pseudo-handle needs no open.
    let st = unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, std::ptr::null(), 0, data.as_ptr(), len, out.as_mut_ptr(), 32) };
    if st != 0 {
        return Err(format!("BCryptHash 0x{st:08X}"));
    }
    Ok(out.iter().map(|b| format!("{b:02x}")).collect())
}

/// Downloads `ddocr-<pkg>.zip` from the release page and unpacks each into the ddocr folder.
pub fn download_packages(pkgs: &[String], prog: &DownloadProgress) {
    let mut tmp: Option<PathBuf> = None;
    let result = (|| -> Result<(), DownloadEnd> {
        let dir = ocr_dir();
        fs::create_dir_all(&dir).map_err(|e| DownloadEnd::Failed(e.to_string()))?;
        let net = Http::open().map_err(DownloadEnd::Failed)?;
        for p in pkgs {
            let url = format!("{}/ddocr-{p}.zip", DDOCR_URL.trim_end_matches('/'));
            let path = dir.join(format!("_downloading-{p}.zip"));
            tmp = Some(path.clone());
            let mut reader = net.get(&url).map_err(DownloadEnd::Failed)?;
            let mut out = fs::File::create(&path).map_err(|e| DownloadEnd::Failed(e.to_string()))?;
            let mut buf = vec![0u8; 256 * 1024];
            loop {
                if prog.stop.load(Ordering::Relaxed) {
                    return Err(DownloadEnd::Stopped);
                }
                let n = reader.read(&mut buf).map_err(|e| DownloadEnd::Failed(e.to_string()))?;
                if n == 0 {
                    break;
                }
                std::io::Write::write_all(&mut out, &buf[..n]).map_err(|e| DownloadEnd::Failed(e.to_string()))?;
                prog.done.fetch_add(n as u64, Ordering::Relaxed);
            }
            drop(out);
            let want = DDOCR_SHA256.iter().find(|(k, _)| k == p).map(|(_, h)| *h);
            if file_sha256(&path).map_err(DownloadEnd::Failed)?.as_str() != want.unwrap_or("") {
                // corrupted or replaced file: not installed
                return Err(DownloadEnd::Failed(trf("O arquivo baixado é diferente do publicado (ddocr-{p}.zip). Nada foi instalado. Tente de novo mais tarde.", &[("p", p)])));
            }
            extract_zip_safe(&path, &dir).map_err(DownloadEnd::Failed)?;
            let _ = fs::remove_file(&path);
            tmp = None;
        }
        Ok(())
    })();
    if let Some(t) = tmp {
        let _ = fs::remove_file(t);
    }
    let end = match result {
        Ok(()) => DownloadEnd::Ok,
        Err(e) => {
            if let DownloadEnd::Failed(msg) = &e {
                log_error("baixar DDOCR", msg);
            }
            e
        }
    };
    *prog.end.lock().unwrap_or_else(|e| e.into_inner()) = Some(end);
}

/// Minimal HTTPS GET through WinINet (part of Windows: no TLS library to ship or compile).
struct Http(*mut c_void);

struct HttpBody(*mut c_void);

impl Http {
    fn open() -> Result<Http, String> {
        use windows_sys::Win32::Networking::WinInet::InternetOpenW;
        let agent = crate::win::wide(&format!("DDMRecorder/{}", env!("CARGO_PKG_VERSION")));
        // SAFETY: plain call; the agent string lives for the call. 0 = INTERNET_OPEN_TYPE_PRECONFIG.
        let h = unsafe { InternetOpenW(agent.as_ptr(), 0, std::ptr::null(), std::ptr::null(), 0) };
        if h.is_null() { Err(last_os_error()) } else { Ok(Http(h)) }
    }

    fn get(&self, url: &str) -> Result<HttpBody, String> {
        use windows_sys::Win32::Networking::WinInet::{HttpQueryInfoW, InternetOpenUrlW};
        let u = crate::win::wide(url);
        // INTERNET_FLAG_RELOAD | INTERNET_FLAG_NO_CACHE_WRITE
        // SAFETY: self.0 is a live session handle; u lives for the call.
        let h = unsafe { InternetOpenUrlW(self.0, u.as_ptr(), std::ptr::null(), 0, 0x8000_0000 | 0x0400_0000, 0) };
        if h.is_null() {
            return Err(last_os_error());
        }
        let body = HttpBody(h);
        let (mut code, mut len) = (0u32, 4u32);
        // HTTP_QUERY_STATUS_CODE | HTTP_QUERY_FLAG_NUMBER
        // SAFETY: code/len are valid for writes of 4 bytes.
        let ok = unsafe { HttpQueryInfoW(h, 19 | 0x2000_0000, (&raw mut code).cast(), &mut len, std::ptr::null_mut()) };
        if ok != 0 && code >= 400 {
            return Err(format!("HTTP {code}: {url}"));
        }
        Ok(body)
    }
}

impl Read for HttpBody {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        use windows_sys::Win32::Networking::WinInet::InternetReadFile;
        let mut n = 0u32;
        let want = u32::try_from(buf.len()).unwrap_or(u32::MAX);
        // SAFETY: buf is valid for `want` bytes; n receives the count.
        if unsafe { InternetReadFile(self.0, buf.as_mut_ptr().cast(), want, &mut n) } == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(n as usize)
    }
}

impl Drop for Http {
    fn drop(&mut self) {
        // SAFETY: the handle came from InternetOpenW and is closed once.
        unsafe { windows_sys::Win32::Networking::WinInet::InternetCloseHandle(self.0) };
    }
}

impl Drop for HttpBody {
    fn drop(&mut self) {
        // SAFETY: the handle came from InternetOpenUrlW and is closed once.
        unsafe { windows_sys::Win32::Networking::WinInet::InternetCloseHandle(self.0) };
    }
}

fn last_os_error() -> String {
    std::io::Error::last_os_error().to_string()
}

// ------------------------------------------------------------------ Tesseract DLL

type FnCreate = unsafe extern "C" fn() -> *mut c_void;
type FnInit3 = unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char) -> c_int;
type FnSetPsm = unsafe extern "C" fn(*mut c_void, c_int);
type FnSetVar = unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char) -> c_int;
type FnSetImage = unsafe extern "C" fn(*mut c_void, *const u8, c_int, c_int, c_int, c_int);
type FnSetRes = unsafe extern "C" fn(*mut c_void, c_int);
type FnGetText = unsafe extern "C" fn(*mut c_void) -> *mut c_char;
type FnDeleteText = unsafe extern "C" fn(*mut c_char);
type FnApi = unsafe extern "C" fn(*mut c_void);

struct TessLib {
    create: FnCreate,
    init3: FnInit3,
    set_psm: FnSetPsm,
    set_var: FnSetVar,
    set_image: FnSetImage,
    set_res: FnSetRes,
    get_text: FnGetText,
    delete_text: FnDeleteText,
    clear: FnApi,
    end: FnApi,
    delete: FnApi,
}

impl TessLib {
    fn load(dll: &Path) -> Result<TessLib, String> {
        use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW};
        let w = crate::win::wide(&dll.to_string_lossy());
        // SAFETY: a valid wide path; flags make Windows look for libtesseract's own DLLs in its folder.
        let h = unsafe { LoadLibraryExW(w.as_ptr(), std::ptr::null_mut(), 0x0000_1000 | 0x0000_0100) };
        if h.is_null() {
            return Err(std::io::Error::last_os_error().to_string());
        }
        // The library stays loaded for the life of the program (it is never freed), so the
        // function pointers below stay valid.
        macro_rules! sym {
            ($name:literal, $t:ty) => {{
                // SAFETY: the module is loaded; the name is NUL-terminated.
                let p = unsafe { GetProcAddress(h, concat!($name, "\0").as_ptr()) };
                // SAFETY: the Tesseract C API exports this function with this signature.
                unsafe { std::mem::transmute::<unsafe extern "system" fn() -> isize, $t>(p.ok_or_else(|| format!("{} não encontrado", $name))?) }
            }};
        }
        Ok(TessLib {
            create: sym!("TessBaseAPICreate", FnCreate),
            init3: sym!("TessBaseAPIInit3", FnInit3),
            set_psm: sym!("TessBaseAPISetPageSegMode", FnSetPsm),
            set_var: sym!("TessBaseAPISetVariable", FnSetVar),
            set_image: sym!("TessBaseAPISetImage", FnSetImage),
            set_res: sym!("TessBaseAPISetSourceResolution", FnSetRes),
            get_text: sym!("TessBaseAPIGetUTF8Text", FnGetText),
            delete_text: sym!("TessDeleteText", FnDeleteText),
            clear: sym!("TessBaseAPIClear", FnApi),
            end: sym!("TessBaseAPIEnd", FnApi),
            delete: sym!("TessBaseAPIDelete", FnApi),
        })
    }
}

struct Tess {
    lib: Option<TessLib>,
    api: *mut c_void,
    api_lang: &'static str,
}

// SAFETY: the API handle is only used while holding the Ocr mutex, one thread at a time.
unsafe impl Send for Tess {}

impl Tess {
    fn end_api(&mut self) {
        if let (Some(lib), false) = (&self.lib, self.api.is_null()) {
            // SAFETY: api came from create() and is ended once.
            unsafe {
                (lib.end)(self.api);
                (lib.delete)(self.api);
            }
        }
        self.api = std::ptr::null_mut();
        self.api_lang = "";
    }
}

/// The OCR engine (Tesseract). `read*` returns the text (lines split by \n) or None, and
/// [`Ocr::error`] says why.
pub struct Ocr {
    tess: Mutex<Tess>,
    error: Mutex<String>,
}

pub fn not_installed_msg() -> String {
    tr("o DDOCR não está instalado (Opções > Gravação > Baixar o DDOCR)")
}

impl Default for Ocr {
    fn default() -> Self {
        Ocr { tess: Mutex::new(Tess { lib: None, api: std::ptr::null_mut(), api_lang: "" }), error: Mutex::new(String::new()) }
    }
}

impl Ocr {
    pub fn error(&self) -> String {
        self.error.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn set_error(&self, msg: String) {
        *self.error.lock().unwrap_or_else(|e| e.into_inner()) = msg;
    }

    fn load(&self, t: &mut Tess) -> bool {
        let lang = ocr_language();
        if !t.api.is_null() && t.api_lang == lang {
            return true;
        }
        let data = tessdata_dir();
        if !data.join(format!("{lang}.traineddata")).is_file() {
            self.set_error(trf("falta a base do idioma {lang} em ddocr\\tessdata", &[("lang", lang)]));
            return false;
        }
        if t.lib.is_none() {
            let Some(dll) = find_tesseract_dll() else {
                self.set_error(not_installed_msg());
                return false;
            };
            match TessLib::load(&dll) {
                Ok(l) => t.lib = Some(l),
                Err(e) => {
                    self.set_error(trf("não consegui carregar o Tesseract: {e}", &[("e", &e)]));
                    return false;
                }
            }
        }
        t.end_api();
        let Some(lib) = &t.lib else { return false };
        let path = CString::new(data.to_string_lossy().as_bytes()).unwrap_or_default();
        let lang_c = CString::new(lang).unwrap_or_default();
        // SAFETY: valid NUL-terminated strings; api is deleted on failure.
        unsafe {
            let api = (lib.create)();
            if (lib.init3)(api, path.as_ptr(), lang_c.as_ptr()) != 0 {
                (lib.delete)(api);
                self.set_error(trf("o Tesseract não abriu a base {lang}", &[("lang", lang)]));
                return false;
            }
            (lib.set_var)(api, c"debug_file".as_ptr(), c"NUL".as_ptr());
            t.api = api;
        }
        t.api_lang = lang;
        self.set_error(String::new());
        true
    }

    /// Opens the engine in the background (e.g. while a macro starts).
    pub fn warm_up(self: &Arc<Self>) {
        let me = Arc::clone(self);
        let _ = std::thread::Builder::new().name("ddocr".into()).spawn(move || {
            let mut t = me.tess.lock().unwrap_or_else(|e| e.into_inner());
            me.load(&mut t);
        });
    }

    /// Text read by Tesseract (no profile = automatic preparation). digits = only 0-9 / . , : % -.
    pub fn read_bgra(&self, img: &Bgra, prep: &Prep, digits: bool) -> Option<String> {
        let mut t = self.tess.lock().unwrap_or_else(|e| e.into_inner());
        if !self.load(&mut t) {
            return None;
        }
        let (px, w, h) = imaging::prepare_for_ocr(img, prep);
        let lib = t.lib.as_ref()?;
        let api = t.api;
        let psm = prep.psm.filter(|&p| p != 0).unwrap_or(if img.h < 34 { 7 } else { 6 });
        let wl = if digits { CString::new(DIGIT_CHARS).unwrap_or_default() } else { CString::default() };
        // SAFETY: px holds w*h bytes of 8-bit grey (1 byte per pixel, w bytes per line), alive for
        // the whole call; the returned text is freed with TessDeleteText.
        let txt = unsafe {
            (lib.set_psm)(api, psm as c_int);
            (lib.set_var)(api, c"tessedit_char_whitelist".as_ptr(), wl.as_ptr());
            (lib.set_image)(api, px.as_ptr(), w as c_int, h as c_int, 1, w as c_int);
            (lib.set_res)(api, 300);
            let p = (lib.get_text)(api);
            let s = if p.is_null() { String::new() } else { CStr::from_ptr(p).to_string_lossy().into_owned() };
            if !p.is_null() {
                (lib.delete_text)(p);
            }
            (lib.clear)(api);
            s
        };
        self.set_error(String::new());
        Some(txt.lines().map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>().join("\n"))
    }

    /// Full reading: the game's font (if the profile learned one), else Tesseract with the profile's
    /// preparation; then fixes words using the game's words.
    pub fn read(&self, img: &Bgra, prof: Option<&Profile>, digits: bool) -> Option<String> {
        let mut txt = None;
        if let Some(p) = prof
            && let Some(font) = p.font.as_ref().filter(|f| !f.glyphs.is_empty()) {
                txt = imaging::font_read(img, &p.prep, &font.glyphs, &p.junk);
            }
        let txt = match txt {
            Some(t) => t,
            None => {
                let erased = prof.filter(|p| !p.junk.is_empty()).and_then(|p| imaging::erase_junk(img, &p.prep, &p.junk));
                let prep = prof.map(|p| p.prep.clone()).unwrap_or_default();
                self.read_bgra(erased.as_ref().unwrap_or(img), &prep, digits)?
            }
        };
        let txt = imaging::apply_drop(&txt, prof.map(|p| p.drop.as_slice()).unwrap_or(&[]));
        if digits {
            let kept: String = txt.chars().filter(|c| DIGIT_CHARS.contains(*c) || c.is_whitespace()).collect();
            return Some(kept.split_whitespace().collect::<Vec<_>>().join(" "));
        }
        Some(crate::text::correct_words(&txt, prof.map(|p| p.words.as_slice()).unwrap_or(&[])))
    }

    /// Text of a screen region. None = couldn't read.
    pub fn read_region(&self, r: &Region, prof: Option<&Profile>, digits: bool) -> Option<String> {
        let Some(img) = crate::win::grab_region(r.x, r.y, r.w, r.h) else {
            self.set_error(tr("não consegui ler essa região da tela"));
            return None;
        };
        self.read(&img, prof, digits)
    }

    pub fn close(&self) {
        self.tess.lock().unwrap_or_else(|e| e.into_inner()).end_api();
    }
}

/// A screen rectangle (w/h 0 = not chosen yet).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Region {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Region {
    pub fn chosen(&self) -> bool {
        self.w > 0 && self.h > 0
    }
}

// ------------------------------------------------------------------ profiles

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Font {
    pub glyphs: Vec<GlyphFeatures>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SampleRef {
    pub file: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Report {
    pub n: usize,
    pub before: usize,
    pub after: usize,
    pub prep: String,
    pub font: String,
    #[serde(default)]
    pub date: String,
}

/// A DDOCR profile: what the user taught for one game.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Profile {
    pub name: String,
    #[serde(default)]
    pub color: Option<String>,
    #[serde(default)]
    pub prep: Prep,
    #[serde(default)]
    pub font: Option<Font>,
    #[serde(default)]
    pub words: Vec<String>,
    #[serde(default)]
    pub samples: Vec<SampleRef>,
    #[serde(default)]
    pub report: Option<Report>,
    #[serde(default)]
    pub junk: Vec<GlyphFeatures>,
    #[serde(default)]
    pub drop: Vec<String>,
}

impl Profile {
    pub fn new(name: &str) -> Profile {
        Profile {
            name: name.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(40).collect(),
            color: None,
            prep: Prep::default(),
            font: None,
            words: Vec::new(),
            samples: Vec::new(),
            report: None,
            junk: Vec::new(),
            drop: Vec::new(),
        }
    }
}

/// File name of a profile: ASCII letters, digits, - and _, at most 40.
pub fn profile_slug(name: &str) -> String {
    use unicode_normalization::UnicodeNormalization;
    let ascii: String = name.nfkd().filter(char::is_ascii).collect();
    let kept: String = ascii.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | ' ')).collect();
    let s: String = kept.split_whitespace().collect::<Vec<_>>().join("_").chars().take(40).collect();
    if s.is_empty() { "perfil".into() } else { s }
}

/// Profiles on disk, kept in memory while their file doesn't change.
pub struct Profiles {
    pub dir: PathBuf,
    cache: Mutex<HashMap<PathBuf, (SystemTime, Arc<Profile>)>>,
}

impl Profiles {
    pub fn new(dir: PathBuf) -> Profiles {
        Profiles { dir, cache: Mutex::new(HashMap::new()) }
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.dir.join(format!("{}.json", profile_slug(name)))
    }

    pub fn sample_dir(&self, prof: &Profile) -> PathBuf {
        self.dir.join(profile_slug(&prof.name))
    }

    /// A profile by name (None = Default, or it doesn't exist).
    pub fn load(&self, name: &str) -> Option<Arc<Profile>> {
        if name.is_empty() {
            return None;
        }
        let p = self.path(name);
        let mt = fs::metadata(&p).and_then(|m| m.modified()).ok()?;
        let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((t, prof)) = cache.get(&p)
            && *t == mt {
                return Some(Arc::clone(prof));
            }
        let parsed = fs::read_to_string(&p)
            .map_err(|e| e.to_string())
            .and_then(|s| serde_json::from_str::<Profile>(&s).map_err(|e| e.to_string()));
        match parsed {
            Ok(mut prof) => {
                if prof.name.is_empty() {
                    prof.name = Profile::new(name).name;
                }
                let prof = Arc::new(prof);
                cache.insert(p, (mt, Arc::clone(&prof)));
                Some(prof)
            }
            Err(e) => {
                log_error(&format!("perfil {name}"), &e);
                None
            }
        }
    }

    pub fn save(&self, prof: &Profile) -> std::io::Result<()> {
        fs::create_dir_all(&self.dir)?;
        let p = self.path(&prof.name);
        let mut buf = Vec::new();
        let fmt = serde_json::ser::PrettyFormatter::with_indent(b" ");
        let mut ser = serde_json::Serializer::with_formatter(&mut buf, fmt);
        prof.serialize(&mut ser).map_err(std::io::Error::other)?;
        crate::paths::write_atomic(&p, &String::from_utf8_lossy(&buf))?;
        self.cache.lock().unwrap_or_else(|e| e.into_inner()).remove(&p);
        Ok(())
    }

    /// Names of the saved profiles (alphabetical, ignoring case).
    pub fn list(&self) -> Vec<String> {
        let Ok(rd) = fs::read_dir(&self.dir) else { return Vec::new() };
        let mut files: Vec<PathBuf> =
            rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "json")).collect();
        files.sort();
        let mut names: Vec<String> = files
            .iter()
            .filter_map(|p| fs::read_to_string(p).ok())
            .filter_map(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
            .filter_map(|v| v.get("name").and_then(|n| n.as_str()).filter(|n| !n.is_empty()).map(String::from))
            .collect();
        names.sort_by_key(|n| n.to_lowercase());
        names
    }

    /// Saves a sample (print + right text + what the DDOCR had read) in the profile; returns the file.
    pub fn add_sample(&self, prof: &mut Profile, img: &Bgra, text: &str, read: Option<&str>) -> std::io::Result<String> {
        let d = self.sample_dir(prof);
        fs::create_dir_all(&d)?;
        let mut n = 1;
        while prof.samples.iter().any(|s| s.file == format!("{n}.png")) || d.join(format!("{n}.png")).exists() {
            n += 1;
        }
        let file = format!("{n}.png");
        png_write(&d.join(&file), img)?;
        prof.samples.push(SampleRef {
            file: file.clone(),
            text: text.trim().chars().take(MAX_TEXT).collect(),
            read: read.map(|r| r.trim().chars().take(MAX_TEXT).collect()),
        });
        let extra = prof.samples.len().saturating_sub(MAX_SAMPLES);
        prof.samples.drain(..extra);
        Ok(file)
    }

    /// The samples that still exist on disk.
    pub fn samples(&self, prof: &Profile) -> Vec<Sample> {
        prof.samples
            .iter()
            .filter_map(|s| match png_read(&self.sample_dir(prof).join(&s.file)) {
                Ok(img) => Some(Sample { img, text: s.text.clone(), read: s.read.clone() }),
                Err(e) => {
                    log_error(&format!("amostra {}", s.file), &e);
                    None
                }
            })
            .collect()
    }
}

/// Writes BGRA as an RGB PNG.
pub fn png_write(path: &Path, img: &Bgra) -> std::io::Result<()> {
    let f = std::io::BufWriter::new(fs::File::create(path)?);
    let mut enc = png::Encoder::new(f, img.w as u32, img.h as u32);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    let mut wr = enc.write_header().map_err(std::io::Error::other)?;
    let rgb: Vec<u8> = img.px.as_chunks::<4>().0.iter().flat_map(|p| [p[2], p[1], p[0]]).collect();
    wr.write_image_data(&rgb).map_err(std::io::Error::other)
}

/// 8-bit RGB/RGBA PNG -> BGRA.
pub fn png_read(path: &Path) -> Result<Bgra, String> {
    let dec = png::Decoder::new(std::io::BufReader::new(fs::File::open(path).map_err(|e| e.to_string())?));
    let mut r = dec.read_info().map_err(|e| e.to_string())?;
    let mut buf = vec![0; r.output_buffer_size().ok_or("PNG grande demais")?];
    let info = r.next_frame(&mut buf).map_err(|e| e.to_string())?;
    let bpp = match (info.color_type, info.bit_depth) {
        (png::ColorType::Rgb, png::BitDepth::Eight) => 3,
        (png::ColorType::Rgba, png::BitDepth::Eight) => 4,
        _ => return Err("PNG não suportado".into()),
    };
    let (w, h) = (info.width as usize, info.height as usize);
    let mut px = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        let row = &buf[y * info.line_size..y * info.line_size + w * bpp];
        for p in row.chunks_exact(bpp) {
            px.extend_from_slice(&[p[2], p[1], p[0], 255]);
        }
    }
    Ok(Bgra { w, h, px })
}

pub fn prep_summary(prep: &Prep) -> String {
    let mut parts = Vec::new();
    if let Some(c) = prep.color.as_deref().filter(|c| !c.is_empty()) {
        parts.push(trf("só a cor {c} (tol. {t})", &[("c", c), ("t", &prep.tol.unwrap_or(40).to_string())]));
    } else if prep.bin == Some(true) {
        parts.push(tr("preto e branco"));
    } else {
        parts.push(tr("cinza com contraste"));
    }
    parts.push(match prep.k.filter(|&k| k != 0) {
        Some(k) => trf("aumento {k}×", &[("k", &k.to_string())]),
        None => tr("aumento automático"),
    });
    parts.push(match prep.psm {
        Some(7) => tr("uma linha"),
        Some(6) => tr("bloco de texto"),
        Some(8) => tr("uma palavra"),
        Some(13) => tr("linha crua"),
        _ => tr("linhas automáticas"),
    });
    parts.join(", ")
}

fn prep_candidates(prof: &Profile, samples: &[Sample]) -> Vec<Prep> {
    let mut cands = vec![Prep::default()];
    for b in [false, true] {
        for k in [0, 2, 4] {
            for p in [0, 7, 8, 13] {
                if b || k != 0 || p != 0 {
                    cands.push(Prep { bin: Some(b), k: Some(k), psm: Some(p), ..Prep::default() });
                }
            }
        }
    }
    let fixed = prof.color.clone().filter(|c| !c.is_empty());
    let colors = match &fixed {
        Some(c) => vec![c.clone()],
        None => imaging::sample_colors(samples, 4),
    };
    let tols: &[i64] = if fixed.is_some() { &[24, 48, 80] } else { &[32, 64] };
    for col in colors {
        for &t in tols {
            for k in [0, 3] {
                for p in [0, 7, 8] {
                    cands.push(Prep { color: Some(col.clone()), tol: Some(t), k: Some(k), psm: Some(p), bin: None });
                }
            }
        }
    }
    cands
}

/// Something that reads text with a preparation (the real engine, or a fake in tests).
pub trait Reader: Sync {
    fn read_bgra(&self, img: &Bgra, prep: &Prep, digits: bool) -> Option<String>;
    fn read(&self, img: &Bgra, prof: Option<&Profile>, digits: bool) -> Option<String>;
}

impl Reader for Ocr {
    fn read_bgra(&self, img: &Bgra, prep: &Prep, digits: bool) -> Option<String> {
        Ocr::read_bgra(self, img, prep, digits)
    }
    fn read(&self, img: &Bgra, prof: Option<&Profile>, digits: bool) -> Option<String> {
        Ocr::read(self, img, prof, digits)
    }
}

/// Finds the preparation that best reads the samples, learns the game's font and words. Changes
/// prof and returns the report (exact hits before and after).
pub fn train_profile(
    prof: &mut Profile,
    samples: &[Sample],
    ocr: &dyn Reader,
    progress: &dyn Fn(usize, usize),
    stop: &AtomicBool,
) -> Result<Report, String> {
    let n = samples.len();
    if n == 0 {
        return Err(tr("O perfil não tem amostras. Ensine pelo menos uma (print + texto certo)."));
    }
    let (_, drop) = imaging::learn_junk(samples, &Prep::default()); // deleted words (doesn't depend on the prep)
    let score = |prep: &Prep| {
        let (mut tot, mut ok) = (0.0, 0usize);
        for s in samples {
            let got = imaging::apply_drop(&ocr.read_bgra(&s.img, prep, false).unwrap_or_default(), &drop);
            tot += text_similarity(&got, &s.text);
            ok += usize::from(fold_text(&got) == fold_text(&s.text));
        }
        (tot, ok)
    };
    let cands = prep_candidates(prof, samples);
    let before = score(&Prep::default());
    let mut best = (before.0, before.1, Prep::default());
    for (i, prep) in cands.iter().enumerate().skip(1) {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        progress(i, cands.len());
        if best.1 == n {
            break;
        }
        let sc = score(prep);
        if sc.1 > best.1 || (sc.1 == best.1 && sc.0 > best.0 + 1e-6) {
            best = (sc.0, sc.1, prep.clone());
        }
    }
    prof.prep = best.2;
    let (junk, drop) = imaging::learn_junk(samples, &prof.prep);
    prof.junk = junk;
    prof.drop = drop;
    let font = imaging::learn_font(samples, &prof.prep, &prof.junk);
    let font_ok = font.as_ref().map_or(0, |f| {
        samples
            .iter()
            .filter(|s| fold_text(&imaging::font_read(&s.img, &prof.prep, f, &prof.junk).unwrap_or_default()) == fold_text(&s.text))
            .count()
    });
    prof.font = font.filter(|_| font_ok >= best.1.max(1)).map(|glyphs| Font { glyphs });
    let mut words: Vec<(String, String)> = prof.words.iter().map(|w| (w.to_lowercase(), w.clone())).collect();
    static WORD: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let re = WORD.get_or_init(|| regex::Regex::new(r"[^\W\d_]{3,}").unwrap());
    for s in samples {
        for m in re.find_iter(&s.text) {
            let k = m.as_str().to_lowercase();
            if !words.iter().any(|(x, _)| *x == k) {
                words.push((k, m.as_str().to_string()));
            }
        }
    }
    let mut list: Vec<String> = words.into_iter().map(|(_, w)| w).collect();
    list.sort_by_key(|w| w.to_lowercase());
    list.truncate(500);
    prof.words = list;
    let after = samples
        .iter()
        .filter(|s| fold_text(&ocr.read(&s.img, Some(prof), false).unwrap_or_default()) == fold_text(&s.text))
        .count();
    let mut letters: Vec<String> = prof.font.as_ref().map(|f| f.glyphs.iter().map(|g| g.ch.clone()).collect()).unwrap_or_default();
    letters.sort();
    letters.dedup();
    let report = Report {
        n,
        before: before.1,
        after,
        prep: prep_summary(&prof.prep),
        font: letters.concat(),
        date: chrono::Local::now().format("%Y-%m-%dT%H:%M:%S").to_string(),
    };
    prof.report = Some(report.clone());
    Ok(report)
}

pub fn training_report(rep: Option<&Report>) -> String {
    let Some(rep) = rep else { return String::new() };
    let letters = if rep.font.is_empty() { tr("nenhuma (as letras não ficaram separadas)") } else { rep.font.clone() };
    trf(
        "Amostras: {n}. Lidas certas antes do treino: {b} de {n}; agora: {a} de {n}.\nJeito de ler escolhido: {prep}.\nLetras da fonte do jogo: {f}",
        &[("n", &rep.n.to_string()), ("b", &rep.before.to_string()), ("a", &rep.after.to_string()), ("prep", &rep.prep), ("f", &letters)],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_matches_known_values() {
        let p = std::env::temp_dir().join(format!("ddmr_sha_{}.txt", std::process::id()));
        fs::write(&p, b"abc").unwrap();
        assert_eq!(file_sha256(&p).unwrap(), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        let _ = fs::remove_file(&p);
        // the published language packages (the same bytes as Github\pacotes_github)
        let pkg = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("Github").join("pacotes_github").join("ddocr-eng.zip");
        if pkg.is_file() {
            let want = DDOCR_SHA256.iter().find(|(k, _)| *k == "eng").unwrap().1;
            assert_eq!(file_sha256(&pkg).unwrap(), want);
        }
    }

    #[test]
    fn slug_is_ascii_and_short() {
        assert_eq!(profile_slug("Ação  Total!"), "Acao_Total");
        assert_eq!(profile_slug("!!!"), "perfil");
    }

    #[test]
    fn profile_json_round_trip_and_samples() {
        let dir = std::env::temp_dir().join(format!("ddmr_prof_{}", std::process::id()));
        let store = Profiles::new(dir.clone());
        let mut p = Profile::new("Jogo X");
        let img = Bgra { w: 2, h: 1, px: vec![1, 2, 3, 255, 4, 5, 6, 255] };
        let f = store.add_sample(&mut p, &img, " 12 ", Some("l2")).unwrap();
        assert_eq!(f, "1.png");
        store.save(&p).unwrap();
        let back = store.load("Jogo X").unwrap();
        assert_eq!(*back, p);
        assert_eq!(store.list(), vec!["Jogo X".to_string()]);
        let s = store.samples(&back);
        assert_eq!(s[0].img, img);
        assert_eq!(s[0].text, "12");
        let _ = fs::remove_dir_all(dir);
    }

    struct Fake;
    impl Reader for Fake {
        fn read_bgra(&self, _: &Bgra, prep: &Prep, _: bool) -> Option<String> {
            Some(if prep.bin == Some(true) && prep.k == Some(0) && prep.psm == Some(0) { "HP 30".into() } else { "HP 3O".into() })
        }
        fn read(&self, img: &Bgra, prof: Option<&Profile>, d: bool) -> Option<String> {
            self.read_bgra(img, &prof.map(|p| p.prep.clone()).unwrap_or_default(), d)
        }
    }

    #[test]
    fn training_picks_the_best_prep() {
        let img = Bgra { w: 4, h: 4, px: vec![255; 64] };
        let samples = vec![Sample { img, text: "HP 30".into(), read: None }];
        let mut p = Profile::new("t");
        let rep = train_profile(&mut p, &samples, &Fake, &|_, _| {}, &AtomicBool::new(false)).unwrap();
        assert_eq!((rep.n, rep.before, rep.after), (1, 0, 1));
        assert_eq!(p.prep.bin, Some(true));
        assert!(train_profile(&mut Profile::new("e"), &[], &Fake, &|_, _| {}, &AtomicBool::new(false)).is_err());
    }
}
