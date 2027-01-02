//! Shared scanning and declaration grammar for Swift and Kotlin. The parser
//! recognizes only explicit declaration shapes; complex types remain unknown.
use super::{angles, parts, scope, type_scope, DEPTH};
use crate::code::{
    lex::{ident_part, ident_start, Lexer},
    model::{Builder, File, Kind, Role, ScopeKind, Tk, Token, NONE},
};
use crate::scan::Lang;

const OPS: &[&str] = &[
    "?.", "!.", "::", "->", "=>", "...", "..<", "..", "==", "!=", "<=", ">=", "&&", "||", "??",
    "?:", "!!", "+=", "-=", "*=", "/=", "++", "--",
];
const MODIFIERS: &[&str] = &[
    "public",
    "private",
    "internal",
    "fileprivate",
    "protected",
    "open",
    "final",
    "abstract",
    "sealed",
    "data",
    "value",
    "annotation",
    "inline",
    "crossinline",
    "noinline",
    "override",
    "static",
    "class",
    "mutating",
    "nonmutating",
    "nonisolated",
    "isolated",
    "distributed",
    "required",
    "convenience",
    "lazy",
    "lateinit",
    "const",
    "suspend",
    "operator",
    "infix",
    "tailrec",
    "external",
    "expect",
    "actual",
    "inner",
    "companion",
    "dynamic",
    "weak",
    "unowned",
    "indirect",
    "enum",
];

fn tokens(src: &str, lang: Lang) -> Vec<Token> {
    let mut l = Lexer::new(src);
    code(&mut l, lang, None, 0);
    l.out
}

// Only string interpolation recurses. Ordinary bracket nesting is counted, so
// even 100,000 open delimiters never consume the native call stack.
fn code(l: &mut Lexer<'_>, lang: Lang, stop: Option<char>, depth: usize) {
    let mut nesting = 0usize;
    loop {
        l.space();
        let Some(ch) = l.peek() else { break };
        if stop.is_some_and(|c| ch == c) {
            if nesting == 0 {
                l.op(&[]);
                break;
            }
            nesting -= 1;
        } else if stop.is_some_and(|c| ch == if c == ')' { '(' } else { '{' }) {
            nesting += 1;
        }
        match ch {
            _ if l.at("//") => l.line_comment(),
            _ if l.at("/*") => l.block_comment("/*", "*/", true),
            '"' => string(l, lang, 0, false, depth),
            '#' if lang == Lang::Swift => {
                let hashes = l.rest().bytes().take_while(|&x| x == b'#').count();
                if l.byte(hashes) == b'"' {
                    string(l, lang, hashes, false, depth);
                } else if l.byte(hashes) == b'/' {
                    string(l, lang, hashes, true, depth);
                } else {
                    // Consume all hashes at once rather than rescan a long run.
                    let start = l.pos;
                    l.pos += hashes;
                    l.push(Tk::Op, start);
                }
            }
            '/' if lang == Lang::Swift && regex_start(l) => string(l, lang, 0, true, depth),
            '\'' if lang == Lang::Kotlin => l.quoted("'", "'", true, false),
            '`' => {
                // Keep surrounding backticks outside the identifier edit span.
                // A quoted keyword or whitespace/operator name is left opaque.
                let start = l.pos;
                l.quoted("`", "`", false, false);
                let text = &l.src[start..l.pos];
                if let Some(name) = text.strip_prefix('`').and_then(|s| s.strip_suffix('`')) {
                    let keywords = if lang == Lang::Swift {
                        super::swift::KEYWORDS
                    } else {
                        super::kotlin::KEYWORDS
                    };
                    if !keywords.contains(&name)
                        && name.chars().next().is_some_and(ident_start)
                        && name.chars().all(ident_part)
                    {
                        if let Some(t) = l.out.last_mut() {
                            t.kind = Tk::Ident;
                            t.start += 1;
                            t.end -= 1;
                        }
                    }
                }
            }
            '0'..='9' => l.number(),
            _ if ident_start(ch) => l.ident(""),
            _ => l.op(OPS),
        }
    }
}

fn regex_start(l: &Lexer<'_>) -> bool {
    let prev = l.last().map(|x| x.1);
    // Swift bare regex literals are context sensitive. Only a complete
    // delimiter in a clear expression-start position is treated as a regex.
    if !prev.is_none_or(|p| matches!(p, "=" | "(" | "[" | "," | ":" | "return" | "~="))
        || matches!(l.byte(1), 0 | b' ' | b'\t' | b'\r' | b'\n' | b'/' | b'*')
    {
        return false;
    }
    let mut escaped = false;
    let mut class = false;
    for c in l.rest()[1..].chars() {
        if c == '\n' || c == '\r' {
            return false;
        }
        if escaped {
            escaped = false;
            continue;
        }
        match c {
            '\\' => escaped = true,
            '[' => class = true,
            ']' => class = false,
            '/' if !class => return true,
            _ => {}
        }
    }
    false
}

fn string(l: &mut Lexer<'_>, lang: Lang, hashes: usize, regex: bool, depth: usize) {
    let start = l.pos;
    l.pos += hashes;
    let mark = if regex {
        "/"
    } else if l.at("\"\"\"") {
        "\"\"\""
    } else {
        "\""
    };
    l.pos += mark.len();
    let suffix = "#".repeat(hashes);
    let close = format!("{mark}{suffix}");
    let swift_escape = format!("\\{suffix}");
    let swift_interp = format!("{swift_escape}(");
    let mut piece = start;
    let multiline = mark.len() > 1 || hashes > 0;
    let mut regex_class = false;
    while l.peek().is_some() {
        if l.at(&close) && (!regex || !regex_class || hashes > 0) {
            l.pos += close.len();
            break;
        }
        if !multiline && matches!(l.peek(), Some('\n' | '\r')) {
            break;
        }
        if lang == Lang::Swift && (!regex || hashes > 0) && l.at(&swift_interp) && depth < 64 {
            l.push(Tk::Str, piece);
            let open = l.pos;
            l.pos += swift_interp.len();
            l.push(Tk::Op, open);
            code(l, lang, Some(')'), depth + 1);
            piece = l.pos;
            continue;
        }
        if lang == Lang::Kotlin && !regex && l.at("${") && depth < 64 {
            l.push(Tk::Str, piece);
            let open = l.pos;
            l.pos += 2;
            l.push(Tk::Op, open);
            code(l, lang, Some('}'), depth + 1);
            piece = l.pos;
            continue;
        }
        if lang == Lang::Kotlin
            && l.at("$")
            && l.rest()[1..].chars().next().is_some_and(ident_start)
        {
            l.pos += 1;
            l.push(Tk::Str, piece);
            l.ident("");
            piece = l.pos;
            continue;
        }
        if lang == Lang::Swift && l.at(&swift_escape)
            || lang == Lang::Kotlin && mark.len() == 1 && l.at("\\")
        {
            l.pos += if lang == Lang::Swift {
                swift_escape.len()
            } else {
                1
            };
            l.bump();
            continue;
        }
        if regex {
            match l.peek() {
                Some('[') => regex_class = true,
                Some(']') => regex_class = false,
                _ => {}
            }
        }
        l.bump();
    }
    l.push(Tk::Str, piece);
}

pub(super) fn parse(src: &str, lang: Lang, keywords: &'static [&'static str]) -> File {
    let mut p = Modern(Builder::new(src, lang, tokens(src, lang), keywords));
    let len = p.0.len();
    p.body(0, len, 0, 0);
    p.protect_implicit_bindings();
    if lang == Lang::Swift && (0..p.0.len()).any(|i| p.0.is(i, "#") && p.0.is(i + 1, "if")) {
        p.0.file.errors.clear(); // alternative compilation branches may have different braces
    }
    let mut file = p.0.finish();
    infer_local_copies(&mut file, src);
    infer_swift_optional_bindings(&mut file, src);
    file
}

/// Infer only a direct local copy of a uniquely visible, already annotated
/// local or parameter in the same scope. No global/member lookup, call
/// inference, mutable flow analysis or overload resolution is attempted.
/// The bound avoids repeatedly scanning large files with dense declarations.
fn infer_local_copies(file: &mut File, src: &str) {
    if file.symbols.len() > 4096
        || !file.errors.is_empty()
        || file.rename_incomplete
        || file.rename_member_incomplete
        || file.lang == Lang::Swift && src.contains("#if")
    {
        return;
    }
    let mut inferred = Vec::new();
    for (id, symbol) in file.symbols.iter().enumerate() {
        if !matches!(symbol.kind, Kind::Constant | Kind::Variable)
            || !symbol.ty.is_empty()
            || !matches!(
                file.scopes[symbol.scope as usize].kind,
                ScopeKind::Function | ScopeKind::Block
            )
        {
            continue;
        }
        let Some(name) = file.token_at(symbol.at.0) else {
            continue;
        };
        let Some(keyword) = name.checked_sub(1) else {
            continue;
        };
        let rhs = name + 2;
        let Some(value) = file.tokens.get(rhs) else {
            continue;
        };
        if !matches!(file.text(src, keyword), "let" | "var" | "val")
            || file.tokens[keyword].start != symbol.full.0
            || file.text(src, name + 1) != "="
            || value.kind != Tk::Ident
            || value.end != symbol.full.1
            || file.scope_of[rhs] != symbol.scope
            || file.text(src, rhs) == symbol.name.as_ref()
            || matches!(
                file.text(src, keyword.saturating_sub(1)),
                "if" | "guard" | "while"
            )
        {
            continue;
        }
        let word = file.text(src, rhs);
        let mut candidates = file.named(word).filter(|&other| {
            let source = &file.symbols[other];
            source.scope == symbol.scope && file.visible(other, value.start, true)
        });
        let Some(other) = candidates.next() else {
            continue;
        };
        let source = &file.symbols[other];
        if candidates.next().is_some()
            || source.from > value.start
            || !matches!(
                source.kind,
                Kind::Constant | Kind::Variable | Kind::Parameter
            )
        {
            continue;
        }
        // Copy only a proven explicit nominal annotation, not a deferred
        // callable marker or a type parameter. Re-check the source spelling.
        let Some(source_name) = file.token_at(source.at.0) else {
            continue;
        };
        if file.text(src, source_name + 1) != ":"
            || file.text(src, source_name + 2) != source.ty.as_ref()
            || !file
                .tokens
                .get(source_name + 2)
                .is_some_and(|t| t.kind == Tk::Ident)
            || source.ty.is_empty()
            || !file.named(&source.ty).any(|i| {
                let ty = &file.symbols[i];
                file.scopes[ty.scope as usize].kind == ScopeKind::File
                    && matches!(ty.kind, Kind::Class | Kind::Struct | Kind::Interface | Kind::Enum)
            })
            // A generic parameter or import can shadow a nominal type even
            // if the parser's ordinary type-kind helper excludes it.
            || file.named(&source.ty).filter(|&i| {
                let kind = file.symbols[i].kind;
                kind.is_type() || matches!(kind, Kind::TypeParam | Kind::Import)
            }).count() != 1
        {
            continue;
        }
        // Accept an ordinary type annotation, optionally nullable, only.
        // Generic element/tuple/function/qualified types remain unknown.
        let tail = source_name + 3;
        let tail = tail + usize::from(file.text(src, tail) == "?");
        if !matches!(file.text(src, tail), "" | "=" | ";" | ")" | "," | "}") {
            let Some(next) = file.tokens.get(tail) else {
                continue;
            };
            let before = file.tokens[tail - 1].end;
            if !matches!(source.kind, Kind::Constant | Kind::Variable)
                || !matches!(file.text(src, tail), "let" | "val" | "var" | "return")
                || !src
                    .get(before as usize..next.start as usize)
                    .is_some_and(|gap| gap.contains(['\r', '\n']))
            {
                continue;
            }
        }
        inferred.push((id, source.ty.clone()));
    }
    for (id, ty) in inferred {
        file.symbols[id].ty = ty;
    }
}
/// Infer the unwrapped nominal type for a single explicit Swift optional
/// binding from a uniquely visible, annotated outer local or parameter.
/// Shorthand is accepted only when the parser has already protected both
/// same-spelled bindings from independent rename. Calls, patterns, multiple
/// conditions and conditional-compilation branches remain out of scope.
fn infer_swift_optional_bindings(file: &mut File, src: &str) {
    if file.lang != Lang::Swift
        || file.symbols.len() > 4096
        || !file.errors.is_empty()
        || file.rename_incomplete
        || file.rename_member_incomplete
        || src.contains("#if")
    {
        return;
    }
    let mut inferred = Vec::new();
    for (id, binding) in file.symbols.iter().enumerate() {
        if binding.kind != Kind::Variable || !binding.ty.is_empty() {
            continue;
        }
        let Some(name) = file.token_at(binding.at.0) else {
            continue;
        };
        let Some(if_token) = name.checked_sub(2) else {
            continue;
        };
        let shorthand = file.text(src, name + 1) == "{";
        let rhs = if shorthand { name } else { name + 2 };
        let open = if shorthand { name + 1 } else { name + 3 };
        let (Some(value), Some(brace)) = (file.tokens.get(rhs), file.tokens.get(open)) else {
            continue;
        };
        let scope = &file.scopes[binding.scope as usize];
        if scope.kind != ScopeKind::Block
            || scope.parent == NONE
            || !matches!(
                file.scopes[scope.parent as usize].kind,
                ScopeKind::Function | ScopeKind::Block
            )
            || !matches!(file.text(src, if_token), "if" | "while")
            || scope.span.0 != file.tokens[if_token].start
            || file.text(src, name - 1) != "let"
            || !shorthand && file.text(src, name + 1) != "="
            || file.text(src, open) != "{"
            || binding.from != brace.start
            || value.kind != Tk::Ident
            || !shorthand && file.text(src, rhs) == binding.name.as_ref()
            || shorthand && !binding.rename_unsafe
            || file.declaration(name) != Some(id)
        {
            continue;
        }
        let Some(close) = file.mate.get(open).copied().filter(|m| *m != NONE) else {
            continue;
        };
        if close as usize <= open
            || file.text(src, close as usize) != "}"
            || file.tokens[close as usize].end != scope.span.1
        {
            continue;
        }
        let mut candidates = file.named(file.text(src, rhs)).filter(|&other| {
            let source = &file.symbols[other];
            source.scope == scope.parent && file.visible(other, value.start, true)
        });
        let Some(other) = candidates.next() else {
            continue;
        };
        let source = &file.symbols[other];
        if candidates.next().is_some()
            || source.from > value.start
            || shorthand && (!source.rename_unsafe || source.from > file.tokens[if_token].start)
            || !matches!(
                source.kind,
                Kind::Parameter | Kind::Constant | Kind::Variable
            )
        {
            continue;
        }
        let Some(n) = file.token_at(source.at.0) else {
            continue;
        };
        if file.text(src, n + 1) != ":"
            || source.ty.is_empty()
            || file.text(src, n + 2) != source.ty.as_ref()
            || !file.tokens.get(n + 2).is_some_and(|t| t.kind == Tk::Ident)
            || file.text(src, n + 3) != "?"
            || !file.named(&source.ty).any(|i| {
                let ty = &file.symbols[i];
                file.scopes[ty.scope as usize].kind == ScopeKind::File
                    && matches!(
                        ty.kind,
                        Kind::Class | Kind::Struct | Kind::Interface | Kind::Enum
                    )
            })
            || file
                .named(&source.ty)
                .filter(|&i| {
                    let kind = file.symbols[i].kind;
                    kind.is_type() || matches!(kind, Kind::TypeParam | Kind::Import)
                })
                .count()
                != 1
        {
            continue;
        }
        // No double optional, generic/qualified type, casts or function type.
        let tail = n + 4;
        if !matches!(file.text(src, tail), "" | "=" | ";" | ")" | "," | "}") {
            let Some(next) = file.tokens.get(tail) else {
                continue;
            };
            if !matches!(source.kind, Kind::Constant | Kind::Variable)
                || !matches!(
                    file.text(src, tail),
                    "let" | "var" | "if" | "while" | "return"
                )
                || !src
                    .get(file.tokens[tail - 1].end as usize..next.start as usize)
                    .is_some_and(|gap| gap.contains(['\r', '\n']))
            {
                continue;
            }
        }
        inferred.push((id, source.ty.clone()));
    }
    for (id, ty) in inferred {
        file.symbols[id].ty = ty;
    }
}

struct Modern<'a>(Builder<'a>);

/// The shared type helper looks through Rust and C++ pointer-style wrappers.
/// In Kotlin and Swift an ordinary nominal generic, including a user-defined
/// Box<T> or Cell<T>, remains that nominal type. Do not guess that the first
/// type parameter's members belong directly to the wrapper itself.
fn nominal_type(b: &Builder<'_>, lo: usize, hi: usize) -> Box<str> {
    let lo = if b.lang == Lang::Swift && b.is(lo, "inout") {
        lo + 1
    } else {
        lo
    };
    let mut open = lo.saturating_add(1);
    while open + 1 < hi && b.is(open, ".") && b.kind(open + 1) == Some(Tk::Ident) {
        open += 2;
    }
    if lo < hi && b.kind(lo) == Some(Tk::Ident) && open < hi && b.is(open, "<") {
        let Some(close) = angles(b, open, hi) else {
            return "".into();
        };
        // A qualified nested type following a generic owner needs a more
        // complete proof. Don't misidentify the outer owner as its type.
        if close + 1 < hi && b.is(close + 1, ".") {
            return "".into();
        }
        b.type_name(lo, open)
    } else {
        b.type_name(lo, hi)
    }
}

impl Modern<'_> {
    /// Names coupled to implicit/unsupported bindings must not be edited as
    /// independent spellings. Retain readable outline/hover information.
    fn protect_implicit_bindings(&mut self) {
        let b = &mut self.0;
        let mut names = std::collections::HashSet::new();
        if b.lang == Lang::Swift {
            for i in 1..b.len() {
                // Optional-binding shorthand introduces an inner declaration
                // AND reads the same-spelled outer value without a second
                // token. Neither spelling may be changed independently.
                if b.any(i, &["let", "var"])
                    && b.any(i - 1, &["if", "guard", "while", ","])
                    && b.kind(i + 1) == Some(Tk::Ident)
                    && b.any(i + 2, &["{", ",", "else"])
                {
                    names.insert(b.text(i + 1));
                }
                // A closure capture list with an explicit alias creates a
                // local binding, not a reference to the outer spelling.
                if b.is(i, "[") && b.is(i - 1, "{") {
                    let end = b.close(i).min(b.len());
                    let mut k = i + 1;
                    while k < end {
                        if b.kind(k) == Some(Tk::Ident) && b.is(k + 1, "=") {
                            names.insert(b.text(k));
                        }
                        k = if b.any(k, &["(", "[", "{"]) {
                            b.close(k).saturating_add(1).max(k + 1)
                        } else {
                            k + 1
                        };
                    }
                }
            }
        } else {
            // An omitted single lambda parameter is called it. Without a
            // type-checked callee signature the implicit shadow is unknown.
            names.insert("it");
        }
        for sym in &mut b.file.symbols {
            if names.contains(sym.name.as_ref()) {
                sym.rename_unsafe = true;
            }
        }
    }

    fn swift(&self) -> bool {
        self.0.lang == Lang::Swift
    }
    fn jump(&self, i: usize, hi: usize) -> usize {
        self.0
            .mate
            .get(i)
            .copied()
            .filter(|&m| m != NONE && m as usize > i)
            .map_or(i + 1, |m| (m as usize + 1).min(hi))
    }
    fn ident(&self, i: usize) -> bool {
        self.0.ident(i) && self.0.text(i) != "_"
    }
    /// Signature start, including adjacent modifiers and simple @attributes.
    fn head_start(&self, i: usize) -> usize {
        let b = &self.0;
        let mut at = i;
        for _ in 0..64 {
            if at > 0 && MODIFIERS.contains(&b.text(at - 1)) && !b.newline_before(at) {
                at -= 1;
                continue;
            }
            if at >= 2 && b.is(at - 2, "@") && b.kind(at - 1) == Some(Tk::Ident) {
                at -= 2;
                continue;
            }
            if at > 0 && b.is(at - 1, ")") {
                let m = b.mate[at - 1];
                if m != NONE
                    && m >= 2
                    && b.is(m as usize - 2, "@")
                    && b.kind(m as usize - 1) == Some(Tk::Ident)
                {
                    at = m as usize - 2;
                    continue;
                }
            }
            break;
        }
        at
    }
    fn body(&mut self, lo: usize, hi: usize, parent: u32, depth: usize) {
        let mut i = lo;
        while i < hi {
            let next = self.statement(i, hi, parent, depth);
            i = next.max(i + 1).min(hi);
        }
    }
    fn statement(&mut self, i: usize, hi: usize, parent: u32, depth: usize) -> usize {
        let b = &self.0;
        if b.kind(i) == Some(Tk::Str) {
            return i + 1;
        }
        let word = b.text(i);
        if depth >= DEPTH && b.any(i, &["{", "(", "["]) {
            return self.jump(i, hi);
        }
        match word {
            "package" if !self.swift() => self.import(i, hi, parent, true),
            "import" => self.import(i, hi, parent, false),
            "class" if b.any(i + 1, &["func", "var", "let", "subscript"]) => i + 1,
            "struct" | "class" | "protocol" | "interface" | "enum" | "object" | "extension"
            | "actor"
                if depth < DEPTH =>
            {
                self.type_decl(i, hi, parent, depth)
            }
            "func" | "fun" | "init" | "constructor" | "subscript" if depth < DEPTH => {
                self.function(i, hi, parent, depth)
            }
            "let" | "var" | "val" => self.variable(i, hi, parent, depth),
            "typealias" | "associatedtype" => self.alias(i, hi, parent),
            "for" | "if" | "while" | "catch" if depth < DEPTH => self.control(i, hi, parent, depth),
            "case" if self.swift() && b.file.scopes[parent as usize].kind == ScopeKind::Type => {
                self.enum_cases(i, hi, parent)
            }
            "{" if depth < DEPTH => self.block(i, hi, parent, depth),
            "(" if depth < DEPTH => {
                let end = b.close(i).min(hi);
                self.arguments(i, end);
                self.body(i + 1, end, parent, depth + 1);
                end.saturating_add(1).min(hi)
            }
            "[" if depth < DEPTH => {
                let end = b.close(i).min(hi);
                self.body(i + 1, end, parent, depth + 1);
                end.saturating_add(1).min(hi)
            }
            "@" if b.kind(i + 1) == Some(Tk::Ident) => {
                self.0.mark(i + 1, Role::Ignore);
                i + 2
            }
            _ => i + 1,
        }
    }
    /// End of a declaration statement at an un-nested newline or separator.
    fn line_end(&self, lo: usize, hi: usize) -> usize {
        let b = &self.0;
        let mut i = lo;
        while i < hi {
            if b.any(i, &[";", "}"])
                || i > lo
                    && b.newline_before(i)
                    && !b.any(
                        i - 1,
                        &[
                            "=", ":", ",", "->", ".", "?.", "+", "-", "*", "/", "&&", "||", "?:",
                        ],
                    )
                    && !b.any(i, &[".", "?.", ",", "{"])
            {
                break;
            }
            i = self.jump(i, hi).max(i + 1);
        }
        i
    }
    /// Locate a declaration's body or expression body, avoiding nested types.
    fn header_end(&self, lo: usize, hi: usize) -> usize {
        let b = &self.0;
        let mut i = lo;
        while i < hi {
            if b.any(i, &["{", "=", ";", "}"])
                || b.newline_before(i)
                    && !b.any(
                        i,
                        &[
                            ":", "->", "throws", "rethrows", "async", "where", "?", "!", ",", "(",
                            "<",
                        ],
                    )
                    && !(i > 0 && b.any(i - 1, &[":", "->", ",", "where"]))
            {
                break;
            }
            if b.is(i, "<") {
                if let Some(end) = angles(b, i, hi) {
                    i = end + 1;
                    continue;
                }
            }
            i = self.jump(i, hi).max(i + 1);
        }
        i
    }
    fn end_at(&self, i: usize, hi: usize) -> u32 {
        if i < hi {
            self.0.end(i)
        } else {
            self.0.start(hi)
        }
    }
    fn import(&mut self, i: usize, hi: usize, parent: u32, package: bool) -> usize {
        let b = &self.0;
        let mut end = self.line_end(i + 1, hi);
        // In a Kotlin import the terminal wildcard is not a binary
        // multiplication operator. Do not consume the following declaration
        // as an expression continuation across the newline.
        if !self.swift() && !package {
            for k in i + 2..end {
                if b.is(k - 1, ".")
                    && b.is(k, "*")
                    && (k + 1 == hi || b.newline_before(k + 1) || b.is(k + 1, ";"))
                {
                    end = k + 1;
                    break;
                }
            }
        }
        let mut start = i + 1;
        if self.swift()
            && b.any(
                start,
                &[
                    "typealias",
                    "struct",
                    "class",
                    "enum",
                    "protocol",
                    "let",
                    "var",
                    "func",
                ],
            )
        {
            start += 1;
        }
        let stop = (start..end).find(|&k| b.is(k, "as")).unwrap_or(end);
        let names: Vec<usize> = (start..stop)
            .filter(|&k| b.kind(k) == Some(Tk::Ident))
            .collect();
        if package {
            self.0.file.namespace = names
                .iter()
                .map(|&k| b.text(k))
                .collect::<Vec<_>>()
                .join(".")
                .into();
            for k in names {
                self.0.mark(k, Role::Ignore);
            }
            return end;
        }
        let Some(&last) = names.last() else {
            return end;
        };
        let wildcard = b.is(stop.saturating_sub(1), "*");
        let module = names
            .iter()
            .map(|&k| b.text(k))
            .collect::<Vec<_>>()
            .join(".");
        let glob = wildcard || self.swift() && names.len() == 1;
        if wildcard {
            self.0.file.globs.push(module.into());
            for k in names {
                self.0.mark(k, Role::Ignore);
            }
            return end;
        }
        let glob_module = glob.then(|| module.clone());
        let binding = if stop < end && self.ident(stop + 1) {
            stop + 1
        } else {
            last
        };
        let (module, original) = if names.len() == 1 {
            (module, String::new())
        } else {
            (
                names[..names.len() - 1]
                    .iter()
                    .map(|&k| b.text(k))
                    .collect::<Vec<_>>()
                    .join("."),
                b.text(last).to_owned(),
            )
        };
        let full = (b.start(self.head_start(i)), b.end(end.saturating_sub(1)));
        if let Some(glob) = glob_module {
            self.0.file.globs.push(glob.into());
        }
        let id = self.0.import(parent, binding, &module, &original);
        self.0.sym(id).full = full;
        self.0.sym(id).head = full;
        for k in names {
            if k != binding && k != last {
                self.0.mark(k, Role::Ignore);
            }
        }
        if binding != last {
            self.0.alias_of(last, id);
        }
        end
    }
    fn type_decl(&mut self, i: usize, hi: usize, parent: u32, depth: usize) -> usize {
        let b = &self.0;
        let word = b.text(i);
        let companion =
            b.lang == Lang::Kotlin && word == "object" && i > 0 && b.is(i - 1, "companion");
        if word == "enum" && b.is(i + 1, "class") {
            return i + 1;
        }
        let extend = word == "extension";
        let kind = match word {
            "struct" => Kind::Struct,
            "enum" => Kind::Enum,
            "protocol" | "interface" => Kind::Interface,
            "class" if i > 0 && b.is(i - 1, "enum") => Kind::Enum,
            _ => Kind::Class,
        };
        let name = i + 1;
        if !self.ident(name) {
            if !self.swift()
                && word == "object"
                && i > 0
                && b.is(i - 1, "companion")
                && b.is(name, "{")
                && !b.file.scopes[parent as usize].owner.is_empty()
            {
                let end = b.close(name).min(hi);
                let owner = b.file.scopes[parent as usize].owner.clone();
                let full = (b.start(i - 1), self.end_at(end, hi));
                let inner = type_scope(&mut self.0, &owner, full, parent);
                let first = self.0.file.symbols.len();
                self.body(name + 1, end, inner, depth + 1);
                for sym in &mut self.0.file.symbols[first..] {
                    if sym.scope == inner {
                        sym.rename_unsafe = true;
                    }
                }
                return end.saturating_add(1).min(hi);
            }
            return i + 1;
        }
        let owner = b.text(name).to_owned();
        let mut next = name + 1;
        let generics = if b.is(next, "<") {
            angles(b, next, hi).map(|e| {
                let s = next + 1;
                next = e + 1;
                (s, e)
            })
        } else {
            None
        };
        // Kotlin's primary constructor may spell out the keyword, normally
        // with a visibility modifier. Recognize only that exact prefix;
        // arbitrary annotations or malformed constructor headers decline.
        let mut ctor_open = next;
        if !self.swift() {
            if b.any(ctor_open, &["private", "protected", "public", "internal"])
                && b.is(ctor_open + 1, "constructor")
            {
                ctor_open += 1;
            }
            if b.is(ctor_open, "constructor") && b.is(ctor_open + 1, "(") {
                ctor_open += 1;
            }
        }
        let constructor = if !self.swift() && b.is(ctor_open, "(") {
            let o = ctor_open;
            let e = b.close(o).min(hi);
            next = e.saturating_add(1).min(hi);
            Some((o, e))
        } else {
            None
        };
        let h = self.header_end(next, hi);
        let open = if b.is(h, "{") { Some(h) } else { None };
        let end = open.map_or_else(|| h.saturating_sub(1).max(name), |o| b.close(o).min(hi));
        let start = b.start(self.head_start(i));
        let full = (start, self.end_at(end, hi).max(b.end(name)));
        let head = (start, open.map_or(full.1, |o| b.start(o)).max(b.end(name)));
        let mut bases = Vec::new();
        if let Some(colon) = (next..h).find(|&k| b.is(k, ":")) {
            for (a, z) in parts(b, colon + 1, h) {
                let name = nominal_type(b, a, z);
                if !name.is_empty() {
                    bases.push(name)
                }
            }
        }
        let args = constructor.map(|(a, e)| (b.end(a), b.start(e).max(b.end(a))));
        if !extend {
            let id = self.0.declare(parent, kind, name);
            let s = self.0.sym(id);
            s.full = full;
            s.head = head;
            s.bases = bases;
            s.args = args;
        }
        if let Some(o) = open {
            let inner = type_scope(&mut self.0, &owner, full, parent);
            if let Some((a, z)) = generics {
                self.type_params(a, z, inner);
            }
            if let Some((a, z)) = constructor {
                self.primary_params(a, z, inner);
            }
            let mut body = o + 1;
            if kind == Kind::Enum && !self.swift() {
                body = self.kotlin_enum(body, end, inner);
            }
            let first = self.0.file.symbols.len();
            self.body(body, end, inner, depth + 1);
            if companion {
                for sym in &mut self.0.file.symbols[first..] {
                    if sym.scope == inner {
                        sym.rename_unsafe = true;
                    }
                }
            }
            end.saturating_add(1).min(hi)
        } else {
            if let Some((a, z)) = constructor {
                let inner = type_scope(&mut self.0, &owner, full, parent);
                self.primary_params(a, z, inner);
                if let Some((a, z)) = generics {
                    self.type_params(a, z, inner);
                }
            }
            end.saturating_add(1).min(hi)
        }
    }
    fn type_params(&mut self, a: usize, z: usize, scope: u32) {
        for (lo, hi) in parts(&self.0, a, z) {
            if let Some(n) = (lo..hi)
                .find(|&n| self.ident(n) && !matches!(self.0.text(n), "in" | "out" | "reified"))
            {
                let ty = if self.0.is(n + 1, ":") {
                    nominal_type(&self.0, n + 2, hi)
                } else {
                    "".into()
                };
                let id = self.0.declare(scope, Kind::TypeParam, n);
                self.0.sym(id).ty = ty;
            }
        }
    }
    fn primary_params(&mut self, a: usize, z: usize, parent: u32) {
        let span = (self.0.start(a), self.0.start(z).max(self.0.end(a)));
        let local = scope(&mut self.0, ScopeKind::Function, span, parent);
        self.params(a + 1, z, parent, true);
        // Primary constructor parameters without val/var are not properties.
        for (lo, hi) in parts(&self.0, a + 1, z) {
            if (lo..hi).any(|i| self.0.any(i, &["val", "var"])) {
                continue;
            }
            let Some(c) = (lo..hi).find(|&i| self.0.is(i, ":")) else {
                continue;
            };
            let Some(n) = (lo..c).rev().find(|&i| self.ident(i)) else {
                continue;
            };
            let ty = nominal_type(&self.0, c + 1, hi);
            let id = self.0.declare(local, Kind::Parameter, n);
            self.0.sym(id).ty = ty;
        }
    }
    fn params(&mut self, a: usize, z: usize, scope: u32, primary: bool) {
        for (lo, hi) in parts(&self.0, a, z) {
            let b = &self.0;
            let Some(c) = (lo..hi).find(|&k| b.is(k, ":")) else {
                continue;
            };
            let Some(n) = (lo..c).rev().find(|&k| self.ident(k)) else {
                continue;
            };
            let property = primary && (lo..n).any(|k| b.any(k, &["val", "var"]));
            if primary && !property {
                continue;
            } // plain primary params are not type members
            let ty = nominal_type(b, c + 1, hi);
            let full = (b.start(lo), b.end(hi.saturating_sub(1)));
            let id = self.0.declare(
                scope,
                if property {
                    Kind::Field
                } else {
                    Kind::Parameter
                },
                n,
            );
            let p = self.0.sym(id);
            p.ty = ty;
            p.full = full;
            p.head = full;
            if self.swift() {
                for k in lo..n {
                    if self.ident(k) {
                        self.0.mark(k, Role::Ignore)
                    }
                }
            }
        }
    }
    fn function(&mut self, i: usize, hi: usize, parent: u32, depth: usize) -> usize {
        let b = &self.0;
        let word = b.text(i);
        let ctor = matches!(word, "init" | "constructor");
        let sub = word == "subscript";
        if ctor && b.file.scopes[parent as usize].kind != ScopeKind::Type {
            return i + 1;
        }
        let mut name = if ctor || sub { i } else { i + 1 };
        let mut next = if ctor || sub { i + 1 } else { name };
        // The optionality marker belongs to a Swift failable initializer,
        // not its parameter list. Keep the original signature span and
        // ordinary constructor identity exactly as for nonfailable init.
        if self.swift() && word == "init" && b.any(next, &["?", "!"]) && b.is(next + 1, "(") {
            next += 1;
        }
        let generic_before = if b.is(next, "<") {
            angles(b, next, hi).map(|e| {
                let a = next + 1;
                next = e + 1;
                name = next;
                (a, e)
            })
        } else {
            None
        };
        let mut extension = None;
        if !ctor && !sub {
            if !self.ident(name) {
                return i + 1;
            }
            next = name + 1;
            if !self.swift() && b.is(next, ".") && self.ident(next + 1) {
                extension = Some(b.text(name).to_owned());
                name = next + 1;
                next = name + 1;
            }
        }
        let generic_after = if b.is(next, "<") {
            angles(b, next, hi).map(|e| {
                let a = next + 1;
                next = e + 1;
                (a, e)
            })
        } else {
            None
        };
        if !b.is(next, "(") {
            return i + 1;
        }
        let close = b.close(next).min(hi);
        let h = self.header_end(close.saturating_add(1).min(hi), hi);
        let open = if b.is(h, "{") { Some(h) } else { None };
        let expression = b.is(h, "=");
        let end = open.map_or_else(
            || {
                if expression {
                    self.line_end(h + 1, hi).saturating_sub(1).max(name)
                } else {
                    h.saturating_sub(1).max(close.min(hi))
                }
            },
            |o| b.close(o).min(hi),
        );
        let start = b.start(self.head_start(i));
        let full = (start, self.end_at(end, hi).max(b.end(name)));
        let head = (
            start,
            if open.is_some() || expression {
                b.start(h)
            } else {
                full.1
            },
        );
        let ty = if ctor {
            b.file.scopes[parent as usize].owner.clone()
        } else {
            (close.saturating_add(1)..h)
                .find(|&k| b.is(k, if self.swift() { "->" } else { ":" }))
                .map_or("".into(), |k| nominal_type(b, k + 1, h))
        };
        let args = (b.end(next), b.start(close).max(b.end(next)));
        let type_member = b.file.scopes[parent as usize].kind == ScopeKind::Type;
        let id = self.0.declare(
            parent,
            if ctor {
                Kind::Constructor
            } else if type_member || extension.is_some() {
                Kind::Method
            } else {
                Kind::Function
            },
            name,
        );
        let f = self.0.sym(id);
        f.full = full;
        f.head = (head.0, head.1.max(f.at.1));
        f.args = Some(args);
        f.ty = ty;
        if let Some(ref ty) = extension {
            f.container = ty.clone().into();
        }
        let scope_parent = if let Some(ty) = extension {
            type_scope(&mut self.0, &ty, full, parent)
        } else {
            parent
        };
        let inner = scope(&mut self.0, ScopeKind::Function, full, scope_parent);
        for (a, z) in [generic_before, generic_after].into_iter().flatten() {
            self.type_params(a, z, inner);
        }
        self.params(next + 1, close, inner, false);
        if let Some(o) = open {
            self.body(o + 1, end, inner, depth + 1);
        } else if expression {
            self.body(h + 1, end.saturating_add(1).min(hi), inner, depth + 1);
        }
        end.saturating_add(1).min(hi)
    }
    fn variable(&mut self, i: usize, hi: usize, parent: u32, depth: usize) -> usize {
        let b = &self.0;
        let mut a = i + 1;
        let mut names = Vec::new();
        if b.is(a, "(") {
            let z = b.close(a).min(hi);
            for (x, y) in parts(b, a + 1, z) {
                if y == x + 1 && self.ident(x) {
                    names.push(x)
                }
            }
            a = z.saturating_add(1).min(hi);
        } else if self.ident(a) {
            names.push(a);
            a += 1;
        } else {
            return i + 1;
        }
        let end = if a >= hi || b.newline_before(a) && !b.any(a, &[":", "=", "{"]) {
            a
        } else {
            self.line_end(a, hi).max(a)
        };
        // A computed property without a top-level initializer owns
        // an accessor scope. Keep the current parser for navigation, but
        // don't certify names in that body as the surrounding type's names.
        // In Kotlin distinguish an explicit get()/set(...) block from a
        // trailing lambda or other brace in an ordinary property expression.
        let accessor = if b.file.scopes[parent as usize].kind == ScopeKind::Type {
            let mut k = a;
            let mut found = None;
            while k < end && !b.is(k, "=") {
                let body = if self.swift() && b.is(k, "{") {
                    Some(k)
                } else if !self.swift() && b.any(k, &["get", "set"]) && b.is(k + 1, "(") {
                    let body = b.close(k + 1).saturating_add(1);
                    (body < end && b.is(body, "{")).then_some(body)
                } else {
                    None
                };
                if let Some(body) = body {
                    found = Some((body + 1, b.close(body).min(end)));
                    break;
                }
                k = self.jump(k, end).max(k + 1);
            }
            found
        } else {
            None
        };
        let eq = (a..end).find(|&k| b.is(k, "="));
        let ty = if b.is(a, ":") {
            nominal_type(b, a + 1, eq.unwrap_or(end))
        } else if names.len() == 1 {
            // A call marker denotes the entire initializer, never only its
            // first subexpression (e.g. make().other(), make() ?: fallback).
            eq.filter(|&k| {
                self.ident(k + 1)
                    && b.is(k + 2, "(")
                    && b.mate
                        .get(k + 2)
                        .is_some_and(|&z| z != NONE && z as usize + 1 == end)
            })
            .map_or("".into(), |k| format!("{}()", b.text(k + 1)).into())
        } else {
            "".into()
        };
        let full = (
            b.start(self.head_start(i)),
            b.end(end.saturating_sub(1))
                .max(b.end(*names.last().unwrap_or(&i))),
        );
        let kind = if b.file.scopes[parent as usize].kind == ScopeKind::Type {
            Kind::Field
        } else if b.any(i, &["let", "val"]) {
            Kind::Constant
        } else {
            Kind::Variable
        };
        for name in names {
            let id = self.0.declare(parent, kind, name);
            let v = self.0.sym(id);
            v.full = full;
            v.head = full;
            v.ty = ty.clone();
            v.from = full.1;
        }
        if let Some((lo, hi)) = accessor {
            self.0.mark_rename_opaque(lo, hi);
        }
        if let Some(k) = eq {
            if depth < DEPTH {
                self.body(k + 1, end, parent, depth + 1);
            }
        }
        end.max(i + 1)
    }
    fn alias(&mut self, i: usize, hi: usize, parent: u32) -> usize {
        let b = &self.0;
        let n = i + 1;
        if !self.ident(n) {
            return i + 1;
        }
        let end = self.line_end(n + 1, hi).max(n + 1);
        let eq = (n + 1..end).find(|&k| b.is(k, "="));
        let ty = eq.map_or("".into(), |k| nominal_type(b, k + 1, end));
        let full = (b.start(self.head_start(i)), b.end(end - 1));
        let kind = if b.is(i, "associatedtype") {
            Kind::TypeParam
        } else {
            Kind::TypeAlias
        };
        let id = self.0.declare(parent, kind, n);
        let s = self.0.sym(id);
        s.full = full;
        s.head = full;
        s.ty = ty;
        end
    }
    fn control(&mut self, i: usize, hi: usize, parent: u32, depth: usize) -> usize {
        let b = &self.0;
        let mut h = i + 1;
        while h < hi && !b.is(h, "{") {
            if b.any(h, &[";", "}"])
                || h > i + 1
                    && b.newline_before(h)
                    && b.any(
                        h,
                        &[
                            "func", "fun", "class", "struct", "let", "val", "var", "return",
                        ],
                    )
            {
                return i + 1;
            }
            h = self.jump(h, hi).max(h + 1);
        }
        if !b.is(h, "{") {
            return i + 1;
        }
        let z = b.close(h).min(hi);
        let full = (b.start(i), self.end_at(z, hi));
        let kind = b.text(i);
        let mut a = i + 1;
        let mut stop = h;
        if !self.swift() && b.is(a, "(") {
            stop = b.close(a).min(h);
            a += 1;
        }
        let mut binds = Vec::new();
        if kind == "for" {
            if b.is(a, "(") {
                let end = b.close(a).min(stop);
                for (x, y) in parts(b, a + 1, end) {
                    if y == x + 1 && self.ident(x) {
                        binds.push((x, "".into()));
                    }
                }
            } else if self.ident(a) && b.is(a + 1, "in") {
                binds.push((a, "".into()));
            }
        }
        if kind == "catch" && self.ident(a) && b.is(a + 1, ":") {
            binds.push((a, nominal_type(b, a + 2, stop)));
        }
        if self.swift() && matches!(kind, "if" | "while" | "catch") {
            let mut k = a;
            while k < stop {
                if b.any(k, &["let", "var"]) && self.ident(k + 1) {
                    binds.push((k + 1, "".into()));
                }
                k = self.jump(k, stop).max(k + 1);
            }
        }
        let from = b.start(h);
        let inner = scope(&mut self.0, ScopeKind::Block, full, parent);
        for (n, ty) in binds {
            let id = self.0.declare(inner, Kind::Variable, n);
            let s = self.0.sym(id);
            s.from = from;
            s.ty = ty;
        }
        // The control header previously skipped the ordinary call-label
        // parser. Reuse its Swift ':' and Kotlin '=' argument classification
        // for nested call lists; a label is not an enclosing local variable.
        for k in i + 1..h {
            if self.0.is(k, "(") {
                let end = self.0.close(k).min(h);
                self.arguments(k, end);
            }
        }
        self.body(h + 1, z, inner, depth + 1);
        z.saturating_add(1).min(hi)
    }
    fn block(&mut self, i: usize, hi: usize, parent: u32, depth: usize) -> usize {
        let b = &self.0;
        let z = b.close(i).min(hi);
        let full = (b.start(i), self.end_at(z, hi));
        let mut a = i + 1;
        let mut k = a;
        let mut arrow = None;
        // Lambda parameters must form the leading header; stop immediately at
        // any expression or declaration rather than scan the whole block.
        while k < z && k - a < 128 {
            if b.is(k, if self.swift() { "in" } else { "->" }) {
                arrow = Some(k);
                break;
            }
            if b.any(
                k,
                &[
                    ";", "{", "=", "let", "var", "val", "return", "if", "for", "fun", "func",
                ],
            ) || b.newline_before(k) && k > a
            {
                break;
            }
            k = self.jump(k, z).max(k + 1);
        }
        let inner = scope(
            &mut self.0,
            if arrow.is_some() {
                ScopeKind::Function
            } else {
                ScopeKind::Block
            },
            full,
            parent,
        );
        if let Some(e) = arrow {
            // Swift closure capture lists can precede either a simple or
            // a parenthesized parameter list. The list itself is not a
            // parameter; aliased captures remain protected by the
            // conservative rename guard above.
            if self.swift() && self.0.is(a, "[") && self.0.close(a) < e {
                a = self.0.close(a) + 1;
            }
            let mut end = e;
            if self.0.is(a, "(") && self.0.close(a) < e {
                end = self.0.close(a);
                a += 1;
            }
            for (lo, hi) in parts(&self.0, a, end) {
                if self.ident(lo) && (lo + 1 == hi || self.0.is(lo + 1, ":")) {
                    let ty = if self.0.is(lo + 1, ":") {
                        nominal_type(&self.0, lo + 2, hi)
                    } else {
                        "".into()
                    };
                    let id = self.0.declare(inner, Kind::Parameter, lo);
                    self.0.sym(id).ty = ty;
                }
            }
            a = e + 1;
        }
        self.body(a, z, inner, depth + 1);
        z.saturating_add(1).min(hi)
    }
    fn enum_cases(&mut self, i: usize, hi: usize, parent: u32) -> usize {
        let end = self.line_end(i + 1, hi);
        let owner = self.0.file.scopes[parent as usize].owner.clone();
        for (a, _) in parts(&self.0, i + 1, end) {
            if self.ident(a) {
                let id = self.0.declare(parent, Kind::EnumMember, a);
                self.0.sym(id).ty = owner.clone();
            }
        }
        end
    }
    fn kotlin_enum(&mut self, mut i: usize, hi: usize, parent: u32) -> usize {
        let owner = self.0.file.scopes[parent as usize].owner.clone();
        while i < hi && self.ident(i) {
            let n = i;
            i += 1;
            if self.0.is(i, "(") {
                i = self.jump(i, hi);
            }
            if self.0.is(i, "{") {
                i = self.jump(i, hi);
            }
            if i == hi || self.0.any(i, &[",", ";"]) {
                let id = self.0.declare(parent, Kind::EnumMember, n);
                self.0.sym(id).ty = owner.clone();
            } else {
                break;
            }
            if self.0.is(i, ",") {
                i += 1;
            } else {
                break;
            }
        }
        i
    }
    fn arguments(&mut self, i: usize, end: usize) {
        if i == 0 || !self.ident(i - 1) {
            return;
        }
        let op = if self.swift() { ":" } else { "=" };
        for (a, z) in parts(&self.0, i + 1, end) {
            if self.ident(a) && a + 1 < z && self.0.is(a + 1, op) {
                self.0.mark(a, Role::Member);
            }
        }
    }
}
