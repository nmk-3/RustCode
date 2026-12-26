//! Pure wire-format primitives shared by app and official plugin updates.
//! Callers still own transport policy, trust, path and file verification.

/// Exactly three canonical decimal u16 components, without a v prefix,
/// signs, whitespace, suffixes or leading zeroes.
pub(crate) fn parse_version(text: &str) -> Option<[u16; 3]> {
    let mut parts = text.split('.');
    let mut version = [0; 3];
    for item in &mut version {
        let part = parts.next()?;
        if part.is_empty()
            || part.len() > 5
            || !part.bytes().all(|b| b.is_ascii_digit())
            || (part.len() > 1 && part.starts_with('0'))
        {
            return None;
        }
        *item = part.parse().ok()?;
    }
    parts.next().is_none().then_some(version)
}

fn hex(text: &str, uppercase: bool) -> Option<[u8; 32]> {
    fn nibble(byte: u8, uppercase: bool) -> Option<u8> {
        match byte {
            b'0'..=b'9' => Some(byte - b'0'),
            b'a'..=b'f' => Some(byte - b'a' + 10),
            b'A'..=b'F' if uppercase => Some(byte - b'A' + 10),
            _ => None,
        }
    }
    let bytes = text.as_bytes();
    if bytes.len() != 64 {
        return None;
    }
    let mut digest = [0; 32];
    for (out, pair) in digest.iter_mut().zip(bytes.as_chunks::<2>().0) {
        *out = (nibble(pair[0], uppercase)? << 4) | nibble(pair[1], uppercase)?;
    }
    Some(digest)
}

/// GitHub asset metadata has an exact sha256 prefix and accepts either hex case.
pub(crate) fn github_digest(text: &str) -> Option<[u8; 32]> {
    hex(text.strip_prefix("sha256:")?, true)
}

/// On-disk release manifests, receipts and bundled fingerprints are canonical
/// lowercase hex. Do not use the more permissive GitHub parser for those.
pub(crate) fn lower_hex(text: &str) -> Option<[u8; 32]> {
    hex(text, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn previous_version(text: &str) -> Option<[u16; 3]> {
        let mut parts = text.split('.');
        let mut version = [0; 3];
        for item in &mut version {
            let part = parts.next()?;
            *item = part.parse().ok()?;
            if part != item.to_string() {
                return None;
            }
        }
        parts.next().is_none().then_some(version)
    }

    #[test]
    fn version_language_matches_previous_canonical_parser() {
        for n in 0..=u16::MAX {
            // Cover the entire accepted range in every component position.
            let value = format!("{n}.{n}.{n}");
            assert_eq!(parse_version(&value), Some([n; 3]));
            assert_eq!(parse_version(&value), previous_version(&value));
        }
        for value in [
            "",
            "0",
            "0.1",
            "0.1.2.3",
            "0..2",
            ".1.2",
            "0.1.",
            "00.1.2",
            "0.01.2",
            "0.1.0000000000002",
            "+0.1.2",
            "0.+1.2",
            "-0.1.2",
            "0.1.65536",
            "65536.1.2",
            "0.1.99999999999999999",
            "v0.1.2",
            "0.1.2-beta",
            "0.1.2+meta",
            " 0.1.2",
            "0.1.2 ",
            "0.1.2\n",
            "０.1.2",
            "0.١.2",
            "0.1.２",
            "0.1.2\0",
        ] {
            assert_eq!(parse_version(value), None, "{value:?}");
            assert_eq!(parse_version(value), previous_version(value), "{value:?}");
        }
    }

    #[test]
    fn hex_format_policies_are_distinct() {
        let raw = "abcdef0123456789".repeat(4);
        let expected: [u8; 32] = [0xab, 0xcd, 0xef, 0x01, 0x23, 0x45, 0x67, 0x89]
            .repeat(4)
            .try_into()
            .unwrap();
        assert_eq!(lower_hex(&raw), Some(expected));
        let upper = raw.to_uppercase();
        assert_eq!(lower_hex(&upper), None);
        assert_eq!(github_digest(&format!("sha256:{upper}")), lower_hex(&raw));
        assert_eq!(github_digest(&format!("sha256:{raw}")), lower_hex(&raw));
        assert_eq!(github_digest(&raw), None);
        assert_eq!(github_digest(&format!("SHA256:{raw}")), None);
        for invalid in [
            raw[1..].into(),
            format!("{raw}0"),
            format!("z{}", &raw[1..]),
            format!("é{}", &raw[2..]),
            format!(" {}", &raw[1..]),
            format!("{}\n", &raw[..63]),
        ] {
            assert_eq!(lower_hex(&invalid), None);
            assert_eq!(github_digest(&format!("sha256:{invalid}")), None);
        }
    }
}
