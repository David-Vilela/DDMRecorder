//! Puts icon/ddmr.ico (Explorer, taskbar, title bar) and the name and version (Properties > Details)
//! inside the .exe. There is no resource compiler
//! here, but the linker takes a .res file, and that format is short enough to write by hand.

use std::path::Path;

const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;
const RT_VERSION: u16 = 16;

/// One entry: header (sizes, numeric type and name, flags, language) and the data, padded to 4 bytes.
fn entry(out: &mut Vec<u8>, kind: u16, id: u16, data: &[u8]) {
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(32u32.to_le_bytes()); // header size
    for v in [0xFFFF, kind, 0xFFFF, id] {
        out.extend(v.to_le_bytes());
    }
    out.extend([0; 4]); // data version
    out.extend(0x1030u16.to_le_bytes()); // moveable, discardable, pure
    out.extend(0x0409u16.to_le_bytes()); // language: en-US
    out.extend([0; 8]); // version, characteristics
    out.extend(data);
    out.resize(out.len().next_multiple_of(4), 0);
}

fn utf16(s: &str) -> Vec<u8> {
    s.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect()
}

/// One block of the version resource: sizes, type (1 = text), name, value and the blocks inside it.
fn block(name: &str, text: bool, value: &[u8], inside: &[Vec<u8>]) -> Vec<u8> {
    let mut out = vec![0; 2];
    let len = if text { value.len() / 2 } else { value.len() };
    out.extend((len as u16).to_le_bytes());
    out.extend(u16::from(text).to_le_bytes());
    out.extend(utf16(name));
    out.resize(out.len().next_multiple_of(4), 0);
    out.extend(value);
    for b in inside {
        out.resize(out.len().next_multiple_of(4), 0);
        out.extend(b);
    }
    let size = out.len() as u16;
    out[..2].copy_from_slice(&size.to_le_bytes());
    out
}

/// The same fields as the Python .exe (tools/build_exe.py); the version comes from Cargo.toml.
fn version_info() -> Vec<u8> {
    let num = |part: &str| -> u32 { std::env::var(part).ok().and_then(|v| v.parse().ok()).unwrap_or(0) };
    let (major, minor, patch) = (num("CARGO_PKG_VERSION_MAJOR"), num("CARGO_PKG_VERSION_MINOR"), num("CARGO_PKG_VERSION_PATCH"));
    let version = format!("{major}.{minor}.{patch}.0");
    let (high, low) = (major << 16 | minor, patch << 16);
    // VS_FIXEDFILEINFO: signature, format, file version, product version, flags, Windows, program, ...
    let fixed: Vec<u8> = [0xFEEF_04BD, 0x1_0000, high, low, high, low, 0x3F, 0, 0x4_0004, 1, 0, 0, 0]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
    let fields = [
        ("CompanyName", "David"),
        ("FileDescription", "DDMRecorder (Rust) - keyboard and mouse macro recorder"),
        ("FileVersion", &version),
        ("InternalName", "ddmrecorder"),
        ("LegalCopyright", "(c) 2026 David - GPL-3.0"),
        ("OriginalFilename", "DDMRecorder.exe"),
        ("ProductName", "DDMRecorder"),
        ("ProductVersion", &version),
    ];
    let strings: Vec<_> = fields.iter().map(|(k, v)| block(k, true, &utf16(v), &[])).collect();
    let table = block("040904B0", true, &[], &strings);
    let lang: Vec<u8> = [0x0409u16, 1200].into_iter().flat_map(u16::to_le_bytes).collect();
    let var = block("VarFileInfo", true, &[], &[block("Translation", false, &lang, &[])]);
    block("VS_VERSION_INFO", false, &fixed, &[block("StringFileInfo", true, &[], &[table]), var])
}

fn main() {
    let ico = "../icon/ddmr.ico";
    println!("cargo:rerun-if-changed={ico}");
    if std::env::var("CARGO_CFG_WINDOWS").is_err() {
        return;
    }
    let d = std::fs::read(ico).expect("icon/ddmr.ico, next to the rust folder");
    let n = u16::from_le_bytes([d[4], d[5]]);
    let mut res = Vec::new();
    entry(&mut res, 0, 0, &[]); // the empty entry every .res file starts with
    // the group is the .ico directory with the 4-byte file offset replaced by a 2-byte icon id
    let mut group = d[..6].to_vec();
    for i in 0..n {
        let e = &d[6 + 16 * usize::from(i)..][..16];
        let num = |a: usize| u32::from_le_bytes([e[a], e[a + 1], e[a + 2], e[a + 3]]) as usize;
        entry(&mut res, RT_ICON, i + 1, &d[num(12)..][..num(8)]);
        group.extend(&e[..12]);
        group.extend((i + 1).to_le_bytes());
    }
    entry(&mut res, RT_GROUP_ICON, 1, &group);
    entry(&mut res, RT_VERSION, 1, &version_info());
    let out = Path::new(&std::env::var("OUT_DIR").expect("OUT_DIR")).join("icon.res");
    std::fs::write(&out, res).expect("write icon.res");
    println!("cargo:rustc-link-arg-bins={}", out.display());
}
