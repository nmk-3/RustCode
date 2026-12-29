//! Plain text is supported even by clients without Markdown rendering.
use crate::{
    check::{decoded, MAX_PATTERN},
    document::range,
    scan::{Flavor, Lang, Pattern},
};
use serde_json::{json, Value};
use Lang::*;

fn label(lang: Lang) -> &'static str {
    match lang {
        Rust => "Rust regex",
        JS | Jsx => "ECMAScript",
        Python => "Python re",
        Go => "Go regexp",
        Java => "Java Pattern",
        Regex => "正規表現",
        C => "POSIX ERE",
        Cpp => "C++ std::regex",
        CSharp => ".NET Regex",
        Php => "PHP PCRE",
        Ruby => "Ruby Regexp",
        Swift => "Swift",
        Kotlin => "Kotlin Regex",
        Bash => "Bash POSIX ERE",
        Lua => "Lua パターン",
        Html => "HTML / ECMAScript",
        Css => "CSS regexp",
        Json => "JSON Schema / ECMAScript",
    }
}

fn explain_flag(lang: Lang, c: char) -> &'static str {
    match c {
        'i' => "大文字・小文字を区別しない",
        'm' if lang == Ruby => "ドットが改行にも一致",
        'm' => "行ごとに ^ と $ を判定",
        's' if lang != Ruby => "ドットが改行にも一致",
        'x' => "空白とコメントを無視",
        'u' if lang == Php => "UTF-8 モード",
        'u' if lang == Ruby => "UTF-8",
        'u' => "Unicode モード",
        'g' => "全件検索",
        'y' => "指定位置から検索",
        'v' => "Unicode 集合",
        'd' => "一致位置を記録",
        'A' if lang == Php => "先頭に固定",
        'U' if lang == Php => "量指定子の既定を最短一致にする",
        'o' if lang == Ruby => "式の展開を初回だけ行う",
        _ => "言語固有のフラグ",
    }
}

fn preview(s: &str) -> String {
    let mut result = String::new();
    for (n, c) in s.chars().enumerate() {
        if n == 256 {
            result.push('…');
            break;
        }
        if c.is_control() {
            result.extend(c.escape_default())
        } else {
            result.push(c)
        }
    }
    result
}

// Explain common escapes only when the cursor is on the escape itself.
// Iterate escape pairs so that an escaped backslash never starts a hint.
fn escape_hint(lang: Lang, p: &Pattern, pattern: &str, at: usize) -> Option<&'static str> {
    if matches!(p.flavor, Flavor::PosixBre | Flavor::PosixEre) {
        return None;
    }
    let mut iter = pattern.char_indices();
    let marker = if lang == Lua { '%' } else { '\\' };
    while let Some((i, c)) = iter.next() {
        if i > at {
            break;
        }
        if c != marker {
            continue;
        }
        let (j, code) = iter.next()?;
        if matches!(lang, Go | Java | Kotlin | Php | Swift) && code == 'Q' {
            // Quoted text is literal until \E.
            while let Some((_, c)) = iter.next() {
                if c == '\\' && iter.as_str().starts_with('E') {
                    iter.next();
                    break;
                }
            }
            continue;
        }
        if lang == Lua && code == 'b' {
            iter.next();
            iter.next();
        }
        if at != i && at != j {
            continue;
        }
        return match code {
            'd' => Some("数字 1 文字"),
            'D' => Some("数字以外の 1 文字"),
            's' => Some("空白文字 1 文字"),
            'S' => Some("空白以外の 1 文字"),
            'w' if lang == Lua => Some("英数字 1 文字"),
            'W' if lang == Lua => Some("英数字以外の 1 文字"),
            'w' => Some("単語を構成する 1 文字"),
            'W' => Some("単語を構成する文字以外の 1 文字"),
            'a' if lang == Lua => Some("英字 1 文字"),
            'b' if lang == Lua => Some("指定した開始・終了記号の対応が取れた部分"),
            'f' if lang == Lua => Some("指定した文字集合の外から内に移る境界"),
            _ => None,
        };
    }
    None
}

pub fn describe(lang: Lang, p: &Pattern, source: &str, line: usize, byte: usize) -> Option<Value> {
    let body = p.start..p.start + p.body.len();
    let flags = p.flags_start..p.flags_start + p.flags.len();
    let span = if body.contains(&byte) {
        body
    } else if flags.contains(&byte) {
        flags
    } else {
        return None;
    };
    let start = source[..span.start].encode_utf16().count();
    let end = start + source[span].encode_utf16().count();
    let mut value = String::from(match p.flavor {
        Flavor::PosixBre => "POSIX BRE",
        Flavor::PosixEre => "POSIX ERE",
        _ => label(lang),
    });
    value.push('\n');
    value.push_str(&preview(p.body));
    if p.body.len() <= MAX_PATTERN {
        let decoded = decoded(lang, p);
        let text = decoded.as_ref().map_or(p.body, |(s, _)| s.as_str());
        if text != p.body {
            value.push_str("\n展開後  ");
            value.push_str(&preview(text));
        }
        if (p.start..p.start + p.body.len()).contains(&byte) {
            let offset = byte - p.start;
            let at = decoded.as_ref().map_or(offset, |(_, map)| {
                map.partition_point(|&x| x <= offset).saturating_sub(1)
            });
            if let Some(help) = escape_hint(lang, p, text, at) {
                value.push('\n');
                value.push_str(help);
            }
        }
    }
    if p.body.len() > MAX_PATTERN {
        value.push_str("\n64 KiB を超えるため構文検査を省略しました")
    }
    for c in p.flags.chars().take(16).filter(|c| !c.is_whitespace()) {
        value.push_str(&format!("\n{c}  {}", explain_flag(lang, c)));
    }
    Some(json!({"contents":{"kind":"plaintext","value":value},"range":range(line,start..end)}))
}

#[cfg(test)]
mod tests {
    use crate::document::Document;
    use crate::scan::Lang;
    use serde_json::json;

    fn hint(lang: Lang, line: &str, at: &str) -> String {
        let doc = Document::new(lang, line.to_owned());
        let index = line.find(at).unwrap();
        let character = line[..index].encode_utf16().count();
        doc.hover(&json!({"line":0,"character":character})).unwrap()["contents"]["value"]
            .as_str()
            .unwrap()
            .to_owned()
    }
    #[test]
    fn hints_follow_source_notation() {
        let text = hint(Lang::Java, r#"Pattern.compile("🌱\\d+")"#, "d+");
        assert!(text.contains(r"展開後  🌱\d+"));
        assert!(text.contains("数字 1 文字"));
        assert!(hint(Lang::Lua, r#"s:match("%b()")"#, "%b").contains("開始・終了"));
        assert!(hint(Lang::JS, "const r = /a/gi;", "gi").contains("全件検索"));
        assert!(!hint(Lang::Php, r#"preg_match("/\bfoo\b/", $s);"#, "foo").contains("展開後"));
        assert!(!hint(Lang::Python, r#"re.compile(r"\\d")"#, "d").contains("数字 1 文字"));
    }
}
