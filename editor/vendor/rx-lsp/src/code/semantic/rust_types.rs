//! Bounded Rust tuple/array type checks for explicit structural annotations.
//! Unknown paths, aliases, macros, generic const expressions, arbitrary
//! operands and coercion-sensitive references are deliberately not inferred.
use crate::{
    code::model::{File, Kind, Span, Tk},
    scan::Lang,
};

const MAX_TOKENS: usize = 128;
const MAX_DEPTH: usize = 16;
const MAX_LENGTH: usize = 1_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Primitive {
    Boolean,
    Integer,
    Float,
    Character,
    String,
}

impl Primitive {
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
        matches!(self, Self::Integer | Self::Float)
    }
}

#[derive(Debug)]
enum Shape {
    Primitive(Primitive),
    Tuple(Vec<Node>),
    Fixed(Box<Node>, usize),
    Array(Vec<Node>),
    Repeat(Box<Node>, usize),
}

#[derive(Debug)]
struct Node {
    shape: Shape,
    at: Span,
    from_call: bool,
    from_binding: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Type,
    Value,
}

struct Parser<'a> {
    file: &'a File,
    src: &'a str,
    limit: usize,
}

impl<'a> Parser<'a> {
    fn new(file: &'a File, src: &'a str, start: usize) -> Self {
        Self {
            file,
            src,
            limit: start.saturating_add(MAX_TOKENS).min(file.tokens.len()),
        }
    }

    fn text(&self, i: usize) -> &str {
        if i >= self.limit {
            ""
        } else {
            self.file.text(self.src, i)
        }
    }

    fn node(&self, shape: Shape, start: usize, end: usize) -> Option<(Node, usize)> {
        if end <= start || end > self.limit {
            return None;
        }
        Some((
            Node {
                shape,
                at: (self.file.tokens[start].start, self.file.tokens[end - 1].end),
                from_call: false,
                from_binding: false,
            },
            end,
        ))
    }

    fn length(&self, i: usize) -> Option<usize> {
        if self.file.tokens.get(i)?.kind != Tk::Number {
            return None;
        }
        let s = self.text(i);
        if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        s.parse::<usize>().ok().filter(|&n| n <= MAX_LENGTH)
    }

    fn primitive_type(&self, i: usize) -> Option<(Primitive, usize)> {
        use Primitive::*;
        let name = self.text(i);
        if name == "&" && self.text(i + 1) == "str" && self.file.named("str").next().is_none() {
            return Some((String, i + 2));
        }
        if self.file.named(name).next().is_some() {
            return None;
        }
        let kind = match name {
            "bool" => Boolean,
            "char" => Character,
            "i8" | "i16" | "i32" | "i64" | "i128" | "isize" | "u8" | "u16" | "u32" | "u64"
            | "u128" | "usize" => Integer,
            "f32" | "f64" => Float,
            _ => return None,
        };
        Some((kind, i + 1))
    }

    fn primitive_value(&self, i: usize) -> Option<(Primitive, usize)> {
        let value = i + usize::from(self.text(i) == "-");
        let t = self.file.tokens.get(value)?;
        if value >= self.limit
            || !(matches!(t.kind, Tk::Number | Tk::Str)
                || t.kind == Tk::Ident && matches!(self.text(value), "true" | "false"))
        {
            return None;
        }
        // Share the existing literal recognition and numeric suffix grammar.
        // Reject any compound operator, identifier, call or other expression.
        let (category, next, compound) =
            super::typed::rust_argument_expression(self.file, self.src, i)?;
        if compound || next != value + 1 {
            return None;
        }
        use Primitive::*;
        let kind = match category {
            "boolean" => Boolean,
            "integer" => Integer,
            "floating-point" => Float,
            "character" => Character,
            "string" => String,
            _ => return None,
        };
        Some((kind, next))
    }

    /// A simple generic return has a proven flat tuple or array structure.
    /// Every synthesized child retains the call span rather than guessing
    /// the source location of a returned element.
    fn generic_value(&self, start: usize) -> Option<(Node, usize)> {
        use super::typed::GenericShape;
        let (shape, end) = super::typed::rust_generic_shape(self.file, self.src, start)?;
        if end <= start || end > self.limit {
            return None;
        }
        let at = (self.file.tokens[start].start, self.file.tokens[end - 1].end);
        let element = |kind: &str| -> Option<Node> {
            let primitive = match kind {
                "boolean" => Primitive::Boolean,
                "integer" => Primitive::Integer,
                "floating-point" => Primitive::Float,
                "character" => Primitive::Character,
                _ => return None,
            };
            Some(Node {
                shape: Shape::Primitive(primitive),
                at,
                from_call: true,
                from_binding: false,
            })
        };
        let structure = match shape {
            GenericShape::Tuple(items) => {
                Shape::Tuple(items.into_iter().map(element).collect::<Option<Vec<_>>>()?)
            }
            GenericShape::Array { element: kind, len } => {
                Shape::Repeat(Box::new(element(kind)?), len)
            }
        };
        Some((
            Node {
                shape: structure,
                at,
                from_call: true,
                from_binding: false,
            },
            end,
        ))
    }

    fn parse(&self, start: usize, mode: Mode, depth: usize) -> Option<(Node, usize)> {
        if start >= self.limit || depth >= MAX_DEPTH {
            return None;
        }
        match self.text(start) {
            "(" => {
                let mut next = start + 1;
                let mut items = Vec::new();
                let mut comma = false;
                while self.text(next) != ")" {
                    let (item, end) = self.parse(next, mode, depth + 1)?;
                    items.push(item);
                    next = end;
                    if self.text(next) == "," {
                        comma = true;
                        next += 1;
                    } else if self.text(next) != ")" {
                        return None;
                    }
                }
                if items.len() == 1 && !comma {
                    let item = items.pop()?;
                    let (mut node, end) = self.node(item.shape, start, next + 1)?;
                    node.from_call = item.from_call;
                    node.from_binding = item.from_binding;
                    return Some((node, end));
                }
                self.node(Shape::Tuple(items), start, next + 1)
            }
            "[" => {
                let mut next = start + 1;
                if mode == Mode::Value && self.text(next) == "]" {
                    return self.node(Shape::Array(Vec::new()), start, next + 1);
                }
                let (first, end) = self.parse(next, mode, depth + 1)?;
                next = end;
                if self.text(next) == ";" {
                    let len = self.length(next + 1)?;
                    if self.text(next + 2) != "]" {
                        return None;
                    }
                    let shape = if mode == Mode::Type {
                        Shape::Fixed(Box::new(first), len)
                    } else {
                        Shape::Repeat(Box::new(first), len)
                    };
                    return self.node(shape, start, next + 3);
                }
                if mode == Mode::Type {
                    return None;
                }
                let mut items = vec![first];
                while self.text(next) == "," {
                    next += 1;
                    if self.text(next) == "]" {
                        break;
                    }
                    let (item, end) = self.parse(next, mode, depth + 1)?;
                    items.push(item);
                    next = end;
                }
                if self.text(next) != "]" {
                    return None;
                }
                self.node(Shape::Array(items), start, next + 1)
            }
            _ => {
                if mode == Mode::Value {
                    if let Some(found) = self.generic_value(start) {
                        return Some(found);
                    }
                    if let Some(category) =
                        super::typed::rust_scalar_binding(self.file, self.src, start)
                    {
                        let kind = match category {
                            "boolean" => Primitive::Boolean,
                            "character" => Primitive::Character,
                            "integer" => Primitive::Integer,
                            "floating-point" => Primitive::Float,
                            _ => return None,
                        };
                        let (mut node, end) =
                            self.node(Shape::Primitive(kind), start, start + 1)?;
                        node.from_binding = true;
                        return Some((node, end));
                    }
                }
                let (kind, next) = if mode == Mode::Type {
                    self.primitive_type(start)?
                } else {
                    self.primitive_value(start)?
                };
                self.node(Shape::Primitive(kind), start, next)
            }
        }
    }
}

fn mismatch(expected: &Node, actual: &Node) -> Option<(Span, String)> {
    use Shape::*;
    let msg = match (&expected.shape, &actual.shape) {
        (Primitive(a), Primitive(b)) if a != b && !(a.numeric() && b.numeric()) => format!(
            "Expected {} element, found {} {}.",
            a.description(),
            b.description(),
            if actual.from_call {
                "return value"
            } else if actual.from_binding {
                "value"
            } else {
                "literal"
            }
        ),
        (Tuple(a), Tuple(b)) => {
            if a.len() == b.len() {
                return a.iter().zip(b).find_map(|(x, y)| mismatch(x, y));
            }
            format!(
                "Expected tuple with {} elements, found tuple with {}.",
                a.len(),
                b.len()
            )
        }
        (Fixed(a, n), Array(b)) => {
            if *n == b.len() {
                return b.iter().find_map(|y| mismatch(a, y));
            }
            format!(
                "Expected array of length {n}, found array of length {}.",
                b.len()
            )
        }
        (Fixed(a, n), Repeat(b, m)) => {
            if n == m {
                return mismatch(a, b);
            }
            format!("Expected array of length {n}, found array of length {m}.")
        }
        // A primitive cannot coerce to a structural aggregate or vice versa.
        (Tuple(_), Primitive(_))
        | (Tuple(_), Array(_) | Repeat(..))
        | (Fixed(..), Primitive(_) | Tuple(_))
        | (Primitive(_), Tuple(_) | Array(_) | Repeat(..)) => {
            "Incompatible tuple or array structure.".to_owned()
        }
        _ => return None,
    };
    Some((actual.at, msg))
}

fn is_let(file: &File, src: &str, name: usize) -> bool {
    let Some(prior) = name.checked_sub(1) else {
        return false;
    };
    let prior = if file.text(src, prior) == "mut" {
        let Some(p) = prior.checked_sub(1) else {
            return false;
        };
        p
    } else {
        prior
    };
    file.text(src, prior) == "let" && file.text(src, name + 1) == ":"
}

fn top_shape(node: &Node) -> bool {
    matches!(node.shape, Shape::Tuple(_) | Shape::Fixed(..))
}

fn explicit_value(file: &File, src: &str, ty: usize, mode: Mode) -> Option<(Span, String)> {
    let parser = Parser::new(file, src, ty);
    let (expected, next) = parser.parse(ty, Mode::Type, 0)?;
    if !top_shape(&expected) {
        return None;
    }
    let sep = if mode == Mode::Type { "=" } else { "{" };
    if file.text(src, next) != sep {
        return None;
    }
    let mut start = next + 1;
    let direct_return = mode == Mode::Value && file.text(src, start) == "return";
    if direct_return {
        start += 1;
    }
    let (actual, mut end) = Parser::new(file, src, start).parse(start, Mode::Value, 0)?;
    // Direct let initializer, single full expression body, or a standalone
    // return statement. No scanning past unknown statements or nested bodies.
    if direct_return && file.text(src, end) == ";" {
        end += 1;
    }
    let terminator = if mode == Mode::Type { ";" } else { "}" };
    if file.text(src, end) != terminator {
        return None;
    }
    mismatch(&expected, &actual)
}

#[cfg(test)]
pub(super) fn check(file: &File, src: &str, errors: &mut Vec<(Span, String)>) {
    check_with_rust_guard(file, src, errors, super::typed::rust_type_guards(file, src));
}

pub(super) fn check_with_rust_guard(
    file: &File,
    src: &str,
    errors: &mut Vec<(Span, String)>,
    rust_guard: bool,
) {
    if file.lang != Lang::Rust
        || !file.errors.is_empty()
        || file.rename_incomplete
        || file.rename_member_incomplete
        || !rust_guard
        || !src.contains(['(', '['])
        || (!src.contains(':') && !src.contains("->"))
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
        let Some(id) = file.declaration(i) else {
            continue;
        };
        let s = &file.symbols[id];
        let result = match s.kind {
            Kind::Variable if is_let(file, src, i) => explicit_value(file, src, i + 2, Mode::Type),
            Kind::Function | Kind::Method if file.text(src, i + 1) == "(" => {
                let end = file.mate[i + 1] as usize;
                if end >= file.tokens.len() || file.text(src, end + 1) != "->" {
                    continue;
                }
                explicit_value(file, src, end + 2, Mode::Value)
            }
            _ => None,
        };
        if let Some(found) = result {
            errors.push(found);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn checks(src: &str) -> Vec<(Span, String)> {
        let file = crate::code::analyze(Lang::Rust, src).unwrap();
        let mut errors = vec![];
        check(&file, src, &mut errors);
        errors
    }
    fn bad(src: &str, span: &str, content: &str) {
        let d = checks(src);
        assert_eq!(d.len(), 1, "{src}: {d:?}");
        let (a, b) = d[0].0;
        assert_eq!(&src[a as usize..b as usize], span);
        assert!(d[0].1.contains(content), "{d:?}");
    }
    #[test]
    fn precise_structural_mismatches() {
        bad("fn f(){let x:(i32,bool)=(1,);}", "(1,)", "tuple with 2");
        bad("fn f(){let x:(i32,bool)=(1,2);}", "2", "boolean element");
        bad("fn f(){let x:[i32;3]=[1,2];}", "[1,2]", "array of length 3");
        bad("fn f(){let x:[bool;3]=[1;3];}", "1", "boolean element");
        bad("fn f(){let x:[i32;3]=[1;2];}", "[1;2]", "array of length 3");
        bad(
            "fn f(){let x:([bool;2],char)=([true,false],1);}",
            "1",
            "character element",
        );
        bad("fn f()->(i32,bool){ (1,2) }", "2", "boolean element");
        bad("fn f()->[i32;2]{ [0;1] }", "[0;1]", "array of length 2");
        bad(
            "fn f()->[i32;2]{ return [0;1]; }",
            "[0;1]",
            "array of length 2",
        );
        bad("fn f(){let x:((),)=((),());}", "((),())", "tuple with 1");
    }
    #[test]
    fn generic_return_structural_categories() {
        bad(
            "fn pair<T>(a:T,b:T)->(T,T){(a,b)} fn f(){let x:(bool,bool)=pair(1,2);}",
            "pair(1,2)",
            "boolean element, found integer return value",
        );
        bad(
            "fn pair<T>(a:T,b:T)->(T,T){(a,b)} fn f(){let x:(i32,)=pair(1,2);}",
            "pair(1,2)",
            "tuple with 1",
        );
        bad(
            "fn wrap<T>(v:T)->[T;1]{[v]} fn f(){let x:[bool;1]=wrap(1);}",
            "wrap(1)",
            "boolean element, found integer return value",
        );
        bad(
            "fn wrap<T>(v:T)->[T;1]{[v]} fn f(){let x:[i32;2]=wrap(1);}",
            "wrap(1)",
            "array of length 2",
        );
        bad(
            "fn wrap<T>(v:T)->(T,){(v,)} fn f()->(bool,){return wrap(1);}",
            "wrap(1)",
            "boolean element, found integer return value",
        );
        bad(
            "fn wrap<T>(v:T)->[T;1]{[v]} fn f(){let x:([bool;1],i32)=(wrap(1),1);}",
            "wrap(1)",
            "boolean element, found integer return value",
        );
        for src in [
            "fn pair<T>(a:T,b:T)->(T,T){(a,b)} fn f(){let x:(u64,u64)=pair(1,2);}",
            "fn pair<T>(a:T,b:T)->(T,T){(a,b)} fn f(){let x:(bool,bool)=pair(true,false);}",
            "fn wrap<T>(v:T)->[T;1]{[v]} fn f(){let x:[char;1]=wrap('x');}",
            "fn wrap<T>(v:T)->[T;1]{[v]} fn f(){let x:[&str;1]=wrap(\"s\");}",
            "fn pair<T>(a:T,b:T)->(T,T){(a,b)} fn f(){let x:(i32,i32)=pair(1,return);}",
            "fn pair<T,U>(a:T,b:U)->(T,U){(a,b)} fn f(){let x:(i32,bool)=pair(1,true);}",
            "fn wrap<T,const N:usize>(v:T)->[T;N]{todo!()} fn f(){let x:[bool;1]=wrap(true);}",
            "fn wrap<T:Copy>(v:T)->[T;2]{[v;2]} fn f(){let x:[bool;2]=wrap(true);}",
            "fn wrap<T>(v:T)->[T;1]{[v]} fn f(){let wrap=|_|[true]; let x:[bool;1]=wrap(1);}",
            "fn wrap<T>(v:T)->[T;1]{[v]} fn f(){let x:[bool;1]=other::wrap(1);}",
            "fn wrap<T>(v:T)->[T;1]{[v]} fn f(){let x:[bool;1]=wrap(unknown());}",
            "fn wrap<T>(v:T)->[T;1]{[v]} fn f(){let x:[bool;1]=wrap(1).map(|_|true);}",
        ] {
            assert!(checks(src).is_empty(), "{src}: {:?}", checks(src));
        }
    }

    #[test]
    fn heterogeneous_generic_return_shapes() {
        bad(
            "fn pair<T,U>(a:T,b:U)->(T,U){(a,b)} fn f(){let x:(bool,bool)=pair(1,true);}",
            "pair(1,true)",
            "boolean element, found integer return value",
        );
        bad(
            "fn pair<T,U>(a:T,b:U)->(T,U){(a,b)} fn f(){let x:(i32,)=pair(1,true);}",
            "pair(1,true)",
            "tuple with 1",
        );
        bad(
            "fn wrap<T,U>(a:T,b:U)->[T;1]{[a]} fn f(){let x:[bool;1]=wrap(1,true);}",
            "wrap(1,true)",
            "boolean element, found integer return value",
        );
        bad("fn triple<T,U>(a:T,b:U,c:U)->(U,T,U){(b,a,c)} fn f(){let x:(bool,bool,bool)=triple(1,true,false);}","triple(1,true,false)","boolean element, found integer return value");
        for src in [
            "fn pair<T,U>(a:T,b:U)->(T,U){(a,b)} fn f(){let x:(u64,bool)=pair(1,true);}",
            "fn pair<T,U>(a:T,b:U)->(T,U){(a,b)} fn f(){let x:(bool,i128)=pair(true,1);}",
            "fn wrap<T,U>(a:T,b:U)->[U;1]{[b]} fn f(){let x:[bool;1]=wrap(1,true);}",
            "fn pair<T,U>(a:T,b:U)->(T,U){(a,b)} fn f(){let x:(&str,i32)=pair(\"a\",1);}",
            "fn pair<T,U>(a:T,b:U)->(T,U){(a,b)} fn f(){let x:(i32,bool)=pair(1,return);}",
        ] {
            assert!(checks(src).is_empty(), "{src}: {:?}", checks(src));
        }
    }

    #[test]
    fn valid_and_unknown_structures() {
        for src in [
            "fn f(){let x:(i32,bool)=(1,true);}",
            "fn f(){let x:([bool;2],char)=([true,false],'a');}",
            "fn f(){let x:[i64;3]=[1;3];}",
            "fn f(){let x:[bool;0]=[];}",
            "fn f(){let x:(&str,i32)=(\"a\",1);}",
            "fn f()->(i32,){ ((1),) }",
            "fn f(){let x:(i32)=(1);}",
            "fn f(){let x:([i32;2],())=([1,2],());}",
            "fn f(){let x:[i32;_]=[1,2];}",
            "type T=i32; fn f(){let x:(T,bool)=(1,2);}",
            "type r#i32=&'static str; fn f(){let x:(i32,bool)=(\"x\",true);}",
            "fn f<T>(){let x:(T,bool)=(value(),true);}",
            "fn f(){let x:[i32;2]=[g(),g()];}",
            "fn f(){let x:[i32;1+1]=[1,2];}",
            "fn f(){let x:[i32;2]=[1,2].map(|i| i);}",
            "fn f(){let x:(&[i32],i32)=(&[1,2],1);}",
            "fn f(){let x:[i32;2]=[m!(),1];}",
            "use m::i32; fn f(){let x:[i32;2]=[1];}",
            "fn f(){let x:[i32;2_000_000]=[0;2_000_000];}",
            "fn f(){let x:[i32;1000001]=[0;1000001];}",
            "fn f()->[i32;2]{ return [0;2]; }",
        ] {
            assert!(checks(src).is_empty(), "{src}: {:?}", checks(src));
        }
    }
}
