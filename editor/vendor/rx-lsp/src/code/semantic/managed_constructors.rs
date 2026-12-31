//! Exact ordinary local constructor calls in Java and C#.
//! One complete nonpartial nongeneric class with one explicit instance
//! constructor. No implicit/overloaded/variadic/default constructor,
//! inheritance, target-typed new, object initializers or external lookup.
use crate::{
    code::{
        keywords,
        model::{File, Kind, Span, Tk},
    },
    scan::Lang,
};
use std::collections::HashSet;

const MAX_ITEMS: usize = 128;

#[derive(Clone, Copy, PartialEq, Eq)]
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
        // Java String is not a primitive keyword: another same-package
        // declaration may shadow it even without imports.
        (Lang::CSharp, "string") => String,
        _ => return None,
    })
}

fn literal(file: &File, src: &str, i: usize) -> Option<Category> {
    let text = file.text(src, i);
    match file.tokens.get(i)?.kind {
        Tk::Ident if matches!(text, "true" | "false") => Some(Category::Boolean),
        Tk::Number => {
            let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
            let ordinary = |s: &str| digits(s) && (s.len() == 1 || !s.starts_with('0'));
            if ordinary(text) {
                // Avoid dialect-specific octal, large integer kinds, and
                // invalid overflow literals in the constructor proof.
                (text.parse::<u32>().ok()? <= i32::MAX as u32).then_some(Category::Integer)
            } else if text
                .split_once('.')
                .is_some_and(|(a, b)| ordinary(a) && digits(b))
            {
                let n = text.parse::<f64>().ok()?;
                (n.is_finite() && (n != 0.0 || text.bytes().all(|b| matches!(b, b'0' | b'.'))))
                    .then_some(Category::Float)
            } else {
                None
            }
        }
        Tk::Str => {
            let quote = text.chars().next().filter(|c| matches!(c, '\'' | '"'))?;
            let body = text.strip_prefix(quote)?.strip_suffix(quote)?;
            if body
                .chars()
                .any(|c| c.is_control() || c == '\\' || c == quote)
            {
                return None;
            }
            if quote == '\'' {
                let mut chars = body.chars();
                let c = chars.next()?;
                (chars.next().is_none() && c.len_utf16() == 1).then_some(Category::Character)
            } else {
                Some(Category::String)
            }
        }
        _ => None,
    }
}

/// The existing constructor literal recognizer proves ordinary decimal
/// nonnegative Int32, finite nonnegative unsuffixed fraction (double),
/// and one unescaped BMP character. Restrict the new numeric check to
/// short spellings and reuse the typed primitive widening table. Java
/// invocation conversion does not include assignment constant narrowing.
/// C# constant-expression conversions differ and are left unchanged.
fn java_numeric_source(file: &File, src: &str, i: usize, actual: Category) -> Option<&'static str> {
    if file.lang != Lang::Java || file.text(src, i).len() > 16 {
        return None;
    }
    Some(match actual {
        Category::Integer => "int",
        Category::Float => "double",
        Category::Character => "char",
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

fn unique(file: &File, src: &str, i: usize, kind: Kind) -> bool {
    let Some(id) = file.declaration(i) else {
        return false;
    };
    file.symbols[id].kind == kind && file.named(file.text(src, i)).all(|other| other == id)
}

struct Member<'a> {
    name: usize,
    open: usize,
    close: usize,
    params: Vec<(&'a str, Category)>,
    constructor: bool,
}

fn member<'a>(
    file: &File,
    src: &'a str,
    start: usize,
    class_end: usize,
    class_name: &str,
) -> Option<(Member<'a>, usize)> {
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
    let constructor = file.text(src, i) == class_name;
    let name = if constructor {
        if static_modifier {
            return None;
        }
        i
    } else {
        if file.text(src, i) != "void" && primitive(file.lang, file.text(src, i)).is_none() {
            return None;
        }
        i + 1
    };
    if !identifier(file, src, name) {
        return None;
    }
    let id = file.declaration(name)?;
    let symbol = &file.symbols[id];
    if symbol.container.as_ref() != class_name
        || if constructor {
            symbol.kind != Kind::Constructor
        } else {
            !unique(file, src, name, Kind::Method)
        }
    {
        return None;
    }
    let end = pair(file, src, name + 1, "(", ")")?;
    if symbol.args != Some((file.tokens[name + 1].end, file.tokens[end].start)) {
        return None;
    }
    let mut params = Vec::new();
    let mut names = HashSet::new();
    i = name + 2;
    while i < end {
        let spelling = file.text(src, i);
        let category = primitive(file.lang, spelling)?;
        if i + 1 >= end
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
        i += 2;
        if i < end {
            if file.text(src, i) != "," || i + 1 == end {
                return None;
            }
            i += 1;
        }
    }
    let open = end + 1;
    let close = pair(file, src, open, "{", "}")?;
    if close >= class_end {
        return None;
    }
    Some((
        Member {
            name,
            open,
            close,
            params,
            constructor,
        },
        close + 1,
    ))
}

struct Call {
    name: usize,
    annotation: Option<usize>,
    args: Vec<(usize, Category)>,
}

/// Direct expression statements or exact typed local declaration statements.
/// Neither constructor invocation arguments nor an object's receiver are
/// guessed from a compound/nested expression.
fn calls(file: &File, src: &str, body: &Member<'_>, class_name: &str) -> Option<Vec<Call>> {
    let mut calls = Vec::new();
    let mut i = body.open + 1;
    while i < body.close {
        let (new, annotation) = if file.text(src, i) == "new" {
            (i, None)
        } else if file.text(src, i) == class_name {
            if !identifier(file, src, i + 1)
                || !unique(file, src, i + 1, Kind::Variable)
                || file.text(src, i + 2) != "="
            {
                return None;
            }
            (i + 3, Some(i))
        } else {
            return None;
        };
        let name = new + 1;
        if file.text(src, new) != "new"
            || file.text(src, name) != class_name
            || file.declaration(name).is_some()
        {
            return None;
        }
        let close = pair(file, src, name + 1, "(", ")")?;
        if close + 1 >= body.close || file.text(src, close + 1) != ";" {
            return None;
        }
        let mut args = Vec::new();
        let mut a = name + 2;
        while a < close {
            if args.len() >= MAX_ITEMS {
                return None;
            }
            args.push((a, literal(file, src, a)?));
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
            annotation,
            args,
        });
        i = close + 2;
    }
    Some(calls)
}

fn supported(file: &File, src: &str) -> bool {
    matches!(file.lang, Lang::Java | Lang::CSharp)
        && src.len() <= super::MAX_TEXT_BYTES
        && file.tokens.len() <= super::MAX_TOKENS
        && file.errors.is_empty()
        && !file.rename_incomplete
        && !file.rename_member_incomplete
        && !src.contains("\\u")
        && !src.contains("\\U")
        && (file.lang != Lang::CSharp || !src.contains('#'))
        && !file.tokens.iter().enumerate().any(|(i, t)| {
            if matches!(t.kind, Tk::Str | Tk::Comment) {
                return false;
            }
            let text = file.text(src, i);
            t.kind == Tk::Ident && (!text.is_ascii() || text.contains(['@', '$', '\\']))
                || matches!(
                    text,
                    "@" | "#"
                        | "$"
                        | "package"
                        | "import"
                        | "using"
                        | "namespace"
                        | "partial"
                        | "extends"
                        | "implements"
                        | "interface"
                        | "enum"
                        | "record"
                        | "struct"
                        | "delegate"
                        | "dynamic"
                        | "extern"
                        | "native"
                        | "params"
                        | "ref"
                        | "out"
                        | "in"
                        | "this"
                        | "base"
                        | "super"
                        | "where"
                        | "throws"
                        | "<"
                        | ">"
                        | "::"
                        | "..."
                        | "=>"
                )
        })
}

fn check_inner(file: &File, src: &str, errors: &mut Vec<(Span, String)>) -> Option<()> {
    let mut i = 0;
    if file.text(src, i) == "public" {
        i += 1;
    }
    if matches!(
        (file.lang, file.text(src, i)),
        (Lang::Java, "final") | (Lang::CSharp, "sealed")
    ) {
        i += 1;
    }
    if file.text(src, i) != "class" || !identifier(file, src, i + 1) {
        return None;
    }
    let class_at = i + 1;
    let class_name = file.text(src, class_at);
    if matches!(class_name, "Object" | "object") {
        return None;
    }
    let class_id = file.declaration(class_at)?;
    if file.symbols[class_id].kind != Kind::Class || file.symbols[class_id].scope != 0 {
        return None;
    }
    let end = pair(file, src, i + 2, "{", "}")?;
    if end + 1 != file.tokens.len() {
        return None;
    }
    i += 3;
    let mut constructor = None;
    let mut methods = Vec::new();
    while i < end {
        if methods.len() >= MAX_ITEMS {
            return None;
        }
        let (m, next) = member(file, src, i, end, class_name)?;
        if m.constructor {
            if constructor.is_some() {
                return None;
            }
            constructor = Some(m);
        } else {
            methods.push(m);
        }
        i = next;
    }
    let ctor = constructor?;
    let ctor_id = file.declaration(ctor.name)?;
    // A constructor repeats its type name in the symbol model. Every
    // same-name symbol must be exactly this class or this one constructor.
    if file
        .named(class_name)
        .any(|id| id != class_id && id != ctor_id)
    {
        return None;
    }
    let mut accounted = HashSet::from([class_at, ctor.name]);
    let mut all_calls = Vec::new();
    for m in methods {
        if let Some(found) = calls(file, src, &m, class_name) {
            for call in &found {
                accounted.insert(call.name);
                if let Some(annotation) = call.annotation {
                    accounted.insert(annotation);
                }
            }
            all_calls.extend(found);
        }
    }
    // Unrecognized occurrences include nested/qualified/anonymous
    // construction, aliases, other type uses, or constructor chaining.
    // Rather than selecting a possibly different class, refuse all.
    if file.tokens.iter().enumerate().any(|(i, t)| {
        t.kind == Tk::Ident && file.text(src, i) == class_name && !accounted.contains(&i)
    }) {
        return None;
    }
    for call in all_calls {
        if errors.len() >= super::MAX_DIAGNOSTICS {
            break;
        }
        if ctor.params.len() != call.args.len() {
            let t = file.tokens[call.name];
            errors.push((
                (t.start, t.end),
                format!(
                    "Constructor '{class_name}' expects {} argument(s), but this call supplies {}.",
                    ctor.params.len(),
                    call.args.len()
                ),
            ));
            continue;
        }
        for (index, ((spelling, expected), (at, actual))) in
            ctor.params.iter().zip(call.args).enumerate()
        {
            if errors.len() >= super::MAX_DIAGNOSTICS {
                break;
            }
            if expected.incompatible(actual) {
                let t = file.tokens[at];
                errors.push(((t.start,t.end),format!("Constructor '{class_name}' argument {} expects '{spelling}', but has an incompatible {} literal.",index+1,actual.description())));
            } else if let Some(source) =
                java_numeric_source(file, src, at, actual).filter(|source| {
                    super::managed_calls::numeric_widening(file.lang, source, spelling)
                        == Some(false)
                })
            {
                let t = file.tokens[at];
                errors.push(((t.start,t.end),format!("Constructor '{class_name}' argument {} expects '{spelling}', but the '{source}' literal has no implicit numeric conversion to it.",index+1)));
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
    fn explicit_ordinary_constructor_arity_and_literal_categories() {
        for (lang, src) in [
            (
                Lang::Java,
                "class C{C(boolean x){} static void run(){new C(1);C other=new C();}}",
            ),
            (
                Lang::CSharp,
                "class C{C(bool x){} static void run(){new C(1);C other=new C();}}",
            ),
        ] {
            let found = diagnostics(lang, src);
            assert_eq!(found.len(), 2, "{lang:?}: {found:?}");
            assert!(found
                .iter()
                .any(|((a, b), m)| &src[*a as usize..*b as usize] == "1"
                    && m.contains("incompatible integer literal")));
            assert!(found
                .iter()
                .any(|((a, b), m)| &src[*a as usize..*b as usize] == "C"
                    && m.contains("expects 1 argument(s)")));
        }
        let src = "class C{C(string x){} void run(){new C(true);}}";
        let found = diagnostics(Lang::CSharp, src);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].1.contains("expects 'string'"));
    }
    #[test]
    fn exact_java_constructor_numeric_invocation_conversions() {
        for (ty, value, source) in [
            ("byte", "1", "int"),
            ("short", "1", "int"),
            ("char", "65", "int"),
            ("float", "1.0", "double"),
            ("long", "1.0", "double"),
            ("int", "1.0", "double"),
            ("short", "'A'", "char"),
            ("byte", "'é'", "char"),
        ] {
            let src =
                format!("class C{{C({ty} x){{}} static void run(){{C value=new C({value});}}}}");
            let found = diagnostics(Lang::Java, &src);
            assert_eq!(found.len(), 1, "{src}: {found:?}");
            let ((a, b), message) = &found[0];
            assert_eq!(&src[*a as usize..*b as usize], value);
            assert!(
                message.contains(&format!(
                    "expects '{ty}', but the '{source}' literal has no implicit numeric conversion"
                )),
                "{message}"
            );
        }
        for (ty, value) in [
            ("int", "1"),
            ("long", "1"),
            ("float", "1"),
            ("double", "1"),
            ("double", "1.0"),
            ("char", "'A'"),
            ("int", "'A'"),
            ("long", "'A'"),
            ("float", "'A'"),
            ("double", "'é'"),
            ("byte", "(byte)1"),
            ("float", "1.0f"),
            ("byte", "-1"),
            ("byte", "01"),
            ("byte", "2147483648"),
            ("float", "0.1234567890123456"),
        ] {
            let src =
                format!("class C{{C({ty} x){{}} static void run(){{C value=new C({value});}}}}");
            assert!(diagnostics(Lang::Java, &src).is_empty(), "{src}");
        }
        // Existing C# category policy intentionally remains unchanged.
        for (ty, value) in [
            ("byte", "1"),
            ("short", "1"),
            ("float", "1.0"),
            ("short", "'A'"),
        ] {
            let src =
                format!("class C{{C({ty} x){{}} static void run(){{C value=new C({value});}}}}");
            assert!(diagnostics(Lang::CSharp, &src).is_empty(), "{src}");
        }
        // Wrong arity still emits only its original message, not a cascade.
        let src = "class C{C(byte x){} void run(){new C(1,2);}}";
        let found = diagnostics(Lang::Java, src);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].1.contains("expects 1 argument(s)"));
        // An overload can accept this narrower constructor's argument.
        let src = "class C{C(byte x){} C(int x){} void run(){new C(1);}}";
        assert!(diagnostics(Lang::Java, src).is_empty());
    }

    #[test]
    fn valid_and_uncertain_constructions_are_not_guessed() {
        for (lang,src) in [
            (Lang::Java,"class C{C(long x,boolean y){} void run(){new C(1,true);C other=new C('a',false);}}"),
            (Lang::Java,"class C{C(boolean x){} C(int x){} static void run(){new C(1);C other=new C(true);}}"),
            (Lang::Java,"class C{void run(){new C();C other=new C();}}"),
            (Lang::Java,"class C{C(int... x){} void run(){new C();}}"),
            (Lang::Java,"class C extends B {C(boolean x){} void run(){new C(1);}}"),
            (Lang::Java,"class C{C(boolean x){} void run(){new C(1){};}}"),
            (Lang::Java,"class C{C(String x){} void run(){new C(1);}}"),
            (Lang::Java,"class C{C(boolean x){} void run(){new C(1+2);}}"),
            (Lang::Java,"class C<T>{C(boolean x){} void run(){new C<T>(1);}}"),
            (Lang::CSharp,"class C{C(long x){} void run(){new C(1);C other=new C('a');}}"),
            (Lang::CSharp,"class C{C(bool x=true){} void run(){new C();}}"),
            (Lang::CSharp,"class C{C(params int[] x){} void run(){new C();}}"),
            (Lang::CSharp,"partial class C{C(bool x){} void run(){new C(1);}}"),
            (Lang::CSharp,"class C{static C(){} void run(){new C();}}"),
            (Lang::CSharp,"class C{C(bool x){} void run(){C other=new(1);}}"),
            (Lang::CSharp,"class C{C(bool x){} void run(){new C(1){};}}"),
            (Lang::CSharp,"class C{C(bool x){} void run(){new C(x:true);}}"),
        ]{
            assert!(diagnostics(lang,src).is_empty(),"{lang:?} {src:?}");
        }
    }
}
