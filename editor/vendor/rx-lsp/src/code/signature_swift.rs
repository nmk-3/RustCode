//! Presentation-only Swift external-label binding for complete ordinary calls.
//! Deliberately not overload resolution, type checking, or rename.
use super::super::{
    index::Source,
    model::{Kind, ScopeKind, Symbol, Tk},
    resolve::Resolver,
};
use crate::scan::Lang;

const MAX_TOKENS: usize = 128;
const MAX_FORMALS: usize = 16;

#[derive(Clone, Copy)]
struct Formal<'a> {
    label: Option<&'a str>,
    default: bool,
}

fn plain_name(s: &Source, i: usize) -> Option<&str> {
    let text = s.file.text(&s.text, i);
    let mut chars = text.bytes();
    (s.file.tokens.get(i)?.kind == Tk::Ident
        && text.len() <= 128
        && chars
            .next()
            .is_some_and(|c| c == b'_' || c.is_ascii_alphabetic())
        && chars.all(|c| c == b'_' || c.is_ascii_alphanumeric())
        && text != "_")
        .then_some(text)
}

fn paired(s: &Source, open: usize, left: &str, right: &str) -> Option<usize> {
    let f = &s.file;
    let close = *f.mate.get(open)? as usize;
    (f.text(&s.text, open) == left
        && close > open
        && f.text(&s.text, close) == right
        && f.mate.get(close) == Some(&(open as u32)))
    .then_some(close)
}

fn no_comments(s: &Source, first: usize, last: usize) -> bool {
    let f = &s.file;
    let start = f.tokens[first].start;
    let end = f.tokens[last].end;
    !f.comments.iter().any(|&(a, b)| a < end && start < b)
}

fn scalar_type(s: &Source, text: &str) -> bool {
    matches!(
        text,
        "Int"
            | "Int8"
            | "Int16"
            | "Int32"
            | "Int64"
            | "UInt"
            | "UInt8"
            | "UInt16"
            | "UInt32"
            | "UInt64"
            | "String"
            | "Bool"
            | "Float"
            | "Double"
            | "Character"
    ) && !s
        .file
        .named(text)
        .any(|id| s.file.symbols[id].kind.is_type())
}

fn literal(s: &Source, i: usize) -> bool {
    let text = s.file.text(&s.text, i);
    match s.file.tokens.get(i).map(|t| t.kind) {
        Some(Tk::Number) => !text.is_empty() && text.bytes().all(|c| c.is_ascii_digit()),
        Some(Tk::Ident) => matches!(text, "true" | "false"),
        Some(Tk::Str) => text
            .strip_prefix('"')
            .and_then(|x| x.strip_suffix('"'))
            .is_some_and(|x| !x.contains(['"', '\\', '\r', '\n'])),
        _ => false,
    }
}

fn unique_top_function(s: &Source, symbol: &Symbol) -> bool {
    symbol.kind == Kind::Function
        && symbol.container.is_empty()
        && s.file
            .scopes
            .get(symbol.scope as usize)
            .is_some_and(|x| x.kind == ScopeKind::File)
        && s.file
            .named(&symbol.name)
            .filter(|&id| {
                let other = &s.file.symbols[id];
                other.scope == symbol.scope
                    && matches!(
                        other.kind,
                        Kind::Function | Kind::Variable | Kind::Constant | Kind::Import
                    )
            })
            .take(2)
            .count()
            == 1
}

fn exact_local_definition(s: &Source, r: &Resolver<'_>, i: usize, symbol: &Symbol) -> bool {
    let found = r.resolve(i);
    found.certain
        && matches!(found.defs.as_slice(), [d] if d.key == s.key
            && d.symbol.as_ref().is_some_and(|actual| actual.kind == symbol.kind
                && actual.at == symbol.at && actual.full == symbol.full
                && actual.scope == symbol.scope))
}

/// A direct method of one ordinary same-document root struct. Reject
/// extension scopes, class dispatch, generic/inherited types, and same-owner
/// overloads, even if a heuristic resolver happened to return one of them.
fn struct_owner<'a>(s: &'a Source, symbol: &Symbol) -> Option<&'a Symbol> {
    let f = &s.file;
    if symbol.kind != Kind::Method || symbol.container.is_empty() || symbol.rename_unsafe {
        return None;
    }
    let scope = f.scopes.get(symbol.scope as usize)?;
    if scope.kind != ScopeKind::Type || scope.parent != 0 || scope.owner != symbol.container {
        return None;
    }
    let mut owners = f
        .named(&scope.owner)
        .filter(|&i| f.symbols[i].kind.is_type());
    let owner = &f.symbols[owners.next()?];
    if owners.next().is_some()
        || owner.kind != Kind::Struct
        || owner.scope != 0
        || owner.full != scope.span
        || !owner.bases.is_empty()
        || owner.rename_unsafe
    {
        return None;
    }
    let start = f.tokens.partition_point(|t| t.start < owner.full.0);
    let name = start + 1;
    let open = name + 1;
    let close = paired(s, open, "{", "}")?;
    if f.text(&s.text, start) != "struct"
        || plain_name(s, name)? != owner.name.as_ref()
        || owner.at != (f.tokens[name].start, f.tokens[name].end)
        || owner.head.1 != f.tokens[open].start
        || owner.full.1 != f.tokens[close].end
        || symbol.full.0 < f.tokens[open].end
        || symbol.full.1 > f.tokens[close].start
    {
        return None;
    }
    let mut members = f.named(&symbol.name).filter(|&id| {
        let m = &f.symbols[id];
        m.container == symbol.container && matches!(m.kind, Kind::Method | Kind::Field)
    });
    let m = &f.symbols[members.next()?];
    (members.next().is_none() && m.at == symbol.at && m.scope == symbol.scope).then_some(owner)
}

/// Prove a plain explicit nonoptional struct receiver without flow or
/// dynamic receiver inference. A local let directly initialized by the
/// struct's empty initializer, or an ordinary typed formal, is sufficient.
/// Every written type spelling must resolve to the identical local struct.
fn explicit_struct_receiver(
    s: &Source,
    r: &Resolver<'_>,
    symbol: &Symbol,
    callee: usize,
) -> Option<usize> {
    let owner = struct_owner(s, symbol)?;
    let f = &s.file;
    let receiver = callee.checked_sub(2)?;
    if f.text(&s.text, receiver + 1) != "."
        || receiver.checked_sub(1).is_some_and(|i| {
            matches!(
                f.text(&s.text, i),
                "." | "?." | "!" | "?" | "#" | "@" | "::"
            )
        })
    {
        return None;
    }
    let written = plain_name(s, receiver)?;
    let found = r.resolve(receiver);
    let [d] = found.defs.as_slice() else {
        return None;
    };
    let value = d.symbol.as_ref()?;
    if !found.certain
        || d.key != s.key
        || value.name.as_ref() != written
        || value.ty != owner.name
        || value.rename_unsafe
        || value.import.is_some()
    {
        return None;
    }
    let name = f
        .tokens
        .binary_search_by_key(&value.at.0, |t| t.start)
        .ok()?;
    if f.symbols[f.declaration(name)?].at != value.at
        || f.tokens[name].end != value.at.1
        || plain_name(s, name)? != written
        || f.text(&s.text, name + 1) != ":"
        || plain_name(s, name + 2)? != owner.name.as_ref()
        || !exact_local_definition(s, r, name + 2, owner)
    {
        return None;
    }
    match value.kind {
        Kind::Constant => {
            let start = name.checked_sub(1)?;
            let scope = f.scopes.get(value.scope as usize)?;
            if !matches!(
                scope.kind,
                ScopeKind::File | ScopeKind::Function | ScopeKind::Block
            ) || f.text(&s.text, start) != "let"
                || value.full.0 != f.tokens[start].start
                || value.head != value.full
                || f.text(&s.text, name + 3) != "="
                || plain_name(s, name + 4)? != owner.name.as_ref()
                || !exact_local_definition(s, r, name + 4, owner)
            {
                return None;
            }
            let close = paired(s, name + 5, "(", ")")?;
            if close != name + 6
                || value.full.1 != f.tokens[close].end
                || !no_comments(s, start, close)
            {
                return None;
            }
        }
        Kind::Parameter => {
            let scope = f.scopes.get(value.scope as usize)?;
            let start = f.tokens.partition_point(|t| t.start < value.full.0);
            if scope.kind != ScopeKind::Function
                || value.head != value.full
                || value.full.1 != f.tokens[name + 2].end
                || !(start == name
                    || (start + 1 == name
                        && (plain_name(s, start).is_some() || f.text(&s.text, start) == "_")))
                || !no_comments(s, start, name + 2)
            {
                return None;
            }
        }
        _ => return None,
    }
    Some(receiver)
}

fn formals<'a>(s: &'a Source, symbol: &Symbol) -> Option<Vec<Formal<'a>>> {
    let f = &s.file;
    let head = f.tokens.partition_point(|t| t.start < symbol.full.0);
    let name = head + 1;
    if f.text(&s.text, head) != "func"
        || plain_name(s, name)? != symbol.name.as_ref()
        || symbol.at != (f.tokens.get(name)?.start, f.tokens[name].end)
        || f.symbols[f.declaration(name)?].full != symbol.full
    {
        return None;
    }
    let open = name + 1;
    let close = paired(s, open, "(", ")")?;
    if close - open > MAX_TOKENS || symbol.args != Some((f.tokens[open].end, f.tokens[close].start))
    {
        return None;
    }
    let body = if f.text(&s.text, close + 1) == "->" {
        let ty = plain_name(s, close + 2)?;
        if ty != "Void" && !scalar_type(s, ty) {
            return None;
        }
        close + 3
    } else {
        close + 1
    };
    let end = paired(s, body, "{", "}")?;
    if symbol.head.1 != f.tokens[body].start
        || symbol.full.1 != f.tokens[end].end
        || !no_comments(s, head, body)
    {
        return None;
    }
    let mut i = open + 1;
    let mut locals = Vec::new();
    let mut forms: Vec<Formal<'a>> = Vec::new();
    let mut scope = None;
    while i < close {
        if forms.len() >= MAX_FORMALS {
            return None;
        }
        let (local, label) = if f.text(&s.text, i + 1) == ":" {
            (i, Some(plain_name(s, i)?))
        } else {
            let label = if f.text(&s.text, i) == "_" {
                None
            } else {
                Some(plain_name(s, i)?)
            };
            (i + 1, label)
        };
        let local_name = plain_name(s, local)?;
        if locals.contains(&local_name)
            || label.is_some_and(|l| forms.iter().any(|p| p.label == Some(l)))
            || f.text(&s.text, local + 1) != ":"
            || !scalar_type(s, plain_name(s, local + 2)?)
        {
            return None;
        }
        let p = &f.symbols[f.declaration(local)?];
        let parent = f.scopes.get(p.scope as usize)?;
        if p.kind != Kind::Parameter
            || p.at != (f.tokens[local].start, f.tokens[local].end)
            || parent.kind != ScopeKind::Function
            || parent.parent != symbol.scope
            || parent.span != symbol.full
            || scope.is_some_and(|id| p.scope != id)
        {
            return None;
        }
        scope = Some(p.scope);
        i = local + 3;
        let default = f.text(&s.text, i) == "=";
        if default {
            if !literal(s, i + 1) {
                return None;
            }
            i += 2;
        }
        if i > close {
            return None;
        }
        locals.push(local_name);
        forms.push(Formal { label, default });
        if i == close {
            break;
        }
        if f.text(&s.text, i) != "," || i + 1 == close {
            return None;
        }
        i += 1;
    }
    Some(forms)
}

/// A simple scalar literal or a complete one-level ordinary free-function
/// call with literal arguments. Other expressions are deliberately declined.
fn ordinary_value(s: &Source, r: &Resolver<'_>, start: usize, end: usize) -> bool {
    if start + 1 == end {
        return literal(s, start);
    }
    if start + 2 >= end || plain_name(s, start).is_none() {
        return false;
    }
    let Some(close) = paired(s, start + 1, "(", ")") else {
        return false;
    };
    if close + 1 != end || !no_comments(s, start, close) {
        return false;
    }
    let found = r.resolve(start);
    let [d] = found.defs.as_slice() else {
        return false;
    };
    let Some(sym) = d.symbol.as_ref() else {
        return false;
    };
    if !found.certain || d.key != s.key || !unique_top_function(s, sym) || !scalar_type(s, &sym.ty)
    {
        return false;
    }
    let mut i = start + 2;
    while i < close {
        if s.file.text(&s.text, i + 1) == ":" {
            if plain_name(s, i).is_none() {
                return false;
            }
            i += 2;
        }
        if !literal(s, i) {
            return false;
        }
        i += 1;
        if i == close {
            break;
        }
        if s.file.text(&s.text, i) != "," || i + 1 == close {
            return false;
        }
        i += 1;
    }
    true
}

/// Validate the entire syntactic binding before adjusting the current slot.
/// Explicit labels match external names, not locals. Skipping a slot requires
/// a proved literal default. Unlabeled arguments bind in order; no choosing
/// a later unlabeled formal in place of an earlier unlabeled default.
pub(super) fn argument_slot(
    s: &Source,
    r: &Resolver<'_>,
    symbol: &Symbol,
    open: usize,
    offset: u32,
    display_count: usize,
) -> Option<usize> {
    let f = &s.file;
    if f.lang != Lang::Swift || !f.errors.is_empty() || s.text.contains("#if") {
        return None;
    }
    let callee = open.checked_sub(1)?;
    if plain_name(s, callee)? != symbol.name.as_ref() {
        return None;
    }
    let first = if symbol.kind == Kind::Method {
        explicit_struct_receiver(s, r, symbol, callee)?
    } else {
        if !unique_top_function(s, symbol)
            || callee.checked_sub(1).is_some_and(|i| {
                matches!(
                    f.text(&s.text, i),
                    "." | "?." | "!" | "?" | "#" | "@" | "::"
                )
            })
        {
            return None;
        }
        callee
    };
    let forms = formals(s, symbol)?;
    if forms.len() != display_count || forms.is_empty() {
        return None;
    }
    let close = paired(s, open, "(", ")")?;
    if close - open > MAX_TOKENS
        || !no_comments(s, first, close)
        || f.text(&s.text, close + 1) == "{"
        || offset < f.tokens[open].end
        || offset > f.tokens[close].start
    {
        return None;
    }
    let mut start = open + 1;
    let mut next = 0;
    let mut active = None;
    let mut i = start;
    while i <= close {
        let text = f.text(&s.text, i);
        match text {
            "(" => {
                let mate = paired(s, i, "(", ")")?;
                if mate >= close {
                    return None;
                }
                i = mate;
            }
            "," | ")" => {
                if (text == ")" && i != close) || i <= start {
                    return None;
                }
                let (label, value, value_start) = if f.text(&s.text, start + 1) == ":" {
                    (
                        Some(plain_name(s, start)?),
                        start + 2,
                        f.tokens[start + 1].end,
                    )
                } else {
                    (None, start, f.tokens[start].start)
                };
                if value >= i || !ordinary_value(s, r, value, i) {
                    return None;
                }
                let slot = (next..forms.len()).find(|&n| forms[n].label == label)?;
                if forms[next..slot].iter().any(|p| !p.default) {
                    return None;
                }
                if value_start <= offset && offset <= f.tokens[i].start {
                    active = Some(slot);
                }
                next = slot + 1;
                start = i + 1;
            }
            "[" | "]" | "{" | "}" | "<" | ">" | ";" => return None,
            _ => {}
        }
        i += 1;
    }
    if forms[next..].iter().any(|p| !p.default) {
        return None;
    }
    active
}
