//! Narrow TypeScript call diagnostics. The parser also handles JavaScript,
//! so we require an ordinary function whose parameters are all explicitly
//! annotated primitive TypeScript types. Never apply static type rules to
//! untyped JavaScript or approximate overloads, rest or complex defaults,
//! dynamic scopes, aliases or flow-sensitive call sites.

use super::{closing, is, literal, one_of, op, Literal, MAX_DIAGNOSTICS};
use crate::code::{
    keywords,
    model::{File, Kind, Span, Tk},
};
use crate::scan::Lang;
use std::collections::{HashMap, HashSet};

const MAX_ARGS: usize = 16;
const MAX_CALL_TOKENS: usize = 64;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Category {
    Boolean,
    Number,
    String,
    BigInt,
}

impl Category {
    fn name(self) -> &'static str {
        match self {
            Self::Boolean => "boolean",
            Self::Number => "number",
            Self::String => "string",
            Self::BigInt => "bigint",
        }
    }
}

fn annotation(file: &File, src: &str, i: usize) -> Option<Category> {
    Some(match file.text(src, i) {
        "boolean" => Category::Boolean,
        "number" => Category::Number,
        "string" => Category::String,
        "bigint" => Category::BigInt,
        _ => return None,
    })
}

fn identifier(file: &File, src: &str, i: usize) -> bool {
    let text = file.text(src, i);
    let mut b = text.bytes();
    file.tokens.get(i).is_some_and(|t| t.kind == Tk::Ident)
        && b.next()
            .is_some_and(|c| c.is_ascii_alphabetic() || matches!(c, b'_' | b'$'))
        && b.all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'$'))
        && !keywords(Lang::JS).contains(&text)
}

fn ordinary_function(file: &File, src: &str, name: usize) -> Option<usize> {
    if !identifier(file, src, name) || !is(file, src, name.checked_sub(1)?, "function") {
        return None;
    }
    let id = file.declaration(name)?;
    let s = &file.symbols[id];
    if s.kind != Kind::Function
        || s.rename_unsafe
        || s.import.is_some()
        || file.named(&s.name).any(|other| other != id)
        || !matches!(
            file.scopes.get(s.scope as usize)?.kind,
            crate::code::model::ScopeKind::File
                | crate::code::model::ScopeKind::Function
                | crate::code::model::ScopeKind::Block
        )
    {
        return None;
    }
    let f = name - 1;
    if f != 0 && !one_of(file, src, f - 1, &["}", ";", "{"]) {
        return None;
    }
    Some(id)
}

struct Signature {
    id: usize,
    scope: u32,
    params: Vec<Category>,
    required: usize,
    returns: Option<Category>,
    initial_adjacent: usize,
    adjacent: usize,
}

fn signature(file: &File, src: &str, name: usize) -> Option<Signature> {
    let id = ordinary_function(file, src, name)?;
    let close = closing(file, src, name + 1, "(", ")")?;
    let mut i = name + 2;
    let mut params = Vec::new();
    let mut required = 0;
    let mut optional_tail = false;
    while i < close {
        if params.len() >= MAX_ARGS
            || !identifier(file, src, i)
            || file.symbols[file.declaration(i)?].kind != Kind::Parameter
        {
            return None;
        }
        i += 1;
        let optional = op(file, src, i, "?");
        if optional {
            i += 1;
        }
        if i + 1 >= close || !op(file, src, i, ":") {
            return None;
        }
        let kind = annotation(file, src, i + 1)?;
        i += 2;
        // A default only qualifies when a complete, compatible primitive
        // literal follows. Unknown expressions and optional+default decline.
        let default = op(file, src, i, "=");
        if default {
            if optional {
                return None;
            }
            let (value, _, next) = literal(file, src, i + 1)?;
            if category(value)? != kind || next > close {
                return None;
            }
            i = next;
        }
        if optional || default {
            optional_tail = true;
        } else {
            // A required parameter after an optional/default may entail
            // explicit undefined or special binding behavior. Decline.
            if optional_tail {
                return None;
            }
            required += 1;
        }
        params.push(kind);
        if i == close {
            break;
        }
        if !op(file, src, i, ",") {
            return None;
        }
        i += 1;
    }
    if i != close {
        return None;
    }
    let mut body = close + 1;
    let annotated_return = op(file, src, body, ":");
    let returns = if annotated_return {
        let kind = annotation(file, src, body + 1);
        if kind.is_none() && !is(file, src, body + 1, "void") {
            return None;
        }
        body += 2;
        kind
    } else {
        None
    };
    // At least one explicit primitive annotation positively distinguishes
    // a TypeScript function from ordinary JavaScript. A zero-argument
    // function qualifies with a proven primitive or void result. Void is
    // sufficient for arity but deliberately yields no type inference.
    if params.is_empty() && !annotated_return {
        return None;
    }
    let body_end = closing(file, src, body, "{", "}")?;
    // Function declarations are hoisted. An earlier assertion or assignment
    // could narrow a function's callable type even before its declaration.
    // Only establish an adjacency chain when the declaration starts its
    // own scope (or the source). Other bodies use the separate first-call proof.
    let adjacent = if name == 1 || is(file, src, name - 2, "{") {
        body_end + 1 + usize::from(op(file, src, body_end + 1, ";"))
    } else {
        usize::MAX
    };
    Some(Signature {
        id,
        scope: file.symbols[id].scope,
        params,
        required,
        returns,
        initial_adjacent: adjacent,
        adjacent,
    })
}

fn category(kind: Literal) -> Option<Category> {
    Some(match kind {
        Literal::Boolean => Category::Boolean,
        Literal::Integer | Literal::Float | Literal::Number => Category::Number,
        Literal::String => Category::String,
        Literal::BigInt => Category::BigInt,
        _ => return None,
    })
}

struct Actual {
    kind: Category,
    at: Span,
}

fn arguments(file: &File, src: &str, open: usize) -> Option<(Vec<Actual>, usize)> {
    let close = closing(file, src, open, "(", ")")?;
    if close - open > MAX_CALL_TOKENS {
        return None;
    }
    let mut args = Vec::new();
    let mut i = open + 1;
    while i < close {
        if args.len() >= MAX_ARGS {
            return None;
        }
        let (kind, at, next) = literal(file, src, i)?;
        let kind = category(kind)?;
        if next > close {
            return None;
        }
        args.push(Actual { kind, at });
        i = next;
        if i == close {
            break;
        }
        if !op(file, src, i, ",") {
            return None;
        }
        i += 1;
    }
    (i == close).then_some((args, close + 1))
}

/// A whole call statement ends explicitly, at the enclosing brace/EOF, or
/// immediately before an unmistakable following declaration across a JS
/// line terminator. In particular U+2028/U+2029 are not ignored.
fn statement_end(file: &File, src: &str, next: usize) -> Option<usize> {
    if op(file, src, next, ";") {
        return Some(next + 1);
    }
    if next == file.tokens.len() || op(file, src, next, "}") {
        return Some(next);
    }
    if !one_of(
        file,
        src,
        next,
        &["function", "const", "let", "var", "return"],
    ) {
        return None;
    }
    let a = file.tokens.get(next.checked_sub(1)?)?.end as usize;
    let b = file.tokens.get(next)?.start as usize;
    src.get(a..b)
        .is_some_and(|s| s.contains(['\r', '\n', '\u{2028}', '\u{2029}']))
        .then_some(next)
}

/// Also allow the first statement of a simple root no-argument function.
/// There is no preceding flow narrowing inside this freshly entered body.
fn first_body_call(file: &File, src: &str, i: usize, sig: &Signature) -> bool {
    if sig.scope != 0
        || i < 5
        || !op(file, src, i - 1, "{")
        || closing(file, src, i - 3, "(", ")") != Some(i - 2)
    {
        return false;
    }
    let Some(id) = ordinary_function(file, src, i - 4) else {
        return false;
    };
    file.symbols[id].scope == 0 && id != sig.id
}

#[derive(Clone, Copy)]
enum ResultUse {
    Typed(Category),
    InferredConst(usize),
}

fn local_decl(file: &File, src: &str, name: usize, scope: u32) -> Option<usize> {
    let id = file.declaration(name)?;
    let s = &file.symbols[id];
    if !identifier(file, src, name)
        || !matches!(s.kind, Kind::Variable | Kind::Constant)
        || s.rename_unsafe
        || s.import.is_some()
        || s.scope != scope
        || file.scope_of.get(name).copied() != Some(scope)
    {
        return None;
    }
    Some(id)
}

/// No arbitrary expression or flow interpretation. Require a whole direct
/// typed initializer, or an immutable inferred const at the original
/// declaration-adjacent position (not after an arbitrary call sequence).
fn initializer_use(
    file: &File,
    src: &str,
    call: usize,
    sig: &Signature,
    scope: u32,
) -> Option<ResultUse> {
    if scope != sig.scope || sig.returns.is_none() || !op(file, src, call.checked_sub(1)?, "=") {
        return None;
    }
    if let Some(start) = call.checked_sub(5) {
        if start == sig.initial_adjacent
            && one_of(file, src, start, &["let", "const"])
            && op(file, src, start + 2, ":")
        {
            local_decl(file, src, start + 1, scope)?;
            return Some(ResultUse::Typed(annotation(file, src, start + 3)?));
        }
    }
    let start = call.checked_sub(3)?;
    if start == sig.initial_adjacent && is(file, src, start, "const") {
        let id = local_decl(file, src, start + 1, scope)?;
        let symbol = &file.symbols[id];
        if file.named(&symbol.name).any(|other| other != id) {
            return None;
        }
        return Some(ResultUse::InferredConst(id));
    }
    None
}

/// Only the first direct return in an ordinary root no-arg caller with an
/// explicit primitive result; no intervening branches or ASI newline after
/// the return keyword (including the Unicode JS line separators).
fn direct_return_use(file: &File, src: &str, call: usize, sig: &Signature) -> Option<ResultUse> {
    if sig.scope != 0
        || sig.returns.is_none()
        || call < 8
        || !is(file, src, call - 1, "return")
        || !op(file, src, call - 2, "{")
        || !op(file, src, call - 4, ":")
        || closing(file, src, call - 6, "(", ")") != Some(call - 5)
    {
        return None;
    }
    let id = ordinary_function(file, src, call - 7)?;
    if id == sig.id || file.symbols[id].scope != 0 {
        return None;
    }
    let gap = src.get(file.tokens[call - 1].end as usize..file.tokens[call].start as usize)?;
    if gap.contains(['\r', '\n', '\u{2028}', '\u{2029}']) {
        return None;
    }
    Some(ResultUse::Typed(annotation(file, src, call - 3)?))
}

/// A second, immediately adjacent declaration may use the inferred const
/// directly. No flow-based narrowing, mutations, destructuring, lookups
/// through other scopes, or propagation past this single statement.
fn inferred_const_mismatch(
    file: &File,
    src: &str,
    start: usize,
    id: usize,
    kind: Category,
    scope: u32,
) -> Option<(Span, String)> {
    if !one_of(file, src, start, &["let", "const"])
        || !op(file, src, start + 2, ":")
        || !op(file, src, start + 4, "=")
    {
        return None;
    }
    let target = local_decl(file, src, start + 1, scope)?;
    if target == id {
        return None;
    }
    let expected = annotation(file, src, start + 3)?;
    let reference = start + 5;
    let t = file.tokens.get(reference)?;
    if t.kind != Tk::Ident
        || !is(file, src, reference, &file.symbols[id].name)
        || t.start < file.symbols[id].from
        || file.scope_of.get(reference).copied() != Some(scope)
        || file.declaration(reference).is_some()
        || file.roles.contains_key(&(reference as u32))
        || file.aliased.contains_key(&(reference as u32))
        || file.lookup(file.text(src, reference), scope, t.start, |_| true) != Some(id)
        || statement_end(file, src, reference + 1).is_none()
        || expected == kind
    {
        return None;
    }
    Some((
        (t.start, t.end),
        format!(
            "Expected `{}`, found an incompatible {} inferred value.",
            expected.name(),
            kind.name()
        ),
    ))
}

fn supported(file: &File, src: &str) -> bool {
    matches!(file.lang, Lang::JS | Lang::Jsx)
        && !(file.rename_incomplete
        || file.rename_member_incomplete
        || src.contains("\\u") // escaped/normalized identifier spellings
        || ["@ts-nocheck", "@ts-ignore", "@ts-expect-error"].iter().any(|d| src.contains(d))
        || file.tokens.iter().enumerate().any(|(i, t)| {
            t.kind == Tk::Ident && (
                !file.text(src, i).is_ascii()
                || one_of(file, src, i, &[
                    "import", "export", "declare", "namespace", "module", "with", "eval",
                    "type", "interface", "asserts", "is", "as", "satisfies",
                ])
            )
        }))
}

fn signatures<'a>(file: &File, src: &'a str) -> HashMap<&'a str, Signature> {
    let mut signatures = HashMap::new();
    let mut seen = HashSet::new();
    let mut ambiguous = HashSet::new();
    for (i, t) in file.tokens.iter().enumerate() {
        if t.kind == Tk::Ident && i > 0 && is(file, src, i - 1, "function") {
            let name = file.text(src, i);
            // Some local bindings coalesce overload declarations into one
            // symbol. A separate lexical count ensures we never mistake an
            // implementation signature for the full overload set.
            if !seen.insert(name) {
                ambiguous.insert(name);
            }
            if let Some(s) = signature(file, src, i) {
                signatures.insert(name, s);
            }
        }
    }
    signatures.retain(|name, _| !ambiguous.contains(name));
    signatures
}

/// Exact adjacent inferred let, after a proven ordinary declaration.
/// Scan signatures once, then visit candidates in lexical order. The cap
/// is deterministic even when the signature map iteration order differs.
pub(super) fn return_hints(file: &File, src: &str) -> HashMap<usize, &'static str> {
    let mut hints = HashMap::new();
    if !src.contains("function") || !supported(file, src) {
        return hints;
    }
    let signatures = signatures(file, src);
    for (start, _) in file.tokens.iter().enumerate() {
        if hints.len() >= 128 {
            break;
        }
        if !is(file, src, start, "let") || !op(file, src, start + 2, "=") {
            continue;
        }
        let call = start + 3;
        let Some(s) = signatures.get(file.text(src, call)) else {
            continue;
        };
        let Some(kind) = s.returns else {
            continue;
        };
        let Some(id) = local_decl(file, src, start + 1, s.scope) else {
            continue;
        };
        if start != s.initial_adjacent
            || file.symbols[id].kind != Kind::Variable
            || file.named(&file.symbols[id].name).any(|other| other != id)
            || file.scope_of.get(call).copied() != Some(s.scope)
            || file.declaration(call).is_some()
            || file.roles.contains_key(&(call as u32))
            || file.aliased.contains_key(&(call as u32))
            || file.lookup(
                file.text(src, call),
                s.scope,
                file.tokens[call].start,
                |_| true,
            ) != Some(s.id)
        {
            continue;
        }
        let Some((args, next)) = arguments(file, src, call + 1) else {
            continue;
        };
        if op(file, src, next, ";")
            && (s.required..=s.params.len()).contains(&args.len())
            && args.iter().zip(&s.params).all(|(a, e)| a.kind == *e)
        {
            hints.insert(start, kind.name());
        }
    }
    hints
}

pub(super) fn check(file: &File, src: &str, errors: &mut Vec<(Span, String)>) {
    if errors.len() >= MAX_DIAGNOSTICS || !src.contains("function") || !supported(file, src) {
        return;
    }
    let mut signatures = signatures(file, src);
    if signatures.is_empty() {
        return;
    }
    for (i, t) in file.tokens.iter().enumerate() {
        if errors.len() >= MAX_DIAGNOSTICS {
            break;
        }
        if t.kind != Tk::Ident {
            continue;
        }
        let Some(s) = signatures.get_mut(file.text(src, i)) else {
            continue;
        };
        let Some(&scope) = file.scope_of.get(i) else {
            continue;
        };
        let adjacent = i == s.adjacent && scope == s.scope;
        let result_use =
            initializer_use(file, src, i, s, scope).or_else(|| direct_return_use(file, src, i, s));
        if !adjacent && !first_body_call(file, src, i, s) && result_use.is_none() {
            continue;
        }
        if file.declaration(i).is_some()
            || file.roles.contains_key(&(i as u32))
            || file.aliased.contains_key(&(i as u32))
            || file.lookup(file.text(src, i), scope, t.start, |_| true) != Some(s.id)
        {
            continue;
        }
        let Some((args, next)) = arguments(file, src, i + 1) else {
            continue;
        };
        let Some(end) = statement_end(file, src, next) else {
            continue;
        };
        if adjacent {
            s.adjacent = end;
        }
        let name = file.text(src, i);
        if !(s.required..=s.params.len()).contains(&args.len()) {
            let expected = if s.required == s.params.len() {
                format!(
                    "{} argument{}",
                    s.required,
                    if s.required == 1 { "" } else { "s" }
                )
            } else {
                format!("{} to {} arguments", s.required, s.params.len())
            };
            errors.push((
                (t.start, t.end),
                format!(
                    "Function `{name}` expects {expected}, but received {}.",
                    args.len()
                ),
            ));
        } else if let Some((index, (actual, expected))) = args
            .iter()
            .zip(&s.params)
            .enumerate()
            .find(|(_, (a, e))| a.kind != **e)
        {
            errors.push((
                actual.at,
                format!(
                    "Argument {} of `{name}` expects `{}`, but has an incompatible {} literal.",
                    index + 1,
                    expected.name(),
                    actual.kind.name()
                ),
            ));
        } else if let (Some(use_site), Some(kind)) = (result_use, s.returns) {
            match use_site {
                ResultUse::Typed(expected) if expected != kind => {
                    errors.push((
                        (t.start, file.tokens[next - 1].end),
                        format!(
                            "Expected `{}`, found an incompatible {} return value.",
                            expected.name(),
                            kind.name()
                        ),
                    ));
                }
                ResultUse::InferredConst(id) => {
                    if let Some(d) = inferred_const_mismatch(file, src, end, id, kind, scope) {
                        errors.push(d);
                    }
                }
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn checks(src: &str) -> Vec<(Span, String)> {
        let f = crate::code::analyze(Lang::JS, src).unwrap();
        let mut errors = vec![];
        super::super::check(&f, src, &mut errors);
        errors
    }
    fn bad(src: &str, span: &str, part: &str) {
        let d = checks(src);
        assert_eq!(d.len(), 1, "{src}: {d:?}");
        let (a, b) = d[0].0;
        assert_eq!(&src[a as usize..b as usize], span);
        assert!(d[0].1.contains(part), "{d:?}");
    }
    #[test]
    fn exact_return_hints_and_conservative_omissions() {
        for (src, expected) in [
            ("function outer(){function f(a:number):number{return a;} let result=f(1);}", "number"),
            ("function outer(){function f():boolean{return true;} let result=f();}", "boolean"),
            ("function outer(){function f(a:boolean):boolean{return a;} let result=f(true);}", "boolean"),
            ("function outer(){function f(a:string):string{return a;} let result=f('x');}", "string"),
            ("function outer(){function f(a:bigint):bigint{return a;} let result=f(1n);}", "bigint"),
            ("function outer(){function f(a:number,b:boolean):string{return 'x';} let result=f(1,true);}", "string"),
            ("function f():number{return 1;} let result=f();", "number"),
            ("function f(a:number=1):number{return a;} let result=f();", "number"),
            ("function f(a:number,b?:boolean):number{return a;} let result=f(1);", "number"),
        ] {
            let file = crate::code::analyze(Lang::JS, src).unwrap();
            let hints = return_hints(&file, src);
            let token = file.tokens.iter().enumerate().find(|(i, _)| is(&file, src, *i, "let")).unwrap().0;
            assert_eq!(hints, HashMap::from([(token, expected)]), "{src}");
        }
        for src in [
            "function outer(){function f(a:number):number{return a;} let result=f('x');}",
            "function outer(){function f(a:number):number{return a;} let result=f();}",
            "function outer(){function f(a:number):number{return a;} let result=f(1,2);}",
            "function outer(){function f<T>(a:T):T{return a;} let result=f(1);}",
            "function outer(){function f(a:number|string):string{return '';} let result=f(1);}",
            "function outer(){function f():number|string{return 1;} let result=f();}",
            "function outer(){function f():any{return 1;} let result=f();}",
            "function outer(){function f():unknown{return 1;} let result=f();}",
            "function outer(){function f():never{throw new Error()} let result=f();}",
            "function outer(){function f():number{return 1;} let other=0; let result=f();}",
            "function outer(){function f():number{return 1;} let result=f() as any;}",
            "function outer(){function f():number{return 1;} let result=f()+1;}",
            "function outer(){function f():number{return 1;} let result=f().toString();}",
            "function outer(){function f():number{return 1;} let result=f()}",
            "function outer(){function f(a:number):number;function f(a:string):string;function f(a:any):any{return a;} let result=f(1);}",
            "function outer(){function f():number{return 1;} let result=f(); function nested(){let result=0;}}",
            "// @ts-nocheck\nfunction outer(){function f():number{return 1;} let result=f();}",
            "function outer(){function f(a:number):number{return a;} let result=f(null);}",
        ] {
            let file = crate::code::analyze(Lang::JS, src).unwrap();
            assert!(return_hints(&file, src).is_empty(), "{src}");
        }
    }

    #[test]
    fn return_hint_cap_is_lexical() {
        let src = (0..130)
            .map(|i| format!("function outer{i}(){{function f{i}():number{{return 1;}} let result{i}=f{i}();}}"))
            .collect::<Vec<_>>()
            .join("\n");
        let file = crate::code::analyze(Lang::JS, &src).unwrap();
        let hints = return_hints(&file, &src);
        assert_eq!(hints.len(), 128);
        let mut expected = file
            .tokens
            .iter()
            .enumerate()
            .filter_map(|(i, _)| is(&file, &src, i, "let").then_some(i));
        assert!(expected
            .by_ref()
            .take(128)
            .all(|i| hints.get(&i) == Some(&"number")));
        assert!(expected.all(|i| !hints.contains_key(&i)));
        // A single excessively long physical line exceeds the existing parser
        // budget and remains ineligible rather than bypassing that safeguard.
        let one_line = src.replace('\n', "");
        let file = crate::code::analyze(Lang::JS, &one_line).unwrap();
        assert!(return_hints(&file, &one_line).is_empty());
    }

    #[test]
    fn exact_ts_primitive_arguments_and_arity() {
        bad(
            "function f(a:number,b:boolean):void{} f('x',true);",
            "'x'",
            "expects `number`",
        );
        bad(
            "function f(a:number,b:boolean){} f(1);",
            "f",
            "expects 2 arguments",
        );
        bad("function f(a:number){} f(1,2);", "f", "expects 1 argument");
        bad(
            "function refresh():void{} refresh(1);",
            "refresh",
            "expects 0 arguments",
        );
        assert!(checks("function refresh():void{} refresh();").is_empty());
        assert!(checks("function refresh(){} refresh(1);").is_empty());
        assert!(checks("function refresh():any{} refresh(1);").is_empty());
        bad("function f(a:number){} f();", "f", "received 0");
        bad("function f(a:bigint){} f(1);", "1", "expects `bigint`");
        bad("function f(a:number){} f(1,true);", "f", "received 2");
        bad(
            "function f(a:number){} f(1); f(false);",
            "false",
            "expects `number`",
        );
        bad(
            "function f(a:number){} function g(){f(true);}",
            "true",
            "expects `number`",
        );
        bad(
            "function f(a:number){}\u{2028}f(true)\u{2029}let z=1;",
            "true",
            "expects `number`",
        );
        bad(
            "function outer(){function f(a:number){} f(false);}",
            "false",
            "expects `number`",
        );
    }
    #[test]
    fn exact_ts_result_and_inferred_const() {
        bad(
            "function get():number{return 1;} const x:boolean=get();",
            "get()",
            "incompatible number return value",
        );
        bad(
            "function yes(a:boolean):boolean{return a;} let y:number=yes(true);",
            "yes(true)",
            "incompatible boolean return value",
        );
        bad(
            "function text(a:number):string{return 'x';} const x:bigint=text(1);",
            "text(1)",
            "incompatible string return value",
        );
        bad(
            "function val(a:number):number{return a;} const tmp=val(1); const x:boolean=tmp;",
            "tmp",
            "incompatible number inferred value",
        );
        bad(
            "function get(a:number):number{return a;} function caller():boolean{return get(1);}",
            "get(1)",
            "incompatible number return value",
        );
        bad(
            "function zero():bigint{return 1n;} const x:string=zero();",
            "zero()",
            "incompatible bigint return value",
        );
        bad(
            "function get(a:number):number{return a;} const x:boolean=get('s');",
            "'s'",
            "expects `number`",
        );
        for src in [
            "function get():number{return 1;} const x:number=get();",
            "function get(a:number):number{return a;} const x:any=get(1);",
            "function get(a:number):number{return a;} const x:unknown=get(1);",
            "function get(a:number):number{return a;} const x:boolean=get(1) as any;",
            "function get(a:number):number{return a;} function caller():number{return get(1);}",
            "function get(a:number):number{return a;} function caller():void{return\u{2028}get(1);}",
            "function get(a:number):number{return a;} const tmp=get(1); const x:number=tmp;",
            "function get(a:string):string;function get(a:number):number;function get(a:any):any{return a;} const x:string=get('x');",
            "function get():any{return 1;} const x:boolean=get();",
            "function get():never{throw new Error()} const x:boolean=get();",
            "function get():number{return 1;} const x:number|string=get();",
            "function get(a:number):number{return a;} const x:boolean=Boolean(get(1));",
            "function get():number{return 1;} const tmp=get(); let other=1; const x:boolean=tmp;",
            "function get():number{return 1;} let tmp=get(); const x:boolean=tmp;",
            "function get():number{return 1;} const tmp=get(); const x:boolean=unknown(tmp);",
            "function get():number{return 1;} function caller():boolean{return\u{2029}get();}",
            "function get():number{return 1;} const x:boolean=get().valueOf();",
        ]{assert!(checks(src).is_empty(),"{src}: {:?}",checks(src));}
    }

    #[test]
    fn valid_or_flow_uncertain_contexts() {
        for src in [
            "function f(a,b){} f('x',true,1);",
            "function f(a:number,b:boolean){} f(1,true);",
            "function f(a:bigint){} f(1n);",
            "function f(a:string){} f('x');",
            "function f(a:number){} f(-1.5);",
            "function f(a:number,b?:boolean){} f(1);",
            "function f(a:number,b=true){} f(1);",
            "function f(...a:number[]){} f(1,2,3);",
            "function f(a:number|string){} f('x');",
            "function f(a:any){} f('x');",
            "function f(a:unknown){} f('x');",
            "function f<T>(a:T){} f('x');",
            "function f(a:string):void;function f(a:number):void;function f(a:any){} f('x');",
            "function f(a:number,b:boolean):void;function f(a:number){} f(1,true);",
            "function outer(){function f(a:number,b:boolean):void;function f(a:number){} f(1,true);}",
            "function check(x:unknown):asserts x is ((a:string)=>void){} check(f); function f(a:number){} f('x');",
            "function f(a:number){} function g(){const f=(a:boolean)=>a; f(true);}",
            "function f(a:number){} f(null);",
            "function f(a:number){} f(unknown());",
            "function f(a:number){} obj.f(true);",
            "function f(a:number){} f(...values);",
            "function f(a:number){} let x=1; f(true);",
            "function f(a:number){} if(guard(f)){f('x');}",
            "function f(a:number){} f(true)\n.foo;",
            "function f(a:number):number{return 1;} f(1);",
            "function f(a:number){} f(1)\u{2028}f(2);",
            "function f(a:number){} function g(){let x=1; f(true);}",
            "export function f(a:number){} f(true);",
            "// @ts-nocheck\nfunction f(a:number){} f(true);",
            "function f(a:number){}\n// @ts-ignore\nf(true);",
            "function f(a:number){}\n// @ts-expect-error\nf(true);",
            "function f(a:number){} function check(x:unknown):asserts x is ((a:string)=>void){} check(f);f('x');",
        ]{assert!(checks(src).is_empty(),"{src}: {:?}",checks(src));}
    }
    #[test]
    fn exact_ts_trailing_optional_and_literal_default_parameters() {
        for (src, span, detail) in [
            (
                "function f(a:number,b?:boolean){} f();",
                "f",
                "expects 1 to 2 arguments",
            ),
            (
                "function f(a:number,b?:boolean){} f(1,2);",
                "2",
                "expects `boolean`",
            ),
            (
                "function f(a:number,b?:boolean){} f(1,true,3);",
                "f",
                "received 3",
            ),
            (
                "function f(a:number=1,b:string='x'){} f(false);",
                "false",
                "expects `number`",
            ),
            (
                "function f(a:number=1,b:string='x'){} f(1,true);",
                "true",
                "expects `string`",
            ),
            (
                "function f(a:number=1):number{return a;} const x:string=f();",
                "f()",
                "incompatible number return value",
            ),
        ] {
            bad(src, span, detail);
        }
        for src in [
            "function f(a:number,b?:boolean){} f(1); f(1,true);",
            "function f(a?:number){} f(); f(undefined); f(1);",
            "function f(a:number=1,b:string='x'){} f(); f(1); f(1,'y');",
            "function f(a:number=1,b:string){} f('x');",
            "function f(a:number=unknown()){} f(false);",
            "function f(a:number='x'){} f(false);",
            "function f(a?:number,b:string){} f();",
            "function f(a?:number=1){} f();",
            "function f(a:number,b?:boolean){} f(1,null);",
            "function f(a:number,b?:boolean){} f(...items);",
        ] {
            assert!(checks(src).is_empty(), "{src}: {:?}", checks(src));
        }
    }

    #[test]
    fn diagnostic_budget() {
        let mut src = "function f(a:number){}".to_owned();
        for _ in 0..64 {
            src.push_str("f(true);");
        }
        assert_eq!(checks(&src).len(), MAX_DIAGNOSTICS);
    }
}
