use crate::code::{
    lex::{ident_start, Lexer},
    model::{Builder, File, Kind, Role, ScopeKind, Tk, Token},
};
use crate::scan::Lang;

pub const KEYWORDS: &[&str] = &[
    "break",
    "case",
    "chan",
    "const",
    "continue",
    "default",
    "defer",
    "else",
    "fallthrough",
    "for",
    "func",
    "go",
    "goto",
    "if",
    "import",
    "interface",
    "map",
    "package",
    "range",
    "return",
    "select",
    "struct",
    "switch",
    "type",
    "var",
];
pub const BUILTINS: &[&str] = &[
    "append", "any", "bool", "byte", "cap", "clear", "close", "complex", "copy", "delete", "error",
    "false", "float32", "float64", "int", "int16", "int32", "int64", "int8", "iota", "len", "make",
    "max", "min", "new", "nil", "panic", "print", "println", "recover", "rune", "string", "true",
    "uint", "uint16", "uint32", "uint64", "uint8", "uintptr",
];
const OPS: &[&str] = &[
    ":=", "...", "<-", "==", "!=", "<=", ">=", "&&", "||", "+=", "-=", "*=", "/=", "++", "--",
];

fn tokens(src: &str) -> Vec<Token> {
    let mut l = Lexer::new(src);
    loop {
        l.space();
        let Some(c) = l.peek() else { break };
        match c {
            _ if l.at("//") => l.line_comment(),
            _ if l.at("/*") => l.block_comment("/*", "*/", false),
            '"' => l.quoted("\"", "\"", true, false),
            '\'' => l.quoted("'", "'", true, false),
            '`' => l.quoted("`", "`", false, true),
            '0'..='9' => l.number(),
            _ if ident_start(c) => l.ident(""),
            _ => l.op(OPS),
        }
    }
    l.out
}

pub fn parse(src: &str) -> File {
    let mut p = Go(Builder::new(src, Lang::Go, tokens(src), KEYWORDS));
    let n = p.0.len();
    p.body(0, n, 0, 0);
    p.0.finish()
}

struct Go<'a>(Builder<'a>);

/// Beyond this nesting, code is scanned without opening further scopes.
const DEPTH: usize = 100;

impl Go<'_> {
    /// Statements in `lo..hi`, whose names belong to `scope`.
    fn body(&mut self, lo: usize, hi: usize, scope: u32, depth: usize) {
        let mut i = lo;
        while i < hi {
            i = self.statement(i, hi, scope, depth).max(i + 1);
        }
    }

    /// Handle one construct starting at `i` and return where to go on.
    fn statement(&mut self, i: usize, hi: usize, scope: u32, depth: usize) -> usize {
        let literal = self.0.is(i, "{") && self.literal(i);
        let b = &mut self.0;
        match b.text(i) {
            _ if b.kind(i) == Some(Tk::Str) => i + 1,
            "import" => self.group(i, |p, k| p.import(k)),
            "func" => self.function(i, scope, depth),
            "type" => self.group(i, |p, k| p.type_spec(k, scope, depth)),
            "var" | "const" => {
                let kind = if b.is(i, "const") {
                    Kind::Constant
                } else {
                    Kind::Variable
                };
                self.group(i, |p, k| p.value_spec(k, kind, scope));
                // Initializers may hold function literals; walk over them.
                i + 1
            }
            "if" | "for" | "switch" | "select" if depth < DEPTH => {
                // The header's names are visible in the block, and in the
                // `else` branches that follow it.
                let mut open = self.block_after(i + 1, hi);
                let mut end = self.0.close(open).min(hi);
                while self.0.is(end + 1, "else") {
                    open = self.block_after(end + 2, hi);
                    if open >= hi {
                        break;
                    }
                    end = self.0.close(open).min(hi);
                }
                let span = (self.0.start(i), self.0.end(end));
                // Each Go switch clause has its own implicit block. The
                // current parser groups all clauses, so editing names in
                // that body cannot yet prove their declaration identity.
                if self.0.is(i, "switch") && open < hi && self.0.is(open, "{") {
                    self.0.mark_rename_opaque(open + 1, end);
                }
                let inner = self.0.scope(ScopeKind::Block, span, scope);
                self.body(i + 1, end.min(hi), inner, depth + 1);
                end + 1
            }
            "{" if depth < DEPTH && !literal => {
                let end = b.close(i).min(hi);
                let inner = b.scope(ScopeKind::Block, (b.start(i), b.end(end)), scope);
                self.body(i + 1, end, inner, depth + 1);
                end + 1
            }
            ":=" => {
                self.short(i, hi, scope);
                i + 1
            }
            ":" if i > 1 && b.any(i - 2, &["{", ","]) && b.ident(i - 1) => {
                // `Point{X: 1}`; map keys resolve the same way or not at all.
                b.mark(i - 1, Role::Member);
                i + 1
            }
            _ => i + 1,
        }
    }

    /// The `{` that starts the block of an `if`, `for` or `switch`.
    fn block_after(&self, mut i: usize, hi: usize) -> usize {
        while i < hi {
            match self.0.text(i) {
                "{" if !self.literal(i) => return i,
                "(" | "[" | "{" => i = self.0.close(i),
                _ => {}
            }
            i += 1;
        }
        hi
    }

    /// Whether `{` at `i` opens a composite literal rather than a block.
    fn literal(&self, i: usize) -> bool {
        let b = &self.0;
        if i == 0 || b.is(i, "") {
            return false;
        }
        if b.is(i - 1, "]") || b.any(i - 1, &["{", ",", ":", "struct", "interface"]) {
            // `[]int{…}`, or an element with its type left out.
            return !b.newline_before(i);
        }
        // Anonymous struct type followed by a composite literal:
        // for _, v := range []struct{ X int }{{X: 1}} { ... }
        // The first closing brace belongs to the type, not to a statement
        // or previous literal. Verify reciprocal mates before skipping it.
        if b.is(i - 1, "}") && !b.newline_before(i) {
            let open = b.mate[i - 1] as usize;
            if open > 0
                && open < i - 1
                && b.is(open, "{")
                && b.is(open - 1, "struct")
                && b.close(open) == i - 1
            {
                return true;
            }
        }
        if !b.ident(i - 1) || b.newline_before(i) {
            return false;
        }
        // `Point{` or `geo.Point{`, but not `if ok {`.
        let mut k = i - 1;
        while k >= 2 && b.is(k - 1, ".") {
            k -= 2;
        }
        let mut j = k;
        while j > 0 && !b.newline_before(j) {
            j -= 1;
            if b.any(j, &["if", "for", "switch", "{", "}"]) {
                return !b.any(j, &["if", "for", "switch"]);
            }
            if b.any(j, &["(", "[", "return", "=", ":=", ","]) && b.any(j, &["(", "["]) {
                return true;
            }
        }
        true
    }

    /// `keyword spec` or `keyword ( spec… )`.
    fn group(&mut self, i: usize, mut each: impl FnMut(&mut Self, usize) -> usize) -> usize {
        if !self.0.is(i + 1, "(") {
            return each(self, i + 1).max(i + 2);
        }
        let end = self.0.close(i + 1);
        let mut k = i + 2;
        while k < end {
            k = each(self, k).max(k + 1);
            // On to the next line, past anything nested.
            while k < end && !self.0.newline_before(k) {
                k = if self.0.any(k, &["(", "[", "{"]) {
                    self.0.close(k) + 1
                } else {
                    k + 1
                };
            }
        }
        end + 1
    }

    fn import(&mut self, i: usize) -> usize {
        let b = &mut self.0;
        let path = if b.kind(i) == Some(Tk::Str) { i } else { i + 1 };
        if b.kind(path) != Some(Tk::Str) {
            return i + 1;
        }
        let module = b.text(path).trim_matches(['"', '`']);
        b.file
            .links
            .push(((b.start(path), b.end(path)), module.into()));
        if path > i {
            if b.is(i, ".") {
                b.file.globs.push(module.into());
            } else if !b.is(i, "_") {
                b.import(0, i, module, "");
            }
        } else {
            // The name is the last segment, inside the string.
            let end = b.end(path) - 1;
            let last = module.rsplit('/').next().unwrap_or(module);
            let at = (end.saturating_sub(last.len() as u32), end);
            if !last.is_empty() && at.0 > b.start(path) {
                let id = b.declare_span(0, Kind::Import, at);
                b.sym(id).import = Some(crate::code::model::Import {
                    module: module.into(),
                    name: "".into(),
                });
            }
        }
        path + 1
    }

    fn function(&mut self, i: usize, scope: u32, depth: usize) -> usize {
        let b = &mut self.0;
        let start = b.start(i);
        let mut k = i + 1;
        let mut receiver = None;
        if b.is(k, "(") && b.ident(b.close(k) + 1) && b.any(b.close(k) + 2, &["(", "["]) {
            receiver = Some(k);
            k = b.close(k) + 1;
        }
        let name = b.ident(k).then_some(k);
        if name.is_some() {
            k += 1;
        }
        let generics = b.is(k, "[").then_some(k);
        if generics.is_some() {
            k = b.close(k) + 1;
        }
        if !b.is(k, "(") {
            return i + 1;
        }
        let args = k;
        let after = b.close(args) + 1;
        // Results: a parenthesized list, or a type up to the body.
        let mut open = after;
        while open < b.len() && !b.is(open, "{") {
            if open > after && b.newline_before(open) || b.any(open, &[")", ",", ";", "}", "]"]) {
                break;
            }
            open = match b.text(open) {
                "(" | "[" => b.close(open) + 1,
                "struct" | "interface" if b.is(open + 1, "{") => b.close(open + 1) + 1,
                _ => open + 1,
            };
        }
        let has_body = b.is(open, "{");
        let end = if has_body { b.close(open) } else { open - 1 };
        let mut parent = scope;
        if let Some(r) = receiver {
            let close = b.close(r);
            let from = if b.ident(r + 1) && !b.any(r + 2, &[")", "["]) {
                r + 2
            } else {
                r + 1
            };
            let owner = b.type_name(from, close);
            // Methods live outside the type; give them a scope to belong to.
            parent = b.type_scope(&owner, (start, b.end(end)), scope);
        }
        if let Some(n) = name {
            let kind = if receiver.is_some() {
                Kind::Method
            } else {
                Kind::Function
            };
            let id = b.declare(parent, kind, n);
            // The first of several results, with or without a name.
            let mut result = after;
            if b.is(after, "(") {
                result += 1;
                let array = b.is(result + 1, "[") && b.is(result + 2, "]");
                if b.ident(result) && (array || !b.any(result + 1, &[".", ",", ")", "["])) {
                    result += 1;
                }
            }
            let ty = if after < open && !b.any(result, &["[", "map"]) {
                b.type_name(result, open)
            } else {
                "".into()
            };
            let head = b.end(open.max(1) - 1);
            let s = (b.end(args), b.start(b.close(args)));
            let full = (start, b.end(end));
            let d = b.sym(id);
            d.full = full;
            d.head = (start, head);
            d.args = Some(s);
            d.ty = ty;
        }
        let inner = b.scope(ScopeKind::Function, (start, b.end(end)), parent);
        if let Some(g) = generics {
            self.type_params(g, inner);
        }
        if let Some(r) = receiver {
            self.params(r, inner);
        }
        self.params(args, inner);
        if self.0.is(after, "(") {
            self.params(after, inner);
        }
        if has_body {
            self.body(open + 1, end, inner, depth + 1);
        }
        end + 1
    }

    fn type_params(&mut self, open: usize, scope: u32) {
        let end = self.0.close(open);
        let mut k = open + 1;
        while k < end {
            if self.0.ident(k) && self.0.any(k - 1, &["[", ","]) {
                self.0.declare(scope, Kind::TypeParam, k);
            }
            k = if self.0.any(k, &["(", "[", "{"]) {
                self.0.close(k) + 1
            } else {
                k + 1
            };
        }
    }

    /// `(a, b int, c string)`, or a list of bare types that names nothing.
    fn params(&mut self, open: usize, scope: u32) {
        let end = self.0.close(open);
        let mut parts = Vec::new();
        let (mut k, mut from) = (open + 1, open + 1);
        while k <= end {
            if k == end || self.0.is(k, ",") {
                if k > from {
                    parts.push((from, k));
                }
                from = k + 1;
            } else if self.0.any(k, &["(", "[", "{"]) {
                k = self.0.close(k);
            }
            k += 1;
        }
        let named = |p: &(usize, usize)| {
            p.1 - p.0 > 1 && self.0.ident(p.0) && !self.0.any(p.0 + 1, &[".", "["])
                || p.1 - p.0 > 3 && self.0.ident(p.0) && self.0.is(p.0 + 1, "[")
        };
        if !parts.iter().any(named) {
            return;
        }
        let mut ty: Box<str> = "".into();
        for &(a, z) in parts.iter().rev() {
            if z - a > 1 {
                let from = if self.0.is(a + 1, "...") {
                    a + 2
                } else {
                    a + 1
                };
                ty = if self.0.is(from, "[") {
                    "".into()
                } else {
                    self.0.type_name(from, z)
                };
            }
            if self.0.ident(a) {
                let id = self.0.declare(scope, Kind::Parameter, a);
                let head = (self.0.start(a), self.0.end(z - 1));
                let s = self.0.sym(id);
                s.ty = ty.clone();
                s.head = head;
            }
        }
    }

    fn type_spec(&mut self, i: usize, scope: u32, depth: usize) -> usize {
        let b = &mut self.0;
        if !b.ident(i) {
            return i + 1;
        }
        let mut k = i + 1;
        let generic = b.is(k, "[") && b.ident(k + 1) && !b.is(k + 2, "]");
        if generic {
            k = b.close(k) + 1;
        }
        if b.is(k, "=") {
            k += 1;
        }
        let kind = match b.text(k) {
            "struct" => Kind::Struct,
            "interface" => Kind::Interface,
            _ => Kind::TypeAlias,
        };
        let open = k + 1;
        let end = if kind != Kind::TypeAlias && b.is(open, "{") {
            b.close(open)
        } else {
            // The rest of the line.
            let mut e = k;
            while e + 1 < b.len() && !b.newline_before(e + 1) && !b.any(e + 1, &[")", ";", "}"]) {
                e = if b.any(e + 1, &["(", "[", "{"]) {
                    b.close(e + 1)
                } else {
                    e + 1
                };
            }
            e
        };
        let full = (b.start(i), b.end(end));
        let name = b.text(i);
        let id = b.declare(scope, kind, i);
        let ty = if kind == Kind::TypeAlias {
            b.type_name(k, end + 1)
        } else {
            "".into()
        };
        let head = (full.0, b.end(if kind == Kind::TypeAlias { end } else { k }));
        let s = b.sym(id);
        s.full = full;
        s.head = head;
        s.ty = ty;
        let inner = b.type_scope(name, full, scope);
        if generic {
            self.type_params(i + 1, inner);
        }
        if kind == Kind::TypeAlias {
            return end + 1;
        }
        let bases = self.members(open + 1, end, inner, kind, depth);
        self.0.sym(id).bases = bases;
        end + 1
    }

    /// Fields of a struct or methods of an interface; returns what is embedded.
    fn members(
        &mut self,
        lo: usize,
        hi: usize,
        scope: u32,
        kind: Kind,
        depth: usize,
    ) -> Vec<Box<str>> {
        let mut bases = Vec::new();
        let mut i = lo;
        while i < hi {
            let mut end = i + 1;
            while end < hi && !self.0.newline_before(end) && !self.0.is(end, ";") {
                end = if self.0.any(end, &["(", "[", "{"]) {
                    self.0.close(end) + 1
                } else {
                    end + 1
                };
            }
            let end = end.min(hi);
            let b = &mut self.0;
            let line = (b.start(i), b.end(end - 1));
            if kind == Kind::Interface && b.ident(i) && b.is(i + 1, "(") {
                let id = b.declare(scope, Kind::Method, i);
                let close = b.close(i + 1);
                let args = (b.end(i + 1), b.start(close));
                let from = if b.is(close + 1, "(") {
                    close + 2
                } else {
                    close + 1
                };
                let ty = if from < end {
                    b.type_name(from, end)
                } else {
                    "".into()
                };
                let s = b.sym(id);
                s.full = line;
                s.head = line;
                s.args = Some(args);
                s.ty = ty;
            } else if kind == Kind::Struct && b.ident(i) && !b.is(i + 1, ".") {
                // `a, b T`, or a single embedded type, perhaps with a tag.
                let mut names = vec![i];
                let mut k = i + 1;
                while b.is(k, ",") && b.ident(k + 1) {
                    names.push(k + 1);
                    k += 2;
                }
                if k >= end || b.kind(k) == Some(Tk::Str) {
                    bases.push(b.text(i).into());
                } else {
                    let ty = if b.any(k, &["[", "map", "chan", "func"]) {
                        "".into()
                    } else {
                        b.type_name(k, end)
                    };
                    for n in names {
                        let id = b.declare(scope, Kind::Field, n);
                        let s = b.sym(id);
                        s.ty = ty.clone();
                        s.full = line;
                        s.head = line;
                    }
                    // An anonymous struct has members, too.
                    if b.is(k, "struct") && b.is(k + 1, "{") && depth < DEPTH {
                        let inner = b.type_scope("", (b.start(k), b.end(end - 1)), scope);
                        self.members(k + 2, end - 1, inner, Kind::Struct, depth + 1);
                    }
                }
            } else if kind == Kind::Interface && !b.is(i, "~") || b.is(i, "*") || b.ident(i) {
                let name = b.type_name(i, end);
                if !name.is_empty() {
                    bases.push(name);
                }
            }
            i = end.max(i + 1);
            while self.0.is(i, ";") {
                i += 1;
            }
        }
        bases
    }

    fn value_spec(&mut self, i: usize, kind: Kind, scope: u32) -> usize {
        let b = &mut self.0;
        let mut names = Vec::new();
        let mut k = i;
        while b.ident(k) {
            names.push(k);
            if !b.is(k + 1, ",") {
                k += 1;
                break;
            }
            k += 2;
        }
        if names.is_empty() {
            return i + 1;
        }
        let mut end = k;
        while end < b.len() && !b.newline_before(end) && !b.any(end, &[")", "}", ";"]) {
            end = if b.any(end, &["(", "[", "{"]) {
                b.close(end) + 1
            } else {
                end + 1
            };
        }
        let same_line = k < end;
        let ty = if !same_line {
            "".into()
        } else if b.is(k, "=") {
            self.infer(k + 1)
        } else if b.any(k, &["[", "map", "chan", "func"]) {
            "".into()
        } else {
            b.type_name(k, end)
        };
        let b = &mut self.0;
        let full = (b.start(i), b.end(end - 1));
        for &n in &names {
            let id = b.declare(scope, kind, n);
            let s = b.sym(id);
            s.full = full;
            s.head = full;
            if names.len() == 1 || !ty.ends_with("()") {
                s.ty = ty.clone();
            }
            if scope != 0 {
                s.from = full.1;
            }
        }
        k
    }

    /// `a, b := …`: only names new to this scope are declared.
    fn short(&mut self, op: usize, hi: usize, scope: u32) {
        let mut names = Vec::new();
        let mut k = op;
        while k > 0 && self.0.ident(k - 1) {
            names.push(k - 1);
            if k < 2 || !self.0.is(k - 2, ",") {
                break;
            }
            k -= 2;
        }
        names.reverse();
        // Visible from the end of the statement.
        let mut end = op + 1;
        while end < hi && !self.0.newline_before(end) && !self.0.any(end, &[";", "{"]) {
            end = if self.0.any(end, &["(", "["]) {
                self.0.close(end) + 1
            } else {
                end + 1
            };
        }
        let from = self.0.end(end.min(hi).max(1) - 1);
        let ranged = self.0.is(op + 1, "range");
        let ty = if ranged {
            "".into()
        } else {
            self.infer(op + 1)
        };
        for (n, &i) in names.iter().enumerate() {
            let text = self.0.text(i);
            let known = self
                .0
                .file
                .symbols
                .iter()
                .rev()
                .any(|s| s.scope == scope && *s.name == *text);
            if text == "_" || known {
                continue;
            }
            let id = self.0.declare(scope, Kind::Variable, i);
            let head = (self.0.start(names[0]), from);
            let s = self.0.sym(id);
            s.from = from;
            s.head = head;
            s.full = head;
            if n == 0 {
                s.ty = ty.clone();
            }
        }
    }

    /// The type of the expression at `i`, as far as its first tokens tell.
    fn infer(&self, mut i: usize) -> Box<str> {
        let b = &self.0;
        if b.is(i, "&") {
            i += 1;
        }
        if b.is(i, "new") && b.is(i + 1, "(") {
            return b.type_name(i + 2, b.close(i + 1));
        }
        if !b.ident(i) {
            return "".into();
        }
        while b.is(i + 1, ".") && b.ident(i + 2) {
            i += 2;
        }
        match b.text(i + 1) {
            "{" => b.text(i).into(),
            // The result of a call that is not itself used further.
            "(" if !b.any(b.close(i + 1) + 1, &[".", "[", "("]) => {
                format!("{}()", b.text(i)).into()
            }
            _ => "".into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::code::testing::{goto, no_errors, outline, refs, robust, Project};

    const SAMPLE: &str = r#"package main

import (
	"fmt"
	str "strings"
)

// Shape has an area.
type Shape interface {
	Area() float64
}

type Base struct{ ID int }

type Rect struct {
	Base
	W, H  float64 `json:"w"`
	inner struct{ Deep int }
}

const (
	A = iota
	B
)

func NewRect(w, h float64) *Rect {
	return &Rect{W: w, H: h}
}

func (r *Rect) Area() float64 { return r.W * r.H }

func Map[T, U any](in []T, f func(T) U) (out []U) {
	for i, v := range in {
		out = append(out, f(v))
		_ = i
	}
	return
}

func main() {
	r := NewRect(1, 2)
	if a := r.Area(); a > 1 {
		fmt.Println(a, str.ToUpper("x{"), '}')
	} else if b := a; b > 0 {
		fmt.Println(b)
	}
	switch x := any(r).(type) {
	case *Rect:
		fmt.Println(x.ID)
	}
}
"#;

    #[test]
    fn declarations() {
        no_errors(Lang::Go, SAMPLE);
        robust(Lang::Go, SAMPLE);
        assert_eq!(
            outline(Lang::Go, SAMPLE),
            [
                "Import fmt",
                "Import str",
                "Interface Shape",
                "Method Shape.Area: float64",
                "Struct Base",
                "Field Base.ID: int",
                "Struct Rect",
                "Field Rect.W: float64",
                "Field Rect.H: float64",
                "Field Rect.inner",
                "Field Deep: int",
                "Constant A",
                "Constant B",
                "Function NewRect: Rect",
                "Parameter w: float64",
                "Parameter h: float64",
                "Parameter r: Rect",
                "Method Rect.Area: float64",
                "Function Map",
                "TypeParam T",
                "TypeParam U",
                "Parameter in",
                "Parameter f",
                "Parameter out",
                "Variable i",
                "Variable v",
                "Function main",
                "Variable r: NewRect()",
                "Variable a: Area()",
                "Variable b",
                "Variable x",
            ]
        );
    }

    #[test]
    fn anonymous_struct_initializer_keeps_control_scope() {
        for source in [
            "package p\nimport \"strings\"\nfunc f(){ _=strings.Contains(\"a\",\"b\"); for _, strings := range []struct{Contains func(int) bool}{{Contains: func(n int)bool{return n>0}}} { _=strings.Contains(1) }; _=strings.Contains(\"a\",\"b\") }",
            "package p\nimport \"strings\"\nfunc f(){ _=strings.Contains(\"a\",\"b\"); if strings := struct{Contains func(int)bool}{Contains: func(n int)bool{return n>0}}; strings.Contains(1) { _=strings.Contains(1) }; _=strings.Contains(\"a\",\"b\") }",
        ] {
            no_errors(Lang::Go, source);
            let f = parse(source);
            let kinds: Vec<_> = f.tokens.iter().enumerate()
                .filter(|(i,_)| f.text(source,*i)=="strings" && f.text(source,*i+1)=="." && f.text(source,*i+2)=="Contains")
                .map(|(i,t)| {
                    let id=f.lookup("strings",f.scope_of[i],t.start, |_|true).unwrap();
                    f.symbols[id].kind
                }).collect();
            assert_eq!(kinds.first(),Some(&Kind::Import),"{source}");
            assert_eq!(kinds.last(),Some(&Kind::Import),"{source}");
            assert!(kinds[1..kinds.len()-1].iter().all(|k|*k==Kind::Variable),"{source}: {kinds:?}");
        }
    }

    #[test]
    fn navigation() {
        goto(&[("a.go", "package p\nfunc f(¤x int) int { return §x }")]);
        goto(&[(
            "a.go",
            "package p\nfunc f() { ¤x := 1; { x := 2; _ = x }; _ = §x }",
        )]);
        goto(&[(
            "a.go",
            "package p\nfunc f() { x := 1; { ¤x := x; _ = §x } }",
        )]);
        goto(&[(
            "a.go",
            "package p\nfunc f() { ¤x := 1; { x := §x; _ = x } }",
        )]);
        goto(&[
            (
                "p/a.go",
                "package p\ntype R struct { ¤W int }\nfunc New() *R { return nil }",
            ),
            ("p/b.go", "package p\nfunc g() { r := New(); r.§W = 1 }"),
        ]);
        goto(&[
            ("util/a.go", "package util\nfunc ¤Do() {}"),
            ("other/a.go", "package other\nfunc Do() {}"),
            (
                "main.go",
                "package main\nimport \"m/util\"\nfunc main() { util.§Do() }",
            ),
        ]);
        goto(&[(
            "a.go",
            "package p\ntype B struct{ ¤ID int }\ntype R struct{ B }\nfunc (r *R) f() { r.§ID++ }",
        )]);
        goto(&[(
            "a.go",
            "package p\ntype R struct{ ¤W int }\nvar r = R{§W: 1}",
        )]);
    }

    #[test]
    fn references_and_rename() {
        refs(&[
            ("p/a.go", "package p\nfunc §¤Do() {}\nfunc f() { ¤Do() }"),
            ("p/b.go", "package p\nfunc g() { ¤Do(); x.Do() }"),
            (
                "q/b.go",
                "package q\nimport \"m/p\"\nfunc Do() {}\nfunc g() { Do(); p.¤Do() }",
            ),
        ]);
        let p = Project::new(&[(
            "a.go",
            "package p\nfunc f(§x int) { y := x; { x := 2; _ = x }; _ = y }",
        )]);
        assert_eq!(
            p.rename("z").unwrap(),
            ["package p\nfunc f(z int) { y := z; { x := 2; _ = x }; _ = y }"]
        );
        assert!(p.rename("y").is_err());
        assert!(p.rename("func").is_err());
    }

    #[test]
    fn completes_members_and_locals() {
        let p = Project::new(&[(
            "a.go",
            "package p\ntype R struct{ W, H int }\nfunc (r R) Area() int { return r.§ }",
        )]);
        assert_eq!(p.labels(), ["W", "H", "Area"]);
        let p = Project::new(&[(
            "a.go",
            "package p\nfunc f(alpha int) { beta := 1; § ; gamma := 2 }",
        )]);
        let labels = p.labels();
        assert!(labels.contains(&"alpha".into()) && labels.contains(&"beta".into()));
        assert!(!labels.contains(&"gamma".into()));
    }
}
