//! Definite invalid arithmetic/comparison/logical/bitwise operators between ordinary closed primitive
//! literals in a simple explicitly typed local initializer. This is not
//! overload resolution: no variable types, boxing, dynamic, casts or user
//! conversions are inferred. String concatenation and numeric promotion
//! (including char) are intentionally not rejected.
use crate::{
    code::{
        keywords,
        model::{File, Kind, ScopeKind, Span, Tk, NONE},
    },
    scan::Lang,
};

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

    fn integral(self) -> bool {
        matches!(self, Self::Integer | Self::Character)
    }
}

/// Closed literal categories only, independently confirmed by both javac
/// and Roslyn. Only ordinary closed operands and recognized operators are checked.
fn incompatible_operator(operator: &str, a: Category, b: Category) -> bool {
    use Category::*;
    match operator {
        "+" | "-" | "*" | "/" | "%" => {
            // String + primitive concatenation is valid. Other arithmetic
            // on bool/string is not; numerical promotion remains allowed.
            let has_string = a == String || b == String;
            let has_bool = a == Boolean || b == Boolean;
            (has_string || has_bool) && !(operator == "+" && has_string)
        }
        "==" | "!=" => {
            // Equality of strings is valid even though its value semantics
            // differ between Java and C#. Numeric/char comparisons promote.
            !(a.numeric() && b.numeric() || a == b && matches!(a, Boolean | String))
        }
        "<" | "<=" | ">" | ">=" => !(a.numeric() && b.numeric()),
        "&&" | "||" => !(a == Boolean && b == Boolean),
        "&" | "|" | "^" => {
            // Both Boolean/Boolean and integral/char pairs are supported.
            // No numeric width is inferred; floating operands are invalid.
            !(a == Boolean && b == Boolean || a.integral() && b.integral())
        }
        "<<" | ">>" | ">>>" => !(a.integral() && b.integral()),
        _ => false,
    }
}

fn incompatible_unary(operator: &str, category: Category) -> bool {
    match operator {
        "+" | "-" => !category.numeric(),
        "!" => category != Category::Boolean,
        "~" => !category.integral(),
        _ => false,
    }
}

fn primitive(lang: Lang, text: &str) -> bool {
    matches!(
        (lang, text),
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
        )
    )
}

fn literal(file: &File, src: &str, i: usize) -> Option<Category> {
    let text = file.text(src, i);
    match file.tokens.get(i)?.kind {
        Tk::Ident if matches!(text, "true" | "false") => Some(Category::Boolean),
        Tk::Number => {
            let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
            let ordinary = |s: &str| digits(s) && (s.len() == 1 || !s.starts_with('0'));
            if ordinary(text) {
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
            if body.chars().any(|c| {
                c.is_control() || matches!(c, '\\' | '\u{2028}' | '\u{2029}') || c == quote
            }) {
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

fn local_function(file: &File, start: u32) -> bool {
    let mut scope = start;
    for _ in 0..128 {
        let Some(s) = file.scopes.get(scope as usize) else {
            return false;
        };
        match s.kind {
            ScopeKind::Function => return true,
            ScopeKind::Block => {}
            _ => return false,
        }
        if s.parent == NONE || s.parent == scope {
            return false;
        }
        scope = s.parent;
    }
    false
}

fn local_initializer(file: &File, src: &str, start: usize) -> Option<usize> {
    if start == 0
        || !matches!(file.text(src, start - 1), "{" | ";" | "}")
        || !primitive(file.lang, file.text(src, start))
    {
        return None;
    }
    let name = start + 1;
    let token = file.tokens.get(name)?;
    let word = file.text(src, name);
    let mut bytes = word.bytes();
    if token.kind != Tk::Ident
        || !bytes
            .next()
            .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        || !bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
        || word == "_"
        || keywords(file.lang).contains(&word)
        || token
            .start
            .checked_sub(1)
            .is_some_and(|at| src.as_bytes().get(at as usize) == Some(&b'@'))
        || file.text(src, start + 2) != "="
    {
        return None;
    }
    let symbol = &file.symbols[file.declaration(name)?];
    if symbol.kind != Kind::Variable
        || symbol.at != (token.start, token.end)
        || symbol.name.as_ref() != word
        || symbol.rename_unsafe
        || symbol.import.is_some()
        || file.scope_of.get(name) != Some(&symbol.scope)
        || !local_function(file, symbol.scope)
    {
        return None;
    }
    Some(start + 3)
}

// Managed tokenizers split shift glyphs to preserve nested generic parsing.
// Combine them only if consecutive operator tokens are byte-adjacent.
fn binary_operator<'a>(file: &File, src: &'a str, i: usize) -> Option<(&'a str, usize)> {
    let first = file.tokens.get(i)?;
    if first.kind != Tk::Op {
        return None;
    }
    let word = file.text(src, i);
    if !matches!(word, "<" | ">") {
        return Some((word, i + 1));
    }
    let mut end = i + 1;
    let limit = if word == ">" { 3 } else { 2 };
    while end - i < limit
        && file.tokens.get(end).is_some_and(|t| {
            t.kind == Tk::Op && t.start == file.tokens[end - 1].end && file.text(src, end) == word
        })
    {
        end += 1;
    }
    Some((
        src.get(first.start as usize..file.tokens[end - 1].end as usize)?,
        end,
    ))
}

pub(super) fn check(file: &File, src: &str, errors: &mut Vec<(Span, String)>) {
    if !matches!(file.lang, Lang::Java | Lang::CSharp)
        || src.len() > super::MAX_TEXT_BYTES
        || file.tokens.len() > super::MAX_TOKENS
        || !file.errors.is_empty()
        || file.rename_incomplete
        || file.rename_member_incomplete
        || src.contains("\\u")
        || src.contains("\\U")
        || file.lang == Lang::CSharp && src.contains('#')
        || errors.len() >= super::MAX_DIAGNOSTICS
    {
        return;
    }
    for (i, t) in file.tokens.iter().enumerate() {
        if errors.len() >= super::MAX_DIAGNOSTICS {
            break;
        }
        if t.kind != Tk::Ident {
            continue;
        }
        let Some(left) = local_initializer(file, src, i) else {
            continue;
        };
        // Require a complete closed initializer before diagnosing. Prefix
        // unary operators are checked independently of target conversion.
        let unary = file.text(src, left);
        if file.tokens.get(left).is_some_and(|t| t.kind == Tk::Op)
            && file.text(src, left + 2) == ";"
        {
            if let Some(category) = literal(file, src, left + 1) {
                let start = file.tokens[left].start;
                let end = file.tokens[left + 1].end;
                if incompatible_unary(unary, category)
                    && !errors.iter().any(|((a, b), _)| *a < end && start < *b)
                {
                    errors.push((
                        (start, file.tokens[left].end),
                        format!(
                            "Operator '{unary}' cannot be applied to a {} literal.",
                            category.description()
                        ),
                    ));
                }
            }
            continue;
        }
        let op = left + 1;
        let Some((operator, right)) = binary_operator(file, src, op) else {
            continue;
        };
        if file.text(src, right + 1) != ";" {
            continue;
        }
        let (Some(a), Some(b)) = (literal(file, src, left), literal(file, src, right)) else {
            continue;
        };
        if !incompatible_operator(operator, a, b) {
            continue;
        }
        // Do not duplicate any previous diagnostic on this exact expression.
        let (start, end) = (file.tokens[left].start, file.tokens[right].end);
        if errors.iter().any(|((a, b), _)| *a < end && start < *b) {
            continue;
        }
        errors.push((
            (file.tokens[op].start, file.tokens[right - 1].end),
            format!(
                "Operator '{operator}' cannot be applied to {} and {} literals.",
                a.description(),
                b.description()
            ),
        ));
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
    fn exact_invalid_arithmetic_operators() {
        for (lang,src) in [
            (Lang::Java,"class C{void f(){boolean a=true+1;int b=1*false;int c=true-false;double d=2.0%true;int e=\"a\"/1;int f=1-\"a\";int g=\"a\"*\"b\";int h=\"a\"%false;}}"),
            (Lang::CSharp,"class C{void f(){bool a=true+1;int b=1*false;int c=true-false;double d=2.0%true;int e=\"a\"/1;int f=1-\"a\";int g=\"a\"*\"b\";int h=\"a\"%false;}}"),
        ]{
            let found=diagnostics(lang,src);
            assert_eq!(found.len(),8,"{lang:?}: {found:?}");
            let ((a,b),message)=&found[0];
            assert_eq!(&src[*a as usize..*b as usize],"+");
            assert_eq!(message,"Operator '+' cannot be applied to boolean and integer literals.");
            assert!(found.iter().any(|((a,b),m)|&src[*a as usize..*b as usize]=="/"&&m.contains("string and integer")));
        }
    }
    #[test]
    fn exact_comparison_logical_bitwise_literal_matrix() {
        // This same five-category, eleven-operator matrix was independently
        // compiled with javac and Roslyn: 75 valid and 200 invalid pairs
        // in each language. Exercise every actual parser/diagnostic here.
        let operands = ["true", "1", "2.5", "'a'", "\"x\""];
        let operators = ["==", "!=", "<", "<=", ">", ">=", "&&", "||", "&", "|", "^"];
        for lang in [Lang::Java, Lang::CSharp] {
            let mut invalid = 0;
            for operator in operators {
                for (a, left) in operands.iter().enumerate() {
                    for (b, right) in operands.iter().enumerate() {
                        let numeric = (1..=3).contains(&a) && (1..=3).contains(&b);
                        let valid = match operator {
                            "==" | "!=" => numeric || (a, b) == (0, 0) || (a, b) == (4, 4),
                            "<" | "<=" | ">" | ">=" => numeric,
                            "&&" | "||" => (a, b) == (0, 0),
                            "&" | "|" | "^" => {
                                (a, b) == (0, 0) || [1, 3].contains(&a) && [1, 3].contains(&b)
                            }
                            _ => unreachable!(),
                        };
                        let boolean_result =
                            !matches!(operator, "&" | "|" | "^") || (a, b) == (0, 0);
                        let ty = if boolean_result {
                            if lang == Lang::Java {
                                "boolean"
                            } else {
                                "bool"
                            }
                        } else {
                            "int"
                        };
                        let src =
                            format!("class C{{void f(){{{ty} result={left}{operator}{right};}}}}");
                        let found = diagnostics(lang, &src);
                        if valid {
                            assert!(found.is_empty(), "{lang:?} {src:?}: {found:?}");
                        } else {
                            invalid += 1;
                            assert_eq!(found.len(), 1, "{lang:?} {src:?}: {found:?}");
                            let ((start, end), message) = &found[0];
                            assert_eq!(&src[*start as usize..*end as usize], operator);
                            assert!(message.starts_with(&format!("Operator '{operator}'")));
                        }
                    }
                }
            }
            assert_eq!(invalid, 200);
        }
    }

    #[test]
    fn valid_conversions_and_unknown_forms_are_not_guessed() {
        for (lang,src) in [
            (Lang::Java,"class C{void f(){int a='a'+1;double b=1.0*'a';boolean c=true&&false;boolean d=true&false;int e=1+2;String s=\"a\"+true;}}"),
            (Lang::CSharp,"class C{void f(){int a='a'+1;double b=1.0*'a';bool c=true&&false;bool d=true&false;int e=1+2;string s=\"a\"+true;}}"),
            (Lang::Java,"class C{void f(){int x=\"a\"+true;}}"), // existing typed result check, not an operator error
            (Lang::Java,"class C{void f(){boolean x=true;int y=x+1;}}"),
            (Lang::Java,"class C{void f(){int x=(true)+1;}}"),
            (Lang::Java,"class C{void f(){int x=true+1+2;}}"),
            (Lang::Java,"class C{int x=true+1;}"),
            (Lang::Java,"class C{void f(){var x=true+1;}}"),
            (Lang::Java,"class C{void f(){int x=true+09;}}"),
            (Lang::CSharp,"class C{void f(){dynamic x=true+1;}}"),
            (Lang::CSharp,"class C{void f(){bool x=(bool)true+1;}}"),
            (Lang::CSharp,"class C{void f(){int x=true+call();}}"),
            (Lang::CSharp,"#if X\nclass C{void f(){int x=true+1;}}\n#endif"),
            (Lang::Java,"class C{void f(){int x=1 << 2;}}"),
            (Lang::Java,"class C{void f(){boolean x=null==true;}}"),
            (Lang::Java,"class C{void f(){boolean x=(Object)\"x\"==1;}}"),
            (Lang::Java,"class C{void f(){boolean x=true==call();}}"),
            (Lang::CSharp,"class C{void f(){bool x=true==false||1==2;}}"),
            (Lang::CSharp,"class C{void f(){bool x=true>call();}}"),
        ]{
            assert!(diagnostics(lang,src).is_empty(),"{lang:?} {src:?}");
        }
        let src = "class C{void f(){int x=true+1;}}";
        let file = crate::code::analyze(Lang::Java, src).unwrap();
        let a = src.find("true").unwrap() as u32;
        let mut errors = vec![((a, a + 6), "Existing expression diagnostic".to_owned())];
        check(&file, src, &mut errors);
        assert_eq!(errors.len(), 1);
    }

    #[test]
    fn closed_unary_and_shift_literal_matrix() {
        let operands = ["true", "1", "2.5", "'a'", "\"x\""];
        for lang in [Lang::Java, Lang::CSharp] {
            for operator in ["+", "-", "!", "~"] {
                for (i, operand) in operands.iter().enumerate() {
                    let valid = match operator {
                        "+" | "-" => (1..=3).contains(&i),
                        "!" => i == 0,
                        "~" => [1, 3].contains(&i),
                        _ => unreachable!(),
                    };
                    let ty = if operator == "!" {
                        if lang == Lang::Java {
                            "boolean"
                        } else {
                            "bool"
                        }
                    } else {
                        "double"
                    };
                    let src = format!("class C{{void f(){{{ty} result={operator}{operand};}}}}");
                    let found = diagnostics(lang, &src);
                    assert_eq!(
                        found.len(),
                        usize::from(!valid),
                        "{lang:?} {src}: {found:?}"
                    );
                    if !valid {
                        let ((start, end), _) = &found[0];
                        assert_eq!(&src[*start as usize..*end as usize], operator);
                    }
                }
            }
            for operator in ["<<", ">>", ">>>"] {
                for (a, left) in operands.iter().enumerate() {
                    for (b, right) in operands.iter().enumerate() {
                        let valid = [1, 3].contains(&a) && [1, 3].contains(&b);
                        let src =
                            format!("class C{{void f(){{int result={left} {operator} {right};}}}}");
                        let found = diagnostics(lang, &src);
                        assert_eq!(
                            found.len(),
                            usize::from(!valid),
                            "{lang:?} {src}: {found:?}"
                        );
                        if !valid {
                            let ((start, end), _) = &found[0];
                            assert_eq!(&src[*start as usize..*end as usize], operator);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn split_shift_tokens_and_complex_unary_are_unknown() {
        for lang in [Lang::Java, Lang::CSharp] {
            for src in [
                "class C{void f(){int x=true < < 1;}}",
                "class C{void f(){int x=1 > > true;}}",
                "class C{void f(){int x=1 >/* gap */> true;}}",
                "class C{void f(){int x=1 << true+1;}}",
                "class C{void f(){int x=~(true);}}",
                "class C{void f(){int x=~call();}}",
            ] {
                assert!(diagnostics(lang, src).is_empty(), "{lang:?} {src}");
            }
        }
    }
}
