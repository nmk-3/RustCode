use std::path::PathBuf;
#[path = "build_ruby_companion.rs"]
mod build_ruby_companion;
#[path = "build_kotlin_review.rs"]
mod build_kotlin_review;
#[path = "build_kotlin_macos_review.rs"]
mod build_kotlin_macos_review;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    configure_gopls_release();
    build_ruby_companion::configure();
    build_kotlin_review::configure();
    build_kotlin_macos_review::configure();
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

/// A normal app build cannot advertise an unpublished Go companion. The
/// release pipeline supplies a verified actual file, not only a hash/URL.
fn configure_gopls_release() {
    use std::io::Read;
    for key in [
        "RUSTCODE_GO_COMPANION_TAG",
        "RUSTCODE_GO_COMPANION_FILE",
        "RUSTCODE_RELEASE_TAG",
    ] {
        println!("cargo:rerun-if-env-changed={key}");
    }
    println!("cargo:rerun-if-changed=src/lsp/go_pins/companion-release.tsv");
    let out =
        PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR")).join("gopls_release_gate.rs");
    let tag = std::env::var("RUSTCODE_GO_COMPANION_TAG").ok();
    let file = std::env::var_os("RUSTCODE_GO_COMPANION_FILE").map(PathBuf::from);
    let source = match (tag, file) {
        (None, None) => "pub const GO_COMPANION_TAG: Option<&str> = None;\n".to_string(),
        (Some(tag), Some(file)) => {
            let version = std::env::var("CARGO_PKG_VERSION").unwrap();
            let numbers: Vec<u16> = version
                .split('.')
                .map(|n| n.parse().expect("stable numeric release"))
                .collect();
            assert!(
                numbers.len() == 3 && numbers.as_slice() > [1, 0, 1].as_slice(),
                "Go companion needs a new stable release after v1.0.1"
            );
            assert_eq!(
                tag,
                format!("v{version}"),
                "Go companion tag/version mismatch"
            );
            assert_eq!(
                std::env::var("RUSTCODE_RELEASE_TAG").as_deref(),
                Ok(tag.as_str()),
                "release tag missing or mismatched"
            );
            assert_eq!(
                std::env::var("PROFILE").as_deref(),
                Ok("release"),
                "Go companion requires a production release profile"
            );
            let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap();
            let arch = std::env::var("CARGO_CFG_TARGET_ARCH").unwrap();
            let target_env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
            assert!(
                (os == "linux" && arch == "x86_64" && target_env == "gnu")
                    || (os == "windows" && arch == "x86_64" && target_env == "msvc")
                    || (os == "macos" && (arch == "aarch64" || arch == "x86_64")),
                "unsupported Go companion target"
            );
            let target = format!("{os}-{arch}");
            let row = include_str!("src/lsp/go_pins/companion-release.tsv")
                .lines()
                .find(|line| line.split('\t').next() == Some(target.as_str()))
                .expect("Go companion pin missing");
            let fields: Vec<_> = row.split('\t').collect();
            assert_eq!(fields.len(), 4);
            let expected_name = fields[1];
            let expected_size: u64 = fields[2].parse().expect("companion size");
            assert_eq!(
                file.file_name().and_then(|n| n.to_str()),
                Some(expected_name),
                "companion filename mismatch"
            );
            println!("cargo:rerun-if-changed={}", file.display());
            let meta = std::fs::symlink_metadata(&file).expect("companion was not produced");
            assert!(
                meta.is_file() && !meta.is_symlink() && meta.len() == expected_size,
                "companion missing/invalid size"
            );
            let mut f = std::fs::File::open(&file).expect("read companion");
            let mut context = ring::digest::Context::new(&ring::digest::SHA256);
            let mut buffer = [0u8; 65536];
            let mut total = 0u64;
            loop {
                let n = f.read(&mut buffer).expect("read companion");
                if n == 0 {
                    break;
                }
                total = total.checked_add(n as u64).expect("size overflow");
                assert!(total <= expected_size, "companion grew");
                context.update(&buffer[..n]);
            }
            assert_eq!(total, expected_size, "companion truncated");
            let actual: String = context
                .finish()
                .as_ref()
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            assert_eq!(actual, fields[3], "companion archive digest mismatch");
            format!("pub const GO_COMPANION_TAG: Option<&str> = Some({tag:?});\n")
        }
        _ => panic!("incomplete Go companion release gate"),
    };
    std::fs::write(out, source).expect("write Go companion release gate");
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
