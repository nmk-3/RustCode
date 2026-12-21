//! 文字列・JSON・正規表現・パスの補助関数。権限は要らず、アプリの状態にも触らない。
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;

use regex::{Regex, RegexBuilder};
use rhai::{Array, Dynamic, Engine};
use serde_json::Value;

use super::bindings::{json_of, to_dynamic};
use super::convert::MAX_VALUE_DEPTH;
use super::{MAX_ARRAY, MAX_MAP, MAX_STRING, ScriptResult, fail};

/// 正規表現の、コンパイル後の大きさの上限。
const REGEX_SIZE_LIMIT: usize = 1 << 20;
const MAX_PATTERN: usize = 2_000;
/// 同じパターンを何度も使う処理のために、作った正規表現を覚えておく数。
const CACHE: usize = 64;
const MAX_JSON_BYTES: usize = 16 * 1024 * 1024;

/// 配列やマップが、Rhai の上限を超えていないか(`json_parse` は上限の確認を通らないため)。
fn too_big(value: &Value) -> bool {
    match value {
        Value::Array(items) => items.len() > MAX_ARRAY || items.iter().any(too_big),
        Value::Object(map) => map.len() > MAX_MAP || map.values().any(too_big),
        _ => false,
    }
}

fn depth_of(value: &Value, depth: usize) -> usize {
    match value {
        Value::Array(items) => items.iter().map(|v| depth_of(v, depth + 1)).max().unwrap_or(depth + 1),
        Value::Object(map) => map.values().map(|v| depth_of(v, depth + 1)).max().unwrap_or(depth + 1),
        _ => depth,
    }
}


/// JSON の文章を、キーの順番や数の書き方を変えずに整える。`indent` が `None` なら 1 行にする。
/// 文法が正しくなければ、位置つきのエラー(`line N column M`)にする。
fn json_layout(text: &str, indent: Option<usize>) -> Result<String, String> {
    if text.len() > MAX_JSON_BYTES {
        return Err(crate::tr!("The JSON is too large").into_owned());
    }
    serde_json::from_str::<serde::de::IgnoredAny>(text).map_err(|e| crate::tr!("Invalid JSON: {error}", error = e))?;
    let mut out = String::with_capacity(text.len() + text.len() / 4);
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    // 字下げは入力の「深さ × 行数」倍に膨らむので、足す前に大きさを確かめる。
    let too_large = || crate::tr!("The JSON is too large").into_owned();
    let newline = |out: &mut String, depth: usize| {
        if let Some(width) = indent {
            if out.len().saturating_add(width.saturating_mul(depth) + 1) > MAX_STRING {
                return Err(too_large());
            }
            out.push('\n');
            out.extend(std::iter::repeat_n(' ', width * depth));
        }
        Ok(())
    };
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if in_string {
            out.push(c);
            match (escaped, c) {
                (true, _) => escaped = false,
                (false, '\\') => escaped = true,
                (false, '"') => in_string = false,
                _ => {}
            }
            continue;
        }
        match c {
            '"' => {
                in_string = true;
                out.push(c);
            }
            '{' | '[' => {
                out.push(c);
                // 空の {} と [] は 1 つにまとめる。
                while chars.peek().is_some_and(|n| n.is_whitespace()) {
                    chars.next();
                }
                if chars.peek().is_some_and(|n| matches!(n, '}' | ']')) {
                    out.extend(chars.next());
                } else {
                    depth += 1;
                    newline(&mut out, depth)?;
                }
            }
            '}' | ']' => {
                depth = depth.saturating_sub(1);
                newline(&mut out, depth)?;
                out.push(c);
            }
            ',' => {
                out.push(c);
                newline(&mut out, depth)?;
            }
            ':' => out.push_str(if indent.is_some() { ": " } else { ":" }),
            c if c.is_whitespace() => {}
            c => out.push(c),
        }
    }
    if out.len() > MAX_STRING {
        return Err(too_large());
    }
    Ok(out)
}

thread_local! {
    static REGEXES: RefCell<HashMap<String, Regex>> = RefCell::default();
}

fn regex(pattern: &str) -> ScriptResult<Regex> {
    if pattern.len() > MAX_PATTERN {
        return fail(crate::tr!("The regular expression is too long"));
    }
    if let Some(found) = REGEXES.with(|cache| cache.borrow().get(pattern).cloned()) {
        return Ok(found);
    }
    let built = RegexBuilder::new(pattern)
        .size_limit(REGEX_SIZE_LIMIT)
        .build()
        .or_else(|e| fail(crate::tr!("Invalid regular expression: {error}", error = e)))?;
    REGEXES.with(|cache| {
        let mut cache = cache.borrow_mut();
        if cache.len() >= CACHE {
            cache.clear();
        }
        cache.insert(pattern.to_owned(), built.clone());
    });
    Ok(built)
}

fn check_size(text: &str) -> ScriptResult<()> {
    if text.len() > MAX_STRING { fail(crate::tr!("The string is too large")) } else { Ok(()) }
}

/// `caps.expand` と同じ展開を、参照 1 つぶんずつ行う。`out` が `max` を超えたら false
/// (まとめて展開すると、参照を並べた置換先で数十 GB を一度に確保してしまう)。
fn expand_bounded(caps: &regex::Captures<'_>, with: &str, out: &mut String, max: usize) -> bool {
    let mut rest = with;
    while !rest.is_empty() {
        // 次の `$` の手前で区切る。`$$` と `${…}` の中では区切らない。
        let skip = if rest.starts_with("$$") {
            2
        } else if rest.starts_with("${") {
            rest.find('}').map_or(1, |end| end + 1)
        } else {
            rest.chars().next().map_or(1, char::len_utf8)
        };
        let end = rest[skip..].find('$').map_or(rest.len(), |i| skip + i);
        caps.expand(&rest[..end], out);
        rest = &rest[end..];
        if out.len() > max {
            return false;
        }
    }
    true
}

/// 位置の確認を、正規表現の置換結果の大きさにも適用する。
fn checked_replace(text: &str, pattern: &str, with: &str, all: bool) -> ScriptResult<String> {
    check_size(text)?;
    let re = regex(pattern)?;
    let mut out = String::new();
    let mut last = 0;
    for caps in re.captures_iter(text) {
        let Some(whole) = caps.get(0) else { continue };
        out.push_str(&text[last..whole.start()]);
        last = whole.end();
        if !expand_bounded(&caps, with, &mut out, MAX_STRING) {
            return fail(crate::tr!("The result of the replacement is too large"));
        }
        if !all {
            break;
        }
    }
    out.push_str(&text[last..]);
    check_size(&out)?;
    Ok(out)
}

pub(super) fn register(engine: &mut Engine) {
    // ---- JSON ----
    engine.register_fn("json_parse", |text: &str| -> ScriptResult<Dynamic> {
        if text.len() > MAX_JSON_BYTES {
            return fail(crate::tr!("The JSON is too large"));
        }
        let value: Value = serde_json::from_str(text).or_else(|e| fail(crate::tr!("Invalid JSON: {error}", error = e)))?;
        if depth_of(&value, 0) > MAX_VALUE_DEPTH {
            return fail(crate::tr!("JSON can be nested up to 32 levels"));
        }
        if too_big(&value) {
            return fail(crate::tr!("The JSON is too large"));
        }
        Ok(to_dynamic(&value))
    });
    engine.register_fn("json_stringify", |value: Dynamic| -> ScriptResult<String> {
        serde_json::to_string(&json_of(&value)?).or_else(|e| fail(e.to_string()))
    });
    engine.register_fn("json_pretty", |value: Dynamic| -> ScriptResult<String> {
        serde_json::to_string_pretty(&json_of(&value)?).or_else(|e| fail(e.to_string()))
    });

    // 文章のまま整える(`json_parse` を通さないので、キーの順番が変わらない)。
    engine.register_fn("json_format", |text: &str| -> ScriptResult<String> {
        json_layout(text, Some(2)).or_else(fail)
    });
    engine.register_fn("json_format", |text: &str, indent: i64| -> ScriptResult<String> {
        let width = usize::try_from(indent.clamp(0, 16)).unwrap_or(2);
        json_layout(text, Some(width)).or_else(fail)
    });
    engine.register_fn("json_compact", |text: &str| -> ScriptResult<String> { json_layout(text, None).or_else(fail) });

    // ---- 正規表現(Rust の regex の書き方。最悪でも入力に比例する時間で終わる)----
    engine.register_fn("regex_is_match", |text: &str, pattern: &str| -> ScriptResult<bool> {
        check_size(text)?;
        Ok(regex(pattern)?.is_match(text))
    });
    // 一致した部分の配列。
    engine.register_fn("regex_find_all", |text: &str, pattern: &str| -> ScriptResult<Array> {
        check_size(text)?;
        let re = regex(pattern)?;
        Ok(re.find_iter(text).take(MAX_ARRAY).map(|m| Dynamic::from(m.as_str().to_owned())).collect())
    });
    // 最初の一致の、全体とグループ(一致しないグループは `()`)。なければ `()`。
    engine.register_fn("regex_captures", |text: &str, pattern: &str| -> ScriptResult<Dynamic> {
        check_size(text)?;
        let re = regex(pattern)?;
        Ok(match re.captures(text) {
            Some(caps) => {
                // 入れ子のグループは同じ部分を何度も複製するので、合計に上限をかける。
                if caps.iter().flatten().map(|m| m.len()).sum::<usize>() > MAX_STRING {
                    return fail(crate::tr!("The string is too large"));
                }
                Dynamic::from(
                    caps.iter()
                        .map(|m| m.map_or(Dynamic::UNIT, |m| Dynamic::from(m.as_str().to_owned())))
                        .collect::<Array>(),
                )
            }
            None => Dynamic::UNIT,
        })
    });
    // 置換先では ${1} や ${name} でグループを参照できる($1_ のように文字が続くときは波括弧が要る)。
    engine.register_fn("regex_replace", |text: &str, pattern: &str, with: &str| -> ScriptResult<String> {
        checked_replace(text, pattern, with, true)
    });
    engine.register_fn("regex_replace_first", |text: &str, pattern: &str, with: &str| -> ScriptResult<String> {
        checked_replace(text, pattern, with, false)
    });
    engine.register_fn("regex_split", |text: &str, pattern: &str| -> ScriptResult<Array> {
        check_size(text)?;
        let re = regex(pattern)?;
        Ok(re.split(text).take(MAX_ARRAY).map(|s| Dynamic::from(s.to_owned())).collect())
    });

    // ---- パス(文字列の操作だけで、ファイルには触らない)----
    engine.register_fn("path_join", |base: &str, part: &str| -> String {
        Path::new(base).join(part).to_string_lossy().into_owned()
    });
    engine.register_fn("path_name", |path: &str| -> String {
        Path::new(path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
    });
    engine.register_fn("path_stem", |path: &str| -> String {
        Path::new(path).file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
    });
    engine.register_fn("path_ext", |path: &str| -> String {
        Path::new(path).extension().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
    });
    engine.register_fn("path_dir", |path: &str| -> String {
        Path::new(path).parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default()
    });

    // ---- 文字列 ----
    engine.register_fn("lines", |text: &str| -> ScriptResult<Array> {
        check_size(text)?;
        Ok(text.lines().take(MAX_ARRAY).map(|l| Dynamic::from(l.to_owned())).collect())
    });
    engine.register_fn("repeat_str", |text: &str, count: i64| -> ScriptResult<String> {
        let count = usize::try_from(count).unwrap_or(0);
        if text.len().saturating_mul(count) > MAX_STRING {
            return fail(crate::tr!("The result of repeat_str is too large"));
        }
        Ok(text.repeat(count))
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_depth_is_measured() {
        let deep: Value = serde_json::from_str(&format!("{}1{}", "[".repeat(40), "]".repeat(40))).unwrap();
        assert!(depth_of(&deep, 0) > MAX_VALUE_DEPTH);
        let flat: Value = serde_json::from_str("{\"a\":[1,{\"b\":2}]}").unwrap();
        assert!(depth_of(&flat, 0) <= 4);
    }

    #[test]
    fn replacement_expands_groups_and_is_bounded() {
        assert_eq!(checked_replace("a-b c-d", r"(\w)-(\w)", "${2}_${1}", true).unwrap(), "b_a d_c");
        assert_eq!(checked_replace("a-b c-d", r"(\w)-(\w)", "${2}_${1}", false).unwrap(), "b_a c-d");
        assert!(regex("(").is_err());
    }

    #[test]
    fn bounded_expansion_matches_expand_and_stops_early() {
        let caps = regex(r"(?P<a>x+)(y)").unwrap().captures("xxy").unwrap();
        for with in ["$a-$2", "$$a ${a}$", "$$$a", "${a", "é$0é$", "$1a ${1}a", "}{$"] {
            let (mut whole, mut split) = (String::new(), String::new());
            caps.expand(with, &mut whole);
            assert!(expand_bounded(&caps, with, &mut split, MAX_STRING));
            assert_eq!(split, whole, "{with}");
        }
        let mut out = String::new();
        assert!(!expand_bounded(&caps, &"$0".repeat(1_000), &mut out, 10));
        assert!(out.len() <= 13, "{}", out.len());
    }

    #[test]
    fn json_indentation_cannot_grow_past_the_string_limit() {
        // 約 0.6 MB の入力が、字下げで 100 MB を超える。
        let text = format!("{}{}0{}", "[".repeat(120), "0,".repeat(60_000), "]".repeat(120));
        assert!(json_layout(&text, Some(16)).is_err());
        assert!(json_layout(&text, None).is_ok());
    }
}
