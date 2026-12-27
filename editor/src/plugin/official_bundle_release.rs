//! Authenticate an already installed official runtime plugin before looking for a
//! replacement. This worker reads the local tree and fetches pinned release data,
//! but cannot install, authorize, activate, or execute a plugin.
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use ring::digest::{SHA256, digest};

use super::official_bundle::{self, Bundle, MAX_PAYLOAD, MAX_RECEIPT, Receipt};
use super::official_release::{
    self as release, APP_VERSION, DOWNLOAD, Failure, Published, tag_version,
};

/// The host must recheck the exact installed receipt and tree at the point of
/// apply, and perform the existing plugin permission review independently.
#[derive(Debug)]
pub(super) struct Ready {
    pub(super) dir: PathBuf,
    pub(super) installed: Receipt,
    pub(super) installed_receipt_bytes: Vec<u8>,
    pub(super) bundle: Bundle,
}

#[derive(Clone, Copy)]
enum Part {
    Receipt,
    Payload,
}

impl Part {
    fn limit(self) -> u64 {
        match self {
            Self::Receipt => MAX_RECEIPT,
            Self::Payload => MAX_PAYLOAD,
        }
    }

    fn filename(self, core: &str, id: &str) -> String {
        let suffix = match self {
            Self::Receipt => "receipt.json",
            Self::Payload => "plugin.json",
        };
        format!("RustCode-v{core}-{id}.{suffix}")
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct Asset {
    name: String,
    tag: String,
    size: u64,
    sha256: [u8; 32],
}

impl Asset {
    fn url(&self) -> String {
        asset_url(&self.tag, &self.name)
    }

    fn matches(&self, bytes: &[u8]) -> bool {
        bytes.len() as u64 == self.size && digest(&SHA256, bytes).as_ref() == self.sha256
    }
}

fn asset_url(tag: &str, name: &str) -> String {
    format!("{DOWNLOAD}/{tag}/{name}")
}


fn runtime_id(id: &str) -> Result<(), Failure> {
    super::manifest::validate_id(id).map_err(|_| Failure::Invalid)?;
    // Built-in language packs have a separate, non-executable update policy.
    if release::locale(id).is_some() {
        return Err(Failure::Invalid);
    }
    Ok(())
}

fn installed_identity(receipt: &Receipt, id: &str, loaded_version: &str) -> Result<(), Failure> {
    runtime_id(id)?;
    let core = release::numbers(&receipt.core_version).ok_or(Failure::Invalid)?;
    let current_core = release::numbers(APP_VERSION).ok_or(Failure::Invalid)?;
    if receipt.id != id
        || receipt.version != loaded_version
        || release::numbers(loaded_version).is_none()
        || core > current_core
    {
        return Err(Failure::Invalid);
    }
    // Prior core versions are allowed after a core upgrade, but only the
    // exact historical core-specific receipt can enroll the installed tree.
    tag_version(&receipt.release_tag)?;
    Ok(())
}

fn replacement_identity(next: &Receipt, installed: &Receipt, tag: &str) -> Result<bool, Failure> {
    if next.id != installed.id || next.core_version != APP_VERSION || next.release_tag != tag {
        return Err(Failure::Invalid);
    }
    if tag_version(tag)? <= tag_version(&installed.release_tag)?
        || release::numbers(&next.version).is_none()
        || release::numbers(&installed.version).is_none()
    {
        return Err(Failure::Invalid);
    }
    Ok(release::newer(&next.version, &installed.version))
}

fn select(
    published: &Published,
    tag: &str,
    core: &str,
    id: &str,
    part: Part,
) -> Result<Option<Asset>, Failure> {
    runtime_id(id)?;
    tag_version(tag)?;
    release::numbers(core).ok_or(Failure::Invalid)?;
    if published.draft || published.prerelease || published.tag_name != tag {
        return Err(Failure::Invalid);
    }
    let name = part.filename(core, id);
    let mut candidates = published.assets.iter().filter(|asset| asset.name == name);
    let Some(asset) = candidates.next() else {
        return Ok(None);
    };
    if candidates.next().is_some()
        || asset.state != "uploaded"
        || asset.browser_download_url != asset_url(tag, &name)
        || !(1..=part.limit()).contains(&asset.size)
    {
        return Err(Failure::Invalid);
    }
    Ok(Some(Asset {
        name,
        tag: tag.to_owned(),
        size: asset.size,
        sha256: asset
            .digest
            .as_deref()
            .and_then(release::digest)
            .ok_or(Failure::Invalid)?,
    }))
}

fn prior_authenticated(
    receipt: &Receipt,
    raw: &[u8],
    published: &Published,
) -> Result<(), Failure> {
    let asset = select(
        published,
        &receipt.release_tag,
        &receipt.core_version,
        &receipt.id,
        Part::Receipt,
    )?
    .ok_or(Failure::Invalid)?;
    // Authenticate the exact locally installed receipt bytes against GitHub's
    // historical release digest, never a self-asserted hash or reserialized JSON.
    if !asset.matches(raw) {
        return Err(Failure::Invalid);
    }
    Ok(())
}

fn next_assets(
    published: &Published,
    installed: &Receipt,
) -> Result<Option<(Asset, Asset)>, Failure> {
    if published.draft || published.prerelease {
        return Ok(None);
    }
    if tag_version(&published.tag_name)? <= tag_version(&installed.release_tag)? {
        return Ok(None);
    }
    let receipt = select(
        published,
        &published.tag_name,
        APP_VERSION,
        &installed.id,
        Part::Receipt,
    )?;
    let payload = select(
        published,
        &published.tag_name,
        APP_VERSION,
        &installed.id,
        Part::Payload,
    )?;
    match (receipt, payload) {
        (None, None) => Ok(None), // New global release may not update this plugin/core.
        (Some(receipt), Some(payload)) => Ok(Some((receipt, payload))),
        _ => Err(Failure::Invalid), // A half-published pair is not an installable release.
    }
}

fn read_limited(
    reader: impl Read,
    limit: u64,
    stop: &AtomicBool,
) -> Result<Vec<u8>, Failure> {
    if !(1..=MAX_PAYLOAD.max(MAX_RECEIPT)).contains(&limit) {
        return Err(Failure::Invalid);
    }
    release::running(stop)?;
    let mut reader = reader.take(limit + 1);
    let mut output = Vec::with_capacity(limit as usize);
    let mut remaining = limit;
    let mut buffer = [0; 8192];
    loop {
        release::running(stop)?;
        let n = reader.read(&mut buffer).map_err(|_| Failure::Network)?;
        if n == 0 {
            break;
        }
        remaining = remaining.checked_sub(n as u64).ok_or(Failure::Invalid)?;
        output.extend_from_slice(&buffer[..n]);
    }
    release::running(stop)?;
    if remaining != 0 {
        return Err(Failure::Invalid);
    }
    Ok(output)
}

fn verified_bytes(reader: impl Read, asset: &Asset, stop: &AtomicBool) -> Result<Vec<u8>, Failure> {
    let bytes = read_limited(reader, asset.size, stop)?;
    if !asset.matches(&bytes) {
        return Err(Failure::Invalid);
    }
    release::running(stop)?;
    Ok(bytes)
}

fn fetch(asset: &Asset, stop: &AtomicBool) -> Result<Vec<u8>, Failure> {
    release::running(stop)?;
    let agent = release::agent(30);
    let mut response = agent
        .get(asset.url())
        .header("Accept-Encoding", "identity")
        .call()
        .map_err(|_| Failure::Network)?;
    if matches!(response.status().as_u16(), 301 | 302 | 303 | 307 | 308) {
        let next = response
            .headers()
            .get("location")
            .and_then(|h| h.to_str().ok())
            .ok_or(Failure::Invalid)?;
        if !release::github_asset(next) {
            return Err(Failure::Invalid);
        }
        release::running(stop)?;
        response = agent
            .get(next)
            .header("Accept-Encoding", "identity")
            .call()
            .map_err(|_| Failure::Network)?;
    }
    if response.status() != 200 {
        return Err(Failure::Network);
    }
    verified_bytes(response.body_mut().as_reader(), asset, stop)
}

/// Worker only. A local marker is not trust. Its exact bytes must match the
/// pinned historical release asset before the installed tree is considered.
/// Old and next versions/tags are independent, and both must increase.
pub(super) fn check(
    dir: &Path,
    id: &str,
    loaded_version: &str,
    stop: &AtomicBool,
) -> Result<Option<Ready>, Failure> {
    release::running(stop)?;
    runtime_id(id)?;
    release::numbers(loaded_version).ok_or(Failure::Invalid)?;
    let (installed, raw) = official_bundle::local_receipt(dir).map_err(|_| Failure::Invalid)?;
    installed_identity(&installed, id, loaded_version)?;
    let prior = release::prior(&installed.release_tag, stop)?.ok_or(Failure::Invalid)?;
    prior_authenticated(&installed, &raw, &prior)?;
    drop(prior);
    release::running(stop)?;
    official_bundle::verify_tree(dir, &installed, &raw).map_err(|_| Failure::Invalid)?;
    release::running(stop)?;
    let current = installed.release_tag.strip_prefix('v').ok_or(Failure::Invalid)?;
    let receipt_name = Part::Receipt.filename(APP_VERSION, &installed.id);
    let payload_name = Part::Payload.filename(APP_VERSION, &installed.id);
    let Some((receipt_asset, payload_asset)) = release::latest_compatible(
        current,
        &[&receipt_name, &payload_name],
        stop,
        |published, _| next_assets(published, &installed)?.ok_or(Failure::Invalid),
    )? else {
        return Ok(None);
    };
    let receipt_bytes = fetch(&receipt_asset, stop)?;
    let next = official_bundle::parse_receipt(&receipt_bytes).map_err(|_| Failure::Invalid)?;
    if !replacement_identity(&next, &installed, &receipt_asset.tag)? {
        return Ok(None); // No strictly newer plugin version: do not fetch code.
    }
    let payload = fetch(&payload_asset, stop)?;
    release::running(stop)?;
    let bundle =
        official_bundle::parse_bundle(receipt_bytes, &payload).map_err(|_| Failure::Invalid)?;
    if bundle.receipt != next {
        return Err(Failure::Invalid);
    }
    release::running(stop)?;
    Ok(Some(Ready {
        dir: dir.to_owned(),
        installed,
        installed_receipt_bytes: raw,
        bundle,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    const ID: &str = "sample-code";
    const OLD_TAG: &str = "v1.0.0";
    const NEXT_TAG: &str = "v1.10.0";
    const RAW: &[u8] = br#"{"receipt":"fixture"}"#;

    fn receipt(core: &str, tag: &str, version: &str) -> Receipt {
        Receipt {
            id: ID.into(),
            version: version.into(),
            core_version: core.into(),
            release_tag: tag.into(),
            files: vec![],
        }
    }

    fn digest_text(bytes: &[u8]) -> String {
        let mut output = "sha256:".to_owned();
        for b in digest(&SHA256, bytes).as_ref() {
            use std::fmt::Write;
            write!(output, "{b:02x}").unwrap();
        }
        output
    }

    fn asset(core: &str, id: &str, tag: &str, part: Part, raw: &[u8]) -> Value {
        let name = part.filename(core, id);
        json!({
            "name": name, "state": "uploaded", "browser_download_url": asset_url(tag, &name),
            "size": raw.len(), "digest": digest_text(raw),
        })
    }

    fn published(tag: &str, assets: Vec<Value>) -> Published {
        release::parse_metadata(
            &serde_json::to_vec(&json!({
                "tag_name": tag, "draft": false, "prerelease": false, "assets": assets
            }))
            .unwrap(),
        )
        .unwrap()
    }

    #[test]
    fn historical_metadata_authenticates_exact_receipt_and_core() {
        let old = receipt("0.0.1", OLD_TAG, "1.0.0");
        installed_identity(&old, ID, "1.0.0").unwrap();
        let old_asset = asset(&old.core_version, ID, OLD_TAG, Part::Receipt, RAW);
        let metadata = published(OLD_TAG, vec![old_asset.clone()]);
        assert!(prior_authenticated(&old, RAW, &metadata).is_ok());
        assert_eq!(
            prior_authenticated(&old, b"tampered", &metadata),
            Err(Failure::Invalid)
        );
        let wrong_core = published(
            OLD_TAG,
            vec![asset(APP_VERSION, ID, OLD_TAG, Part::Receipt, RAW)],
        );
        assert_eq!(
            prior_authenticated(&old, RAW, &wrong_core),
            Err(Failure::Invalid)
        );
        let wrong_tag = published(NEXT_TAG, vec![old_asset.clone()]);
        assert_eq!(
            prior_authenticated(&old, RAW, &wrong_tag),
            Err(Failure::Invalid)
        );
        let duplicate = published(OLD_TAG, vec![old_asset.clone(), old_asset]);
        assert_eq!(
            prior_authenticated(&old, RAW, &duplicate),
            Err(Failure::Invalid)
        );
        let mut draft = metadata;
        draft.draft = true;
        assert_eq!(
            prior_authenticated(&old, RAW, &draft),
            Err(Failure::Invalid)
        );
    }

    #[test]
    fn eligible_identity_rejects_future_core_bad_tag_or_loaded_identity() {
        let mut old = receipt(APP_VERSION, OLD_TAG, "1.0.0");
        assert!(installed_identity(&old, ID, "1.0.0").is_ok());
        assert!(installed_identity(&old, "other-code", "1.0.0").is_err());
        assert!(installed_identity(&old, ID, "1.0.1").is_err());
        old.core_version = "65535.65535.65535".into();
        assert!(installed_identity(&old, ID, "1.0.0").is_err());
        old.core_version = APP_VERSION.into();
        for bad in [
            "1.0.0",
            "v1.00.0",
            "v65536.0.0",
            "v1.0.0-beta",
            "v1.0.0/evil",
        ] {
            old.release_tag = bad.into();
            assert!(installed_identity(&old, ID, "1.0.0").is_err());
        }
        let stop = AtomicBool::new(true);
        assert!(matches!(
            check(Path::new("not-used"), ID, "1.0.0", &stop),
            Err(Failure::Cancelled)
        ));
        // Inert built-in language packs must never enter the runtime download policy.
        assert!(runtime_id("japanese-language-pack").is_err());
    }

    fn runtime_history(installed: &Receipt, releases: Vec<Published>) -> Result<Option<(Asset, Asset)>, Failure> {
        let receipt = Part::Receipt.filename(APP_VERSION, &installed.id);
        let payload = Part::Payload.filename(APP_VERSION, &installed.id);
        let mut releases = Some(releases);
        release::scan_compatible(
            installed.release_tag.strip_prefix('v').unwrap(),
            &[&receipt, &payload],
            &AtomicBool::new(false),
            |_, _| Ok(releases.take().unwrap_or_default()),
            |published, _| next_assets(published, installed)?.ok_or(Failure::Invalid),
        )
    }

    #[test]
    fn runtime_history_skips_omitted_plugin_and_core_but_not_partial_pair() {
        let old = receipt("0.0.1", OLD_TAG, "1.0.0");
        let make_pair = |core, id, tag| vec![
            asset(core, id, tag, Part::Receipt, RAW),
            asset(core, id, tag, Part::Payload, b"payload"),
        ];
        let latest_other = || published("v2.0.0", make_pair(APP_VERSION, "other-code", "v2.0.0"));
        let wrong_core = || published("v1.20.0", make_pair("0.0.1", ID, "v1.20.0"));
        let older = || published("v1.9.0", make_pair(APP_VERSION, ID, "v1.9.0"));
        let compatible = || published(NEXT_TAG, make_pair(APP_VERSION, ID, NEXT_TAG));
        let selected = runtime_history(&old, vec![latest_other(), older(), wrong_core(), compatible()])
            .unwrap().unwrap();
        assert_eq!(selected.0.tag, NEXT_TAG);
        assert_eq!(selected.1.tag, NEXT_TAG);
        // A later malformed/half-published pair is not "missing", so a valid
        // older pair cannot be substituted or combined with another release.
        let partial = published("v1.11.0", vec![asset(APP_VERSION, ID, "v1.11.0", Part::Receipt, RAW)]);
        assert_eq!(runtime_history(&old, vec![compatible(), partial]), Err(Failure::Invalid));
        let split_receipt = published("v1.12.0", vec![asset(APP_VERSION, ID, "v1.12.0", Part::Receipt, RAW)]);
        let split_payload = published("v1.13.0", vec![asset(APP_VERSION, ID, "v1.13.0", Part::Payload, RAW)]);
        assert_eq!(runtime_history(&old, vec![split_receipt, split_payload]), Err(Failure::Invalid));
        // Unchanged or lower plugin versions in the chosen release never
        // trigger a payload fetch; neither is a reason to fall back in tags.
        assert!(!replacement_identity(&receipt(APP_VERSION, NEXT_TAG, "1.0.0"), &old, NEXT_TAG).unwrap());
        assert!(!replacement_identity(&receipt(APP_VERSION, NEXT_TAG, "0.9.0"), &old, NEXT_TAG).unwrap());
        let installed_latest = receipt(APP_VERSION, NEXT_TAG, "1.1.0");
        assert_eq!(runtime_history(&installed_latest, vec![compatible(), older(), latest_other()]), Ok(None));
    }

    #[test]
    fn latest_requires_complete_compatible_pair_and_strictly_newer_tag() {
        let old = receipt("0.0.1", OLD_TAG, "1.0.0");
        let r = asset(APP_VERSION, ID, NEXT_TAG, Part::Receipt, RAW);
        let p = asset(APP_VERSION, ID, NEXT_TAG, Part::Payload, b"payload");
        let data = published(NEXT_TAG, vec![r.clone(), p.clone()]);
        let selected = next_assets(&data, &old).unwrap().unwrap();
        assert_eq!(selected.0.name, Part::Receipt.filename(APP_VERSION, ID));
        assert_eq!(selected.1.name, Part::Payload.filename(APP_VERSION, ID));
        assert_eq!(
            next_assets(&published(OLD_TAG, vec![r.clone(), p.clone()]), &old),
            Ok(None)
        );
        assert_eq!(
            next_assets(&published(NEXT_TAG, vec![r.clone()]), &old),
            Err(Failure::Invalid)
        );
        assert_eq!(
            next_assets(&published(NEXT_TAG, vec![p.clone()]), &old),
            Err(Failure::Invalid)
        );
        assert_eq!(
            next_assets(
                &published(NEXT_TAG, vec![r.clone(), r.clone(), p.clone()]),
                &old
            ),
            Err(Failure::Invalid)
        );
        assert_eq!(
            next_assets(
                &published(
                    NEXT_TAG,
                    vec![
                        asset("0.0.1", ID, NEXT_TAG, Part::Receipt, RAW),
                        asset("0.0.1", ID, NEXT_TAG, Part::Payload, RAW),
                    ]
                ),
                &old
            ),
            Ok(None)
        );
        let mut prerelease = data;
        prerelease.prerelease = true;
        assert_eq!(next_assets(&prerelease, &old), Ok(None));
    }

    #[test]
    fn next_receipt_requires_exact_identity_and_newer_plugin_version() {
        let old = receipt("0.0.1", OLD_TAG, "1.9.0");
        let mut next = receipt(APP_VERSION, NEXT_TAG, "1.10.0");
        assert_eq!(replacement_identity(&next, &old, NEXT_TAG), Ok(true));
        next.version = "1.9.0".into();
        assert_eq!(replacement_identity(&next, &old, NEXT_TAG), Ok(false));
        next.version = "1.8.0".into();
        assert_eq!(replacement_identity(&next, &old, NEXT_TAG), Ok(false));
        next.version = "1.10.0".into();
        next.core_version = "0.0.1".into();
        assert_eq!(
            replacement_identity(&next, &old, NEXT_TAG),
            Err(Failure::Invalid)
        );
        next.core_version = APP_VERSION.into();
        next.release_tag = OLD_TAG.into();
        assert_eq!(
            replacement_identity(&next, &old, NEXT_TAG),
            Err(Failure::Invalid)
        );
        next.release_tag = NEXT_TAG.into();
        next.id = "other".into();
        assert_eq!(
            replacement_identity(&next, &old, NEXT_TAG),
            Err(Failure::Invalid)
        );
    }

    #[test]
    fn asset_metadata_and_exact_body_are_bounded_and_verified() {
        let mut r = asset(APP_VERSION, ID, NEXT_TAG, Part::Receipt, RAW);
        let original = r.clone();
        for (field, value) in [
            ("size", json!(0)),
            ("size", json!(MAX_RECEIPT + 1)),
            ("digest", Value::Null),
            ("digest", json!("sha256:bad")),
            ("state", json!("new")),
            ("browser_download_url", json!("https://evil.example/plugin")),
        ] {
            r[field] = value;
            let metadata = published(NEXT_TAG, vec![r]);
            assert_eq!(
                select(&metadata, NEXT_TAG, APP_VERSION, ID, Part::Receipt),
                Err(Failure::Invalid)
            );
            r = original.clone();
        }
        let metadata = published(NEXT_TAG, vec![r]);
        let offer = select(&metadata, NEXT_TAG, APP_VERSION, ID, Part::Receipt)
            .unwrap()
            .unwrap();
        let stop = AtomicBool::new(false);
        assert_eq!(verified_bytes(RAW, &offer, &stop), Ok(RAW.to_vec()));
        assert_eq!(
            verified_bytes(&RAW[..RAW.len() - 1], &offer, &stop),
            Err(Failure::Invalid)
        );
        let mut wrong = RAW.to_vec();
        wrong[0] = b'!';
        assert_eq!(
            verified_bytes(wrong.as_slice(), &offer, &stop),
            Err(Failure::Invalid)
        );
        wrong.push(b'!');
        assert_eq!(
            verified_bytes(wrong.as_slice(), &offer, &stop),
            Err(Failure::Invalid)
        );
        assert!(release::parse_metadata(&vec![b' '; release::MAX_JSON as usize + 1]).is_err());
        let stopped = AtomicBool::new(true);
        assert_eq!(fetch(&offer, &stopped), Err(Failure::Cancelled));
    }
}
