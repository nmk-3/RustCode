//! Conservative ordinary same-class static method calls in Java and C#.
//! No overload resolution, inheritance, imports, partial types, generics,
//! argument conversions, optional/named/variadic arguments or local
//! receiver resolution. A method identity must be positively established.
use crate::{
    code::{
        keywords,
        model::{File, Kind, ScopeKind, Span, Tk},
    },
    scan::Lang,
};
use std::collections::{HashMap, HashSet};

const MAX_ITEMS: usize = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Category {
    Boolean,
    Integer,
    Float,
    Character,
    String,
}

impl Category {
    fn description(self) -> &'static str {
        match self {
            Self::Boolean => "boolean",
            Self::Integer => "integer",
            Self::Float => "floating-point",
            Self::Character => "character",
            Self::String => "string",
        }
    }

    fn numeric(self) -> bool {
        matches!(self, Self::Integer | Self::Float | Self::Character)
    }

    fn incompatible(self, actual: Self) -> bool {
        // Do not infer numeric widths, constant conversions, widening or
        // narrowing (including char), boxing/unboxing, or language-version
        // conversion details. Only unrelated primitive categories differ.
        self != actual && !(self.numeric() && actual.numeric())
    }
}

fn primitive(lang: Lang, text: &str) -> Option<Category> {
    use Category::*;
    Some(match (lang, text) {
        (Lang::Java, "boolean") | (Lang::CSharp, "bool") => Boolean,
        (Lang::Java, "byte" | "short" | "int" | "long")
        | (
            Lang::CSharp,
            "byte" | "sbyte" | "short" | "ushort" | "int" | "uint" | "long" | "ulong",
        ) => Integer,
        (Lang::Java, "float" | "double") | (Lang::CSharp, "float" | "double" | "decimal") => Float,
        (_, "char") => Character,
        // Java String is an ordinary class name that can be shadowed in
        // another file. C# string is the non-shadowable primitive keyword.
        (Lang::CSharp, "string") => String,
        _ => return None,
    })
}

/// Standard implicit primitive numeric conversions for a *typed value*,
/// not a constant-expression literal. Both spellings must be built-in
/// numeric keywords; no compiler-dependent native integers, dynamic
/// values, aliases, literal narrowing, boxing or user conversions.
fn numeric_widening(lang: Lang, source: &str, destination: &str) -> Option<bool> {
    let from = primitive(lang, source)?;
    let to = primitive(lang, destination)?;
    if !from.numeric() || !to.numeric() {
        return None;
    }
    if source == destination {
        return Some(true);
    }
    Some(match lang {
        Lang::Java => match source {
            "byte" => matches!(destination, "short" | "int" | "long" | "float" | "double"),
            "short" | "char" => matches!(destination, "int" | "long" | "float" | "double"),
            "int" => matches!(destination, "long" | "float" | "double"),
            "long" => matches!(destination, "float" | "double"),
            "float" => destination == "double",
            _ => false,
        },
        Lang::CSharp => match source {
            "sbyte" => matches!(
                destination,
                "short" | "int" | "long" | "float" | "double" | "decimal"
            ),
            "byte" => matches!(
                destination,
                "short"
                    | "ushort"
                    | "int"
                    | "uint"
                    | "long"
                    | "ulong"
                    | "float"
                    | "double"
                    | "decimal"
            ),
            "short" => matches!(destination, "int" | "long" | "float" | "double" | "decimal"),
            "ushort" | "char" => {
                matches!(
                    destination,
                    "int" | "uint" | "long" | "ulong" | "float" | "double" | "decimal"
                ) || source == "char" && destination == "ushort"
            }
            "int" => matches!(destination, "long" | "float" | "double" | "decimal"),
            "uint" => matches!(
                destination,
                "long" | "ulong" | "float" | "double" | "decimal"
            ),
            "long" | "ulong" => matches!(destination, "float" | "double" | "decimal"),
            "float" => destination == "double",
            _ => false,
        },
        _ => return None,
    })
}

fn identifier(file: &File, src: &str, i: usize) -> bool {
    let name = file.text(src, i);
    let mut bytes = name.bytes();
    file.tokens.get(i).is_some_and(|t| t.kind == Tk::Ident)
        && bytes
            .next()
            .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && name != "_"
        && !keywords(file.lang).contains(&name)
}

fn pair(file: &File, src: &str, open: usize, left: &str, right: &str) -> Option<usize> {
    if file.text(src, open) != left {
        return None;
    }
    let close = *file.mate.get(open)? as usize;
    (close > open && file.text(src, close) == right && file.mate.get(close) == Some(&(open as u32)))
        .then_some(close)
}

fn unique(file: &File, src: &str, token: usize, kind: Kind) -> bool {
    let Some(id) = file.declaration(token) else {
        return false;
    };
    file.symbols[id].kind == kind && file.named(file.text(src, token)).all(|other| other == id)
}

fn literal(file: &File, src: &str, i: usize) -> Option<Category> {
    let text = file.text(src, i);
    match file.tokens.get(i).map(|t| t.kind) {
        Some(Tk::Ident) => matches!(text, "true" | "false").then_some(Category::Boolean),
        Some(Tk::Number) => {
            let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
            if digits(text) {
                Some(Category::Integer)
            } else if text
                .split_once('.')
                .is_some_and(|(a, b)| digits(a) && digits(b))
            {
                Some(Category::Float)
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
                Category::Character
            } else {
                Category::String
            })
        }
        _ => None,
    }
}

/// Class inherits java.lang.Object/System.Object implicitly. Even when
/// no base type is written, inherited member spellings are not unique.
fn inherited_name(name: &str) -> bool {
    matches!(
        name,
        "getClass"
            | "hashCode"
            | "equals"
            | "clone"
            | "toString"
            | "notify"
            | "notifyAll"
            | "wait"
            | "finalize"
            | "Equals"
            | "ReferenceEquals"
            | "GetHashCode"
            | "GetType"
            | "ToString"
            | "MemberwiseClone"
            | "Finalize"
    )
}

#[derive(Clone, Copy)]
struct Binding {
    id: usize,
    category: Category,
    ready: u32,
}

fn exact_binding(
    file: &File,
    src: &str,
    token: usize,
    spelling: &str,
    category: Category,
    kind: Kind,
    ready: u32,
) -> Option<Binding> {
    let id = file.declaration(token)?;
    let symbol = file.symbols.get(id)?;
    let t = file.tokens.get(token)?;
    let mut named = file.named(file.text(src, token));
    if symbol.kind != kind
        || symbol.scope == 0
        || symbol.rename_unsafe
        || symbol.import.is_some()
        || symbol.at != (t.start, t.end)
        || symbol.ty.as_ref() != spelling
        || named.next() != Some(id)
        || named.next().is_some()
        || file.scope_of.get(token).copied() != Some(symbol.scope)
        || !matches!(
            file.scopes.get(symbol.scope as usize)?.kind,
            ScopeKind::Function | ScopeKind::Block
        )
    {
        return None;
    }
    Some(Binding {
        id,
        category,
        ready,
    })
}

struct Method<'a> {
    name: usize,
    open: usize,
    close: usize,
    params: Vec<(&'a str, Category)>,
    param_bindings: Vec<(&'a str, Binding)>,
    result: Option<(usize, Category)>,
}

fn method<'a>(
    file: &File,
    src: &'a str,
    start: usize,
    class_end: usize,
    class_name: &str,
) -> Option<(Method<'a>, usize)> {
    let mut i = start;
    let mut access = false;
    let mut static_modifier = false;
    while matches!(
        file.text(src, i),
        "public" | "private" | "protected" | "internal" | "static"
    ) {
        let modifier = file.text(src, i);
        if modifier == "static" {
            if static_modifier {
                return None;
            }
            static_modifier = true;
        } else {
            if access || modifier == "internal" && file.lang != Lang::CSharp {
                return None;
            }
            access = true;
        }
        i += 1;
    }
    let result_text = file.text(src, i);
    let result = primitive(file.lang, result_text).map(|category| (i, category));
    if !static_modifier || result_text != "void" && result.is_none() {
        return None;
    }
    let name = i + 1;
    if !identifier(file, src, name)
        || file.text(src, name) == class_name
        || !unique(file, src, name, Kind::Method)
        || inherited_name(file.text(src, name))
    {
        return None;
    }
    let id = file.declaration(name)?;
    if file.symbols[id].container.as_ref() != class_name {
        return None;
    }
    let params_end = pair(file, src, name + 1, "(", ")")?;
    let mut params = Vec::new();
    let mut param_bindings = Vec::new();
    let mut names = HashSet::new();
    i = name + 2;
    while i < params_end {
        let spelling = file.text(src, i);
        let category = primitive(file.lang, spelling)?;
        if i + 1 >= params_end
            || !identifier(file, src, i + 1)
            || !file
                .declaration(i + 1)
                .is_some_and(|id| file.symbols[id].kind == Kind::Parameter)
            || !names.insert(file.text(src, i + 1))
            || params.len() >= MAX_ITEMS
        {
            return None;
        }
        params.push((spelling, category));
        // A signature still supports literal-only calls if a parameter
        // name is reused elsewhere in the class. Only a separately
        // proven unique binding may be used as a value argument.
        if let Some(binding) = exact_binding(
            file,
            src,
            i + 1,
            spelling,
            category,
            Kind::Parameter,
            file.tokens[i + 1].end,
        ) {
            param_bindings.push((file.text(src, i + 1), binding));
        }
        i += 2;
        if i < params_end {
            if file.text(src, i) != "," || i + 1 == params_end {
                return None;
            }
            i += 1;
        }
    }
    let open = params_end + 1;
    let close = pair(file, src, open, "{", "}")?;
    if close >= class_end {
        return None;
    }
    Some((
        Method {
            name,
            open,
            close,
            params,
            param_bindings,
            result,
        },
        close + 1,
    ))
}

/// Syntactically ordinary, definitely initialized primitive locals.
/// Width/constant conversions are checked only to establish initializer
/// validity in this narrow subset; no range diagnostics are emitted.
fn safe_literal_initializer(
    file: &File,
    src: &str,
    spelling: &str,
    expected: Category,
    token: usize,
) -> bool {
    let Some(actual) = literal(file, src, token) else {
        return false;
    };
    let word = file.text(src, token);
    match expected {
        Category::Boolean | Category::String => expected == actual,
        Category::Character => {
            actual == Category::Character
                && word
                    .strip_prefix('\'')
                    .and_then(|w| w.strip_suffix('\''))
                    .is_some_and(|body| body.encode_utf16().count() == 1)
        }
        Category::Integer | Category::Float if actual == Category::Integer => {
            // Positive decimal Int32 literals only (avoid Java's octal
            // syntax). Int32 -> float/double/decimal is an allowed primitive
            // assignment; integral destinations require representability.
            if word.len() > 1 && word.starts_with('0') {
                return false;
            }
            let Ok(value) = word.parse::<u32>() else {
                return false;
            };
            let limit = match (file.lang, spelling) {
                (Lang::Java, "byte") | (Lang::CSharp, "sbyte") => 127,
                (Lang::CSharp, "byte") => 255,
                (_, "short") => 32_767,
                (Lang::CSharp, "ushort") => 65_535,
                _ => i32::MAX as u32,
            };
            value <= limit
        }
        // An ordinary unsuffixed fractional literal is double, not
        // float/decimal. Limit to short finite decimal text, avoiding
        // overflow, underflow and suffix-specific conversion claims.
        Category::Float => spelling == "double" && actual == Category::Float && word.len() <= 16,
        _ => false,
    }
}

struct Argument {
    at: usize,
    category: Category,
    form: &'static str,
    binding_id: Option<usize>,
}

fn argument(
    file: &File,
    src: &str,
    token: usize,
    bindings: &HashMap<&str, Binding>,
) -> Option<Argument> {
    if let Some(category) = literal(file, src, token) {
        return Some(Argument {
            at: token,
            category,
            form: "literal",
            binding_id: None,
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
        || t.start < binding.ready
        || t.start < symbol.from
        || !file.visible(binding.id, t.start, true)
        || file.lookup(name, scope, t.start, |s| {
            matches!(s.kind, Kind::Variable | Kind::Parameter)
        }) != Some(binding.id)
    {
        return None;
    }
    Some(Argument {
        at: token,
        category: binding.category,
        form: "value",
        binding_id: Some(binding.id),
    })
}

struct Call {
    name: usize,
    args: Vec<Argument>,
    expected_result: Option<(usize, Category)>,
}

/// Only complete direct call statements, typed primitive initializers of
/// direct calls, safe literal-initialized locals, or an explicit final
/// return of a direct call. No receivers, assignments/flow-dependent
/// initialization, compound expressions, untyped bindings or casts.
fn calls(
    file: &File,
    src: &str,
    body: &Method<'_>,
    methods: &HashMap<&str, Method<'_>>,
) -> Option<Vec<Call>> {
    let mut calls = Vec::new();
    let mut bindings: HashMap<_, _> = body.param_bindings.iter().copied().collect();
    let mut i = body.open + 1;
    while i < body.close {
        let (name, expected_result, explicit_return) = if file.text(src, i) == "return" {
            (i + 1, Some(body.result?), true)
        } else if let Some(category) = primitive(file.lang, file.text(src, i)) {
            // Exact local declaration with an explicitly spelled, built-in
            // primitive type. Do not infer var, arrays, nullable, aliases,
            // or ordinary assignments to an existing name.
            if !identifier(file, src, i + 1)
                || !unique(file, src, i + 1, Kind::Variable)
                || file.text(src, i + 2) != "="
            {
                return None;
            }
            let init = i + 3;
            if init + 1 < body.close
                && file.text(src, init + 1) == ";"
                && safe_literal_initializer(file, src, file.text(src, i), category, init)
            {
                let binding = exact_binding(
                    file,
                    src,
                    i + 1,
                    file.text(src, i),
                    category,
                    Kind::Variable,
                    file.tokens[init + 1].end,
                )?;
                if bindings.len() >= MAX_ITEMS
                    || bindings.insert(file.text(src, i + 1), binding).is_some()
                {
                    return None;
                }
                i = init + 2;
                continue;
            }
            (i + 3, Some((i, category)), false)
        } else {
            (i, None, false)
        };
        if !identifier(file, src, name)
            || !methods.contains_key(file.text(src, name))
            || file.declaration(name).is_some()
        {
            return None;
        }
        let close = pair(file, src, name + 1, "(", ")")?;
        if close + 1 >= body.close
            || file.text(src, close + 1) != ";"
            || explicit_return && close + 2 != body.close
        {
            return None;
        }
        let mut args = Vec::new();
        let mut a = name + 2;
        while a < close {
            if args.len() >= MAX_ITEMS {
                return None;
            }
            args.push(argument(file, src, a, &bindings)?);
            a += 1;
            if a < close {
                if file.text(src, a) != "," || a + 1 == close {
                    return None;
                }
                a += 1;
            }
        }
        calls.push(Call {
            name,
            args,
            expected_result,
        });
        i = close + 2;
    }
    Some(calls)
}

fn supported(file: &File, src: &str) -> bool {
    matches!(file.lang,Lang::Java|Lang::CSharp)
        && src.len()<=super::MAX_TEXT_BYTES
        && file.tokens.len()<=super::MAX_TOKENS
        && file.errors.is_empty()
        && !file.rename_incomplete
        && !file.rename_member_incomplete
        // Java translates Unicode escapes before comments/lexing. C# can
        // spell identifiers with escapes too. Neither is normalized here.
        && !src.contains("\\u")
        && !src.contains("\\U")
        // C# directives are lexed as comments, so inspect source rather
        // than trusting the ordinary token sequence to retain them.
        && (file.lang != Lang::CSharp || !src.contains('#'))
        && !file.tokens.iter().enumerate().any(|(i,t)| {
            if matches!(t.kind,Tk::Str|Tk::Comment){return false;}
            let text=file.text(src,i);
            t.kind==Tk::Ident && (!text.is_ascii() || text.contains(['@','$','\\']))
                || matches!(text,
                    "@"|"#"|"$"|"package"|"import"|"using"|"namespace"|"partial"|"extends"|"implements"
                    |"interface"|"enum"|"record"|"struct"|"delegate"|"dynamic"|"extern"|"native"
                    |"params"|"ref"|"out"|"in"|"this"|"base"|"super"|"new"|"where"|"throws"
                    |"<"|">"|"::"|"..."|"=>")
        })
}

fn check_inner(file: &File, src: &str, errors: &mut Vec<(Span, String)>) -> Option<()> {
    // Exact one ordinary root class, with no namespace, imports, base list,
    // nested classes, fields, constructors, or non-static methods.
    let mut i = 0;
    if file.text(src, i) == "public" {
        i += 1;
    }
    if matches!(
        (file.lang, file.text(src, i)),
        (Lang::Java, "final") | (Lang::CSharp, "sealed" | "static")
    ) {
        i += 1;
    }
    if file.text(src, i) != "class"
        || !identifier(file, src, i + 1)
        || !unique(file, src, i + 1, Kind::Class)
    {
        return None;
    }
    let class_name = file.text(src, i + 1);
    if matches!(class_name, "Object" | "object") {
        return None;
    }
    let end = pair(file, src, i + 2, "{", "}")?;
    if end + 1 != file.tokens.len() {
        return None;
    }
    let mut methods = HashMap::new();
    let mut order = Vec::new();
    i += 3;
    while i < end {
        if methods.len() >= MAX_ITEMS {
            return None;
        }
        let (m, next) = method(file, src, i, end, class_name)?;
        let name = file.text(src, m.name);
        if methods.insert(name, m).is_some() {
            return None;
        }
        order.push(name);
        i = next;
    }
    let mut all_calls = Vec::new();
    let mut accounted = HashMap::<&str, HashSet<usize>>::new();
    for name in order {
        let m = &methods[name];
        accounted.entry(name).or_default().insert(m.name);
        if let Some(found) = calls(file, src, m, &methods) {
            for call in &found {
                accounted
                    .entry(file.text(src, call.name))
                    .or_default()
                    .insert(call.name);
            }
            all_calls.extend(found);
        }
    }
    // Any occurrence not positively recognized by the lexical and parser
    // proofs, including an apparent nested/local declaration, taints the
    // entire same-spelled candidate rather than selecting an overload.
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
        let m = &methods[name];
        if m.params.len() != call.args.len() {
            let t = file.tokens[call.name];
            errors.push((
                (t.start, t.end),
                format!(
                    "Method '{name}' expects {} argument(s), but this call supplies {}.",
                    m.params.len(),
                    call.args.len()
                ),
            ));
            continue;
        }
        let mut exact_args = true;
        for (index, ((spelling, expected), argument)) in m.params.iter().zip(call.args).enumerate()
        {
            if errors.len() >= super::MAX_DIAGNOSTICS {
                break;
            }
            let source_type = argument
                .binding_id
                .and_then(|id| file.symbols.get(id))
                .map(|symbol| symbol.ty.as_ref());
            let numeric =
                source_type.and_then(|source| numeric_widening(file.lang, source, spelling));
            exact_args &= *expected == argument.category && numeric != Some(false);
            if expected.incompatible(argument.category) {
                let t = file.tokens[argument.at];
                errors.push(((t.start,t.end),format!("Method '{name}' argument {} expects '{spelling}', but has an incompatible {} {}.",index+1,argument.category.description(),argument.form)));
            } else if let Some(source) = source_type.filter(|_| numeric == Some(false)) {
                let t = file.tokens[argument.at];
                errors.push(((t.start,t.end),format!("Method '{name}' argument {} expects '{spelling}', but '{source}' has no implicit numeric conversion to it.",index+1)));
            }
        }
        // A static result category is considered only once every argument
        // category matched. No result guesses after arity/type uncertainty,
        // and no constant-literal width or narrowing diagnostics.
        if !exact_args || errors.len() >= super::MAX_DIAGNOSTICS {
            continue;
        }
        if let (Some((at, actual)), Some((want, expected))) = (m.result, call.expected_result) {
            if expected.incompatible(actual)
                || numeric_widening(file.lang, file.text(src, at), file.text(src, want))
                    == Some(false)
            {
                let t = file.tokens[call.name];
                let actual = file.text(src, at);
                let expected = file.text(src, want);
                errors.push(((t.start,t.end),format!("Method '{name}' returns '{actual}', but this expression expects '{expected}'.")));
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
    fn ordinary_static_local_calls() {
        for (lang, src) in [
            (
                Lang::Java,
                "class C { static void take(boolean x) {} static void run(){take(1);take();} }",
            ),
            (
                Lang::CSharp,
                "class C { static void take(bool x) {} static void run(){take(1);take();} }",
            ),
        ] {
            let found = diagnostics(lang, src);
            assert_eq!(found.len(), 2, "{lang:?} {found:?}");
            assert!(found
                .iter()
                .any(|((a, b), m)| &src[*a as usize..*b as usize] == "1"
                    && m.contains("incompatible integer literal")));
            assert!(found
                .iter()
                .any(|((a, b), m)| &src[*a as usize..*b as usize] == "take"
                    && m.contains("expects 1 argument(s)")));
        }
        let src = "class C { static void take(string x) {} static void run(){take(true);} }";
        let found = diagnostics(Lang::CSharp, src);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].1.contains("expects 'string'"));
    }

    #[test]
    fn ordinary_static_calls_accept_exact_initialized_local_and_parameter_values() {
        for (lang, src, value, category) in [
            (
                Lang::Java,
                "class C{static void take(boolean x){} static void run(){int n=42;take(n);}}",
                "n",
                "integer",
            ),
            (
                Lang::Java,
                "class C{static void take(boolean x){} static void run(int n){take(n);}}",
                "n",
                "integer",
            ),
            (
                Lang::Java,
                "class C{static void take(int x){} static void run(){boolean n=true;take(n);}}",
                "n",
                "boolean",
            ),
            (
                Lang::CSharp,
                "class C{static void take(bool x){} static void run(){string s=\"ok\";take(s);}}",
                "s",
                "string",
            ),
            (
                Lang::CSharp,
                "class C{static void take(string x){} static void run(bool b){take(b);}}",
                "b",
                "boolean",
            ),
        ] {
            let found = diagnostics(lang, src);
            assert_eq!(found.len(), 1, "{lang:?} {src}: {found:?}");
            let ((a, b), m) = &found[0];
            assert_eq!(&src[*a as usize..*b as usize], value);
            assert!(m.contains(&format!("incompatible {category} value")), "{m}");
        }
        let src =
            "class C{static void take(boolean x){} static void run(){int n=1;take(n);take(2);}}";
        let found = diagnostics(Lang::Java, src);
        assert_eq!(found.len(), 2, "{found:?}");
        assert!(found[0].1.contains("integer value"));
        assert!(found[1].1.contains("integer literal"));
        let src = "class C{static boolean get(int x){return true;} static void run(){int n=1;int result=get(n);}}";
        let found = diagnostics(Lang::Java, src);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].1.contains("returns 'boolean'"));
    }

    #[test]
    fn static_value_proof_declines_unknown_initialization_and_conversions() {
        for (lang, src) in [
            (Lang::Java,"class C{static void take(float x){} static void run(){int n=42;take(n);}}"),
            (Lang::Java,"class C{static void take(int x){} static void run(){char n='a';take(n);}}"),
            (Lang::Java,"class C{static void take(int x){} static void run(){byte n=1;take(n);}}"),
            (Lang::Java,"class C{static void take(boolean x){} static void run(){byte n=128;take(n);}}"),
            (Lang::Java,"class C{static void take(boolean x){} static void run(){char n='🌱';take(n);}}"),
            (Lang::Java,"class C{static void take(boolean x){} static void run(){int n;take(n);}}"),
            (Lang::Java,"class C{static void take(boolean x){} static void take(int x){} static void run(){int n=1;take(n);}}"),
            (Lang::Java,"class C{static void take(boolean x){} static void run(){var n=true;take(n);}}"),
            (Lang::Java,"class C{static void take(boolean x){} static void run(){int n=1;n=2;take(n);}}"),
            (Lang::Java,"class C{static void take(boolean x){} static int get(){return 1;} static void run(){int n=get();take(n);}}"),
            (Lang::Java,"class C{static void take(boolean x){} static void run(){int n=1;{take(n);}}}"),
            (Lang::Java,"class C{static void take(boolean x){} static void run(int n){take(n);} static void other(int n){}}"),
            (Lang::Java,"class C{static void take(String x){} static void run(){String n=\"ok\";take(n);}}"),
            (Lang::CSharp,"class C{static void take(long x){} static void run(){int n=1;take(n);}}"),
            (Lang::CSharp,"class C{static void take(bool x){} static void run(){int n;take(n);}}"),
            (Lang::CSharp,"class C{static void take(bool x){} static void run(){byte n=256;take(n);}}"),
            (Lang::CSharp,"class C{static void take(bool x){} static void run(ref int n){take(n);}}"),
            (Lang::CSharp,"class C{static void take(bool x){} static void run(){var n=1;take(n);}}"),
        ] {
            assert!(diagnostics(lang,src).is_empty(),"{lang:?} {src:?}");
        }
    }

    #[test]
    fn exact_primitive_results_of_direct_calls() {
        for (lang, src, message) in [
            (Lang::Java,"class C { static boolean get(){return true;} static void run(){int value=get();} }","returns 'boolean', but this expression expects 'int'"),
            (Lang::Java,"class C { static int get(){return 1;} static boolean run(){return get();} }","returns 'int', but this expression expects 'boolean'"),
            (Lang::CSharp,"class C { static bool get(){return true;} static void run(){int value=get();} }","returns 'bool', but this expression expects 'int'"),
            (Lang::CSharp,"class C { static string get(){return \"a\";} static bool run(){return get();} }","returns 'string', but this expression expects 'bool'"),
        ] {
            let found=diagnostics(lang,src);
            assert_eq!(found.len(),1,"{lang:?} {src:?}: {found:?}");
            let ((a,b),m)=&found[0];
            assert_eq!(&src[*a as usize..*b as usize],"get");
            assert!(m.contains(message),"{m}");
        }
        for (lang,src) in [
            (Lang::Java,"class C { static int get(){return 1;} static void run(){long value=get();} }"),
            (Lang::Java,"class C { static char get(){return 'a';} static long run(){return get();} }"),
            (Lang::Java,"class C { static int get(){return 1;} static long run(){return (long)get();} }"),
            (Lang::Java,"class C { static int get(){return 1;} static void run(){Object value=get();} }"),
            (Lang::Java,"class C { static int get(){return 1;} static void run(){var value=get();} }"),
            (Lang::Java,"class C { static boolean get(long x){return true;} static void run(){int value=get('a');} }"),
            (Lang::CSharp,"class C { static int get(){return 1;} static long run(){return get();} }"),
            (Lang::CSharp,"class C { static string get(){return \"a\";} static string run(){return get();} }"),
            (Lang::CSharp,"class C { static int get(){return 1;} static void run(){var value=get();} }"),
            (Lang::CSharp,"class C { static int get(){return 1;} static void run(){long value=(long)get();} }"),
        ] {
            assert!(diagnostics(lang,src).is_empty(),"{lang:?} {src:?}");
        }
        let src="class C { static boolean get(boolean x){return true;} static void run(){int value=get(1);} }";
        let found = diagnostics(Lang::Java, src);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].1.contains("argument 1"));
    }

    #[test]
    fn proven_declared_numeric_argument_and_call_result_conversions() {
        for (lang, source, span, message) in [
            (
                Lang::Java,
                "class C{static void take(byte x){} static void run(){int n=1;take(n);}}",
                "n",
                "no implicit numeric conversion",
            ),
            (
                Lang::Java,
                "class C{static void take(char x){} static void run(short n){take(n);}}",
                "n",
                "no implicit numeric conversion",
            ),
            (
                Lang::Java,
                "class C{static void take(float x){} static void run(double n){take(n);}}",
                "n",
                "no implicit numeric conversion",
            ),
            (
                Lang::CSharp,
                "class C{static void take(byte x){} static void run(int n){take(n);}}",
                "n",
                "no implicit numeric conversion",
            ),
            (
                Lang::CSharp,
                "class C{static void take(int x){} static void run(uint n){take(n);}}",
                "n",
                "no implicit numeric conversion",
            ),
            (
                Lang::CSharp,
                "class C{static void take(decimal x){} static void run(double n){take(n);}}",
                "n",
                "no implicit numeric conversion",
            ),
            (
                Lang::Java,
                "class C{static int get(){return 1;} static byte run(){return get();}}",
                "get",
                "returns 'int', but this expression expects 'byte'",
            ),
            (
                Lang::CSharp,
                "class C{static int get(){return 1;} static byte run(){return get();}}",
                "get",
                "returns 'int', but this expression expects 'byte'",
            ),
        ] {
            let found = diagnostics(lang, source);
            assert_eq!(found.len(), 1, "{source}: {found:?}");
            let ((a, b), m) = &found[0];
            assert_eq!(&source[*a as usize..*b as usize], span);
            assert!(m.contains(message), "{m}");
        }
        for (lang, source) in [
            (
                Lang::Java,
                "class C{static void take(short x){} static void run(byte n){take(n);}}",
            ),
            (
                Lang::Java,
                "class C{static void take(int x){} static void run(char n){take(n);}}",
            ),
            (
                Lang::CSharp,
                "class C{static void take(ushort x){} static void run(char n){take(n);}}",
            ),
            (
                Lang::CSharp,
                "class C{static void take(ulong x){} static void run(uint n){take(n);}}",
            ),
            (
                Lang::CSharp,
                "class C{static void take(decimal x){} static void run(ulong n){take(n);}}",
            ),
            (
                Lang::CSharp,
                "class C{static void take(byte x){} static void run(){take(1);}}",
            ),
            (
                Lang::CSharp,
                "class C{static byte get(){return 1;} static int run(){return get();}}",
            ),
            (
                Lang::Java,
                "class C{static void take(byte x){} static void run(){take((byte)1);}}",
            ),
        ] {
            assert!(diagnostics(lang, source).is_empty(), "{source}");
        }
    }

    #[test]
    fn valid_or_ambiguous_calls_are_not_guessed() {
        for (lang,src) in [
            (Lang::Java,"class C{static void take(long x){} static void run(){take(1);take('a');}}"),
            (Lang::Java,"class C{static void take(boolean x){} static void run(){take(true);}}"),
            (Lang::Java,"class C{static void take(boolean x){} static void take(int x){} static void run(){take(1);}}"),
            (Lang::Java,"class C extends B{static void take(boolean x){} static void run(){take(1);}}"),
            (Lang::Java,"class C{static void take(boolean x){} static void run(){C.take(1);}}"),
            (Lang::Java,"class C{static void take(boolean... x){} static void run(){take();}}"),
            (Lang::Java,"class C{static void take(String x){} static void run(){take(1);}}"),
            (Lang::Java,"class C{static void take(boolean x){} static void run(){take(1+2);}}"),
            (Lang::Java,"class C{static void equals(boolean x){} static void run(){equals(1);}}"),
            (Lang::Java,"class C{static void take(boolean x){} static void run(){t\\u0061ke(1);}}"),
            (Lang::CSharp,"class C{static void take(long x){} static void run(){take(1);take('a');}}"),
            (Lang::CSharp,"class C{static void take(string x){} static void run(){take(\"ok\");}}"),
            (Lang::CSharp,"partial class C{static void take(bool x){} static void run(){take(1);}}"),
            (Lang::CSharp,"class C{static void take(bool x=true){} static void run(){take();}}"),
            (Lang::CSharp,"class C{static void take(params bool[] x){} static void run(){take();}}"),
            (Lang::CSharp,"class C{static void take(bool x){} static void run(){take(x:true);}}"),
            (Lang::CSharp,"class C{static void Equals(bool x){} static void run(){Equals(1,2);}}"),
            (Lang::CSharp,"class C{static void take(bool x){} static void run(){@take(1);}}"),
            (Lang::CSharp,"class C{static void take(bool x){} static void run(){take((bool)true);}}"),
        ] {
            assert!(diagnostics(lang,src).is_empty(),"{lang:?} {src:?}");
        }
    }
}
