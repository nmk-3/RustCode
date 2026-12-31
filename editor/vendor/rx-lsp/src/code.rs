//! Understanding of ordinary code: declarations, scopes and names across the
//! workspace. This is not a complete type checker; see `resolve` for what is inferred.
mod builtin_members;
mod clike;
pub mod features;
pub mod index;
pub mod inlay_hints;
mod kotlin_origin;
mod lex;
pub mod model;
pub mod quickfix;
pub mod refactor;
mod resolve;
mod script;
mod semantic;
pub mod semantic_tokens;
mod systems;
#[cfg(test)]
pub mod testing;
mod web;

use crate::scan::Lang;
use model::File;
use std::path::Path;

pub fn analyze(lang: Lang, src: &str) -> Option<File> {
    use Lang::*;
    let mut file = match lang {
        Rust | Go | Swift | Kotlin => systems::parse(lang, src),
        JS | Jsx | Html | Css | Json => web::parse(lang, src),
        C | Cpp | Java | CSharp => clike::parse(lang, src),
        Python | Php | Ruby | Lua | Bash => script::parse(lang, src),
        Regex => return None,
    };
    // These runtimes can resolve identifiers from strings or create bindings
    // dynamically. A static parser cannot prove complete edits in such code.
    use model::Tk;
    if matches!(lang, Python | JS | Jsx | Html | Php | Lua) {
        let mut compact = false;
        let mut indexed = false;
        let mut web_types = std::collections::HashSet::new();
        let mut web_values = std::collections::HashSet::new();
        let mut region = 0;
        for (i, t) in file.tokens.iter().enumerate() {
            let x = file.text(src, i);
            if t.kind == Tk::Str || t.kind == Tk::Comment {
                continue;
            }
            let prev = i.checked_sub(1).map_or("", |n| file.text(src, n));
            let next = file.text(src, i + 1);
            let actual = if lang == Html {
                // HTML regions and tokens follow source order. Walk them once,
                // rather than linearly searching all regions for every token.
                while file.regions.get(region).is_some_and(|(s, _)| s.1 < t.start) {
                    region += 1;
                }
                file.regions
                    .get(region)
                    .filter(|(s, _)| s.0 <= t.start && t.start <= s.1)
                    .map_or(Html, |(_, l)| *l)
            } else {
                lang
            };
            let dynamic = match actual {
                Python => matches!(
                    x,
                    "globals"
                        | "locals"
                        | "vars"
                        | "eval"
                        | "exec"
                        | "getattr"
                        | "setattr"
                        | "delattr"
                        | "__dict__"
                        | "__import__"
                ),
                JS | Jsx => {
                    matches!(x, "eval" | "Function" | "Reflect" | "Proxy")
                        || x == "import" && next == "("
                }
                Php => {
                    compact |= x.eq_ignore_ascii_case("compact");
                    x.starts_with("$$")
                        || prev == "$" && x.starts_with('$')
                        || [
                            "extract",
                            "parse_str",
                            "eval",
                            "call_user_func",
                            "call_user_func_array",
                            "get_defined_vars",
                            "GLOBALS",
                        ]
                        .iter()
                        .any(|v| x.trim_start_matches('$').eq_ignore_ascii_case(v))
                }
                Lua => matches!(
                    x,
                    "_G" | "_ENV" | "debug" | "load" | "loadfile" | "dofile" | "rawget" | "rawset"
                ),
                _ => false,
            };
            file.rename_incomplete |= dynamic;
            // JS parser's binder merges a value with an existing type alias,
            // so inspect the declaration spelling before that identity is lost.
            if matches!(actual, JS | Jsx)
                && file.tokens.get(i + 1).is_some_and(|n| n.kind == Tk::Ident)
            {
                let at = (file.scope_of[i], next);
                if matches!(x, "type" | "interface") {
                    web_types.insert(at);
                } else if matches!(x, "const" | "let" | "var" | "function") {
                    web_values.insert(at);
                }
            }
            if x == "["
                && i > 0
                && (file.tokens[i - 1].kind == Tk::Ident || matches!(prev, ")" | "]"))
            {
                let element = file.tokens.get(i + 1);
                // Numeric array indexing doesn't name a runtime property.
                let computed =
                    element.is_none_or(|e| e.kind != Tk::Number || file.text(src, i + 2) != "]");
                if computed {
                    indexed |= actual == Php;
                    file.rename_member_incomplete |= matches!(actual, JS | Jsx | Lua);
                }
            }
        }
        // compact creates runtime data keys; when indexed later their
        // consumers cannot be proven to be renamed with the local variable.
        file.rename_incomplete |=
            compact && indexed || web_types.iter().any(|n| web_values.contains(n));
    }
    Some(file)
}

/// Reserved words: never identifiers, and offered by completion.
pub fn keywords(lang: Lang) -> &'static [&'static str] {
    use Lang::*;
    match lang {
        Rust | Go | Swift | Kotlin => systems::keywords(lang),
        JS | Jsx | Html | Css | Json => web::keywords(lang),
        C | Cpp | Java | CSharp => clike::keywords(lang),
        Python | Php | Ruby | Lua | Bash => script::keywords(lang),
        Regex => &[],
    }
}

/// Names from the standard library worth completing.
pub fn builtins(lang: Lang) -> &'static [&'static str] {
    use Lang::*;
    match lang {
        Rust | Go | Swift | Kotlin => systems::builtins(lang),
        JS | Jsx | Html | Css | Json => web::builtins(lang),
        C | Cpp | Java | CSharp => clike::builtins(lang),
        Python | Php | Ruby | Lua | Bash => script::builtins(lang),
        Regex => &[],
    }
}

pub fn language_of(path: &Path) -> Option<Lang> {
    let name = path.file_name()?.to_str()?;
    if matches!(name, "Gemfile" | "Rakefile") {
        return Some(Lang::Ruby);
    }
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    Some(match ext.as_str() {
        "rs" => Lang::Rust,
        "js" | "mjs" | "cjs" | "ts" | "mts" | "cts" => Lang::JS,
        "jsx" | "tsx" => Lang::Jsx,
        "py" | "pyi" | "pyw" => Lang::Python,
        "go" => Lang::Go,
        "java" => Lang::Java,
        "c" => Lang::C,
        "h" | "cc" | "cpp" | "cxx" | "hh" | "hpp" | "hxx" => Lang::Cpp,
        "cs" => Lang::CSharp,
        "php" => Lang::Php,
        "rb" | "rake" | "gemspec" => Lang::Ruby,
        "swift" => Lang::Swift,
        "kt" | "kts" => Lang::Kotlin,
        "sh" | "bash" => Lang::Bash,
        "lua" => Lang::Lua,
        "html" | "htm" => Lang::Html,
        "css" | "scss" => Lang::Css,
        "json" | "jsonc" | "json5" => Lang::Json,
        _ => return None,
    })
}

/// Languages that can refer to each other's declarations.
pub fn family(lang: Lang) -> u8 {
    use Lang::*;
    match lang {
        JS | Jsx => 1,
        Html => 1,
        Css => 2,
        C | Cpp => 3,
        Java | Kotlin => 4,
        other => 16 + other as u8,
    }
}
