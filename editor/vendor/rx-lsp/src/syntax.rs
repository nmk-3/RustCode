//! Lightweight structural checks for patterns that do not use Rust syntax.
//! No pattern is evaluated. Iterative parsing avoids recursion on nested groups.
mod bre;
mod class;
mod escapes;
mod groups;
mod lua;
mod sets;
use crate::scan::Flavor;

use crate::scan::Lang::{self, *};
use std::collections::HashSet;

type Result<T = ()> = std::result::Result<T, (usize, &'static str)>;

#[derive(Clone, Copy, PartialEq)]
enum Previous {
    Empty,
    Atom,
    Repeated,
}

struct Group {
    open: usize,
    verbose: bool,
    repeatable: bool,
}

struct Parser<'a> {
    lang: Lang,
    s: &'a str,
    at: usize,
    verbose: bool,
    unicode: bool,
    sets: bool,
    groups: Vec<Group>,
    prev: Previous,
    duplicate_names: bool,
    names: HashSet<&'a str>,
    refs: Vec<(usize, &'a str)>,
    captures: usize,
    highest_ref: (usize, usize),
}

pub fn validate(lang: Lang, s: &str, flags: &str, verbose: bool, flavor: Flavor) -> Result {
    if lang == Lua {
        return lua::validate(s);
    }
    let lang = if matches!(flavor, Flavor::PosixEre | Flavor::PosixBre) {
        C
    } else {
        lang
    };
    let sets = lang == Html || (lang == JS && flags.contains('v'));
    let lang = match lang {
        Html | Css | Json => JS,
        Kotlin => Java,
        _ => lang,
    };
    let mut parser = Parser {
        lang,
        s,
        at: 0,
        verbose,
        sets,
        unicode: sets || (lang == JS && flags.contains('u')),
        groups: vec![],
        prev: Previous::Empty,
        duplicate_names: (lang == Php
            && (flags.contains('J') || s.contains("(?J") || s.contains("(?|")))
            || (lang == JS && s.contains('|')),
        names: HashSet::new(),
        refs: vec![],
        captures: 0,
        highest_ref: (0, 0),
    };
    if flavor == Flavor::PosixBre {
        parser.bre()
    } else {
        parser.parse()
    }
}

impl<'a> Parser<'a> {
    fn rest(&self) -> &'a str {
        &self.s[self.at..]
    }
    fn eat(&mut self, prefix: &str) -> bool {
        if self.rest().starts_with(prefix) {
            self.at += prefix.len();
            true
        } else {
            false
        }
    }
    fn next(&mut self) -> Option<char> {
        let c = self.rest().chars().next()?;
        self.at += c.len_utf8();
        Some(c)
    }
    fn comment(&mut self) {
        self.at += self.rest().find(['\r', '\n']).unwrap_or(self.rest().len())
    }
    fn atom(&mut self, yes: bool) {
        self.prev = if yes { Previous::Atom } else { Previous::Empty }
    }
    fn parse(&mut self) -> Result {
        while self.at < self.s.len() {
            let i = self.at;
            let c = self.next().unwrap();
            match c {
                '#' if self.verbose => self.comment(),
                c if self.verbose && c.is_ascii_whitespace() => {}
                '\\' => {
                    let repeatable = self.escape(i)?;
                    self.atom(repeatable);
                }
                '[' => {
                    self.class(i)?;
                    self.atom(true)
                }
                '(' => self.open(i)?,
                ')' => {
                    let Some(group) = self.groups.pop() else {
                        return Err((i, "対応する開き括弧がありません"));
                    };
                    self.verbose = group.verbose;
                    self.atom(group.repeatable)
                }
                '|' => self.atom(false),
                '^' | '$' => self.atom(!matches!(self.lang, JS | Python | Cpp)),
                '*' | '+' | '?' => self.repeat(i, false)?,
                '{' => {
                    if self.count(i)? {
                        self.repeat(i, true)?
                    } else if self.unicode || self.lang == Java {
                        return Err((i, "無効な繰り返し回数です"));
                    } else {
                        self.atom(true)
                    }
                }
                ']' | '}' if self.unicode => return Err((i, "この文字はエスケープが必要です")),
                _ => self.atom(true),
            }
        }
        if let Some(group) = self.groups.last() {
            return Err((group.open, "グループを ) で閉じてください"));
        }
        if (self.unicode || self.lang == Python) && self.highest_ref.0 > self.captures {
            return Err((self.highest_ref.1, "参照先のキャプチャがありません"));
        }
        // JS allows escaped identifiers. Avoid comparing source spellings
        // when an identifier would need Unicode normalization.
        if self.lang == JS
            && (self.names.iter().any(|s| s.contains("\\u"))
                || self.refs.iter().any(|(_, s)| s.contains("\\u")))
        {
            return Ok(());
        }
        for &(i, key) in &self.refs {
            if !(self.names.contains(key)
                || self.lang == JS && !self.unicode && self.names.is_empty())
            {
                return Err((i, "参照先の名前付きグループがありません"));
            }
        }
        Ok(())
    }

    fn repeat(&mut self, i: usize, braced: bool) -> Result {
        if self.lang == Java && braced {
            // Java accepts a braced quantifier after another one.
        } else if self.prev == Previous::Empty {
            return Err((i, "量指定子の前に式が必要です"));
        } else if self.prev == Previous::Repeated
            && !matches!(self.lang, C | Cpp | Bash | Ruby | Regex)
        {
            return Err((i, "量指定子を重ねて指定できません"));
        }
        if !self.eat("?") && matches!(self.lang, Java | Python | Php | Ruby | Swift | Regex) {
            self.eat("+");
        }
        self.prev = Previous::Repeated;
        Ok(())
    }

    fn count(&mut self, i: usize) -> Result<bool> {
        let body = self.rest();
        let a = body.bytes().take_while(u8::is_ascii_digit).count();
        let comma = body[a..].starts_with(',');
        if a == 0 && !(comma && matches!(self.lang, Python | Ruby | Php | Regex)) {
            return Ok(false);
        }
        let middle = a + usize::from(comma);
        let n = body[middle..]
            .bytes()
            .take_while(u8::is_ascii_digit)
            .count();
        if !body[middle + n..].starts_with('}') {
            return Ok(false);
        }
        if self.lang == Go
            && ((a > 1 && body.starts_with('0')) || (n > 1 && body[middle..].starts_with('0')))
        {
            return Ok(false);
        }
        let min = if a == 0 {
            0
        } else {
            body[..a].parse().unwrap_or(u64::MAX)
        };
        let max = if n == 0 {
            None
        } else {
            Some(body[middle..middle + n].parse().unwrap_or(u64::MAX))
        };
        if max.is_some_and(|m| m < min) && self.lang != Ruby {
            return Err((i, "繰り返し回数の下限が上限を超えています"));
        }
        let limit = match self.lang {
            Go => 1000,
            Java => i32::MAX as u64,
            Python => u32::MAX as u64 - 1,
            _ => u64::MAX,
        };
        if min > limit || max.is_some_and(|m| m > limit) {
            return Err((i, "繰り返し回数がこの言語の上限を超えています"));
        }
        self.at += middle + n + 1;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn syntax_depends_on_dialect() {
        for (lang, valid, invalid) in [
            (Python, r"(?P<id>\d+)(?P=id)", r"(?P<id>\d+)(?P=missing)"),
            (Python, "(?(1)b|c)(a)", "(?(1)b|c)"),
            (Python, "(?x)foo # (", r"[\d-A]"),
            (JS, "(?<x>ab)|(?<x>c)", "(?<x>ab)(?<x>c)"),
            (JS, "a+?", "a++"),
            (Java, r"\Q([a-z]\E", "(?P=missing)"),
            (Java, "[a-z&&[^bc](]", "[a-z9-0]"),
            (Java, "a++", "a**"),
            (Go, "[[:digit:](]aああああああああああ", "(?<=a)"),
            (Go, r"\123", r"(abc)\1"),
            (Go, "a{1000}", "a{1001}"),
            (Cpp, "(?=a)", "(?<=a)"),
            (CSharp, "(?<x>a)(?<x>b)", "a++"),
            (Php, r"(*UTF)(*UCP)[\x{3040}-\x{309F}]", "(?P<1>abc)"),
            (Php, "foo(*SKIP)(*FAIL)|bar", "(?P=missing)"),
            (Kotlin, r"(?<name>.*)\k<name>", r"(?<name>.*)\k<no>"),
            (Ruby, "(?<id>abc)", "(?P<id>abc)"),
        ] {
            assert_eq!(
                validate(lang, valid, "", false, Flavor::Default),
                Ok(()),
                "{lang:?} {valid}"
            );
            assert!(
                validate(lang, invalid, "", false, Flavor::Default).is_err(),
                "{lang:?} {invalid}"
            );
        }
    }

    #[test]
    fn extensions_that_resemble_quantifiers() {
        for (lang, s) in [
            (Php, r"a(?+1)(b)"),
            (Php, r"(a)(?-1)*(?1)+(?R)?"),
            (Php, r"(a)\g{1}*\g{-1}{2}(?<n>b)\k{n}+"),
            (Php, r"[\o{101}-\o{102}]\o{101}*"),
            (Php, r"\c[\[(\d+)m[\c[-a]"),
            (Php, r"\c\(a)"),
            (Regex, "(?+1)(b)"),
            (Java, r"\b{g}+a\b{g}"),
            (Java, "(?)a"),
            (CSharp, r"\c[a\c\\c]*[\c[-a]"),
        ] {
            assert_eq!(
                validate(lang, s, "", false, Flavor::Default),
                Ok(()),
                "{lang:?} {s}"
            );
        }
        for (lang, s) in [
            (Php, "(?+)"),
            (Php, r"(a)\g{1}**"),
            (Php, r"\o{101"),
            (Php, "(?+1"),
            (Php, "(?R"),
            (Php, r"\g{(}"),
            (Php, r"\cあ("),
            (Java, r"\b{x}"),
            (JS, "(?)"),
            (CSharp, r"[\c]-\c[]"),
        ] {
            assert!(
                validate(lang, s, "", false, Flavor::Default).is_err(),
                "{lang:?} {s}"
            );
        }
    }

    #[test]
    fn control_and_named_range_endpoints_follow_the_dialect() {
        for (lang, valid, invalid) in [
            (Java, r"[\cB-\ca]", r"[\ca-\cB]"),
            (Kotlin, r"[\cB-\ca]", r"[\ca-\cB]"),
            (Go, r"[\a-\n]", r"[\n-\a]"),
            (CSharp, r"[\a-\n]", r"[\n-\a]"),
            (Php, r"[\a-\n]", r"[\n-\a]"),
            (Python, r"[a-\N{LATIN SMALL LETTER Z}]", r"[a-\d]"),
            (Java, r"[a-\N{LATIN SMALL LETTER Z}]", r"[a-\d]"),
            (Java, r"[a-\Qcz\E]", r"[z-\Qab\E]"),
            (Java, r"[\Qab\E-c]", r"[\Qaz\E-c]"),
            (JS, r"[\ca-\cB]", r"[\cB-\ca]"),
        ] {
            assert_eq!(
                validate(lang, valid, "", false, Flavor::Default),
                Ok(()),
                "{lang:?} {valid}"
            );
            assert!(
                validate(lang, invalid, "", false, Flavor::Default).is_err(),
                "{lang:?} {invalid}"
            );
        }
        for lang in [Python, Java] {
            assert!(validate(lang, r"[a-\N{}]", "", false, Flavor::Default).is_err());
            assert!(validate(lang, r"[z-a]", "", false, Flavor::Default).is_err());
        }
    }

    #[test]
    fn sets_in_html_and_javascript() {
        for (lang, flags) in [(Html, ""), (JS, "v")] {
            for s in [
                r"[[a-z]--[aeiou]]",
                r"[\p{L}&&\p{Script=Greek}]",
                r"[a-z\-]",
                r"[\0-\x7f]",
                r"[\uD800-\uDFFF]",
                r"[\uD83D\uDE00-\uD83D\uDE4F]",
                r"(?<\u0061>.)\k<a>",
                r"(?<a>.)\k<\u0061>",
            ] {
                assert_eq!(
                    validate(lang, s, flags, false, Flavor::Default),
                    Ok(()),
                    "{s}"
                );
            }
            for s in [
                "[a-z-]",
                "[a&&b--c]",
                "[a()]",
                "[a&&]",
                "[a-z&&b]",
                r"[\d-a]",
                "[a!!b]",
            ] {
                assert!(
                    validate(lang, s, flags, false, Flavor::Default).is_err(),
                    "{s}"
                );
            }
        }
    }

    #[test]
    fn posix_basic_and_extended() {
        for s in ["(", r"\(a\)\1", "a{5,1}"] {
            assert_eq!(validate(C, s, "", false, Flavor::PosixBre), Ok(()));
        }
        for s in [r"\(", r"\(a\)\2", r"a\{5,1\}", "[x"] {
            assert!(validate(C, s, "", false, Flavor::PosixBre).is_err(), "{s}");
        }
        assert!(validate(C, "(", "", false, Flavor::PosixEre).is_err());
        assert!(validate(C, r"\(", "", false, Flavor::PosixEre).is_ok());
    }
}
