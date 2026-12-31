//! Missing-member checks in a deliberately closed lexical declaration.
//! C# extension members can originate in another source file, even for
//! static receivers, and are intentionally not checked here. C/C++ compile
//! flags may supply unseen macros; missing-member diagnostics are Java-only.
use crate::{
    code::{
        keywords,
        model::{File, Kind, Span, Tk},
    },
    scan::Lang,
};
use std::collections::HashSet;

const MAX_MEMBERS: usize = 128;

struct Proof<'a> {
    file: &'a File,
    src: &'a str,
}

impl<'a> Proof<'a> {
    fn word(&self, i: usize) -> &'a str {
        self.file.text(self.src, i)
    }

    fn identifier(&self, i: usize) -> bool {
        let name = self.word(i);
        let mut bytes = name.bytes();
        self.file.tokens.get(i).is_some_and(|t| t.kind == Tk::Ident)
            && bytes
                .next()
                .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
            && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
            && name != "_"
            && !keywords(self.file.lang).contains(&name)
    }

    fn pair(&self, i: usize, left: &str, right: &str) -> Option<usize> {
        if self.word(i) != left {
            return None;
        }
        let end = *self.file.mate.get(i)? as usize;
        (end > i && self.word(end) == right && self.file.mate.get(end) == Some(&(i as u32)))
            .then_some(end)
    }

    fn declaration(&self, i: usize, kind: Kind, owner: &str) -> Option<usize> {
        let id = self.file.declaration(i)?;
        let symbol = self.file.symbols.get(id)?;
        let token = self.file.tokens.get(i)?;
        (symbol.kind == kind
            && symbol.at == (token.start, token.end)
            && symbol.container.as_ref() == owner
            && symbol.import.is_none()
            && symbol.bases.is_empty())
        .then_some(id)
    }

    fn class(&self, i: usize, kind: Kind) -> Option<usize> {
        if !self.identifier(i) {
            return None;
        }
        let id = self.declaration(i, kind, "")?;
        (self.file.symbols[id].scope == 0 && self.file.named(self.word(i)).all(|n| n == id))
            .then_some(id)
    }

    fn primitive(&self, i: usize) -> bool {
        matches!(
            self.word(i),
            "boolean" | "byte" | "short" | "int" | "long" | "float" | "double" | "char"
        )
    }

    fn simple_value(&self, i: usize) -> bool {
        self.file.tokens.get(i).is_some_and(|t| match t.kind {
            Tk::Number | Tk::Str => true,
            Tk::Ident => self.identifier(i) || matches!(self.word(i), "true" | "false" | "null"),
            _ => false,
        })
    }

    fn primitive_params(&self, open: usize, close: usize, owner: &str) -> Option<()> {
        let mut params = HashSet::new();
        let mut i = open + 1;
        while i < close {
            if !self.primitive(i) || i + 1 >= close || !self.identifier(i + 1) {
                return None;
            }
            let id = self.file.declaration(i + 1)?;
            if self.file.symbols.get(id)?.kind != Kind::Parameter
                || self.word(i + 1) == owner
                || !params.insert(self.word(i + 1))
                || params.len() > MAX_MEMBERS
            {
                return None;
            }
            i += 2;
            if i != close {
                if self.word(i) != "," || i + 1 == close {
                    return None;
                }
                i += 1;
            }
        }
        Some(())
    }

    /// One complete return/direct-call statement. Requiring the whole
    /// function body excludes local declarations, lambdas and nested types.
    fn selector(&self, open: usize, close: usize) -> Option<Selector> {
        let receiver = open + 1 + usize::from(self.word(open + 1) == "return");
        if receiver + 3 >= close || !self.identifier(receiver + 2) {
            return None;
        }
        if self.word(receiver + 1) != "." {
            return None;
        }
        let member = receiver + 2;
        let mut end = member + 1;
        let call = self.word(end) == "(";
        if call {
            let args = self.pair(end, "(", ")")?;
            let mut i = end + 1;
            while i < args {
                if !self.simple_value(i) {
                    return None;
                }
                i += 1;
                if i != args {
                    if self.word(i) != "," || i + 1 == args {
                        return None;
                    }
                    i += 1;
                }
            }
            end = args + 1;
        }
        if end + 1 != close || self.word(end) != ";" {
            return None;
        }
        if !call && self.word(open + 1) != "return" {
            return None;
        }
        Some(Selector { receiver, member })
    }
}

struct Selector {
    receiver: usize,
    member: usize,
}

/// Java implicitly inherits java.lang.Object. Do not diagnose any of its
/// names, irrespective of arity, access or staticness.
fn object_name(name: &str) -> bool {
    matches!(
        name,
        "clone"
            | "equals"
            | "finalize"
            | "getClass"
            | "hashCode"
            | "notify"
            | "notifyAll"
            | "toString"
            | "wait"
    )
}

fn java(p: &Proof<'_>) -> Option<Vec<usize>> {
    let mut i = 0;
    if p.word(i) == "public" {
        i += 1;
    }
    if p.word(i) == "final" {
        i += 1;
    }
    if p.word(i) != "class" {
        return None;
    }
    let class = i + 1;
    let owner = p.word(class);
    let class_id = p.class(class, Kind::Class)?;
    if owner == "Object" {
        return None;
    }
    let close = p.pair(class + 1, "{", "}")?;
    if close + 1 != p.file.tokens.len() {
        return None;
    }

    let mut names = HashSet::new();
    let mut candidates = Vec::new();
    i = class + 2;
    while i < close {
        if names.len() >= MAX_MEMBERS {
            return None;
        }
        if matches!(p.word(i), "public" | "private" | "protected") {
            i += 1;
        }
        let static_member = p.word(i) == "static";
        i += usize::from(static_member);
        let ty = i;
        let name = i + 1;
        if (!p.primitive(ty) && p.word(ty) != "void") || !p.identifier(name) {
            return None;
        }
        let member_name = p.word(name);
        if member_name == owner || !names.insert(member_name) {
            // Constructors, repeated fields and overloads are unsupported.
            return None;
        }
        if p.word(name + 1) == "(" {
            let param_end = p.pair(name + 1, "(", ")")?;
            let id = p.declaration(name, Kind::Method, owner)?;
            if p.file.symbols[id].args
                != Some((p.file.tokens[name + 1].end, p.file.tokens[param_end].start))
            {
                return None;
            }
            p.primitive_params(name + 1, param_end, owner)?;
            let body = param_end + 1;
            let end = p.pair(body, "{", "}")?;
            if end >= close {
                return None;
            }
            if let Some(sel) = p.selector(body, end) {
                let receiver = p.word(sel.receiver);
                let t = p.file.tokens.get(sel.receiver)?;
                if receiver == "this" && !static_member
                    || receiver == owner
                        && p.file.lookup(
                            owner,
                            *p.file.scope_of.get(sel.receiver)?,
                            t.start,
                            |_| true,
                        ) == Some(class_id)
                {
                    candidates.push(sel.member);
                }
            }
            i = end + 1;
        } else {
            if !p.primitive(ty) {
                return None;
            }
            p.declaration(name, Kind::Field, owner)?;
            let mut end = name + 1;
            if p.word(end) == "=" && p.simple_value(end + 1) {
                end += 2;
            }
            if p.word(end) != ";" {
                return None;
            }
            i = end + 1;
        }
    }
    candidates.retain(|&n| !names.contains(p.word(n)) && !object_name(p.word(n)));
    Some(candidates)
}

pub(super) fn check(file: &File, src: &str, errors: &mut Vec<(Span, String)>) {
    if file.lang != Lang::Java
        || src.len() > super::MAX_TEXT_BYTES
        || file.tokens.len() > super::MAX_TOKENS
        || !file.errors.is_empty()
        || file.rename_incomplete
        || file.rename_member_incomplete
        // Java translates Unicode escapes before tokenization. Do not
        // infer escaped or otherwise unmodelled spellings.
        || src.contains(['\\', '#', '?'])
        || file.tokens.iter().enumerate().any(|(i, t)| {
            let w = file.text(src, i);
            t.kind == Tk::Ident && !w.is_ascii()
                || !matches!(t.kind, Tk::Str | Tk::Comment)
                    && matches!(w, "@" | "$" | "%" | "<:" | ":>" | "<%" | "%>")
        })
    {
        return;
    }
    let p = Proof { file, src };
    let found = java(&p);
    for n in found.into_iter().flatten() {
        if errors.len() >= super::MAX_DIAGNOSTICS {
            break;
        }
        let t = file.tokens[n];
        let span = (t.start, t.end);
        if !errors.iter().any(|(old, _)| *old == span) {
            errors.push((
                span,
                format!("Member '{}' is not declared in this local type.", p.word(n)),
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn diagnostics(lang: Lang, src: &str) -> Vec<(Span, String)> {
        let file = crate::code::analyze(lang, src).unwrap();
        let mut errors = vec![];
        check(&file, src, &mut errors);
        errors
    }

    #[test]
    fn exact_java_missing_members() {
        for src in [
            "class C{static int size(){return 1;} static int run(){return C.szie();}}",
            "class C{int size; int run(){return this.szie;}}",
            "class C{int size(){return 1;} int run(){return this.szie();}}",
            "class C{static int size=1; static int run(){return C.szie;}}",
            "class C{static void size(int n){} static void run(){C.szie(1);}}",
            "class C{int size=1; int run(){return this.szie;}}",
        ] {
            let found = diagnostics(Lang::Java, src);
            assert_eq!(found.len(), 1, "{src}: {found:?}");
            let ((a, b), message) = &found[0];
            assert_eq!(&src[*a as usize..*b as usize], "szie");
            assert!(message.contains("not declared in this local type"));
            assert!(diagnostics(Lang::Java, &src.replace("szie", "size")).is_empty());
        }
    }

    #[test]
    fn open_or_ambiguous_member_sets_are_not_guessed() {
        for (lang, src) in [
            (Lang::Java, "class C { int run(){return this.hashCode();} }"),
            (
                Lang::Java,
                "class C { String run(){return this.toString();} }",
            ),
            (
                Lang::Java,
                "class C extends Base{int run(){return this.x();}}",
            ),
            (Lang::Java, "class C<T>{int run(){return this.x();}}"),
            (Lang::Java, "class C{int run(){C C=new C();return C.x();}}"),
            (
                Lang::Java,
                "class C{class Nested{int f(){return 1;}}int run(){return this.x();}}",
            ),
            (
                Lang::Java,
                "class C{int f(int x){return x;}int f(){return 1;}int run(){return this.x();}}",
            ),
            (Lang::Java, "class C{int run(){return unknown.szie;}}"),
            (Lang::Java, "class C{int run(int C){return C.szie;}}"),
            (
                Lang::Java,
                "class C{int size; int run(){return this.size;}}",
            ),
            (
                Lang::Java,
                "class C{int size; int run(){return this.size()+1;}}",
            ),
            (
                Lang::CSharp,
                "class C{static int Run(){return C.Unknown();}}",
            ),
            (Lang::CSharp, "class C{int Run(){return this.Unknown();}}"),
            (
                Lang::C,
                "struct S{int x;};int run(struct S *s){return s->y;}",
            ),
            (Lang::Cpp, "struct S{int run(){return this->y;}};"),
        ] {
            assert!(diagnostics(lang, src).is_empty(), "{lang:?} {src}");
        }
    }
}
