//! One selected official language pack at a time. Only version-compatible raw translation
//! JSON from the pinned GitHub repository is eligible; this is not a code/plugin installer.
use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use ring::digest::{Context, SHA256};
use serde::Deserialize;

pub(super) const LATEST: &str =
    "https://api.github.com/repos/nmk-3/RustCode-Plugins/releases/latest";
pub(super) const DOWNLOAD: &str = "https://github.com/nmk-3/RustCode-Plugins/releases/download";
pub(super) const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
pub(super) const MAX_JSON: u64 = 1024 * 1024;

// Manifest IDs and locales of the built-in, data-only packs. No user-supplied
// path, URL, executable, extension, or identifier can extend this allowlist.
const PACKS: [(&str, &str); 9] = [
    ("chinese-simplified-language-pack", "zh-CN"),
    ("chinese-traditional-language-pack", "zh-TW"),
    ("french-language-pack", "fr"),
    ("german-language-pack", "de"),
    ("japanese-language-pack", "ja"),
    ("korean-language-pack", "ko"),
    ("portuguese-brazil-language-pack", "pt-BR"),
    ("russian-language-pack", "ru"),
    ("spanish-language-pack", "es"),
];

fn pack(id: &str) -> Option<(&'static str, &'static str)> {
    PACKS.into_iter().find(|(known, _)| *known == id)
}

pub(super) fn locale(id: &str) -> Option<&'static str> {
    pack(id).map(|(_, locale)| locale)
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Offer {
    pub(super) version: String,
    pub(super) sha256: [u8; 32],
    id: &'static str,
    size: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Failure {
    Network,
    Invalid,
    Cancelled,
}

#[derive(Deserialize)]
pub(super) struct Published {
    pub(super) tag_name: String,
    pub(super) draft: bool,
    pub(super) prerelease: bool,
    pub(super) assets: Vec<Asset>,
}

#[derive(Deserialize)]
pub(super) struct Asset {
    pub(super) name: String,
    pub(super) state: String,
    pub(super) browser_download_url: String,
    pub(super) size: u64,
    pub(super) digest: Option<String>,
}

pub(super) fn numbers(version: &str) -> Option<[u16; 3]> {
    let mut parts = version.split('.');
    let mut result = [0; 3];
    for n in &mut result {
        let part = parts.next()?;
        if part.is_empty()
            || !part.bytes().all(|b| b.is_ascii_digit())
            || (part.len() > 1 && part.starts_with('0'))
        {
            return None;
        }
        *n = part.parse().ok()?;
    }
    parts.next().is_none().then_some(result)
}

pub(super) fn newer(candidate: &str, current: &str) -> bool {
    match (numbers(candidate), numbers(current)) {
        (Some(a), Some(b)) => a > b,
        _ => false,
    }
}

fn filename(id: &str) -> String {
    format!("RustCode-v{APP_VERSION}-{id}.json")
}

fn url(id: &str, version: &str) -> String {
    format!("{DOWNLOAD}/v{version}/{}", filename(id))
}

pub(super) fn digest(value: &str) -> Option<[u8; 32]> {
    let hex = value.strip_prefix("sha256:")?;
    if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut bytes = [0; 32];
    for (i, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(bytes)
}

fn request_target(id: &str, current: &str) -> Result<&'static str, Failure> {
    let (known, _) = pack(id).ok_or(Failure::Invalid)?;
    if numbers(APP_VERSION).is_none() || numbers(current).is_none() {
        return Err(Failure::Invalid);
    }
    Ok(known)
}

fn parse(bytes: &[u8], id: &str, current: &str) -> Result<Option<Offer>, Failure> {
    let id = request_target(id, current)?;
    if bytes.len() as u64 > MAX_JSON {
        return Err(Failure::Invalid);
    }
    let latest: Published = serde_json::from_slice(bytes).map_err(|_| Failure::Invalid)?;
    if latest.draft || latest.prerelease {
        return Ok(None);
    }
    let version = latest.tag_name.strip_prefix('v').ok_or(Failure::Invalid)?;
    numbers(version).ok_or(Failure::Invalid)?;
    if !newer(version, current) {
        return Ok(None);
    }
    let name = filename(id);
    let mut candidates = latest.assets.iter().filter(|asset| asset.name == name);
    // The latest release can target other application versions/languages. Never
    // substitute a similar filename, a matching locale alone, or another pack.
    let Some(asset) = candidates.next() else {
        return Ok(None);
    };
    if candidates.next().is_some()
        || asset.state != "uploaded"
        || asset.browser_download_url != url(id, version)
        || !(1..=crate::i18n::MAX_PACK_BYTES).contains(&asset.size)
    {
        return Err(Failure::Invalid);
    }
    Ok(Some(Offer {
        version: version.to_owned(),
        sha256: asset
            .digest
            .as_deref()
            .and_then(digest)
            .ok_or(Failure::Invalid)?,
        id,
        size: asset.size,
    }))
}

pub(super) fn agent(seconds: u64) -> ureq::Agent {
    ureq::Agent::config_builder()
        .user_agent(concat!("RustCode/", env!("CARGO_PKG_VERSION")))
        .https_only(true)
        .max_redirects(0)
        .timeout_global(Some(Duration::from_secs(seconds)))
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_recv_body(Some(Duration::from_secs(seconds)))
        .http_status_as_error(false)
        .build()
        .into()
}

/// A release check reads metadata only. No translation payload is downloaded here.
pub(super) fn latest(id: &str, current: &str) -> Result<Option<Offer>, Failure> {
    let id = request_target(id, current)?;
    let mut response = agent(20)
        .get(LATEST)
        .header("Accept", "application/vnd.github+json")
        .header("Accept-Encoding", "identity")
        .call()
        .map_err(|_| Failure::Network)?;
    if response.status() == 404 {
        return Ok(None); // No public release yet.
    }
    if response.status() != 200 {
        return Err(Failure::Network);
    }
    let mut bytes = Vec::new();
    response
        .body_mut()
        .as_reader()
        .take(MAX_JSON + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Failure::Network)?;
    parse(&bytes, id, current)
}

pub(super) fn github_asset(location: &str) -> bool {
    location.parse::<ureq::http::Uri>().is_ok_and(|uri| {
        uri.scheme_str() == Some("https")
            && uri
                .authority()
                .is_some_and(|a| a.as_str() == "release-assets.githubusercontent.com")
            && uri.path().starts_with("/github-production-release-asset/")
            && uri.path().len() > "/github-production-release-asset/".len()
    })
}

pub(super) fn running(stop: &AtomicBool) -> Result<(), Failure> {
    if stop.load(Ordering::Relaxed) {
        Err(Failure::Cancelled)
    } else {
        Ok(())
    }
}

fn check_offer(offer: &Offer) -> Result<(), Failure> {
    if locale(offer.id).is_none()
        || numbers(&offer.version).is_none()
        || numbers(APP_VERSION).is_none()
        || !(1..=crate::i18n::MAX_PACK_BYTES).contains(&offer.size)
    {
        return Err(Failure::Invalid);
    }
    Ok(())
}

fn verified(reader: impl Read, offer: &Offer, stop: &AtomicBool) -> Result<String, Failure> {
    check_offer(offer)?;
    running(stop)?;
    let mut reader = reader.take(offer.size + 1);
    let mut bytes = Vec::with_capacity(offer.size as usize);
    let mut remaining = offer.size;
    let mut hash = Context::new(&SHA256);
    let mut buffer = [0; 8192];
    loop {
        running(stop)?;
        let n = reader.read(&mut buffer).map_err(|_| Failure::Network)?;
        if n == 0 {
            break;
        }
        remaining = remaining.checked_sub(n as u64).ok_or(Failure::Invalid)?;
        hash.update(&buffer[..n]);
        bytes.extend_from_slice(&buffer[..n]);
    }
    if remaining != 0 || hash.finish().as_ref() != offer.sha256 {
        return Err(Failure::Invalid);
    }
    running(stop)?;
    String::from_utf8(bytes).map_err(|_| Failure::Invalid)
}

/// Fetch exactly the selected official offer; follow only the one GitHub HTTPS
/// release storage redirect. The result is still data and must pass the existing
/// translation parser/policy before any caller applies or persists it.
pub(super) fn fetch(offer: &Offer, stop: &AtomicBool) -> Result<String, Failure> {
    running(stop)?;
    check_offer(offer)?;
    let agent = agent(30);
    let mut response = agent
        .get(url(offer.id, &offer.version))
        .header("Accept-Encoding", "identity")
        .call()
        .map_err(|_| Failure::Network)?;
    if matches!(response.status().as_u16(), 301 | 302 | 303 | 307 | 308) {
        let next = response
            .headers()
            .get("location")
            .and_then(|h| h.to_str().ok())
            .ok_or(Failure::Invalid)?;
        if !github_asset(next) {
            return Err(Failure::Invalid);
        }
        running(stop)?;
        response = agent
            .get(next)
            .header("Accept-Encoding", "identity")
            .call()
            .map_err(|_| Failure::Network)?;
    }
    if response.status() != 200 {
        return Err(Failure::Network);
    }
    verified(response.body_mut().as_reader(), offer, stop)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    const ID: &str = "japanese-language-pack";
    const PACK_VERSION: &str = "1.10.0";
    const BODY: &[u8] = b"{}";

    fn digest_text(bytes: &[u8]) -> String {
        let hash = ring::digest::digest(&SHA256, bytes);
        let mut value = String::from("sha256:");
        for byte in hash.as_ref() {
            use std::fmt::Write;
            write!(value, "{byte:02x}").unwrap();
        }
        value
    }

    fn asset(id: &str) -> Value {
        json!({
            "name": filename(id), "state": "uploaded",
            "size": BODY.len(), "digest": digest_text(BODY),
            "browser_download_url": url(id, PACK_VERSION),
        })
    }

    fn metadata() -> Value {
        json!({
            "tag_name": format!("v{PACK_VERSION}"), "draft": false, "prerelease": false,
            "assets": PACKS.iter().map(|(id, _)| asset(id)).collect::<Vec<_>>()
        })
    }

    fn parse_json(data: &Value, id: &str, current: &str) -> Result<Option<Offer>, Failure> {
        parse(&serde_json::to_vec(data).unwrap(), id, current)
    }

    fn fixture() -> Offer {
        parse_json(&metadata(), ID, "1.9.0").unwrap().unwrap()
    }

    #[test]
    fn pinned_catalog_and_exact_application_version() {
        let data = metadata();
        for (id, language) in PACKS {
            let offer = parse_json(&data, id, "1.9.0").unwrap().unwrap();
            assert_eq!(locale(id), Some(language));
            assert_eq!(offer.id, id);
            assert_eq!(offer.version, PACK_VERSION);
            assert_eq!(filename(id), format!("RustCode-v{APP_VERSION}-{id}.json"));
            assert_eq!(
                url(id, PACK_VERSION),
                format!("{DOWNLOAD}/v{PACK_VERSION}/RustCode-v{APP_VERSION}-{id}.json")
            );
        }
        for id in [
            "",
            "ja",
            "Japanese-language-pack",
            "../ja",
            "japanese-language-pack.zip",
            "evil",
        ] {
            assert!(locale(id).is_none());
            // Reject before any network operation.
            assert_eq!(latest(id, "1.0.0"), Err(Failure::Invalid));
        }
        assert_eq!(latest(ID, "v1.0.0"), Err(Failure::Invalid));
        let mut wrong_app = metadata();
        wrong_app["assets"] = json!([{
            "name":"RustCode-v65535.9.9-japanese-language-pack.json",
            "state":"uploaded","size": BODY.len(),"digest":digest_text(BODY),
            "browser_download_url":format!("{DOWNLOAD}/v{PACK_VERSION}/RustCode-v65535.9.9-japanese-language-pack.json")
        }]);
        assert_eq!(parse_json(&wrong_app, ID, "1.9.0"), Ok(None));
    }

    #[test]
    fn strict_stable_numeric_versions_never_downgrade() {
        assert!(newer("1.10.0", "1.9.9"));
        assert!(newer("65535.65535.65535", "65535.65535.65534"));
        assert!(!newer("1.9.9", "1.10.0"));
        assert!(!newer("1.10.0", "1.10.0"));
        for version in [
            "",
            "v1.2.3",
            "01.2.3",
            "1.2",
            "1.2.3.4",
            "1.2.3-beta",
            "1.2.3+build",
            "+1.2.3",
            "1.2.3/../x",
            "1.2.3 ",
            "65536.0.0",
            "1.65536.0",
            "1.0.65536",
            "18446744073709551616.0.0",
        ] {
            assert!(!newer(version, "1.0.0"));
            assert!(!newer("2.0.0", version));
        }
        let mut data = metadata();
        assert_eq!(parse_json(&data, ID, PACK_VERSION), Ok(None));
        assert_eq!(parse_json(&data, ID, "2.0.0"), Ok(None));
        data["draft"] = json!(true);
        assert_eq!(parse_json(&data, ID, "1.9.0"), Ok(None));
        data["draft"] = json!(false);
        data["prerelease"] = json!(true);
        assert_eq!(parse_json(&data, ID, "1.9.0"), Ok(None));
        data["prerelease"] = json!(false);
        data["tag_name"] = json!("v65536.0.0");
        assert_eq!(parse_json(&data, ID, "1.9.0"), Err(Failure::Invalid));
        assert_eq!(latest(ID, "65536.0.0"), Err(Failure::Invalid));
        let mut offer = fixture();
        offer.version = "1.65536.0".into();
        assert_eq!(
            fetch(&offer, &AtomicBool::new(false)),
            Err(Failure::Invalid)
        );
        data["tag_name"] = json!("v1.10.0/evil");
        assert_eq!(parse_json(&data, ID, "1.9.0"), Err(Failure::Invalid));
    }

    #[test]
    fn rejects_selected_asset_duplicates_bad_urls_sizes_or_digests() {
        let mut one = metadata();
        one["assets"] = json!([asset(ID), asset(ID)]);
        assert_eq!(parse_json(&one, ID, "1.0.0"), Err(Failure::Invalid));
        for (key, value) in [
            ("state", json!("new")),
            ("size", json!(0)),
            ("size", json!(crate::i18n::MAX_PACK_BYTES + 1)),
            ("digest", Value::Null),
            ("digest", json!("sha256:abc")),
            ("digest", json!(format!("sha512:{}", "0".repeat(64)))),
            (
                "browser_download_url",
                json!(format!(
                    "http://github.com/nmk-3/RustCode-Plugins/releases/download/v{PACK_VERSION}/{}",
                    filename(ID)
                )),
            ),
            (
                "browser_download_url",
                json!(format!(
                    "https://github.com/other/repo/releases/download/v{PACK_VERSION}/{}",
                    filename(ID)
                )),
            ),
            (
                "browser_download_url",
                json!(format!("{}?extra=1", url(ID, PACK_VERSION))),
            ),
        ] {
            let mut invalid = asset(ID);
            invalid[key] = value;
            one["assets"] = json!([invalid]);
            assert_eq!(parse_json(&one, ID, "1.0.0"), Err(Failure::Invalid));
        }
        // Another language's valid asset is never substituted.
        one["assets"] = json!([asset("french-language-pack")]);
        assert_eq!(parse_json(&one, ID, "1.0.0"), Ok(None));
        assert_eq!(
            parse(&vec![b' '; MAX_JSON as usize + 1], ID, "1.0.0"),
            Err(Failure::Invalid)
        );
    }

    #[test]
    fn only_known_github_release_storage_redirects() {
        let suffix = "/github-production-release-asset/123/signed?sig=abc";
        assert!(github_asset(&format!(
            "https://release-assets.githubusercontent.com{suffix}"
        )));
        for prefix in [
            "http://release-assets.githubusercontent.com",
            "https://release-assets.githubusercontent.com:444",
            "https://release-assets.githubusercontent.com.evil.example",
            "https://other@release-assets.githubusercontent.com",
            "https://example.org",
        ] {
            assert!(!github_asset(&format!("{prefix}{suffix}")));
        }
        assert!(!github_asset(
            "https://release-assets.githubusercontent.com/not-release"
        ));
        assert!(!github_asset(
            "https://release-assets.githubusercontent.com/github-production-release-asset/"
        ));
    }

    #[test]
    fn verifies_exact_size_digest_utf8_and_cancellation() {
        let mut offer = fixture();
        let stop = AtomicBool::new(false);
        assert_eq!(verified(BODY, &offer, &stop), Ok("{}".into()));
        for wrong in [b"{".as_slice(), b"[]", b"{} ", b"{{}}"] {
            assert_eq!(verified(wrong, &offer, &stop), Err(Failure::Invalid));
        }
        let invalid_utf8 = [0xff, 0xfe];
        offer.sha256 = digest(&digest_text(&invalid_utf8)).unwrap();
        assert_eq!(
            verified(invalid_utf8.as_slice(), &offer, &stop),
            Err(Failure::Invalid)
        );
        offer.size = crate::i18n::MAX_PACK_BYTES + 1;
        assert_eq!(verified(BODY, &offer, &stop), Err(Failure::Invalid));
        stop.store(true, Ordering::Relaxed);
        assert_eq!(fetch(&fixture(), &stop), Err(Failure::Cancelled)); // no network
    }
}
