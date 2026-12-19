use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/rustcode.ico");
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        // プラグインが非常に深い入れ子の値を作っても落ちにくいように、主スレッドのスタックを 32MB にする。
        println!("cargo:rustc-link-arg-bins=/STACK:33554432");
        // exe のアイコン。link.exe は .res をそのまま受け取るので、rc.exe も追加のクレートも要らない。
        let ico = std::fs::read("assets/rustcode.ico").expect("assets/rustcode.ico");
        let res = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR")).join("icon.res");
        std::fs::write(&res, resource(&ico)).expect("write icon.res");
        println!("cargo:rustc-link-arg-bins={}", res.display());
    }
}

/// ICO の中身を、アイコンのリソースだけを持つ .res にする。
fn resource(ico: &[u8]) -> Vec<u8> {
    const RT_ICON: u16 = 3;
    const RT_GROUP_ICON: u16 = 14;
    let u16_at = |at: usize| u16::from_le_bytes([ico[at], ico[at + 1]]);
    let u32_at = |at: usize| u32::from_le_bytes([ico[at], ico[at + 1], ico[at + 2], ico[at + 3]]) as usize;
    let count = u16_at(4);
    let mut out = Vec::new();
    // .res の先頭は、空のリソース。
    push(&mut out, 0, 0, &[]);
    let mut group = ico[..6].to_vec();
    for i in 0..count {
        let entry = 6 + 16 * usize::from(i);
        let (length, offset) = (u32_at(entry + 8), u32_at(entry + 12));
        push(&mut out, RT_ICON, i + 1, &ico[offset..offset + length]);
        // 一覧の項目は ICO とほぼ同じで、最後の位置だけがリソースの番号になる。
        group.extend_from_slice(&ico[entry..entry + 12]);
        group.extend_from_slice(&(i + 1).to_le_bytes());
    }
    push(&mut out, RT_GROUP_ICON, 1, &group);
    out
}

fn push(out: &mut Vec<u8>, kind: u16, id: u16, data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(&32u32.to_le_bytes());
    for value in [0xffff, kind, 0xffff, id] {
        out.extend_from_slice(&value.to_le_bytes());
    }
    out.extend_from_slice(&0u32.to_le_bytes()); // DataVersion
    let flags: u16 = if kind == 0 { 0 } else { 0x1030 };
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // LanguageId(中立)
    out.extend_from_slice(&[0; 8]); // Version, Characteristics
    out.extend_from_slice(data);
    out.resize(out.len().next_multiple_of(4), 0);
}
