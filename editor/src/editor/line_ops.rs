//! 行や単語を単位にした編集コマンド。位置はすべて文字インデックス。
use super::ops::{self, Edit, Indent, Patch, Sel, apply_patches, byte_of, covered_lines, leading_whitespace};

/// コマンドパレットやショートカットから呼ぶ編集。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum EditCommand {
    MoveLinesUp,
    MoveLinesDown,
    CopyLinesUp,
    CopyLinesDown,
    DeleteLines,
    SelectLine,
    SelectNextOccurrence,
    JumpToBracket,
    IndentLines,
    OutdentLines,
    JoinLines,
    SortLines,
    UpperCase,
    LowerCase,
    TrimTrailingWhitespace,
}

/// 単語を作る文字。VS Code と同じく、日本語の文字も単語に含める(記号と空白で区切る)。
pub fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// 隣り合う 2 文字が同じ単語の中にある。
pub fn continues_word(left: Option<char>, right: Option<char>) -> bool {
    left.is_some_and(is_word) && right.is_some_and(is_word)
}

/// Check the actual edges of a nonempty match, rather than forcing regex
/// word boundaries on punctuation such as C++ or .env.
pub(crate) fn whole_word_at(text: &str, start: usize, end: usize) -> bool {
    let found = &text[start..end];
    !found.is_empty()
        && !continues_word(text[..start].chars().next_back(), found.chars().next())
        && !continues_word(text[end..].chars().next(), found.chars().next_back())
}

/// カーソルに接する単語。空白の中ならカーソル位置の空範囲を返す。
pub fn word_around(text: &str, at: usize) -> (usize, usize) {
    let byte = byte_of(text, at);
    let left = text[..byte].chars().rev().take_while(|&c| is_word(c)).count();
    let right = text[byte..].chars().take_while(|&c| is_word(c)).count();
    let at = if byte == text.len() { text.chars().count() } else { at };
    (at - left, at + right)
}

pub fn word_at(text: &str, at: usize) -> Option<(usize, usize)> {
    let (start, end) = word_around(text, at);
    (start < end).then_some((start, end))
}

/// 選択にかかる行の番号(0 始まり、両端を含む)。行頭で終わる選択は、その行を含めない。
fn line_range(text: &str, sel: Sel) -> (usize, usize) {
    let first = ops::line_col(text, sel.min()).0 - 1;
    let (mut last, col) = ops::line_col(text, sel.max());
    last -= 1;
    if col == 1 && last > first {
        last -= 1;
    }
    (first, last)
}

fn chars(line: &str) -> usize {
    line.chars().count()
}

fn line_offset(lines: &[&str], line: usize) -> usize {
    lines[..line].iter().map(|l| chars(l) + 1).sum()
}

/// 選択行を 1 行ぶん上下に動かす。端では None。
pub fn move_lines(text: &str, sel: Sel, up: bool) -> Option<Edit> {
    let mut lines: Vec<&str> = text.split('\n').collect();
    let (first, last) = line_range(text, sel);
    if (up && first == 0) || (!up && last + 1 >= lines.len()) {
        return None;
    }
    let shift = if up {
        let moved = lines.remove(first - 1);
        lines.insert(last, moved);
        -(chars(moved) as isize + 1)
    } else {
        let moved = lines.remove(last + 1);
        lines.insert(first, moved);
        chars(moved) as isize + 1
    };
    let text = lines.join("\n");
    let length = chars(&text);
    let shifted = |p: usize| p.saturating_add_signed(shift).min(length);
    Some(Edit { sel: Sel::new(shifted(sel.anchor), shifted(sel.head)), text })
}

/// 選択行を複製する。下へのコピーは、下の複製を選ぶ。
pub fn copy_lines(text: &str, sel: Sel, up: bool) -> Edit {
    let lines: Vec<&str> = text.split('\n').collect();
    let (first, last) = line_range(text, sel);
    let block = lines[first..=last].join("\n");
    let mut out = lines[..=last].to_vec();
    out.extend_from_slice(&lines[first..]);
    let shift = if up { 0 } else { chars(&block) + 1 };
    let text = out.join("\n");
    let length = chars(&text);
    let sel = Sel::new((sel.anchor + shift).min(length), (sel.head + shift).min(length));
    Edit { text, sel }
}

/// 選択行を消す。キャレットは次の行の同じ列に置く。
pub fn delete_lines(text: &str, sel: Sel) -> Edit {
    let mut lines: Vec<&str> = text.split('\n').collect();
    let (first, last) = line_range(text, sel);
    let column = ops::line_col(text, sel.head).1 - 1;
    lines.drain(first..=last);
    let text = lines.join("\n");
    let line = first.min(lines.len().saturating_sub(1));
    let caret = if lines.is_empty() { 0 } else { line_offset(&lines, line) + column.min(chars(lines[line])) };
    Edit { text, sel: Sel::caret(caret) }
}

/// 行全体を選ぶ。もう一度呼ぶと次の行まで広げる。
pub fn select_line(text: &str, sel: Sel) -> Sel {
    let lines: Vec<&str> = text.split('\n').collect();
    let first = ops::line_col(text, sel.min()).0 - 1;
    let last = ops::line_col(text, sel.max()).0 - 1;
    let end = (line_offset(&lines, last) + chars(lines[last]) + 1).min(chars(text));
    Sel::new(line_offset(&lines, first), end)
}

/// 何も選んでいなければ単語を選び、選んでいれば同じ文字列の次の場所を選ぶ。
pub fn select_next_occurrence(text: &str, sel: Sel) -> Option<Sel> {
    if sel.is_empty() {
        return word_at(text, sel.head).map(|(a, b)| Sel::new(a, b));
    }
    let (a, b) = (byte_of(text, sel.min()), byte_of(text, sel.max()));
    let needle = &text[a..b];
    let found = text[b..].find(needle).map(|i| b + i).or_else(|| text.find(needle).filter(|&i| i != a))?;
    let start = chars(&text[..found]);
    Some(Sel::new(start, start + chars(needle)))
}

/// 選択行(1 行なら次の行とも)を 1 行につなぐ。
pub fn join_lines(text: &str, sel: Sel) -> Option<Edit> {
    let lines: Vec<&str> = text.split('\n').collect();
    let (first, mut last) = line_range(text, sel);
    if first == last {
        last += 1;
    }
    if last >= lines.len() {
        return None;
    }
    let mut joined = lines[first].to_owned();
    let mut caret = chars(&joined);
    for next in &lines[first + 1..=last] {
        joined.truncate(joined.trim_end_matches([' ', '\t']).len());
        caret = chars(&joined);
        let next = next.trim_start_matches([' ', '\t']);
        if !joined.is_empty() && !next.is_empty() {
            joined.push(' ');
        }
        joined.push_str(next);
    }
    let mut out = lines[..first].to_vec();
    out.push(&joined);
    out.extend_from_slice(&lines[last + 1..]);
    let caret = line_offset(&lines, first) + caret;
    Some(Edit { text: out.join("\n"), sel: Sel::caret(caret) })
}

/// 選択した 2 行以上を昇順に並べ替える。
pub fn sort_lines(text: &str, sel: Sel) -> Option<Edit> {
    let lines: Vec<&str> = text.split('\n').collect();
    let (first, last) = line_range(text, sel);
    if first == last {
        return None;
    }
    let mut sorted = lines[first..=last].to_vec();
    sorted.sort_unstable();
    let start = line_offset(&lines, first);
    let length: usize = sorted.iter().map(|l| chars(l) + 1).sum::<usize>() - 1;
    let mut out = lines[..first].to_vec();
    out.extend_from_slice(&sorted);
    out.extend_from_slice(&lines[last + 1..]);
    Some(Edit { text: out.join("\n"), sel: Sel::new(start, start + length) })
}

/// 選択範囲(なければカーソルの単語)の大文字・小文字を変える。
pub fn transform_case(text: &str, sel: Sel, upper: bool) -> Option<Edit> {
    let (start, end) = if sel.is_empty() { word_at(text, sel.head)? } else { (sel.min(), sel.max()) };
    let (a, b) = (byte_of(text, start), byte_of(text, end));
    let replaced = if upper { text[a..b].to_uppercase() } else { text[a..b].to_lowercase() };
    if replaced == text[a..b] {
        return None;
    }
    let new_sel = if sel.is_empty() { sel } else { Sel::new(start, start + chars(&replaced)) };
    Some(Edit { text: format!("{}{replaced}{}", &text[..a], &text[b..]), sel: new_sel })
}

/// すべての行の末尾の空白とタブを消す。
pub fn trim_trailing_whitespace(text: &str, sel: Sel) -> Option<Edit> {
    let mut patches = Vec::new();
    let mut start = 0;
    for line in text.split('\n') {
        let length = chars(line);
        let extra = line.len() - line.trim_end_matches([' ', '\t']).len();
        if extra > 0 {
            patches.push(Patch { at: start + length - extra, delete: extra, insert: String::new() });
        }
        start += length + 1;
    }
    (!patches.is_empty()).then(|| apply_patches(text, sel, &patches))
}

/// 選択行を 1 段字下げする(1 行だけでも行頭に入れる)。
pub fn indent_lines(text: &str, sel: Sel, ind: Indent) -> Option<Edit> {
    let unit = ind.unit();
    let patches: Vec<Patch> = covered_lines(text, sel)
        .into_iter()
        .filter(|(_, line)| !line.is_empty())
        .map(|(at, _)| Patch { at, delete: 0, insert: unit.clone() })
        .collect();
    (!patches.is_empty()).then(|| {
        let mut edit = apply_patches(text, sel, &patches);
        // 行頭のキャレットも、字下げと一緒に動かす。
        if sel.is_empty() {
            edit.sel = Sel::caret(sel.head + chars(&unit));
        }
        edit
    })
}

/// 行頭の最初の文字と行の先頭を行き来する Home キーの移動先。
pub fn smart_home(text: &str, head: usize) -> usize {
    let byte = byte_of(text, head);
    let start = text[..byte].rfind('\n').map_or(0, |i| i + 1);
    let line = text[start..].split('\n').next().unwrap_or("");
    let line_start = head - chars(&text[start..byte]);
    let indent = leading_whitespace(line).len();
    if head == line_start + indent { line_start } else { line_start + indent }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text_of(edit: Option<Edit>) -> (String, Sel) {
        let edit = edit.unwrap();
        (edit.text, edit.sel)
    }

    #[test]
    fn lines_move_and_copy_with_the_selection() {
        let text = "一\n二二\n三\n";
        assert_eq!(text_of(move_lines(text, Sel::caret(3), true)), ("二二\n一\n三\n".into(), Sel::caret(1)));
        assert_eq!(text_of(move_lines(text, Sel::caret(3), false)), ("一\n三\n二二\n".into(), Sel::caret(5)));
        assert!(move_lines(text, Sel::caret(0), true).is_none());
        // 行頭で終わる選択は次の行を含めない。
        assert_eq!(text_of(move_lines(text, Sel::new(0, 2), false)).0, "二二\n一\n三\n");
        let down = copy_lines("a\nb", Sel::caret(3), false);
        assert_eq!((down.text.as_str(), down.sel), ("a\nb\nb", Sel::caret(5)));
        let up = copy_lines("a\nb", Sel::caret(0), true);
        assert_eq!((up.text.as_str(), up.sel), ("a\na\nb", Sel::caret(0)));
    }

    #[test]
    fn lines_delete_select_join_and_sort() {
        let text = "abc\n日本語\nz";
        let deleted = delete_lines(text, Sel::caret(2));
        assert_eq!((deleted.text.as_str(), deleted.sel), ("日本語\nz", Sel::caret(2)));
        assert_eq!(delete_lines("only", Sel::caret(2)).text, "");
        assert_eq!(delete_lines("a\nb", Sel::caret(2)).text, "a");
        let first = select_line(text, Sel::caret(1));
        assert_eq!(first, Sel::new(0, 4));
        assert_eq!(select_line(text, first), Sel::new(0, 8));
        assert_eq!(text_of(join_lines("a {  \n    b\nc", Sel::caret(0))), ("a { b\nc".into(), Sel::caret(3)));
        assert!(join_lines("a", Sel::caret(0)).is_none());
        assert_eq!(text_of(sort_lines("c\nb\na\n", Sel::new(0, 6))), ("a\nb\nc\n".into(), Sel::new(0, 5)));
        assert!(sort_lines("b\na", Sel::caret(0)).is_none());
    }

    #[test]
    fn words_and_occurrences() {
        let text = "値ab_1 値ab_1 、商品リスト。";
        assert_eq!(word_at(text, 1), Some((0, 5)));
        assert_eq!(word_at(text, 5), Some((0, 5)));
        assert_eq!(word_at(text, 15), Some((13, 18)));
        assert_eq!(word_at("  ", 1), None);
        let first = select_next_occurrence(text, Sel::caret(2)).unwrap();
        assert_eq!(first, Sel::new(0, 5));
        let second = select_next_occurrence(text, first).unwrap();
        assert_eq!(second, Sel::new(6, 11));
        assert_eq!(select_next_occurrence(text, second).unwrap(), first);
        assert_eq!(select_next_occurrence("abc", Sel::new(0, 3)), None);
    }

    #[test]
    fn case_whitespace_and_home() {
        assert_eq!(text_of(transform_case("aß c", Sel::new(0, 2), true)), ("ASS c".into(), Sel::new(0, 3)));
        assert_eq!(text_of(transform_case("x Foo", Sel::caret(3), false)).0, "x foo");
        assert!(transform_case("123", Sel::caret(1), true).is_none());
        let trimmed = text_of(trim_trailing_whitespace("a  \n　b\t\n", Sel::caret(3)));
        assert_eq!(trimmed, ("a\n　b\n".into(), Sel::caret(1)));
        assert_eq!(smart_home("    日本", 6), 4);
        assert_eq!(smart_home("    日本", 4), 0);
        assert_eq!(smart_home("x\n  y", 2), 4);
        let ind = Indent { size: 2, spaces: true };
        assert_eq!(text_of(indent_lines("ab", Sel::caret(1), ind)), ("  ab".into(), Sel::caret(3)));
    }
}
