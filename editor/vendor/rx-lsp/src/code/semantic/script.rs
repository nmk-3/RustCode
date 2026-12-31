//! Local formal-parameter diagnostics for a small provable subset of dynamic
//! language grammars. These are declaration errors, not speculative runtime
//! type errors. Unrecognized signatures (including destructuring and most
//! interpolated/default-expression syntax) are deliberately left alone.
use crate::{
    code::{
        keywords,
        model::{File, Kind, ScopeKind, Span, Tk, NONE},
    },
    scan::Lang,
};
use std::{collections::HashSet, ops::Range};

const MAX_DIAGNOSTICS: usize = 20;
const MAX_SIGNATURE_TOKENS: usize = 512;
const MAX_SIGNATURE_BYTES: u32 = 16 * 1024;

struct View<'a> {
    file: &'a File,
    src: &'a str,
}

impl<'a> View<'a> {
    fn text(&self, i: usize) -> &'a str {
        self.file.text(self.src, i)
    }

    fn kind(&self, i: usize) -> Option<Tk> {
        self.file.tokens.get(i).map(|t| t.kind)
    }

    fn is(&self, i: usize, word: &str) -> bool {
        self.kind(i).is_some_and(|k| k != Tk::Str) && self.text(i) == word
    }

    fn named(&self, i: usize, dollar: bool) -> bool {
        let raw = self.text(i);
        self.kind(i) == Some(Tk::Ident)
            && identifier(raw, dollar)
            && !keywords(self.file.lang).contains(&raw)
    }

    fn gap(&self, a: usize, b: usize) -> Option<&'a str> {
        let start = self.file.tokens.get(a)?.end as usize;
        let end = self.file.tokens.get(b)?.start as usize;
        self.src.get(start..end)
    }

    /// Only exact reciprocal bracket matches are accepted.
    fn close(&self, open: usize, left: &str, right: &str) -> Option<usize> {
        if !self.is(open, left) {
            return None;
        }
        let close = *self.file.mate.get(open)?;
        if close == NONE {
            return None;
        }
        let close = close as usize;
        (close > open && self.is(close, right) && self.file.mate.get(close) == Some(&(open as u32)))
            .then_some(close)
    }

    fn span(&self, i: usize) -> Span {
        let t = self.file.tokens[i];
        (t.start, t.end)
    }

    /// A keyword such as Python or Ruby `def` at a physical line's start,
    /// rather than an identifier recovered from a string or member access.
    fn leading(&self, i: usize) -> bool {
        let t = self.file.tokens[i];
        let gap_start = i
            .checked_sub(1)
            .map_or(0, |p| self.file.tokens[p].end as usize);
        let Some(gap) = self.src.get(gap_start..t.start as usize) else {
            return false;
        };
        match gap.rsplit_once(['\n', '\r']) {
            Some((_, tail)) => tail.chars().all(|c| matches!(c, ' ' | '\t' | '\x0c')),
            None if i == 0 => gap
                .trim_start_matches('\u{feff}')
                .chars()
                .all(|c| matches!(c, ' ' | '\t' | '\x0c')),
            _ => false,
        }
    }

    /// A top-level parameter list segmented by actual commas. Delimiter
    /// markers in nested expressions are skipped only with a known partner.
    /// The shared work budget prevents nested function-shaped text from
    /// causing repeated scans of the same unbounded token range.
    fn parts(&self, open: usize, close: usize, budget: &mut usize) -> Option<Vec<Range<usize>>> {
        let count = close.checked_sub(open)?;
        let bytes = self
            .file
            .tokens
            .get(close)?
            .end
            .checked_sub(self.file.tokens.get(open)?.start)?;
        if count > MAX_SIGNATURE_TOKENS || bytes > MAX_SIGNATURE_BYTES || count > *budget {
            return None;
        }
        *budget -= count;
        if self.file.lang == Lang::Php {
            let raw = self
                .src
                .get(self.file.tokens[open].start as usize..self.file.tokens[close].end as usize)?;
            if raw.contains("<?") || raw.contains("?>") {
                return None;
            }
        }
        let mut parts = Vec::new();
        let mut start = open + 1;
        let mut i = start;
        while i < close {
            if self.kind(i) == Some(Tk::Str) {
                // The navigation tokenizers split interpolated strings and
                // recovered annotation names. A comma in a split string is
                // not a proven parameter separator.
                if !whole_string(self.text(i), self.file.lang) {
                    return None;
                }
                i += 1;
                continue;
            }
            let nested = match self.text(i) {
                "(" => Some(("(", ")")),
                "[" => Some(("[", "]")),
                "{" => Some(("{", "}")),
                _ => None,
            };
            if let Some((left, right)) = nested {
                let end = self.close(i, left, right)?;
                if end >= close {
                    return None;
                }
                i = end + 1;
                continue;
            }
            match self.text(i) {
                // Python lambdas may have unparenthesized commas of their
                // own. Do not treat them as outer parameter separators.
                "lambda" if self.file.lang == Lang::Python => return None,
                ")" | "]" | "}" | "#{" | "${" | "#[" => return None,
                "," => {
                    if start == i {
                        return None;
                    }
                    parts.push(start..i);
                    start = i + 1;
                }
                _ => {}
            }
            i += 1;
        }
        if start < close {
            parts.push(start..close);
        }
        Some(parts)
    }

    /// Top-level operator in a segment. Its nested groups were already
    /// checked by `parts`, so we need not scan the contents again.
    fn operator(&self, part: Range<usize>, word: &str) -> Option<usize> {
        let mut i = part.start;
        while i < part.end {
            if self.is(i, word) {
                return Some(i);
            }
            if self.kind(i) != Some(Tk::Str) && matches!(self.text(i), "(" | "[" | "{") {
                let end = *self.file.mate.get(i)? as usize;
                if end <= i || end >= part.end {
                    return None;
                }
                i = end + 1;
            } else {
                i += 1;
            }
        }
        None
    }
}

/// Only ASCII parameter names are inferred here. No Unicode normalization or
/// escape spelling is guessed; the lexer and declarations may support more.
fn identifier(s: &str, dollar: bool) -> bool {
    let mut c = s.bytes();
    c.next()
        .is_some_and(|v| v.is_ascii_alphabetic() || v == b'_' || dollar && v == b'$')
        && c.all(|v| v.is_ascii_alphanumeric() || v == b'_' || dollar && v == b'$')
}

fn whole_string(mut s: &str, lang: Lang) -> bool {
    if lang == Lang::Python {
        let prefix = s.bytes().take_while(|c| c.is_ascii_alphabetic()).count();
        let letters = s[..prefix].to_ascii_lowercase();
        if !matches!(letters.as_str(), "" | "r" | "u" | "b" | "br" | "rb") {
            return false;
        }
        s = &s[prefix..];
    }
    for q in ["\"\"\"", "'''", "\"", "'"] {
        if s.starts_with(q) {
            return s.len() >= 2 * q.len() && s.ends_with(q);
        }
    }
    false
}

#[derive(Clone, Copy)]
enum Parameter {
    Slash,
    Star,
    Named {
        name: usize,
        splat: bool,
        default: bool,
    },
}

fn python_parameters(v: &View<'_>, parts: Vec<Range<usize>>) -> Option<Vec<Parameter>> {
    let mut result = Vec::with_capacity(parts.len());
    for part in parts {
        let mut start = part.start;
        if part.len() == 1 && v.is(start, "/") {
            result.push(Parameter::Slash);
            continue;
        }
        if part.len() == 1 && v.is(start, "*") {
            result.push(Parameter::Star);
            continue;
        }
        let splat = v.is(start, "*") || v.is(start, "**");
        start += usize::from(splat);
        if start >= part.end || !v.named(start, false) {
            return None;
        }
        let mut default = false;
        if start + 1 < part.end {
            if v.is(start + 1, "=") {
                if start + 2 == part.end {
                    return None;
                }
                default = true;
            } else if v.is(start + 1, ":") {
                if start + 2 == part.end {
                    return None;
                }
                if let Some(eq) = v.operator(start + 2..part.end, "=") {
                    if eq == start + 2 || eq + 1 == part.end {
                        return None;
                    }
                    default = true;
                }
            } else {
                return None;
            }
        }
        if splat && default {
            return None;
        }
        result.push(Parameter::Named {
            name: start,
            splat,
            default,
        });
    }
    Some(result)
}

fn js_parameters(v: &View<'_>, parts: Vec<Range<usize>>) -> Option<Vec<Parameter>> {
    let mut result = Vec::with_capacity(parts.len());
    for part in parts {
        let splat = v.is(part.start, "...");
        let start = part.start + usize::from(splat);
        if start >= part.end || !v.named(start, true) || v.text(start) == "this" {
            return None;
        }
        let default = start + 1 < part.end;
        if default && (splat || !v.is(start + 1, "=") || start + 2 == part.end) {
            // Type annotations, properties and patterns need another pass.
            return None;
        }
        result.push(Parameter::Named {
            name: start,
            splat,
            default,
        });
    }
    Some(result)
}

/// Independently prove rest-formal placement for the ordinary shared
/// JavaScript/TypeScript grammar. Keep the existing duplicate-parameter
/// parser unchanged: it deliberately declines a rest initializer. Only
/// plain names and optional complete simple literal defaults are accepted;
/// annotated, destructured or unknown parameter syntax is not inferred.
fn js_rest_order(
    v: &View<'_>,
    parts: &[Range<usize>],
    close: usize,
    errors: &mut Vec<(Span, String)>,
) -> Option<()> {
    fn simple_default(v: &View<'_>, start: usize, end: usize) -> bool {
        let text = v.text(start);
        if start + 1 == end {
            match v.kind(start) {
                Some(Tk::Ident) => matches!(text, "true" | "false" | "null"),
                Some(Tk::Number) => {
                    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
                    digits(text)
                        || text
                            .split_once('.')
                            .is_some_and(|(a, b)| digits(a) && digits(b))
                }
                Some(Tk::Str) => {
                    let Some(quote @ ('\'' | '"')) = text.chars().next() else {
                        return false;
                    };
                    text.strip_prefix(quote)
                        .and_then(|s| s.strip_suffix(quote))
                        .is_some_and(|s| {
                            !s.chars().any(|c| c == quote || c == '\\' || c.is_control())
                        })
                }
                _ => false,
            }
        } else {
            // Exactly an empty array or ordinary empty object, not a nested
            // initializer with its own commas/type arguments.
            start + 2 == end
                && (v.close(start, "[", "]") == Some(start + 1)
                    || v.close(start, "{", "}") == Some(start + 1))
        }
    }

    // Collect only after proving the entire list so an ambiguous later
    // segment cannot create a spurious diagnostic for an earlier segment.
    let mut issues = Vec::new();
    for (index, part) in parts.iter().enumerate() {
        let splat = v.is(part.start, "...");
        let name = part.start + usize::from(splat);
        if name >= part.end || !v.named(name, true) || v.text(name) == "this" {
            return None;
        }
        let default = name + 1 < part.end;
        if default && (!v.is(name + 1, "=") || !simple_default(v, name + 2, part.end)) {
            return None;
        }
        if splat {
            if index + 1 < parts.len() {
                issues.push((name, "A rest parameter must be the last parameter."));
            } else if close > part.end && v.is(close - 1, ",") {
                issues.push((
                    name,
                    "A rest parameter cannot be followed by a trailing comma.",
                ));
            }
            if default {
                issues.push((name, "A rest parameter cannot have a default value."));
            }
        }
    }
    for (at, message) in issues {
        if errors.len() >= MAX_DIAGNOSTICS {
            break;
        }
        errors.push((v.span(at), message.into()));
    }
    Some(())
}

fn php_parameters(v: &View<'_>, parts: Vec<Range<usize>>) -> Option<Vec<Parameter>> {
    let mut result = Vec::with_capacity(parts.len());
    for part in parts {
        let mut name = part.start;
        while name < part.end {
            let raw = v.text(name);
            if v.kind(name) == Some(Tk::Ident) && raw.starts_with('$') {
                break;
            }
            // A simple optional type and its modifiers. Attribute arguments
            // or parenthesized union/intersection types are left unrecognized.
            if !(v.kind(name) == Some(Tk::Ident) && identifier(raw, false)
                || v.kind(name) == Some(Tk::Op) && matches!(raw, "?" | "&" | "|" | "\\" | "..."))
            {
                return None;
            }
            name += 1;
        }
        if name == part.end
            || !v
                .text(name)
                .strip_prefix('$')
                .is_some_and(|n| identifier(n, false))
        {
            return None;
        }
        if name + 1 < part.end && (!v.is(name + 1, "=") || name + 2 == part.end) {
            return None;
        }
        result.push(Parameter::Named {
            name,
            splat: false,
            default: false,
        });
    }
    Some(result)
}

/// A single ordinary Ruby literal default, with no user-code execution or
/// command argument ambiguity. Also accept exact empty containers and simple
/// unquoted symbols; interpolation and arbitrary expressions remain outside.
fn ruby_literal_default(v: &View<'_>, start: usize, end: usize) -> bool {
    if start + 2 == end
        && (v.close(start, "[", "]") == Some(start + 1)
            || v.close(start, "{", "}") == Some(start + 1)
            || v.is(start, ":") && v.gap(start, start + 1) == Some("") && v.named(start + 1, false))
    {
        return true;
    }
    let signed = v.is(start, "-") || v.is(start, "+");
    let at = start + usize::from(signed);
    if at + 1 != end {
        return false;
    }
    match v.kind(at) {
        Some(Tk::Number) => {
            let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
            let raw = v.text(at);
            digits(raw)
                || raw
                    .split_once('.')
                    .is_some_and(|(a, b)| digits(a) && digits(b))
        }
        Some(Tk::Ident) if !signed => matches!(v.text(at), "nil" | "true" | "false"),
        Some(Tk::Str) if !signed => {
            let raw = v.text(at);
            matches!(raw.as_bytes().first(), Some(b'\'' | b'"'))
                && raw.as_bytes().first() == raw.as_bytes().last()
                && raw.len() >= 2
                && raw[1..raw.len() - 1]
                    .chars()
                    .all(|c| !matches!(c, '#' | '\\' | '\'' | '"') && !c.is_control())
        }
        _ => false,
    }
}

/// Ordinary parenthesized Ruby formals, including required keyword labels
/// and scalar defaults. The caller still declines complex signatures.
fn ruby_parameter_name(v: &View<'_>, part: &Range<usize>) -> Option<Option<usize>> {
    let marker = matches!(v.text(part.start), "*" | "**" | "&");
    let name = part.start + usize::from(marker);
    if name == part.end {
        return marker.then_some(None);
    }
    if !v.named(name, false) || v.text(name).starts_with(|c: char| c.is_ascii_uppercase()) {
        return None;
    }
    if name + 1 == part.end {
        return Some(Some(name));
    }
    if marker {
        return None;
    }
    let op = name + 1;
    let keyword = v.is(op, ":") && v.gap(name, op) == Some("");
    if keyword && op + 1 == part.end {
        return Some(Some(name));
    }
    if (keyword || v.is(op, "=")) && ruby_literal_default(v, op + 1, part.end) {
        return Some(Some(name));
    }
    None
}

fn ruby_parameters(v: &View<'_>, parts: Vec<Range<usize>>) -> Option<Vec<Parameter>> {
    let mut result = Vec::with_capacity(parts.len());
    for part in parts {
        if let Some(name) = ruby_parameter_name(v, &part)? {
            result.push(Parameter::Named {
                name,
                splat: false,
                default: false,
            });
        }
    }
    Some(result)
}

/// An exact optional scalar or ordinary flat positional literal array.
fn php_scalar_end(v: &View<'_>, start: usize) -> Option<usize> {
    let signed = v.is(start, "+") || v.is(start, "-");
    let i = start + usize::from(signed);
    let scalar = v.kind(i) == Some(Tk::Number)
        || !signed
            && (v.kind(i) == Some(Tk::Str)
                && whole_string(v.text(i), Lang::Php)
                && !v.text(i).contains(['$', '\\'])
                || v.kind(i) == Some(Tk::Ident) && matches!(v.text(i), "true" | "false" | "null"));
    scalar.then_some(i + 1)
}

fn php_literal_default(v: &View<'_>, start: usize, end: usize) -> bool {
    if php_scalar_end(v, start) == Some(end) {
        return true;
    }
    let group = if v.is(start, "[") {
        v.close(start, "[", "]").map(|close| (start, close))
    } else if v.is(start, "array") {
        v.close(start + 1, "(", ")").map(|close| (start + 1, close))
    } else {
        None
    };
    let Some((open, close)) = group else {
        return false;
    };
    if close + 1 != end {
        return false;
    }
    let mut i = open + 1;
    while i < close {
        let Some(next) = php_scalar_end(v, i) else {
            return false;
        };
        i = next;
        if i == close {
            break;
        }
        if i > close || !v.is(i, ",") {
            return false;
        }
        i += 1;
    }
    i == close
}

/// Independently prove simple PHP parameter modifier order. The navigation
/// parser's permissive duplicate-name recognition is intentionally unchanged.
fn php_modifier_order(
    v: &View<'_>,
    parts: &[Range<usize>],
    errors: &mut Vec<(Span, String)>,
) -> Option<()> {
    let mut variadics = Vec::new();
    for (index, part) in parts.iter().enumerate() {
        let mut at = part.start;
        // An exact optional plain/qualified type or one flat union or
        // intersection. '&' immediately before a variable or ellipsis is
        // a reference marker, not another intersection component.
        let nullable = v.is(at, "?");
        at += usize::from(nullable);
        fn type_atom(v: &View<'_>, mut i: usize, end: usize) -> Option<usize> {
            if v.is(i, "\\") {
                i += 1;
            }
            loop {
                if i >= end || v.kind(i) != Some(Tk::Ident) || !identifier(v.text(i), false) {
                    return None;
                }
                i += 1;
                if !v.is(i, "\\") {
                    return Some(i);
                }
                i += 1;
            }
        }
        if let Some(end) = type_atom(v, at, part.end) {
            at = end;
            let mut separator = None;
            loop {
                let op = v.text(at);
                if !matches!(op, "|" | "&") {
                    break;
                }
                let Some(end) = type_atom(v, at + 1, part.end) else {
                    if op == "&" {
                        break;
                    }
                    return None;
                };
                if nullable || separator.is_some_and(|s| s != op) {
                    return None;
                }
                separator = Some(op);
                at = end;
            }
        } else if nullable {
            return None;
        }
        at += usize::from(v.is(at, "&"));
        let splat = v.is(at, "...");
        at += usize::from(splat);
        if at >= part.end
            || v.kind(at) != Some(Tk::Ident)
            || !v
                .text(at)
                .strip_prefix('$')
                .is_some_and(|n| identifier(n, false))
        {
            return None;
        }
        let default = at + 1 < part.end;
        if default {
            if !v.is(at + 1, "=") {
                return None;
            }
            if !php_literal_default(v, at + 2, part.end) {
                return None;
            }
        }
        if splat {
            variadics.push((at, index + 1 < parts.len(), default));
        }
    }
    for (at, not_last, default) in variadics {
        for (bad, message) in [
            (not_last, "A variadic parameter must be the last parameter."),
            (default, "A variadic parameter cannot have a default value."),
        ] {
            if bad && errors.len() < MAX_DIAGNOSTICS {
                errors.push((v.span(at), message.into()));
            }
        }
    }
    Some(())
}

/// A simple ordinary Ruby method's block formal must be last. Abstain from
/// opaque lexical constructs rather than recovering declarations from prose.
fn ruby_block_order(
    v: &View<'_>,
    parts: &[Range<usize>],
    errors: &mut Vec<(Span, String)>,
) -> Option<()> {
    let mut issues = Vec::new();
    let mut rest = false;
    let mut keywords = false;
    for (index, part) in parts.iter().enumerate() {
        let at = part.start;
        let name = ruby_parameter_name(v, part)?.unwrap_or(at);
        if v.is(at, "&") && index + 1 < parts.len() {
            issues.push((name, "A block parameter must be the last parameter."));
        }
        if v.is(at, "*") {
            if rest {
                issues.push((name, "Only one rest parameter is allowed."));
            }
            rest = true;
        }
        if v.is(at, "**") {
            if keywords {
                issues.push((name, "Only one keyword rest parameter is allowed."));
            }
            keywords = true;
        }
    }
    for (name, message) in issues {
        if errors.len() < MAX_DIAGNOSTICS {
            errors.push((v.span(name), message.into()));
        }
    }
    Some(())
}

fn simple_modifier_source(lang: Lang, src: &str) -> bool {
    match lang {
        Lang::Php => {
            let raw = src.trim_start();
            raw.get(..5)
                .is_some_and(|tag| tag.eq_ignore_ascii_case("<?php"))
                && raw.get(5..).is_some_and(|body| {
                    body.starts_with(char::is_whitespace)
                        && !body.contains("<?")
                        && !body.contains("?>")
                        && !body.contains("<<<")
                        && !body.contains('`')
                })
        }
        Lang::Ruby => {
            !src.contains(['%', '/', '\'', '"', '`', '\\'])
                && !src.contains("<<")
                && !src.contains("__END__")
                && !src.contains("=begin")
        }
        _ => false,
    }
}

fn report(
    v: &View<'_>,
    params: Vec<Parameter>,
    positional_order: bool,
    errors: &mut Vec<(Span, String)>,
) {
    // Most signatures have only a few formals. Keep their exact borrowed
    // names on the stack; larger lists retain the bounded hashed lookup.
    const INLINE_NAMES: usize = 8;
    let small = params.len() <= INLINE_NAMES;
    let mut inline_names = [""; INLINE_NAMES];
    let mut used = 0;
    let mut names = HashSet::new();
    let mut default_seen = false;
    let mut keyword_only = false;
    for p in params {
        if errors.len() >= MAX_DIAGNOSTICS {
            return;
        }
        let Parameter::Named {
            name,
            splat,
            default,
        } = p
        else {
            if matches!(p, Parameter::Star) {
                keyword_only = true;
            }
            // '/' ends the positional-only group but does not reset the
            // default-order restriction for positional parameters.
            continue;
        };
        let raw = v.text(name);
        // Ruby explicitly permits repeated underscore-prefixed argument names.
        let duplicate = if v.file.lang == Lang::Ruby && raw.starts_with('_') {
            false
        } else if small {
            if inline_names[..used].contains(&raw) {
                true
            } else {
                // At most one insertion per formal in this small list.
                inline_names[used] = raw;
                used += 1;
                false
            }
        } else {
            !names.insert(raw)
        };
        if duplicate {
            errors.push((v.span(name), format!("Duplicate parameter '{raw}'.")));
        } else if positional_order && !splat && !keyword_only {
            if default {
                default_seen = true;
            } else if default_seen {
                errors.push((
                    v.span(name),
                    "A required positional parameter follows one with a default.".into(),
                ));
            }
        }
        keyword_only |= splat;
    }
}

fn python_header(v: &View<'_>, i: usize) -> Option<(usize, usize)> {
    if !v.is(i, "def") {
        return None;
    }
    let start = if i > 0
        && v.is(i - 1, "async")
        && v.gap(i - 1, i)
            .is_some_and(|g| !g.is_empty() && g.chars().all(|c| matches!(c, ' ' | '\t')))
    {
        i - 1
    } else {
        i
    };
    if !v.leading(start) || !v.named(i + 1, false) {
        return None;
    }
    let mut open = i + 2;
    if v.is(open, "[") {
        open = v.close(open, "[", "]")? + 1;
    }
    let close = v.close(open, "(", ")")?;
    (v.is(close + 1, ":") || v.is(close + 1, "->")).then_some((open, close))
}

fn ruby_header(v: &View<'_>, i: usize) -> Option<(usize, usize)> {
    if !v.is(i, "def") || !v.leading(i) {
        return None;
    }
    let mut name = i + 1;
    if v.is(name, "self") && (v.is(name + 1, ".") || v.is(name + 1, "::")) {
        name += 2;
    }
    if !v.named(name, false) {
        return None;
    }
    let open = name + 1;
    let close = v.close(open, "(", ")")?;
    Some((open, close))
}

fn php_header(v: &View<'_>, i: usize) -> Option<(usize, usize)> {
    if v.kind(i) != Some(Tk::Ident)
        || !(v.text(i).eq_ignore_ascii_case("function") || v.text(i).eq_ignore_ascii_case("fn"))
        || i > 0 && matches!(v.text(i - 1), "->" | "?->" | "::" | "\\")
    {
        return None;
    }
    let mut open = i + 1;
    open += usize::from(v.is(open, "&"));
    if v.kind(open) == Some(Tk::Ident) && identifier(v.text(open), false) {
        open += 1;
    }
    let close = v.close(open, "(", ")")?;
    matches!(v.text(close + 1), "{" | ":" | ";" | "use" | "=>").then_some((open, close))
}

fn js_function_header(v: &View<'_>, i: usize) -> Option<(usize, usize, bool)> {
    if !v.is(i, "function") || i > 0 && matches!(v.text(i - 1), "." | "?.") {
        return None;
    }
    let mut open = i + 1;
    open += usize::from(v.is(open, "*"));
    if v.named(open, true) {
        open += 1;
    }
    let close = v.close(open, "(", ")")?;
    let body = close + 1;
    if !v.is(body, "{") {
        return None;
    }
    let strict = v.kind(body + 1) == Some(Tk::Str)
        && matches!(v.text(body + 1), "\"use strict\"" | "'use strict'")
        && v.is(body + 2, ";");
    Some((open, close, strict))
}

/// PHP user-defined functions permit extra positional arguments, but a
/// direct call missing a required argument is an ArgumentCountError. Prove
/// only the first top-level ordinary definition and immediately following
/// complete standalone call, with fixed required scalar/untyped formals.
/// This deliberately does not guess namespaced, named, spread, dynamic,
/// conditional, defaulted, reference or variadic calls.
fn php_required_call(v: &View<'_>) -> Option<(Span, String)> {
    let file = v.file;
    if v.src.len() > 16 * 1024
        || file.tokens.len() > 512
        || !simple_modifier_source(Lang::Php, v.src)
        || !file.namespace.is_empty()
        || !v.is(0, "function")
        || !v.named(1, false)
    {
        return None;
    }
    // Before the first token, only the exact opening tag and whitespace.
    let prefix = v.src.get(..file.tokens.first()?.start as usize)?;
    if !prefix.trim().eq_ignore_ascii_case("<?php") {
        return None;
    }
    let name = v.text(1);
    let open = 2;
    let close = v.close(open, "(", ")")?;
    let mut body = close + 1;
    let scalar_type = |i| {
        v.kind(i) == Some(Tk::Ident)
            && matches!(v.text(i), "int" | "float" | "bool" | "string" | "array")
    };
    if v.is(body, ":") {
        if !scalar_type(body + 1) && !v.is(body + 1, "void") {
            return None;
        }
        body += 2;
    }
    let end = v.close(body, "{", "}")?;
    let symbol = file.symbols.get(file.declaration(1)?)?;
    if symbol.kind != Kind::Function
        || symbol.scope != 0
        || symbol.full != (v.span(0).0, v.span(end).1)
        || symbol.head != (v.span(0).0, v.span(body - 1).1)
        || symbol.args != Some((v.span(open).1, v.span(close).0))
        || file
            .symbols
            .iter()
            .filter(|s| s.kind == Kind::Function && s.name.eq_ignore_ascii_case(name))
            .count()
            != 1
    {
        return None;
    }
    let scope = file.scope_at(v.span(open).0);
    let owner = file.scopes.get(scope as usize)?;
    if owner.kind != ScopeKind::Function
        || owner.parent != 0
        || owner.span != (v.span(open).0, v.span(end).1)
    {
        return None;
    }
    let mut budget = 128;
    let params = v.parts(open, close, &mut budget)?;
    if params.is_empty() || params.len() > 16 {
        return None;
    }
    let mut seen = HashSet::new();
    for part in &params {
        let n = part.start + usize::from(scalar_type(part.start));
        if n + 1 != part.end
            || !v.named(n, true)
            || !v.text(n).starts_with('$')
            || !seen.insert(v.text(n))
        {
            return None;
        }
        let param = file.symbols.get(file.declaration(n)?)?;
        if param.kind != Kind::Parameter
            || param.scope != scope
            || param.full != (v.span(part.start).0, v.span(n).1)
        {
            return None;
        }
    }
    let call = end + 1;
    if !v.is(call, name)
        || v.kind(call) != Some(Tk::Ident)
        || file.scope_at(v.span(call).0) != 0
        || file.lookup(name, 0, v.span(call).0, |s| s.kind == Kind::Function) != file.declaration(1)
    {
        return None;
    }
    let finish = v.close(call + 1, "(", ")")?;
    if !v.is(finish + 1, ";") || finish + 2 != file.tokens.len() {
        return None;
    }
    // No skipped source after the actual final semicolon.
    if !v
        .src
        .get(v.span(finish + 1).1 as usize..)?
        .trim()
        .is_empty()
    {
        return None;
    }
    let args = v.parts(call + 1, finish, &mut budget)?;
    if args.len() >= params.len()
        || !args
            .iter()
            .all(|part| php_literal_default(v, part.start, part.end))
    {
        return None;
    }
    Some((
        v.span(call),
        format!(
            "Function {name} requires at least {} positional arguments; received {}.",
            params.len(),
            args.len()
        ),
    ))
}

pub(super) fn check(file: &File, src: &str, errors: &mut Vec<(Span, String)>) {
    let v = View { file, src };
    if !matches!(file.lang, Lang::Python | Lang::Php | Lang::Ruby | Lang::JS) {
        return;
    }
    // The Ruby navigation lexer may not recognize every whitespace spelling
    // of a column-zero embedded documentation marker. Where one exists,
    // avoid diagnosing apparent declarations inside its prose.
    if file.lang == Lang::Ruby
        && src.lines().any(|line| {
            line.strip_prefix("=begin")
                .is_some_and(|tail| tail.is_empty() || tail.starts_with(char::is_whitespace))
        })
    {
        return;
    }
    let mut budget = file
        .tokens
        .len()
        .saturating_mul(4)
        .max(MAX_SIGNATURE_TOKENS);
    let mut visited = HashSet::new();
    let simple_modifiers = simple_modifier_source(file.lang, src);
    let js_rest = file.lang == Lang::JS && src.contains("...") && !src.contains("\\u");
    for i in 0..file.tokens.len() {
        if errors.len() >= MAX_DIAGNOSTICS || budget == 0 {
            break;
        }
        let mut js_unique = false;
        let header = match file.lang {
            Lang::Python => python_header(&v, i),
            Lang::Php => php_header(&v, i),
            Lang::Ruby => ruby_header(&v, i),
            Lang::JS => {
                // Arrow functions always prohibit duplicate formal names,
                // unlike ordinary sloppy-mode functions with simple params.
                if let Some(close) = v.close(i, "(", ")").filter(|c| v.is(c + 1, "=>")) {
                    js_unique = true;
                    Some((i, close))
                } else {
                    js_function_header(&v, i).map(|(open, close, strict)| {
                        js_unique = strict;
                        (open, close)
                    })
                }
            }
            _ => None,
        };
        let Some((open, close)) = header else {
            continue;
        };
        if !visited.insert(open) {
            continue;
        }
        let Some(parts) = v.parts(open, close, &mut budget) else {
            continue;
        };
        if js_rest && parts.iter().any(|p| v.is(p.start, "...")) {
            // ECMAScript escaped names/keywords are not normalized by this
            // proof. The existing duplicate-name pass remains unchanged.
            let _ = js_rest_order(&v, &parts, close, errors);
        }
        if simple_modifiers {
            match file.lang {
                Lang::Php => {
                    let _ = php_modifier_order(&v, &parts, errors);
                }
                Lang::Ruby => {
                    let _ = ruby_block_order(&v, &parts, errors);
                }
                _ => {}
            }
        }
        let params = match file.lang {
            Lang::Python => python_parameters(&v, parts),
            Lang::Php => php_parameters(&v, parts),
            Lang::Ruby => ruby_parameters(&v, parts),
            Lang::JS => js_parameters(&v, parts),
            _ => None,
        };
        let Some(params) = params else { continue };
        if file.lang == Lang::JS
            && !js_unique
            && !params.iter().any(|p| {
                matches!(
                    p,
                    Parameter::Named { splat: true, .. } | Parameter::Named { default: true, .. }
                )
            })
        {
            // Sloppy-mode simple function signatures allow duplicate names.
            continue;
        }
        report(&v, params, file.lang == Lang::Python, errors);
    }
    if file.lang != Lang::Php || !errors.is_empty() {
        return;
    }
    if let Some(issue) = php_required_call(&v) {
        errors.push(issue);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn found(lang: Lang, src: &str) -> Vec<(Span, String)> {
        let file = crate::code::analyze(lang, src).unwrap();
        let mut errors = Vec::new();
        check(&file, src, &mut errors);
        errors
    }
    fn errors(lang: Lang, src: &str) -> Vec<(&str, String)> {
        found(lang, src)
            .into_iter()
            .map(|((a, b), msg)| (&src[a as usize..b as usize], msg))
            .collect()
    }
    fn duplicate(lang: Lang, src: &str, name: &str) {
        let err = found(lang, src);
        assert_eq!(err.len(), 1, "{src:?}: {err:?}");
        let ((a, b), msg) = &err[0];
        assert_eq!(&src[*a as usize..*b as usize], name);
        assert_eq!(msg, &format!("Duplicate parameter '{name}'."));
        assert!(src[..*a as usize].contains(name));
    }
    #[test]
    fn python_duplicate_and_default_order() {
        duplicate(Lang::Python, "def f(a, a): pass\n", "a");
        duplicate(
            Lang::Python,
            "async def f(a: int, *, a: int):\n    pass\n",
            "a",
        );
        duplicate(Lang::Python, "def f(a, /, *args, **a): pass\n", "a");
        duplicate(Lang::Python, "def f(a = call(1, 2), a = 3): pass\n", "a");
        for src in [
            "def f(a=1, b): pass",
            "def f(a=1, /, b): pass",
            "def f(a: int = 1, b: str): pass",
        ] {
            assert_eq!(
                errors(Lang::Python, src),
                vec![(
                    "b",
                    "A required positional parameter follows one with a default.".into()
                )],
                "{src}"
            );
        }
    }
    #[test]
    fn python_valid_and_uncertain() {
        for src in [
            "def f(a=1, *, b): pass",
            "def f(a=1, /, b=2, *, c): pass",
            "def f(__x, /, x=0, **kw): pass",
            "def f(a: Callable[[int, str], int], b=1): pass",
            "def f(a=lambda x,y:x+y, b=0): pass",
            "def f(a: 'Literal[A, B]', b=0): pass",
            "def f(a, b = 'x,y'): pass",
            "x: int = 'runtime allows this'\n",
            "def outer(a):\n    def inner(a): pass\n",
            "s = '''\ndef f(a, a): pass\n'''\n",
            "def f(a=1, *args, b=2, c): pass",
            "def f(a, **kwargs): pass",
        ] {
            assert!(errors(Lang::Python, src).is_empty(), "{src}");
        }
    }
    #[test]
    fn javascript_formals_follow_strictness() {
        for src in [
            "const f = (a,a) => a;",
            "const f = (a=0,a) => a;",
            "function f(a,a=1) {}",
            "function f(a,...a) {}",
            "function f(a,a) { 'use strict'; }",
        ] {
            duplicate(Lang::JS, src, "a");
        }
        for src in [
            "function f(a,a) {}",
            "function* f(a,a) {}",
            "async function f(a,a) {}",
            "function f(a,a) { 'use strict' + 'suffix'; }",
            "function f(a,a) { if (true) { 'use strict'; } }",
            "obj.function(a,a)\n{}",
            "const f = (a=(1,2), b)=>b;",
            "const f = (a=0, b)=>b;",
            "const f = ({a}, b)=>b;",
            "const f = (a,b=()=>a)=>b();",
            "const f = (a: number,b: number)=>b;",
            "const s = 'const f=(a,a)=>a';",
        ] {
            assert!(errors(Lang::JS, src).is_empty(), "{src}");
        }
    }
    #[test]
    fn javascript_rest_placement_and_default() {
        for (src, span, message) in [
            (
                "function f(...a,b){}",
                "a",
                "A rest parameter must be the last parameter.",
            ),
            (
                "function f(x=1,...args,y){}",
                "args",
                "A rest parameter must be the last parameter.",
            ),
            (
                "const f=(...args,b)=>b;",
                "args",
                "A rest parameter must be the last parameter.",
            ),
            (
                "async function f(...args, x){}",
                "args",
                "A rest parameter must be the last parameter.",
            ),
            (
                "function* f(...$args,x){}",
                "$args",
                "A rest parameter must be the last parameter.",
            ),
            (
                "const f=async (...args,x)=>x;",
                "args",
                "A rest parameter must be the last parameter.",
            ),
            (
                "function f(...args=[]){}",
                "args",
                "A rest parameter cannot have a default value.",
            ),
            (
                "const f=(...args={})=>args;",
                "args",
                "A rest parameter cannot have a default value.",
            ),
            (
                "function f(...a=1.5){}",
                "a",
                "A rest parameter cannot have a default value.",
            ),
            (
                "function f(...a='界'){}",
                "a",
                "A rest parameter cannot have a default value.",
            ),
            (
                "function f(...a=null){}",
                "a",
                "A rest parameter cannot have a default value.",
            ),
            (
                "function f(...a=false){}",
                "a",
                "A rest parameter cannot have a default value.",
            ),
            (
                "function f(...args,){}",
                "args",
                "A rest parameter cannot be followed by a trailing comma.",
            ),
            (
                "const f=(a,...args,)=>args;",
                "args",
                "A rest parameter cannot be followed by a trailing comma.",
            ),
        ] {
            assert_eq!(errors(Lang::JS, src), vec![(span, message.into())], "{src}");
        }
        let both = errors(Lang::JS, "function f(...a=1,b){}");
        assert_eq!(
            both,
            vec![
                ("a", "A rest parameter must be the last parameter.".into()),
                ("a", "A rest parameter cannot have a default value.".into())
            ]
        );
        // Preserve the existing duplicate-name diagnostic, independently of
        // the newly recognized rest-position error.
        assert_eq!(
            errors(Lang::JS, "function f(...a,a){}"),
            vec![
                ("a", "A rest parameter must be the last parameter.".into()),
                ("a", "Duplicate parameter 'a'.".into())
            ]
        );
    }

    #[test]
    fn javascript_rest_valid_and_unknown() {
        for src in [
            "function f(...args){}",
            "function f(a,...args){}",
            "function f(a=1,...args){}",
            "function f(a=1,b,...args){}",
            "function f(a=[],...args){}",
            "function f(a={},...args){}",
            "function f(a='',...args){}",
            "const f=(...args)=>args;",
            "const f=async (x,...args)=>args;",
            "async function f(x,...args){}",
            "function* f(...args){}",
            "const f=function(...args){};",
            "function f(a,b,){}",
            "function f(a=1, b,){}",
            "function f(...args: string[]){}",
            "function f(...args: string[],x: string){}",
            "const f=(...args: unknown[])=>args;",
            "function f(...[a,b],x){}",
            "function f(...{a},x){}",
            "function f(...a,b: number){}",
            "function f(...a=call()){}",
            "function f(x=call(1,2),...a,b){}",
            "function f(...a=[1,2]){}",
            "function f(...a=){}",
            "function f(...a,,b){}",
            r"function f(...\u0061,b){}",
            "const s='function f(...a,b){}';",
            "const s=`function f(...a,b){}`;",
            "obj.function(...a,b)\n{}",
            "const x=[...a,b];",
            "const x={...a,b};",
            "call(...a,b);",
        ] {
            assert!(errors(Lang::JS, src).is_empty(), "{src}");
        }
    }
    #[test]
    fn php_and_ruby_formals() {
        duplicate(Lang::Php, "<?php function f(int $a, ?string $a) {}", "$a");
        duplicate(Lang::Php, "<?php $f = fn($a, $a) => $a;", "$a");
        duplicate(Lang::Php, "<?php $f = function(&$a, $a) use ($b) {};", "$a");
        for src in [
            "<?php function f($a, $A) {}",
            "<?php function f($a=0, $b=1) {}",
            "<?php $obj->function($a,$a);",
            "<?php $f='function f($a,$a) {}';",
            "<?php function f(#[Attr(1,2)] $a, $b) {}",
        ] {
            assert!(errors(Lang::Php, src).is_empty(), "{src}");
        }
        duplicate(Lang::Ruby, "def f(a, a)\nend\n", "a");
        duplicate(Lang::Ruby, "def self.f(a, a)\nend\n", "a");
        for src in [
            "def f(_a, _a)\nend",
            "def f(a=1, b=2)\nend",
            "def f(a:, b:)\nend",
            "def f(a, *args, **kw)\nend",
            "text = <<~EOS\ndef f(a, a)\nend\nEOS\n",
            "text = 'def f(a, a)'\n",
            "=begin\tcomment\ndef f(a,a)\nend\n=end\n",
        ] {
            assert!(errors(Lang::Ruby, src).is_empty(), "{src}");
        }
        assert!(errors(Lang::Lua, "function f(a,a) end").is_empty());
    }
    #[test]
    fn bounded_and_malformed_lists() {
        for src in ["def f(a,a", "def f(a,,a): pass", "def f(a=,a): pass"] {
            assert!(errors(Lang::Python, src).is_empty(), "{src}");
        }
        let oversized = format!("def f({}): pass", "a,".repeat(1024));
        assert!(errors(Lang::Python, &oversized).is_empty());
        let flood = "def f(a, a): pass\n".repeat(100);
        assert_eq!(errors(Lang::Python, &flood).len(), MAX_DIAGNOSTICS);
    }

    #[test]
    fn inline_and_hashed_names_keep_identical_order_and_special_cases() {
        for count in [7, 8, 9, 10] {
            let names = (0..count - 1)
                .map(|i| format!("a{i}"))
                .collect::<Vec<_>>()
                .join(",");
            let python = format!("def f({names},a0): pass");
            duplicate(Lang::Python, &python, "a0");
            let js = format!("const f=({names},a0)=>a0;");
            duplicate(Lang::JS, &js, "a0");
            let php_args = format!("{names},a0").replace(',', ",$");
            let php = format!("<?php function f(${php_args}) {{}}");
            duplicate(Lang::Php, &php, "$a0");
            let ruby = format!("def f({names},a0)\nend\n");
            duplicate(Lang::Ruby, &ruby, "a0");
            let ruby_ignored = format!("def f(_a,{names},_a)\nend\n");
            assert!(
                errors(Lang::Ruby, &ruby_ignored).is_empty(),
                "{ruby_ignored}"
            );
        }
        for src in [
            "def f(a=1,b,a,c,d,e,f,g): pass",
            "def f(a=1,b,a,c,d,e,f,g,h): pass",
        ] {
            let found = errors(Lang::Python, src);
            assert_eq!(
                found[0],
                (
                    "b",
                    "A required positional parameter follows one with a default.".into()
                )
            );
            assert_eq!(found[1], ("a", "Duplicate parameter 'a'.".into()));
            assert_eq!(found[2].0, "c");
        }
    }

    #[test]
    fn php_variadic_order_and_defaults() {
        for (args, name, message) in [
            (
                "...$a, $b",
                "$a",
                "A variadic parameter must be the last parameter.",
            ),
            (
                "int ...$a, $b",
                "$a",
                "A variadic parameter must be the last parameter.",
            ),
            (
                "&...$a, $b",
                "$a",
                "A variadic parameter must be the last parameter.",
            ),
            (
                "...$a=1",
                "$a",
                "A variadic parameter cannot have a default value.",
            ),
            (
                "...$a=[]",
                "$a",
                "A variadic parameter cannot have a default value.",
            ),
            (
                "...$a=null",
                "$a",
                "A variadic parameter cannot have a default value.",
            ),
            (
                "?int &...$a=null",
                "$a",
                "A variadic parameter cannot have a default value.",
            ),
        ] {
            let src = format!("<?php function f({args}) {{}}");
            assert_eq!(
                errors(Lang::Php, &src),
                vec![(name, message.into())],
                "{src}"
            );
        }
        for args in [
            "...$a",
            "...$a,",
            "int &...$a",
            "?int ...$a",
            "int|string ...$a",
            "$a=0,...$b",
            "$a,...$b",
            "$a=1,$b",
            "$a=call(), ...$b",
            "#[Attr] ...$a",
        ] {
            let src = format!("<?php function f({args}) {{}}");
            assert!(errors(Lang::Php, &src).is_empty(), "{src}");
        }
        for src in [
            "<?php function f(...$a, $b) {} ?>",
            "HTML <?php function f(...$a, $b) {}",
            "<?php $s = 'function f(...$a, $b) {}';",
            "<?php function f(...$a=call()) {}",
        ] {
            assert!(errors(Lang::Php, src).is_empty(), "{src}");
        }
    }

    #[test]
    fn ruby_scalar_defaults_and_keyword_formals_keep_exact_duplicate_names() {
        for args in [
            "a=1,a=2",
            "a=[],a={}",
            "a=:value,a: :other",
            "a: {},a: []",
            "a:,a:",
            "a:1,a:2",
            "a,a:",
            "a=-1,a",
            "*a,a:1",
            "a=1,*a",
            "a: true,**a",
            "a: nil,&a",
            "a='word',a='other'",
        ] {
            duplicate(Lang::Ruby, &format!("def f({args})\nend"), "a");
        }
        for args in [
            "a=1,b",
            "a=[],b: {}",
            "a=:value,b: :other",
            "a=[call()],a=[]",
            "a={foo: call()},a=1",
            "a:,b: true",
            "a='word',b: nil",
            "a,*r,b:,**kw,&blk",
            "_a=1,_a=2",
            "a=foo(1),a=2",
            r##"a="#{x}",a=1"##,
        ] {
            assert!(
                errors(Lang::Ruby, &format!("def f({args})\nend")).is_empty(),
                "{args}"
            );
        }
        for (args, at, message) in [
            ("*a,*b", "b", "Only one rest parameter is allowed."),
            (
                "**a,**b",
                "b",
                "Only one keyword rest parameter is allowed.",
            ),
            ("*,*", "*", "Only one rest parameter is allowed."),
        ] {
            assert_eq!(
                errors(Lang::Ruby, &format!("def f({args})\nend")),
                vec![(at, message.into())],
                "{args}"
            );
        }
    }

    #[test]
    fn php_flat_literal_array_defaults() {
        for args in [
            "...$a=[1, -2, true, 'item', null]",
            "...$a=array(1, false,)",
            "array ...$a=array()",
        ] {
            assert_eq!(
                errors(Lang::Php, &format!("<?php function f({args}) {{}}")),
                vec![(
                    "$a",
                    "A variadic parameter cannot have a default value.".into()
                )],
                "{args}"
            );
        }
        assert_eq!(
            errors(Lang::Php, "<?php function f($x=[1, false], ...$a, $b) {}"),
            vec![(
                "$a",
                "A variadic parameter must be the last parameter.".into()
            )]
        );
        for args in [
            "$a=[1, -2], ...$b",
            "$a=array(), ...$b",
            "...$a=[call()]",
            "...$a=['key' => 1]",
            "...$a=[...$xs]",
            "...$a=[[1]]",
        ] {
            assert!(
                errors(Lang::Php, &format!("<?php function f({args}) {{}}")).is_empty(),
                "{args}"
            );
        }
    }

    #[test]
    fn php_flat_type_variadics_preserve_reference_and_union_boundaries() {
        for (args, message) in [
            (
                "int|string ...$a, $b",
                "A variadic parameter must be the last parameter.",
            ),
            (
                "A&B &...$a, $b",
                "A variadic parameter must be the last parameter.",
            ),
            (
                "\\App\\Model ...$a=-1",
                "A variadic parameter cannot have a default value.",
            ),
            (
                "A|\\B &...$a=+1",
                "A variadic parameter cannot have a default value.",
            ),
        ] {
            assert_eq!(
                errors(Lang::Php, &format!("<?php function f({args}) {{}}")),
                vec![("$a", message.into())],
                "{args}"
            );
        }
        for args in [
            "int|string ...$a",
            "A&B &...$a",
            "\\App\\Model ...$a",
            "A|\\B &...$a",
            "A &$a, B ...$b",
            "A&B $a, ...$b",
            "A&B|C ...$a,$b",
            "(A&B)|C ...$a,$b",
            "A| ...$a,$b",
            "?A|B ...$a,$b",
        ] {
            assert!(
                errors(Lang::Php, &format!("<?php function f({args}) {{}}")).is_empty(),
                "{args}"
            );
        }
    }

    #[test]
    fn ruby_block_formal_order() {
        for (args, name) in [
            ("&blk, a", "blk"),
            ("&blk, *a", "blk"),
            ("&blk, **kw", "blk"),
            ("&blk, &other", "blk"),
            ("&, a", "&"),
            ("&blk, _a", "blk"),
            ("a,&blk,b:1", "blk"),
            ("&blk,a=1", "blk"),
        ] {
            let src = format!("def f({args})\nend\n");
            assert_eq!(
                errors(Lang::Ruby, &src),
                vec![(name, "A block parameter must be the last parameter.".into())],
                "{src}"
            );
        }
        for args in [
            "&blk",
            "&",
            "a,&blk",
            "*a,&blk",
            "**kw,&blk",
            "*a,b,&blk",
            "a,&",
            "a,b",
            "a,*b,c,&blk",
            "a,...",
        ] {
            let src = format!("def f({args})\nend\n");
            assert!(errors(Lang::Ruby, &src).is_empty(), "{src}");
        }
        for src in [
            "s = %q{\ndef f(&blk,a)\nend\n}",
            "s = <<~EOS\ndef f(&blk,a)\nend\nEOS",
            "__END__\ndef f(&blk,a)\nend",
            "=begin\ndef f(&blk,a)\nend\n=end",
        ] {
            assert!(errors(Lang::Ruby, src).is_empty(), "{src}");
        }
    }
}
