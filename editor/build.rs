use std::path::PathBuf;
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/rustcode.ico");
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        // プラグインが非常に深い入れ子の値を作っても落ちにくいように、主スレッドのスタックを 32MB にする。
        println!("cargo:rustc-link-arg-bins=/STACK:33554432");
        // アイコンとバージョン情報。link.exe は .res をそのまま受け取るので、rc.exe も追加のクレートも要らない。
        let ico = std::fs::read("assets/rustcode.ico").expect("assets/rustcode.ico");
        let res = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR")).join("icon.res");
        std::fs::write(&res, resource(&ico)).expect("write icon.res");
        println!("cargo:rustc-link-arg-bins={}", res.display());
    }
}

/// ICO の中身と Cargo のバージョンから .res を作る。
fn resource(ico: &[u8]) -> Vec<u8> {
    const RT_ICON: u16 = 3;
    const RT_GROUP_ICON: u16 = 14;
    const RT_VERSION: u16 = 16;
    let u16_at = |at: usize| u16::from_le_bytes([ico[at], ico[at + 1]]);
    let u32_at =
        |at: usize| u32::from_le_bytes([ico[at], ico[at + 1], ico[at + 2], ico[at + 3]]) as usize;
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
    push(&mut out, RT_VERSION, 1, &version_info());
    out
}

/// エクスプローラーのプロパティとインストーラーが読む VS_VERSION_INFO。
fn version_info() -> Vec<u8> {
    fn wide(text: &str) -> Vec<u8> {
        text.encode_utf16()
            .chain([0])
            .flat_map(u16::to_le_bytes)
            .collect()
    }

    // 各要素は 4 バイト境界から始まる。値の長さは文字列なら UTF-16 の単位数、それ以外はバイト数。
    fn block(key: &str, text: bool, value: &[u8], children: &[Vec<u8>]) -> Vec<u8> {
        let len = if text { value.len() / 2 } else { value.len() };
        let mut bytes = vec![0, 0];
        bytes.extend_from_slice(&(len as u16).to_le_bytes());
        bytes.extend_from_slice(&u16::from(text).to_le_bytes());
        bytes.extend(wide(key));
        for part in std::iter::once(value).chain(children.iter().map(Vec::as_slice)) {
            bytes.resize(bytes.len().next_multiple_of(4), 0);
            bytes.extend_from_slice(part);
        }
        let size = u16::try_from(bytes.len()).expect("version resource too large");
        bytes[..2].copy_from_slice(&size.to_le_bytes());
        bytes
    }

    let version = env!("CARGO_PKG_VERSION");
    let [major, minor, patch] = [
        env!("CARGO_PKG_VERSION_MAJOR"),
        env!("CARGO_PKG_VERSION_MINOR"),
        env!("CARGO_PKG_VERSION_PATCH"),
    ]
    .map(|s| u32::from(s.parse::<u16>().expect("version component too large")));
    let (ms, ls) = (major << 16 | minor, patch << 16);
    let fixed: Vec<u8> = [
        0xfeef04bd, 0x10000, ms, ls, ms, ls, 0x3f, 0, 0x40004, 1, 0, 0, 0,
    ]
    .into_iter()
    .flat_map(u32::to_le_bytes)
    .collect();
    let strings = [
        ("CompanyName", env!("CARGO_PKG_AUTHORS")),
        ("FileDescription", "RustCode"),
        ("FileVersion", version),
        ("InternalName", "rustcode"),
        ("OriginalFilename", "rustcode.exe"),
        ("ProductName", "RustCode"),
        ("ProductVersion", version),
        ("LegalCopyright", "Copyright (c) 2026 nmk-3"),
    ]
    .map(|(name, value)| block(name, true, &wide(value), &[]));
    // 英語 (0409)、Unicode (04B0)。
    let table = block("040904B0", true, &[], &strings);
    let translation = block("Translation", false, &[0x09, 0x04, 0xb0, 0x04], &[]);
    let info = block("StringFileInfo", true, &[], &[table]);
    let var = block("VarFileInfo", true, &[], &[translation]);
    block("VS_VERSION_INFO", false, &fixed, &[info, var])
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
