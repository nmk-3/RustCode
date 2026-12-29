//! What the C family has in common: conditional compilation, and helpers
//! that keep scopes and declarations well-formed in broken code.
use crate::code::{
    lex::Lexer,
    model::{Builder, Kind, Role, ScopeKind, Span, Tk, Token, NONE},
};

/// Beyond this nesting, code is scanned without opening further scopes.
pub const DEPTH: usize = 100;
/// Nested `#if`s beyond this are not compared branch by branch.
const CONDITIONS: usize = 40;
/// Type arguments do not go on for longer than this.
const ANGLE: usize = 2000;
const NESTED: usize = 32;

/// A number as in C, Java and their kin: `1'000`, `.5f`, `1.`, `0x1p-3`.
pub fn number(l: &mut Lexer) {
    let start = l.pos;
    let hex = l.byte(0) == b'0' && matches!(l.byte(1), b'x' | b'X');
    loop {
        let c = l.byte(0);
        let part = c.is_ascii_alphanumeric() || c == b'_';
        if !(part
            || c == b'.' && l.byte(1) != b'.'
            || c == b'\'' && l.byte(1).is_ascii_alphanumeric())
        {
            break;
        }
        l.pos += 1;
        let exponent = if hex {
            matches!(c, b'p' | b'P')
        } else {
            matches!(c, b'e' | b'E')
        };
        if exponent && matches!(l.byte(0), b'+' | b'-') {
            l.pos += 1;
        }
    }
    l.push(Tk::Number, start);
}

/// `#if` … `#else` … `#endif` while the tokens in between are collected.
///
/// If a branch opens a bracket that it does not close, its alternatives do
/// the same once more. Only the first of them can take part in the structure
/// of the file; the tokens of the others are set aside as `extra`.
#[derive(Default)]
pub struct Conditions {
    open: Vec<Condition>,
    pub extra: Vec<Vec<Token>>,
    /// Brackets depend on conditions, so that errors cannot be told.
    pub shaky: bool,
}

struct Condition {
    /// Where each branch starts among the tokens.
    starts: Vec<usize>,
}

impl Conditions {
    pub fn start(&mut self, toks: &[Token]) {
        self.open.push(Condition {
            starts: vec![toks.len()],
        });
    }
    pub fn next(&mut self, toks: &[Token]) {
        if let Some(c) = self.open.last_mut() {
            c.starts.push(toks.len());
        }
    }
    pub fn end(&mut self, src: &str, toks: &mut Vec<Token>) {
        let Some(mut c) = self.open.pop() else { return };
        if self.open.len() >= CONDITIONS {
            return;
        }
        c.starts.push(toks.len());
        let branches: Vec<&[Token]> = c.starts.windows(2).map(|w| &toks[w[0]..w[1]]).collect();
        let neutral = |b: &&[Token]| mates(src, b).1;
        if branches.iter().all(neutral) {
            return;
        }
        self.shaky = true;
        let full = |b: &&[Token]| b.iter().any(|t| t.kind != Tk::Comment);
        let Some(keep) = branches.iter().position(full) else {
            return;
        };
        if branches.len() < 2 {
            return;
        }
        let mut kept: Vec<Token> = Vec::new();
        for (i, branch) in branches.into_iter().enumerate() {
            if i == keep {
                kept.extend(branch);
                continue;
            }
            kept.extend(branch.iter().filter(|t| t.kind == Tk::Comment));
            let rest = branch.iter().filter(|t| t.kind != Tk::Comment);
            self.extra.push(rest.copied().collect());
        }
        toks.truncate(c.starts[0]);
        toks.extend(kept);
    }
}

/// Partners of the brackets in `toks`, and whether they leave the nesting as
/// it was: `} else {` does, `if (x) {` does not.
pub fn mates(src: &str, toks: &[Token]) -> (Vec<u32>, bool) {
    let mut mate = vec![NONE; toks.len()];
    let mut open: Vec<(u8, usize)> = Vec::new();
    let mut closed: Vec<u8> = Vec::new();
    let mut neat = true;
    for (i, t) in toks.iter().enumerate() {
        if t.kind != Tk::Op {
            continue;
        }
        let c = src.as_bytes()[t.end as usize - 1];
        let want = match c {
            b'(' | b'[' | b'{' => {
                open.push((c, i));
                continue;
            }
            b')' => b'(',
            b']' => b'[',
            b'}' => b'{',
            _ => continue,
        };
        match open.last() {
            Some(&(o, j)) if o == want => {
                mate[i] = j as u32;
                mate[j] = i as u32;
                open.pop();
            }
            Some(_) => neat = false,
            None => closed.push(want),
        }
    }
    closed.reverse();
    let same = open.iter().map(|o| o.0).eq(closed);
    (mate, neat && same)
}

/// Put tokens that the parser must not see, such as macro bodies, back into
/// the finished stream, so that names in them can be looked up. `ignore`
/// holds the offsets of those that are only parts of names.
pub fn weave(b: &mut Builder, extra: Vec<Vec<Token>>, ignore: &[u32]) {
    let n = b.toks.len();
    for part in extra {
        let base = b.toks.len() as u32;
        let (mate, _) = mates(b.src, &part);
        let shift = |m: u32| if m == NONE { m } else { m + base };
        b.mate.extend(mate.into_iter().map(shift));
        b.toks.extend(part);
    }
    if b.toks.len() > n {
        let mut order: Vec<u32> = (0..b.toks.len() as u32).collect();
        order.sort_by_key(|&i| b.toks[i as usize].start);
        let mut place = vec![0; order.len()];
        for (new, &old) in order.iter().enumerate() {
            place[old as usize] = new as u32;
        }
        let at = |i: u32| place[i as usize];
        b.toks = order.iter().map(|&i| b.toks[i as usize]).collect();
        b.mate = order
            .iter()
            .map(|&i| Some(b.mate[i as usize]).filter(|&m| m != NONE))
            .map(|m| m.map_or(NONE, at))
            .collect();
        let f = &mut b.file;
        f.roles = f.roles.drain().map(|(i, r)| (at(i), r)).collect();
        f.owners = f.owners.drain().map(|(i, o)| (at(i), o)).collect();
        f.aliased = f.aliased.drain().map(|(i, s)| (at(i), s)).collect();
    }
    for &offset in ignore {
        if let Ok(i) = b.toks.binary_search_by_key(&offset, |t| t.start) {
            b.mark(i, Role::Ignore);
        }
    }
}

/// A scope, cut to fit into its parent.
pub fn scope(b: &mut Builder, kind: ScopeKind, span: Span, parent: u32) -> u32 {
    let outer = b.file.scopes[parent as usize].span;
    let start = span.0.clamp(outer.0, outer.1);
    b.scope(kind, (start, span.1.clamp(start, outer.1)), parent)
}
pub fn type_scope(b: &mut Builder, owner: &str, span: Span, parent: u32) -> u32 {
    let id = scope(b, ScopeKind::Type, span, parent);
    b.file.scopes[id as usize].owner = owner.into();
    id
}

/// Declare token `i`. `full` and `head` are widened to include the name.
pub fn declare(
    b: &mut Builder,
    scope: u32,
    kind: Kind,
    i: usize,
    full: Span,
    head: Span,
    ty: &str,
) -> usize {
    let id = b.declare(scope, kind, i);
    let end = b.src.len() as u32;
    let s = b.sym(id);
    let fit = |a: Span| (a.0.min(s.at.0), a.1.min(end).max(s.at.1));
    (s.full, s.head) = (fit(full), fit(head));
    s.ty = ty.into();
    id
}

/// The `>` that closes the type arguments opened at `i`, if they are such.
pub fn angle(b: &Builder, i: usize) -> Option<usize> {
    angle_until(b, i, &[";", "{", "}", ")", "]", "=", "+=", "-=", "=>"])
}
/// The same, given what cannot occur between the brackets.
pub fn angle_until(b: &Builder, i: usize, stop: &[&str]) -> Option<usize> {
    let mut depth = 0;
    let mut k = i;
    let end = b.len().min(i + ANGLE);
    while k < end {
        if b.kind(k) == Some(Tk::Op) {
            match b.text(k) {
                "<" if depth < NESTED => depth += 1,
                "<" => return None,
                ">" => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(k);
                    }
                }
                "(" | "[" => k = b.close(k),
                s if stop.contains(&s) => return None,
                _ => {}
            }
        }
        k += 1;
    }
    None
}

/// The parts between the commas in tokens `lo..hi`.
pub fn split(b: &Builder, lo: usize, hi: usize) -> Vec<(usize, usize)> {
    let mut parts = Vec::new();
    let (mut k, mut from) = (lo, lo);
    while k <= hi {
        if k == hi || b.is(k, ",") {
            if k > from {
                parts.push((from, k));
            }
            from = k + 1;
        } else if b.any(k, &["(", "[", "{"]) {
            k = b.close(k).min(hi - 1);
        } else if b.is(k, "<") {
            k = angle(b, k).filter(|&e| e < hi).unwrap_or(k);
        }
        k += 1;
    }
    parts
}

/// The first token in `lo..hi`, outside of brackets, that is in `stop`.
pub fn find(b: &Builder, lo: usize, hi: usize, stop: &[&str]) -> usize {
    let mut k = lo;
    while k < hi {
        if b.any(k, stop) {
            return k;
        }
        k = if b.any(k, &["(", "[", "{"]) {
            b.close(k).saturating_add(1)
        } else if b.any(k, &[")", "]", "}"]) {
            return k;
        } else {
            k + 1
        };
    }
    hi
}

/// The end (exclusive) of the statement that starts at `i`.
pub fn statement_end(b: &Builder, i: usize, hi: usize) -> usize {
    let mut k = i;
    while k < hi {
        let end = match b.text(k) {
            "{" => b.close(k) + 1,
            "if" | "for" | "while" | "switch" | "foreach" | "catch" | "using" | "lock"
            | "synchronized" | "fixed"
                if b.any(k + 1, &["(", "constexpr"]) =>
            {
                k = b.close(k + 1 + usize::from(b.is(k + 1, "constexpr"))) + 1;
                continue;
            }
            "else" | "do" | "try" | "finally" => {
                k += 1;
                continue;
            }
            _ => {
                let e = find(b, k, hi, &[";"]);
                if b.is(e, ";") {
                    e + 1
                } else {
                    e.max(k + 1)
                }
            }
        };
        if b.any(end, &["else", "catch", "finally"]) {
            k = end;
            continue;
        }
        // `do … while (…);`
        if b.is(end, "while") && b.is(i, "do") && k > i {
            return (find(b, end, hi, &[";"]) + 1).min(hi);
        }
        return end.min(hi);
    }
    hi
}

/// `SOME_MACRO`
pub fn shouts(s: &str) -> bool {
    s.len() > 1
        && s.bytes().any(|c| c.is_ascii_uppercase())
        && !s.bytes().any(|c| c.is_ascii_lowercase())
}
