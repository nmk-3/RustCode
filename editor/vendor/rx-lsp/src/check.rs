use crate::{
    decode::{decode, single_quoted},
    scan::{Flavor, Lang, Pattern},
    syntax,
};
use Lang::*;

pub struct Issue {
    // Both coordinates refer to the original source, relative to p.start.
    pub offset: usize,
    pub width: usize,
    pub message: String,
}

// Parsing a generated pattern can cost far more memory than its source text.
// Keep the syntax parser and its escape map bounded during live editing.
pub const MAX_PATTERN: usize = 64 * 1024;

fn flags(lang: Lang, p: &Pattern) -> Option<Issue> {
    let valid = match lang {
        JS | Html => "dgimsuvy",
        Php => "imsxADSUXJunr",
        Ruby => "imxounes",
        _ => return None,
    };
    let mut seen = [false; 128];
    for (i, c) in p.flags.char_indices() {
        if lang == Php && c == ' ' {
            continue;
        }
        let invalid = !valid.contains(c)
            || (matches!(lang, JS | Html)
                && (seen[c as usize]
                    || (c == 'u' && seen[b'v' as usize])
                    || (c == 'v' && seen[b'u' as usize])));
        if invalid {
            return Some(Issue {
                offset: p.flags_start - p.start + i,
                width: c.len_utf8(),
                message: format!("無効または重複した正規表現フラグ {c}"),
            });
        }
        seen[c as usize] = true;
    }
    None
}

pub fn decoded(lang: Lang, p: &Pattern) -> Option<(String, Vec<usize>)> {
    if p.body.len() > MAX_PATTERN {
        return None;
    }
    if lang == Html && p.body.contains('&') {
        Some(decode(Html, p.body))
    } else if p.escaped && p.body.contains('\\') {
        Some(if p.flavor == Flavor::SingleQuoted {
            single_quoted(p.body)
        } else {
            decode(lang, p.body)
        })
    } else {
        None
    }
}

pub fn check(lang: Lang, p: &Pattern) -> Option<Issue> {
    if p.flavor == Flavor::MissingDelimiter {
        return Some(Issue {
            offset: 0,
            width: p.body.chars().next().map_or(0, char::len_utf8),
            message: "PHP のパターンを区切り文字で囲んでください".into(),
        });
    }
    if let Some(e) = flags(lang, p) {
        return Some(e);
    }
    if p.body.len() > MAX_PATTERN {
        return None;
    }
    let decoded = decoded(lang, p);
    let s = decoded.as_ref().map_or(p.body, |(s, _)| s.as_str());
    let (at, message) = if lang == Rust {
        let err = regex_syntax::ast::parse::Parser::new().parse(s).err()?;
        (err.span().start.offset, err.kind().to_string())
    } else {
        let (i, msg) = syntax::validate(lang, s, p.flags, p.verbose, p.flavor).err()?;
        (i, msg.to_owned())
    };
    // Some AST errors point just past the pattern. Underline the last
    // character instead of the host language closing quote.
    let pos = if at == s.len() {
        s.char_indices().next_back()?.0
    } else {
        at
    };
    let end = pos + s[pos..].chars().next()?.len_utf8();
    let to_source = |i| decoded.as_ref().map_or(i, |(_, map)| map[i]);
    Some(Issue {
        offset: to_source(pos),
        width: to_source(end) - to_source(pos),
        message,
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    fn error(lang: Lang, body: &str) -> Option<usize> {
        check(
            lang,
            &Pattern {
                flavor: Flavor::Default,
                body,
                start: 0,
                escaped: false,
                flags: "",
                flags_start: 0,
                verbose: false,
            },
        )
        .map(|e| e.offset)
    }
    #[test]
    fn dialects() {
        assert_eq!(error(JS, "(?<=a)b"), None);
        assert_eq!(error(Go, "(?<=a)b"), Some(0));
        assert_eq!(error(Rust, "a(?=b)"), Some(1));
        assert_eq!(error(Python, "(?P<id>\\d+)"), None);
        assert_eq!(error(Java, "(?P<id>.)"), Some(0));
        assert_eq!(error(Python, "a{5,2}"), Some(1));
        assert_eq!(error(JS, r"[(]\)"), None);
        assert_eq!(error(Java, r"\Q[\E"), None);
    }
    #[test]
    fn ranges_and_flags() {
        assert_eq!(error(JS, "[z-a]"), Some(2));
        assert_eq!(error(Python, "[^a-z]"), None);
        for flags in ["gg", "uv", "iz"] {
            let p = Pattern {
                flavor: Flavor::Default,
                body: "あ",
                start: 0,
                escaped: false,
                flags,
                flags_start: 4,
                verbose: false,
            };
            assert_eq!(check(JS, &p).unwrap().offset, 5);
        }
    }
    #[test]
    fn source_offsets() {
        let p = Pattern {
            flavor: Flavor::Default,
            body: r"\\dあ(",
            start: 0,
            escaped: true,
            flags: "",
            flags_start: 0,
            verbose: false,
        };
        assert_eq!(check(Java, &p).unwrap().offset, 6);
    }
}
