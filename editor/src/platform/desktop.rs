//! OS ごとのロケールとシステムフォント。

/// 文字の系統ごとの CJK フォント。同じ漢字でも字形が言語で違うので、表示言語で順番を変える。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Cjk {
    Japanese,
    Korean,
    SimplifiedChinese,
    TraditionalChinese,
}

impl Cjk {
    /// フォントファミリーの登録名。
    pub(crate) fn name(self) -> &'static str {
        match self {
            Cjk::Japanese => "japanese",
            Cjk::Korean => "korean",
            Cjk::SimplifiedChinese => "chinese-simplified",
            Cjk::TraditionalChinese => "chinese-traditional",
        }
    }
}

/// システムのフォントディレクトリを基準とするファイル名とフェース番号。
type FontCandidates = &'static [(&'static str, u32)];

#[cfg(windows)]
mod os {
    use super::{Cjk, FontCandidates};
    use std::path::PathBuf;

    pub(crate) const UI: FontCandidates = &[("SegUIVar.ttf", 0), ("segoeui.ttf", 0)];
    pub(crate) const SEMIBOLD: FontCandidates = &[("SegUIVar.ttf", 0), ("seguisb.ttf", 0)];
    pub(crate) const MONO: FontCandidates = &[("CascadiaCode.ttf", 0), ("CascadiaMono.ttf", 0), ("consola.ttf", 0)];
    pub(crate) const SYMBOLS: FontCandidates = &[("seguisym.ttf", 0)];

    pub(crate) fn font_dir() -> PathBuf {
        PathBuf::from(std::env::var_os("WINDIR").unwrap_or("C:\\Windows".into())).join("Fonts")
    }

    pub(crate) fn cjk(kind: Cjk, bold: bool) -> FontCandidates {
        match (kind, bold) {
            (Cjk::Japanese, false) => &[("YuGothM.ttc", 1), ("meiryo.ttc", 2), ("msgothic.ttc", 0)],
            (Cjk::Japanese, true) => &[("YuGothB.ttc", 1), ("meiryob.ttc", 2)],
            (Cjk::Korean, false) => &[("malgun.ttf", 0), ("malgunsl.ttf", 0)],
            (Cjk::Korean, true) => &[("malgunbd.ttf", 0)],
            (Cjk::SimplifiedChinese, false) => &[("msyh.ttc", 1), ("msyh.ttc", 0)],
            (Cjk::SimplifiedChinese, true) => &[("msyhbd.ttc", 1), ("msyhbd.ttc", 0)],
            (Cjk::TraditionalChinese, false) => &[("msjh.ttc", 1), ("msjh.ttc", 0)],
            (Cjk::TraditionalChinese, true) => &[("msjhbd.ttc", 1), ("msjhbd.ttc", 0)],
        }
    }

    pub(crate) fn system_locale() -> String {
        unsafe extern "system" {
            fn GetUserPreferredUILanguages(flags: u32, count: *mut u32, buffer: *mut u16, len: *mut u32) -> i32;
            fn GetUserDefaultLocaleName(name: *mut u16, len: i32) -> i32;
        }
        // 表示言語(地域の形式とは別の設定)。一覧の先頭を使う。
        const MUI_LANGUAGE_NAME: u32 = 0x8;
        let mut list = [0u16; 512];
        let (mut count, mut len) = (0u32, list.len() as u32);
        // SAFETY: `len` は `list` の要素数。
        let ok = unsafe { GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &mut count, list.as_mut_ptr(), &mut len) };
        if ok != 0 && count > 0 {
            let first = list.split(|&c| c == 0).next().unwrap_or_default();
            if !first.is_empty() {
                return String::from_utf16_lossy(first);
            }
        }
        // 取れないときは、地域の形式の言語を使う。
        let mut buffer = [0u16; 85];
        // SAFETY: 長さ 85 の領域を渡す(LOCALE_NAME_MAX_LENGTH)。
        let written = unsafe { GetUserDefaultLocaleName(buffer.as_mut_ptr(), buffer.len() as i32) };
        if written > 1 {
            return String::from_utf16_lossy(&buffer[..(written as usize - 1)]);
        }
        String::new()
    }
}

#[cfg(target_os = "linux")]
#[path = "desktop/linux.rs"]
mod os;

#[cfg(target_os = "macos")]
#[path = "desktop/macos.rs"]
mod os;

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
mod os {
    use super::{Cjk, FontCandidates};
    use std::path::PathBuf;

    pub(crate) const UI: FontCandidates = &[];
    pub(crate) const SEMIBOLD: FontCandidates = &[];
    pub(crate) const MONO: FontCandidates = &[];
    pub(crate) const SYMBOLS: FontCandidates = &[];

    pub(crate) fn font_dir() -> PathBuf { PathBuf::new() }
    pub(crate) fn cjk(_kind: Cjk, _bold: bool) -> FontCandidates { &[] }

    pub(crate) fn system_locale() -> String {
        std::env::var("LC_ALL").or_else(|_| std::env::var("LANG")).unwrap_or_default()
    }
}

pub(crate) use os::{MONO, SEMIBOLD, SYMBOLS, UI, cjk, font_dir, system_locale};

#[cfg(windows)]
#[path = "desktop/windows_font_snapshot.rs"]
mod windows_font_snapshot;

/// Prefer a verified immutable system font mapping when available. Windows
/// uses a private exclusively held snapshot, not a mapping of the original
/// system font. Other or unsupported cases retain the owned-byte read.
pub(crate) fn font_blob(path: &std::path::Path) -> Option<eframe::epaint::text::Blob> {
    #[cfg(target_os = "macos")]
    {
        // Both the snapshot check and fallback read use the same opened inode.
        use std::io::Read as _;
        let mut file = std::fs::File::open(path).ok()?;
        if let Some(map) = os::map_system_font(path, &file) {
            return Some(std::sync::Arc::new(map));
        }
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).ok()?;
        Some(std::sync::Arc::new(bytes))
    }
    #[cfg(windows)]
    {
        windows_font_snapshot::font_blob(path, &font_dir(), &std::env::temp_dir())
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        Some(std::sync::Arc::new(std::fs::read(path).ok()?))
    }
}
