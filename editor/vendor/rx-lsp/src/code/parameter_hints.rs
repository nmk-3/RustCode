//! Read-only parameter name hints for exact ordinary same-file free calls.
//! This is not signature recovery, overload resolution or expression
//! inference. Every parameter is a parser declaration in the exact
//! enclosing function and every argument is a bounded primitive literal.
use super::super::{
    index::Source,
    keywords,
    model::{Kind, ScopeKind, Span, Tk, NONE},
};
use crate::scan::Lang;
use serde_json::{json, Value};
use std::{collections::HashMap, ops::Range};

const MAX_FUNCTIONS: usize = 128;
const MAX_PARAMS: usize = 16;
const MAX_HEADER_TOKENS: usize = 128;

fn text(source: &Source, i: usize) -> &str {
    source.file.text(&source.text, i)
}

fn ident(source: &Source, i: usize) -> bool {
    let word = text(source, i);
    let mut bytes = word.bytes();
    source
        .file
        .tokens
        .get(i)
        .is_some_and(|t| t.kind == Tk::Ident)
        && word.len() <= 64
        && word != "_"
        && bytes
            .next()
            .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && !keywords(source.file.lang).contains(&word)
}

fn pair(source: &Source, open: usize, left: &str, right: &str) -> Option<usize> {
    if text(source, open) != left {
        return None;
    }
    let f = &source.file;
    let end = *f.mate.get(open)? as usize;
    (end > open && text(source, end) == right && f.mate.get(end) == Some(&(open as u32)))
        .then_some(end)
}

fn primitive(source: &Source, i: usize) -> bool {
    let word = text(source, i);
    source
        .file
        .tokens
        .get(i)
        .is_some_and(|t| t.kind == Tk::Ident)
        && source.file.named(word).next().is_none()
        && match source.file.lang {
            Lang::Rust => matches!(
                word,
                "bool"
                    | "char"
                    | "i8"
                    | "i16"
                    | "i32"
                    | "i64"
                    | "i128"
                    | "isize"
                    | "u8"
                    | "u16"
                    | "u32"
                    | "u64"
                    | "u128"
                    | "usize"
                    | "f32"
                    | "f64"
            ),
            Lang::Go => matches!(
                word,
                "bool"
                    | "string"
                    | "byte"
                    | "rune"
                    | "int"
                    | "int8"
                    | "int16"
                    | "int32"
                    | "int64"
                    | "uint"
                    | "uint8"
                    | "uint16"
                    | "uint32"
                    | "uint64"
                    | "uintptr"
                    | "float32"
                    | "float64"
            ),
            _ => false,
        }
}

fn parameter(source: &Source, i: usize, span: Span) -> Option<usize> {
    let f = &source.file;
    let t = f.tokens.get(i)?;
    let id = f.declaration(i)?;
    let s = f.symbols.get(id)?;
    (ident(source, i)
        && s.kind == Kind::Parameter
        && s.at == (t.start, t.end)
        && s.name.as_ref() == text(source, i)
        && !s.rename_unsafe
        && s.import.is_none()
        && f.scope_of.get(i).copied() == Some(s.scope)
        && f.scopes
            .get(s.scope as usize)
            .is_some_and(|sc| sc.kind == ScopeKind::Function && sc.span == span))
    .then_some(id)
}

struct Param<'a> {
    name: &'a str,
    ty: &'a str,
}

struct Signature<'a> {
    id: usize,
    params: Vec<Param<'a>>,
}

fn signature(source: &Source, id: usize) -> Option<Signature<'_>> {
    let f = &source.file;
    let s = f.symbols.get(id)?;
    if s.kind != Kind::Function
        || s.scope != 0
        || !s.container.is_empty()
        || s.rename_unsafe
        || s.import.is_some()
    {
        return None;
    }
    let name = f.tokens.partition_point(|t| t.start < s.at.0);
    let kw = name.checked_sub(1)?;
    if !ident(source, name)
        || f.declaration(name) != Some(id)
        || text(source, name) != s.name.as_ref()
        || text(source, kw) != if f.lang == Lang::Rust { "fn" } else { "func" }
        || f.tokens[kw].start != s.full.0
    {
        return None;
    }
    let mut names = f.named(&s.name);
    if names.next() != Some(id) || names.next().is_some() {
        return None;
    }
    let open = name + 1;
    let close = pair(source, open, "(", ")")?;
    if close - open > MAX_HEADER_TOKENS
        || s.args != Some((f.tokens[open].end, f.tokens[close].start))
    {
        return None;
    }
    // Exact ordinary definition, not a declaration, receiver or generic.
    let mut body = close + 1;
    if f.lang == Lang::Rust && text(source, body) == "->" && primitive(source, body + 1) {
        body += 2;
    } else if f.lang == Lang::Go && primitive(source, body) {
        body += 1;
    }
    let body_end = pair(source, body, "{", "}")?;
    if s.full.1 != f.tokens[body_end].end || s.head.1 != f.tokens[body - 1].end {
        return None;
    }
    let mut params: Vec<Param<'_>> = Vec::new();
    let mut i = open + 1;
    while i < close {
        if f.lang == Lang::Rust {
            let param_id = parameter(source, i, s.full)?;
            if text(source, i + 1) != ":" || !primitive(source, i + 2) {
                return None;
            }
            let ty = text(source, i + 2);
            if f.symbols[param_id].ty.as_ref() != ty {
                return None;
            }
            let name = text(source, i);
            if params.len() >= MAX_PARAMS || params.iter().any(|p| p.name == name) {
                return None;
            }
            params.push(Param { name, ty });
            i += 3;
        } else {
            // Go grouped declaration (width, height int, label string).
            let mut group = Vec::new();
            loop {
                let param_id = parameter(source, i, s.full)?;
                let name = text(source, i);
                if params.len() + group.len() >= MAX_PARAMS
                    || params.iter().any(|p| p.name == name)
                    || group.iter().any(|&(n, _)| n == name)
                {
                    return None;
                }
                group.push((name, param_id));
                i += 1;
                if i >= close || text(source, i) != "," {
                    break;
                }
                i += 1;
            }
            if i >= close || !primitive(source, i) || f.declaration(i).is_some() {
                return None;
            }
            let ty = text(source, i);
            for (name, param_id) in group {
                if f.symbols[param_id].ty.as_ref() != ty {
                    return None;
                }
                params.push(Param { name, ty });
            }
            i += 1;
        }
        if i == close {
            break;
        }
        if text(source, i) != "," {
            return None;
        }
        i += 1;
    }
    (i == close && !params.is_empty()).then_some(Signature { id, params })
}

fn function_context(source: &Source, mut scope: u32) -> bool {
    for _ in 0..32 {
        let Some(sc) = source.file.scopes.get(scope as usize) else {
            return false;
        };
        if sc.kind == ScopeKind::Function {
            return true;
        }
        if sc.kind != ScopeKind::Block || sc.parent == NONE || sc.parent == scope {
            return false;
        }
        scope = sc.parent;
    }
    false
}

fn compatible_literal(source: &Source, at: usize, ty: &str) -> bool {
    let f = &source.file;
    let word = text(source, at);
    let Some(t) = f.tokens.get(at) else {
        return false;
    };
    if word.len() > 128 {
        return false;
    }
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let integer = |s: &str| {
        s.len() <= 3
            && digits(s)
            && (f.lang == Lang::Rust || s.len() == 1 || !s.starts_with('0'))
            && s.parse::<u8>().is_ok_and(|n| n <= 127)
    };
    let decimal = |s: &str| {
        s.len() <= 16
            && s.split_once('.').is_some_and(|(a, b)| {
                digits(a)
                    && digits(b)
                    && (f.lang == Lang::Rust || a.len() == 1 || !a.starts_with('0'))
            })
            && s.parse::<f32>().is_ok_and(f32::is_finite)
    };
    let plain_string = |quote: char| {
        word.strip_prefix(quote)
            .and_then(|s| s.strip_suffix(quote))
            .is_some_and(|body| {
                (quote != '\'' || body.chars().count() == 1)
                    && !body
                        .chars()
                        .any(|c| c.is_control() || c == '\\' || c == quote)
            })
    };
    match (f.lang, t.kind, ty) {
        // Rust true/false are keywords. Go's predeclared constants may be
        // shadowed in another package file, so do not treat them as literals.
        (Lang::Rust, Tk::Ident, "bool") => matches!(word, "true" | "false"),
        (Lang::Rust, Tk::Str, "char") => plain_string('\''),
        (Lang::Go, Tk::Str, "string") => plain_string('"'),
        (Lang::Rust, Tk::Number, "f32" | "f64") => {
            decimal(word)
                || word
                    .strip_suffix(ty)
                    .is_some_and(|s| decimal(s) || integer(s))
        }
        (Lang::Go, Tk::Number, "float32" | "float64") => decimal(word) || integer(word),
        (Lang::Rust, Tk::Number, t) if t != "bool" && t != "char" => {
            integer(word) || word.strip_suffix(ty).is_some_and(integer)
        }
        (Lang::Go, Tk::Number, t) if t != "bool" && t != "string" => integer(word),
        _ => false,
    }
}

/// Uses the identity of the actual lexical call target, never a matching
/// display name. Only exact full positional literal lists provide hints.
fn call_args(source: &Source, callee: usize, sig: &Signature<'_>) -> Option<Vec<usize>> {
    let f = &source.file;
    let token = f.tokens.get(callee)?;
    let scope = *f.scope_of.get(callee)?;
    if !function_context(source, scope)
        || f.declaration(callee).is_some()
        || f.aliased.contains_key(&(callee as u32))
        || f.roles.contains_key(&(callee as u32))
        || callee
            .checked_sub(1)
            .is_some_and(|i| matches!(text(source, i), "." | "::" | "->" | "!" | "#"))
        || f.lookup(text(source, callee), scope, token.start, |_| true) != Some(sig.id)
    {
        return None;
    }
    let open = callee + 1;
    let close = pair(source, open, "(", ")")?;
    if close - open > MAX_HEADER_TOKENS {
        return None;
    }
    let mut args = Vec::new();
    let mut i = open + 1;
    for p in &sig.params {
        if i >= close || !compatible_literal(source, i, p.ty) {
            return None;
        }
        // A newline after a Go argument inserts a semicolon, which cannot
        // be the argument separator inside a call.
        if f.lang == Lang::Go
            && source
                .text
                .get(f.tokens[i].end as usize..f.tokens[i + 1].start as usize)?
                .contains('\n')
        {
            return None;
        }
        args.push(i);
        i += 1;
        if i < close {
            if text(source, i) != "," {
                return None;
            }
            i += 1;
        }
    }
    (i == close).then_some(args)
}

pub(super) fn encode(source: &Source, requested: Range<usize>, cap: usize) -> Vec<Value> {
    let f = &source.file;
    if cap == 0 || !matches!(f.lang, Lang::Rust | Lang::Go) || !f.globs.is_empty() {
        return Vec::new();
    }
    let mut signatures = HashMap::new();
    for (id, s) in f.symbols.iter().enumerate() {
        if signatures.len() >= MAX_FUNCTIONS {
            break;
        }
        if let Some(sig) = signature(source, id) {
            signatures.insert(s.name.as_ref(), sig);
        }
    }
    if signatures.is_empty() {
        return Vec::new();
    }
    let mut hints = Vec::new();
    for (i, t) in f.tokens.iter().enumerate() {
        if hints.len() >= cap || t.start as usize >= requested.end {
            break;
        }
        if t.kind != Tk::Ident || text(source, i + 1) != "(" {
            continue;
        }
        let Some(sig) = signatures.get(text(source, i)) else {
            continue;
        };
        let Some(args) = call_args(source, i, sig) else {
            continue;
        };
        for (&arg, p) in args.iter().zip(&sig.params) {
            if hints.len() >= cap {
                break;
            }
            let at = f.tokens[arg].start as usize;
            if requested.contains(&at) {
                let (line, character) = source.lines.position(&source.text, at as u32);
                hints.push(json!({"position":{"line":line,"character":character},"label":format!("{}:",p.name),"kind":2,"paddingRight":true}));
            }
        }
    }
    hints
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hints(lang: Lang, src: &str, range: Range<usize>) -> Vec<Value> {
        let uri = if lang == Lang::Rust {
            "file:///p.rs"
        } else {
            "file:///p.go"
        };
        let source = Source::new(uri.into(), lang, src.into()).unwrap();
        super::super::encode(&source, range)
    }

    #[test]
    fn ordinary_direct_calls_have_read_only_parameter_labels() {
        for (lang, src) in [
            (Lang::Rust,"fn resize(width:u32,height:u32){} fn run(){/*🙂*/resize(120,80);let x=1u8;}"),
            (Lang::Go,"package p\nfunc resize(width,height int){}\nfunc run(){/*🙂*/resize(120,80);x:=1;_=x}"),
        ] {
            let found=hints(lang,src,0..src.len());
            let parameters: Vec<_>=found.iter().filter(|h|h["kind"]==2).collect();
            assert_eq!(parameters.len(),2,"{lang:?}: {found:?}");
            for (hint,label,value) in [(parameters[0],"width:","120"),(parameters[1],"height:","80")] {
                let at=src.find(value).unwrap();
                let prefix=&src[..at];
                let line=prefix.matches('\n').count();
                let col=prefix.rsplit('\n').next().unwrap().encode_utf16().count();
                assert_eq!(hint["position"],json!({"line":line,"character":col}));
                assert_eq!(hint["label"],label);
                assert_eq!(hint["paddingRight"],true);
                assert!(hint.get("textEdits").is_none());
                let just=hints(lang,src,at..at+1);
                assert_eq!(just.len(),1,"{just:?}");
                assert_eq!(&just[0],hint);
                assert!(hints(lang,src,at-1..at).iter().all(|h| h["kind"]!=2));
            }
            assert!(found.iter().any(|h|h["kind"]==1),"{found:?}");
        }
        let rust = "fn draw(enabled:bool,code:char,scale:f32){} fn run(){draw(true,'a',1.5f32);}";
        let found = hints(Lang::Rust, rust, 0..rust.len());
        assert_eq!(
            found
                .iter()
                .map(|h| h["label"].as_str().unwrap())
                .collect::<Vec<_>>(),
            ["enabled:", "code:", "scale:"]
        );
        let go="package p\nfunc draw(label string,x,y int)int{return x+y}\nfunc run(){draw(\"a\",1,2)}";
        let found = hints(Lang::Go, go, 0..go.len());
        assert_eq!(
            found
                .iter()
                .map(|h| h["label"].as_str().unwrap())
                .collect::<Vec<_>>(),
            ["label:", "x:", "y:"]
        );
    }

    #[test]
    fn no_guessed_parameter_mapping_or_type_hint_budget_regression() {
        for (lang,src) in [
            (Lang::Rust,"fn resize(w:u32,h:u32){} fn run(){resize(1);}"),
            (Lang::Rust,"fn resize(w:u32,h:u32){} fn run(){resize(1,2,3);}"),
            (Lang::Rust,"fn resize(w:u32,h:u32){} fn run(){resize(1+1,2);}"),
            (Lang::Rust,"fn resize(w:u32,h:u32){} fn run(){resize(1i32,2);}"),
            (Lang::Rust,"fn resize(w:u32,h:u32){} fn run(){let resize=|a:u32,b:u32|{};resize(1,2);}"),
            (Lang::Rust,"fn resize(w:u32,h:u32){} fn run(){let alias=resize;alias(1,2);}"),
            (Lang::Rust,"fn resize<T>(w:T,h:T){} fn run(){resize(1,2);}"),
            (Lang::Rust,"fn resize(w:u32,h:u32){} fn run(){crate::resize(1,2);}"),
            (Lang::Rust,"struct S;impl S{fn resize(&self,w:u32,h:u32){}} fn run(){S.resize(1,2);}"),
            (Lang::Rust,"fn resize(w:u32,h:u32){} fn run(){let x=1u32;resize(x,2);}"),
            (Lang::Go,"package p\nfunc resize(w,h int){}\nfunc run(){resize(1)}"),
            (Lang::Go,"package p\nfunc resize(w,h int){}\nfunc run(){resize(1,2,3)}"),
            (Lang::Go,"package p\nfunc resize(w,h int){}\nfunc run(){resize(1+1,2)}"),
            (Lang::Go,"package p\nfunc resize(w,h int){}\nfunc run(){resize:=func(a,b int){};resize(1,2)}"),
            (Lang::Go,"package p\nfunc resize(w,h int){}\nfunc run(){alias:=resize;alias(1,2)}"),
            (Lang::Go,"package p\nfunc resize(w int,h ...int){}\nfunc run(){resize(1,2)}"),
            (Lang::Go,"package p\nfunc resize[T any](w,h T){}\nfunc run(){resize(1,2)}"),
            (Lang::Go,"package p\nfunc resize(int,int){}\nfunc run(){resize(1,2)}"),
            (Lang::Go,"package p\nfunc resize(_,h int){}\nfunc run(){resize(1,2)}"),
            (Lang::Go,"package p\nfunc resize(w bool,h int){}\nfunc run(){resize(true,2)}"),
            (Lang::Go,"package p\nfunc resize(w,h int){}\nfunc run(){resize(1\n,2)}"),
        ] {
            assert!(hints(lang,src,0..src.len()).iter().all(|h|h["kind"]!=2),"{lang:?}: {src}");
        }
        let src = format!(
            "fn resize(w:u32,h:u32){{}} fn run(){{{}resize(1,2);}}",
            (0..130)
                .map(|i| format!("let x{i}=1u8;"))
                .collect::<String>()
        );
        let all = hints(Lang::Rust, &src, 0..src.len());
        assert_eq!(all.len(), 128);
        assert!(all.iter().all(|h| h["kind"] == 1));
        let start = src.rfind("resize(1,2)").unwrap();
        assert_eq!(hints(Lang::Rust, &src, start..src.len()).len(), 2);
    }
}
