//! プラグインが足した言語の絵。`[[contributes.languages]]` の `icon` と `color` から作る。
//!
//! 絵を描く側(エクスプローラーなど)は `App` を知らないので、言語の一覧は
//! スレッドごとの置き場に預けておく。内容が変わった(`revision` が進んだ)ときだけ入れ替える。
use std::cell::RefCell;

use eframe::egui::Color32;

use super::kind::Kind;
use super::{Emblem, letters_of};
use crate::plugin::contrib::{EditorContributions, LanguageSpec};

struct PluginLanguage {
    extensions: Vec<String>,
    filenames: Vec<String>,
    emblem: Emblem,
}

struct Registry {
    revision: u64,
    languages: Vec<PluginLanguage>,
}

thread_local! {
    static REGISTRY: RefCell<Registry> = const { RefCell::new(Registry { revision: u64::MAX, languages: Vec::new() }) };
}

/// "#rgb" か "#rrggbb"(# は省略できる)を色にする。
pub(crate) fn parse_color(text: &str) -> Option<Color32> {
    let hex = text.trim().trim_start_matches('#');
    let digit = |c: char| c.to_digit(16);
    let channels: Vec<u32> = hex.chars().map(digit).collect::<Option<_>>()?;
    match channels.as_slice() {
        [r, g, b] => Some(Color32::from_rgb((r * 17) as u8, (g * 17) as u8, (b * 17) as u8)),
        [r1, r2, g1, g2, b1, b2] => {
            Some(Color32::from_rgb((r1 * 16 + r2) as u8, (g1 * 16 + g2) as u8, (b1 * 16 + b2) as u8))
        }
        _ => None,
    }
}

/// 名前の色。同じ名前はいつも同じ色になる。
pub(super) fn color_of(name: &str) -> Color32 {
    const PALETTE: [u32; 8] = [0x3b82c4, 0x8b63c9, 0xc4683b, 0x3f9d6b, 0xb8557f, 0x8a8a35, 0x2f9aa0, 0xc0494f];
    let hash = name.bytes().fold(7usize, |h, b| h.wrapping_mul(31).wrapping_add(usize::from(b)));
    let hex = PALETTE[hash % PALETTE.len()];
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

/// バッジに入れる文字。英字の単語が複数なら頭文字を 2 つ、そうでなければ先頭の 1 文字。
pub(super) fn initials(name: &str) -> String {
    let words: Vec<&str> = name.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
    let first = |w: &str| w.chars().next().map(|c| c.to_uppercase().collect::<String>()).unwrap_or_default();
    match words.as_slice() {
        [] => "?".to_owned(),
        [one] => first(one),
        [a, b, ..] if a.is_ascii() && b.is_ascii() => format!("{}{}", first(a), first(b)),
        [a, ..] => first(a),
    }
}

pub(crate) fn emblem_of_spec(spec: &LanguageSpec) -> Emblem {
    let icon = spec.icon.trim();
    if let Some(kind) = Kind::from_key(icon) {
        return Emblem::Kind(kind);
    }
    let color = parse_color(&spec.color);
    if icon.is_empty() {
        return match letters_of(&spec.name) {
            Emblem::Letters { text, color: automatic } => Emblem::Letters { text, color: color.unwrap_or(automatic) },
            other => other,
        };
    }
    let text: String = icon.chars().take(3).collect();
    Emblem::Letters { text, color: color.unwrap_or_else(|| color_of(&spec.name)) }
}

fn key(text: &str) -> String {
    text.trim().trim_start_matches('.').to_lowercase()
}

/// 言語の一覧を更新する。変わっていなければ何もしない。
pub(crate) fn sync_plugin_languages(contributions: &EditorContributions) {
    REGISTRY.with(|registry| {
        let mut registry = registry.borrow_mut();
        if registry.revision == contributions.revision && registry.languages.len() == contributions.languages.len() {
            return;
        }
        registry.revision = contributions.revision;
        registry.languages = contributions
            .languages
            .iter()
            .map(|spec| PluginLanguage {
                extensions: spec.extensions.iter().map(|e| key(e)).collect(),
                filenames: spec.filenames.iter().map(|f| f.trim().to_lowercase()).collect(),
                emblem: emblem_of_spec(spec),
            })
            .collect();
    });
}

/// プラグインの言語のファイルなら、その絵。ファイル名での指定が、拡張子での指定より先。
pub(super) fn lookup_file(name: &str) -> Option<Emblem> {
    REGISTRY.with(|registry| {
        let registry = registry.borrow();
        if registry.languages.is_empty() {
            return None;
        }
        let lower = name.trim().to_lowercase();
        let extension = lower.rsplit_once('.').map(|(_, e)| e).filter(|e| !e.is_empty());
        let by_name = registry.languages.iter().find(|l| l.filenames.contains(&lower));
        by_name
            .or_else(|| extension.and_then(|e| registry.languages.iter().find(|l| l.extensions.iter().any(|x| x == e))))
            .map(|l| l.emblem.clone())
    })
}
