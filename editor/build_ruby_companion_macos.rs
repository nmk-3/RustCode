//! Validate target-native, same-release Mac Ruby artifact data before compiling
//! any provider pins. The build never includes Rust source supplied by artifacts.
use ring::digest::{Context, SHA256};
use serde::Deserialize;
use std::{
    collections::BTreeSet,
    env,
    fs::{self, File},
    io::{Read, Seek, SeekFrom},
    path::Path,
};

const RUBY_SHA: &str = "6474dff9c02ea685fc44877a4807a27366bf109b176dad182108bb8c96d09589";
const OPENSSL_SHA: &str = "809c73022dfbda5dc7c6c6908cb838d59cbbace61c02f4e6b5cbf0b3c456ca03";
const YAML_SHA: &str = "0c39256b8be0fc689f5c7bfdea1bc9f3fb1fd648468fd3cc6fd375e09ffb6f13";
const BUNDLE_SHA: &str = "ad7cea557f9761718892ddf79c9e5a53c07380adedad2d879ec7b230e2a1fda9";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Pin {
    relative: String,
    bytes: u64,
    sha256: String,
    executable: bool,
    offset: u64,
    packed_bytes: u64,
    deflate: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Provenance {
    ruby_source_sha256: String,
    openssl_source_sha256: String,
    libyaml_source_sha256: String,
    toolchain: String,
    frozen_lsp_bundle_sha256: String,
    runner_macos: Option<String>,
    ci_repository: Option<String>,
    ci_sha: Option<String>,
    ci_run_id: Option<String>,
    ci_run_attempt: Option<String>,
    ci_tag: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    schema: u32,
    target: String,
    ruby: String,
    archive: String,
    bytes: u64,
    sha256: String,
    expanded_file_bytes: u64,
    files: Vec<Pin>,
    provenance: Provenance,
    release_status: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Native {
    native_arch: String,
    native_machine: String,
    mach_o_cpu_type: u32,
    deployment_target: String,
    ruby: String,
    openssl: String,
    libyaml: Vec<u32>,
    init_capabilities: u32,
    init_seconds: f64,
    document_symbols: Vec<String>,
    exit_code: i32,
    remaining_group_processes: u32,
    mach_o_files: u32,
    loader_violations: u32,
    runtime_files: usize,
    gem_files: usize,
    real_home_changes: u32,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Proof {
    schema: u32,
    target: String,
    target_triple: String,
    ruby: String,
    release_eligible: bool,
    tag: String,
    ci_repository: String,
    ci_sha: String,
    ci_run_id: String,
    ci_run_attempt: String,
    archive: String,
    archive_bytes: u64,
    archive_sha256: String,
    manifest_sha256: String,
    manifest_bytes: u64,
    source_archive: String,
    source_bytes: u64,
    source_sha256: String,
    native: Native,
}

fn hash_valid(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn check_digest(r: &mut impl Read, n: u64, h: &str) {
    assert!(hash_valid(h));
    let mut ctx = Context::new(&SHA256);
    let mut buf = [0u8; 65536];
    let mut left = n;
    while left > 0 {
        let k = left.min(buf.len() as u64) as usize;
        r.read_exact(&mut buf[..k])
            .expect("truncated Ruby artifact bytes");
        ctx.update(&buf[..k]);
        left -= k as u64;
    }
    let actual = ctx
        .finish()
        .as_ref()
        .iter()
        .map(|x| format!("{x:02x}"))
        .collect::<String>();
    assert_eq!(actual, h, "Ruby artifact digest");
}
fn regular(path: &Path, name: &str, max: u64) -> u64 {
    assert!(path.is_absolute());
    assert_eq!(path.file_name().and_then(|s| s.to_str()), Some(name));
    let m = fs::symlink_metadata(path).expect("Ruby companion artifact");
    assert!(m.is_file() && !m.file_type().is_symlink());
    assert!(m.len() > 0 && m.len() <= max);
    println!("cargo:rerun-if-changed={}", path.display());
    m.len()
}
fn file_hash(path: &Path, size: u64, hash: &str) {
    let mut f = File::open(path).expect("Ruby artifact");
    check_digest(&mut f, size, hash);
    assert_eq!(f.read(&mut [0]).unwrap(), 0);
}
fn safe_name(name: &str) -> bool {
    if name.len() > 1024 || !name.is_ascii() || name.is_empty() {
        return false;
    }
    name.split('/').all(|s| {
        if s.is_empty()
            || s.len() > 160
            || s == "."
            || s == ".."
            || s.ends_with(['.', ' '])
            || s.bytes()
                .any(|b| b.is_ascii_control() || b"\\:<>\"|?*".contains(&b))
        {
            return false;
        }
        let stem = s.split('.').next().unwrap_or("").to_ascii_uppercase();
        !matches!(
            stem.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
        ) && !(stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.as_bytes()[3].is_ascii_digit())
    })
}
fn parse_octal(b: &[u8]) -> u64 {
    let s = std::str::from_utf8(b)
        .expect("USTAR numeric field")
        .trim_matches([' ', '\0']);
    if s.is_empty() {
        0
    } else {
        u64::from_str_radix(s, 8).expect("USTAR octal")
    }
}
fn field(b: &[u8]) -> &str {
    let n = b.iter().position(|x| *x == 0).unwrap_or(b.len());
    std::str::from_utf8(&b[..n]).expect("USTAR path text")
}
fn verify_runtime_archive(archive: &Path, files: &[Pin]) {
    let mut input =
        flate2::read::MultiGzDecoder::new(File::open(archive).expect("runtime archive"));
    let mut pos = 0u64;
    for p in files {
        let mut header = [0u8; 512];
        input
            .read_exact(&mut header)
            .expect("missing USTAR file header");
        assert_eq!(&header[257..263], b"ustar\0");
        assert!(matches!(header[156], 0 | b'0'));
        let expected_checksum = parse_octal(&header[148..156]);
        let computed: u64 = header
            .iter()
            .enumerate()
            .map(|(i, b)| {
                if (148..156).contains(&i) {
                    32
                } else {
                    u64::from(*b)
                }
            })
            .sum();
        assert_eq!(computed, expected_checksum);
        let prefix = field(&header[345..500]);
        let leaf = field(&header[..100]);
        let name = if prefix.is_empty() {
            leaf.to_owned()
        } else {
            format!("{prefix}/{leaf}")
        };
        assert_eq!(name, p.relative);
        assert_eq!(parse_octal(&header[124..136]), p.bytes);
        assert_eq!(
            parse_octal(&header[100..108]),
            if p.executable { 0o700 } else { 0o600 }
        );
        assert_eq!(p.offset, pos + 512);
        check_digest(&mut input, p.bytes, &p.sha256);
        let pad = (512 - p.bytes % 512) % 512;
        let mut padding = [0u8; 512];
        input
            .read_exact(&mut padding[..pad as usize])
            .expect("USTAR padding");
        assert!(padding[..pad as usize].iter().all(|b| *b == 0));
        pos = p.offset + p.bytes + pad;
    }
    // USTAR terminator is at least 2 zero records, with bounded record padding.
    let mut tail = Vec::new();
    input
        .take(65537)
        .read_to_end(&mut tail)
        .expect("USTAR ending");
    assert!((1024..=65536).contains(&tail.len()) && tail.iter().all(|b| *b == 0));
}

const SOURCE_PINS: [(&str, u64, &str); 7] = [
    ("sources/ruby-3.4.13.tar.xz", 16_860_020, RUBY_SHA),
    ("sources/openssl-3.5.10.tar.gz", 53_337_293, OPENSSL_SHA),
    ("sources/yaml-0.2.7.tar.gz", 667_781, YAML_SHA),
    (
        "sources/ruby-lsp-0.26.11.gem",
        151_552,
        "4cc8f1587237ff8c9031680b5491df901a82559eeaa1ae96863ffe700b32583d",
    ),
    (
        "sources/language_server-protocol-3.17.0.6.gem",
        121_856,
        "5ef2c0c138f8267e1bc631d3328347d354f96724b0af22f2c79516120443b7f0",
    ),
    ("tests/frozen-bundle.zip", 472_613, BUNDLE_SHA),
    (
        "tests/frozen-bundle.json",
        113_435,
        "2513937e657866521b7ad6d5a8bb3dcbc6154431e19d881cd34b2168a8109ef8",
    ),
];
fn le16(b: &[u8], off: usize) -> u16 {
    u16::from_le_bytes(b[off..off + 2].try_into().unwrap())
}
fn le32(b: &[u8], off: usize) -> u32 {
    u32::from_le_bytes(b[off..off + 4].try_into().unwrap())
}
/// Strict bounded ZIP reader for exact pinned source members. No file writes,
/// no ZIP64, no data descriptors/encryption/links. The actual entire source ZIP
/// is independently SHA-bound to the native receipt.
fn verify_source_pins(path: &Path) {
    let mut f = File::open(path).expect("source companion");
    let len = f.metadata().unwrap().len();
    let last = len.min(65557);
    f.seek(SeekFrom::Start(len - last)).unwrap();
    let mut tail = vec![0; last as usize];
    f.read_exact(&mut tail).unwrap();
    let e = (0..=tail.len().checked_sub(22).expect("ZIP ending"))
        .rev()
        .find(|i| {
            tail[*i..*i + 4] == b"PK\x05\x06"[..]
                && *i + 22 + usize::from(le16(&tail, *i + 20)) == tail.len()
        })
        .expect("ZIP EOCD");
    assert_eq!(le16(&tail, e + 4), 0);
    assert_eq!(le16(&tail, e + 6), 0);
    let n = le16(&tail, e + 10);
    assert_eq!(le16(&tail, e + 8), n);
    assert!(n > 0 && n <= 10000);
    let central = u64::from(le32(&tail, e + 16));
    let central_size = u64::from(le32(&tail, e + 12));
    assert_eq!(central + central_size, len - last + e as u64);
    f.seek(SeekFrom::Start(central)).unwrap();
    let mut found = BTreeSet::new();
    let mut names = BTreeSet::new();
    for _ in 0..n {
        let mut h = [0u8; 46];
        f.read_exact(&mut h).unwrap();
        assert_eq!(&h[..4], b"PK\x01\x02");
        let flags = le16(&h, 8);
        let method = le16(&h, 10);
        assert!(flags & 9 == 0 && matches!(method, 0 | 8));
        let packed = u64::from(le32(&h, 20));
        let size = u64::from(le32(&h, 24));
        let name_len = usize::from(le16(&h, 28));
        assert!((1..=1024).contains(&name_len) && le16(&h, 34) == 0);
        let mut name = vec![0u8; name_len];
        f.read_exact(&mut name).unwrap();
        let name = std::str::from_utf8(&name).expect("source ZIP member name");
        let dir = name.ends_with('/');
        let logical = name.trim_end_matches('/');
        assert!(safe_name(logical) && names.insert(logical.to_ascii_lowercase()));
        let mode = (le32(&h, 38) >> 16) & 0o170000;
        assert!(matches!(mode, 0 | 0o100000 | 0o040000));
        assert!(dir == (mode == 0o040000) || mode == 0);
        f.seek(SeekFrom::Current(
            i64::from(le16(&h, 30)) + i64::from(le16(&h, 32)),
        ))
        .unwrap();
        let next = f.stream_position().unwrap();
        assert!(next <= central + central_size);
        if let Some((want, b, sha)) = SOURCE_PINS.iter().find(|(want, _, _)| *want == name) {
            assert!(!dir && size == *b && found.insert(*want));
            let off = u64::from(le32(&h, 42));
            assert!(off + 30 <= central);
            f.seek(SeekFrom::Start(off)).unwrap();
            let mut local = [0u8; 30];
            f.read_exact(&mut local).unwrap();
            assert_eq!(&local[..4], b"PK\x03\x04");
            assert_eq!(le16(&local, 6), flags);
            assert_eq!(le16(&local, 8), method);
            assert_eq!(u64::from(le32(&local, 18)), packed);
            assert_eq!(u64::from(le32(&local, 22)), size);
            assert_eq!(usize::from(le16(&local, 26)), name_len);
            let mut local_name = vec![0; name_len];
            f.read_exact(&mut local_name).unwrap();
            assert_eq!(local_name, name.as_bytes());
            f.seek(SeekFrom::Current(i64::from(le16(&local, 28))))
                .unwrap();
            assert!(f.stream_position().unwrap() + packed <= central);
            if method == 0 {
                assert_eq!(packed, size);
                let mut data = (&mut f).take(packed);
                check_digest(&mut data, size, sha);
                assert_eq!(data.limit(), 0);
            } else {
                let mut data = flate2::read::DeflateDecoder::new((&mut f).take(packed));
                check_digest(&mut data, size, sha);
                assert_eq!(data.read(&mut [0]).unwrap(), 0);
                assert_eq!(data.total_in(), packed);
            }
            f.seek(SeekFrom::Start(next)).unwrap();
        }
    }
    assert_eq!(f.stream_position().unwrap(), central + central_size);
    assert_eq!(
        found.len(),
        SOURCE_PINS.len(),
        "missing pinned source ZIP member"
    );
}

pub fn write_stub(out: &Path) {
    fs::write(out.join("ruby_macos_companion_pins.rs"),"pub(super) const BYTES:u64=0;\npub(super) const SHA256:&str=\"\";\npub(super) const ARCH:&str=\"\";\npub(super) const FILES:&[FilePin]=&[];\npub(super) const RANGES:&[RangePin]=&[];\n").expect("empty Ruby Mac pins");
}

pub fn configure(
    target: &str,
    tag: &str,
    archive: &Path,
    manifest: &Path,
    source: &Path,
    proof: &Path,
    out: &Path,
) -> String {
    let (label, arch_prefix) = match target {
        "aarch64-apple-darwin" => ("macos-arm64", "arm64-darwin"),
        "x86_64-apple-darwin" => ("macos-x86_64", "x86_64-darwin"),
        _ => panic!("unsupported Ruby Mac target"),
    };
    assert_eq!(env::var("GITHUB_ACTIONS").as_deref(), Ok("true"));
    assert_eq!(
        env::var("GITHUB_REPOSITORY").as_deref(),
        Ok("nmk-3/RustCode")
    );
    assert_eq!(env::var("GITHUB_REF_TYPE").as_deref(), Ok("tag"));
    assert_eq!(env::var("GITHUB_REF_NAME").as_deref(), Ok(tag));
    assert_eq!(
        env::var("RUNNER_ENVIRONMENT").as_deref(),
        Ok("github-hosted")
    );
    assert_eq!(env::var("RUNNER_OS").as_deref(), Ok("macOS"));
    assert_eq!(
        env::var("RUNNER_ARCH").as_deref(),
        Ok(if target == "aarch64-apple-darwin" {
            "ARM64"
        } else {
            "X64"
        })
    );

    let name = format!("RustCode-Ruby-3.4.13-{label}.tar.gz");
    let mn = format!("{name}.manifest.json");
    let sn = format!("RustCode-Ruby-3.4.13-{label}-source.zip");
    let pn = format!("RustCode-Ruby-3.4.13-{label}.native-proof.json");
    let ab = regular(archive, &name, 128 * 1024 * 1024);
    let mb = regular(manifest, &mn, 2 * 1024 * 1024);
    let sb = regular(source, &sn, 512 * 1024 * 1024);
    regular(proof, &pn, 64 * 1024);
    let receipt: Proof = serde_json::from_slice(&fs::read(proof).expect("native proof"))
        .expect("strict native proof");
    assert_eq!(receipt.schema, 1);
    assert!(receipt.release_eligible);
    assert_eq!(receipt.tag, tag);
    assert_eq!(receipt.target, label);
    assert_eq!(receipt.target_triple, target);
    assert_eq!(receipt.ruby, "3.4.13");
    for (key, value) in [
        ("GITHUB_REPOSITORY", &receipt.ci_repository),
        ("GITHUB_SHA", &receipt.ci_sha),
        ("GITHUB_RUN_ID", &receipt.ci_run_id),
        ("GITHUB_RUN_ATTEMPT", &receipt.ci_run_attempt),
    ] {
        let current = env::var(key).expect("same-run CI identity");
        assert!(!current.is_empty());
        assert_eq!(&current, value);
    }
    assert_eq!(receipt.archive, name);
    assert_eq!(receipt.archive_bytes, ab);
    assert_eq!(receipt.manifest_bytes, mb);
    assert_eq!(receipt.source_archive, sn);
    assert_eq!(receipt.source_bytes, sb);
    file_hash(archive, ab, &receipt.archive_sha256);
    file_hash(manifest, mb, &receipt.manifest_sha256);
    file_hash(source, sb, &receipt.source_sha256);
    let m: Manifest = serde_json::from_slice(&fs::read(manifest).expect("manifest"))
        .expect("strict Ruby manifest");
    assert_eq!(m.schema, 1);
    assert_eq!(m.target, label);
    assert_eq!(m.ruby, "3.4.13");
    assert_eq!(m.archive, name);
    assert_eq!(m.bytes, ab);
    assert_eq!(m.sha256, receipt.archive_sha256);
    assert_eq!(m.release_status, "target-native-ci-candidate");
    let p = m.provenance;
    assert_eq!(p.ruby_source_sha256, RUBY_SHA);
    assert_eq!(p.openssl_source_sha256, OPENSSL_SHA);
    assert_eq!(p.libyaml_source_sha256, YAML_SHA);
    assert_eq!(p.frozen_lsp_bundle_sha256, BUNDLE_SHA);
    assert!(!p.toolchain.is_empty() && p.toolchain.len() <= 512);
    assert!(
        p.runner_macos
            .as_ref()
            .is_some_and(|s| !s.is_empty() && s.len() <= 64)
    );
    assert_eq!(
        p.ci_repository.as_deref(),
        Some(receipt.ci_repository.as_str())
    );
    assert_eq!(p.ci_sha.as_deref(), Some(receipt.ci_sha.as_str()));
    assert_eq!(p.ci_run_id.as_deref(), Some(receipt.ci_run_id.as_str()));
    assert_eq!(
        p.ci_run_attempt.as_deref(),
        Some(receipt.ci_run_attempt.as_str())
    );
    assert_eq!(p.ci_tag.as_deref(), Some(tag));
    let v = receipt.native;
    let (machine, cpu) = if target == "aarch64-apple-darwin" {
        ("arm64", 16777228)
    } else {
        ("x86_64", 16777223)
    };
    assert_eq!(v.native_machine, machine);
    assert_eq!(v.mach_o_cpu_type, cpu);
    assert_eq!(v.deployment_target, "14.0");
    let suffix = v
        .native_arch
        .strip_prefix(arch_prefix)
        .expect("native Ruby architecture");
    assert!(!suffix.is_empty() && suffix.len() <= 4 && suffix.bytes().all(|b| b.is_ascii_digit()));
    assert_eq!(v.ruby, "3.4.13");
    assert!(v.openssl.starts_with("OpenSSL 3.5.10"));
    assert_eq!(v.libyaml, [0, 2, 7]);
    assert!(
        v.init_capabilities > 0
            && v.init_seconds.is_finite()
            && v.init_seconds >= 0.0
            && v.init_seconds <= 60.0
    );
    assert_eq!(v.document_symbols, ["Greeting", "message"]);
    assert_eq!(v.exit_code, 0);
    assert_eq!(v.remaining_group_processes, 0);
    assert!(v.mach_o_files > 0);
    assert_eq!(v.loader_violations, 0);
    assert_eq!(v.gem_files, 486);
    assert_eq!(v.real_home_changes, 0);
    assert!(!m.files.is_empty() && m.files.len() <= 10000);
    assert_eq!(v.runtime_files, m.files.len());
    let mut names = BTreeSet::new();
    let mut dirs = BTreeSet::new();
    let mut last = 0;
    let mut total = 0u64;
    for f in &m.files {
        assert!(safe_name(&f.relative) && names.insert(f.relative.to_ascii_lowercase()));
        assert!(
            hash_valid(&f.sha256)
                && f.bytes <= 512 * 1024 * 1024
                && !f.deflate
                && f.packed_bytes == f.bytes
        );
        assert!(
            f.offset >= last
                && f.offset
                    .checked_add(f.bytes)
                    .is_some_and(|n| n < 2 * 1024 * 1024 * 1024)
        );
        last = f.offset + f.bytes;
        total = total.checked_add(f.bytes).expect("tree size overflow");
        assert!(total <= 512 * 1024 * 1024);
        for (i, _) in f.relative.match_indices('/') {
            dirs.insert(&f.relative[..i]);
        }
    }
    for d in dirs {
        assert!(
            names.insert(d.to_ascii_lowercase()),
            "case/type directory alias"
        );
    }
    assert_eq!(total, m.expanded_file_bytes);
    assert!(
        m.files
            .iter()
            .any(|f| f.relative == "bin/ruby" && f.executable)
    );
    assert!(
        m.files
            .iter()
            .any(|f| f.relative == format!("lib/ruby/3.4.0/{}/rbconfig.rb", v.native_arch))
    );
    for spec in [
        "default/bundler-2.6.9.gemspec",
        "default/logger-1.6.4.gemspec",
        "default/prism-1.5.3.gemspec",
        "rbs-3.8.0.gemspec",
    ] {
        assert!(
            m.files
                .iter()
                .any(|f| f.relative == format!("lib/ruby/gems/3.4.0/specifications/{spec}"))
        );
    }
    verify_runtime_archive(archive, &m.files);
    verify_source_pins(source);
    let mut generated = format!(
        "pub(super) const BYTES:u64={ab};\npub(super) const SHA256:&str={:?};\npub(super) const ARCH:&str={:?};\npub(super) const FILES:&[FilePin]=&[\n",
        m.sha256, v.native_arch
    );
    for f in &m.files {
        generated.push_str(&format!(
            "FilePin {{relative:{:?}, bytes:{}, sha256:{:?}, executable:{}}},\n",
            f.relative, f.bytes, f.sha256, f.executable
        ));
    }
    generated.push_str("];\npub(super) const RANGES:&[RangePin]=&[\n");
    for f in &m.files {
        generated.push_str(&format!(
            "RangePin {{offset:{}, packed_bytes:{}, deflate:false}},\n",
            f.offset, f.bytes
        ));
    }
    generated.push_str("];\n");
    fs::write(out.join("ruby_macos_companion_pins.rs"), generated)
        .expect("validated native Ruby pins");
    name
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn actual_mac_review_fixture_archive_and_source() {
        let Some(dir) = env::var_os("RUSTCODE_RUBY_MAC_REVIEW_FIXTURE") else {
            return;
        };
        let dir = std::path::PathBuf::from(dir);
        let archive = dir.join("RustCode-Ruby-3.4.13-macos-arm64.tar.gz");
        let source = dir.join("RustCode-Ruby-3.4.13-macos-arm64-source.zip");
        let manifest = dir.join("RustCode-Ruby-3.4.13-macos-arm64.tar.gz.manifest.json");
        let m: Manifest = serde_json::from_slice(&fs::read(manifest).unwrap()).unwrap();
        file_hash(&archive, m.bytes, &m.sha256);
        verify_runtime_archive(&archive, &m.files);
        verify_source_pins(&source);
        assert_eq!(m.provenance.ruby_source_sha256, RUBY_SHA);
        assert_eq!(m.provenance.openssl_source_sha256, OPENSSL_SHA);
        assert_eq!(m.provenance.libyaml_source_sha256, YAML_SHA);
        assert_eq!(m.release_status, "unpublished-review-candidate");
        assert!(
            serde_json::from_slice::<Proof>(
                &fs::read(dir.join("local-review-proof.json")).unwrap()
            )
            .is_err(),
            "local review-only proof cannot supply a release gate"
        );
    }
}
