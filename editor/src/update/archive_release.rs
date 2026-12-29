//! Only official stable RustCode archive assets are eligible. Metadata checks are independent
//! of download/apply, so showing an offer never fetches or stages executable content.
use crate::update::identity::{github_digest as sha256_digest, parse_version as numbers};
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use ring::digest::{Context, SHA256};
use serde::Deserialize;

const LATEST: &str = "https://api.github.com/repos/nmk-3/RustCode/releases/latest";
const DOWNLOAD: &str = "https://github.com/nmk-3/RustCode/releases/download";
const MAX_JSON: u64 = 1024 * 1024;
const MAX_ARCHIVE: u64 = 128 * 1024 * 1024;
// Keep the historical Intel bundles and the deliberate retirement gap.
// Official Intel distribution resumes from v1.0.0; its exact asset is still required.
const LAST_HISTORICAL_INTEL: [u16; 3] = [0, 3, 3];
const FIRST_RESTORED_INTEL: [u16; 3] = [1, 0, 0];

/// Four architecture-specific archive kinds. A machine normally requests only one.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ArchiveKind {
    WindowsZip,
    LinuxX64,
    MacArm64,
    MacX64,
}

impl ArchiveKind {
    pub(super) fn filename(self, version: &str) -> String {
        let suffix = match self {
            Self::WindowsZip => "windows-x64.zip",
            Self::LinuxX64 => "linux-x86_64.tar.xz",
            Self::MacArm64 => "macos-arm64-preview.zip",
            Self::MacX64 => "macos-x86_64-preview.zip",
        };
        format!("RustCode-v{version}-{suffix}")
    }

    fn eligible_version(self, version: &str) -> bool {
        numbers(version).is_some_and(|v| {
            self != Self::MacX64 || v <= LAST_HISTORICAL_INTEL || v >= FIRST_RESTORED_INTEL
        })
    }

    fn url(self, version: &str) -> String {
        format!("{DOWNLOAD}/v{version}/{}", self.filename(version))
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct ArchiveRelease {
    pub version: String,
    pub size: u64,
    pub sha256: [u8; 32],
    pub kind: ArchiveKind,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Failure {
    Network,
    Invalid,
    Disk,
    Cancelled,
    Busy,
}

#[derive(Deserialize)]
struct Published {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    state: String,
    browser_download_url: String,
    size: u64,
    digest: Option<String>,
}

fn parse(
    bytes: &[u8],
    current: &str,
    kind: ArchiveKind,
) -> Result<Option<ArchiveRelease>, Failure> {
    if bytes.len() as u64 > MAX_JSON {
        return Err(Failure::Invalid);
    }
    let published: Published = serde_json::from_slice(bytes).map_err(|_| Failure::Invalid)?;
    if published.draft || published.prerelease {
        return Ok(None);
    }
    let version = published
        .tag_name
        .strip_prefix('v')
        .ok_or(Failure::Invalid)?;
    if numbers(version).ok_or(Failure::Invalid)? <= numbers(current).ok_or(Failure::Invalid)? {
        return Ok(None);
    }
    if !kind.eligible_version(version) {
        return Ok(None); // No official Intel archive during the retirement gap.
    }
    let name = kind.filename(version);
    let mut candidates = published.assets.iter().filter(|a| a.name == name);
    let asset = candidates.next().ok_or(Failure::Invalid)?;
    if candidates.next().is_some()
        || asset.state != "uploaded"
        || asset.browser_download_url != kind.url(version)
        || !(1..=MAX_ARCHIVE).contains(&asset.size)
    {
        return Err(Failure::Invalid);
    }
    Ok(Some(ArchiveRelease {
        version: version.to_owned(),
        kind,
        size: asset.size,
        sha256: asset
            .digest
            .as_deref()
            .and_then(sha256_digest)
            .ok_or(Failure::Invalid)?,
    }))
}

fn agent(seconds: u64) -> ureq::Agent {
    ureq::Agent::config_builder()
        .user_agent(concat!("RustCode/", env!("CARGO_PKG_VERSION")))
        .https_only(true)
        .max_redirects(0)
        .timeout_global(Some(Duration::from_secs(seconds)))
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_recv_body(Some(Duration::from_secs(seconds)))
        .build()
        .into()
}

pub(super) fn latest(current: &str, kind: ArchiveKind) -> Result<Option<ArchiveRelease>, Failure> {
    let mut res = agent(20)
        .get(LATEST)
        .header("Accept", "application/vnd.github+json")
        .call()
        .map_err(|_| Failure::Network)?;
    if res.status() != 200 {
        return Err(Failure::Network);
    }
    let mut json = Vec::new();
    res.body_mut()
        .as_reader()
        .take(MAX_JSON + 1)
        .read_to_end(&mut json)
        .map_err(|_| Failure::Network)?;
    parse(&json, current, kind)
}

pub(super) fn github_asset(location: &str) -> bool {
    location.parse::<ureq::http::Uri>().is_ok_and(|uri| {
        uri.scheme_str() == Some("https")
            && uri
                .authority()
                .is_some_and(|a| a.as_str() == "release-assets.githubusercontent.com")
            && uri.path().starts_with("/github-production-release-asset/")
    })
}

fn running(stop: &AtomicBool) -> Result<(), Failure> {
    if stop.load(Ordering::Relaxed) {
        Err(Failure::Cancelled)
    } else {
        Ok(())
    }
}

fn verify(
    reader: impl Read,
    dst: &mut impl Write,
    release: &ArchiveRelease,
    stop: &AtomicBool,
) -> Result<(), Failure> {
    if !(1..=MAX_ARCHIVE).contains(&release.size) {
        return Err(Failure::Invalid);
    }
    let mut input = reader.take(release.size + 1);
    let mut remaining = release.size;
    let mut buffer = [0; 32 * 1024];
    let mut hash = Context::new(&SHA256);
    loop {
        running(stop)?;
        let n = input.read(&mut buffer).map_err(|_| Failure::Network)?;
        if n == 0 {
            break;
        }
        remaining = remaining.checked_sub(n as u64).ok_or(Failure::Invalid)?;
        hash.update(&buffer[..n]);
        dst.write_all(&buffer[..n]).map_err(|_| Failure::Disk)?;
    }
    if remaining != 0 || hash.finish().as_ref() != release.sha256 {
        return Err(Failure::Invalid);
    }
    dst.flush().map_err(|_| Failure::Disk)?;
    running(stop)
}

/// Write only to a fresh, private staging file. Bytes are untrusted until this returns Ok;
/// on any failure the caller must discard that file and leave the installed app untouched.
pub(super) fn download_verified(
    release: &ArchiveRelease,
    dst: &mut impl Write,
    stop: &AtomicBool,
) -> Result<(), Failure> {
    running(stop)?;
    if !release.kind.eligible_version(&release.version) || !(1..=MAX_ARCHIVE).contains(&release.size) {
        return Err(Failure::Invalid);
    }
    let agent = agent(180);
    let mut res = agent
        .get(release.kind.url(&release.version))
        .call()
        .map_err(|_| Failure::Network)?;
    if matches!(res.status().as_u16(), 301 | 302 | 303 | 307 | 308) {
        let next = res
            .headers()
            .get("location")
            .and_then(|h| h.to_str().ok())
            .ok_or(Failure::Invalid)?;
        if !github_asset(next) {
            return Err(Failure::Invalid);
        }
        running(stop)?;
        res = agent.get(next).call().map_err(|_| Failure::Network)?;
    }
    if res.status() != 200 {
        return Err(Failure::Network);
    }
    verify(res.body_mut().as_reader(), dst, release, stop)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    const KIND: ArchiveKind = ArchiveKind::WindowsZip;
    const VERSION: &str = "0.10.0";
    const ABC_SHA: &str = "sha256:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

    fn metadata(kind: ArchiveKind) -> Value {
        json!({"tag_name":"v0.10.0","draft":false,"prerelease":false,
               "assets":[{"name":kind.filename(VERSION),"state":"uploaded","size":3,
                          "digest":ABC_SHA,"browser_download_url":kind.url(VERSION)}]})
    }

    fn parse_json(json: &Value, kind: ArchiveKind) -> Result<Option<ArchiveRelease>, Failure> {
        parse(&serde_json::to_vec(json).unwrap(), "0.9.0", kind)
    }

    #[test]
    fn recognizes_only_the_exact_archive_for_each_target() {
        for (kind, name) in [
            (KIND, "RustCode-v0.10.0-windows-x64.zip"),
            (
                ArchiveKind::LinuxX64,
                "RustCode-v0.10.0-linux-x86_64.tar.xz",
            ),
            (
                ArchiveKind::MacArm64,
                "RustCode-v0.10.0-macos-arm64-preview.zip",
            ),
        ] {
            let data = metadata(kind);
            let offer = parse_json(&data, kind).unwrap().unwrap();
            assert_eq!(kind.filename(&offer.version), name);
            assert_eq!((offer.kind, offer.size), (kind, 3));
            if kind != KIND {
                assert_eq!(parse_json(&data, KIND), Err(Failure::Invalid));
            }
        }
    }

    #[test]
    fn intel_mac_restores_distribution_without_filling_the_retirement_gap() {
        let intel = ArchiveKind::MacX64;
        let arm = ArchiveKind::MacArm64;
        let metadata_for = |kind: ArchiveKind, version: &str| {
            json!({"tag_name": format!("v{version}"), "draft":false, "prerelease":false,
                "assets":[{"name":kind.filename(version), "state":"uploaded", "size":3,
                    "digest":ABC_SHA,"browser_download_url":kind.url(version)}]})
        };
        let parse_for = |data: &Value, current: &str, kind: ArchiveKind| {
            parse(&serde_json::to_vec(data).unwrap(), current, kind)
        };
        let last = "0.3.3";
        let historical = metadata_for(intel, last);
        let offer = parse_for(&historical, "0.3.2", intel).unwrap().unwrap();
        assert_eq!((offer.kind, offer.version.as_str()), (intel, last));
        assert_eq!(intel.filename(last), "RustCode-v0.3.3-macos-x86_64-preview.zip");
        assert_eq!(parse_for(&historical, last, intel), Ok(None));

        for gap in ["0.3.4", "0.10.0", "0.65535.65535"] {
            let arm_only = metadata_for(arm, gap);
            assert_eq!(parse_for(&arm_only, last, intel), Ok(None));
            assert_eq!(parse_for(&arm_only, last, arm).unwrap().unwrap().kind, arm);
            assert_eq!(parse_for(&metadata_for(intel, gap), last, intel), Ok(None));
            let mut ineligible = offer.clone();
            ineligible.version = gap.into();
            assert_eq!(
                download_verified(&ineligible, &mut Vec::new(), &AtomicBool::new(false)),
                Err(Failure::Invalid)
            );
        }

        for restored in ["1.0.0", "1.0.1", "2.0.0"] {
            let intel_only = metadata_for(intel, restored);
            let arm_only = metadata_for(arm, restored);
            assert_eq!(parse_for(&intel_only, last, arm), Err(Failure::Invalid));
            assert_eq!(parse_for(&arm_only, last, intel), Err(Failure::Invalid));
            let mut both = intel_only.clone();
            both["assets"].as_array_mut().unwrap().push(arm_only["assets"][0].clone());
            for kind in [intel, arm] {
                let selected = parse_for(&both, last, kind).unwrap().unwrap();
                assert_eq!((selected.kind, selected.version.as_str()), (kind, restored));
                assert_eq!(parse_for(&both, restored, kind), Ok(None));
                assert_eq!(parse_for(&both, "3.0.0", kind), Ok(None));
            }
        }
    }

    #[test]
    fn no_offer_for_drafts_prereleases_same_version_or_downgrades() {
        for key in ["draft", "prerelease"] {
            let mut data = metadata(KIND);
            data[key] = true.into();
            assert_eq!(parse_json(&data, KIND), Ok(None));
        }
        let data = serde_json::to_vec(&metadata(KIND)).unwrap();
        for current in [VERSION, "1.0.0"] {
            assert_eq!(parse(&data, current, KIND), Ok(None));
        }
        for tag in ["latest", "v01.0.0", "v0.10.0-beta", "v0.10", "v0.65536.0"] {
            let mut data = metadata(KIND);
            data["tag_name"] = tag.into();
            assert_eq!(parse_json(&data, KIND), Err(Failure::Invalid));
        }
    }

    #[test]
    fn rejects_duplicate_assets_wrong_urls_sizes_or_missing_digests() {
        let mut duplicate = metadata(KIND);
        let asset = duplicate["assets"][0].clone();
        duplicate["assets"].as_array_mut().unwrap().push(asset);
        assert_eq!(parse_json(&duplicate, KIND), Err(Failure::Invalid));
        for (key, value) in [
            ("name", json!("RustCode-v0.10.0-windows-x64-setup.exe")),
            (
                "browser_download_url",
                json!("https://example.org/file.zip"),
            ),
            ("state", json!("new")),
            ("size", json!(0)),
            ("size", json!(MAX_ARCHIVE + 1)),
            ("digest", Value::Null),
            ("digest", json!("sha256:bad")),
        ] {
            let mut data = metadata(KIND);
            data["assets"][0][key] = value;
            assert_eq!(parse_json(&data, KIND), Err(Failure::Invalid));
        }
    }

    #[test]
    fn allows_only_github_release_storage_redirects() {
        let path = "/github-production-release-asset/1234/asset?q=signature";
        assert!(github_asset(&format!(
            "https://release-assets.githubusercontent.com{path}"
        )));
        for prefix in [
            "http://release-assets.githubusercontent.com",
            "https://example.org",
            "https://release-assets.githubusercontent.com:444",
            "https://user@release-assets.githubusercontent.com",
        ] {
            assert!(!github_asset(&format!("{prefix}{path}")));
        }
        assert!(!github_asset(
            "https://release-assets.githubusercontent.com/elsewhere"
        ));
    }

    #[test]
    fn exact_verified_bytes_only_and_cancellation_preserved() {
        let release = parse_json(&metadata(KIND), KIND).unwrap().unwrap();
        let stop = AtomicBool::new(false);
        let mut out = Vec::new();
        assert_eq!(verify(&b"abc"[..], &mut out, &release, &stop), Ok(()));
        assert_eq!(out, b"abc");
        for wrong in [b"ab".as_slice(), b"abd", b"abcd"] {
            let mut temp = Vec::new();
            assert_eq!(
                verify(wrong, &mut temp, &release, &stop),
                Err(Failure::Invalid)
            );
            assert!(temp.len() as u64 <= release.size);
        }
        stop.store(true, Ordering::Relaxed);
        assert_eq!(
            download_verified(&release, &mut Vec::new(), &stop),
            Err(Failure::Cancelled)
        );
    }
}
