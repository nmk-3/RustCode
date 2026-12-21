//! ログの受け口と、画面に出す文字列の長さの制限。
use std::cell::RefCell;
use std::rc::Rc;

use super::manifest::is_invisible;

/// 1 回の呼び出しで溜められるログの行数。
const MAX_PENDING_LINES: usize = 1_000;
pub(crate) const MAX_MESSAGE_CHARS: usize = 2_000;

pub(crate) type LogSink = Rc<RefCell<Vec<String>>>;

pub(crate) fn truncate(text: &str, max_chars: usize) -> String {
    match text.char_indices().nth(max_chars) {
        Some((i, _)) => format!("{}…", &text[..i]),
        None => text.to_owned(),
    }
}

/// 画面に並べる文字列は、改行の数も抑える。
pub(crate) fn clip(text: &str, max_chars: usize, max_lines: usize) -> String {
    let mut text = truncate(text, max_chars);
    if let Some((i, _)) = text.match_indices('\n').nth(max_lines - 1) {
        text.truncate(i);
        text.push('…');
    }
    text
}

pub(crate) fn push_log(sink: &LogSink, line: &str) {
    let mut log = sink.borrow_mut();
    // 1 回の呼び出しで大量に出力されてもメモリを食い尽くさないようにする。
    if log.len() < MAX_PENDING_LINES {
        log.push(clip(line, MAX_MESSAGE_CHARS, 20));
    }
}

/// プラグインが出した文章を、1 行ずつ `[id]` を付けて残す。
/// 改行を含む文章で、別のプラグインや本体の行に見せかけられないようにする。
pub(crate) fn push_plugin_log(sink: &LogSink, id: &str, text: &str) {
    let plain = |line: &str| -> String { line.chars().filter(|&c| c == '\t' || !is_invisible(c)).collect() };
    if text.trim().is_empty() {
        push_log(sink, &format!("[{id}]"));
    }
    for line in text.lines().take(20) {
        push_log(sink, &format!("[{id}] {}", plain(&truncate(line, MAX_MESSAGE_CHARS))));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugin_log_lines_cannot_reorder_or_forge_text() {
        let sink = LogSink::default();
        push_plugin_log(&sink, "p", "a\u{202e}b\n[other] c\u{1b}");
        assert_eq!(*sink.borrow(), ["[p] ab", "[p] [other] c"]);
    }
}
