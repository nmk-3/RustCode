//! 位置と URI の変換。LSP は行が 0 始まり・列が UTF-16 単位、アプリは行も列も 1 始まりの文字数。
use std::path::{Path, PathBuf};

use super::Pos;

/// 本文の行の切れ目。位置の変換を何度も行うときに 1 回だけ作る。
pub struct LineIndex<'a> {
    text: &'a str,
    /// 各行の先頭のバイト位置。本文が分からないときは空。
    starts: Vec<usize>,
}

impl<'a> LineIndex<'a> {
    pub fn new(text: &'a str) -> Self {
        let mut starts = vec![0];
        starts.extend(text.match_indices('\n').map(|(i, _)| i + 1));
        Self { text, starts }
    }

    /// 本文が読めないファイル用。列を UTF-16 の位置のまま使う。
    pub fn unknown() -> Self {
        Self { text: "", starts: Vec::new() }
    }

    pub fn count(&self) -> usize {
        self.starts.len()
    }

    /// 0 始まりの行の内容(改行を除く)。範囲外は空。
    pub fn line(&self, line: usize) -> &'a str {
        let Some(&start) = self.starts.get(line) else { return "" };
        let end = self.starts.get(line + 1).map_or(self.text.len(), |next| next - 1);
        let line = &self.text[start..end];
        line.strip_suffix('\r').unwrap_or(line)
    }

    /// LSP の位置をアプリの位置にする。範囲外は端に丸める。
    pub fn pos(&self, line: u32, utf16: u32) -> Pos {
        let line = line as usize;
        if self.starts.is_empty() {
            return Pos { line: line + 1, col: utf16 as usize + 1 };
        }
        if line >= self.count() {
            let last = self.count() - 1;
            return Pos { line: last + 1, col: self.line(last).chars().count() + 1 };
        }
        Pos { line: line + 1, col: chars_of_utf16(self.line(line), utf16) + 1 }
    }

    /// アプリの位置を LSP の (行, 列) にする。
    pub fn lsp(&self, pos: Pos) -> (u32, u32) {
        let line = pos.line.saturating_sub(1).min(self.count().saturating_sub(1));
        let utf16: usize = self.line(line).chars().take(pos.col.saturating_sub(1)).map(char::len_utf16).sum();
        (line as u32, utf16 as u32)
    }
}

/// 行の中の UTF-16 の位置が何文字目か。サロゲートペアの途中はその文字の手前に丸める。
pub fn chars_of_utf16(line: &str, utf16: u32) -> usize {
    let mut units = 0;
    let mut chars = 0;
    for c in line.chars() {
        units += c.len_utf16() as u32;
        if units > utf16 {
            break;
        }
        chars += 1;
    }
    chars
}

/// 本文の書き換えで行がずれる分を、診断などの位置に反映するための情報(行は 0 始まり)。
pub struct LineShift {
    /// 変わっていない先頭の行数。
    head: usize,
    /// 書き換え前・後の、変わった範囲の終わり。
    old_end: usize,
    new_end: usize,
}

impl LineShift {
    pub fn between(old: &str, new: &str) -> Self {
        let old: Vec<&str> = old.split('\n').collect();
        let new: Vec<&str> = new.split('\n').collect();
        let head = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
        let room = old.len().min(new.len()) - head;
        let tail = old.iter().rev().zip(new.iter().rev()).take(room).take_while(|(a, b)| a == b).count();
        Self { head, old_end: old.len() - tail, new_end: new.len() - tail }
    }

    /// 1 始まりの位置をずらす。
    pub fn apply(&self, pos: Pos) -> Pos {
        let line = pos.line.saturating_sub(1);
        let line = if line < self.head {
            line
        } else if line >= self.old_end {
            line - self.old_end + self.new_end
        } else {
            line.min(self.new_end.saturating_sub(1).max(self.head))
        };
        Pos { line: line + 1, col: pos.col }
    }
}

/// `\\?\` を外し、ドライブ文字を大文字にする。
#[cfg(windows)]
pub fn normalize(path: &Path) -> PathBuf {
    let Some(text) = path.to_str() else { return path.to_path_buf() };
    let text = match text.strip_prefix(r"\\?\UNC\") {
        Some(rest) => format!(r"\\{rest}"),
        None => text.strip_prefix(r"\\?\").unwrap_or(text).to_owned(),
    };
    let mut chars = text.chars();
    match (chars.next(), chars.next()) {
        (Some(drive), Some(':')) if drive.is_ascii_alphabetic() => {
            PathBuf::from(format!("{}{}", drive.to_ascii_uppercase(), &text[1..]))
        }
        _ => PathBuf::from(text),
    }
}

/// 同じファイルかを調べるための鍵。Windows は大文字と小文字を区別しない。
#[cfg(windows)]
pub fn key(path: &Path) -> String {
    normalize(path).to_string_lossy().replace('/', "\\").to_lowercase()
}

#[cfg(unix)]
pub fn normalize(path: &Path) -> PathBuf {
    path.to_path_buf()
}

#[cfg(unix)]
pub(crate) use crate::platform::vcs_lsp::{path_to_uri, uri_to_path};
#[cfg(unix)]
pub(crate) use crate::platform::vcs_lsp::native_path_key as key;

#[cfg(windows)]
pub fn path_to_uri(path: &Path) -> String {
    let text = normalize(path).to_string_lossy().replace('\\', "/");
    let mut uri = String::from("file://");
    let rest = match text.strip_prefix("//") {
        // UNC はホスト名をそのまま置く。
        Some(unc) => unc,
        None => {
            if !text.starts_with('/') {
                uri.push('/');
            }
            text.as_str()
        }
    };
    for byte in rest.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~/:".contains(&byte) {
            uri.push(byte as char);
        } else {
            uri.push_str(&format!("%{byte:02X}"));
        }
    }
    uri
}

/// file: 以外の URI は None。
#[cfg(windows)]
pub fn uri_to_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let rest = rest.split(['?', '#']).next().unwrap_or(rest);
    let bytes = rest.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |b: u8| (b as char).to_digit(16);
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(high), Some(low)) = (hex(bytes[i + 1]), hex(bytes[i + 2]))
        {
            decoded.push((high * 16 + low) as u8);
            i += 3;
        } else {
            decoded.push(bytes[i]);
            i += 1;
        }
    }
    let decoded = String::from_utf8_lossy(&decoded).into_owned();
    // "localhost" は自分のコンピューター。
    let decoded = match decoded.get(..10) {
        Some(host) if host.eq_ignore_ascii_case("localhost/") => decoded[9..].to_owned(),
        _ => decoded,
    };
    let path = match decoded.strip_prefix('/') {
        Some(local) if local.as_bytes().get(1) == Some(&b':') => local.to_owned(),
        Some(_) => decoded,
        // ホスト名が付いていれば UNC。
        None => format!("//{decoded}"),
    };
    let path = if cfg!(windows) { path.replace('/', "\\") } else { path };
    Some(normalize(Path::new(&path)))
}
