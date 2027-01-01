//! Open documents, UTF-16 positions and incremental diagnostic updates.
use crate::{check, hover, markup::Extractor as Scanner, scan::Lang};
use serde_json::{json, Value};
use std::{ops::Range, sync::Arc};

const BLOCK: usize = 64;
const MAX_ERRORS: usize = 100;
pub const MAX_BYTES: usize = 32 * 1024 * 1024;

#[derive(Clone)]
struct Diagnostic {
    line: usize,
    columns: Range<usize>,
    message: String,
}

// Storing scanner state roughly every BLOCK lines keeps the index small for
// documents with many short lines. Each checkpoint is *before* that line.
#[derive(Clone, Copy)]
struct Checkpoint {
    line: usize,
    offset: usize,
    scanner: Scanner,
}

#[derive(Clone)]
pub struct Document {
    pub lang: Lang,
    // Immutable snapshots are shared with the live code analyzer. An edit
    // detaches only when that snapshot is still in use.
    text: Arc<String>,
    index: Vec<Checkpoint>,
    errors: Vec<Diagnostic>,
}

pub fn range(line: usize, cols: Range<usize>) -> Value {
    json!({
        "start": {"line": line, "character": cols.start},
        "end": {"line": line, "character": cols.end}
    })
}

// LSP treats CR, LF and CRLF as one line break each, including a final
// terminator that opens a new, empty line.
fn lines(text: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut start = 0;
    std::iter::from_fn(move || {
        let tail = text.get(start..)?;
        let at = start;
        if let Some(n) = tail.find(['\r', '\n']) {
            start += n + if tail[n..].starts_with("\r\n") { 2 } else { 1 };
            Some((at, &tail[..n]))
        } else {
            start = text.len() + 1;
            Some((at, tail))
        }
    })
}

fn position(pos: &Value) -> Option<(usize, usize)> {
    Some((
        usize::try_from(pos["line"].as_u64()?).ok()?,
        usize::try_from(pos["character"].as_u64()?).ok()?,
    ))
}

// Clamp past-EOL positions per LSP, but never split a UTF-16 surrogate pair.
fn byte_at(line: &str, mut col: usize) -> Option<usize> {
    for (i, c) in line.char_indices() {
        if col == 0 {
            return Some(i);
        }
        col = col.checked_sub(c.len_utf16())?;
    }
    Some(line.len())
}

fn inspect(
    lang: Lang,
    scanner: &mut Scanner,
    line: usize,
    source: &str,
    following: &str,
    errors: &mut Vec<Diagnostic>,
) {
    let (mut prev, mut col) = (0, 0);
    scanner.line_with_following(lang, source, following, |lang, mut p| {
        if errors.len() >= MAX_ERRORS || !p.confirmed(lang, source, following) {
            return;
        }
        let Some(issue) = check::check(lang, &p) else {
            return;
        };
        let start = p.start + issue.offset;
        col += source[prev..start].encode_utf16().count();
        prev = start;
        let width = source[start..start + issue.width].encode_utf16().count();
        errors.push(Diagnostic {
            line,
            columns: col..col + width,
            message: issue.message,
        });
    });
}

impl Document {
    pub fn new(lang: Lang, text: String) -> Self {
        let mut doc = Self {
            lang,
            text: Arc::new(text),
            index: Vec::new(),
            errors: Vec::new(),
        };
        doc.rebuild();
        doc
    }

    pub fn text(&self) -> &str {
        self.text.as_str()
    }

    pub fn shared_text(&self) -> Arc<String> {
        Arc::clone(&self.text)
    }

    pub fn matches_text(&self, snapshot: &Arc<String>) -> bool {
        Arc::ptr_eq(&self.text, snapshot) || self.text.as_str() == snapshot.as_str()
    }

    fn rebuild(&mut self) {
        self.index.clear();
        self.errors.clear();
        let mut scanner = Scanner::default();
        for (n, (offset, s)) in lines(&self.text).enumerate() {
            if n % BLOCK == 0 {
                self.index.push(Checkpoint {
                    line: n,
                    offset,
                    scanner,
                });
            }
            inspect(
                self.lang,
                &mut scanner,
                n,
                s,
                &self.text[offset + s.len()..],
                &mut self.errors,
            );
        }
    }

    fn block(&self, line: usize) -> usize {
        // There is always a checkpoint for line zero, even in an empty file.
        self.index.partition_point(|c| c.line <= line) - 1
    }

    // Return the line actually addressed and its byte offset. Clients may
    // name the line after the last one to cover a final line without a
    // terminator, so clamp such positions to the end of the document.
    // Rejecting them would leave our copy permanently out of step.
    fn locate(&self, (line, col): (usize, usize)) -> Option<(usize, usize)> {
        let c = &self.index[self.block(line)];
        let mut last = c.line;
        for (n, (at, s)) in lines(&self.text[c.offset..]).enumerate() {
            last = c.line + n;
            if last == line {
                return Some((line, c.offset + at + byte_at(s, col)?));
            }
        }
        Some((last, self.text.len()))
    }

    fn edit(&mut self, edit: &Value, limit: usize) -> Option<()> {
        let insert = edit["text"].as_str()?;
        if insert.len() > limit {
            return None;
        }
        let span = &edit["range"];
        if span.is_null() {
            if let Some(text) = Arc::get_mut(&mut self.text) {
                text.clear();
                text.push_str(insert);
            } else {
                self.text = Arc::new(insert.to_owned());
            }
            self.rebuild();
            return Some(());
        }
        let a = position(&span["start"])?;
        let b = position(&span["end"])?;
        if a > b {
            return None;
        }
        let (line, start) = self.locate(a)?;
        let (_, end) = self.locate(b)?;
        let removed = end - start;
        if self.text.len() - removed + insert.len() > limit {
            return None;
        }
        if self.text[start..end] == *insert {
            return Some(());
        }
        // Include the preceding line: a CR may merge with the next LF.
        // Heredoc and simple Bash quoted prose recognition use bounded
        // lookahead: editing a closer can change an earlier header line.
        let rewind = match self.lang {
            Lang::Ruby => crate::scan::RUBY_HEREDOC_LOOKAHEAD_LINES + 1,
            Lang::Bash => crate::scan::BASH_HEREDOC_LOOKAHEAD_LINES + 1,
            Lang::Python => crate::scan::PYTHON_REGEX_LOOKAHEAD_LINES + 1,
            _ => 1,
        };
        let first = self.block(line.saturating_sub(rewind));
        Arc::make_mut(&mut self.text).replace_range(start..end, insert);
        self.rescan(first, end, removed, insert.len());
        Some(())
    }

    // Reuse the unchanged suffix once both its byte location and incoming
    // lexer state match. Line numbers can shift after a newline edit.
    fn rescan(&mut self, first: usize, end: usize, removed: usize, added: usize) {
        let origin = self.index[first];
        let mut scanner = origin.scanner;
        let mut blocks = Vec::new();
        let mut fresh = Vec::new();
        let mut next = self.index.partition_point(|c| c.offset <= end);
        let mut resume = None;
        let before = self.errors.partition_point(|d| d.line < origin.line);
        let shifted = |offset: usize| offset - removed + added;
        for (n, (relative, s)) in lines(&self.text[origin.offset..]).enumerate() {
            let offset = origin.offset + relative;
            let line = origin.line + n;
            if let Some(cp) = self.index.get(next) {
                if offset == shifted(cp.offset) {
                    // If diagnostics were capped, we may need to discover
                    // previously hidden errors after removing a visible one.
                    let covered = self.errors.len() < MAX_ERRORS
                        || before + fresh.len()
                            >= self.errors.partition_point(|d| d.line < cp.line);
                    if scanner == cp.scanner && n >= BLOCK / 2 && covered {
                        // Avoid creating small blocks on repeated edits.
                        if n % BLOCK > 0 && n % BLOCK < BLOCK / 2 {
                            blocks.pop();
                        }
                        resume = Some((cp.line, line));
                        break;
                    }
                    next += 1;
                }
            }
            if n > 0 && n % BLOCK == 0 {
                blocks.push(Checkpoint {
                    line,
                    offset,
                    scanner,
                });
            }
            inspect(
                self.lang,
                &mut scanner,
                line,
                s,
                &self.text[offset + s.len()..],
                &mut fresh,
            );
        }
        let (old, new) = resume.unwrap_or((usize::MAX, usize::MAX));
        let after = self.errors.partition_point(|d| d.line < old);
        if resume.is_some() {
            for cp in &mut self.index[next..] {
                cp.offset = shifted(cp.offset);
                cp.line = cp.line - old + new;
            }
            for d in &mut self.errors[after..] {
                d.line = d.line - old + new;
            }
        } else {
            next = self.index.len();
        }
        self.index.splice(first + 1..next, blocks);
        self.errors.splice(before..after, fresh);
        self.errors.truncate(MAX_ERRORS);
    }

    #[cfg(test)]
    pub fn change(&mut self, changes: &[Value]) -> bool {
        self.change_limited(changes, MAX_BYTES)
    }

    pub fn change_limited(&mut self, changes: &[Value], limit: usize) -> bool {
        let limit = limit.min(MAX_BYTES);
        let changed = match changes {
            [] => false,
            [one] => self.edit(one, limit).is_some(),
            batch => {
                // Each range refers to the result of all preceding edits.
                // If any is invalid, leave the original document intact.
                let mut updated = self.clone();
                if batch.iter().any(|op| updated.edit(op, limit).is_none()) {
                    return false;
                }
                *self = updated;
                true
            }
        };
        if changed {
            // Large deletions should not indefinitely retain the former raw
            // document allocation or its line checkpoints. Avoid churning
            // capacities on ordinary keystrokes; this is not a total heap cap.
            if self.text.capacity() > self.text.len().saturating_mul(2).saturating_add(64 * 1024) {
                Arc::make_mut(&mut self.text).shrink_to_fit();
            }
            if self.index.capacity() > self.index.len().saturating_mul(2).saturating_add(64) {
                self.index.shrink_to_fit();
            }
        }
        changed
    }

    pub fn diagnostics(&self) -> Vec<Value> {
        self.errors
            .iter()
            .map(|e| {
                json!({
                    "range":range(e.line,e.columns.clone()),
                    "message":e.message, "severity":1, "source":"rx-lsp"
                })
            })
            .collect()
    }

    pub fn hover(&self, pos: &Value) -> Option<Value> {
        let (line, col) = position(pos)?;
        let cp = self.index.get(self.block(line))?;
        if line - cp.line > 2 * BLOCK {
            return None;
        }
        let mut scanner = cp.scanner;
        let mut result = None;
        for (n, (at, s)) in lines(&self.text[cp.offset..])
            .take(line - cp.line + 1)
            .enumerate()
        {
            if n < line - cp.line {
                scanner.line_with_following(
                    self.lang,
                    s,
                    &self.text[cp.offset + at + s.len()..],
                    |_, _| {},
                );
                continue;
            }
            let byte = byte_at(s, col)?;
            scanner.line_with_following(
                self.lang,
                s,
                &self.text[cp.offset + at + s.len()..],
                |lang, mut p| {
                    if !p.confirmed(lang, s, &self.text[cp.offset + at + s.len()..]) {
                        return;
                    }
                    if let Some(info) = hover::describe(lang, &p, s, line, byte) {
                        result = Some(info)
                    }
                },
            );
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ruby_heredoc_lookahead_rewinds_incremental_checkpoint() {
        let content = format!(
            "emit <<label\n{}label\nreal = /[/\n",
            "/[prose/\n".repeat(130)
        );
        let mut d = Document::new(Lang::Ruby, content);
        assert_eq!(d.diagnostics().len(), 1);
        assert_eq!(d.diagnostics()[0]["range"]["start"]["line"], 132);
        assert!(d.hover(&json!({"line":65,"character":1})).is_none());
        matches_fresh(&d);
        assert!(d.change(&[edit(131, 0, 5, "other")]));
        matches_fresh(&d);
        assert!(d.diagnostics().len() > 1);
        assert!(d.change(&[edit(131, 0, 5, "label")]));
        matches_fresh(&d);
        assert_eq!(d.diagnostics().len(), 1);
        assert_eq!(d.diagnostics()[0]["range"]["start"]["line"], 132);
        assert!(d.hover(&json!({"line":65,"character":1})).is_none());
    }

    #[test]
    fn bash_heredoc_lookahead_rewinds_incremental_checkpoint() {
        let content = format!(
            "cat <<'EOF'\n{}EOF\n[[ x =~ [actual ]]\n",
            "[[ x =~ [prose ]]\n".repeat(130)
        );
        let mut d = Document::new(Lang::Bash, content);
        assert_eq!(d.diagnostics().len(), 1);
        assert_eq!(d.diagnostics()[0]["range"]["start"]["line"], 132);
        matches_fresh(&d);
        assert!(d.change(&[edit(131, 0, 3, "other")]));
        matches_fresh(&d);
        assert!(d.diagnostics().len() > 1);
        assert!(d.change(&[edit(131, 0, 5, "EOF")]));
        matches_fresh(&d);
        assert_eq!(d.diagnostics().len(), 1);
        assert_eq!(d.diagnostics()[0]["range"]["start"]["line"], 132);
    }

    #[test]
    fn bash_unquoted_heredoc_body_edits_revalidate_lookahead() {
        let content = format!(
            "cat <<EOF\n{}plain\nEOF\n[[ x =~ [actual ]]\n",
            "[[ x =~ [prose ]]\n".repeat(70)
        );
        let mut d = Document::new(Lang::Bash, content);
        assert_eq!(d.diagnostics().len(), 1);
        assert!(d.change(&[edit(71, 0, 5, "$value")]));
        matches_fresh(&d);
        assert!(d.diagnostics().len() > 1);
        assert!(d.change(&[edit(71, 0, 6, "plain")]));
        matches_fresh(&d);
        assert_eq!(d.diagnostics().len(), 1);
    }

    #[test]
    fn bash_argument_proof_revalidates_incoming_checkpoint_state() {
        let text = format!(
            "name=ok\n{}echo [[ x =~ [prose ]]\n[[ x =~ [actual ]]\n",
            "name=ok\n".repeat(70)
        );
        let mut d = Document::new(Lang::Bash, text);
        assert_eq!(d.diagnostics().len(), 1);
        assert_eq!(d.diagnostics()[0]["range"]["start"]["line"], 72);
        matches_fresh(&d);
        assert!(d.change(&[edit(0, 5, 7, "$value")]));
        matches_fresh(&d);
        assert_eq!(d.diagnostics().len(), 2);
        assert!(d.change(&[edit(0, 5, 11, "ok")]));
        matches_fresh(&d);
        assert_eq!(d.diagnostics().len(), 1);
        assert_eq!(d.diagnostics()[0]["range"]["start"]["line"], 72);
    }

    #[test]
    fn bash_multiline_quote_resumes_utf16_and_rewinds_closing_edit() {
        let text = format!(
            "printf '%s' 'example\n{}🌱終わり'; [[ x =~ [actual ]]\n",
            "[[ x =~ [prose ]]\n".repeat(130)
        );
        let mut d = Document::new(Lang::Bash, text);
        let col = "🌱終わり'; [[ x =~ ".encode_utf16().count();
        let expected = range(131, col..col + 1);
        assert_eq!(d.diagnostics().len(), 1);
        assert_eq!(d.diagnostics()[0]["range"], expected);
        matches_fresh(&d);
        let closer = "🌱終わり".encode_utf16().count();
        assert!(d.change(&[edit(131, closer, closer + 1, "")]));
        matches_fresh(&d);
        assert!(d.diagnostics().len() > 1);
        assert!(d.change(&[edit(131, closer, closer, "'")]));
        matches_fresh(&d);
        assert_eq!(d.diagnostics().len(), 1);
        assert_eq!(d.diagnostics()[0]["range"], expected);
    }

    #[test]
    fn bash_double_quote_proof_rechecks_body_expansion_and_hover() {
        let text = format!(
            "printf '%s' \"example\n{}plain\n\" && [[ x =~ ^x+$ ]]\n",
            "[[ x =~ [prose ]]\n".repeat(70)
        );
        let mut d = Document::new(Lang::Bash, text);
        assert!(d.diagnostics().is_empty());
        assert!(d.hover(&json!({"line":65,"character":8})).is_none());
        matches_fresh(&d);
        assert!(d.change(&[edit(71, 0, 5, "$value")]));
        matches_fresh(&d);
        assert!(d.diagnostics().len() > 1);
        assert!(d.change(&[edit(71, 0, 6, "plain")]));
        matches_fresh(&d);
        assert!(d.diagnostics().is_empty());
        assert!(d.hover(&json!({"line":65,"character":8})).is_none());
    }

    #[test]
    fn major_shrink_releases_text_and_checkpoint_reserve() {
        let mut d = Document::new(Lang::Go, "\n".repeat(200_000));
        assert!(d.text.capacity() >= 200_000);
        assert!(d.index.capacity() >= 3000);
        assert!(d.change(&[json!({"text":"let x=1;"})]));
        assert!(d.text.capacity() <= 64 * 1024 + 2 * d.text.len());
        assert!(d.index.capacity() <= 64 + 2 * d.index.len());
        matches_fresh(&d);
    }

    #[test]
    fn aggregate_budget_is_enforced_during_atomic_incremental_edits() {
        let mut d = Document::new(Lang::Go, "abc".into());
        assert!(!d.change_limited(&[edit(0, 3, 3, "def")], 4));
        assert_eq!(d.text(), "abc");
        assert!(!d.change_limited(&[edit(0, 0, 1, "a"), edit(0, 3, 3, "def")], 4));
        assert_eq!(d.text(), "abc");
        assert!(d.change_limited(&[edit(0, 0, 3, "abcd")], 4));
        assert_eq!(d.text(), "abcd");
    }

    fn edit(line: usize, a: usize, b: usize, text: &str) -> Value {
        json!({"range":range(line,a..b),"text":text})
    }
    fn matches_fresh(doc: &Document) {
        let expected = Document::new(doc.lang, doc.text().to_owned());
        assert_eq!(doc.diagnostics(), expected.diagnostics());
        let mut scanner = Scanner::default();
        let mut checkpoints = doc.index.iter().peekable();
        for (line, (offset, s)) in lines(&doc.text).enumerate() {
            if let Some(cp) = checkpoints.next_if(|cp| cp.line == line) {
                assert_eq!(cp.offset, offset);
                assert_eq!(cp.scanner, scanner);
            }
            scanner.line_with_following(doc.lang, s, &doc.text[offset + s.len()..], |_, _| {});
        }
        assert!(checkpoints.next().is_none());
        assert!(doc
            .index
            .windows(2)
            .all(|pair| (BLOCK / 2..2 * BLOCK).contains(&(pair[1].line - pair[0].line))));
    }

    #[test]
    fn line_endings_and_utf16() {
        let mut doc = Document::new(Lang::Regex, "abc\r🍏(\r\nx\n".into());
        assert_eq!(doc.diagnostics()[0]["range"], range(1, 2..3));
        assert!(doc.change(&[edit(1, 2, 3, ""), edit(3, 0, 0, "[")]));
        assert_eq!(doc.text(), "abc\r🍏\r\nx\n[");
        assert_eq!(doc.diagnostics()[0]["range"], range(3, 0..1));
        assert!(!doc.change(&[edit(1, 1, 1, "x")]));
        assert!(!doc.change(&[edit(1, 0, 0, "a"), edit(1, 2, 2, "b")]));
        assert_eq!(doc.text(), "abc\r🍏\r\nx\n[");
        assert!(doc.change(&[edit(1, 0, 2, "")]));
        assert_eq!(doc.diagnostics()[0]["range"], range(3, 0..1));
        matches_fresh(&doc);
    }

    #[test]
    fn positions_past_the_end_are_clamped() {
        let span = |a: usize, b: usize, text: &str| json!({"range":{"start":{"line":a,"character":0},"end":{"line":b,"character":0}},"text":text});
        // Replace a final line that has no terminator.
        let mut doc = Document::new(Lang::JS, "let a;\nconst r=/a/;".into());
        assert!(doc.change(&[span(1, 2, "const r=/(/;")]));
        assert_eq!(doc.text(), "let a;\nconst r=/(/;");
        assert_eq!(doc.diagnostics()[0]["range"], range(1, 9..10));
        matches_fresh(&doc);
        // Both ends may lie far outside, including around a checkpoint and
        // where the inserted LF joins a CR at the end of the document.
        for rows in [0, 1, 63, 64, 65, 200] {
            for (a, b) in [
                (rows + 1, rows + 1),
                (rows + 9, 9999),
                (usize::MAX, usize::MAX),
            ] {
                let text = "/(/\r".repeat(rows);
                let mut doc = Document::new(Lang::JS, text.clone());
                assert!(doc.change(&[span(a, b, "\n/[/")]));
                assert_eq!(doc.text(), format!("{text}\n/[/"));
                matches_fresh(&doc);
            }
        }
    }

    #[test]
    fn checkpoints_track_comments_and_offsets() {
        let mut doc = Document::new(
            Lang::JS,
            format!(
                "{}\nconst x = /(/;\n{}*/\n",
                "\n".repeat(63),
                "\n".repeat(70)
            ),
        );
        assert_eq!(doc.errors.len(), 1);
        for e in [
            edit(2, 0, 0, "/*"),
            edit(4, 0, 0, "🌱"),
            edit(2, 0, 2, ""),
            edit(64, 11, 12, "ok"),
            edit(64, 11, 13, "["),
            edit(5, 0, 0, "\n"),
        ] {
            assert!(doc.change(&[e]));
            matches_fresh(&doc);
        }
    }
    #[test]
    fn cap_does_not_hide_newly_visible_diagnostics() {
        let mut doc = Document::new(Lang::Regex, "(\n".repeat(120));
        assert!(doc.change(&[edit(0, 0, 1, "")]));
        assert_eq!(doc.errors.len(), MAX_ERRORS);
        assert_eq!(doc.errors.last().unwrap().line, 100);
        matches_fresh(&doc);
    }

    #[test]
    fn shifted_boundaries_and_crlf() {
        let mut doc = Document::new(Lang::JS, "const r=/(/;\r\n".repeat(260));
        for i in 0..100 {
            let line = 61 + i % 20;
            assert!(doc.change(&[edit(line, 0, 0, "//\r\n")]));
            matches_fresh(&doc);
            assert!(doc.change(&[json!({"range":{"start":{"line":line,"character":0},"end":{"line":line+1,"character":0}},"text":""})]));
            matches_fresh(&doc);
        }
        let mut doc = Document::new(Lang::Regex, format!("{}\rx\n(", "a\r".repeat(63)));
        assert!(doc.change(&[edit(64, 0, 1, "")]));
        assert_eq!(doc.errors[0].line, 64);
        matches_fresh(&doc);
    }

    #[test]
    fn following_line_can_change_meaning_of_a_literal() {
        for (lang, example) in [
            (Lang::Python, "re.compile(r'('  # open\n r')')"),
            (Lang::Python, "re.compile(r'foo # (',\r\n  flags=re.X)"),
            (Lang::Java, "Pattern.compile(\"(\",\n Pattern.LITERAL)"),
            (Lang::JS, "new RegExp(\"(\"\n +suffix)"),
            (Lang::JS, "new RegExp(\"(\"\n .repeat(2))"),
            (Lang::Php, "preg_match('/a('\n . 'b)/', $s)"),
            (Lang::Php, "preg_match('/a(/i' // open\n . $flags, $s)"),
            (Lang::Cpp, "std::regex re(\"(a\"\r\n  \"b)\");"),
            (Lang::Cpp, "std::regex re(R\"x((a)x\"\n  R\"(b))\");"),
            (Lang::Cpp, "std::wregex re(L\"(a\"\n  L\"b)\");"),
            (Lang::Cpp, "std::regex re(\"(\",\n std::regex::basic);"),
            (Lang::Lua, "s:match(\"(a\"\n .. \"b)\")"),
            (Lang::Lua, "s:match([=[(a]=] -- open\n .. \"b)\")"),
            (Lang::Lua, "s:find(\"(\",\n 1, true)"),
            (Lang::Swift, "try Regex(\"(a\"\n + \"b)\")"),
            (Lang::Swift, "try Regex(#\"(a\"#\n + \"b)\")"),
            (Lang::Kotlin, "Regex(\"\"\"(a\"\"\"\n + \"b)\")"),
            (Lang::Ruby, "Regexp.new(\"(a\"\n .strip)"),
        ] {
            let mut doc = Document::new(lang, format!("{}{example}", "\n".repeat(63)));
            assert!(doc.errors.is_empty(), "{example}");
            assert!(doc.change(&[edit(64, 0, 200, ")")]));
            assert_eq!(doc.errors.len(), 1, "{example}");
            matches_fresh(&doc);
        }
    }

    #[test]
    fn python_regex_comments_and_blank_lines_revalidate_prior_block() {
        for newline in ["\n", "\r\n", "\r"] {
            let example =
                ["re.compile(r'('", " # comment", "", " # second", " r')')"].join(newline);
            let mut doc = Document::new(Lang::Python, format!("{}{}", newline.repeat(63), example));
            assert!(doc.errors.is_empty(), "concatenated literal {newline:?}");
            assert!(doc.change(&[edit(67, 0, 200, ")")]));
            assert_eq!(doc.errors.len(), 1, "complete invalid literal {newline:?}");
            assert_eq!(doc.errors[0].line, 63);
            matches_fresh(&doc);
            assert!(doc.change(&[edit(67, 0, 200, " r')')")]));
            assert!(doc.errors.is_empty());
            matches_fresh(&doc);
        }
        // Never classify an ambiguous argument when the bounded proof
        // cannot reach the first significant line.
        let example = format!("re.compile(r'('\n{} r')')", " # comment\n".repeat(8));
        assert!(Document::new(Lang::Python, example).errors.is_empty());
        let example = format!("re.compile(r'('\n # {}\n r')')", "x".repeat(4096));
        assert!(Document::new(Lang::Python, example).errors.is_empty());
    }

    #[test]
    fn following_line_keeps_errors_in_complete_literals() {
        for (lang, example) in [
            (Lang::Cpp, "std::regex re(\"(a\" /* open\n group */);"),
            (Lang::Java, "Pattern.compile(\"(a\" /* open\n group */);"),
            (Lang::JS, "new RegExp(\"(a\" /* open\n group"),
            (Lang::Php, "preg_match('/(a/' /* open\n group */, $s);"),
            (Lang::Php, "preg_match('/(a/' // open\n , $s);"),
            (
                Lang::Lua,
                "print(s:match(\"(\" --[[pattern]]))\nlocal y = 1",
            ),
            (Lang::Lua, "s:gsub(\"(a\" --[[p]], \"x\")\nprint(1)"),
            (Lang::Lua, "s:match(\"(a\" --[[ open\n group ]])"),
            (Lang::Lua, "s:gsub(\"(a\",\n {b=1}, true)"),
            (Lang::Ruby, "x = %r\"(a\"\ny = 1"),
            (Lang::Ruby, "x = %r'(a'\nputs 1"),
            (Lang::Ruby, "Regexp.new('(a'\n)"),
        ] {
            let doc = Document::new(lang, example.into());
            assert_eq!(doc.errors.len(), 1, "{example}");
        }
        for (lang, example) in [
            (
                Lang::Cpp,
                "std::regex re(\"(a\" /* open\n group */ \"b)\");",
            ),
            (Lang::Lua, "s:match(\"(a\"\n --[[c]] .. \"b)\")"),
            (Lang::Ruby, "Regexp.new('(a'\n .strip)"),
        ] {
            let doc = Document::new(lang, example.into());
            assert!(doc.errors.is_empty(), "{example}");
        }
    }
}

#[cfg(test)]
mod shared_text_tests {
    use super::*;

    #[test]
    fn shared_snapshot_is_immutable_after_edit_and_invalid_batch() {
        let mut d = Document::new(
            Lang::Rust,
            "fn f() { let a = true; }
"
            .into(),
        );
        let old = d.shared_text();
        assert!(Arc::ptr_eq(&old, &d.shared_text()));
        let e = json!({"range":{"start":{"line":0,"character":17},"end":{"line":0,"character":21}},"text":"false"});
        assert!(d.change_limited(&[e], MAX_BYTES));
        assert_eq!(
            old.as_str(),
            "fn f() { let a = true; }
"
        );
        assert!(!Arc::ptr_eq(&old, &d.shared_text()));
        let current = d.shared_text();
        let invalid = json!({"range":{"start":{"line":1,"character":0},"end":{"line":0,"character":0}},"text":"bad"});
        assert!(!d.change_limited(&[json!({"text":"new"}), invalid], MAX_BYTES));
        assert!(Arc::ptr_eq(&current, &d.shared_text()));
        assert!(d.matches_text(&current));
        assert!(!d.matches_text(&old));
    }

    #[test]
    fn full_replacement_does_not_mutate_shared_text() {
        let mut d = Document::new(Lang::Rust, "old".into());
        let old = d.shared_text();
        assert!(d.change_limited(&[json!({"text":"new"})], MAX_BYTES));
        assert_eq!(old.as_str(), "old");
        assert_eq!(d.text(), "new");
        assert!(d.matches_text(&Arc::new("new".to_owned())));
    }
}
