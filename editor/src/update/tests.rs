use std::io::Cursor;
use std::sync::atomic::AtomicBool;

use ring::digest::{SHA256, digest};
use serde_json::json;

use super::*;
use release::Release;

const BYTES: &[u8] = b"RustCode test payload";

fn asset() -> Release {
    Release {
        version: "0.10.1".into(),
        size: BYTES.len() as u64,
        sha256: digest(&SHA256, BYTES).as_ref().try_into().unwrap(),
    }
}

fn published() -> serde_json::Value {
    let asset = asset();
    let sha: String = asset.sha256.iter().map(|b| format!("{b:02x}")).collect();
    let name = release::filename(&asset.version);
    json!({
        "tag_name":"v0.10.1", "draft":false, "prerelease":false,
        "assets":[{
            "name":name, "state":"uploaded", "size":asset.size,
            "browser_download_url":format!("https://github.com/nmk-3/RustCode/releases/download/v0.10.1/{name}"),
            "digest":format!("sha256:{sha}")
        }]
    })
}

#[test]
fn accepts_only_newer_stable_versions_of_the_expected_installer() {
    let data = published();
    let bytes = serde_json::to_vec(&data).unwrap();
    assert_eq!(release::parse(&bytes, "0.9.9"), Ok(Some(asset())));
    for current in ["0.10.1", "0.11.0", "1.0.0"] {
        assert_eq!(release::parse(&bytes, current), Ok(None));
    }
    for field in ["draft", "prerelease"] {
        let mut skipped = data.clone();
        skipped[field] = json!(true);
        assert_eq!(
            release::parse(&serde_json::to_vec(&skipped).unwrap(), "0.1.0"),
            Ok(None)
        );
    }
    for version in [
        "1.0.0",
        "v1.2",
        "v1.0.0-beta",
        "v1.2.3.4",
        "v01.0.0",
        "v1.2.+3",
        "v1.2.65536",
        "v1/../3",
    ] {
        let mut bad = data.clone();
        bad["tag_name"] = json!(version);
        assert!(
            release::parse(&serde_json::to_vec(&bad).unwrap(), "0.1.0").is_err(),
            "{version}"
        );
    }
}

#[test]
fn missing_duplicate_oversized_or_unverified_assets_are_rejected() {
    let mut data = published();
    let file = data["assets"][0].clone();
    let reject = |v: &serde_json::Value| {
        assert_eq!(
            release::parse(&serde_json::to_vec(v).unwrap(), "0.1.0"),
            Err(Failure::Invalid)
        );
    };
    for (key, value) in [
        ("name", json!("RustCode-v0.10.1-windows-x64.zip")),
        ("state", json!("open")),
        ("size", json!(0)),
        ("size", json!(200_000_000)),
        ("digest", json!(null)),
        ("digest", json!("sha256:ff")),
        ("digest", json!(format!("sha256:{}", "+f".repeat(32)))),
        ("browser_download_url", json!("https://example.com/update.exe")),
    ] {
        let mut invalid = data.clone();
        invalid["assets"][0][key] = value;
        reject(&invalid);
    }
    data["assets"] = json!([file, file]);
    reject(&data);
    data["assets"] = json!([]);
    reject(&data);
}

#[test]
fn redirects_have_to_be_github_release_assets_over_https() {
    let host = "release-assets.githubusercontent.com";
    let path = "/github-production-release-asset/123/456?download=1";
    assert!(release::github_asset(&format!("https://{host}{path}")));
    for base in [
        format!("http://{host}"),
        format!("https://{host}.example.com"),
        format!("https://{host}@example.com"),
        format!("https://user@{host}"),
        format!("https://{host}:8888"),
        format!("https://{host}/other"),
        "file:///temp".into(),
    ] {
        assert!(!release::github_asset(&format!("{base}{path}")), "{base}");
    }
}

#[test]
fn incomplete_cancelled_and_tampered_downloads_never_become_ready() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let stop = AtomicBool::new(false);
    let file = asset();
    for bytes in [BYTES[..5].to_vec(), vec![0; BYTES.len()], vec![0; BYTES.len() + 1]] {
        let result = install::prepare(dir, &file, &stop, || Ok(Cursor::new(bytes)));
        assert!(matches!(result, Err(Failure::Invalid)));
        assert_eq!(dir.read_dir().unwrap().count(), 0);
    }
    let result = install::prepare(dir, &file, &stop, || {
        stop.store(true, Ordering::Relaxed);
        Ok(BYTES)
    });
    assert!(matches!(result, Err(Failure::Cancelled)));
    assert_eq!(dir.read_dir().unwrap().count(), 0);
    stop.store(false, Ordering::Relaxed);
    let ready = install::prepare(dir, &file, &stop, || Ok(BYTES)).unwrap();
    let path = dir.join(release::filename(&file.version));
    #[cfg(windows)]
    assert!(std::fs::write(&path, b"modified").is_err());
    drop(ready);
    let cached = install::prepare(dir, &file, &stop, || -> Result<&[u8], Failure> {
        panic!("downloaded twice")
    });
    assert!(cached.is_ok());
    drop(cached);
    std::fs::write(&path, vec![0; BYTES.len()]).unwrap();
    let invalid = install::prepare(dir, &file, &stop, || Ok(&b"bad"[..]));
    assert!(matches!(invalid, Err(Failure::Invalid)));
}

#[test]
fn only_the_last_window_can_start_setup() {
    let dir = tempfile::tempdir().unwrap();
    let first = Installation::open(dir.path().into()).unwrap();
    let second = Installation::open(dir.path().into()).unwrap();
    assert!(!first.last_window());
    drop(first);
    assert!(second.last_window());
    assert!(Installation::open(dir.path().into()).is_err());
}

#[test]
fn disabling_updates_cancels_work_and_discards_even_a_ready_setup() {
    let ctx = egui::Context::default();
    let mut updater = Updater::default();
    assert!(updater.poll(&ctx, true).is_none());
    assert!(updater.job.is_none());
    let dir = tempfile::tempdir().unwrap();
    updater.installation = Some(Installation::open(dir.path().into()).unwrap());
    let stop = Arc::new(AtomicBool::new(false));
    let (sender, inbox) = mpsc::channel();
    updater.job = Some(Job {
        stop: stop.clone(),
        inbox,
        manual: false,
    });
    assert!(updater.poll(&ctx, false).is_none());
    assert!(stop.load(Ordering::Relaxed));
    assert!(sender.send(Message::Finished(Ok(None))).is_err());
    assert!(updater.job.is_none());
    let (sender, inbox) = mpsc::channel();
    let stop = Arc::new(AtomicBool::new(false));
    updater.job = Some(Job {
        stop: stop.clone(),
        inbox,
        manual: true,
    });
    let ready = install::prepare(dir.path(), &asset(), &stop, || Ok(BYTES)).unwrap();
    sender.send(Message::Finished(Ok(Some(ready)))).unwrap();
    assert!(updater.poll(&ctx, true).unwrap().contains("0.10.1"));
    assert!(updater.ready.is_some());
    updater.poll(&ctx, false);
    assert!(updater.ready.is_none() && updater.job.is_none());
    updater.check_now(&ctx, false);
    assert!(updater.job.is_none());
}

#[test]
fn cleanup_removes_only_current_and_older_installers() {
    let dir = tempfile::tempdir().unwrap();
    let keep = [
        release::filename("0.1.2"),
        release::filename("0.10.0"),
        "windows.lock".into(),
        "unrelated.exe".into(),
    ];
    let remove = [release::filename("0.1.0"), release::filename("0.1.1")];
    for name in keep.iter().chain(&remove) {
        std::fs::write(dir.path().join(name), b"x").unwrap();
    }
    install::cleanup_old(dir.path(), "0.1.1");
    for name in &remove {
        assert!(!dir.path().join(name).exists(), "should remove {name}");
    }
    for name in &keep {
        assert!(dir.path().join(name).is_file(), "should keep {name}");
    }
}

/// 必要なときだけ公開 API と実際の配布物で HTTPS、転送、検証を確認する。実行はしない。
#[test]
fn verify_published_setup_when_requested() {
    if std::env::var_os("RUSTCODE_TEST_RELEASE_DOWNLOAD").is_none() {
        return;
    }
    let file = release::latest("0.0.0").unwrap().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let ready = install::prepare(dir.path(), &file, &AtomicBool::new(false), || {
        Ok(release::download(&file)?.into_reader())
    })
    .unwrap();
    assert_eq!(ready.version, file.version);
    eprintln!("Verified RustCode {} ({} bytes)", ready.version, file.size);
}
