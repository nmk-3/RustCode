use super::*;

impl Parser<'_> {
    pub(super) fn class(&mut self, open: usize) -> Result {
        if self.sets {
            return self.unicode_set(open);
        }
        let nested = matches!(self.lang, Java | Ruby);
        let mut depth = 1;
        self.eat("^");
        let mut first = true;
        let mut previous: Option<u32> = None;
        let mut dash = None;
        while self.at < self.s.len() {
            let i = self.at;
            let c = self.next().unwrap();
            if self.verbose && self.lang == Java {
                if c == '#' {
                    self.comment();
                    continue;
                }
                if c.is_ascii_whitespace() {
                    continue;
                }
            }
            if c == ']' && (!first || matches!(self.lang, JS | Cpp)) {
                depth -= 1;
                if depth == 0 {
                    return Ok(());
                }
                first = false;
                previous = None;
                dash = None;
                continue;
            }
            first = false;
            if c == '['
                && matches!(self.lang, Go | C | Cpp | Bash | Ruby | Php | Regex)
                && self.eat(":")
            {
                let name = self.rest().strip_prefix('^').unwrap_or(self.rest());
                let n = name.bytes().take_while(u8::is_ascii_alphabetic).count();
                if n > 0 && name[n..].starts_with(":]") {
                    self.at = self.s.len() - name.len() + n + 2;
                    previous = None;
                    dash = None;
                    continue;
                }
                self.at -= 1;
            }
            if c == '[' && (nested || (self.lang == CSharp && dash.is_some())) {
                depth += 1;
                self.eat("^");
                first = true;
                previous = None;
                dash = None;
                continue;
            }
            if c == '-'
                && self.lang == JS
                && !self.unicode
                && previous.is_none()
                && !self.rest().starts_with(']')
                && self.s[..i].ends_with(['d', 'D', 'w', 'W', 's', 'S'])
                && self.s[..i].chars().rev().nth(1) == Some('\\')
            {
                // In legacy JS, a dash after a set escape is a literal.
                continue;
            }
            if c == '-' && dash.is_none() && previous.is_some() {
                dash = Some(i);
                continue;
            }
            // POSIX does not assign portable character values to escapes
            // inside bracket expressions. Avoid ordering guesses for them.
            let mut suffix = None;
            let value = if c == '\\' && self.lang == Ruby && self.eat("u{") {
                let (first, last, multiple) = self.ruby_unicode_class(i)?;
                // A list expands into successive literals. For a pending range
                // the first closes it; subsequent literals remain available.
                if dash.is_some() {
                    if multiple {
                        suffix = Some(last);
                    }
                    Some(first)
                } else {
                    Some(last)
                }
            } else if c == '\\' && self.lang == Java && self.eat("Q") {
                // Java quotes a sequence of individual literal atoms, not
                // a character set. Only the first and last affect a range.
                let Some((quoted, _)) = self.rest().split_once("\\E") else {
                    return Err((open, "文字クラスを ] で閉じてください"));
                };
                self.at += quoted.len() + 2;
                let mut chars = quoted.chars();
                let Some(first) = chars.next() else {
                    continue;
                };
                let last = chars.next_back();
                if dash.is_some() {
                    suffix = last.map(u32::from);
                    Some(u32::from(first))
                } else {
                    Some(u32::from(last.unwrap_or(first)))
                }
            } else if c == '\\' && matches!(self.lang, C | Bash) {
                if !self.rest().starts_with(']') {
                    self.next();
                }
                None
            } else if c == '\\' {
                self.class_escape(i)?
            } else {
                Some(c as u32)
            };
            if value.is_none()
                && (self.lang == Python || self.unicode)
                && self.rest().starts_with('-')
                && !self.rest().starts_with("-]")
                && self.s[i..self.at].starts_with('\\')
                && self.s[i + 1..].starts_with(['s', 'S', 'w', 'W', 'd', 'D', 'p', 'P'])
            {
                return Err((self.at, "文字範囲の端には単一の文字が必要です"));
            }
            if let Some(pos) = dash.take() {
                if let (Some(a), Some(b)) = (previous, value) {
                    if a > b && !(matches!(self.lang, C | Cpp | Bash) && (a > 127 || b > 127)) {
                        return Err((pos, "文字範囲の開始文字が終了文字を超えています"));
                    }
                } else if (matches!(self.lang, Python | Java) || self.unicode)
                    // Named Unicode characters are single atoms; this parser
                    // cannot resolve their value without a Unicode name table.
                    && !(matches!(self.lang, Python | Java)
                        && self.s[i..self.at].starts_with("\\N{"))
                    && !(self.lang == Java && self.s[i..self.at].starts_with("\\c"))
                {
                    return Err((pos, "文字範囲の端には単一の文字が必要です"));
                }
                previous = suffix;
            } else {
                previous = value
            }
        }
        Err((open, "文字クラスを ] で閉じてください"))
    }
}
