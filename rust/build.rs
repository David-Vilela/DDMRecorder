//! Puts icon/ddmr.ico inside the .exe (Explorer, taskbar, title bar). There is no resource compiler
//! here, but the linker takes a .res file, and that format is short enough to write by hand.

use std::path::Path;

const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;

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
    let out = Path::new(&std::env::var("OUT_DIR").expect("OUT_DIR")).join("icon.res");
    std::fs::write(&out, res).expect("write icon.res");
    println!("cargo:rustc-link-arg-bins={}", out.display());
}
