//! 本物の配布先やインストール済みのエディターには触れず、配布用 exe の更新を検査する。
#![cfg(windows)]

use std::env;
use std::fs;
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

struct Fixture(PathBuf);

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn the_build_fails_if_the_distribution_exe_cannot_be_replaced() {
    let root = env::temp_dir().join(format!("rustcode-build-test-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let _fixture = Fixture(root.clone());
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    fs::create_dir(root.join("scripts")).unwrap();
    for script in ["scripts/build.ps1", "scripts/env.ps1"] {
        fs::copy(repo.join(script), root.join(script)).unwrap();
    }
    fs::create_dir(root.join("editor")).unwrap();
    fs::create_dir(root.join("dist")).unwrap();
    fs::create_dir_all(root.join("target/release")).unwrap();
    let output = root.join("dist/rustcode.exe");
    fs::write(&output, b"old").unwrap();
    fs::write(root.join("target/release/rustcode.exe"), b"new").unwrap();

    // 子プロセスだけで cargo を置き換え、進捗を標準エラーに書いて成功させる。
    fs::write(root.join("cargo.cmd"), "@echo Building 1>&2\r\n@exit /b 0\r\n").unwrap();
    let path = env::var_os("PATH").unwrap();
    let path = env::join_paths(std::iter::once(root.clone()).chain(env::split_paths(&path))).unwrap();
    let build = || {
        Command::new("powershell.exe")
            .current_dir(&root)
            // Git Bash 経由で PowerShell 7 のモジュールを 5.1 に読み込ませない。
            .env_remove("PSModulePath")
            .env("PATH", &path)
            .env("CARGO_TARGET_DIR", root.join("target"))
            .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File", "scripts/build.ps1"])
            .output()
            .unwrap()
    };

    // 起動中と同じく、読み取りだけを共有する。
    let lock = fs::File::options().read(true).share_mode(1).open(&output).unwrap();
    let failed = build();
    drop(lock);
    assert!(!failed.status.success(), "{failed:?}");
    assert!(!String::from_utf8_lossy(&failed.stdout).contains("OK:"));
    assert_eq!(fs::read(&output).unwrap(), b"old");

    let success = build();
    assert!(success.status.success(), "{success:?}");
    assert_eq!(fs::read(output).unwrap(), b"new");
}
