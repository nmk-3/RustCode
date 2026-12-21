//! GitHub の公開リリースを確認する。実行するファイルの URL はタグと決め打ちの名前から組み立てる。
use std::io::Read;
use std::time::Duration;

use serde::Deserialize;

use super::Failure;

const LATEST: &str = "https://api.github.com/repos/nmk-3/RustCode/releases/latest";
const DOWNLOAD: &str = "https://github.com/nmk-3/RustCode/releases/download";
const MAX_JSON: u64 = 1024 * 1024;
const MAX_SETUP: u64 = 128 * 1024 * 1024;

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

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Release {
    pub version: String,
    pub size: u64,
    pub sha256: [u8; 32],
}

pub(super) fn filename(version: &str) -> String {
    format!("RustCode-v{version}-windows-x64-setup.exe")
}

pub(super) fn version_of_filename(name: &str) -> Option<&str> {
    name.strip_prefix("RustCode-v")?.strip_suffix("-windows-x64-setup.exe")
}

fn url(version: &str) -> String {
    format!("{DOWNLOAD}/v{version}/{}", filename(version))
}

/// 配布スクリプトと同じ 3 要素の安定版だけを受け付ける。0.10 は 0.9 より新しい。
pub(super) fn numbers(version: &str) -> Option<[u16; 3]> {
    let mut parts = version.split('.');
    let mut result = [0; 3];
    for item in &mut result {
        let part = parts.next()?;
        *item = part.parse().ok()?;
        if part != item.to_string() {
            return None;
        }
    }
    parts.next().is_none().then_some(result)
}

fn digest(text: &str) -> Option<[u8; 32]> {
    let hex = text.strip_prefix("sha256:")?;
    if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut hash = [0; 32];
    for (i, byte) in hash.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(hash)
}

pub(super) fn parse(bytes: &[u8], current: &str) -> Result<Option<Release>, Failure> {
    let release: Published = serde_json::from_slice(bytes).map_err(|_| Failure::Invalid)?;
    if release.draft || release.prerelease {
        return Ok(None);
    }
    let version = release.tag_name.strip_prefix('v').ok_or(Failure::Invalid)?;
    if numbers(version).ok_or(Failure::Invalid)? <= numbers(current).ok_or(Failure::Invalid)? {
        return Ok(None);
    }
    let name = filename(version);
    let mut matches = release.assets.iter().filter(|a| a.name == name);
    let asset = matches.next().ok_or(Failure::Invalid)?;
    if matches.next().is_some()
        || asset.state != "uploaded"
        || asset.browser_download_url != url(version)
        || !(1..=MAX_SETUP).contains(&asset.size)
    {
        return Err(Failure::Invalid);
    }
    let sha256 = asset.digest.as_deref().and_then(digest).ok_or(Failure::Invalid)?;
    Ok(Some(Release {
        version: version.into(),
        size: asset.size,
        sha256,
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

pub(super) fn latest(current: &str) -> Result<Option<Release>, Failure> {
    let mut response = agent(20)
        .get(LATEST)
        .header("Accept", "application/vnd.github+json")
        .call()
        .map_err(|_| Failure::Network)?;
    if response.status() != 200 {
        return Err(Failure::Network);
    }
    let mut buf = Vec::new();
    response
        .body_mut()
        .as_reader()
        .take(MAX_JSON + 1)
        .read_to_end(&mut buf)
        .map_err(|_| Failure::Network)?;
    if buf.len() as u64 > MAX_JSON {
        return Err(Failure::Invalid);
    }
    parse(&buf, current)
}

/// GitHub が発行する一時 URL のみ。別のホストや資格情報を含んだ URL には転送しない。
pub(super) fn github_asset(location: &str) -> bool {
    location.parse::<ureq::http::Uri>().is_ok_and(|uri| {
        uri.scheme_str() == Some("https")
            && uri
                .authority()
                .is_some_and(|a| a.as_str() == "release-assets.githubusercontent.com")
            && uri.path().starts_with("/github-production-release-asset/")
    })
}

pub(super) fn download(release: &Release) -> Result<ureq::Body, Failure> {
    let agent = agent(180);
    let mut response = agent.get(url(&release.version)).call().map_err(|_| Failure::Network)?;
    if response.status().is_redirection() {
        let next = response
            .headers()
            .get("location")
            .and_then(|h| h.to_str().ok())
            .ok_or(Failure::Invalid)?;
        if !github_asset(next) {
            return Err(Failure::Invalid);
        }
        response = agent.get(next).call().map_err(|_| Failure::Network)?;
    }
    if response.status() != 200 {
        return Err(Failure::Network);
    }
    Ok(response.into_body())
}
