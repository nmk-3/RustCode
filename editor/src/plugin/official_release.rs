//! One selected official language pack at a time. Only version-compatible raw translation
//! JSON from the pinned GitHub repository is eligible; this is not a code/plugin installer.
pub(super) use crate::update::identity::{github_digest as digest, parse_version as numbers};
use std::collections::HashSet;
use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use ring::digest::{Context, SHA256};
use serde::Deserialize;

const RELEASES: &str = "https://api.github.com/repos/nmk-3/RustCode-Plugins/releases";
const PAGE_SIZE: usize = 8;
const MAX_PAGES: usize = 4;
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

pub(super) fn tag_version(tag: &str) -> Result<[u16; 3], Failure> {
    numbers(tag.strip_prefix('v').ok_or(Failure::Invalid)?).ok_or(Failure::Invalid)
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

fn request_target(id: &str, current: &str) -> Result<&'static str, Failure> {
    let (known, _) = pack(id).ok_or(Failure::Invalid)?;
    if numbers(APP_VERSION).is_none() || numbers(current).is_none() {
        return Err(Failure::Invalid);
    }
    Ok(known)
}

fn language_offer(latest: &Published, id: &'static str, version: &str) -> Result<Offer, Failure> {
    let name = filename(id);
    let mut candidates = latest.assets.iter().filter(|asset| asset.name == name);
    let asset = candidates.next().ok_or(Failure::Invalid)?;
    if candidates.next().is_some()
        || asset.state != "uploaded"
        || asset.browser_download_url != url(id, version)
        || !(1..=crate::i18n::MAX_PACK_BYTES).contains(&asset.size)
    {
        return Err(Failure::Invalid);
    }
    Ok(Offer {
        version: version.to_owned(),
        sha256: asset
            .digest
            .as_deref()
            .and_then(digest)
            .ok_or(Failure::Invalid)?,
        id,
        size: asset.size,
    })
}

pub(super) fn parse_metadata(bytes: &[u8]) -> Result<Published, Failure> {
    if bytes.len() as u64 > MAX_JSON {
        return Err(Failure::Invalid);
    }
    serde_json::from_slice(bytes).map_err(|_| Failure::Invalid)
}

fn parse_history_page(bytes: &[u8]) -> Result<Vec<Published>, Failure> {
    if bytes.len() as u64 > MAX_JSON {
        return Err(Failure::Invalid);
    }
    let releases: Vec<Published> = serde_json::from_slice(bytes).map_err(|_| Failure::Invalid)?;
    if releases.len() > PAGE_SIZE {
        return Err(Failure::Invalid);
    }
    Ok(releases)
}

// Select the highest numeric stable tag carrying ANY of the exact requested
// asset names among at most 32 recent releases. In particular, one member of
// a runtime pair is relevant, not an excuse to fall back past a broken pair.
// Only keep one selected result and one metadata page in memory.
//
// GitHub's Latest designation, publication time and list order need not
// agree with numeric version order. Scan the whole bounded horizon, and
// retain an error for the highest matching offer rather than silently using a
// lower tag. A malformed relevant tag has no safe order, so reject it.
pub(super) fn scan_compatible<T>(
    current: &str,
    names: &[&str],
    stop: &AtomicBool,
    mut load_page: impl FnMut(usize, &AtomicBool) -> Result<Vec<Published>, Failure>,
    mut select: impl FnMut(&Published, &str) -> Result<T, Failure>,
) -> Result<Option<T>, Failure> {
    running(stop)?;
    let current = numbers(current).ok_or(Failure::Invalid)?;
    if !(1..=2).contains(&names.len()) || names.iter().any(|name| name.is_empty()) {
        return Err(Failure::Invalid);
    }
    let mut seen = HashSet::new();
    let mut best = None;
    for page in 1..=MAX_PAGES {
        running(stop)?;
        let releases = load_page(page, stop)?;
        running(stop)?;
        if releases.len() > PAGE_SIZE {
            return Err(Failure::Invalid);
        }
        let last = releases.len() < PAGE_SIZE;
        for published in &releases {
            running(stop)?;
            if published.draft || published.prerelease {
                continue;
            }
            let relevant = published.assets.iter().any(|asset| names.contains(&asset.name.as_str()));
            let version = match tag_version(&published.tag_name) {
                Ok(version) => version,
                Err(_) if relevant => return Err(Failure::Invalid),
                Err(_) => continue,
            };
            // A duplicate stable tag can indicate inconsistent pagination; do
            // not use either copy, even if only one claims it has our asset.
            if !seen.insert(version) {
                return Err(Failure::Invalid);
            }
            if relevant && version > current
                && best.as_ref().is_none_or(|(best_version, _)| version > *best_version)
            {
                let version_text = published.tag_name.strip_prefix('v').ok_or(Failure::Invalid)?;
                best = Some((version, select(published, version_text)));
            }
        }
        if last {
            break;
        }
    }
    running(stop)?;
    // If a target was omitted throughout the bounded horizon, leave the
    // installed/bundled data unchanged. Never search unbounded history.
    best.map(|(_, result)| result).transpose()
}

#[cfg(test)]
fn parse(bytes: &[u8], id: &str, current: &str) -> Result<Option<Offer>, Failure> {
    let id = request_target(id, current)?;
    let name = filename(id);
    let mut published = Some(parse_metadata(bytes)?);
    scan_compatible(
        current,
        &[&name],
        &AtomicBool::new(false),
        |_, _| Ok(published.take().into_iter().collect()),
        |release, version| language_offer(release, id, version),
    )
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

fn metadata_bytes(
    agent: &ureq::Agent,
    url: &str,
    stop: &AtomicBool,
) -> Result<Option<Vec<u8>>, Failure> {
    running(stop)?;
    // All callers use URLs constructed from the pinned repository and either a
    // validated numeric tag or a fixed, bounded page number. No redirects.
    let response = agent
        .get(url)
        .header("Accept", "application/vnd.github+json")
        .header("Accept-Encoding", "identity")
        .call();
    running(stop)?;
    let mut response = response.map_err(|_| Failure::Network)?;
    if response.status() == 404 {
        return Ok(None);
    }
    if response.status() != 200 {
        return Err(Failure::Network);
    }
    Ok(Some(read_metadata(response.body_mut().as_reader(), stop)?))
}

fn read_metadata(reader: impl Read, stop: &AtomicBool) -> Result<Vec<u8>, Failure> {
    let mut reader = reader.take(MAX_JSON + 1);
    let mut bytes = Vec::new();
    let mut remaining = MAX_JSON;
    let mut buffer = [0; 8192];
    loop {
        running(stop)?;
        let read = reader.read(&mut buffer);
        running(stop)?;
        let n = read.map_err(|_| Failure::Network)?;
        if n == 0 {
            break;
        }
        remaining = remaining.checked_sub(n as u64).ok_or(Failure::Invalid)?;
        bytes.extend_from_slice(&buffer[..n]);
    }
    Ok(bytes)
}

fn history_url(page: usize) -> Result<String, Failure> {
    if !(1..=MAX_PAGES).contains(&page) {
        return Err(Failure::Invalid);
    }
    Ok(format!("{RELEASES}?per_page={PAGE_SIZE}&page={page}"))
}

/// Historical metadata is the only authority for an already enrolled receipt;
/// it is fetched by its exact canonical tag, not chosen through the history list.
pub(super) fn prior(tag: &str, stop: &AtomicBool) -> Result<Option<Published>, Failure> {
    tag_version(tag)?;
    metadata_bytes(&agent(20), &format!("{RELEASES}/tags/{tag}"), stop)?
        .map(|bytes| parse_metadata(&bytes))
        .transpose()
}

pub(super) fn latest_compatible<T>(
    current: &str,
    names: &[&str],
    stop: &AtomicBool,
    select: impl FnMut(&Published, &str) -> Result<T, Failure>,
) -> Result<Option<T>, Failure> {
    // The usual small repository takes a single metadata request. A larger
    // history uses at most four requests, each with the normal network bound;
    // rate-limit/transport errors stop the whole check without retries.
    let agent = agent(15);
    scan_compatible(
        current,
        names,
        stop,
        |page, stop| match metadata_bytes(&agent, &history_url(page)?, stop)? {
            Some(bytes) => parse_history_page(&bytes),
            None if page == 1 => Ok(Vec::new()), // unavailable/no public repository
            None => Err(Failure::Network), // incomplete scan; do not use a partial result
        },
        select,
    )
}

/// A release check reads metadata only. No translation payload is downloaded here.
pub(super) fn latest(id: &str, current: &str, stop: &AtomicBool) -> Result<Option<Offer>, Failure> {
    let id = request_target(id, current)?;
    let name = filename(id);
    latest_compatible(current, &[&name], stop, |published, version| {
        language_offer(published, id, version)
    })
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

    fn asset_for(id: &str, core: &str, version: &str) -> Value {
        let name = format!("RustCode-v{core}-{id}.json");
        json!({
            "name": name, "state": "uploaded",
            "size": BODY.len(), "digest": digest_text(BODY),
            "browser_download_url": format!("{DOWNLOAD}/v{version}/{name}"),
        })
    }

    fn publication(version: &str, assets: Vec<Value>) -> Value {
        json!({
            "tag_name": format!("v{version}"), "draft": false, "prerelease": false,
            "assets": assets,
        })
    }

    fn history(pages: Vec<Vec<Value>>, current: &str) -> Result<Option<Offer>, Failure> {
        let name = filename(ID);
        let mut pages = pages.into_iter();
        scan_compatible(
            current,
            &[&name],
            &AtomicBool::new(false),
            |_, _| parse_history_page(&serde_json::to_vec(&pages.next().unwrap_or_default()).unwrap()),
            |published, version| language_offer(published, ID, version),
        )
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
    fn history_finds_exact_selected_language_core_by_numeric_tag() {
        let selected = |v| publication(v, vec![asset_for(ID, APP_VERSION, v)]);
        // Newer/current GitHub Latest may omit this language or target only a
        // newer core. The list may be out of numeric order after backfills.
        let unrelated = publication("1.20.0", vec![
            asset_for("german-language-pack", APP_VERSION, "1.20.0"),
            asset_for(ID, "65535.9.9", "1.20.0"),
        ]);
        let mut prerelease = selected("1.30.0");
        prerelease["prerelease"] = json!(true);
        let mut draft = selected("1.40.0");
        draft["draft"] = json!(true);
        let bad_unrelated_tag = publication("not-a-version", vec![]);
        let page = vec![
            unrelated, selected("1.9.0"), selected("1.10.0"), prerelease, draft, bad_unrelated_tag,
        ];
        assert_eq!(history(vec![page.clone()], "1.8.0").unwrap().unwrap().version, "1.10.0");
        assert_eq!(history(vec![page.clone()], "1.10.0"), Ok(None));
        assert_eq!(history(vec![page], "1.11.0"), Ok(None));
    }

    #[test]
    fn history_considers_all_bounded_pages_and_never_uses_a_partial_scan() {
        let name = filename(ID);
        let stop = AtomicBool::new(false);
        let mut first: Vec<_> = (0..PAGE_SIZE).map(|i| publication(&format!("2.{i}.0"), vec![])).collect();
        first[0] = publication("1.9.0", vec![asset_for(ID, APP_VERSION, "1.9.0")]);
        let second = publication("1.10.0", vec![asset_for(ID, APP_VERSION, "1.10.0")]);
        let mut calls = 0;
        let mut pages = vec![first.clone(), vec![second]].into_iter();
        let chosen = scan_compatible(
            "1.0.0", &[&name], &stop,
            |page, _| {
                calls += 1;
                assert_eq!(page, calls);
                parse_history_page(&serde_json::to_vec(&pages.next().unwrap()).unwrap())
            },
            |published, version| language_offer(published, ID, version),
        ).unwrap().unwrap();
        assert_eq!(chosen.version, "1.10.0");
        assert_eq!(calls, 2);
        let failure = scan_compatible(
            "1.0.0", &[&name], &stop,
            |page, _| {
                if page == 1 {
                    parse_history_page(&serde_json::to_vec(&first).unwrap())
                } else {
                    Err(Failure::Network)
                }
            },
            |published, version| language_offer(published, ID, version),
        );
        assert_eq!(failure, Err(Failure::Network));
    }

    #[test]
    fn malformed_highest_matching_offer_or_duplicate_tag_fails_closed() {
        let good = publication("1.10.0", vec![asset_for(ID, APP_VERSION, "1.10.0")]);
        let older = publication("1.9.0", vec![asset_for(ID, APP_VERSION, "1.9.0")]);
        let newest = publication("1.11.0", vec![asset_for(ID, APP_VERSION, "1.11.0")]);
        for (field, value) in [
            ("state", json!("new")), ("digest", Value::Null),
            ("size", json!(crate::i18n::MAX_PACK_BYTES + 1)),
            ("browser_download_url", json!("https://example.invalid/other")),
        ] {
            let mut bad = newest.clone();
            bad["assets"][0][field] = value;
            assert_eq!(history(vec![vec![bad.clone(), good.clone()]], "1.0.0"), Err(Failure::Invalid));
            assert_eq!(history(vec![vec![good.clone(), bad]], "1.0.0"), Err(Failure::Invalid));
        }
        let mut partial = newest.clone();
        partial["assets"] = json!([asset_for(ID, APP_VERSION, "1.11.0"), asset_for(ID, APP_VERSION, "1.11.0")]);
        assert_eq!(history(vec![vec![older.clone(), partial]], "1.0.0"), Err(Failure::Invalid));
        let mut invalid_tag = newest.clone();
        invalid_tag["tag_name"] = json!("v1.011.0");
        assert_eq!(history(vec![vec![good.clone(), invalid_tag]], "1.0.0"), Err(Failure::Invalid));

        // A malformed *older* offer is irrelevant when a higher exact offer
        // succeeds; the installed version can never be downgraded.
        let mut bad_old = older;
        bad_old["assets"][0]["digest"] = Value::Null;
        assert_eq!(history(vec![vec![bad_old, good.clone()]], "1.0.0").unwrap().unwrap().version, "1.10.0");
        assert_eq!(history(vec![vec![good.clone(), publication("1.10.0", vec![])]], "1.0.0"), Err(Failure::Invalid));
        let mut full = vec![good];
        full.extend((1..PAGE_SIZE).map(|i| publication(&format!("2.{i}.0"), vec![])));
        assert_eq!(history(vec![full, vec![publication("1.10.0", vec![])]], "1.0.0"), Err(Failure::Invalid));
    }

    #[test]
    fn history_is_bounded_cancelled_and_pinned() {
        let stop = AtomicBool::new(false);
        let name = filename(ID);
        let mut calls = 0;
        let none = scan_compatible(
            "1.0.0", &[&name], &stop,
            |page, _| {
                calls += 1;
                let releases: Vec<_> = (0..PAGE_SIZE)
                    .map(|i| publication(&format!("2.{page}.{i}"), vec![])).collect();
                parse_history_page(&serde_json::to_vec(&releases).unwrap())
            },
            |published, version| language_offer(published, ID, version),
        );
        assert_eq!(none, Ok(None));
        assert_eq!(calls, MAX_PAGES);
        assert_eq!(history_url(1), Ok(format!("{RELEASES}?per_page=8&page=1")));
        assert_eq!(history_url(0), Err(Failure::Invalid));
        assert_eq!(history_url(MAX_PAGES + 1), Err(Failure::Invalid));
        let too_many = vec![publication("1.2.3", vec![]); PAGE_SIZE + 1];
        assert!(parse_history_page(&serde_json::to_vec(&too_many).unwrap()).is_err());
        assert!(parse_history_page(&vec![b' '; MAX_JSON as usize + 1]).is_err());
        assert_eq!(read_metadata(std::io::repeat(b' ').take(MAX_JSON), &stop).unwrap().len() as u64, MAX_JSON);
        assert_eq!(read_metadata(std::io::repeat(b' '), &stop), Err(Failure::Invalid));

        struct CancelOnRead<'a>(&'a AtomicBool);
        impl Read for CancelOnRead<'_> {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                buf[0] = b' ';
                self.0.store(true, Ordering::Relaxed);
                Ok(1)
            }
        }
        assert_eq!(read_metadata(CancelOnRead(&stop), &stop), Err(Failure::Cancelled));
        assert_eq!(latest(ID, "1.0.0", &stop), Err(Failure::Cancelled));
        assert!(matches!(prior("v1.0.0", &stop), Err(Failure::Cancelled)));
        assert!(matches!(prior("v1.0.0/evil", &stop), Err(Failure::Invalid)));
        stop.store(false, Ordering::Relaxed);
        let cancelled = scan_compatible(
            "1.0.0", &[&name], &stop,
            |_, stop| { stop.store(true, Ordering::Relaxed); Ok(Vec::new()) },
            |published, version| language_offer(published, ID, version),
        );
        assert_eq!(cancelled, Err(Failure::Cancelled));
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
            assert_eq!(latest(id, "1.0.0", &AtomicBool::new(false)), Err(Failure::Invalid));
        }
        assert_eq!(latest(ID, "v1.0.0", &AtomicBool::new(false)), Err(Failure::Invalid));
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
        assert_eq!(latest(ID, "65536.0.0", &AtomicBool::new(false)), Err(Failure::Invalid));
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
