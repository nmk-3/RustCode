//! System font candidates and preferred UI language on macOS.
use super::{Cjk, FontCandidates};
use std::ffi::{CStr, c_void};
use std::path::PathBuf;

pub(crate) const UI: FontCandidates = &[("HelveticaNeue.ttc", 0), ("Supplemental/Arial.ttf", 0)];
pub(crate) const SEMIBOLD: FontCandidates = &[("Supplemental/Arial Bold.ttf", 0), ("HelveticaNeue.ttc", 0)];
pub(crate) const MONO: FontCandidates = &[("Menlo.ttc", 0), ("Monaco.ttf", 0)];
pub(crate) const SYMBOLS: FontCandidates = &[("Apple Symbols.ttf", 0)];

pub(crate) fn font_dir() -> PathBuf { PathBuf::from("/System/Library/Fonts") }

pub(crate) fn cjk(kind: Cjk, bold: bool) -> FontCandidates {
    match (kind, bold) {
        (Cjk::Japanese, false) => &[("ヒラギノ角ゴシック W3.ttc", 0), ("Supplemental/Arial Unicode.ttf", 0)],
        (Cjk::Japanese, true) => &[("ヒラギノ角ゴシック W6.ttc", 0), ("ヒラギノ角ゴシック W3.ttc", 0)],
        (Cjk::Korean, _) => &[("AppleSDGothicNeo.ttc", 0), ("Supplemental/Arial Unicode.ttf", 0)],
        (Cjk::SimplifiedChinese, _) => &[("PingFang.ttc", 0), ("Hiragino Sans GB.ttc", 0), ("Supplemental/Arial Unicode.ttf", 0)],
        (Cjk::TraditionalChinese, _) => &[("Supplemental/Arial Unicode.ttf", 0), ("PingFang.ttc", 0)],
    }
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFLocaleCopyPreferredLanguages() -> *const c_void;
    fn CFArrayGetCount(array: *const c_void) -> isize;
    fn CFArrayGetValueAtIndex(array: *const c_void, index: isize) -> *const c_void;
    fn CFStringGetCString(string: *const c_void, buffer: *mut libc::c_char, size: isize, encoding: u32) -> u8;
    fn CFRelease(value: *const c_void);
}

fn preferred_language() -> Option<String> {
    const UTF8: u32 = 0x08000100;
    // SAFETY: Apple specifies an owned array of CFString objects. Convert a
    // borrowed element to a bounded, owned Rust string before releasing it.
    unsafe {
        let list = CFLocaleCopyPreferredLanguages();
        if list.is_null() { return None; }
        let mut buffer = [0; 256];
        let found = CFArrayGetCount(list) > 0
            && CFStringGetCString(CFArrayGetValueAtIndex(list, 0), buffer.as_mut_ptr(), buffer.len() as isize, UTF8) != 0;
        CFRelease(list);
        found.then(|| CStr::from_ptr(buffer.as_ptr()).to_string_lossy().into_owned())
            .filter(|s| !s.is_empty())
    }
}

pub(crate) fn system_locale() -> String {
    preferred_language().or_else(|| {
        ["LC_ALL", "LC_MESSAGES", "LANG"].into_iter().filter_map(|key| std::env::var(key).ok())
            .find(|value| !value.is_empty())
    }).unwrap_or_default()
}
