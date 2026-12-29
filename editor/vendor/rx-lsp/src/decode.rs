use crate::scan::Lang;
use Lang::*;

/// Map each output byte to the source start of its character or escape.
pub(crate) fn decode(lang: Lang, s: &str) -> (String, Vec<usize>) {
    if lang == Html {
        return html(s);
    }
    if lang == Java && s.contains(r"\u") {
        // Java translates Unicode before ordinary string escapes.
        let (literal, source) = pass(s, |tail| unicode16(tail, true), true);
        let (text, mut map) = pass(&literal, |tail| escape(lang, tail), false);
        for i in &mut map {
            *i = source[*i];
        }
        return (text, map);
    }
    pass(s, |tail| escape(lang, tail), false)
}

pub(crate) fn single_quoted(s: &str) -> (String, Vec<usize>) {
    pass(
        s,
        |tail| match tail.chars().next()? {
            c @ ('\\' | '\'') => Some((c, 1)),
            _ => None,
        },
        false,
    )
}

// Only a small set of named HTML references can introduce regex operators.
fn html(s: &str) -> (String, Vec<usize>) {
    fn entity(s: &str) -> Option<(char, usize)> {
        let n = s.bytes().take(32).position(|b| b == b';')?;
        let name = &s[..n];
        let c = match name {
            "amp" | "AMP" => '&',
            "lt" | "LT" => '<',
            "gt" | "GT" => '>',
            "quot" | "QUOT" => '"',
            "apos" => '\'',
            "lpar" => '(',
            "rpar" => ')',
            "lbrack" | "lsqb" => '[',
            "rbrack" | "rsqb" => ']',
            "lbrace" | "lcub" => '{',
            "rbrace" | "rcub" => '}',
            "bsol" => '\\',
            "sol" => '/',
            "ast" | "midast" => '*',
            "plus" => '+',
            "quest" => '?',
            "vert" | "verbar" | "VerticalLine" => '|',
            "dollar" => '$',
            "period" => '.',
            "num" => '#',
            "colon" => ':',
            "comma" => ',',
            "Hat" => '^',
            "equals" => '=',
            "excl" => '!',
            "NewLine" => '\n',
            "Tab" => '\t',
            _ if name.starts_with("#x") || name.starts_with("#X") => {
                char::from_u32(u32::from_str_radix(&name[2..], 16).ok()?)?
            }
            _ => char::from_u32(name.strip_prefix('#')?.parse().ok()?)?,
        };
        Some((c, n + 2))
    }
    let mut out = String::with_capacity(s.len());
    let mut map = Vec::with_capacity(s.len() + 1);
    let mut i = 0;
    while i < s.len() {
        let c = s[i..].chars().next().unwrap();
        let (c, n) = s[i..]
            .strip_prefix('&')
            .and_then(entity)
            .unwrap_or((c, c.len_utf8()));
        out.push(c);
        map.resize(out.len(), i);
        i += n;
    }
    map.push(i);
    (out, map)
}

fn pass(
    s: &str,
    parse: impl Fn(&str) -> Option<(char, usize)>,
    java_unicode: bool,
) -> (String, Vec<usize>) {
    let mut text = String::with_capacity(s.len());
    let mut map = Vec::with_capacity(s.len() + 1);
    let mut i = 0;
    while i < s.len() {
        let rest = &s[i..];
        let mut c = rest.chars().next().unwrap();
        let mut width = c.len_utf8();
        if c == '\\' {
            if java_unicode && rest.starts_with(r"\\") {
                // The second backslash cannot start a Unicode escape.
                text.push('\\');
                map.push(i);
                i += 1;
            } else if let Some((value, n)) = parse(&rest[1..]) {
                c = value;
                width = n + 1;
            }
        }
        text.push(c);
        map.resize(text.len(), i);
        i += width;
    }
    map.push(s.len());
    (text, map)
}

fn hex(s: &str, width: usize) -> Option<u32> {
    let digits = s.get(..width)?;
    if !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(digits, 16).ok()
}

// Java allows multiple 'u' markers. Both JS and Java can encode a
// supplementary character as a pair of UTF-16 code units.
fn unicode16(s: &str, java: bool) -> Option<(char, usize)> {
    let unit = |t: &str| {
        let digits = t.strip_prefix('u')?;
        let digits = if java {
            digits.trim_start_matches('u')
        } else {
            digits
        };
        Some((hex(digits, 4)?, t.len() - digits.len() + 4))
    };
    let (high, n) = unit(s)?;
    if (0xd800..=0xdbff).contains(&high) {
        let (low, m) = unit(s[n..].strip_prefix('\\')?)?;
        if !(0xdc00..=0xdfff).contains(&low) {
            return None;
        }
        return Some((
            char::from_u32(0x10000 + (high - 0xd800) * 1024 + low - 0xdc00)?,
            n + 1 + m,
        ));
    }
    Some((char::from_u32(high)?, n))
}

// Return None to leave an unknown or incomplete escape verbatim.
fn escape(lang: Lang, s: &str) -> Option<(char, usize)> {
    let c = s.chars().next()?;
    let rest = &s[c.len_utf8()..];
    if lang == Css {
        let n = s.bytes().take(6).take_while(u8::is_ascii_hexdigit).count();
        if n > 0 {
            let newline = usize::from(s[n..].starts_with(|c: char| c.is_ascii_whitespace()));
            return Some((
                char::from_u32(hex(s, n)?).unwrap_or(char::REPLACEMENT_CHARACTER),
                n + newline,
            ));
        }
        return Some((c, c.len_utf8()));
    }
    if lang == Lua && c.is_ascii_digit() {
        let n = s.bytes().take(3).take_while(u8::is_ascii_digit).count();
        return Some((char::from(s[..n].parse::<u8>().ok()?), n));
    }
    if c == 'x' && matches!(lang, C | Cpp | CSharp | Ruby | Php) {
        let max = match lang {
            CSharp => 4,
            C | Cpp => s.len(),
            _ => 2,
        };
        let n = rest
            .bytes()
            .take(max)
            .take_while(u8::is_ascii_hexdigit)
            .count();
        return Some((char::from_u32(hex(rest, n)?)?, n + 1));
    }
    let value = match c {
        // PHP leaves \b, \a and \' alone in a double-quoted string.
        '\'' | 'b' if lang == Php => return None,
        '$' if lang == Php => c,
        'e' if matches!(lang, Php | Ruby) => '\x1b',
        '\\' | '"' | '\'' => c,
        'n' => '\n',
        'r' => '\r',
        't' => '\t',
        'a' if matches!(lang, Python | Go | C | Cpp | CSharp | Lua | Ruby) => '\x07',
        'b' if lang != Rust => '\x08',
        'f' if lang != Rust => '\x0c',
        'v' if matches!(lang, Python | JS | Go | Php) => '\x0b',
        's' if lang == Java => ' ',
        '0' if matches!(lang, Rust | Swift | CSharp) => '\0',
        '0'..='7' if matches!(lang, Python | Go | Java | JS | C | Cpp | Php | Ruby) => {
            let max = if matches!(lang, Java | JS) && c > '3' {
                2
            } else {
                3
            };
            let n = s
                .bytes()
                .take(max)
                .take_while(|b| matches!(b, b'0'..=b'7'))
                .count();
            let code = u32::from_str_radix(&s[..n], 8).ok()?;
            if lang == Go && (n != 3 || code > 255) {
                return None;
            }
            return Some((char::from_u32(code)?, n));
        }
        'u' if matches!(lang, Rust | JS | Swift | Php | Lua | Ruby) && rest.starts_with('{') => {
            let inner = &rest[1..];
            let n = inner
                .bytes()
                .take_while(|b| b.is_ascii_hexdigit() || (lang == Rust && *b == b'_'))
                .count();
            if !inner[n..].starts_with('}') || inner.starts_with('_') {
                return None;
            }
            let digits = inner[..n].replace('_', "");
            if lang == Rust && digits.len() > 6 {
                return None;
            }
            return Some((
                char::from_u32(u32::from_str_radix(&digits, 16).ok()?)?,
                n + 3,
            ));
        }
        'u' if matches!(lang, JS | Json | Kotlin) => return unicode16(s, false),
        'x' if matches!(lang, JS | Rust | Go | Python | Lua) => {
            let code = hex(rest, 2)?;
            if lang == Rust && code > 127 {
                return None;
            }
            return Some((char::from_u32(code)?, 3));
        }
        'u' | 'U' if matches!(lang, Python | Go | C | Cpp | CSharp | Ruby) => {
            let n = if c == 'u' { 4 } else { 8 };
            return Some((char::from_u32(hex(rest, n)?)?, n + 1));
        }
        '/' if lang == Json => '/',
        _ if matches!(lang, JS | Ruby) => c,
        _ => return None,
    };
    Some((value, c.len_utf8()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordinary_and_unknown_escapes() {
        assert_eq!(decode(Python, r#"\d\\\n\"\t\'"#).0, "\\d\\\n\"\t'");
        assert_eq!(decode(JS, r"\d\\\e").0, "d\\e");
        assert_eq!(decode(Java, r"\s\b").0, " \x08");
    }

    #[test]
    fn source_positions() {
        let (text, map) = decode(Rust, r"猫\u{1_f331}\\\x28");
        assert_eq!(text, "猫🌱\\(");
        assert_eq!(map, [0, 0, 0, 3, 3, 3, 3, 13, 15, 19]);
        assert_eq!(decode(JS, r"\uD83C\uDF31\u{28}").0, "🌱(");
        assert_eq!(
            decode(Java, r"\uu005cn\\u0028\u0029"),
            ("\n\\u0028)".into(), vec![0, 8, 10, 11, 12, 13, 14, 15, 21])
        );
    }

    #[test]
    fn numeric_escapes() {
        assert_eq!(decode(Python, r"\50\x29\u005b\U0000005d").0, "()[]");
        assert_eq!(decode(Go, r"\050\x29\u005b\U0000005d").0, "()[]");
        assert_eq!(decode(Java, r"\401").0, " 1");
        assert_eq!(decode(JS, r"\050\51").0, "()");
    }

    #[test]
    fn format_specific_escapes() {
        assert_eq!(decode(Html, "&#40;&rpar;&#x5B;&rsqb;").0, "()[]");
        assert_eq!(decode(Html, "&lpar;x").1, [0, 6, 7]);
        assert_eq!(decode(Css, r"\28 abc\29").0, "(abc)");
        assert_eq!(decode(Json, r"\u0028\\d").0, r"(\d");
        assert_eq!(decode(Lua, r"\040\x29").0, "()");
        assert_eq!(single_quoted(r"\\(\d").0, r"\(\d");
        assert_eq!(decode(CSharp, r"\x28\u0029").0, "()");
        assert_eq!(
            decode(Php, r#"\bfoo\b\'\"\$\\d\e\v\x28\51\u{5b}"#).0,
            "\\bfoo\\b\\'\"$\\d\x1b\x0b()["
        );
    }

    #[test]
    fn malformed_input_keeps_valid_source_boundaries() {
        for lang in [Rust, Python, JS, Go, Java] {
            for s in [
                r"\",
                r"\x猫",
                r"\u{}",
                r"\u{1111111111111}",
                r"\Uffffffff",
                r"\ud800\u1234",
                r"\u00",
            ] {
                let (text, map) = decode(lang, s);
                assert_eq!(map.len(), text.len() + 1);
                assert_eq!(map.last(), Some(&s.len()));
                assert!(map.iter().all(|&i| s.is_char_boundary(i)));
            }
        }
    }
}
