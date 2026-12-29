//! Windows Kotlin is disabled by default. Only the hosted tagged release job
//! may explicitly supply its current target-native review receipt.
use std::{env, fs, path::PathBuf};

const ARCHIVE_SHA: &str = "2f64aa45b87fc5defde63ca67c1bd63eda582a4b2c352f39901201ebc6316e0f";
const PINS_SHA: &str = "dfae564787a555c1f7c353570a001385d794684b111dad83529354869e99ea35";

fn sha(data: &[u8]) -> String {
    ring::digest::digest(&ring::digest::SHA256, data)
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

pub fn configure() {
    println!("cargo:rustc-check-cfg=cfg(rustcode_kotlin_windows_verified)");
    for key in [
        "RUSTCODE_KOTLIN_WINDOWS_RECEIPT", "RUSTCODE_RELEASE_TAG", "GITHUB_ACTIONS",
        "GITHUB_SHA", "GITHUB_REF_TYPE", "GITHUB_REF_NAME", "RUNNER_ENVIRONMENT",
        "RUNNER_OS", "RUNNER_ARCH",
    ] {
        println!("cargo:rerun-if-env-changed={key}");
    }
    for path in ["src/lsp/jvm_pins/kotlin-win.tsv", "../scripts/lsp/smoke_kotlin_windows_review.py"] {
        println!("cargo:rerun-if-changed={path}");
    }
    let Some(file) = env::var_os("RUSTCODE_KOTLIN_WINDOWS_RECEIPT").map(PathBuf::from) else {
        return;
    };
    assert_eq!(env::var("CARGO_CFG_TARGET_OS").as_deref(), Ok("windows"));
    assert_eq!(env::var("CARGO_CFG_TARGET_ARCH").as_deref(), Ok("x86_64"));
    assert_eq!(env::var("CARGO_CFG_TARGET_ENV").as_deref(), Ok("msvc"));
    assert_eq!(env::var("PROFILE").as_deref(), Ok("release"));
    for (key, expected) in [
        ("GITHUB_ACTIONS", "true"), ("GITHUB_REF_TYPE", "tag"),
        ("RUNNER_ENVIRONMENT", "github-hosted"), ("RUNNER_OS", "Windows"), ("RUNNER_ARCH", "X64"),
    ] {
        assert_eq!(env::var(key).as_deref(), Ok(expected));
    }
    let version = env::var("CARGO_PKG_VERSION").unwrap();
    let numbers: Vec<u16> = version.split('.').map(|n| n.parse().expect("stable release")).collect();
    assert!(numbers.len() == 3 && numbers.as_slice() > [1, 0, 1].as_slice());
    let tag = format!("v{version}");
    assert_eq!(env::var("RUSTCODE_RELEASE_TAG").as_deref(), Ok(tag.as_str()));
    assert_eq!(env::var("GITHUB_REF_NAME").as_deref(), Ok(tag.as_str()));
    let commit = env::var("GITHUB_SHA").expect("review commit missing");
    assert!(commit.len() == 40 && commit.bytes().all(|b| b.is_ascii_hexdigit()));
    assert_eq!(sha(include_bytes!("src/lsp/jvm_pins/kotlin-win.tsv")), PINS_SHA);
    let script = sha(include_bytes!("../scripts/lsp/smoke_kotlin_windows_review.py"));
    let expected = format!(
        "rustcode-kotlin-windows-native-v1\n{tag}\nwindows-x86_64-msvc\n{ARCHIVE_SHA}\n{PINS_SHA}\n{script}\n{commit}\ninitialize,symbol,hover,shutdown,private-state,clean-job\n"
    );
    println!("cargo:rerun-if-changed={}", file.display());
    let meta = fs::symlink_metadata(&file).expect("missing Kotlin native review receipt");
    assert!(meta.is_file() && !meta.is_symlink() && meta.len() == expected.len() as u64);
    assert_eq!(fs::read(&file).unwrap(), expected.as_bytes(), "wrong Kotlin native review receipt");
    println!("cargo:rustc-cfg=rustcode_kotlin_windows_verified");
}
