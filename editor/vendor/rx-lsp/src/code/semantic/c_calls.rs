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
    Int,
    Double,
    Void,
}

impl Pointee {
    fn description(self) -> &'static str {
        match self {
            Self::Char => "char pointer",
            Self::Int => "int pointer",
            Self::Double => "double pointer",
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
            "int" => Pointee::Int,
            "double" => Pointee::Double,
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
struct ParameterBinding {
    id: usize,
    ty: ParameterType,
}

fn parameter_binding(file: &File, src: &str, param: &Parameter<'_>) -> Option<ParameterBinding> {
    let id = file.declaration(param.name)?;
    let symbol = file.symbols.get(id)?;
    let token = file.tokens.get(param.name)?;
    let mut named = file.named(file.text(src, param.name));
    if symbol.kind != Kind::Parameter
        || symbol.scope == 0
        || symbol.rename_unsafe
        || symbol.import.is_some()
        || symbol.at != (token.start, token.end)
        || named.next() != Some(id)
        || named.next().is_some()
        || file.scope_of.get(param.name).copied() != Some(symbol.scope)
        || !matches!(
            file.scopes.get(symbol.scope as usize)?.kind,
            ScopeKind::Function | ScopeKind::Block
        )
    {
        return None;
    }
    Some(ParameterBinding { id, ty: param.ty })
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

fn argument(
    file: &File,
    src: &str,
    token: usize,
    bindings: &HashMap<&str, ParameterBinding>,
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
        || !file.visible(binding.id, t.start, true)
        || file.lookup(name, scope, t.start, |s| s.kind == Kind::Parameter) != Some(binding.id)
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

struct Call {
    name: usize,
    args: Vec<Argument>,
}

/// Direct calls with only literal or proven same-function parameter arguments.
fn direct_call(
    file: &File,
    src: &str,
    i: usize,
    body: &Function<'_>,
    functions: &HashMap<&str, Function<'_>>,
    bindings: &HashMap<&str, ParameterBinding>,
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
        args.push(argument(file, src, a, bindings)?);
        a += 1;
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

/// Direct call statement sequences only. A final ordinary return of a single
/// literal, an exact parameter value, a proven direct call, or no value is
/// permitted. No local initializer, address expression, cast or alias is
/// guessed. Each target's full static definition must precede the call in
/// the same source, and all other identity uses are accounted.
fn calls(
    file: &File,
    src: &str,
    body: &Function<'_>,
    functions: &HashMap<&str, Function<'_>>,
) -> Option<BodyCalls> {
    let mut calls = Vec::new();
    let mut returned = None;
    let bindings: HashMap<_, _> = body
        .params
        .iter()
        .filter_map(|param| {
            parameter_binding(file, src, param).map(|binding| (file.text(src, param.name), binding))
        })
        .collect();
    let mut i = body.open + 1;
    while i < body.close {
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
        (ParameterType::Pointer(Pointee::Int | Pointee::Double), ArgumentKind::String) => {
            lang == Lang::Cpp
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
