//! Release-only gate for the reviewed native Ruby companion. A normal build
//! cannot advertise an unpublished runtime artifact.
use std::{env, fs, io::Read, path::PathBuf};
#[path = "build_ruby_companion_macos.rs"]
mod macos;

const LINUX_NAME: &str = "RustCode-Ruby-3.4.13-linux-x86_64.tar.gz";
const LINUX_SIZE: u64 = 41_557_666;
const LINUX_SHA256: &str = "e6369ce0913e27ef42196adb3d5e2505ad1a2b4bf34d2af9643f6be11d75d6db";

const WIN_NAME: &str = "RustCode-Ruby-3.4.13-windows-x86_64.zip";
const WIN_SIZE: u64 = 13_990_976;
const WIN_SHA: &str = "2b1bd11b0dcab44ac0cbd06d14bc573e6c30d6151b319b03cad3e5126c731d49";
const WIN_SOURCE: &str = "RustCode-Ruby-3.4.13-windows-x86_64-source.zip";
const WIN_SOURCE_SIZE: u64 = 138_466_978;
const WIN_SOURCE_SHA: &str = "6cfe928ee1b1705f08c41085288df95bb7f96bcf2064a02a86704d564e89e672";
const WIN_MANIFEST_SHA: &str = "2e19d534b434b5c816e92ea7e1e0fdc3155c7d0d15db691bedc95ac6adc12bba";

fn checked_file(file: &std::path::Path, name: &str, size: u64, sha: &str) {
    assert!(file.is_absolute());
    assert_eq!(file.file_name().and_then(|s| s.to_str()), Some(name));
    let meta = fs::symlink_metadata(file).expect("reviewed Ruby companion asset");
    assert!(meta.is_file() && !meta.file_type().is_symlink());
    assert_eq!(meta.len(), size);
    println!("cargo:rerun-if-changed={}", file.display());
    let mut input = fs::File::open(file).expect("Ruby companion open");
    let mut h = ring::digest::Context::new(&ring::digest::SHA256);
    let mut buf = [0u8; 65536];
    let mut count = 0u64;
    loop {
        let n = input.read(&mut buf).expect("Ruby companion read");
        if n == 0 {
            break;
        }
        count += n as u64;
        assert!(count <= size);
        h.update(&buf[..n]);
    }
    assert_eq!(count, size);
    let hash = h
        .finish()
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    assert_eq!(hash, sha);
}

fn path_env(key: &str) -> Option<PathBuf> {
    env::var_os(key).map(PathBuf::from)
}

fn windows_native_proof(
    tag: &str,
    source: &std::path::Path,
    manifest: &std::path::Path,
    proof: &std::path::Path,
) {
    checked_file(source, WIN_SOURCE, WIN_SOURCE_SIZE, WIN_SOURCE_SHA);
    checked_file(manifest, "manifest.json", 742_732, WIN_MANIFEST_SHA);
    let expected = format!(
        "RustCode Ruby Windows companion native proof v1\ntag={tag}\ntarget=x86_64-pc-windows-msvc\n{WIN_NAME} {WIN_SIZE} {WIN_SHA}\n{WIN_SOURCE} {WIN_SOURCE_SIZE} {WIN_SOURCE_SHA}\nmanifest.json {WIN_MANIFEST_SHA}\nnative=abi,relocation,exact-tree,ruby-lsp-initialize,documentSymbol,shutdown-exit0,job-empty,workspace-gemfile-not-executed\n"
    );
    assert!(proof.is_absolute());
    assert_eq!(
        proof.file_name().and_then(|s| s.to_str()),
        Some("ruby-windows-native-proof.txt")
    );
    let meta = fs::symlink_metadata(proof).expect("Windows native Ruby proof");
    assert!(meta.is_file() && !meta.file_type().is_symlink());
    assert_eq!(meta.len(), expected.len() as u64);
    println!("cargo:rerun-if-changed={}", proof.display());
    assert_eq!(
        fs::read(proof).expect("Windows native Ruby proof"),
        expected.as_bytes()
    );
}

pub fn configure() {
    for key in [
        "RUSTCODE_RUBY_COMPANION_TAG",
        "RUSTCODE_RUBY_COMPANION_FILE",
        "RUSTCODE_RELEASE_TAG",
        "RUSTCODE_RUBY_COMPANION_SOURCE_FILE",
        "RUSTCODE_RUBY_COMPANION_MANIFEST_FILE",
        "RUSTCODE_RUBY_COMPANION_NATIVE_PROOF_FILE",
        "GITHUB_ACTIONS",
        "GITHUB_REPOSITORY",
        "GITHUB_REF_TYPE",
        "GITHUB_REF_NAME",
        "GITHUB_SHA",
        "GITHUB_RUN_ID",
        "GITHUB_RUN_ATTEMPT",
        "RUNNER_ENVIRONMENT",
        "RUNNER_OS",
        "RUNNER_ARCH",
    ] {
        println!("cargo:rerun-if-env-changed={key}");
    }
    let tag = env::var("RUSTCODE_RUBY_COMPANION_TAG").ok();
    let file = path_env("RUSTCODE_RUBY_COMPANION_FILE");
    let source = path_env("RUSTCODE_RUBY_COMPANION_SOURCE_FILE");
    let manifest = path_env("RUSTCODE_RUBY_COMPANION_MANIFEST_FILE");
    let proof = path_env("RUSTCODE_RUBY_COMPANION_NATIVE_PROOF_FILE");
    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR"));
    macos::write_stub(&out_dir);
    let url = match (tag, file) {
        (None, None) => {
            assert!(
                source.is_none() && manifest.is_none() && proof.is_none(),
                "Unexpected Ruby companion proof inputs"
            );
            None
        }
        (Some(tag), Some(file)) => {
            assert_eq!(env::var("PROFILE").as_deref(), Ok("release"));
            let version = env::var("CARGO_PKG_VERSION").expect("package version");
            let numbers: Vec<u64> = version
                .split('.')
                .map(|n| n.parse::<u64>().expect("stable version"))
                .collect();
            assert_eq!(numbers.len(), 3);
            let [major, minor, patch] = [numbers[0], numbers[1], numbers[2]];
            assert!((major, minor, patch) > (1, 0, 1));
            assert_eq!(version, format!("{major}.{minor}.{patch}"));
            assert_eq!(tag, format!("v{version}"));
            assert_eq!(
                env::var("RUSTCODE_RELEASE_TAG").as_deref(),
                Ok(tag.as_str())
            );
            let target = env::var("TARGET").expect("target");
            let name = match target.as_str() {
                "x86_64-unknown-linux-gnu" => {
                    assert!(source.is_none() && manifest.is_none() && proof.is_none());
                    checked_file(&file, LINUX_NAME, LINUX_SIZE, LINUX_SHA256);
                    LINUX_NAME.to_owned()
                }
                "x86_64-pc-windows-msvc" => {
                    assert_eq!(env::var("GITHUB_ACTIONS").as_deref(), Ok("true"));
                    assert_eq!(
                        env::var("GITHUB_REPOSITORY").as_deref(),
                        Ok("nmk-3/RustCode")
                    );
                    assert_eq!(env::var("GITHUB_REF_TYPE").as_deref(), Ok("tag"));
                    assert_eq!(env::var("GITHUB_REF_NAME").as_deref(), Ok(tag.as_str()));
                    assert_eq!(
                        env::var("RUNNER_ENVIRONMENT").as_deref(),
                        Ok("github-hosted")
                    );
                    assert_eq!(env::var("RUNNER_OS").as_deref(), Ok("Windows"));
                    assert_eq!(env::var("RUNNER_ARCH").as_deref(), Ok("X64"));
                    checked_file(&file, WIN_NAME, WIN_SIZE, WIN_SHA);
                    windows_native_proof(
                        &tag,
                        &source.expect("matching Windows Ruby source ZIP"),
                        &manifest.expect("matching Windows Ruby manifest"),
                        &proof.expect("native Windows Ruby proof for this exact tag"),
                    );
                    WIN_NAME.to_owned()
                }
                "aarch64-apple-darwin" | "x86_64-apple-darwin" => macos::configure(
                    &target,
                    &tag,
                    &file,
                    &manifest.expect("exact Mac Ruby manifest"),
                    &source.expect("matching Mac Ruby source"),
                    &proof.expect("native Mac Ruby proof for same CI tag/run"),
                    &out_dir,
                ),
                _ => panic!("No reviewed Ruby runtime for target {target}"),
            };
            Some(format!(
                "https://github.com/nmk-3/RustCode/releases/download/{tag}/{name}"
            ))
        }
        _ => panic!("Ruby companion tag and actual archive must be supplied together"),
    };
    let out = out_dir.join("ruby_release_gate.rs");
    fs::write(
        out,
        format!("const RUBY_COMPANION_URL: Option<&str> = {url:?};\n"),
    )
    .expect("Ruby release gate output");
}
