//! Rust direct cross-file call result vs a complete primitive let annotation.
//! The caller has already proved the exact project graph and function identity.
//! No inference from a guessed target, implicit coercion, alias or unknown
//! argument expression is performed.
use crate::{
    code::{
        index::Source,
        keywords,
        model::{Kind, Span, Tk, NONE},
    },
    scan::Lang,
};

const MAX_ARGS: usize = 16;
const MAX_PATH: usize = 9;

fn text(source: &Source, i: usize) -> &str {
    source.file.text(&source.text, i)
}

fn pair(source: &Source, start: usize, left: &str, right: &str) -> Option<usize> {
    if text(source, start) != left {
        return None;
    }
    let close = *source.file.mate.get(start)?;
    if close == NONE
        || close as usize <= start
        || text(source, close as usize) != right
        || source.file.mate.get(close as usize) != Some(&(start as u32))
    {
        return None;
    }
    Some(close as usize)
}

fn identifier(source: &Source, token: usize) -> bool {
    let name = text(source, token);
    let mut bytes = name.bytes();
    source
        .file
        .tokens
        .get(token)
        .is_some_and(|t| t.kind == Tk::Ident)
        && bytes
            .next()
            .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && name != "_"
        && !keywords(Lang::Rust).contains(&name)
}

fn integer(ty: &str) -> bool {
    matches!(
        ty,
        "i8" | "i16"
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
    )
}

fn primitive(ty: &str) -> bool {
    integer(ty) || matches!(ty, "bool" | "char" | "f32" | "f64")
}

// No import, expansion or raw/Unicode alias machinery. Generic syntax is
// deliberately refused even if it appears elsewhere in the file.
fn eligible(source: &Source) -> bool {
    let file = &source.file;
    file.lang == Lang::Rust
        && source.text.len() <= 256 * 1024
        && file.tokens.len() <= 32 * 1024
        && file.errors.is_empty()
        && !file.rename_incomplete
        && !file.rename_member_incomplete
        && file.globs.is_empty()
        && !file.tokens.iter().enumerate().any(|(i, t)| {
            let word = text(source, i);
            t.kind == Tk::Ident && (!word.is_ascii() || word.starts_with("r#"))
                || !matches!(t.kind, Tk::Str | Tk::Comment)
                    && matches!(
                        word,
                        "#" | "!" | "use" | "extern" | "macro" | "macro_rules" | "<" | ">"
                    )
        })
}

/// Reject any unaccounted spelling of the type name in either buffer,
/// even when the parser did not register it as a declaration.
fn unshadowed(source: &Source, ty: &str) -> bool {
    primitive(ty)
        && source.file.named(ty).next().is_none()
        && source.file.tokens.iter().enumerate().all(|(i, t)| {
            t.kind != Tk::Ident
                || text(source, i) != ty
                || i > 0 && matches!(text(source, i - 1), ":" | "->" | "as")
        })
}

struct Signature<'a> {
    result: &'a str,
    params: Vec<&'a str>,
}

fn signature(source: &Source, definition: Span) -> Option<Signature<'_>> {
    let file = &source.file;
    let name = file.tokens.partition_point(|t| t.start < definition.0);
    let token = file.tokens.get(name)?;
    if (token.start, token.end) != definition
        || name < 2
        || !identifier(source, name)
        || text(source, name - 2) != "pub"
        || text(source, name - 1) != "fn"
    {
        return None;
    }
    let id = file.declaration(name)?;
    let symbol = file.symbols.get(id)?;
    if symbol.kind != Kind::Function
        || symbol.scope != 0
        || !symbol.container.is_empty()
        || symbol.import.is_some()
        || symbol.at != definition
        || symbol.full.0 != file.tokens[name - 2].start
        || symbol.head.0 != symbol.full.0
    {
        return None;
    }
    let mut names = file.named(&symbol.name);
    if names.next() != Some(id) || names.next().is_some() {
        return None;
    }
    let close = pair(source, name + 1, "(", ")")?;
    if symbol.args != Some((file.tokens[name + 1].end, file.tokens[close].start))
        || text(source, close + 1) != "->"
    {
        return None;
    }
    let result = text(source, close + 2);
    if !unshadowed(source, result) {
        return None;
    }
    let body = close + 3;
    let end = pair(source, body, "{", "}")?;
    if symbol.full.1 != file.tokens[end].end || symbol.head.1 != file.tokens[body - 1].end {
        return None;
    }
    let mut params = Vec::new();
    let mut i = name + 2;
    while i < close {
        if params.len() >= MAX_ARGS
            || i + 2 >= close
            || !identifier(source, i)
            || text(source, i + 1) != ":"
            || !file
                .declaration(i)
                .is_some_and(|p| file.symbols[p].kind == Kind::Parameter)
        {
            return None;
        }
        let ty = text(source, i + 2);
        if !unshadowed(source, ty) {
            return None;
        }
        params.push(ty);
        i += 3;
        if i < close {
            if text(source, i) != "," {
                return None;
            }
            i += 1;
        }
    }
    Some(Signature { result, params })
}

// Ordinary intrinsic literal atoms only. Small positive decimal integers
// fit every supported Rust integer width, regardless of the target arch.
// A suffix, if present, must exactly match the parameter's type. No float
// coercions, casts, arithmetic, borrowed values, names or calls.
fn known_argument(caller: &Source, token: usize, ty: &str) -> bool {
    if !unshadowed(caller, ty) {
        return false;
    }
    let word = text(caller, token);
    let Some(t) = caller.file.tokens.get(token) else {
        return false;
    };
    match t.kind {
        Tk::Ident if ty == "bool" => matches!(word, "true" | "false"),
        Tk::Str if ty == "char" => {
            let b = word.as_bytes();
            b.len() == 3
                && b[0] == b'\''
                && b[2] == b'\''
                && b[1].is_ascii_graphic()
                && !matches!(b[1], b'\'' | b'\\')
        }
        Tk::Number if integer(ty) => {
            let digits = word.strip_suffix(ty).unwrap_or(word);
            !digits.is_empty()
                && digits.len() <= 3
                && digits.bytes().all(|b| b.is_ascii_digit())
                && digits.parse::<u8>().is_ok_and(|value| value <= 127)
        }
        _ => false,
    }
}

fn complete_arguments(caller: &Source, callee: usize, close: usize, params: &[&str]) -> bool {
    let mut i = callee + 2;
    for ty in params {
        if i >= close || !known_argument(caller, i, ty) {
            return false;
        }
        i += 1;
        if i < close {
            if text(caller, i) != "," {
                return false;
            }
            i += 1;
        }
    }
    i == close
}

fn annotation(caller: &Source, callee: usize, close: usize) -> Option<&str> {
    // Exact RHS is the entire, unparenthesized module-qualified call.
    // Existing workspace candidate proof independently validates path.
    if text(caller, close + 1) != ";" {
        return None;
    }
    let mut start = callee;
    let mut components = 0;
    while start >= 2 && text(caller, start - 1) == "::" {
        if components >= MAX_PATH
            || !(identifier(caller, start - 2)
                || matches!(text(caller, start - 2), "crate" | "self" | "super"))
        {
            return None;
        }
        start -= 2;
        components += 1;
    }
    if components == 0
        || start < 5
        || text(caller, start - 1) != "="
        || text(caller, start - 3) != ":"
        || !identifier(caller, start - 4)
    {
        return None;
    }
    let name = start - 4;
    let let_token = if text(caller, name - 1) == "mut" {
        name.checked_sub(2)?
    } else {
        name - 1
    };
    if text(caller, let_token) != "let"
        || !caller.file.declaration(name).is_some_and(|id| {
            let s = &caller.file.symbols[id];
            s.kind == Kind::Variable && s.scope != 0
        })
    {
        return None;
    }
    let ty = text(caller, start - 2);
    unshadowed(caller, ty).then_some(ty)
}

pub(super) fn check(
    target: &Source,
    definition: Span,
    caller: &Source,
    callee: usize,
    errors: &mut Vec<(Span, String)>,
) {
    if errors.len() >= super::MAX_DIAGNOSTICS || !eligible(target) || !eligible(caller) {
        return;
    }
    let Some(sig) = signature(target, definition) else {
        return;
    };
    let Some(close) = pair(caller, callee + 1, "(", ")") else {
        return;
    };
    let Some(expected) = annotation(caller, callee, close) else {
        return;
    };
    if expected == sig.result
        || !unshadowed(target, expected)
        || !unshadowed(caller, sig.result)
        || !complete_arguments(caller, callee, close, &sig.params)
    {
        return;
    }
    let Some(token) = caller.file.tokens.get(callee) else {
        return;
    };
    let name = text(caller, callee);
    errors.push((
        (token.start, token.end),
        format!(
            "Function '{name}' returns `{}`, but this annotation expects `{expected}`.",
            sig.result
        ),
    ));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn result(target: &str, caller: &str) -> Vec<(Span, String)> {
        let source = |name: &str, text: &str| {
            Source::new(
                format!("file:///proj/src/{name}.rs"),
                Lang::Rust,
                text.to_owned(),
            )
            .unwrap()
        };
        let target = source("math", target);
        let caller = source("main", caller);
        let id = target.file.named("get").next().unwrap();
        let callee = (0..caller.file.tokens.len())
            .find(|&i| text(&caller, i) == "get")
            .unwrap();
        let mut errors = Vec::new();
        check(
            &target,
            target.file.symbols[id].at,
            &caller,
            callee,
            &mut errors,
        );
        errors
    }

    #[test]
    fn exact_primitive_result_mismatch_with_complete_literals() {
        for (target, caller) in [
            (
                "pub fn get()->bool{true}",
                "fn f(){let x:i32=crate::math::get();}",
            ),
            (
                "pub fn get(x:i32)->u8{1}",
                "fn f(){let mut x:i8=crate::math::get(1); }",
            ),
            (
                "pub fn get(a:bool,b:char)->i32{1}",
                "fn f(){let x:bool=crate::math::get(true,'a',);}",
            ),
        ] {
            let errors = result(target, caller);
            assert_eq!(errors.len(), 1, "{target} {caller}: {errors:?}");
            assert!(errors[0].1.contains("returns"));
        }
    }

    #[test]
    fn decline_unknown_or_coerced_results_arguments_and_bindings() {
        let target = "pub fn get(x:i32)->bool{true}";
        for caller in [
            "fn f(){let x:bool=crate::math::get(1);}",
            "fn f(){let x:i32=crate::math::get(y);}",
            "fn f(){let x:i32=crate::math::get(1u8);}",
            "fn f(){let x:i32=crate::math::get(128);}",
            "fn f(){let x:i32=crate::math::get();}",
            "fn f(){let x:i32=crate::math::get(1) as i32;}",
            "fn f(){let x:i32=crate::math::get(1)+1;}",
            "use crate::math::get; fn f(){let x:i32=get(1);}",
            "type i32=bool; fn f(){let x:i32=crate::math::get(1);}",
            "fn f<T>(){let x:i32=crate::math::get(1);}",
        ] {
            assert!(result(target, caller).is_empty(), "{caller}");
        }
        for target in [
            "pub fn get(x:i32)->&'static str{\"hi\"}",
            "pub fn get(x:i32)->Foo{Foo}",
            "type bool=i32; pub fn get(x:i32)->bool{1}",
            "pub async fn get(x:i32)->bool{true}",
        ] {
            assert!(
                result(target, "fn f(){let x:i32=crate::math::get(1);}").is_empty(),
                "{target}"
            );
        }
    }
}
