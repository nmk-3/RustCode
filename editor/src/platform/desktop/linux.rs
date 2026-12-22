//! Linux のデスクトップ環境向け。外部コマンドは実行しない。

use super::{Cjk, FontCandidates};
use std::path::PathBuf;

pub(crate) fn font_dir() -> PathBuf {
    PathBuf::from("/usr/share/fonts")
}

pub(crate) const UI: FontCandidates = &[
    ("truetype/noto/NotoSans-Regular.ttf", 0),
    ("noto/NotoSans-Regular.ttf", 0),
    ("google-noto-sans-fonts/NotoSans-Regular.ttf", 0),
    ("truetype/dejavu/DejaVuSans.ttf", 0),
    ("TTF/DejaVuSans.ttf", 0),
    ("dejavu-sans-fonts/DejaVuSans.ttf", 0),
    ("truetype/liberation2/LiberationSans-Regular.ttf", 0),
];
pub(crate) const SEMIBOLD: FontCandidates = &[
    ("truetype/noto/NotoSans-SemiBold.ttf", 0),
    ("noto/NotoSans-SemiBold.ttf", 0),
    ("truetype/noto/NotoSans-Bold.ttf", 0),
    ("noto/NotoSans-Bold.ttf", 0),
    ("google-noto-sans-fonts/NotoSans-Bold.ttf", 0),
    ("truetype/dejavu/DejaVuSans-Bold.ttf", 0),
    ("TTF/DejaVuSans-Bold.ttf", 0),
    ("dejavu-sans-fonts/DejaVuSans-Bold.ttf", 0),
    ("truetype/liberation2/LiberationSans-Bold.ttf", 0),
];
pub(crate) const MONO: FontCandidates = &[
    ("truetype/noto/NotoSansMono-Regular.ttf", 0),
    ("noto/NotoSansMono-Regular.ttf", 0),
    ("truetype/dejavu/DejaVuSansMono.ttf", 0),
    ("TTF/DejaVuSansMono.ttf", 0),
    ("dejavu-sans-mono-fonts/DejaVuSansMono.ttf", 0),
    ("truetype/liberation2/LiberationMono-Regular.ttf", 0),
];
pub(crate) const SYMBOLS: FontCandidates = &[
    ("truetype/noto/NotoSansSymbols2-Regular.ttf", 0),
    ("noto/NotoSansSymbols2-Regular.ttf", 0),
    ("google-noto-sans-symbols2-fonts/NotoSansSymbols2-Regular.ttf", 0),
];

// 地域別 OTF がなければ、Noto の OTC に収録された JP / KR / SC / TC のフェースを選ぶ。
// 一つの OTC のデータは全フェースで共有する。
macro_rules! noto_cjk {
    ($region:literal, $weight:literal, $index:literal) => {
        &[
            (concat!("opentype/noto/NotoSansCJK", $region, "-", $weight, ".otf"), 0),
            (concat!("noto-cjk/NotoSansCJK", $region, "-", $weight, ".otf"), 0),
            (concat!("opentype/noto/NotoSansCJK-", $weight, ".ttc"), $index),
            (concat!("noto-cjk/NotoSansCJK-", $weight, ".ttc"), $index),
            (concat!("google-noto-sans-cjk-fonts/NotoSansCJK-", $weight, ".ttc"), $index),
            (concat!("google-noto-cjk/NotoSansCJK-", $weight, ".ttc"), $index),
            ("google-noto-sans-cjk-vf-fonts/NotoSansCJK-VF.ttc", $index),
        ]
    };
}

pub(crate) fn cjk(kind: Cjk, bold: bool) -> FontCandidates {
    match (kind, bold) {
        (Cjk::Japanese, false) => noto_cjk!("jp", "Regular", 0),
        (Cjk::Japanese, true) => noto_cjk!("jp", "Bold", 0),
        (Cjk::Korean, false) => noto_cjk!("kr", "Regular", 1),
        (Cjk::Korean, true) => noto_cjk!("kr", "Bold", 1),
        (Cjk::SimplifiedChinese, false) => noto_cjk!("sc", "Regular", 2),
        (Cjk::SimplifiedChinese, true) => noto_cjk!("sc", "Bold", 2),
        (Cjk::TraditionalChinese, false) => noto_cjk!("tc", "Regular", 3),
        (Cjk::TraditionalChinese, true) => noto_cjk!("tc", "Bold", 3),
    }
}

pub(crate) fn system_locale() -> String {
    locale_from(|key| std::env::var(key).ok()).unwrap_or_default()
}

fn locale_from(mut get: impl FnMut(&str) -> Option<String>) -> Option<String> {
    // LC_MESSAGES は表示言語を指定する。空の値は設定されていないものとして扱う。
    ["LC_ALL", "LC_MESSAGES", "LANG"].into_iter().find_map(|key| get(key).filter(|value| !value.trim().is_empty()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locale_uses_message_precedence_and_skips_empty_values() {
        let pick = |values: [&str; 3]| {
            let pairs = ["LC_ALL", "LC_MESSAGES", "LANG"].into_iter().zip(values);
            locale_from(|key| pairs.clone().find(|&(name, _)| name == key).map(|(_, value)| value.to_owned()))
        };
        assert_eq!(pick(["C.UTF-8", "ja_JP", "ko_KR"]).as_deref(), Some("C.UTF-8"));
        assert_eq!(pick(["", "ja_JP", "ko_KR"]).as_deref(), Some("ja_JP"));
        assert_eq!(pick(["", " ", "ko_KR"]).as_deref(), Some("ko_KR"));
        assert_eq!(pick(["", "", ""]), None);
        assert_eq!(locale_from(|_| None), None);
    }

    #[test]
    fn noto_collections_use_the_correct_regional_faces() {
        for (kind, expected) in [
            (Cjk::Japanese, 0), (Cjk::Korean, 1), (Cjk::SimplifiedChinese, 2), (Cjk::TraditionalChinese, 3),
        ] {
            for bold in [false, true] {
                let candidates = cjk(kind, bold);
                assert!(candidates.iter().any(|(file, _)| file.ends_with(".ttc")));
                for &(file, index) in candidates {
                    assert_eq!(index, if file.ends_with(".ttc") { expected } else { 0 });
                }
            }
        }
    }
}
