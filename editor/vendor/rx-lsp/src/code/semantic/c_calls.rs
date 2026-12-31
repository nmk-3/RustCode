//! Exact local C/C++ static function call checks. No preprocessor, overload,
//! external declaration, old-style C no-prototype, variadic or defaults.
//! Arithmetic conversions are not inferred. A small exact single-level
//! pointer parameter grammar permits only unequivocal incompatible
//! scalar/pointer cases and known direct primitive parameter values.
use crate::{
    code::{
        builtins, keywords,
        model::{File, Kind, ScopeKind, Span, Tk},
    },
    scan::Lang,
};
use std::collections::{HashMap, HashSet};

const MAX_ITEMS: usize = 128;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Primitive {
    Integral,
    Floating,
    Boolean,
}

fn primitive(lang: Lang, text: &str) -> Option<Primitive> {
    Some(match text {
        "char" | "short" | "int" | "long" | "signed" | "unsigned" => Primitive::Integral,
        "float" | "double" => Primitive::Floating,
        "_Bool" if lang == Lang::C => Primitive::Boolean,
        "bool" if lang == Lang::Cpp => Primitive::Boolean,
        _ => return None,
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Pointee {
    Char,
    Short,
    Int,
    UnsignedInt,
    Long,
    Float,
    Double,
    Boolean,
    Void,
}

impl Pointee {
    fn description(self) -> &'static str {
        match self {
            Self::Char => "char pointer",
            Self::Short => "short pointer",
            Self::Int => "int pointer",
            Self::UnsignedInt => "unsigned int pointer",
            Self::Long => "long pointer",
            Self::Float => "float pointer",
            Self::Double => "double pointer",
            Self::Boolean => "boolean pointer",
            Self::Void => "void pointer",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ParameterType {
    Arithmetic(Primitive),
    // Qualification deliberately does not participate in diagnostics.
    // It is still parsed exactly and retained in the written spelling.
    Pointer(Pointee),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ArgumentKind {
    Arithmetic(Primitive),
    Pointer(Pointee),
    String,
    Null,
}

impl ArgumentKind {
    fn description(self) -> &'static str {
        match self {
            Self::Arithmetic(Primitive::Integral) => "integer",
            Self::Arithmetic(Primitive::Floating) => "floating-point",
            Self::Arithmetic(Primitive::Boolean) => "boolean",
            Self::Pointer(pointee) => pointee.description(),
            Self::String => "string",
            Self::Null => "null pointer",
        }
    }
}

fn literal(file: &File, src: &str, i: usize) -> Option<ArgumentKind> {
    let text = file.text(src, i);
    match file.tokens.get(i).map(|t| t.kind) {
        Some(Tk::Ident) if file.lang == Lang::Cpp && matches!(text, "true" | "false") => {
            Some(ArgumentKind::Arithmetic(Primitive::Boolean))
        }
        Some(Tk::Ident)
            if file.lang == Lang::Cpp && text == "nullptr" && file.named(text).next().is_none() =>
        {
            // Null pointer constants never establish incompatibility.
            Some(ArgumentKind::Null)
        }
        Some(Tk::Number) => {
            let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
            if digits(text) {
                Some(ArgumentKind::Arithmetic(Primitive::Integral))
            } else if text
                .split_once('.')
                .is_some_and(|(a, b)| digits(a) && digits(b))
            {
                Some(ArgumentKind::Arithmetic(Primitive::Floating))
            } else {
                None
            }
        }
        Some(Tk::Str) => {
            let quote = text.chars().next().filter(|c| matches!(c, '\'' | '"'))?;
            let body = text.strip_prefix(quote)?.strip_suffix(quote)?;
            ((quote != '\'' || body.chars().count() == 1)
                && !body
                    .chars()
                    .any(|c| c.is_control() || c == '\\' || c == quote))
            .then_some(if quote == '\'' {
                ArgumentKind::Arithmetic(Primitive::Integral)
            } else {
                ArgumentKind::String
            })
        }
        _ => None,
    }
}

fn identifier(file: &File, src: &str, i: usize) -> bool {
    let mut bytes = file.text(src, i).bytes();
    file.tokens.get(i).is_some_and(|t| t.kind == Tk::Ident)
        && bytes
            .next()
            .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && !keywords(file.lang).contains(&file.text(src, i))
}

fn pair(file: &File, src: &str, open: usize, left: &str, right: &str) -> Option<usize> {
    if file.text(src, open) != left {
        return None;
    }
    let close = *file.mate.get(open)? as usize;
    (close > open && file.text(src, close) == right && file.mate.get(close) == Some(&(open as u32)))
        .then_some(close)
}

struct Parameter<'a> {
    spelling: &'a str,
    ty: ParameterType,
    name: usize,
}

// A deliberately small type grammar shared by parameters and result types.
// No qualification-dependent conversions, multiple levels or references.
fn exact_type(file: &File, src: &str, start: usize) -> Option<(ParameterType, usize)> {
    let qualified = file.text(src, start) == "const";
    let base = start + usize::from(qualified);
    let word = file.text(src, base);
    if file.text(src, base + 1) == "*" {
        let pointee = match word {
            "char" => Pointee::Char,
            "short" => Pointee::Short,
            "int" | "signed" => Pointee::Int,
            "unsigned" => Pointee::UnsignedInt,
            "long" => Pointee::Long,
            "float" => Pointee::Float,
            "double" => Pointee::Double,
            "_Bool" if file.lang == Lang::C => Pointee::Boolean,
            "bool" if file.lang == Lang::Cpp => Pointee::Boolean,
            "void" => Pointee::Void,
            _ => return None,
        };
        Some((ParameterType::Pointer(pointee), base + 2))
    } else if qualified {
        None
    } else {
        Some((
            ParameterType::Arithmetic(primitive(file.lang, word)?),
            base + 1,
        ))
    }
}

fn parameter<'a>(file: &File, src: &'a str, start: usize, end: usize) -> Option<Parameter<'a>> {
    let (ty, name) = exact_type(file, src, start)?;
    if name >= end
        || !identifier(file, src, name)
        || !file
            .declaration(name)
            .is_some_and(|id| file.symbols[id].kind == Kind::Parameter)
    {
        return None;
    }
    let a = file.tokens.get(start)?.start as usize;
    let b = file.tokens.get(name - 1)?.end as usize;
    let spelling = src.get(a..b)?;
    // Exact plain syntax, without embedding comments or arbitrarily large
    // source fragments in diagnostic type names.
    if spelling.len() > 128
        || !spelling
            .bytes()
            .all(|b| b.is_ascii_alphabetic() || b.is_ascii_whitespace() || matches!(b, b'*' | b'_'))
    {
        return None;
    }
    Some(Parameter { spelling, ty, name })
}

#[derive(Clone, Copy)]
struct Binding<'a> {
    id: usize,
    ty: ParameterType,
    ready: u32,
    // Exact unqualified primitive keyword for a same-type local copy.
    // Never rely on the broader Integral/Floating categories as identity.
    exact: Option<&'a str>,
}

fn binding<'a>(
    file: &File,
    src: &str,
    name: usize,
    kind: Kind,
    ty: ParameterType,
    ready: u32,
    exact: Option<&'a str>,
) -> Option<Binding<'a>> {
    let id = file.declaration(name)?;
    let symbol = file.symbols.get(id)?;
    let token = file.tokens.get(name)?;
    let mut named = file.named(file.text(src, name));
    if symbol.kind != kind
        || symbol.scope == 0
        || symbol.rename_unsafe
        || symbol.import.is_some()
        || symbol.at != (token.start, token.end)
        || named.next() != Some(id)
        || named.next().is_some()
        || file.scope_of.get(name).copied() != Some(symbol.scope)
        || !matches!(
            file.scopes.get(symbol.scope as usize)?.kind,
            ScopeKind::Function | ScopeKind::Block
        )
    {
        return None;
    }
    Some(Binding {
        id,
        ty,
        ready,
        exact,
    })
}

fn parameter_binding<'a>(file: &File, src: &'a str, param: &Parameter<'a>) -> Option<Binding<'a>> {
    // The existing parameter grammar accepts a pointer to const. Keep its
    // old diagnostic category but do not use it to establish a local copy.
    let exact = if param.spelling.starts_with("const") {
        None
    } else {
        let pointer = matches!(param.ty, ParameterType::Pointer(_));
        Some(file.text(src, param.name.checked_sub(1 + usize::from(pointer))?))
    };
    binding(
        file,
        src,
        param.name,
        Kind::Parameter,
        param.ty,
        file.tokens.get(param.name)?.end,
        exact,
    )
}

struct Function<'a> {
    name: usize,
    open: usize,
    close: usize,
    local: bool,
    result: Option<ParameterType>,
    params: Vec<Parameter<'a>>,
}

fn function<'a>(file: &File, src: &'a str, start: usize) -> Option<(Function<'a>, usize)> {
    let local = file.text(src, start) == "static";
    let ty = start + usize::from(local);
    let (result, name) = if file.text(src, ty) == "void" && file.text(src, ty + 1) != "*" {
        (None, ty + 1)
    } else {
        let (result, name) = exact_type(file, src, ty)?;
        (Some(result), name)
    };
    if !identifier(file, src, name) || file.text(src, name).starts_with('_') {
        return None;
    }
    let id = file.declaration(name)?;
    if file.symbols[id].kind != Kind::Function
        || file.symbols[id].scope != 0
        || file.named(file.text(src, name)).any(|other| other != id)
    {
        return None;
    }
    let end = pair(file, src, name + 1, "(", ")")?;
    let mut i = name + 2;
    let mut params = Vec::new();
    let mut names = HashSet::new();
    // C17 and earlier: f() is not a prototype. C23 changed its meaning.
    // Without build dialect knowledge, accept only explicit f(void) for C.
    if i == end {
        if file.lang == Lang::C {
            return None;
        }
    } else if i + 1 == end && file.text(src, i) == "void" {
        i = end;
    }
    while i < end {
        let param = parameter(file, src, i, end)?;
        if !names.insert(file.text(src, param.name)) || params.len() >= MAX_ITEMS {
            return None;
        }
        i = param.name + 1;
        params.push(param);
        if i < end {
            if file.text(src, i) != "," || i + 1 == end {
                return None;
            }
            i += 1;
        }
    }
    let open = end + 1;
    let close = pair(file, src, open, "{", "}")?;
    Some((
        Function {
            name,
            open,
            close,
            local,
            result,
            params,
        },
        close + 1,
    ))
}

struct Argument {
    at: usize,
    kind: ArgumentKind,
    form: &'static str,
}

/// Peel at most eight reciprocal grouping pairs around exactly one atom.
/// This is call-argument syntax only: casts, operators, comma expressions,
/// and nested calls still fail before the existing argument proof.
fn argument_atom(file: &File, src: &str, start: usize, limit: usize) -> Option<(usize, usize)> {
    if start >= limit {
        return None;
    }
    if file.text(src, start) != "(" {
        return Some((start, start + 1));
    }
    let close = pair(file, src, start, "(", ")")?;
    if close >= limit {
        return None;
    }
    let mut atom = start;
    let mut right = close;
    for _ in 0..8 {
        if pair(file, src, atom, "(", ")") != Some(right) {
            return None;
        }
        atom += 1;
        if atom + 1 == right {
            return Some((atom, close + 1));
        }
        right = right.checked_sub(1)?;
        if atom >= right {
            return None;
        }
    }
    None
}

fn argument(
    file: &File,
    src: &str,
    token: usize,
    bindings: &HashMap<&str, Binding<'_>>,
) -> Option<Argument> {
    if let Some(kind) = literal(file, src, token) {
        return Some(Argument {
            at: token,
            kind,
            form: "literal",
        });
    }
    if !identifier(file, src, token)
        || file.declaration(token).is_some()
        || file.roles.contains_key(&(token as u32))
        || file.aliased.contains_key(&(token as u32))
    {
        return None;
    }
    let name = file.text(src, token);
    let binding = bindings.get(name)?;
    let symbol = file.symbols.get(binding.id)?;
    let t = file.tokens.get(token)?;
    let scope = file.scope_of.get(token).copied()?;
    if scope != symbol.scope
        || t.start <= symbol.at.1
        || t.start < symbol.from
        || t.start < binding.ready
        || !file.visible(binding.id, t.start, true)
        || file.lookup(name, scope, t.start, |s| {
            matches!(s.kind, Kind::Parameter | Kind::Variable)
        }) != Some(binding.id)
    {
        return None;
    }
    let kind = match binding.ty {
        ParameterType::Arithmetic(p) => ArgumentKind::Arithmetic(p),
        ParameterType::Pointer(pointee) => ArgumentKind::Pointer(pointee),
    };
    Some(Argument {
        at: token,
        kind,
        form: "value",
    })
}

/// Only literals that initialize the written nonconst primitive type
/// without needing target-dependent width, conversion or constant-expression
/// evaluation. The subsequent *variable* has its declared type, not the
/// literal's type (notably a mutable integral zero is not a C++ null pointer
/// constant). Keep C warning-only compatibility policy in the caller.
fn safe_literal_initializer(
    file: &File,
    src: &str,
    ty: ParameterType,
    exact: &str,
    input: usize,
) -> bool {
    let word = file.text(src, input);
    let Some(kind) = literal(file, src, input) else {
        return false;
    };
    if matches!(ty, ParameterType::Pointer(_)) {
        // An ordinary decimal zero is a null pointer constant in both
        // languages. Do not guess from strings, casts, NULL or macros.
        return word == "0";
    }
    if matches!(ty, ParameterType::Arithmetic(Primitive::Boolean)) {
        return matches!(word, "0" | "1")
            || file.lang == Lang::Cpp && matches!(word, "true" | "false");
    }
    if exact == "char" && file.tokens.get(input).is_some_and(|t| t.kind == Tk::Str) {
        // Single unescaped basic ASCII character only. The literal parser
        // has already rejected control characters and escapes.
        return word
            .strip_prefix('\'')
            .and_then(|word| word.strip_suffix('\''))
            .is_some_and(|body| body.len() == 1 && body.is_ascii());
    }
    match kind {
        ArgumentKind::Arithmetic(Primitive::Integral) => {
            // Nonnegative decimal values representable even in the
            // minimum standard widths. Char may be signed, so stop at 127.
            if word.len() > 5 || word.len() > 1 && word.starts_with('0') {
                return false;
            }
            word.parse::<u16>()
                .is_ok_and(|value| value <= if exact == "char" { 127 } else { 32_767 })
        }
        ArgumentKind::Arithmetic(Primitive::Floating) => {
            // The digit-dot-digit literal parser and short length bound
            // exclude underflow/overflow even for minimum standard float.
            matches!(ty, ParameterType::Arithmetic(Primitive::Floating)) && word.len() <= 10
        }
        _ => false,
    }
}

/// An ordinary nonconst initialized local with exactly the same primitive
/// scalar/single-pointer spelling as a previously proven binding, or a
/// bounded literal known to initialize the written type. No qualifiers,
/// widening, casts, address expressions, aliases or assignment flow.
fn local_initializer<'a>(
    file: &File,
    src: &'a str,
    start: usize,
    body_end: usize,
    bindings: &HashMap<&str, Binding<'a>>,
) -> Option<(usize, Binding<'a>, usize)> {
    let (ty, name) = exact_type(file, src, start)?;
    if file.text(src, start) == "const"
        || name + 3 >= body_end
        || !identifier(file, src, name)
        || file.text(src, name + 1) != "="
        || file.text(src, name + 3) != ";"
    {
        return None;
    }
    let spelling =
        src.get(file.tokens.get(start)?.start as usize..file.tokens.get(name)?.start as usize)?;
    if spelling.len() > 128
        || !spelling
            .bytes()
            .all(|b| b.is_ascii_alphabetic() || b.is_ascii_whitespace() || matches!(b, b'*' | b'_'))
    {
        return None;
    }
    let input = name + 2;
    let exact = file.text(src, start);
    let copy = bindings.get(file.text(src, input)).is_some_and(|source| {
        source.exact == Some(exact)
            && source.ty == ty
            && argument(file, src, input, bindings).is_some_and(|arg| arg.form == "value")
    });
    if !copy && !safe_literal_initializer(file, src, ty, exact, input) {
        return None;
    }
    let proof = binding(
        file,
        src,
        name,
        Kind::Variable,
        ty,
        file.tokens.get(name + 3)?.end,
        Some(exact),
    )?;
    Some((name, proof, name + 4))
}

struct Call {
    name: usize,
    args: Vec<Argument>,
}

/// Direct calls with only literals or proven same-function named values.
fn direct_call(
    file: &File,
    src: &str,
    i: usize,
    body: &Function<'_>,
    functions: &HashMap<&str, Function<'_>>,
    bindings: &HashMap<&str, Binding<'_>>,
) -> Option<(Call, usize)> {
    if !identifier(file, src, i) || file.declaration(i).is_some() {
        return None;
    }
    let name = file.text(src, i);
    let target = functions.get(name)?;
    if !target.local || target.close >= i || builtins(file.lang).contains(&name) {
        return None;
    }
    let close = pair(file, src, i + 1, "(", ")")?;
    if close + 1 >= body.close || file.text(src, close + 1) != ";" {
        return None;
    }
    let mut args = Vec::new();
    let mut a = i + 2;
    while a < close {
        if args.len() >= MAX_ITEMS {
            return None;
        }
        let (atom, next) = argument_atom(file, src, a, close)?;
        args.push(argument(file, src, atom, bindings)?);
        a = next;
        if a < close {
            if file.text(src, a) != "," || a + 1 == close {
                return None;
            }
            a += 1;
        }
    }
    Some((Call { name: i, args }, close + 2))
}

enum Return {
    Bare(usize),
    Value(Argument),
    Call { at: usize, args: usize },
}

struct BodyCalls {
    calls: Vec<Call>,
    returned: Option<Return>,
}

/// Direct calls and exact unqualified local initializer sequences only.
/// A final ordinary return of one literal, known value, proven direct call,
/// or no value is permitted. No address expression, cast or alias is guessed.
/// Each called target's full static definition must precede the call in
/// this source, and all other identity uses are accounted.
fn calls(
    file: &File,
    src: &str,
    body: &Function<'_>,
    functions: &HashMap<&str, Function<'_>>,
) -> Option<BodyCalls> {
    let mut calls = Vec::new();
    let mut returned = None;
    let mut bindings: HashMap<_, _> = body
        .params
        .iter()
        .filter_map(|param| {
            parameter_binding(file, src, param).map(|binding| (file.text(src, param.name), binding))
        })
        .collect();
    let mut i = body.open + 1;
    while i < body.close {
        if exact_type(file, src, i).is_some() {
            let (name, proof, next) = local_initializer(file, src, i, body.close, &bindings)?;
            if bindings.len() >= MAX_ITEMS || bindings.insert(file.text(src, name), proof).is_some()
            {
                return None;
            }
            i = next;
            continue;
        }
        if file.text(src, i) == "return" {
            if i + 2 == body.close && file.text(src, i + 1) == ";" {
                returned = Some(Return::Bare(i));
                break;
            }
            if i + 3 == body.close && file.text(src, i + 2) == ";" {
                returned = Some(Return::Value(argument(file, src, i + 1, &bindings)?));
                break;
            }
            let (call, next) = direct_call(file, src, i + 1, body, functions, &bindings)?;
            if next != body.close {
                return None;
            }
            returned = Some(Return::Call {
                at: call.name,
                args: call.args.len(),
            });
            calls.push(call);
            break;
        }
        let (call, next) = direct_call(file, src, i, body, functions, &bindings)?;
        calls.push(call);
        i = next;
    }
    Some(BodyCalls { calls, returned })
}

fn supported(file: &File, src: &str) -> bool {
    matches!(file.lang,Lang::C|Lang::Cpp)
        && src.len()<=super::MAX_TEXT_BYTES
        && file.tokens.len()<=super::MAX_TOKENS
        && file.errors.is_empty()
        && !file.rename_incomplete
        && !file.rename_member_incomplete
        // Directives may be stripped from the token stream. C preprocessing
        // can translate trigraphs/digraphs and splice physical lines before
        // lexing. Refuse all of those raw spellings, even in comment text.
        && !src.contains(['#','\\'])
        && !src.contains("%:")
        && !src.contains("??")
        && !file.tokens.iter().enumerate().any(|(i,t)|{
            if matches!(t.kind,Tk::Str|Tk::Comment){return false;}
            let text=file.text(src,i);
            t.kind==Tk::Ident&&(!text.is_ascii()||text.starts_with("__"))
                || matches!(text,"_Pragma"|"pragma"|"namespace"|"class"|"struct"|"union"|"enum"
                    |"template"|"typedef"|"using"|"extern"|"operator"|"constexpr"|"consteval"
                    |"concept"|"requires"|"decltype"|"auto"|"asm"|"..."|"::"|"<"|">")
        })
}

/// Only definite incompatible categories. Integer/boolean/null constants
/// might be null pointers (or historical C integer-pointer extensions).
/// C's pointer compatibility warnings/extensions and all qualifiers,
/// casts, arithmetic widths and array decay beyond ordinary strings are
/// deliberately not inferred.
fn incompatible(lang: Lang, expected: ParameterType, actual: ArgumentKind) -> bool {
    match (expected, actual) {
        (ParameterType::Pointer(_), ArgumentKind::Arithmetic(Primitive::Floating)) => true,
        (
            ParameterType::Arithmetic(Primitive::Floating),
            ArgumentKind::Pointer(_) | ArgumentKind::String,
        ) => true,
        (
            ParameterType::Arithmetic(Primitive::Integral),
            ArgumentKind::Pointer(_) | ArgumentKind::String,
        ) => lang == Lang::Cpp,
        (ParameterType::Pointer(pointee), ArgumentKind::Pointer(actual)) => {
            lang == Lang::Cpp && pointee != Pointee::Void && pointee != actual
        }
        (ParameterType::Pointer(pointee), ArgumentKind::String) => {
            lang == Lang::Cpp && !matches!(pointee, Pointee::Char | Pointee::Void)
        }
        _ => false,
    }
}

/// Nonzero decimal literals and proven ordinary arithmetic parameter values
/// cannot be C++ null pointer constants, even under earlier dialects. Leave
/// zero, false, character literals, and all other constant expressions open.
fn non_null_integer_to_pointer(
    file: &File,
    src: &str,
    expected: ParameterType,
    actual: &Argument,
) -> bool {
    if file.lang != Lang::Cpp
        || !matches!(expected, ParameterType::Pointer(_))
        || !matches!(
            actual.kind,
            ArgumentKind::Arithmetic(Primitive::Integral | Primitive::Boolean)
        )
    {
        return false;
    }
    if actual.form == "value" {
        return true;
    }
    let text = file.text(src, actual.at);
    text == "true"
        || file.tokens[actual.at].kind == Tk::Number
            && text
                .bytes()
                .next()
                .is_some_and(|b| (b'1'..=b'9').contains(&b))
            && text.bytes().all(|b| b.is_ascii_digit())
}

fn check_inner(file: &File, src: &str, errors: &mut Vec<(Span, String)>) -> Option<()> {
    // Whole lexical root consists only of ordinary function definitions.
    // A separate prototype, overload, global object or unexpected item
    // makes the identity proof unavailable.
    let mut functions = HashMap::new();
    let mut order = Vec::new();
    let mut i = 0;
    while i < file.tokens.len() {
        if functions.len() >= MAX_ITEMS {
            return None;
        }
        let (f, next) = function(file, src, i)?;
        let name = file.text(src, f.name);
        if functions.insert(name, f).is_some() {
            return None;
        }
        order.push(name);
        i = next;
    }
    let mut all_calls = Vec::new();
    let mut returns = Vec::new();
    let mut accounted = HashMap::<&str, HashSet<usize>>::new();
    for name in order {
        let f = &functions[name];
        accounted.entry(name).or_default().insert(f.name);
        if let Some(found) = calls(file, src, f, &functions) {
            for call in &found.calls {
                accounted
                    .entry(file.text(src, call.name))
                    .or_default()
                    .insert(call.name);
            }
            all_calls.extend(found.calls);
            if let Some(returned) = found.returned {
                returns.push((name, returned));
            }
        }
    }
    let mut uncertain = HashSet::new();
    for (i, t) in file.tokens.iter().enumerate() {
        if t.kind == Tk::Ident {
            let name = file.text(src, i);
            if accounted
                .get(name)
                .is_some_and(|tokens| !tokens.contains(&i))
            {
                uncertain.insert(name);
            }
        }
    }
    for call in all_calls {
        if errors.len() >= super::MAX_DIAGNOSTICS {
            break;
        }
        let name = file.text(src, call.name);
        if uncertain.contains(name) {
            continue;
        }
        let f = &functions[name];
        if f.params.len() != call.args.len() {
            let t = file.tokens[call.name];
            errors.push((
                (t.start, t.end),
                format!(
                    "Function '{name}' expects {} argument(s), but this call supplies {}.",
                    f.params.len(),
                    call.args.len()
                ),
            ));
            continue;
        }
        for (index, (parameter, argument)) in f.params.iter().zip(call.args).enumerate() {
            if errors.len() >= super::MAX_DIAGNOSTICS {
                break;
            }
            if incompatible(file.lang, parameter.ty, argument.kind)
                || non_null_integer_to_pointer(file, src, parameter.ty, &argument)
            {
                let t = file.tokens[argument.at];
                errors.push((
                    (t.start, t.end),
                    format!(
                        "Function '{name}' argument {} expects '{}', but has an incompatible {} {}.",
                        index + 1,
                        parameter.spelling,
                        argument.kind.description(),
                        argument.form,
                    ),
                ));
            }
        }
    }
    // Diagnose only definite return forms, not missing returns on arbitrary
    // control-flow paths. Preserve C/C++ arithmetic and pointer-to-bool
    // conversions; C pointer/integer warnings remain deliberately omitted.
    for (name, returned) in returns {
        if errors.len() >= super::MAX_DIAGNOSTICS {
            break;
        }
        let result = functions[name].result;
        let finding = match returned {
            Return::Bare(at) if result.is_some() => {
                Some((at, format!("Function '{name}' must return a value.")))
            }
            Return::Value(arg) if result.is_none() => Some((
                arg.at,
                format!("Void function '{name}' cannot return a value."),
            )),
            Return::Value(arg)
                if result.is_some_and(|ty| {
                    incompatible(file.lang, ty, arg.kind)
                        || non_null_integer_to_pointer(file, src, ty, &arg)
                }) =>
            {
                Some((
                    arg.at,
                    format!(
                        "Function '{name}' returns an incompatible {} {}.",
                        arg.kind.description(),
                        arg.form
                    ),
                ))
            }
            Return::Call { at, args } => {
                let target = file.text(src, at);
                if uncertain.contains(target) {
                    continue;
                }
                let callee = &functions[target];
                // A malformed call already has its own exact diagnostic.
                // Do not add a return finding unless argument count matches.
                if args != callee.params.len() {
                    continue;
                }
                match (result, callee.result) {
                    (None, Some(_)) => {
                        Some((at, format!("Void function '{name}' cannot return a value.")))
                    }
                    (Some(_), None) => Some((
                        at,
                        format!("Function '{name}' cannot return a void result."),
                    )),
                    (Some(expected), Some(actual)) => {
                        let kind = match actual {
                            ParameterType::Arithmetic(p) => ArgumentKind::Arithmetic(p),
                            ParameterType::Pointer(p) => ArgumentKind::Pointer(p),
                        };
                        // The result of a non-constexpr ordinary function
                        // is not an integral null pointer constant. The root
                        // lexical proof excludes constexpr and macros.
                        let argument = Argument {
                            at,
                            kind,
                            form: "value",
                        };
                        (incompatible(file.lang, expected, kind)
                            || non_null_integer_to_pointer(file, src, expected, &argument))
                        .then(|| {
                            (
                                at,
                                format!(
                                    "Function '{name}' returns an incompatible {} call result.",
                                    kind.description()
                                ),
                            )
                        })
                    }
                    // C++ permits return of a void expression in a void
                    // function, and some C dialects support it as an extension.
                    _ => None,
                }
            }
            _ => None,
        };
        if let Some((at, message)) = finding {
            let t = file.tokens[at];
            let span = (t.start, t.end);
            // Shared typed checks may already have reported a literal
            // return mismatch. Keep their existing wording and one marker.
            if !errors.iter().any(|(prior, _)| *prior == span) {
                errors.push((span, message));
            }
        }
    }
    Some(())
}

pub(super) fn check(file: &File, src: &str, errors: &mut Vec<(Span, String)>) {
    if errors.len() < super::MAX_DIAGNOSTICS && supported(file, src) {
        let _ = check_inner(file, src, errors);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn diagnostics(lang: Lang, src: &str) -> Vec<(Span, String)> {
        let file = crate::code::analyze(lang, src).unwrap();
        let mut errors = Vec::new();
        check(&file, src, &mut errors);
        errors
    }
    #[test]
    fn exact_grouped_primitive_call_arguments_keep_c_and_cpp_conversion_boundaries() {
        for (lang, src, atom, message) in [
            (
                Lang::C,
                "static void take(int *p){} void run(void){take((1.5));}",
                "1.5",
                "incompatible floating-point literal",
            ),
            (
                Lang::C,
                "static void take(int *p){} void run(double d){take(((d)));}",
                "d",
                "incompatible floating-point value",
            ),
            (
                Lang::Cpp,
                "static void take(int *p){} void run(int n){take((n));}",
                "n",
                "incompatible integer value",
            ),
            (
                Lang::Cpp,
                "static void take(int *p){} void run(){take(((2)));}",
                "2",
                "incompatible integer literal",
            ),
            (
                Lang::Cpp,
                "static void take(double *p){} void run(int *q){take((q));}",
                "q",
                "incompatible int pointer value",
            ),
        ] {
            let errors = diagnostics(lang, src);
            assert_eq!(errors.len(), 1, "{lang:?} {src}: {errors:?}");
            let ((a, b), got) = &errors[0];
            assert_eq!(&src[*a as usize..*b as usize], atom);
            assert!(got.contains(message), "{got}");
        }
        for (lang, src) in [
            (
                Lang::C,
                "static void take(int *p){} void run(void){take((1));}",
            ),
            (
                Lang::C,
                "static void take(double *p){} void run(int *q){take((q));}",
            ),
            (
                Lang::C,
                "static void take(int *p){} void run(void){take(((0)));}",
            ),
            (
                Lang::Cpp,
                "static void take(int *p){} void run(){take(((0)));}",
            ),
            (
                Lang::Cpp,
                "static void take(int *p){} void run(int *q){take((q));}",
            ),
            (
                Lang::Cpp,
                "static void take(bool b){} void run(int *q){take((q));}",
            ),
            (
                Lang::Cpp,
                "static void take(int x){} void run(double d){take((int)d);}",
            ),
            (
                Lang::C,
                "static void take(int x){} void run(void){take((1,2));}",
            ),
            (
                Lang::Cpp,
                "static int get(){return 1;} static void take(int x){} void run(){take((get()));}",
            ),
            (
                Lang::Cpp,
                "static void take(int x){} static void take(double x){} void run(){take((1));}",
            ),
            (
                Lang::C,
                "static void take(int *p){} void run(void){take((((((((((1.5))))))))));}",
            ),
        ] {
            assert!(diagnostics(lang, src).is_empty(), "{lang:?} {src}");
        }
    }

    #[test]
    fn direct_static_prototype_arity_and_string_mismatch() {
        for (lang, src) in [
            (
                Lang::C,
                "static void take(double x){} static void run(void){take();take(\"a\");}",
            ),
            (
                Lang::Cpp,
                "static void take(int x){} static void run(){take();take(\"a\");}",
            ),
        ] {
            let found = diagnostics(lang, src);
            assert_eq!(found.len(), 2, "{lang:?} {found:?}");
            assert!(found
                .iter()
                .any(|((a, b), m)| &src[*a as usize..*b as usize] == "take"
                    && m.contains("expects 1 argument(s)")));
            assert!(found
                .iter()
                .any(|((a, b), m)| &src[*a as usize..*b as usize] == "\"a\""
                    && m.contains("incompatible string literal")));
        }
        for (lang, src) in [
            (
                Lang::C,
                "static void take(void){} static void run(void){take(1);}",
            ),
            (
                Lang::Cpp,
                "static void take(){} static void run(){take(1);}",
            ),
        ] {
            let found = diagnostics(lang, src);
            assert_eq!(found.len(), 1, "{lang:?} {found:?}");
            assert!(found[0].1.contains("expects 0 argument(s)"));
        }
    }
    #[test]
    fn ordinary_pointer_parameters_and_literal_or_parameter_mismatches() {
        for (lang, src, span, message) in [
            (
                Lang::C,
                "static void take(int* p){} static void run(void){take(1.5);}",
                "1.5",
                "incompatible floating-point literal",
            ),
            (
                Lang::Cpp,
                "static void take(int* p){} static void run(){take(\"a\");}",
                "\"a\"",
                "incompatible string literal",
            ),
            (
                Lang::C,
                "static void take(double x){} static void run(int* p){take(p);}",
                "p",
                "incompatible int pointer value",
            ),
            (
                Lang::Cpp,
                "static void take(double x){} static void run(int* p){take(p);}",
                "p",
                "incompatible int pointer value",
            ),
            (
                Lang::C,
                "static void take(int* p){} static void run(double x){take(x);}",
                "x",
                "incompatible floating-point value",
            ),
            (
                Lang::Cpp,
                "static void take(double* p){} static void run(int* q){take(q);}",
                "q",
                "incompatible int pointer value",
            ),
            (
                Lang::Cpp,
                "static void take(int* p){} static void run(void* q){take(q);}",
                "q",
                "incompatible void pointer value",
            ),
            (
                Lang::Cpp,
                "static void take(int x){} static void run(const char* p){take(p);}",
                "p",
                "incompatible char pointer value",
            ),
        ] {
            let found = diagnostics(lang, src);
            assert_eq!(found.len(), 1, "{lang:?} {src}: {found:?}");
            let ((a, b), msg) = &found[0];
            assert_eq!(&src[*a as usize..*b as usize], span);
            assert!(msg.contains(message), "{msg}");
        }
        let src = "static void take(const char* p){} static void run(){take();take(\"a\");}";
        let found = diagnostics(Lang::Cpp, src);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].1.contains("expects 1 argument(s)"));
    }

    #[test]
    fn additional_exact_primitive_pointer_types() {
        for ty in ["short", "long", "float", "unsigned"] {
            for lang in [Lang::C, Lang::Cpp] {
                let src =
                    format!("static void take({ty}* p){{}} static void run(void){{take(1.5);}}");
                let found = diagnostics(lang, &src);
                assert_eq!(found.len(), 1, "{lang:?} {src}: {found:?}");
                assert!(found[0].1.contains("incompatible floating-point literal"));
                let valid = format!("{ty}* run({ty}* q){{return q;}}");
                assert!(diagnostics(lang, &valid).is_empty(), "{valid}");
            }
            let src = format!("static void take({ty}* p){{}} static void run(int* q){{take(q);}}");
            assert_eq!(diagnostics(Lang::Cpp, &src).len(), 1, "{src}");
            assert!(diagnostics(Lang::C, &src).is_empty(), "{src}");
            let src = format!("{ty}* run(void){{return \"x\";}}");
            assert_eq!(diagnostics(Lang::Cpp, &src).len(), 1, "{src}");
        }
        for src in [
            "static void take(signed* p){} static void run(int* q){take(q);}",
            "static void take(void* p){} static void run(float* q){take(q);}",
            "static void take(bool* p){} static void run(bool* q){take(q);}",
            "static void take(float** p){} static void run(){take(1.5);}",
            "static void take(unsigned long* p){} static void run(){take(1.5);}",
        ] {
            assert!(diagnostics(Lang::Cpp, src).is_empty(), "{src}");
        }
        let src = "static void take(bool* p){} static void run(float* q){take(q);}";
        assert_eq!(diagnostics(Lang::Cpp, src).len(), 1, "{src}");
    }

    #[test]
    fn pointer_conversions_null_qualifiers_and_unknown_bindings_are_not_guessed() {
        for (lang, src) in [
            (Lang::C,"static void take(int* p){} static void run(void){take(0);take(\"a\");}"),
            (Lang::C,"static void take(double* p){} static void run(int* q){take(q);}"),
            (Lang::C,"static void take(int* p){} static void run(void* q){take(q);}"),
            (Lang::C,"static void take(int x){} static void run(const char* p){take(p);}"),
            (Lang::C,"static void take(_Bool x){} static void run(int* p){take(p);}"),
            (Lang::Cpp,"static void take(const char* p){} static void run(){take(\"a\");take(0);take(nullptr);}"),
            (Lang::Cpp,"static void take(char* p){} static void run(){take(\"a\");}"),
            (Lang::Cpp,"static void take(int* p){} static void run(const int* q){take(q);}"),
            (Lang::Cpp,"static void take(const int* p){} static void run(int* q){take(q);}"),
            (Lang::Cpp,"static void take(void* p){} static void run(const int* q){take(q);}"),
            (Lang::Cpp,"static void take(bool x){} static void run(int* p){take(p);}"),
            (Lang::Cpp,"static void take(int* p){} static void run(){take(false);}"),
            (Lang::Cpp,"static void take(double* p){} static void run(int* p){take(p);}"),
            (Lang::Cpp,"static void take(int** p){} static void run(){take(1.5);}"),
            (Lang::Cpp,"static void take(volatile int* p){} static void run(){take(1.5);}"),
            (Lang::Cpp,"static void take(int* const p){} static void run(){take(1.5);}"),
            (Lang::Cpp,"static void take(int p[]){} static void run(){take(1.5);}"),
            (Lang::Cpp,"static void take(int& p){} static void run(){take(1.5);}"),
            (Lang::Cpp,"typedef int I; static void take(I* p){} static void run(){take(1.5);}"),
            (Lang::Cpp,"static void take(int* p){} static void take(double* p){} static void run(){take(1.5);}"),
            (Lang::Cpp,"static void take(int* p){} static void run(){int n=0;take(&n);}"),
        ] {
            assert!(diagnostics(lang,src).is_empty(),"{lang:?} {src:?}");
        }
    }

    #[test]
    fn cpp_non_null_integer_values_are_not_pointer_constants() {
        for (expr, form) in [("123", "literal"), ("true", "literal"), ("x", "value")] {
            let src =
                format!("static void take(int* p){{}} static void run(int x){{take({expr});}}");
            let found = diagnostics(Lang::Cpp, &src);
            assert_eq!(found.len(), 1, "{src:?}: {found:?}");
            let ((a, b), message) = &found[0];
            assert_eq!(&src[*a as usize..*b as usize], expr);
            assert!(message.contains(form), "{message:?}");
        }
        for expr in ["0", "00", "false", "nullptr", "'a'", "0x00", "0+0"] {
            let src =
                format!("static void take(int* p){{}} static void run(void){{take({expr});}}");
            assert!(diagnostics(Lang::Cpp, &src).is_empty(), "{src:?}");
        }
        let src = "static void take(int* p){} static void run(int x){take(x);take(1);}";
        assert!(diagnostics(Lang::C, src).is_empty());
    }

    #[test]
    fn exact_primitive_returns_and_returned_static_calls() {
        for lang in [Lang::C, Lang::Cpp] {
            for (src, span, expected) in [
                ("int f(void){return;}", "return", "must return a value"),
                ("void f(void){return 1;}", "1", "cannot return a value"),
                ("double f(void){return \"text\";}", "\"text\"", "incompatible string literal"),
                ("float f(int* p){return p;}", "p", "incompatible int pointer value"),
                ("void f(double x){return x;}", "x", "cannot return a value"),
                ("static void sink(void){} int f(void){return sink();}", "sink", "cannot return a void result"),
                ("static int value(void){return 1;} void f(void){return value();}", "value", "cannot return a value"),
                ("static int take(int x){return x;} int f(void){return take();}", "take", "expects 1 argument(s)"),
                ("static double take(double x){return x;} double f(void){return take(\"text\");}", "\"text\"", "incompatible string literal"),
                ("static void sink(void){} int f(void){sink();return;}", "return", "must return a value"),
            ] {
                let found = diagnostics(lang, src);
                assert_eq!(found.len(), 1, "{lang:?} {src:?}: {found:?}");
                let ((a, b), message) = &found[0];
                assert_eq!(&src[*a as usize..*b as usize], span, "{src:?}");
                assert!(message.contains(expected), "{message:?}");
            }
            for src in [
                "int f(void){return 1.25;}",
                "double f(int x){return x;}",
                "void f(void){return;}",
                "static int take(int x){return x;} double f(void){return take(1);}",
                "static void sink(void){} void f(void){return sink();}",
                "int f(int x){if(x)return 1;return 2;}",
                "int f(void){int x=0;return x;}",
                "int f(int x){return (x);}",
                "void f(void){return (void)0;}",
                "int f(void){return 1+2;}",
                "#define Y 1\nint f(void){return Y;}",
            ] {
                assert!(diagnostics(lang, src).is_empty(), "{lang:?} {src:?}");
            }
        }
        assert!(diagnostics(Lang::C, "_Bool f(int* p){return p;}").is_empty());
        assert!(diagnostics(Lang::Cpp, "bool f(int* p){return p;}").is_empty());
        assert!(diagnostics(Lang::C, "int f(int* p){return p;}").is_empty());
        assert_eq!(diagnostics(Lang::Cpp, "int f(int* p){return p;}").len(), 1);
    }

    #[test]
    fn exact_single_pointer_returns_and_call_results() {
        for lang in [Lang::C, Lang::Cpp] {
            for (src, span, expected) in [
                ("int* f(void){return;}", "return", "must return a value"),
                (
                    "int* f(void){return 1.5;}",
                    "1.5",
                    "incompatible floating-point literal",
                ),
                (
                    "static double value(void){return 1;} int* f(void){return value();}",
                    "value",
                    "incompatible floating-point call result",
                ),
                (
                    "static int* value(int* p){return p;} double f(int* q){return value(q);}",
                    "value",
                    "incompatible int pointer call result",
                ),
                (
                    "static int* value(int* p){return p;} void f(int* q){return value(q);}",
                    "value",
                    "cannot return a value",
                ),
                (
                    "static void sink(void){} int* f(void){return sink();}",
                    "sink",
                    "cannot return a void result",
                ),
            ] {
                let findings = diagnostics(lang, src);
                assert_eq!(findings.len(), 1, "{lang:?} {src}: {findings:?}");
                let ((a, b), m) = &findings[0];
                assert_eq!(&src[*a as usize..*b as usize], span);
                assert!(m.contains(expected), "{m}");
            }
            for src in [
                "int* f(int* p){return p;}",
                "const char* f(void){return \"a\";}",
                "int* f(void){return 0;}",
                "void* f(int* p){return p;}",
                "static int* value(int* p){return p;} void* f(int* q){return value(q);}",
                "static double value(void){return 1;} long f(void){return value();}",
                "int** f(void){return 1.5;}",
                "static int* value(int* p){return p;} int* f(int* q){return value(q);}",
            ] {
                assert!(diagnostics(lang, src).is_empty(), "{lang:?} {src}");
            }
        }
        for (src, span, expected) in [
            (
                "int* f(void){return 1;}",
                "1",
                "incompatible integer literal",
            ),
            (
                "int* f(int x){return x;}",
                "x",
                "incompatible integer value",
            ),
            (
                "double* f(int* p){return p;}",
                "p",
                "incompatible int pointer value",
            ),
            (
                "static int f(void){return 0;} int* run(void){return f();}",
                "f",
                "incompatible integer call result",
            ),
            (
                "static void* f(void* p){return p;} int* run(void* q){return f(q);}",
                "f",
                "incompatible void pointer call result",
            ),
            (
                "static int* f(int* p){return p;} int run(int* q){return f(q);}",
                "f",
                "incompatible int pointer call result",
            ),
        ] {
            let findings = diagnostics(Lang::Cpp, src);
            assert_eq!(findings.len(), 1, "{src}: {findings:?}");
            let ((a, b), m) = &findings[0];
            assert_eq!(&src[*a as usize..*b as usize], span);
            assert!(m.contains(expected), "{m}");
        }
        for src in [
            "int* f(void){return nullptr;}",
            "static int* value(int* p){return p;} bool f(int* q){return value(q);}",
            "static int* value(int* p){return p;} int* f(int* q){return value(q);}",
            "static int* value(int* p){return p;} const int* f(int* q){return value(q);}",
        ] {
            assert!(diagnostics(Lang::Cpp, src).is_empty(), "{src}");
        }
    }

    #[test]
    fn local_copy_keeps_exact_unqualified_primitive_type() {
        for (lang, src, expected) in [
            (
                Lang::Cpp,
                "static void take(float* x){} void run(int* p){int* q=p;take(q);}",
                "incompatible int pointer value",
            ),
            (
                Lang::Cpp,
                "static void sink(float* x){} void run(int n){int copy=n;sink(copy);}",
                "incompatible integer value",
            ),
            (
                Lang::Cpp,
                "float* run(int* p){int* q=p;return q;}",
                "incompatible int pointer value",
            ),
            (
                Lang::C,
                "double run(int* p){int* q=p;return q;}",
                "incompatible int pointer value",
            ),
            (
                Lang::Cpp,
                "double run(int* p){int* q=p;return q;}",
                "incompatible int pointer value",
            ),
            (
                Lang::Cpp,
                "static void take(float* x){} void run(int* p){int* q=p;int* r=q;take(r);}",
                "incompatible int pointer value",
            ),
        ] {
            let got = diagnostics(lang, src);
            assert_eq!(got.len(), 1, "{lang:?} {src}: {got:?}");
            let ((a, b), msg) = &got[0];
            assert!(matches!(&src[*a as usize..*b as usize], "q" | "r" | "copy"));
            assert!(msg.contains(expected), "{msg}");
        }
        for lang in [Lang::C, Lang::Cpp] {
            for src in [
                "static void take(float* x){} void run(float* p){float* q=p;take(q);}",
                "void* run(int* p){int* q=p;return q;}",
                "int run(int p){int q=p;return q;}",
                "float* run(int* p){float* q=p;return q;}",
                "static void take(float* x){} void run(int* p){int* q=p;q=p;take(q);}",
                "static void take(float* p){} void run(int* p){int* q=p;take(q);}",
                "static void take(float* x){} void run(const int* p){const int* q=p;take(q);}",
                "static void take(float* x){} void run(int* p){int** q=&p;take(q);}",
                "static void take(float* x){} void run(int* p){int* q=p, *r=q;take(r);}",
                "static void take(float* x){} void run(int* p){int* q=p;{float* q=0;take(q);}}",
                "#define T int\nstatic void take(float* x){} void run(T* p){T* q=p;take(q);}",
            ] {
                assert!(diagnostics(lang, src).is_empty(), "{lang:?} {src}");
            }
        }
        // C pointer compatibility/integer-pointer constraints may be only
        // warnings. Keep existing conservative diagnostic policy.
        assert!(diagnostics(
            Lang::C,
            "static void take(float* x){} void run(int* p){int* q=p;take(q);}"
        )
        .is_empty());
        assert!(diagnostics(
            Lang::C,
            "static void sink(float* x){} void run(int n){int copy=n;sink(copy);}"
        )
        .is_empty());
        assert!(diagnostics(Lang::Cpp, "bool run(int* p){int* q=p;return q;}").is_empty());
        assert!(diagnostics(Lang::Cpp, "int* run(int p){const int q=0;return q;}").is_empty());
    }

    #[test]
    fn bounded_literal_locals_keep_exact_declared_primitive_types() {
        for (lang, src, span, message) in [
            (
                Lang::Cpp,
                "int* run(void){int q=0;return q;}",
                "q",
                "incompatible integer value",
            ),
            (
                Lang::Cpp,
                "int* run(void){char q=127;return q;}",
                "q",
                "incompatible integer value",
            ),
            (
                Lang::Cpp,
                "int* run(void){char q='a';return q;}",
                "q",
                "incompatible integer value",
            ),
            (
                Lang::Cpp,
                "int* run(void){bool q=false;return q;}",
                "q",
                "incompatible boolean value",
            ),
            (
                Lang::Cpp,
                "static void sink(float* x){} void run(void){int q=1;sink(q);}",
                "q",
                "incompatible integer value",
            ),
            (
                Lang::Cpp,
                "static void sink(float* x){} void run(void){int* q=0;sink(q);}",
                "q",
                "incompatible int pointer value",
            ),
            (
                Lang::C,
                "double run(void){int* q=0;return q;}",
                "q",
                "incompatible int pointer value",
            ),
            (
                Lang::Cpp,
                "double run(void){int* q=0;return q;}",
                "q",
                "incompatible int pointer value",
            ),
            (
                Lang::C,
                "int* run(void){float q=1.5;return q;}",
                "q",
                "incompatible floating-point value",
            ),
            (
                Lang::Cpp,
                "int* run(void){float q=1;return q;}",
                "q",
                "incompatible floating-point value",
            ),
            (
                Lang::C,
                "double run(void){int* q=0;int* r=q;return r;}",
                "r",
                "incompatible int pointer value",
            ),
            (
                Lang::Cpp,
                "int* run(void){short q=32767;short r=q;return r;}",
                "r",
                "incompatible integer value",
            ),
        ] {
            let got = diagnostics(lang, src);
            assert_eq!(got.len(), 1, "{lang:?} {src}: {got:?}");
            let ((a, b), msg) = &got[0];
            assert_eq!(&src[*a as usize..*b as usize], span);
            assert!(msg.contains(message), "{msg}");
        }
        for lang in [Lang::C, Lang::Cpp] {
            for src in [
                "int* run(void){int* q=0;return q;}",
                "void* run(void){int* q=0;return q;}",
                "double run(void){float q=1.5;return q;}",
                "long run(void){int q=32767;return q;}",
                "char run(void){char q='a';return q;}",
                "static void take(int* x){} void run(void){int* q=0;take(q);}",
                // These unsupported constructs preserve the previous
                // whole-body refusal, including later assignment/shadow.
                "int* run(void){int q=0;q=1;return q;}",
                "int* run(void){int q=0;{int* q=0;return q;}}",
                "int* run(void){int q=1+2;return q;}",
                "int* run(void){int q=(int)1;return q;}",
                "int* run(void){int q=32768;return q;}",
                "int* run(void){char q=128;return q;}",
                "int* run(void){int q=01;return q;}",
                "int* run(void){int q=1U;return q;}",
                "int* run(void){int* q=1;return 0;}",
                "double run(void){const int* q=0;return q;}",
                "double run(void){int** q=0;return q;}",
                "int* run(void){const int q=0;return q;}",
                "int* run(void){volatile int q=0;return q;}",
                "int* run(void){float q=0.00000000001;return q;}",
                "typedef int T; int* run(void){T q=0;return q;}",
                "#define ZERO 0\nint* run(void){int q=ZERO;return q;}",
            ] {
                assert!(diagnostics(lang, src).is_empty(), "{lang:?} {src}");
            }
        }
        for src in [
            // C pointer and integer/pointer conversions may only warn.
            "int* run(void){int q=0;return q;}",
            "static void take(float* x){} void run(void){int* q=0;take(q);}",
            "int run(void){int* q=0;return q;}",
            "_Bool run(void){_Bool q=1;return q;}",
        ] {
            assert!(diagnostics(Lang::C, src).is_empty(), "{src}");
        }
        for src in [
            "bool run(void){int* q=0;return q;}",
            "bool run(void){bool q=true;return q;}",
            "int* run(void){constexpr int q=0;return q;}",
            "int* run(void){int q=0;int& r=q;return r;}",
        ] {
            assert!(diagnostics(Lang::Cpp, src).is_empty(), "{src}");
        }
    }

    #[test]
    fn ordinary_conversions_and_uncertain_identity_are_not_guessed() {
        for (lang,src) in [
            (Lang::C,"static void take(){} static void run(void){take(1);}"),
            (Lang::C,"static void take(double x,_Bool b){} static void run(void){take('a',1);take(1,\"text\");}"),
            (Lang::C,"static void take(int x){} static void run(void){take(\"a\");}"),
            (Lang::C,"static void take(int x){} static void run(void){take(0);}"),
            (Lang::C,"static void take(int x); static void run(void){take();} static void take(int x){}"),
            (Lang::C,"static void run(void){take();} static void take(int x){}"),
            (Lang::C,"static void take(x) int x; {} static void run(void){take();}"),
            (Lang::C,"static void take(int x,...){} static void run(void){take();}"),
            (Lang::C,"#define take(x) x\nstatic void run(void){take();}"),
            (Lang::C,"??=define X 1\nstatic void take(int x){} static void run(void){take();}"),
            (Lang::C,"void take(int x){} static void run(void){take();}"),
            (Lang::Cpp,"static void take(double x,bool b){} static void run(){take('a',1);take(1,\"text\");}"),
            (Lang::Cpp,"static void take(int x){} static void take(bool x){} static void run(){take(1);}"),
            (Lang::Cpp,"static void take(int x=1){} static void run(){take();}"),
            (Lang::Cpp,"static void take(const char* x){} static void run(){take(\"a\");}"),
            (Lang::Cpp,"static void take(int x){} static void run(){take(1+2);}"),
            (Lang::Cpp,"static void take(int x){} static void run(){::take();}"),
            (Lang::Cpp,"template<class T> static void take(T x){} static void run(){take();}"),
        ]{
            assert!(diagnostics(lang,src).is_empty(),"{lang:?} {src:?}");
        }
    }
}
