//! A line-preserving layout formatter for a conservative lexical subset.
//!
//! There is deliberately no grammar-driven token insertion, line wrapping,
//! or movement of opaque comments/literals. Changing line breaks may affect e.g.
//! Go/JavaScript automatic semicolon insertion. A second independent lexing
//! pass must produce the exact same ordered tokens on every output line.
use super::{newline, Options, MAX_BYTES, MAX_DEPTH};
use crate::scan::Lang;

const MAX_LINE_TOKENS: usize = 16_384;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Word,
    Number,
    Literal,
    Punctuation,
    Comment,
}

#[derive(Clone, Copy)]
struct Token<'a> {
    kind: Kind,
    text: &'a str,
    start: usize,
    end: usize,
}

pub(super) fn supported(lang: Lang) -> bool {
    use Lang::*;
    matches!(
        lang,
        Rust | JS
            | Python
            | Go
            | Java
            | C
            | Cpp
            | CSharp
            | Php
            | Ruby
            | Swift
            | Kotlin
            | Lua
            | Bash
    )
}

fn braces(lang: Lang) -> bool {
    use Lang::*;
    matches!(
        lang,
        Rust | JS | Go | Java | C | Cpp | CSharp | Php | Swift | Kotlin
    )
}

/// C/C++ preprocessor stringization can observe whether a whitespace gap
/// exists even when a macro definition is outside this file. Swift operators
/// also use surrounding whitespace to determine fixity. Restrict these
/// dialects to whitespace-presence-preserving layout adjustments.
fn same_gap(lang: Lang) -> bool {
    matches!(lang, Lang::C | Lang::Cpp | Lang::Swift)
}

fn word_start(c: char) -> bool {
    c == '_' || c.is_alphabetic()
}

fn word_part(c: char) -> bool {
    c == '_' || c.is_alphanumeric()
}

fn line_comment(lang: Lang, text: &str) -> bool {
    use Lang::*;
    match lang {
        Rust | JS | Go | Java | C | Cpp | CSharp | Swift | Kotlin => text.starts_with("//"),
        Python => text.starts_with('#'),
        // #[...] is a PHP attribute, not a comment in modern PHP.
        Php => text.starts_with("//") || text.starts_with('#') && !text.starts_with("#["),
        _ => false,
    }
}

fn contains_ascii_case(haystack: &str, needle: &str) -> bool {
    haystack
        .as_bytes()
        .windows(needle.len())
        .any(|part| part.eq_ignore_ascii_case(needle.as_bytes()))
}

/// A physical-line comment is opaque. Do not accept constructs that may end
/// or continue it outside that physical line, or known directives that tell
/// formatters to skip text or depend on its original source coordinates.
fn safe_comment(lang: Lang, text: &str) -> bool {
    if text.starts_with("#!")
        || text
            .chars()
            .any(|c| c.is_control() && c != '\t' || matches!(c, '\u{2028}' | '\u{2029}'))
        || text.trim_end_matches([' ', '\t']).ends_with('\\')
        || matches!(lang, Lang::Java | Lang::C | Lang::Cpp) && text.contains('\\')
    {
        return false;
    }
    // Java translates Unicode escapes before recognizing comments. C/C++
    // splice escaped newlines before lexing and may accept trigraphs. The
    // lexer also rejects trigraph/digraph and preprocessor markers elsewhere.
    if lang == Lang::Go {
        let body = text[2..].trim_start_matches([' ', '\t']);
        if body.starts_with("go:")
            || body.starts_with("+build")
            || body
                .strip_prefix("line")
                .is_some_and(|tail| tail.starts_with([' ', '\t']))
        {
            return false;
        }
    }
    if lang == Lang::JS
        && (contains_ascii_case(text, "sourceMappingURL") || contains_ascii_case(text, "sourceURL"))
    {
        return false;
    }
    !format_excluded(text)
}

fn format_excluded(text: &str) -> bool {
    // Honor common explicit formatting exclusions by declining the whole
    // document. The formatter neither moves these markers nor edits a region
    // that they may intend to exclude.
    if !text.contains([':', '-']) {
        return false;
    }
    let compact: Vec<u8> = text
        .bytes()
        .filter(|b| !matches!(b, b' ' | b'\t'))
        .collect();
    [
        "fmt:off",
        "fmt:on",
        "fmt:skip",
        "format:off",
        "format:on",
        "format:skip",
        "clang-formatoff",
        "clang-formaton",
        "formatter:off",
        "formatter:on",
        "rustfmt::skip",
        "prettier-ignore",
        "dprint-ignore",
        "biome-ignore",
        "format-ignore",
        "yapf:disable",
        "yapf:enable",
        "black:off",
        "black:on",
        "gofmt:off",
        "gofmt:on",
    ]
    .iter()
    .any(|marker| {
        compact
            .windows(marker.len())
            .any(|part| part.eq_ignore_ascii_case(marker.as_bytes()))
    })
}

fn block_comments(lang: Lang) -> bool {
    matches!(
        lang,
        Lang::Rust | Lang::C | Lang::Cpp | Lang::Java | Lang::CSharp | Lang::Go | Lang::Kotlin
    )
}

/// Admits only block comments on dedicated physical lines. An opening
/// delimiter must be the first non-whitespace token and a closing delimiter
/// must be followed by whitespace only. Preserve every byte of those lines,
/// including the indentation outside the comment. Nested Rust and Kotlin
/// comments track their true nesting; uncertain dialects decline nested
/// delimiters. No change to code/comment adjacency is inferred.
fn block_comment_line(lang: Lang, line: &str, depth: &mut usize, options: &Options) -> Option<()> {
    if options.trim_trailing_whitespace && line.ends_with([' ', '\t'])
        || line
            .chars()
            .any(|c| c.is_control() && c != '\t' || matches!(c, '\u{2028}' | '\u{2029}'))
        || matches!(lang, Lang::Java | Lang::C | Lang::Cpp) && line.contains('\\')
        || matches!(lang, Lang::C | Lang::Cpp) && line.contains("??")
        || line.trim_end_matches([' ', '\t']).ends_with('\\')
        || format_excluded(line)
        || lang == Lang::Go && line.contains("/*line")
    {
        return None;
    }
    let mut remaining = line;
    if *depth == 0 {
        remaining = line.trim_start_matches([' ', '\t']).strip_prefix("/*")?;
        *depth = 1;
    }
    while let Some(offset) = remaining.find(['/', '*']) {
        remaining = &remaining[offset..];
        if let Some(rest) = remaining.strip_prefix("*/") {
            *depth = depth.checked_sub(1)?;
            remaining = rest;
            if *depth == 0 {
                return remaining
                    .bytes()
                    .all(|b| matches!(b, b' ' | b'\t'))
                    .then_some(());
            }
        } else if let Some(rest) = remaining.strip_prefix("/*") {
            if !matches!(lang, Lang::Rust | Lang::Kotlin) {
                return None;
            }
            *depth = depth.checked_add(1)?;
            if *depth > MAX_DEPTH {
                return None;
            }
            remaining = rest;
        } else {
            remaining = &remaining[1..];
        }
    }
    Some(())
}

/// Return the end of a closed single-line PHP single-quoted literal.
fn php_single_quoted_end(line: &str, start: usize) -> Option<usize> {
    // PHP single quotes only recognize escaped apostrophes and backslashes.
    // Other backslashes and dollar/brace text remain literal bytes.
    let bytes = line.as_bytes();
    let mut i = start + 1;
    while let Some(&b) = bytes.get(i) {
        if b == b'\'' {
            let end = i + 1;
            if line[start..end]
                .chars()
                .any(|c| c.is_control() && c != '\t' || matches!(c, '\u{2028}' | '\u{2029}'))
            {
                return None;
            }
            return Some(end);
        }
        if b == b'\\' && matches!(bytes.get(i + 1), Some(b'\\' | b'\'')) {
            i += 2;
        } else {
            i += 1;
        }
    }
    None
}

/// Tokenize a single physical line. Reject constructs for which whitespace
/// cannot safely be interpreted without the actual grammar. In particular,
/// no preprocessor, inline block comments, regex/template/heredoc/multiline
/// strings, interpolation, or backslash line continuation.
fn lex(lang: Lang, line: &str) -> Option<Vec<Token<'_>>> {
    const MULTI: &[&str] = &[
        "<<=", ">>=", "===", "!==", "**=", "...", "&&=", "||=", "??=", "//=", "<<", ">>", "++",
        "--", "**", "==", "!=", "<=", ">=", "&&", "||", "+=", "-=", "*=", "%=", ":=", "::", "->",
        "=>", "..", "?.", "??", "&=", "|=", "^=", "!!", "//", "/=",
    ];
    if lang == Lang::Ruby {
        let trimmed = line.trim_start_matches([' ', '\t']);
        if trimmed.starts_with("=begin")
            || trimmed.starts_with("=end")
            || trimmed.trim_end_matches([' ', '\t']) == "__END__"
        {
            return None;
        }
    }
    if matches!(lang, Lang::C | Lang::Cpp) && (line.contains("%:") || line.contains("??")) {
        return None;
    }
    // A closing tag can end PHP even inside a line comment. A compiler-halt
    // marker turns all following bytes into data, and a heredoc/nowdoc can
    // contain arbitrary text. Never treat any of these as ordinary layout.
    // The one allowed initial opening-tag line bypasses this lexer.
    if lang == Lang::Php
        && (line.contains("<?")
            || line.contains("?>")
            || line.contains("<<<")
            || contains_ascii_case(line, "__halt_compiler"))
    {
        return None;
    }
    let mut i = 0;
    let mut output: Vec<Token<'_>> = Vec::new();
    while i < line.len() {
        let start = i;
        let c = line[start..].chars().next()?;
        if matches!(c, ' ' | '\t') {
            i += 1;
            continue;
        }
        let kind = if line_comment(lang, &line[start..]) {
            if !safe_comment(lang, &line[start..]) {
                return None;
            }
            i = line.len();
            Kind::Comment
        } else if lang == Lang::Php && c == '$' {
            // A simple PHP variable is one lexical token. Reject variable
            // variables, braced variable names and names outside ASCII.
            i += 1;
            let next = line[i..].chars().next()?;
            if next != '_' && !next.is_ascii_alphabetic() {
                return None;
            }
            i += 1;
            while line
                .as_bytes()
                .get(i)
                .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_')
            {
                i += 1;
            }
            Kind::Word
        } else if word_start(c) {
            i += c.len_utf8();
            while let Some(next) = line[i..].chars().next().filter(|x| word_part(*x)) {
                i += next.len_utf8();
            }
            Kind::Word
        } else if c.is_ascii_digit()
            || c == '.'
                && line
                    .as_bytes()
                    .get(start + 1)
                    .is_some_and(u8::is_ascii_digit)
        {
            // Preserve numeric text (suffixes, radices, exponents) exactly.
            // Dot-adjacent gaps are never rewritten: JS '1 .member' and
            // '1.member' are not interchangeable by a generic scanner.
            i += 1;
            let bytes = line.as_bytes();
            let hex = line[start..].starts_with("0x") || line[start..].starts_with("0X");
            while let Some(&b) = bytes.get(i) {
                if b.is_ascii_alphanumeric() || b == b'_' {
                    i += 1;
                    let exponent = if hex {
                        matches!(b, b'p' | b'P')
                    } else {
                        matches!(b, b'e' | b'E')
                    };
                    if exponent && matches!(bytes.get(i), Some(b'+' | b'-')) {
                        i += 1;
                    }
                } else if b == b'.'
                    && bytes.get(i + 1).is_some_and(|next| {
                        if hex {
                            next.is_ascii_hexdigit() || matches!(next, b'p' | b'P')
                        } else {
                            next.is_ascii_digit() || matches!(next, b'e' | b'E')
                        }
                    })
                {
                    // The fractional digits may be omitted before the
                    // exponent (1.e+2, 0x1.p+2), and hexadecimal fractions
                    // also contain A–F. Treat these numeric spellings as
                    // one opaque token instead of spacing an exponent sign.
                    i += 1;
                } else {
                    break;
                }
            }
            Kind::Number
        } else if lang == Lang::Php && c == '\'' {
            i = php_single_quoted_end(line, start)?;
            Kind::Literal
        } else if c == '"' || c == '\'' {
            // Keep literal bytes intact. Prefixes and suffixes are rejected
            // below; triple quotes and general escaped/interpolated text need a
            // language-specific lexer. In PHP/Ruby etc interpolation can be
            // introduced by $, # or { even when no escape occurs.
            if lang == Lang::Rust && c == '\'' {
                return None; // Rust lifetime/character ambiguity.
            }
            let quote = c as u8;
            let bytes = line.as_bytes();
            if bytes.get(i + 1) == Some(&quote) && bytes.get(i + 2) == Some(&quote) {
                return None;
            }
            i += 1;
            while i < bytes.len() && bytes[i] != quote {
                // In ordinary Rust/Go double-quoted strings these fixed
                // escapes consume exactly one following byte. Keep both
                // bytes opaque; do not decode, normalize, or infer a
                // delimiter from an escaped quotation mark. All other
                // escapes, literal kinds and dialects remain unsupported.
                if bytes[i] == b'\\'
                    && quote == b'"'
                    && matches!(lang, Lang::Rust | Lang::Go)
                    && matches!(bytes.get(i + 1), Some(b'\\' | b'"' | b'n' | b'r' | b't'))
                {
                    i += 2;
                    continue;
                }
                if matches!(bytes[i], b'\\' | b'\r' | b'\n' | b'\0')
                    // A PHP double-quoted literal is opaque only when no
                    // interpolation or escape syntax can alter its grammar.
                    || lang == Lang::Php && bytes[i] == b'$'
                    || matches!(lang, Lang::Ruby | Lang::Swift | Lang::Kotlin)
                        && matches!(bytes[i], b'#' | b'$' | b'{')
                {
                    return None;
                }
                i += 1;
            }
            if i == bytes.len() {
                return None;
            }
            i += 1;
            if lang == Lang::Php
                && line[start..i]
                    .chars()
                    .any(|c| c.is_control() && c != '\t' || matches!(c, '\u{2028}' | '\u{2029}'))
            {
                return None;
            }
            Kind::Literal
        } else {
            // Regex literal-vs-division decisions are unavailable in JS,
            // Ruby and Swift (modern Swift has bare slash regex literals).
            // For other dialects, only a non-comment division operator
            // may be recognized here (safe line comments handled above).
            // Python/Lua have a // floor-division token.
            if c == '/'
                && (matches!(lang, Lang::JS | Lang::Ruby | Lang::Swift)
                    || line[start..].starts_with("/*")
                    || line[start..].starts_with("//") && !matches!(lang, Lang::Python | Lang::Lua))
            {
                return None;
            }
            if !"(){}[];,:.=+-*/%<>!&|^~?".contains(c) {
                return None;
            }
            i += MULTI
                .iter()
                .find(|op| line[start..].starts_with(**op))
                .map_or(c.len_utf8(), |op| op.len());
            Kind::Punctuation
        };
        let text = &line[start..i];
        if lang == Lang::Php && kind == Kind::Word && !text.is_ascii() {
            return None;
        }
        // Unambiguous macro markers and unsupported/ambiguous constructs.
        if kind == Kind::Punctuation
            && (lang == Lang::Rust && text == "!"
                || lang == Lang::Ruby
                    && matches!(text, "<<" | "<<=" | ".." | "..." | "%" | "%=" | "?")
                || lang == Lang::Lua && matches!(text, "--" | ".." | "...")
                || lang == Lang::JS && matches!(text, "<" | ">" | "<<" | ">>" | "<<=" | ">>=")
                || lang == Lang::Python && text == "..."
                || lang == Lang::Php
                    && matches!(
                        text,
                        "?" | "??" | "??=" | "..." | "<<" | ">>" | "<<=" | ">>="
                    )
                || matches!(lang, Lang::Python | Lang::Lua) && text == "--")
        {
            return None;
        }
        if let Some(prev) = output.last() {
            // Curly-brace offsets and dynamic object/member syntax are not
            // ordinary block braces. The conservative PHP subset declines
            // ambiguous receiver braces rather than guessing their role.
            if lang == Lang::Php
                && text == "{"
                && (prev.text.starts_with('$')
                    || matches!(prev.text, "->" | "::" | "]")
                    || prev.kind == Kind::Number)
            {
                return None;
            }
            // Lua's long bracket string/comment delimiters are not ordinary
            // nested brackets. Their content may extend over later lines.
            if lang == Lang::Lua
                && prev.text == "["
                && (text == "[" || text.bytes().all(|b| b == b'='))
            {
                return None;
            }
            // Prefixed Rust/JS/Python/C-family strings, literal suffixes,
            // adjacent quote spellings and numeric suffixes have specific
            // dialect lexical rules. Leave their documents unchanged.
            if prev.end == start
                && ((kind == Kind::Literal
                    && matches!(prev.kind, Kind::Word | Kind::Number | Kind::Literal))
                    || prev.kind == Kind::Literal && matches!(kind, Kind::Word | Kind::Number))
            {
                return None;
            }
        }
        output.push(Token {
            kind,
            text,
            start,
            end: i,
        });
        if output.len() > MAX_LINE_TOKENS {
            return None;
        }
    }
    Some(output)
}

fn closing(c: &str) -> Option<&'static str> {
    Some(match c {
        ")" => "(",
        "]" => "[",
        "}" => "{",
        _ => return None,
    })
}

fn push_delimiter(token: &str, stack: &mut Vec<&'static str>) -> Option<()> {
    match token {
        "(" => stack.push("("),
        "[" => stack.push("["),
        "{" => stack.push("{"),
        x => {
            if let Some(open) = closing(x) {
                if stack.pop() != Some(open) {
                    return None;
                }
            }
        }
    }
    (stack.len() <= MAX_DEPTH).then_some(())
}

fn operand_end(t: Token<'_>) -> bool {
    if t.kind == Kind::Word {
        // Keywords can precede unary operators. Treat ordinary identifiers as
        // operands only when the token is not a common prefix keyword.
        return !matches!(
            t.text,
            "return"
                | "throw"
                | "yield"
                | "await"
                | "case"
                | "let"
                | "var"
                | "const"
                | "new"
                | "not"
                | "in"
                | "is"
                | "typeof"
                | "sizeof"
                | "delete"
                | "void"
                | "async"
                | "mut"
                | "ref"
        );
    }
    matches!(t.kind, Kind::Number | Kind::Literal) || matches!(t.text, ")" | "]")
}

fn operand_start(t: Token<'_>) -> bool {
    matches!(t.kind, Kind::Word | Kind::Number | Kind::Literal) || t.text == "("
}

fn binary(tokens: &[Token<'_>], index: usize) -> bool {
    let Some(left) = index.checked_sub(1).and_then(|i| tokens.get(i)) else {
        return false;
    };
    let Some(right) = tokens.get(index + 1) else {
        return false;
    };
    matches!(
        tokens[index].text,
        "+" | "-"
            | "*"
            | "/"
            | "//"
            | "%"
            | "=="
            | "!="
            | "==="
            | "!=="
            | "<="
            | ">="
            | "&&"
            | "||"
    ) && operand_end(*left)
        && operand_start(*right)
}

/// Only plain literal assignments are normalized in dynamic languages with
/// ambiguous command/operator syntax; do not infer whether 'puts -1' is
/// a call or arithmetic, or whether an identifier starts a command.
fn plain_assignment(lang: Lang, tokens: &[Token<'_>]) -> bool {
    if !matches!(lang, Lang::Ruby | Lang::Lua) {
        return false;
    }
    let mut ts = tokens;
    if ts.last().is_some_and(|t| t.text == ";") {
        ts = &ts[..ts.len() - 1];
    }
    if lang == Lang::Lua && ts.first().is_some_and(|t| t.text == "local") {
        ts = &ts[1..];
    }
    if ts.len() != 3 || ts[0].kind != Kind::Word || ts[1].text != "=" {
        return false;
    }
    matches!(ts[2].kind, Kind::Number | Kind::Literal)
        || matches!(ts[2].text, "true" | "false" | "nil")
}

/// Small, same-line grammar contexts whose layout rules differ from the
/// generic punctuation rules. Keep ambiguous and multiline cases unchanged
/// from the existing conservative formatter rather than infer a grammar.
fn context_gaps(lang: Lang, tokens: &[Token<'_>], outer_empty: bool) -> Vec<Option<&'static str>> {
    let atom = |token: Token<'_>| matches!(token.kind, Kind::Word | Kind::Number | Kind::Literal);
    if matches!(lang, Lang::JS | Lang::Java | Lang::CSharp) {
        if !tokens.iter().any(|t| t.text == "?") {
            return Vec::new();
        }
        let mut gaps = vec![None; tokens.len()];
        // Normalize only adjacent, simple conditional operands. Nullable
        // type markers, wildcard and optional-access tokens do not match.
        for (i, five) in tokens.windows(5).enumerate() {
            if atom(five[0])
                && operand_end(five[0])
                && five[1].text == "?"
                && atom(five[2])
                && five[3].text == ":"
                && atom(five[4])
            {
                gaps[i + 1..i + 5].fill(Some(" "));
            }
        }
        return gaps;
    }
    if lang != Lang::Python || !outer_empty || !tokens.iter().any(|t| matches!(t.text, "=" | ":")) {
        return Vec::new();
    }
    let mut gaps = vec![None; tokens.len()];
    // Track physical-line delimiters and comma-separated slots. The caller
    // already rejects an unbalanced document; do not guess across lines.
    let mut frames: Vec<(usize, usize)> = Vec::new();
    for (i, token) in tokens.iter().enumerate() {
        match token.text {
            "(" | "[" | "{" => frames.push((i, i + 1)),
            "," => {
                if let Some((_, slot)) = frames.last_mut() {
                    *slot = i + 1;
                }
            }
            "=" => {
                if let Some(&(open, slot)) = frames.last() {
                    // A bare name in a normal call/parameter slot has no
                    // spaces around '='. An annotated parameter is longer
                    // than one token and retains the ordinary spaced '='.
                    let callable =
                        open.checked_sub(1)
                            .and_then(|n| tokens.get(n))
                            .is_some_and(|t| {
                                t.kind == Kind::Word
                                    && !matches!(
                                        t.text,
                                        "if" | "elif"
                                            | "while"
                                            | "for"
                                            | "with"
                                            | "return"
                                            | "yield"
                                            | "assert"
                                            | "raise"
                                            | "except"
                                            | "in"
                                            | "is"
                                            | "not"
                                            | "and"
                                            | "or"
                                            | "lambda"
                                            | "match"
                                            | "case"
                                            | "await"
                                    )
                            });
                    if tokens[open].text == "("
                        && callable
                        && i == slot + 1
                        && tokens[slot].kind == Kind::Word
                        && tokens.get(i + 1).is_some_and(|n| n.kind != Kind::Comment)
                    {
                        gaps[i] = Some("");
                        gaps[i + 1] = Some("");
                    }
                }
            }
            ")" | "]" | "}" => {
                let Some((open, _)) = frames.pop() else { break };
                if closing(token.text) != Some(tokens[open].text) {
                    break;
                }
                // PEP8 simple slices: at most two colons, and each bound
                // is a single name/number or omitted. Complex bounds and
                // multidimensional slices keep the existing heuristic.
                if token.text == "]"
                    && i > open + 1
                    && i - open <= 6
                    && open
                        .checked_sub(1)
                        .and_then(|n| tokens.get(n))
                        .is_some_and(|t| operand_end(*t))
                {
                    let slice = &tokens[open + 1..i];
                    let mut colons = 0;
                    let mut bound = false;
                    let simple = slice.iter().all(|t| {
                        if t.text == ":" {
                            colons += 1;
                            bound = false;
                            colons <= 2
                        } else if !bound && matches!(t.kind, Kind::Word | Kind::Number) {
                            bound = true;
                            true
                        } else {
                            false
                        }
                    });
                    if simple && colons > 0 {
                        for (j, t) in slice.iter().enumerate() {
                            if t.text == ":" {
                                gaps[open + 1 + j] = Some("");
                                gaps[open + 2 + j] = Some("");
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }
    gaps
}

fn gap<'a>(lang: Lang, src: &'a str, tokens: &[Token<'a>], i: usize, simple: bool) -> &'a str {
    let left = tokens[i - 1];
    let right = tokens[i];
    let old = &src[left.end..right.start];
    let a = left.text;
    let b = right.text;

    // Do not alter a comment token or its exact gap from the preceding code.
    if right.kind == Kind::Comment {
        return old;
    }
    // PHP's member-access operator is not a return-type arrow. Preserve its
    // original adjacency (including unusual but accepted whitespace).
    if lang == Lang::Php && (a == "->" || b == "->") {
        return old;
    }
    if same_gap(lang) {
        return if old.is_empty() { "" } else { " " };
    }
    if matches!(lang, Lang::Ruby | Lang::Lua) && !simple {
        return old;
    }
    // Do not change adjacency around dots, generic/shift operators, postfix
    // increments, unary operators or other grammar-sensitive punctuation.
    if matches!(
        a,
        "." | ".."
            | "..."
            | "::"
            | "<"
            | ">"
            | "<<"
            | ">>"
            | "<<="
            | ">>="
            | "++"
            | "--"
            | "?"
            | "?."
            | "??"
            | "??="
            | "!"
            | "!!"
            | "&"
            | "|"
            | "^"
            | "~"
            | "**"
    ) || matches!(
        b,
        "." | ".."
            | "..."
            | "::"
            | "<"
            | ">"
            | "<<"
            | ">>"
            | "<<="
            | ">>="
            | "++"
            | "--"
            | "?"
            | "?."
            | "??"
            | "??="
            | "!"
            | "!!"
            | "&"
            | "|"
            | "^"
            | "~"
            | "**"
    ) {
        return old;
    }

    if matches!(b, "," | ";" | ")" | "]" | ":") || matches!(a, "(" | "[") {
        return "";
    }
    if a == "{" && b == "}" {
        return "";
    }
    if matches!(a, "," | ";" | ":" | "{") || b == "}" {
        return " ";
    }
    if braces(lang) && (b == "{" || a == "}" && matches!(b, "else" | "catch" | "finally")) {
        return " ";
    }
    if b == "("
        && matches!(
            a,
            "if" | "while" | "for" | "switch" | "catch" | "match" | "with"
        )
    {
        return " ";
    }
    if matches!(
        a,
        "=" | ":=" | "+=" | "-=" | "*=" | "/=" | "//=" | "%=" | "->" | "=>"
    ) || matches!(
        b,
        "=" | ":=" | "+=" | "-=" | "*=" | "/=" | "//=" | "%=" | "->" | "=>"
    ) || binary(tokens, i - 1)
        || binary(tokens, i)
    {
        return " ";
    }
    // Normalizing existing word separation never creates a new token or
    // changes juxtaposition. In indentation-sensitive code the leading
    // whitespace is handled separately and remains byte exact.
    if !old.is_empty()
        && matches!(left.kind, Kind::Word | Kind::Number | Kind::Literal)
        && matches!(right.kind, Kind::Word | Kind::Number | Kind::Literal)
    {
        return " ";
    }
    old
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ShellBlock {
    If { seen_else: bool },
    Loop,
}

struct ShellFrame {
    block: ShellBlock,
    has_body: bool,
}

fn shell_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    bytes
        .next()
        .is_some_and(|b| b == b'_' || b.is_ascii_alphabetic())
        && bytes.all(|b| b == b'_' || b.is_ascii_alphanumeric())
}

fn shell_assignment(body: &str) -> bool {
    let Some((name, value)) = body.split_once('=') else {
        return false;
    };
    shell_name(name)
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_./-".contains(&b))
}

/// Allow only a few plain, static simple-command spellings. Their entire
/// physical lines (indentation, arguments and horizontal gaps) are opaque.
/// This is not a general shell lexer, and never splits/rejoins arguments.
fn shell_command(body: &str) -> bool {
    let mut words = body.split([' ', '\t']).filter(|word| !word.is_empty());
    let Some(command) = words.next() else {
        return false;
    };
    match command {
        ":" | "true" | "false" => words.next().is_none(),
        "echo" | "printf" => words.all(|word| {
            word.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_./-%:+,".contains(&b))
        }),
        "break" | "continue" | "return" | "exit" => {
            words
                .next()
                .is_none_or(|arg| arg.bytes().all(|b| b.is_ascii_digit()))
                && words.next().is_none()
        }
        _ => false,
    }
}

/// Admit only a one-line literal word list, with all original header bytes
/// retained. No implicit positional arguments, arithmetic, interpolation,
/// quoting, globbing, expansion, compound commands or comment syntax.
fn shell_for_header(body: &str) -> bool {
    let Some(header) = body
        .strip_prefix("for ")
        .and_then(|s| s.strip_suffix("; do"))
    else {
        return false;
    };
    let Some((name, words)) = header.split_once(" in ") else {
        return false;
    };
    shell_name(name)
        && !words.is_empty()
        && !words.starts_with([' ', '\t'])
        && !words.ends_with([' ', '\t'])
        && words
            .split([' ', '\t'])
            .filter(|word| !word.is_empty())
            .all(|word| {
                word.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_./-".contains(&b))
            })
}

/// The narrow Bash formatter understands only whole-line literal assignments
/// and exact static control headers (if/elif/else/fi, while/until/do/done,
/// for NAME in literal words/do/done).
/// It changes leading indentation only on these recognized lines. Even the
/// small set of admitted static commands is retained byte-for-byte. Refuse
/// everything else, including shell expansions and complex command syntax.
fn format_bash(src: &str, options: &Options) -> Option<String> {
    // CR is an actual shell token on CRLF scripts, not just layout. No line
    // continuations are admitted, even in comment text.
    if newline(src)? != "\n" || src.contains('\\') {
        return None;
    }
    let mut out = String::with_capacity(src.len());
    let mut stack: Vec<ShellFrame> = Vec::new();
    for (line_number, line) in src.split('\n').enumerate() {
        if line_number > 0 {
            out.push('\n');
        }
        // The common postprocessor cannot trim trailing bytes of an opaque
        // command or comment. Decline a conflicting option rather than edit
        // an unproven boundary, including the literal-assignment subset.
        if options.trim_trailing_whitespace && line.ends_with([' ', '\t']) {
            return None;
        }
        let trimmed = line.trim_end_matches([' ', '\t']);
        let body = trimmed.trim_start_matches([' ', '\t']);
        let tail = &line[trimmed.len()..];
        let mut indent = stack.len();
        let mut opaque = false;
        match body {
            "" => opaque = true,
            _ if body.starts_with("#!") => {
                // Only unchanged, recognized Bash shebangs on the real first
                // physical line are admitted. No interpreter argument edits.
                if line_number != 0
                    || !src.contains('\n')
                    || !matches!(
                        line,
                        "#!/bin/bash" | "#!/usr/bin/bash" | "#!/usr/bin/env bash"
                    )
                {
                    return None;
                }
                opaque = true;
            }
            _ if body.starts_with('#') => {
                if !safe_comment(Lang::Bash, body) {
                    return None;
                }
                opaque = true;
            }
            _ if matches!(
                body,
                "if true; then"
                    | "if false; then"
                    | "if :; then"
                    | "while true; do"
                    | "while false; do"
                    | "while :; do"
                    | "until true; do"
                    | "until false; do"
                    | "until :; do"
            ) || shell_for_header(body) =>
            {
                if indent >= MAX_DEPTH {
                    return None;
                }
                if let Some(parent) = stack.last_mut() {
                    parent.has_body = true;
                }
                let block = if body.starts_with("if ") {
                    ShellBlock::If { seen_else: false }
                } else {
                    ShellBlock::Loop
                };
                stack.push(ShellFrame {
                    block,
                    has_body: false,
                });
            }
            "elif true; then" | "elif false; then" | "elif :; then" | "else" => {
                let current = stack.last_mut()?;
                if current.block != (ShellBlock::If { seen_else: false }) || !current.has_body {
                    return None;
                }
                current.block = ShellBlock::If {
                    seen_else: body == "else",
                };
                current.has_body = false;
                indent = indent.checked_sub(1)?;
            }
            "fi" | "done" => {
                let current = stack.pop()?;
                if !current.has_body
                    || !matches!(
                        (body, current.block),
                        ("fi", ShellBlock::If { .. }) | ("done", ShellBlock::Loop)
                    )
                {
                    return None;
                }
                indent = stack.len();
            }
            _ if shell_assignment(body) => {
                if let Some(current) = stack.last_mut() {
                    current.has_body = true;
                }
            }
            _ if shell_command(body) => {
                if let Some(current) = stack.last_mut() {
                    current.has_body = true;
                }
                opaque = true;
            }
            _ => return None,
        }
        if opaque {
            out.push_str(line);
        } else {
            out.push_str(&options.indent(indent)?);
            out.push_str(body);
            out.push_str(tail);
        }
        if out.len() > MAX_BYTES {
            return None;
        }
    }
    stack.is_empty().then_some(out)
}

pub(super) fn format(lang: Lang, src: &str, options: &Options) -> Option<String> {
    if !supported(lang) || src.len() > MAX_BYTES {
        return None;
    }
    if lang == Lang::Bash {
        return format_bash(src, options);
    }
    let eol = newline(src)?;
    if lang == Lang::Php {
        // No leading HTML/BOM/shebang, short tags or code on the opener
        // line: preserve one exact pure PHP opening-tag line and its
        // separator. Never edit template content outside PHP.
        let (opening, _) = src.split_once(eol)?;
        if opening.trim_end_matches([' ', '\t']) != "<?php" {
            return None;
        }
    }
    let mut out = String::with_capacity(src.len());
    let mut stack = Vec::new();
    let mut comment_depth = 0;
    for (line_number, line) in src.split(eol).enumerate() {
        if line_number > 0 {
            out.push_str(eol);
        }
        if lang == Lang::Php && line_number == 0 {
            out.push_str(line);
            continue;
        }
        if comment_depth != 0
            || block_comments(lang) && line.trim_start_matches([' ', '\t']).starts_with("/*")
        {
            block_comment_line(lang, line, &mut comment_depth, options)?;
            out.push_str(line);
            if out.len() > MAX_BYTES {
                return None;
            }
            continue;
        }
        let tokens = lex(lang, line)?;
        // Global option postprocessing is not allowed to rewrite the
        // comment body. If the client requests conflicting trailing-space
        // trimming, decline rather than silently alter its comment bytes.
        if options.trim_trailing_whitespace
            && tokens
                .last()
                .is_some_and(|t| t.kind == Kind::Comment && t.text.ends_with([' ', '\t']))
        {
            return None;
        }
        if tokens.first().is_some_and(|t| t.kind == Kind::Comment) {
            // A pure comment line is already opaque and keeps its exact
            // physical indentation, including documentation comment layout.
            out.push_str(line);
            if out.len() > MAX_BYTES {
                return None;
            }
            continue;
        }
        if tokens.is_empty() {
            out.push_str(line);
            if out.len() > MAX_BYTES {
                return None;
            }
            continue;
        }
        let simple = plain_assignment(lang, &tokens);
        let mut formatted = String::with_capacity(line.len());
        let lead = &line[..tokens[0].start];
        if braces(lang) && (stack.is_empty() || stack.last() == Some(&"{")) {
            let depth = stack.iter().filter(|&&x| x == "{").count();
            let leading_closers = tokens.iter().take_while(|t| t.text == "}").count();
            formatted.push_str(&options.indent(depth.checked_sub(leading_closers)?)?);
        } else {
            // Python physical indentation, and all continuation indentation,
            // remain unchanged, including tabs and nonuniform indent widths.
            formatted.push_str(lead);
        }
        formatted.push_str(tokens[0].text);
        let contextual = context_gaps(lang, &tokens, stack.is_empty());
        for i in 1..tokens.len() {
            formatted.push_str(
                contextual
                    .get(i)
                    .copied()
                    .flatten()
                    .unwrap_or_else(|| gap(lang, line, &tokens, i, simple)),
            );
            formatted.push_str(tokens[i].text);
        }
        formatted.push_str(&line[tokens.last()?.end..]);

        // Re-tokenize independently. If any token boundaries/spellings
        // change, decline the entire edit, including earlier safe lines.
        let after = lex(lang, &formatted)?;
        if !after
            .iter()
            .map(|t| (t.kind, t.text))
            .eq(tokens.iter().map(|t| (t.kind, t.text)))
        {
            return None;
        }
        for token in &tokens {
            if token.kind != Kind::Comment {
                push_delimiter(token.text, &mut stack)?;
            }
        }
        out.push_str(&formatted);
        if out.len() > MAX_BYTES {
            return None;
        }
    }
    (stack.is_empty() && comment_depth == 0).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options() -> Options {
        Options {
            tab_size: 2,
            insert_spaces: true,
            trim_trailing_whitespace: false,
            insert_final_newline: false,
            trim_final_newlines: false,
        }
    }

    fn check(lang: Lang, text: &str, expected: &str) {
        let original = super::super::format(lang, text, &options()).expect("supported subset");
        assert_eq!(original, expected);
        assert_eq!(
            super::super::format(lang, &original, &options()).as_deref(),
            Some(expected)
        );
        // No physical line-break deletion/insertion by the default formatter.
        assert_eq!(text.matches('\n').count(), expected.matches('\n').count());
    }

    #[test]
    fn brace_layout_and_inline_spacing() {
        check(
            Lang::Rust,
            "fn f(){\nlet x=1+2;\nif x==3{\nreturn;\n}\n}",
            "fn f() {\n  let x = 1 + 2;\n  if x == 3 {\n    return;\n  }\n}",
        );
        check(
            Lang::Java,
            "class T {\r\nint f(){return 1;}\r\n}\r\n",
            "class T {\r\n  int f() { return 1; }\r\n}\r\n",
        );
        check(
            Lang::Go,
            "func f(){\nx:=1\nreturn\n}",
            "func f() {\n  x := 1\n  return\n}",
        );
        check(
            Lang::JS,
            "function f(){\nconst s=\"植物🌱\";\nreturn\ns;\n}",
            "function f() {\n  const s = \"植物🌱\";\n  return\n  s;\n}",
        );
        check(
            Lang::CSharp,
            "class T{\nint x=1;\n}",
            "class T {\n  int x = 1;\n}",
        );
        check(
            Lang::Kotlin,
            "fun f(){\nval x=1\n}",
            "fun f() {\n  val x = 1\n}",
        );
    }

    #[test]
    fn simple_conditional_spacing_keeps_nullable_and_optional_access_contexts() {
        check(
            Lang::JS,
            "const x=a?b:c;\nconst y=a?.name ?? b;",
            "const x = a ? b : c;\nconst y = a?.name ?? b;",
        );
        check(
            Lang::Java,
            "int x=a?b:c;\nList<?> values;",
            "int x = a ? b : c;\nList<?> values;",
        );
        check(
            Lang::CSharp,
            "int x=a?b:c;\nint? value=null;",
            "int x = a ? b : c;\nint? value = null;",
        );
    }

    #[test]
    fn normal_python_keyword_defaults_and_simple_slices_have_distinct_spacing() {
        check(Lang::Python,
            "def f(x = 1, y:int=2):\n    return x + y\nprint(value, end = \"\")\nx=1\nitems = values[lo : hi : step]\nhead = values[: 2]\ntail = values[1 :]\nrest = values[:: -1]\nobj={\"x\":1}",
            "def f(x=1, y: int = 2):\n    return x + y\nprint(value, end=\"\")\nx = 1\nitems = values[lo:hi:step]\nhead = values[:2]\ntail = values[1:]\nrest = values[:: -1]\nobj = { \"x\": 1 }");
    }

    #[test]
    fn preserve_macro_stringization_and_swift_operator_fixity() {
        check(
            Lang::C,
            "int f(){\nint   x=MACRO(a+b);\nreturn x;\n}",
            "int f(){\n  int x=MACRO(a+b);\n  return x;\n}",
        );
        check(
            Lang::Cpp,
            "int f(){\nint   x=MACRO(a +b);\nreturn x;\n}",
            "int f(){\n  int x=MACRO(a +b);\n  return x;\n}",
        );
        check(
            Lang::Swift,
            "func f(){\nlet   x=1+2\nlet y = -2\n}",
            "func f(){\n  let x=1+2\n  let y = -2\n}",
        );
    }

    #[test]
    fn indentation_and_dynamic_operator_ambiguity() {
        check(
            Lang::Python,
            "def f():\n\tif True:\n\t\tvalue=2//1\n\t\treturn value",
            "def f():\n\tif True:\n\t\tvalue = 2 // 1\n\t\treturn value",
        );
        check(
            Lang::Ruby,
            "x=1\nputs -1\nx  =  foo bar",
            "x = 1\nputs -1\nx  =  foo bar",
        );
        check(Lang::Lua, "local x=1\nreturn x", "local x = 1\nreturn x");
        check(
            Lang::JS,
            "let a=1 .toString();\na + +b;\nreturn\na;",
            "let a = 1 .toString();\na + +b;\nreturn\na;",
        );
        check(Lang::Rust, "let x=2/1;", "let x = 2 / 1;");
    }

    #[test]
    fn rust_go_plain_fixed_escapes_keep_literal_bytes_and_layout() {
        check(
            Lang::Rust,
            r#"fn f()->String{
let s="line\nsecond\r\t\\\"quoted\" 😀  ";
s.to_string()
}
"#,
            r#"fn f() -> String {
  let s = "line\nsecond\r\t\\\"quoted\" 😀  ";
  s.to_string()
}
"#,
        );
        check(
            Lang::Go,
            r#"package p
func f()string{
s:="line\nsecond\r\t\\\"quoted\" 😀  "
return s
}
"#,
            r#"package p
func f()string {
  s := "line\nsecond\r\t\\\"quoted\" 😀  "
  return s
}
"#,
        );
        // Even backslash run before the closing quote and odd run before
        // an embedded quote must not consume the following code/comment.
        for lang in [Lang::Rust, Lang::Go] {
            check(
                lang,
                r#"x="end\\"; y="\\\"hi\"";  // 😀 text }"#,
                r#"x = "end\\"; y = "\\\"hi\"";  // 😀 text }"#,
            );
        }
        let src = "fn f(){\r\nlet s=\"😀\\n  \";  \r\n}\r\n";
        let trim = Options {
            trim_trailing_whitespace: true,
            ..options()
        };
        assert_eq!(
            super::super::format(Lang::Rust, src, &trim).as_deref(),
            Some("fn f() {\r\n  let s = \"😀\\n  \";\r\n}\r\n")
        );
        let line_start = src.find("let s=").unwrap();
        let line_end = src[line_start..].find("\r\n").unwrap() + line_start;
        assert_eq!(
            super::super::format_range(Lang::Rust, src, &trim, line_start..line_end).as_deref(),
            Some("  let s = \"😀\\n  \";")
        );
        // A partial range can't silently absorb indentation/spacing edits.
        assert!(
            super::super::format_range(Lang::Rust, src, &options(), line_start + 4..line_end)
                .is_none()
        );
        assert!(super::super::format(Lang::Go, r#"x="line\n"; // keep  "#, &trim).is_none());
    }

    #[test]
    fn fixed_escape_formatter_refuses_unproved_literals_and_other_dialects() {
        for lang in [Lang::Rust, Lang::Go] {
            for text in [
                r#"x="unknown\q";"#,
                r#"x="nul\0";"#,
                r#"x="hex\x41";"#,
                r#"x="unicode\u{41}";"#,
                r#"x="unterminated\""#,
                "x=\"line\\\nnext\";",
                "x=\"line\nnext\";",
                r#"x=r"raw\n";"#,
                r#"x=b"byte\n";"#,
                r#"x="first\n"suffix;"#,
                "x=\"line\\n\";\r\ny=1;\n",
            ] {
                assert!(
                    format(lang, text, &options()).is_none(),
                    "{lang:?}: {text:?}"
                );
            }
        }
        for lang in [
            Lang::Java,
            Lang::CSharp,
            Lang::C,
            Lang::Cpp,
            Lang::JS,
            Lang::Python,
            Lang::Kotlin,
            Lang::Swift,
            Lang::Ruby,
            Lang::Lua,
        ] {
            assert!(
                format(lang, r#"x="line\n";"#, &options()).is_none(),
                "{lang:?}"
            );
        }
        assert!(format(Lang::Go, r#"x='\n';"#, &options()).is_none());
        assert!(format(Lang::Rust, r#"let x='a';"#, &options()).is_none());
        assert!(format(Lang::Go, "x=`raw\\n`", &options()).is_none());
    }

    #[test]
    fn numeric_exponents_keep_their_internal_signs() {
        check(
            Lang::JS,
            "let x=1.e+2; let y=.1e-2;",
            "let x = 1.e+2; let y = .1e-2;",
        );
        check(
            Lang::Java,
            "double x=0x1.p+2; double y=0x1.ap-2;",
            "double x = 0x1.p+2; double y = 0x1.ap-2;",
        );
        check(
            Lang::Go,
            "x:=0x1p+2\ny:=0x1.fp-2\nz:=1.e+2i",
            "x := 0x1p+2\ny := 0x1.fp-2\nz := 1.e+2i",
        );
        check(Lang::Python, "x=1.e+2\ny=.1e-2", "x = 1.e+2\ny = .1e-2");
        // An e in a hexadecimal integer is a digit, not an exponent.
        check(Lang::Java, "int x=0x1e+2;", "int x = 0x1e + 2;");
    }

    #[test]
    fn preserve_line_comment_content_indent_gap_and_brace_state() {
        check(
            Lang::Rust,
            "fn f(){  // } { 🌱  \n    /// docs    \nlet x=1;  // ) ]\n}",
            "fn f() {  // } { 🌱  \n    /// docs    \n  let x = 1;  // ) ]\n}",
        );
        check(
            Lang::Python,
            "# coding: utf-8\r\ndef f():\r\n\t# ( { 🌱  \r\n\tx=1  # type: ignore\r\n",
            "# coding: utf-8\r\ndef f():\r\n\t# ( { 🌱  \r\n\tx = 1  # type: ignore\r\n",
        );
        check(
            Lang::JS,
            "const s=\"// literal\";// comment \" }",
            "const s = \"// literal\";// comment \" }",
        );
        check(
            Lang::C,
            "int f(){ // comment\nint   x=MACRO(a+b);  // text\nreturn x;\n}",
            "int f(){ // comment\n  int x=MACRO(a+b);  // text\n  return x;\n}",
        );
        check(Lang::Cpp, "int   x=1;  // comment", "int x=1;  // comment");
        check(
            Lang::Java,
            "int x=1;  // comment {",
            "int x = 1;  // comment {",
        );
        check(Lang::CSharp, "int x=1; // comment", "int x = 1; // comment");
        check(Lang::Go, "x:=1 // comment", "x := 1 // comment");
        check(Lang::Kotlin, "val x=1 // comment", "val x = 1 // comment");
        check(Lang::Swift, "let   x=1 // comment", "let x=1 // comment");
        check(Lang::JS, "  // 🌱    ", "  // 🌱    ");
        check(Lang::Python, "\t# just a comment  ", "\t# just a comment  ");
    }

    #[test]
    fn refuse_conflicting_trailing_comment_trim_and_unsafe_directives() {
        let o = Options {
            trim_trailing_whitespace: true,
            ..options()
        };
        assert!(super::super::format(Lang::Rust, "let x=1; // keep  ", &o).is_none());
        assert!(super::super::format(Lang::Python, "x=1 # keep\t", &o).is_none());
        assert!(super::super::format(Lang::Rust, "  // keep  \nlet x=1;", &o).is_none());
        assert_eq!(
            super::super::format(Lang::Rust, "let x=1; // keep", &o).as_deref(),
            Some("let x = 1; // keep")
        );
        let cases = [
            (Lang::C, "int x=1; // escaped\\\nint y=2;"),
            (Lang::Cpp, "int x=1; // escaped??/\nint y=2;"),
            (Lang::Java, "int x=1; // \\u000a int y=2;"),
            (Lang::JS, "x=1 // text\u{2028}y=2"),
            (Lang::CSharp, "x=1; // text\u{0085}y=2;"),
            (Lang::Swift, "let x=1 // text\u{2029}let y=2"),
            (Lang::Rust, "let x=1; // trailing\\  \nlet y=2;"),
            (Lang::Python, "#!/usr/bin/env python3\nx=1"),
            (Lang::JS, "#!/usr/bin/env node\nx=1"),
            (Lang::Go, "//go:build windows\n\nx:=1"),
            (Lang::Go, "// +build linux\n\nx:=1"),
            (Lang::Go, "//line other.go:10\nx:=1"),
            (Lang::Go, "//line\tother.go:10\nx:=1"),
            (Lang::JS, "//# sourceMappingURL=map.js\nx=1"),
            (Lang::C, "// clang-format off\nint   x=1;"),
            (Lang::Python, "# fmt: off\nx=1"),
            (Lang::Python, "# fmt:\toff\nx=1"),
            (Lang::JS, "// prettier-ignore\nx=1"),
            (Lang::Rust, "let x=1; /* keep */"),
            (Lang::Ruby, "x=1 # keep"),
            (Lang::Lua, "x=1 -- keep"),
            (Lang::Swift, "let regex = /a  b/"),
            (Lang::Swift, "let regex = /[a  b]/"),
            (Lang::Swift, "let regex = /a  b/ // trailing"),
        ];
        for (lang, text) in cases {
            for o in [options(), o] {
                assert!(
                    super::super::format(lang, text, &o).is_none(),
                    "must refuse {lang:?}: {text:?}"
                );
            }
        }
    }

    #[test]
    fn php_pure_source_layout_and_member_adjacency() {
        check(
            Lang::Php,
            "<?php\nfunction add($a,$b){\nreturn $a+$b;\n}",
            "<?php\nfunction add($a, $b) {\n  return $a + $b;\n}",
        );
        check(
            Lang::Php,
            "<?php\r\n# 植物🌱  \r\n$x=1;  // comment }\r\n$y=$obj->value;\r\n$z=Foo::VALUE;",
            "<?php\r\n# 植物🌱  \r\n$x = 1;  // comment }\r\n$y = $obj->value;\r\n$z = Foo::VALUE;",
        );
        check(
            Lang::Php,
            "<?php\n$x=[1=>2,3=>4];\n$y=__LINE__;\n$z=2/1;",
            "<?php\n$x = [1 => 2, 3 => 4];\n$y = __LINE__;\n$z = 2 / 1;",
        );
    }

    #[test]
    fn php_never_edits_template_data_dynamic_literals_or_ambiguous_receivers() {
        let cases = [
            "$x=1;",
            "<?php",
            "<?php $x=1;",
            " <?php\n$x=1;",
            "\u{feff}<?php\n$x=1;",
            "<?PHP\n$x=1;",
            "<?=1?>",
            "<?xml\n$x=1;",
            "<?php\n$x=1;\n?>text",
            "<?php\n$x=1;\n// ?> text",
            "<?php\n$x=1;\n# ?> text",
            "<?php\n// <?php\n$x=1;",
            "<?php\n$x=1;\n<?php\n$y=2;",
            "<?php\n$x=<<<EOS\n$y=1;\nEOS;",
            "<?php\n$x=<<<'EOS'\n$y=1;\nEOS;",
            "<?php\n$x=\"interpolated $y\";",
            "<?php\n$x=\x60echo 1\x60;",
            "<?php\n$$x=1;",
            "<?php\n$ {x}=1;",
            "<?php\n$é=1;",
            "<?php\n$xé=1;",
            "<?php\n$x{0}=1;",
            "<?php\n$x[0]{1}=2;",
            "<?php\n$obj->{value}=1;",
            "<?php\n#[Attr]\nfunction f(){}",
            "<?php\n__halt_compiler();\n$x=1;",
            "<?php\n__HaLt_CoMpIlEr();\n$x=1;",
            "<?php\nuse Foo\\Bar;",
            "<?php\n$x=1; /* comment */",
            "<?php\n$x=$a??1;",
        ];
        for text in cases {
            assert!(
                super::super::format(Lang::Php, text, &options()).is_none(),
                "must refuse {text:?}"
            );
        }
        let o = Options {
            trim_trailing_whitespace: true,
            ..options()
        };
        assert!(super::super::format(Lang::Php, "<?php\n$x=1; // keep  ", &o).is_none());
    }

    #[test]
    fn php_closed_single_quote_literals_preserve_exact_bytes() {
        check(
            Lang::Php,
            r#"<?php
$x='plain  text';
$y='it\'s \\ okay';
$z='\n \q $name ${value} {not interpolated}';
$a=['a  b'=>'value', 'x'=>''];
"#,
            r#"<?php
$x = 'plain  text';
$y = 'it\'s \\ okay';
$z = '\n \q $name ${value} {not interpolated}';
$a = ['a  b' => 'value', 'x' => ''];
"#,
        );
        check(
            Lang::Php,
            "<?php\r\n$x='😀  日本語\t  ';\r\n",
            "<?php\r\n$x = '😀  日本語\t  ';\r\n",
        );
        check(
            Lang::Php,
            "<?php\n$x='one'.'two';\n$x.='three';\n",
            "<?php\n$x = 'one'.'two';\n$x.= 'three';\n",
        );
        check(
            Lang::Php,
            r#"<?php
$x='backslash\\';
$y='odd\\\'quote';
"#,
            r#"<?php
$x = 'backslash\\';
$y = 'odd\\\'quote';
"#,
        );
        for text in [
            "<?php\n$x='unterminated;",
            "<?php\n$x='escape\\';",
            "<?php\n$x='first\nsecond';",
            "<?php\n$x='plain'; ?>",
            "<?php\n$x='?>';",
            "<?php\n$x='<?php';",
            "<?php\n$x='<<<';",
            "<?php\n$x='__halt_compiler';",
            "<?php\n$x=b'prefix';",
            "<?php\n$x=\"$value\";",
            "<?php\n$x=<<<'EOS'\nhello\nEOS;",
            "<?php\n$x='first'\u{0000};",
        ] {
            assert!(format(Lang::Php, text, &options()).is_none(), "{text:?}");
        }
        assert_eq!(
            super::super::format(
                Lang::Php,
                "<?php\n$x='text  ';  \n",
                &Options {
                    trim_trailing_whitespace: true,
                    ..options()
                },
            )
            .as_deref(),
            Some("<?php\n$x = 'text  ';\n"),
        );
    }

    #[test]
    fn php_plain_double_quote_literals_preserve_exact_bytes() {
        check(
            Lang::Php,
            r#"<?php
$x="plain  text";
$y="one"."two";
$z=["a  b"=>"c",""=>"🌱"];
"#,
            r#"<?php
$x = "plain  text";
$y = "one"."two";
$z = ["a  b" => "c", "" => "🌱"];
"#,
        );
        check(
            Lang::Php,
            "<?php\r\n$x=\"日本語\t  \";\r\n",
            "<?php\r\n$x = \"日本語\t  \";\r\n",
        );
        for text in [
            "<?php\n$x=\"$value\";",
            "<?php\n$x=\"{$value}\";",
            "<?php\n$x=\"escaped\\n\";",
            "<?php\n$x=\"escaped\\\"quote\";",
            "<?php\n$x=\"line\nnext\";",
            "<?php\n$x=\"unterminated;",
            "<?php\n$x=b\"prefix\";",
            "<?php\n$x=\"a\"suffix;",
            "<?php\n$x=\"?>\";",
            "<?php\n$x=\"a\u{2028}b\";",
            "<?php\n$x=\"a\u{0001}b\";",
        ] {
            assert!(format(Lang::Php, text, &options()).is_none(), "{text:?}");
        }
    }

    #[test]
    fn shell_static_blocks_preserve_command_lines_and_assignment_values() {
        check(
            Lang::Bash,
            "#!/bin/bash\n  TOP=one\n if true; then\nX=2\n echo  hello\n while false; do\n        Y=3\n    done\n else\n  Z=4\n fi\n",
            "#!/bin/bash\nTOP=one\nif true; then\n  X=2\n echo  hello\n  while false; do\n    Y=3\n  done\nelse\n  Z=4\nfi\n",
        );
        check(
            Lang::Bash,
            "if false; then\n: \n  elif :; then\nX=/tmp/item-name\n  else\n true\nfi",
            "if false; then\n: \nelif :; then\n  X=/tmp/item-name\nelse\n true\nfi",
        );
        check(
            Lang::Bash,
            "  EMPTY=\n\tWORD=ab_cd-1",
            "EMPTY=\nWORD=ab_cd-1",
        );
        check(Lang::Bash, "echo  hello   world", "echo  hello   world");
    }

    #[test]
    fn shell_literal_for_lists_preserve_header_words_and_nesting() {
        check(
            Lang::Bash,
            "  for item in one  two\tthree; do  \nX=1\n echo  hello\n  done\n",
            "for item in one  two\tthree; do  \n  X=1\n echo  hello\ndone\n",
        );
        check(
            Lang::Bash,
            "if true; then\nfor _i in one ./two -three; do\nwhile false; do\nY=2\ndone\n# opaque\ndone\nelse\nX=3\nfi",
            "if true; then\n  for _i in one ./two -three; do\n    while false; do\n      Y=2\n    done\n# opaque\n  done\nelse\n  X=3\nfi",
        );
        check(
            Lang::Bash,
            "for name in do done if; do\nfor inner in a b; do\n  :\ndone\ndone",
            "for name in do done if; do\n  for inner in a b; do\n  :\n  done\ndone",
        );
        let tabs = Options {
            insert_spaces: false,
            ..options()
        };
        assert_eq!(
            format(Lang::Bash, "for x in a; do\nX=1\ndone", &tabs).as_deref(),
            Some("for x in a; do\n\tX=1\ndone"),
        );
    }

    #[test]
    fn shell_rejects_every_unproven_command_argument_or_syntax_boundary() {
        let cases = [
            "#!/bin/bash -e\nX=1",
            " #!/bin/bash\nX=1",
            "#!/bin/bash",
            "X=1\r\nY=2\r\n",
            "echo \"$x\"",
            "echo $x",
            "echo foo\\ bar",
            "X=~/data",
            "X=one two",
            "X='literal'",
            "X=$(echo one)",
            "X=\x60echo one\x60",
            "X=(a b)",
            "X=1 Y=2",
            "X=1; Y=2",
            "echo one # inline",
            "cat <<EOF\nX=1\nEOF",
            "cat <<<word",
            "echo one\\\n two",
            "echo one | echo two",
            "echo one 2>file",
            "echo foo*",
            "eval echo",
            "source thing",
            "if [[ x = x ]]; then\nX=1\nfi",
            "if true ; then\nX=1\nfi",
            "if true; then\n# no list\nfi",
            "if true; then\nX=1\nelse\nY=2\nelif true; then\nZ=3\nfi",
            "while false; do\nX=1\nfi",
            "for x; do\nX=1\ndone",
            "for x in ; do\nX=1\ndone",
            "for x in one two;do\nX=1\ndone",
            "for x in one two\ndo\nX=1\ndone",
            "for x in $words; do\nX=1\ndone",
            "for x in *.txt; do\nX=1\ndone",
            "for x in 'one two'; do\nX=1\ndone",
            "for x in \"literal\"; do\nX=1\ndone",
            "for x in {1,2}; do\nX=1\ndone",
            "for x in ~/dir; do\nX=1\ndone",
            "for x in $(echo one); do\nX=1\ndone",
            "for x in a #comment; do\nX=1\ndone",
            "for x in a; do echo one; done",
            "for x in one; do\n# missing body\ndone",
            "for x in one; do\nX=1\nfi",
            "for x in one; do\nX=1",
            "for ((i=1;i<2;i++)); do\nX=1\ndone",
            "for 1x in one; do\nX=1\ndone",
            "for x in 一; do\nX=1\ndone",
            "case foo in\nfoo) X=1;;\nesac",
            "f() {\nX=1\n}",
            "# fmt: off\nX=1",
        ];
        for text in cases {
            assert!(
                super::super::format(Lang::Bash, text, &options()).is_none(),
                "must refuse {text:?}"
            );
        }
        let o = Options {
            trim_trailing_whitespace: true,
            ..options()
        };
        assert!(super::super::format(Lang::Bash, "echo hello  ", &o).is_none());
        assert!(super::super::format(Lang::Bash, "X=1  ", &o).is_none());
        let deep = format!(
            "{}X=1\n{}",
            "if true; then\n".repeat(MAX_DEPTH + 1),
            "fi\n".repeat(MAX_DEPTH + 1)
        );
        assert!(super::super::format(Lang::Bash, &deep, &options()).is_none());
    }

    #[test]
    fn refuse_ambiguous_literal_comment_and_macro_documents() {
        let o = Options {
            trim_trailing_whitespace: true,
            insert_final_newline: true,
            ..options()
        };
        let unsafe_cases = [
            (Lang::Rust, "some_macro!(a+b);"),
            (Lang::Rust, "let raw = r\"raw\";"),
            (Lang::Rust, "fn f() { /* keep */\nlet x=1;\n}"),
            (Lang::C, "#define F(x) x + 1\\\n +2"),
            (Lang::C, "int x=1??/\n+2;"),
            (Lang::C, "char s[]=\"abc??/\";"),
            (Lang::Cpp, "auto s = R\"(foo)\";"),
            (Lang::Java, "String s=\"\"\"\nfoo=1  \n\"\"\";"),
            (Lang::CSharp, "string s=$\"{x}\";"),
            (Lang::Swift, "let s=\"\\(x)\""),
            (Lang::Kotlin, "val s=\"$x\""),
            (Lang::Go, "s := `raw\nfoo  \n`"),
            (Lang::JS, "const r=/[abc]/;"),
            (Lang::JS, "const s=`foo  \nbar`;"),
            (Lang::Python, "s='''\nfoo=1  \n'''"),
            (Lang::Python, "s=f'{x}'"),
            (Lang::Python, "x=1 + \\\n 2"),
            (Lang::Ruby, "s=%q{\nfoo=1  \n}"),
            (Lang::Ruby, "s=<<~EOS\nfoo=1  \nEOS"),
            (Lang::Ruby, "=begin\nfoo=1  \n=end"),
            (Lang::Ruby, "__END__  \nfoo=1  "),
            (Lang::Ruby, "x=? \n"),
            (Lang::Lua, "s=[[\nfoo=1  \n]]"),
            (Lang::Lua, "s=[===[\nfoo=1  \n]===]"),
            (Lang::Lua, "--[=[\nfoo=1  \n]=]"),
            (Lang::Rust, "fn f(){\nlet x=1;"),
            (Lang::Rust, "let x=(1];"),
        ];
        for (lang, text) in unsafe_cases {
            assert!(
                super::super::format(lang, text, &o).is_none(),
                "must refuse {lang:?}: {text:?}"
            );
        }
    }

    #[test]
    fn dedicated_block_comment_lines_are_opaque() {
        for lang in [
            Lang::Rust,
            Lang::C,
            Lang::Cpp,
            Lang::Java,
            Lang::CSharp,
            Lang::Go,
            Lang::Kotlin,
        ] {
            // Brace text, delimiters, quotes, astral Unicode, indentation
            // and trailing space are all retained exactly.
            let text =
                "f() {\r\n\t  /** docs 😀 {\r\n\t* string=1; }  \r\n\t*/  \r\n\t  /*x*/\r\n}\r\n";
            let expected = text;
            check(lang, text, expected);
            assert!(super::super::format(
                lang,
                text,
                &Options {
                    trim_trailing_whitespace: true,
                    ..options()
                },
            )
            .is_none());
        }
        check(
            Lang::Rust,
            "fn f(){\n  /* outer\n   /* nested } */\n  still comment\n */\nlet x=1;\n}\n",
            "fn f() {\n  /* outer\n   /* nested } */\n  still comment\n */\n  let x = 1;\n}\n",
        );
        check(
            Lang::Kotlin,
            "fun f(){\n/*a /* nested */ b*/\nval x=1;\n}",
            "fun f() {\n/*a /* nested */ b*/\n  val x = 1;\n}",
        );
        check(
            Lang::C,
            "int f() {\n /*doc\n  * text\n  */\nreturn 1;\n}",
            "int f() {\n /*doc\n  * text\n  */\n  return 1;\n}",
        );
    }

    #[test]
    fn block_comments_refuse_ambiguous_or_malformed_text() {
        for (lang, text) in [
            (Lang::Rust, "fn f(){\n/* not closed\nlet x=1;\n}"),
            (Lang::Rust, "/* nested /* unclosed */"),
            (Lang::Rust, "/* x */ let x=1;"),
            (Lang::Rust, "let x=1; /* inline */"),
            (Lang::Rust, "/* a\n */ /*b*/"),
            (Lang::Rust, "/* fmt: off\n */\nlet x=1;"),
            (Lang::C, "/* nested /* x */ */\nint x=1;"),
            (Lang::Cpp, "/* x??/\n y */\nint x=1;"),
            (Lang::C, "/* x\\\n */\nint x=1;"),
            (Lang::C, "int x=1;\\\n/* y */"),
            (Lang::Java, "/* \\u002a/\n */\nint x=1;"),
            (Lang::Go, "/*line generated.go:1*/\npackage p"),
            (Lang::Go, "/* a\n */ const x=1"),
            (Lang::JS, "/* x */\nconst x=1;"),
            (Lang::Swift, "/* x */\nlet x=1"),
            (Lang::Rust, "/*x\r\n */\nlet x=1;"),
        ] {
            assert!(
                super::super::format(lang, text, &options()).is_none(),
                "must refuse {lang:?}: {text:?}"
            );
        }
        let deep = "/*".repeat(MAX_DEPTH + 1) + &"*/".repeat(MAX_DEPTH + 1);
        assert!(format(Lang::Rust, &deep, &options()).is_none());
    }

    #[test]
    fn bounds_and_tab_indentation() {
        let deep = format!("{}{}", "{".repeat(MAX_DEPTH + 1), "}".repeat(MAX_DEPTH + 1));
        assert!(format(Lang::Rust, &deep, &options()).is_none());
        let many = ";".repeat(MAX_LINE_TOKENS + 1);
        assert!(format(Lang::Rust, &many, &options()).is_none());
        let o = Options {
            insert_spaces: false,
            ..options()
        };
        assert_eq!(
            format(Lang::Rust, "fn f(){\nlet x=1;\n}", &o).as_deref(),
            Some("fn f() {\n\tlet x = 1;\n}")
        );
    }
}
