//! Direct return-value presence for ordinary Java and C# methods. This
//! lexical proof does not resolve types, calls, overloads or control flow.
//! Constructors, generic/async/ref/iterator methods, local functions and
//! nested statements are not analyzed here.
use crate::{
    code::{
        keywords,
        model::{File, Kind, ScopeKind, Span, Symbol, Tk},
    },
    scan::Lang,
};

const MAX_PARAMS: usize = 16;

fn identifier(file: &File, src: &str, i: usize) -> bool {
    let word = file.text(src, i);
    let mut bytes = word.bytes();
    file.tokens.get(i).is_some_and(|t| t.kind == Tk::Ident)
        && bytes
            .next()
            .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && word != "_"
        && !keywords(file.lang).contains(&word)
}

fn token_at(file: &File, start: u32) -> Option<usize> {
    let i = file.tokens.partition_point(|t| t.start < start);
    (file.tokens.get(i)?.start == start).then_some(i)
}

fn pair(file: &File, src: &str, start: usize, left: &str, right: &str) -> Option<usize> {
    if file.tokens.get(start)?.kind != Tk::Op || file.text(src, start) != left {
        return None;
    }
    let close = *file.mate.get(start)? as usize;
    (close > start
        && file.tokens.get(close)?.kind == Tk::Op
        && file.text(src, close) == right
        && file.mate.get(close) == Some(&(start as u32)))
    .then_some(close)
}

fn gap(file: &File, src: &str, left: usize, right: usize) -> bool {
    let Some(a) = file.tokens.get(left) else {
        return false;
    };
    let Some(b) = file.tokens.get(right) else {
        return false;
    };
    src.get(a.end as usize..b.start as usize)
        .is_some_and(|s| s.bytes().all(|b| matches!(b, b' ' | b'\t' | b'\r' | b'\n')))
}

fn ordinary_primitive(lang: Lang, word: &str) -> bool {
    matches!(
        (lang, word),
        (
            Lang::Java,
            "boolean" | "byte" | "short" | "int" | "long" | "char" | "float" | "double"
        ) | (
            Lang::CSharp,
            "bool"
                | "byte"
                | "sbyte"
                | "short"
                | "ushort"
                | "int"
                | "uint"
                | "long"
                | "ulong"
                | "char"
                | "float"
                | "double"
                | "decimal"
                | "string"
                | "object"
        )
    )
}

fn ordinary_literal(file: &File, src: &str, i: usize) -> bool {
    let Some(token) = file.tokens.get(i) else {
        return false;
    };
    let word = file.text(src, i);
    match token.kind {
        Tk::Ident => matches!(word, "true" | "false" | "null"),
        Tk::Number => {
            let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
            let integer = |s: &str| digits(s) && (s.len() == 1 || !s.starts_with('0'));
            integer(word) && word.parse::<i32>().is_ok()
                || word.len() <= 16
                    && word
                        .split_once('.')
                        .is_some_and(|(a, b)| integer(a) && digits(b))
        }
        Tk::Str => {
            let Some(quote @ ('\'' | '"')) = word.chars().next() else {
                return false;
            };
            let Some(body) = word.strip_prefix(quote).and_then(|s| s.strip_suffix(quote)) else {
                return false;
            };
            !body
                .chars()
                .any(|c| c.is_control() || matches!(c, '\\') || c == quote)
                && (quote == '"' || body.encode_utf16().count() == 1)
        }
        _ => false,
    }
}

// The member's parent must be the exact immediate scope of an explicitly
// named ordinary root class. Namespace wrappers, records, inherited/base
// lists, generic classes and nested/local/anonymous types are declined.
fn class_bounds(file: &File, src: &str, method: &Symbol) -> Option<(usize, usize)> {
    let scope = file.scopes.get(method.scope as usize)?;
    if scope.kind != ScopeKind::Type || scope.parent != 0 || scope.owner != method.container {
        return None;
    }
    let name = token_at(file, scope.span.0)?;
    if name == 0
        || file.text(src, name - 1) != "class"
        || !gap(file, src, name - 1, name)
        || !identifier(file, src, name)
        || file.text(src, name) != scope.owner.as_ref()
        || !gap(file, src, name, name + 1)
    {
        return None;
    }
    let declaration = file.symbols.get(file.declaration(name)?)?;
    let close = pair(file, src, name + 1, "{", "}")?;
    (declaration.kind == Kind::Class
        && declaration.scope == 0
        && declaration.at == (file.tokens[name].start, file.tokens[name].end)
        && declaration.full.1 == file.tokens[close].end
        && scope.span.1 == declaration.full.1)
        .then_some((name + 1, close))
}

/// Exact uncomplicated member parameter list. Repeated names are illegal
/// even if an ordinary reference type is not resolved; this check does
/// not require the primitive conversion proof used for return analysis.
fn duplicate_formals(file: &File, src: &str, symbol: &Symbol) -> Option<Vec<usize>> {
    if !matches!(symbol.kind, Kind::Method | Kind::Constructor)
        || symbol.rename_unsafe
        || symbol.import.is_some()
    {
        return None;
    }
    let (class_open, class_close) = class_bounds(file, src, symbol)?;
    let start = token_at(file, symbol.full.0)?;
    let name = token_at(file, symbol.at.0)?;
    if start <= class_open
        || name < start
        || name >= class_close
        || !identifier(file, src, name)
        || symbol.name.as_ref() != file.text(src, name)
        || symbol.at.1 != file.tokens[name].end
        || file
            .declaration(name)
            .and_then(|id| file.symbols.get(id))
            .is_none_or(|decl| !std::ptr::eq(decl, symbol))
    {
        return None;
    }
    let before_name = if symbol.kind == Kind::Constructor {
        if symbol.name != symbol.container {
            return None;
        }
        name
    } else {
        if symbol.name == symbol.container || name <= start {
            return None;
        }
        let ty = name - 1;
        if !(file.text(src, ty) == "void"
            || ordinary_primitive(file.lang, file.text(src, ty))
            || identifier(file, src, ty))
            || !gap(file, src, ty, name)
        {
            return None;
        }
        ty
    };
    let mut seen_access = false;
    let mut seen_static = false;
    let mut seen_final = false;
    for i in start..before_name {
        if !gap(file, src, i, i + 1) {
            return None;
        }
        match file.text(src, i) {
            "public" | "private" | "protected" if !seen_access => seen_access = true,
            "internal" if file.lang == Lang::CSharp && !seen_access => seen_access = true,
            "static" if symbol.kind == Kind::Method && !seen_static => seen_static = true,
            "final" if file.lang == Lang::Java && symbol.kind == Kind::Method && !seen_final => {
                seen_final = true
            }
            _ => return None,
        }
    }
    if !gap(file, src, name, name + 1) {
        return None;
    }
    let params_end = pair(file, src, name + 1, "(", ")")?;
    let body = params_end + 1;
    let close = pair(file, src, body, "{", "}")?;
    if close >= class_close
        || symbol.full.1 != file.tokens[close].end
        || symbol.head != (symbol.full.0, file.tokens[params_end].end)
        || symbol.args != Some((file.tokens[name + 1].end, file.tokens[params_end].start))
        || !gap(file, src, params_end, body)
    {
        return None;
    }
    let scope = *file.scope_of.get(body)?;
    let lexical = file.scopes.get(scope as usize)?;
    if lexical.kind != ScopeKind::Function
        || lexical.span != symbol.full
        || lexical.parent != symbol.scope
        || file.scope_of.get(name) != Some(&scope)
        || file.scope_of.get(close) != Some(&scope)
    {
        return None;
    }
    let mut names = [""; MAX_PARAMS];
    let mut count = 0;
    let mut duplicates = Vec::new();
    let mut p = name + 2;
    while p < params_end {
        if count >= MAX_PARAMS || !gap(file, src, p - 1, p) {
            return None;
        }
        let formal_start = p;
        if matches!(
            (file.lang, file.text(src, p)),
            (Lang::Java, "final") | (Lang::CSharp, "in" | "out" | "ref" | "params")
        ) {
            p += 1;
        }
        let type_text = file.text(src, p);
        if !(ordinary_primitive(file.lang, type_text) || identifier(file, src, p)) {
            return None;
        }
        p += 1;
        // One exact array dimension only; nullable, generic, qualified,
        // default-value and attribute syntax do not receive this proof.
        let array = file.text(src, p) == "[";
        if array {
            let z = pair(file, src, p, "[", "]")?;
            if z != p + 1 {
                return None;
            }
            p = z + 1;
        }
        if p >= params_end || !identifier(file, src, p) {
            return None;
        }
        let name_at = p;
        let parameter = file.symbols.get(file.declaration(name_at)?)?;
        let word = file.text(src, name_at);
        if parameter.kind != Kind::Parameter
            || parameter.scope != scope
            || parameter.at != (file.tokens[name_at].start, file.tokens[name_at].end)
            || parameter.full != (file.tokens[formal_start].start, file.tokens[name_at].end)
            || parameter.name.as_ref() != word
            || parameter.import.is_some()
            || (!array && parameter.ty.as_ref() != type_text)
            || (array && !parameter.ty.is_empty())
            || !(formal_start..=name_at).all(|i| gap(file, src, i, i + 1))
        {
            return None;
        }
        if names[..count].contains(&word) {
            duplicates.push(name_at);
        }
        names[count] = word;
        count += 1;
        p += 1;
        if p < params_end {
            if file.text(src, p) != "," || p + 1 == params_end {
                return None;
            }
            p += 1;
        }
    }
    Some(duplicates)
}

struct Method {
    body: usize,
    close: usize,
    scope: u32,
    is_void: bool,
    name: usize,
    result: usize,
}

fn method(file: &File, src: &str, symbol: &Symbol) -> Option<Method> {
    if symbol.kind != Kind::Method || symbol.rename_unsafe || symbol.import.is_some() {
        return None;
    }
    let (class_open, class_close) = class_bounds(file, src, symbol)?;
    let start = token_at(file, symbol.full.0)?;
    let name = token_at(file, symbol.at.0)?;
    if start <= class_open
        || name <= start
        || name >= class_close
        || !identifier(file, src, name)
        || symbol.name.as_ref() != file.text(src, name)
        || symbol.name == symbol.container
        || symbol.at.1 != file.tokens[name].end
        || file
            .declaration(name)
            .and_then(|id| file.symbols.get(id))
            .is_none_or(|decl| !std::ptr::eq(decl, symbol))
    {
        return None;
    }

    let result = name - 1;
    let mut access = false;
    let mut static_modifier = false;
    let mut final_modifier = false;
    for i in start..result {
        if !gap(file, src, i, i + 1) {
            return None;
        }
        match file.text(src, i) {
            "public" | "private" | "protected" if !access => access = true,
            "internal" if file.lang == Lang::CSharp && !access => access = true,
            "static" if !static_modifier => static_modifier = true,
            "final" if file.lang == Lang::Java && !final_modifier => final_modifier = true,
            _ => return None,
        }
    }
    let result_text = file.text(src, result);
    let is_void = result_text == "void";
    if (!is_void && !ordinary_primitive(file.lang, result_text))
        || symbol.ty.as_ref() != result_text
        || !gap(file, src, result, name)
        || !gap(file, src, name, name + 1)
    {
        return None;
    }
    let params_end = pair(file, src, name + 1, "(", ")")?;
    if symbol.args != Some((file.tokens[name + 1].end, file.tokens[params_end].start)) {
        return None;
    }
    let body = params_end + 1;
    let close = pair(file, src, body, "{", "}")?;
    if close >= class_close
        || symbol.full.1 != file.tokens[close].end
        || symbol.head != (symbol.full.0, file.tokens[params_end].end)
        || !gap(file, src, params_end, body)
    {
        return None;
    }
    let scope = *file.scope_of.get(body)?;
    let lexical = file.scopes.get(scope as usize)?;
    if lexical.kind != ScopeKind::Function
        || lexical.span != symbol.full
        || lexical.parent != symbol.scope
        || file.scope_of.get(name) != Some(&scope)
        || file.scope_of.get(close) != Some(&scope)
    {
        return None;
    }

    // Exact ordinary primitive parameter list or an empty list. This
    // rejects optional/ref/params/varargs/generic/default/attribute forms.
    let mut p = name + 2;
    let mut names = [""; MAX_PARAMS];
    let mut count = 0;
    while p < params_end {
        let spelling = file.text(src, p);
        if count >= MAX_PARAMS
            || !ordinary_primitive(file.lang, spelling)
            || p + 1 >= params_end
            || !identifier(file, src, p + 1)
            || !gap(file, src, p, p + 1)
        {
            return None;
        }
        let parameter = file.symbols.get(file.declaration(p + 1)?)?;
        let word = file.text(src, p + 1);
        if names[..count].contains(&word)
            || parameter.kind != Kind::Parameter
            || parameter.scope != scope
            || parameter.at != (file.tokens[p + 1].start, file.tokens[p + 1].end)
            || parameter.ty.as_ref() != spelling
            || parameter.name.as_ref() != word
        {
            return None;
        }
        names[count] = word;
        count += 1;
        p += 2;
        if p < params_end {
            if file.text(src, p) != "," || p + 1 == params_end {
                return None;
            }
            p += 1;
        }
    }
    // Even an ordinary primitive method may contain malformed iterator,
    // lambda or interpolation syntax. Do not attribute nested return tokens
    // to the method if such constructs occur anywhere in this candidate.
    let raw = src.get(symbol.full.0 as usize..symbol.full.1 as usize)?;
    if raw.contains(['@', '$'])
        || raw.contains("\"\"\"")
        || file.tokens[body + 1..close]
            .iter()
            .enumerate()
            .any(|(n, t)| {
                t.kind != Tk::Str
                    && matches!(
                        file.text(src, body + 1 + n),
                        "yield" | "async" | "delegate" | "->" | "=>"
                    )
            })
    {
        return None;
    }
    Some(Method {
        body,
        close,
        scope,
        is_void,
        name,
        result,
    })
}

fn direct_returns(file: &File, src: &str, m: Method, errors: &mut Vec<(Span, String)>) {
    let mut i = m.body + 1;
    while i < m.close && errors.len() < super::MAX_DIAGNOSTICS {
        let token = file.tokens[i];
        let word = file.text(src, i);
        // Never descend into a nested delimiter group, even if the parser
        // recovered its scope imprecisely. Keep only exact direct returns.
        if token.kind == Tk::Op {
            let right = match word {
                "(" => ")",
                "[" => "]",
                "{" => "}",
                _ => "",
            };
            if !right.is_empty() {
                let Some(end) = pair(file, src, i, word, right).filter(|&end| end < m.close) else {
                    return;
                };
                i = end + 1;
                continue;
            }
        }
        if token.kind == Tk::Ident
            && word == "return"
            && file.scope_of.get(i) == Some(&m.scope)
            && (i == m.body + 1 || file.text(src, i - 1) == ";")
            && gap(file, src, i, i + 1)
        {
            let name = file.text(src, m.name);
            if !m.is_void && i + 1 < m.close && file.text(src, i + 1) == ";" {
                errors.push((
                    (token.start, token.end),
                    format!(
                        "Method '{name}' returns '{}', but this return has no value.",
                        file.text(src, m.result)
                    ),
                ));
            } else if m.is_void
                && i + 2 < m.close
                && ordinary_literal(file, src, i + 1)
                && file.text(src, i + 2) == ";"
                && gap(file, src, i + 1, i + 2)
            {
                let literal = file.tokens[i + 1];
                errors.push((
                    (literal.start, literal.end),
                    format!("Void method '{name}' cannot return a value."),
                ));
            }
        }
        i += 1;
    }
}

pub(super) fn check(file: &File, src: &str, errors: &mut Vec<(Span, String)>) {
    if !matches!(file.lang, Lang::Java | Lang::CSharp)
        || src.len() > super::MAX_TEXT_BYTES
        || file.tokens.len() > super::MAX_TOKENS
        || !file.errors.is_empty()
        || file.rename_incomplete
        || file.rename_member_incomplete
        || !src.contains('(')
        // Java Unicode preprocessing precedes even comment recognition.
        // C# identifier escapes/directives likewise lack exact proof here.
        || src.contains("\\u")
        || src.contains("\\U")
        || file.lang == Lang::CSharp && src.contains('#')
    {
        return;
    }
    let has_return = src.contains("return");
    for symbol in &file.symbols {
        if errors.len() >= super::MAX_DIAGNOSTICS {
            break;
        }
        if let Some(duplicate) = duplicate_formals(file, src, symbol) {
            for at in duplicate {
                if errors.len() >= super::MAX_DIAGNOSTICS {
                    return;
                }
                let token = file.tokens[at];
                let name = file.text(src, at);
                errors.push((
                    (token.start, token.end),
                    format!("Duplicate formal parameter '{name}'."),
                ));
            }
        }
        if has_return {
            if let Some(m) = method(file, src, symbol) {
                direct_returns(file, src, m, errors);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(lang: Lang, text: &str) -> Vec<(&str, String)> {
        let file = crate::code::analyze(lang, text).unwrap();
        let mut result = Vec::new();
        check(&file, text, &mut result);
        result
            .into_iter()
            .map(|((a, b), msg)| (&text[a as usize..b as usize], msg))
            .collect()
    }

    #[test]
    fn ordinary_direct_return_arity() {
        for lang in [Lang::Java, Lang::CSharp] {
            for (source, range, message) in [
                ("class C{static int f(){return;}}", "return", "has no value"),
                ("class C{int f(int x){return;}}", "return", "has no value"),
                (
                    "class C{private double f(){int x=1;return;}}",
                    "return",
                    "has no value",
                ),
                (
                    "class C{static void f(){return 1;}}",
                    "1",
                    "cannot return a value",
                ),
                (
                    "class C{void f(){return true;}}",
                    "true",
                    "cannot return a value",
                ),
                (
                    "class C{void f(){return null;}}",
                    "null",
                    "cannot return a value",
                ),
                (
                    "class C{void f(){int x=1;return 'x';}}",
                    "'x'",
                    "cannot return a value",
                ),
                (
                    "class C{public void f(){return \"界\";}}",
                    "\"界\"",
                    "cannot return a value",
                ),
                (
                    "class C{void f(){return 1.5;}}",
                    "1.5",
                    "cannot return a value",
                ),
            ] {
                let errors = found(lang, source);
                assert_eq!(errors.len(), 1, "{lang:?} {source}: {errors:?}");
                assert_eq!(errors[0].0, range, "{source}");
                assert!(errors[0].1.contains(message), "{errors:?}");
            }
        }
        let src = "class C{boolean f(boolean b){return;}}";
        assert_eq!(found(Lang::Java, src).len(), 1);
        let src = "class C{private string F(bool b){return;} public object G(){return;}}";
        assert_eq!(found(Lang::CSharp, src).len(), 2);
    }

    #[test]
    fn no_guess_for_other_return_contexts() {
        for lang in [Lang::Java, Lang::CSharp] {
            for source in [
                "class C{void f(){return;}}",
                "class C{int f(){return 1;}}",
                "class C{void f(){}}",
                "class C{int f(){}}",
                "class C{C(){return;}}",
                "class C{void f(){if(x){return 1;}}}",
                "class C{int f(){if(x){return;}return 1;}}",
                "class C{void f(){if(x)return 1;}}",
                "class C{void f(){return x;}}",
                "class C{void f(){return g();}}",
                "class C{void f(){return 1+2;}}",
                "class C{void f(){return /*comment*/ 1;}}",
                "class C{int[] f(){return;}}",
                "class C<T>{int f(){return;}}",
                "class C{class D{int f(){return;}}}",
                "class C{void f(){/*return 1;*/}}",
                "class C{void f(){String s=\"return 1;\";}}",
                "class C{void f(){return \"abc;}}",
            ] {
                assert!(found(lang, source).is_empty(), "{lang:?} {source}");
            }
        }
        for source in [
            "class C{async void F(){return 1;}}",
            "class C{int F(){yield return 1;return;}}",
            "class C{void F(){int G(){return 1;}return;}}",
            "class C{int F(){System.Action a=()=>{return;};return 1;}}",
            "class C{void F(){System.Func<int> a=()=>{return 1;};}}",
            "class C{void F(){var a=$\"{1}\";return 1;}}",
            "class C{ref int F(){return;}}",
            "class C{void F(){\n#if FLAG\nreturn 1;\n#endif\n}}",
        ] {
            assert!(found(Lang::CSharp, source).is_empty(), "{source}");
        }
        for source in [
            "class C{void f(){Runnable r=()->{return;};}}",
            "class C{void f(){var s=\"return 1;\";}}",
            r"class C{void f(){// \u000areturn 1;\n}}",
            "class C extends Base{int f(){return;}}",
        ] {
            assert!(found(Lang::Java, source).is_empty(), "{source}");
        }
    }

    #[test]
    fn managed_duplicate_formals_in_plain_members() {
        for lang in [Lang::Java, Lang::CSharp] {
            for (source, count) in [
                ("class C{void f(int x,int x){}}", 1),
                ("class C{static void f(int x, String x, char x){}}", 2),
                ("class C{C(int x,int[] x){}}", 1),
                ("class C{int f(int x,String[] x){ return 0; }}", 1),
                ("class C{void f(int x,int y){} void g(int x){}}", 0),
                ("class C{int x; C(int x){}}", 0),
                ("class C{void f(int x){ } void f(String x){}}", 0),
                ("class C{void f(int x,int y){int z=x+y;}}", 0),
                ("class C{void f(int[] x,String[] y){}}", 0),
                ("class C{void f(int x,String x,String y){}}", 1),
                ("class C<T>{void f(T x,T x){}}", 0),
                ("class C{void f(java.lang.String x,int x){}}", 0),
                ("class C{void f(int x,int /*comment*/ x){}}", 0),
            ] {
                let findings = found(lang, source);
                assert_eq!(findings.len(), count, "{lang:?} {source}: {findings:?}");
                assert!(findings
                    .iter()
                    .all(|(span, msg)| *span == "x" && msg.contains("Duplicate formal parameter")));
            }
        }
        for (lang, src) in [
            (Lang::Java, "class C{void f(final int x, final int x){}}"),
            (Lang::CSharp, "class C{void f(ref int x, out int x){}}"),
        ] {
            let findings = found(lang, src);
            assert_eq!(findings.len(), 1, "{src}: {findings:?}");
            assert!(findings[0].1.contains("Duplicate formal parameter"));
        }
        assert!(found(Lang::CSharp, "class C{void f(int @x,int x){}}").is_empty());
        assert!(found(Lang::CSharp, "class C{void f(int x,int x=0){}}").is_empty());
    }

    #[test]
    fn diagnostics_cap_preserved() {
        let source = format!(
            "class C{{{}}}",
            (0..30)
                .map(|i| format!("void f{i}(){{return 1;}}"))
                .collect::<String>()
        );
        assert_eq!(
            found(Lang::Java, &source).len(),
            super::super::MAX_DIAGNOSTICS
        );
    }
}
