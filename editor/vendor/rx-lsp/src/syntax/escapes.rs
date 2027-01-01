use super::*;

impl Parser<'_> {
    pub(super) fn escape(&mut self, i: usize) -> Result<bool> {
        let e = self.next().ok_or((i, "エスケープの後に文字が必要です"))?;
        match e {
            'b' | 'B' if matches!(self.lang, JS | Python | Cpp) => return Ok(false),
            'A' | 'Z' | 'z' if self.lang == Python => return Ok(false),
            '0'..='9' => self.numeric(i, e)?,
            'k' if matches!(self.lang, JS | Java) && self.rest().starts_with('<') => {
                let Some((name, _)) = self.rest()[1..].split_once('>') else {
                    if self.lang == JS && !self.unicode {
                        return Ok(true);
                    }
                    return Err((i, "名前付き参照を > で閉じてください"));
                };
                self.refs.push((i, name));
                self.at += name.len() + 2;
            }
            // Java's extended grapheme cluster boundary.
            'b' if self.lang == Java && self.eat("{g}") => {}
            // PCRE references, e.g. \g{-1} and \k{name}. The braces are not a count.
            'g' | 'k' if self.lang == Php && self.rest().starts_with('{') => {
                let name = &self.rest()[1..];
                let n = name.find(['{', '}', '(', ')', '\\']).unwrap_or(name.len());
                if name[n..].starts_with('}') {
                    self.at += n + 2
                }
            }
            _ => {
                self.value(i, e, false)?;
            }
        }
        Ok(true)
    }

    fn numeric(&mut self, i: usize, first: char) -> Result {
        let digits = &self.s[self.at - 1..];
        let oct = digits
            .bytes()
            .take(3)
            .take_while(|b| matches!(b, b'0'..=b'7'))
            .count();
        let n = digits.bytes().take_while(u8::is_ascii_digit).count();
        match self.lang {
            Go if first != '0' && oct < 2 => {
                return Err((i, "Go の regexp は後方参照に対応していません"))
            }
            Python if first != '0' && oct != 3 => {
                let num = digits[..n.min(2)].parse::<usize>().unwrap();
                if num > self.captures {
                    return Err((i, "参照先のキャプチャがありません"));
                }
                self.at += n.min(2) - 1;
            }
            JS if self.unicode => {
                if first == '0' && n > 1 {
                    return Err((i, "Unicode モードでこの数値エスケープは使用できません"));
                }
                let num = digits[..n].parse().unwrap_or(usize::MAX);
                if num > self.highest_ref.0 {
                    self.highest_ref = (num, i)
                }
                self.at += n - 1;
            }
            _ => {}
        }
        Ok(())
    }

    pub(super) fn class_escape(&mut self, i: usize) -> Result<Option<u32>> {
        let e = self
            .next()
            .ok_or((i, "文字クラス内のエスケープが不完全です"))?;
        // Class octal escapes are character atoms, not backreferences. Consume
        // the whole language-specific escape before comparing range endpoints.
        if e.is_ascii_digit() && matches!(self.lang, Python | Java | Ruby) {
            if self.lang == Java {
                if e != '0' {
                    return Err((i, "文字クラス内ではこの数値参照を使用できません"));
                }
                // Java \0n, \0nn, \0mnn with m in 0..=3. The initial
                // zero is the introducer, unlike Python/Ruby's first digit.
                let first = self.rest().as_bytes().first().copied();
                let width = match first {
                    Some(b'0'..=b'3') => 3,
                    Some(b'4'..=b'7') => 2,
                    _ => return Err((i, "8進数のエスケープが不完全です")),
                };
                let digits = self
                    .rest()
                    .bytes()
                    .take(width)
                    .take_while(|b| matches!(b, b'0'..=b'7'))
                    .count();
                let value = u32::from_str_radix(&self.rest()[..digits], 8).unwrap();
                self.at += digits;
                return Ok(Some(value));
            }
            if matches!(e, '0'..='7') {
                let digits = self
                    .rest()
                    .bytes()
                    .take(2)
                    .take_while(|b| matches!(b, b'0'..=b'7'))
                    .count();
                let value = u32::from_str_radix(&self.s[self.at - 1..self.at + digits], 8).unwrap();
                self.at += digits;
                if value > 0o377 {
                    return Err((i, "8進数のエスケープが範囲外です"));
                }
                // Ruby non-ASCII octal bytes depend on the regexp encoding and
                // can be part of one multibyte atom. Do not invent scalar order.
                return Ok((self.lang != Ruby || value <= 0x7f).then_some(value));
            }
            if self.lang == Python {
                return Err((i, "文字クラス内ではこの数値参照を使用できません"));
            }
        }
        if e == '0'
            && matches!(self.lang, JS | Php | Go | CSharp)
            && !self.rest().starts_with(|c: char| c.is_ascii_digit())
        {
            return Ok(Some(0));
        }
        if e.is_ascii_digit() {
            if (self.lang == Python && matches!(e, '8' | '9'))
                || ((self.unicode || self.lang == Java) && e != '0')
            {
                return Err((i, "文字クラス内ではこの数値参照を使用できません"));
            }
            return Ok(None);
        }
        self.value(i, e, true)
    }

    /// Ruby's braced Unicode escape can contain a whitespace-separated list
    /// of scalar values. The caller has consumed `u{`; return first and last
    /// atoms so range ordering follows expansion rather than literal braces.
    pub(super) fn ruby_unicode_class(&mut self, i: usize) -> Result<(u32, u32, bool)> {
        let Some((raw, _)) = self.rest().split_once('}') else {
            return Err((i, "Unicode のエスケープを } で閉じてください"));
        };
        let mut first = None;
        let mut last = 0;
        let mut multiple = false;
        for digits in raw.split_ascii_whitespace() {
            if digits.len() > 6 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err((i, "無効な Unicode エスケープです"));
            }
            let value = u32::from_str_radix(digits, 16)
                .map_err(|_| (i, "無効な Unicode エスケープです"))?;
            if char::from_u32(value).is_none() {
                return Err((i, "Unicode の範囲外です"));
            }
            if first.is_some() {
                multiple = true;
            } else {
                first = Some(value);
            }
            last = value;
        }
        let first = first.ok_or((i, "Unicode エスケープが空です"))?;
        self.at += raw.len() + 1;
        Ok((first, last, multiple))
    }

    // A class escape such as \d denotes a set and has no scalar value.
    fn value(&mut self, i: usize, e: char, class: bool) -> Result<Option<u32>> {
        let invalid = "この言語では使えないエスケープです";
        let code = match e {
            'Q' if matches!(self.lang, Java | Go | Php | Swift) => {
                if let Some((quoted, _)) = self.rest().split_once("\\E") {
                    self.at += quoted.len() + 2;
                    if class && quoted.chars().count() == 1 {
                        return Ok(quoted.chars().next().map(u32::from));
                    }
                } else {
                    self.at = self.s.len()
                }
                return Ok(None);
            }
            'p' | 'P'
                if matches!(self.lang, Java | Go | Php | Ruby | Swift | CSharp) || self.unicode =>
            {
                if self.eat("{") {
                    let Some((name, _)) = self.rest().split_once('}') else {
                        return Err((i, "Unicode プロパティを } で閉じてください"));
                    };
                    if self.lang == Java && name == "Letter" {
                        return Err((
                            i,
                            "Java では \\p{L} または \\p{IsLetter} を使用してください",
                        ));
                    }
                    if name.is_empty() {
                        return Err((i, "Unicode プロパティが空です"));
                    }
                    self.at += name.len() + 1;
                } else if self.unicode || self.lang == CSharp || self.next().is_none() {
                    return Err((i, "Unicode プロパティが必要です"));
                }
                return Ok(None);
            }
            'N' if matches!(self.lang, Python | Java) => {
                if !self.eat("{") {
                    return Err((i, "Unicode 文字名が必要です"));
                }
                let Some((name, _)) = self.rest().split_once('}') else {
                    return Err((i, "Unicode 文字名を } で閉じてください"));
                };
                if name.is_empty() {
                    return Err((i, "Unicode 文字名が空です"));
                }
                self.at += name.len() + 1;
                return Ok(None);
            }
            'q' if class && self.sets && self.eat("{") => {
                while let Some(c) = self.next() {
                    if c == '}' {
                        return Ok(None);
                    }
                    if c == '\\' {
                        self.next();
                    }
                }
                return Err((i, "文字列集合を } で閉じてください"));
            }
            'x' if matches!(self.lang, Php | Ruby | Swift | CSharp)
                && self.rest().starts_with('{') =>
            {
                return self.hex(i, 2, true)
            }
            'o' if self.lang == Php && self.rest().starts_with('{') => {
                let Some((digits, _)) = self.rest()[1..].split_once('}') else {
                    return Err((i, "8進数のエスケープを } で閉じてください"));
                };
                self.at += digits.len() + 2;
                return Ok(u32::from_str_radix(digits, 8).ok());
            }
            'x' if matches!(self.lang, Python | Go | JS | Java) => {
                return self.hex(i, 2, matches!(self.lang, Java | Go))
            }
            'u' if matches!(self.lang, Ruby | CSharp | Swift | Cpp)
                && self
                    .rest()
                    .get(..4)
                    .is_some_and(|d| d.bytes().all(|c| c.is_ascii_hexdigit())) =>
            {
                return self.hex(i, 4, false)
            }
            'x' if matches!(self.lang, Php | CSharp | Swift | Ruby | Cpp)
                && self
                    .rest()
                    .get(..2)
                    .is_some_and(|d| d.bytes().all(|c| c.is_ascii_hexdigit())) =>
            {
                return self.hex(i, 2, false)
            }
            'u' if matches!(self.lang, Python | JS | Java) => return self.hex(i, 4, self.unicode),
            'U' if self.lang == Python => return self.hex(i, 8, false),
            'c' if self.lang == Cpp && class => {
                // The narrow std::regex control escape is implementation dependent.
                self.next();
                return Ok(None);
            }
            'c' if matches!(self.lang, JS | CSharp | Ruby)
                && self.rest().starts_with(|c: char| c.is_ascii_alphabetic()) =>
            {
                let code = self.next().unwrap().to_ascii_uppercase();
                return Ok(Some(u32::from(code) % 32));
            }
            // PCRE2 accepts any printable ASCII character here.
            'c' if self.lang == Php && self.rest().starts_with(|c| matches!(c, ' '..='~')) => {
                let code = self.next().unwrap().to_ascii_uppercase();
                return Ok(Some(u32::from(code) ^ 0x40));
            }
            // .NET also maps the punctuation between Z and a, e.g. \c[ for ESC.
            'c' if self.lang == CSharp
                && self.rest().starts_with(['@', '[', '\\', ']', '^', '_']) =>
            {
                return Ok(self.next().map(|code| code as u32 % 32));
            }
            // java.util.regex uses XOR 64 on the actual character, not
            // the uppercase/modulo-32 convention of other engines.
            'c' if self.lang == Java => {
                let code = self.next().ok_or((i, invalid))?;
                return Ok(code.is_ascii().then_some(u32::from(code) ^ 0x40));
            }
            'c' if self.unicode => {
                let code = self.next().ok_or((i, invalid))?;
                if self.unicode && !code.is_ascii_alphabetic() {
                    return Err((i, invalid));
                }
                return Ok(Some(code as u32 % 32));
            }
            'a' if class && matches!(self.lang, Python | Java | Ruby | Go | CSharp | Php) => '\x07',
            'e' if class && matches!(self.lang, Java | Ruby) => '\x1b',
            'n' => '\n',
            'r' => '\r',
            'f' => '\x0c',
            't' => '\t',
            'v' if self.lang != Java => '\x0b',
            'b' if class && self.lang != Go && self.lang != Java => '\x08',
            'd' | 'D' | 's' | 'S' | 'w' | 'W' => return Ok(None),
            _ => {
                let recognized = match self.lang {
                    Python => !e.is_ascii_alphabetic() || e == 'a',
                    Go => {
                        !e.is_alphanumeric()
                            || "aAtz".contains(e)
                            || (!class && matches!(e, 'b' | 'B'))
                    }
                    Java => {
                        !e.is_ascii_alphabetic()
                            || "aAGZzRehHvVX".contains(e)
                            || (!class && "bB".contains(e))
                    }
                    JS if self.unicode => {
                        r"^$\.*+?()[]{}|/".contains(e)
                            || (class && (e == '-' || (self.sets && "!#%&,:;<=>@~".contains(e))))
                    }
                    _ => true,
                };
                if !recognized {
                    return Err((i, invalid));
                }
                e
            }
        };
        Ok(Some(code as u32))
    }

    fn hex(&mut self, i: usize, width: usize, braces: bool) -> Result<Option<u32>> {
        let braced = braces && self.eat("{");
        let n = if braced {
            self.rest()
                .bytes()
                .take_while(u8::is_ascii_hexdigit)
                .count()
        } else {
            width
        };
        let digits = self
            .rest()
            .get(..n)
            .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_hexdigit()));
        let Some(digits) = digits else {
            if self.lang == JS && !self.unicode {
                return Ok(None);
            }
            return Err((i, "16進数のエスケープが不完全です"));
        };
        self.at += n;
        if braced && !self.eat("}") {
            return Err((i, "16進数のエスケープを } で閉じてください"));
        }
        let value = u32::from_str_radix(digits, 16).unwrap_or(u32::MAX);
        if value > 0x10ffff {
            return Err((i, "Unicode の範囲外です"));
        }
        // JS in Unicode mode combines two escaped UTF-16 code units.
        if self.unicode && !braced && (0xd800..=0xdbff).contains(&value) {
            if let Some(low) = self
                .rest()
                .strip_prefix("\\u")
                .and_then(|s| s.get(..4))
                .and_then(|s| u32::from_str_radix(s, 16).ok())
                .filter(|c| (0xdc00..=0xdfff).contains(c))
            {
                self.at += 6;
                return Ok(Some(0x10000 + (value - 0xd800) * 1024 + low - 0xdc00));
            }
        }
        Ok(Some(value))
    }
}
