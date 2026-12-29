//! Intel Kotlin is opt-in only after a matching target-native hosted release review.
use serde_json::{Value, json};
use std::{env, fs, path::PathBuf};
const URL: &str = "https://download.jetbrains.com/language-server/kotlin-server/271.6135.0/kotlin-server-271.6135.0.sit";
const ARCHIVE_SHA: &str = "cce783ac0fc597393cbe50b5fc932be447ce08416f7e128ab966d55b3bf9cc5f";
const PINS_SHA: &str = "1adb553f53f2b5009ac606e1c9af63203d7f245f748f350da97bf1de9fa2f845";
const ALIASES_SHA: &str = "736f85743fdb57ac5027b8628e8ac5e2d4726bd3734a5b19808d7c0db7952a1e";
fn sha(data: &[u8]) -> String {
    ring::digest::digest(&ring::digest::SHA256, data)
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
pub fn configure() {
    println!("cargo:rustc-check-cfg=cfg(rustcode_kotlin_macos_intel_verified)");
    for key in [
        "RUSTCODE_KOTLIN_MACOS_INTEL_RECEIPT",
        "RUSTCODE_RELEASE_TAG",
        "GITHUB_ACTIONS",
        "GITHUB_REPOSITORY",
        "GITHUB_SHA",
        "GITHUB_RUN_ID",
        "GITHUB_RUN_ATTEMPT",
        "GITHUB_REF_TYPE",
        "GITHUB_REF_NAME",
        "RUNNER_ENVIRONMENT",
        "RUNNER_OS",
        "RUNNER_ARCH",
    ] {
        println!("cargo:rerun-if-env-changed={key}");
    }
    for file in [
        "src/lsp/jvm_pins/kotlin-mac-x64.tsv",
        "src/lsp/jvm_pins/kotlin-mac-x64.aliases.tsv",
        "../scripts/lsp/verify-kotlin-macos-native.py",
    ] {
        println!("cargo:rerun-if-changed={file}");
    }
    let Some(path) = env::var_os("RUSTCODE_KOTLIN_MACOS_INTEL_RECEIPT").map(PathBuf::from) else {
        return;
    };
    assert_eq!(env::var("TARGET").as_deref(), Ok("x86_64-apple-darwin"));
    assert_eq!(env::var("PROFILE").as_deref(), Ok("release"));
    for (key, value) in [
        ("GITHUB_ACTIONS", "true"),
        ("GITHUB_REPOSITORY", "nmk-3/RustCode"),
        ("GITHUB_REF_TYPE", "tag"),
        ("RUNNER_ENVIRONMENT", "github-hosted"),
        ("RUNNER_OS", "macOS"),
        ("RUNNER_ARCH", "X64"),
    ] {
        assert_eq!(env::var(key).as_deref(), Ok(value));
    }
    let version = env::var("CARGO_PKG_VERSION").expect("Cargo version");
    let numbers: Vec<u64> = version
        .split('.')
        .map(|n| n.parse().expect("stable release number"))
        .collect();
    assert!(numbers.len() == 3 && numbers.as_slice() > [1, 0, 1].as_slice());
    assert_eq!(
        version,
        format!("{}.{}.{}", numbers[0], numbers[1], numbers[2])
    );
    let tag = format!("v{version}");
    assert_eq!(env::var("GITHUB_REF_NAME").as_deref(), Ok(tag.as_str()));
    assert_eq!(
        env::var("RUSTCODE_RELEASE_TAG").as_deref(),
        Ok(tag.as_str())
    );
    let commit = env::var("GITHUB_SHA").expect("CI commit");
    assert!(
        matches!(commit.len(), 40 | 64)
            && commit
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    );
    let run_id = env::var("GITHUB_RUN_ID").expect("CI run id");
    let attempt = env::var("GITHUB_RUN_ATTEMPT").expect("CI attempt");
    assert!(!run_id.is_empty() && run_id.bytes().all(|b| b.is_ascii_digit()));
    assert!(!attempt.is_empty() && attempt.bytes().all(|b| b.is_ascii_digit()));
    assert_eq!(
        sha(include_bytes!("src/lsp/jvm_pins/kotlin-mac-x64.tsv")),
        PINS_SHA
    );
    assert_eq!(
        sha(include_bytes!(
            "src/lsp/jvm_pins/kotlin-mac-x64.aliases.tsv"
        )),
        ALIASES_SHA
    );
    assert_eq!(
        sha(include_bytes!(
            "../scripts/lsp/verify-kotlin-macos-native.py"
        )),
        "fb7ec9216d881a15a0ad018b34a6f4245e4c4bbc26c8c1e7077ee5598e892dbf"
    );
    assert!(
        path.is_absolute()
            && path.file_name().and_then(|s| s.to_str())
                == Some("kotlin-macos-x86_64.native-proof.json")
    );
    let meta = fs::symlink_metadata(&path).expect("Intel Kotlin native review receipt");
    assert!(meta.is_file() && !meta.file_type().is_symlink() && meta.len() <= 8192);
    println!("cargo:rerun-if-changed={}", path.display());
    let data = fs::read(&path).expect("Intel Kotlin receipt");
    assert_eq!(data.len() as u64, meta.len());
    let actual: Value = serde_json::from_slice(&data).expect("Intel Kotlin receipt JSON");
    let caps = actual["proof"]["init_capabilities"]
        .as_u64()
        .expect("native capability count");
    let secs = actual["proof"]["init_seconds"]
        .as_f64()
        .expect("native initialization time");
    assert!(caps > 0 && caps <= 1024 && (0.0..=60.0).contains(&secs));
    let expected = json!({"schema":1,"target":"macos-x86_64","target_triple":"x86_64-apple-darwin","version":"271.6135.0","release_eligible":true,"tag":tag,"official_url":URL,"archive_bytes":372512259_u64,"archive_sha256":ARCHIVE_SHA,"pins_sha256":PINS_SHA,"aliases_sha256":ALIASES_SHA,"native_machine":"x86_64","mach_o_cpu_type":0x01000007,"files":1107,"proof":{"init_capabilities":actual["proof"]["init_capabilities"],"init_seconds":actual["proof"]["init_seconds"],"document_symbols":["Greeting","message"],"exit_code":0,"remaining_processes":0,"real_home_changes":0},"ci_repository":"nmk-3/RustCode","ci_sha":commit,"ci_run_id":run_id,"ci_run_attempt":attempt});
    assert_eq!(actual, expected, "wrong Intel Kotlin native release proof");
    println!("cargo:rustc-cfg=rustcode_kotlin_macos_intel_verified");
}
