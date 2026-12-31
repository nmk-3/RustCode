//! Small, read-only standard-member hints for exact ordinary literals and proven local bindings.
//! These are editor hints, not indexed declarations, type diagnostics or rename targets.
use super::{
    index::Source,
    inlay_hints::kotlin_binding,
    model::{Kind, ScopeKind, Tk, NONE},
    resolve::Resolver,
};
use crate::scan::Lang;

pub(super) struct Member {
    pub name: &'static str,
    pub kind: u8,
    pub description: &'static str,
}

const fn method(name: &'static str, description: &'static str) -> Member {
    Member {
        name,
        kind: 2,
        description,
    }
}
const fn property(name: &'static str, description: &'static str) -> Member {
    Member {
        name,
        kind: 10,
        description,
    }
}

pub(super) struct Catalog {
    pub owner: &'static str,
    pub members: &'static [Member],
}

impl Catalog {
    pub fn documentation(&self, member: &Member) -> String {
        format!(
            "**{}.{}** (standard library candidate)\n\n{}",
            self.owner, member.name, member.description
        )
    }
}

const RUST_STR: &[Member] = &[
    method("len", "Return the UTF-8 byte length."),
    method("is_empty", "Test whether the string has no bytes."),
    method("contains", "Test whether a pattern occurs."),
    method(
        "starts_with",
        "Test whether a pattern occurs at the beginning.",
    ),
    method("ends_with", "Test whether a pattern occurs at the end."),
    method("trim", "Remove leading and trailing whitespace."),
    method("chars", "Iterate through Unicode scalar values."),
    method(
        "split_whitespace",
        "Iterate through whitespace-delimited words.",
    ),
    method("to_uppercase", "Return an uppercase string."),
    method("to_lowercase", "Return a lowercase string."),
    method(
        "replace",
        "Return a string with occurrences of a pattern replaced.",
    ),
];
const JS_STRING: &[Member] = &[
    property("length", "The number of UTF-16 code units."),
    method("charAt", "Return the character at an index."),
    method("includes", "Test whether a substring occurs."),
    method(
        "startsWith",
        "Test whether the string starts with a substring.",
    ),
    method("endsWith", "Test whether the string ends with a substring."),
    method("slice", "Return a selected portion of the string."),
    method("split", "Split the string into parts."),
    method("trim", "Remove whitespace at both ends."),
    method("toUpperCase", "Return an uppercase string."),
    method("toLowerCase", "Return a lowercase string."),
    method("replace", "Return a string with a match replaced."),
];
const JS_ARRAY: &[Member] = &[
    property("length", "The number of elements."),
    method("map", "Return an array of transformed elements."),
    method("filter", "Return the elements that satisfy a predicate."),
    method("find", "Return the first matching element, if any."),
    method(
        "findIndex",
        "Return the index of the first matching element, or -1.",
    ),
    method("some", "Test whether any element satisfies a predicate."),
    method("every", "Test whether every element satisfies a predicate."),
    method("reduce", "Combine the elements into a single result."),
    method("forEach", "Call a function for each element."),
    method("indexOf", "Return the index of a matching element, or -1."),
    method("slice", "Return a shallow copy of a selected portion."),
    method("concat", "Return the concatenation of arrays or values."),
    method("join", "Join elements with a separator."),
];
const PYTHON_STR: &[Member] = &[
    method("upper", "Return an uppercase string."),
    method("lower", "Return a lowercase string."),
    method(
        "strip",
        "Remove leading and trailing characters or whitespace.",
    ),
    method("startswith", "Test the beginning of the string."),
    method("endswith", "Test the end of the string."),
    method("split", "Split the string into a list."),
    method("join", "Join strings with this string as the separator."),
    method("replace", "Return a string with occurrences replaced."),
    method("find", "Find the index of a substring, or return -1."),
];
const PYTHON_LIST: &[Member] = &[
    method("append", "Append one item to the end of the list."),
    method("extend", "Append all items from an iterable."),
    method("insert", "Insert an item before the given index."),
    method(
        "pop",
        "Remove and return an item, defaulting to the last item.",
    ),
    method("remove", "Remove the first item equal to the given value."),
    method("count", "Return the number of occurrences of a value."),
    method("index", "Return the index of the first matching item."),
    method("sort", "Sort the list in place."),
    method("reverse", "Reverse the list in place."),
    method("copy", "Return a shallow copy of the list."),
    method("clear", "Remove all items from the list."),
];
const PYTHON_DICT: &[Member] = &[
    method("get", "Return the value for a key, or a default if absent."),
    method("keys", "Return a view of the dictionary's keys."),
    method("values", "Return a view of the dictionary's values."),
    method(
        "items",
        "Return a view of the dictionary's key-value pairs.",
    ),
    method(
        "update",
        "Update the dictionary with keys and values, replacing existing values.",
    ),
    method(
        "pop",
        "Remove a key and return its value, or the supplied default if absent.",
    ),
    method(
        "popitem",
        "Remove and return the last inserted key-value pair.",
    ),
    method(
        "setdefault",
        "Return a key's value, inserting a default when absent.",
    ),
    method("copy", "Return a shallow copy of the dictionary."),
    method("clear", "Remove all items from the dictionary."),
];
const JAVA_STRING: &[Member] = &[
    method("length", "Return the number of UTF-16 code units."),
    method("isEmpty", "Test whether the string is empty."),
    method("contains", "Test whether a character sequence occurs."),
    method("startsWith", "Test the beginning of the string."),
    method("endsWith", "Test the end of the string."),
    method("substring", "Return a portion of the string."),
    method(
        "trim",
        "Remove leading and trailing characters up to U+0020.",
    ),
    method("toUpperCase", "Return an uppercase string."),
    method("toLowerCase", "Return a lowercase string."),
];
const CSHARP_STRING: &[Member] = &[
    property("Length", "The number of UTF-16 code units."),
    method("Contains", "Test whether a value occurs."),
    method("StartsWith", "Test the beginning of the string."),
    method("EndsWith", "Test the end of the string."),
    method("Substring", "Return a portion of the string."),
    method(
        "Trim",
        "Remove leading and trailing whitespace or selected characters.",
    ),
    method("ToUpper", "Return an uppercase string."),
    method("ToLower", "Return a lowercase string."),
    method("Replace", "Return a string with occurrences replaced."),
];
const KOTLIN_STRING: &[Member] = &[
    property("length", "The length of the string."),
    method("isEmpty", "Test whether the string is empty."),
    method("contains", "Test whether a value occurs."),
    method("startsWith", "Test the beginning of the string."),
    method("endsWith", "Test the end of the string."),
    method("substring", "Return a portion of the string."),
    method("trim", "Remove characters from both ends."),
    method("uppercase", "Return an uppercase string."),
    method("lowercase", "Return a lowercase string."),
];
const SWIFT_STRING: &[Member] = &[
    property("count", "The number of characters in the string."),
    property("isEmpty", "Whether the string is empty."),
    property("first", "The first character, if present."),
    property("last", "The last character, if present."),
    method("hasPrefix", "Test the prefix of the string."),
    method("hasSuffix", "Test the suffix of the string."),
    method("uppercased", "Return an uppercase string."),
    method("lowercased", "Return a lowercase string."),
];
const RUBY_STRING: &[Member] = &[
    method("length", "Return the string length."),
    method("size", "Return the string length."),
    method("upcase", "Return an uppercase string."),
    method("downcase", "Return a lowercase string."),
    method("strip", "Remove leading and trailing whitespace."),
    method("split", "Split the string into an array."),
    method("reverse", "Return the string in reverse order."),
    method("chars", "Return an array of characters."),
];
const RUBY_ARRAY: &[Member] = &[
    method("length", "Return the number of elements."),
    method("size", "Return the number of elements."),
    method("empty?", "Test whether the array is empty."),
    method(
        "first",
        "Return the first element or the requested number of leading elements.",
    ),
    method(
        "last",
        "Return the last element or the requested number of trailing elements.",
    ),
    method("push", "Append objects to the array."),
    method(
        "pop",
        "Remove and return the last element, or a requested number of elements.",
    ),
    method(
        "shift",
        "Remove and return the first element, or a requested number of elements.",
    ),
    method("unshift", "Insert objects at the beginning of the array."),
    method(
        "include?",
        "Test whether the array contains an equal element.",
    ),
    method("index", "Find the index of a matching element."),
    method("map", "Return transformed elements using a block."),
    method("select", "Return elements selected by a block."),
    method("join", "Join the elements into a string."),
    method("reverse", "Return a new array in reverse order."),
    method("sort", "Return a sorted array."),
    method("uniq", "Return an array without duplicate elements."),
    method("compact", "Return an array without nil elements."),
    method("clear", "Remove all elements from the array."),
];
const RUBY_HASH: &[Member] = &[
    method("keys", "Return an array of keys."),
    method("values", "Return an array of values."),
    method(
        "fetch",
        "Fetch the value for a key, with an optional default or block.",
    ),
    method("key?", "Test whether the hash contains a key."),
    method("value?", "Test whether the hash contains a value."),
    method("each", "Iterate over key-value pairs."),
    method("merge", "Return a new hash merging the given hashes."),
    method(
        "delete",
        "Delete a key and return its associated value, if present.",
    ),
    method("size", "Return the number of entries."),
    method("length", "Return the number of entries."),
    method("empty?", "Test whether the hash is empty."),
    method("clear", "Remove all entries from the hash."),
    method("to_a", "Return an array of key-value pairs."),
];
const LUA_STRING: &[Member] = &[
    method("len", "Return the string length in bytes."),
    method("upper", "Return an uppercase string."),
    method("lower", "Return a lowercase string."),
    method("sub", "Return a substring."),
    method("find", "Find a substring or pattern."),
    method("match", "Return matching captures or the matched value."),
    method("gsub", "Return a copy with pattern matches replaced."),
    method("reverse", "Return the string in reverse byte order."),
    method("rep", "Repeat the string."),
];

fn catalog(lang: Lang) -> Option<Catalog> {
    use Lang::*;
    let (owner, members) = match lang {
        Rust => ("str", RUST_STR),
        JS | Jsx => ("String", JS_STRING),
        Python => ("str", PYTHON_STR),
        Java => ("String", JAVA_STRING),
        CSharp => ("string", CSHARP_STRING),
        Kotlin => ("String", KOTLIN_STRING),
        Swift => ("String", SWIFT_STRING),
        Ruby => ("String", RUBY_STRING),
        Lua => ("string", LUA_STRING),
        _ => return None,
    };
    Some(Catalog { owner, members })
}

/// An ordinary string literal is the whole token, not a character, regex,
/// interpolation fragment, raw/byte literal or incomplete quoted text.
/// Keep the first catalog deliberately narrow; escaped strings and prefixed
/// literal dialects may be added after their complete-token proof is available.
fn plain_string(text: &str, lang: Lang) -> bool {
    let Some(quote) = text.chars().next() else {
        return false;
    };
    let single = matches!(
        lang,
        Lang::JS | Lang::Jsx | Lang::Python | Lang::Ruby | Lang::Lua
    );
    if quote != '"' && !(single && quote == '\'') {
        return false;
    }
    let Some(body) = text.strip_prefix(quote).and_then(|s| s.strip_suffix(quote)) else {
        return false;
    };
    if body.contains([quote, '\\', '\r', '\n']) {
        return false;
    }
    // Reject interpolation rather than interpreting parts of its expression.
    !((lang == Lang::Ruby
        && quote == '"'
        && (body.contains("#{") || body.contains("#@") || body.contains("#$")))
        || (lang == Lang::Kotlin && body.contains('$')))
}

// A matching bracket is also an index expression unless its opening occurs
// at an unambiguous expression start. No guessing from a previous newline:
// an index may continue the expression from the previous line.
fn array_expression_start(source: &Source, open: usize) -> bool {
    let t = |i| source.file.text(&source.text, i);
    open.checked_sub(1).is_none_or(|i| {
        if t(i) == "return" {
            // A JavaScript property can be spelled like a keyword:
            // obj.return[1] and obj.return([1]) are not literal receivers.
            return i.checked_sub(1).is_none_or(|j| !matches!(t(j), "." | "?."));
        }
        matches!(t(i), "=" | "(" | "[" | "{" | "," | ";" | "=>")
    })
}

fn plain_js_number(text: &str) -> bool {
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let integer = |s: &str| digits(s) && (s.len() == 1 || !s.starts_with('0'));
    integer(text)
        || text
            .split_once('.')
            .is_some_and(|(a, b)| integer(a) && digits(b))
}

/// One complete ordinary array, without holes, spread, calls or compound
/// expressions. Bounded in both tokens and bytes; no recursive traversal.
fn simple_js_array(source: &Source, close: usize, lang: Lang) -> Option<usize> {
    let f = &source.file;
    let t = |n| f.text(&source.text, n);
    let end = f.tokens.get(close)?;
    if t(close) != "]" || end.kind != Tk::Op {
        return None;
    }
    let open = *f.mate.get(close)? as usize;
    let start = f.tokens.get(open)?;
    if open >= close
        || t(open) != "["
        || start.kind != Tk::Op
        || f.mate.get(open).copied() != Some(close as u32)
        || close - open > 129
        || end.end - start.start > 4096
        || !array_expression_start(source, open)
    {
        return None;
    }
    let mut atom = true;
    for i in open + 1..close {
        let token = f.tokens[i];
        if f.lang_at(token.start) != lang {
            return None;
        }
        if atom {
            let value = t(i);
            if !(match token.kind {
                Tk::Str => plain_string(value, lang),
                Tk::Number => plain_js_number(value),
                Tk::Ident => matches!(value, "true" | "false" | "null"),
                _ => false,
            }) {
                return None;
            }
        } else if token.kind != Tk::Op || t(i) != "," {
            return None;
        }
        atom = !atom;
    }
    // An empty array or one optional trailing comma is valid; a missing
    // element cannot pass the atom check above.
    Some(open)
}

fn js_array_receiver(source: &Source, receiver: usize, lang: Lang) -> bool {
    if !matches!(lang, Lang::JS | Lang::Jsx) || source.file.lang != lang {
        return false;
    }
    let f = &source.file;
    let t = |n| f.text(&source.text, n);
    if t(receiver) == "]" {
        return simple_js_array(source, receiver, lang).is_some();
    }
    if t(receiver) != ")" {
        return false;
    }
    let Some(&open) = f.mate.get(receiver) else {
        return false;
    };
    let open = open as usize;
    if open >= receiver
        || t(open) != "("
        || f.mate.get(open).copied() != Some(receiver as u32)
        || !array_expression_start(source, open)
    {
        return false;
    }
    // The grouping parentheses must surround only the complete literal,
    // not a call, indexed expression, assertion or comma expression.
    simple_js_array(source, receiver - 1, lang) == Some(open + 1)
}

/// Restrict Python expression starts to unambiguous preceding tokens.
fn python_expression_start(source: &Source, open: usize) -> bool {
    let f = &source.file;
    let t = |i| f.text(&source.text, i);
    open.checked_sub(1).is_none_or(|i| {
        let Some(token) = f.tokens.get(i) else {
            return false;
        };
        if token.kind == Tk::Ident && t(i) == "return" {
            return i.checked_sub(1).is_none_or(|j| t(j) != ".");
        }
        token.kind == Tk::Op && matches!(t(i), "=" | "(" | "[" | "{" | "," | ";")
    })
}

/// Only the narrow ordinary scalar grammar shared with plain decimal
/// JavaScript numbers, plain Python strings and builtin singleton names.
/// Reject prefixed/adjacent strings, dynamic values and nested expressions.
fn python_container_atom(source: &Source, i: usize) -> bool {
    let f = &source.file;
    let Some(token) = f.tokens.get(i) else {
        return false;
    };
    let value = f.text(&source.text, i);
    match token.kind {
        Tk::Number => value.len() <= 128 && plain_js_number(value),
        Tk::Str => plain_string(value, Lang::Python) && !value.chars().any(char::is_control),
        Tk::Ident => matches!(value, "True" | "False" | "None"),
        _ => false,
    }
}

fn python_only_gap(source: &Source, before: usize, after: usize) -> bool {
    source
        .file
        .tokens
        .get(before)
        .zip(source.file.tokens.get(after))
        .is_some_and(|(a, b)| {
            source
                .text
                .get(a.end as usize..b.start as usize)
                .is_some_and(|gap| {
                    gap.bytes()
                        .all(|b| matches!(b, b' ' | b'\t' | b'\r' | b'\n'))
                })
        })
}

/// Complete bounded builtin list/dict literals (including empty and a
/// trailing comma). Every entry is a single atomic builtin value; for a
/// dictionary both key and value must be proven. A nonempty brace literal
/// without a colon is a set, not a dict. Raw gaps must contain whitespace
/// only, so unsupported lexer recovery/comments cannot bridge tokens.
fn simple_python_container(source: &Source, close: usize) -> Option<(usize, Catalog)> {
    let f = &source.file;
    let t = |i| f.text(&source.text, i);
    let end = f.tokens.get(close)?;
    let (left, catalog, dictionary) = match t(close) {
        "]" => (
            "[",
            Catalog {
                owner: "list",
                members: PYTHON_LIST,
            },
            false,
        ),
        "}" => (
            "{",
            Catalog {
                owner: "dict",
                members: PYTHON_DICT,
            },
            true,
        ),
        _ => return None,
    };
    if end.kind != Tk::Op {
        return None;
    }
    let open = *f.mate.get(close)? as usize;
    let start = f.tokens.get(open)?;
    if open >= close
        || t(open) != left
        || start.kind != Tk::Op
        || f.mate.get(open).copied() != Some(close as u32)
        || close - open > 129
        || end.end.checked_sub(start.start)? > 4096
        || !python_expression_start(source, open)
        || !(open..close).all(|i| python_only_gap(source, i, i + 1))
    {
        return None;
    }
    let mut i = open + 1;
    while i < close {
        if !python_container_atom(source, i) {
            return None;
        }
        i += 1;
        if dictionary {
            if i + 1 >= close
                || f.tokens[i].kind != Tk::Op
                || t(i) != ":"
                || !python_container_atom(source, i + 1)
            {
                return None;
            }
            i += 2;
        }
        if i == close {
            break;
        }
        if f.tokens[i].kind != Tk::Op || t(i) != "," {
            return None;
        }
        i += 1;
    }
    Some((open, catalog))
}

fn python_container_receiver(source: &Source, receiver: usize, lang: Lang) -> Option<Catalog> {
    if lang != Lang::Python || source.file.lang != lang {
        return None;
    }
    let f = &source.file;
    let t = |i| f.text(&source.text, i);
    let end = f.tokens.get(receiver)?;
    if end.kind != Tk::Op || !python_only_gap(source, receiver, receiver + 1) {
        return None;
    }
    if matches!(t(receiver), "]" | "}") {
        return simple_python_container(source, receiver).map(|(_, catalog)| catalog);
    }
    if t(receiver) != ")" {
        return None;
    }
    let open = *f.mate.get(receiver)? as usize;
    let start = f.tokens.get(open)?;
    if open >= receiver
        || t(open) != "("
        || start.kind != Tk::Op
        || f.mate.get(open).copied() != Some(receiver as u32)
        || end.end.checked_sub(start.start)? > 4096
        || !python_expression_start(source, open)
        || !python_only_gap(source, open, open + 1)
        || !python_only_gap(source, receiver - 1, receiver)
    {
        return None;
    }
    // One grouping pair can surround only the exact literal. No call,
    // tuple, compound expression or uncertain nested grouping.
    let (inner, catalog) = simple_python_container(source, receiver - 1)?;
    (inner == open + 1).then_some(catalog)
}

/// Reject ambiguous Ruby command/subscript/block starts. The same token
/// boundary is used for the optional enclosing grouping pair.
fn ruby_expression_start(source: &Source, open: usize) -> bool {
    let f = &source.file;
    let t = |i| f.text(&source.text, i);
    open.checked_sub(1).is_none_or(|i| {
        let Some(token) = f.tokens.get(i) else {
            return false;
        };
        if token.kind == Tk::Ident && t(i) == "return" {
            return i.checked_sub(1).is_none_or(|j| !matches!(t(j), "." | "::"));
        }
        token.kind == Tk::Op && matches!(t(i), "=" | "(" | "[" | "," | ";")
    })
}

fn ruby_identifier(source: &Source, i: usize) -> bool {
    let f = &source.file;
    let word = f.text(&source.text, i);
    let mut bytes = word.bytes();
    f.tokens.get(i).is_some_and(|t| t.kind == Tk::Ident)
        && word.len() <= 128
        && bytes
            .next()
            .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && !super::keywords(Lang::Ruby).contains(&word)
}

/// Bounded builtin scalar literal, or an exact adjacent :identifier
/// symbol. No interpolation, arbitrary expressions or nested containers.
fn ruby_container_atom(source: &Source, i: usize, limit: usize) -> Option<usize> {
    if i >= limit {
        return None;
    }
    let f = &source.file;
    let token = f.tokens.get(i)?;
    let value = f.text(&source.text, i);
    if token.kind == Tk::Op && value == ":" {
        return (i + 1 < limit
            && ruby_identifier(source, i + 1)
            && token.end == f.tokens[i + 1].start)
            .then_some(i + 2);
    }
    (match token.kind {
        Tk::Number => value.len() <= 128 && plain_js_number(value),
        Tk::Str => plain_string(value, Lang::Ruby) && !value.chars().any(char::is_control),
        Tk::Ident => matches!(value, "true" | "false" | "nil"),
        _ => false,
    })
    .then_some(i + 1)
}

/// Directly prove an ordinary Array or Hash literal. Supports {} and
/// exact flat label: value / key => value entries, not a block, positional
/// hash splat, shorthand, dynamic key or ambiguous receiver syntax.
fn simple_ruby_container(source: &Source, close: usize) -> Option<(usize, Catalog)> {
    let f = &source.file;
    let t = |i| f.text(&source.text, i);
    let end = f.tokens.get(close)?;
    let (left, table, hash) = match t(close) {
        "]" => (
            "[",
            Catalog {
                owner: "Array",
                members: RUBY_ARRAY,
            },
            false,
        ),
        "}" => (
            "{",
            Catalog {
                owner: "Hash",
                members: RUBY_HASH,
            },
            true,
        ),
        _ => return None,
    };
    if end.kind != Tk::Op {
        return None;
    }
    let open = *f.mate.get(close)? as usize;
    let start = f.tokens.get(open)?;
    if open >= close
        || t(open) != left
        || start.kind != Tk::Op
        || f.mate.get(open).copied() != Some(close as u32)
        || close - open > 129
        || end.end.checked_sub(start.start)? > 4096
        || !ruby_expression_start(source, open)
        || !(open..close).all(|i| python_only_gap(source, i, i + 1))
    {
        return None;
    }
    let mut i = open + 1;
    while i < close {
        if hash {
            if ruby_identifier(source, i)
                && t(i + 1) == ":"
                && f.tokens.get(i + 1)?.kind == Tk::Op
                && f.tokens[i].end == f.tokens[i + 1].start
            {
                i += 2;
            } else {
                i = ruby_container_atom(source, i, close)?;
                if i >= close || t(i) != "=>" || f.tokens[i].kind != Tk::Op {
                    return None;
                }
                i += 1;
            }
        }
        i = ruby_container_atom(source, i, close)?;
        if i == close {
            break;
        }
        if t(i) != "," || f.tokens[i].kind != Tk::Op {
            return None;
        }
        i += 1;
    }
    Some((open, table))
}

fn ruby_container_receiver(source: &Source, receiver: usize, lang: Lang) -> Option<Catalog> {
    if lang != Lang::Ruby || source.file.lang != lang {
        return None;
    }
    let f = &source.file;
    let t = |i| f.text(&source.text, i);
    let end = f.tokens.get(receiver)?;
    // Ruby permits reopening builtin classes and dynamically changing
    // dispatch. Decline known uncertain files and locally shadowed names;
    // like the existing string catalog, this is still a read-only candidate.
    if f.rename_incomplete
        || f.rename_member_incomplete
        || !f.errors.is_empty()
        || end.kind != Tk::Op
        || !python_only_gap(source, receiver, receiver + 1)
    {
        return None;
    }
    let table = if matches!(t(receiver), "]" | "}") {
        simple_ruby_container(source, receiver)?.1
    } else {
        if t(receiver) != ")" {
            return None;
        }
        let open = *f.mate.get(receiver)? as usize;
        let start = f.tokens.get(open)?;
        if open >= receiver
            || t(open) != "("
            || start.kind != Tk::Op
            || f.mate.get(open).copied() != Some(receiver as u32)
            || end.end.checked_sub(start.start)? > 4096
            || !ruby_expression_start(source, open)
            || !python_only_gap(source, open, open + 1)
            || !python_only_gap(source, receiver - 1, receiver)
        {
            return None;
        }
        let (inner, table) = simple_ruby_container(source, receiver - 1)?;
        if inner != open + 1 {
            return None;
        }
        table
    };
    (f.named(table.owner).next().is_none()).then_some(table)
}

/// One small ordinary Python function with a direct literal assignment as
/// its first body statement and the receiver in its immediately following
/// simple statement. Python has no general immutable local binding: never
/// use Symbol::ty or assume that a first declaration proves later values.
fn python_adjacent_local(
    source: &Source,
    resolver: &Resolver<'_>,
    receiver: usize,
    lang: Lang,
) -> Option<Catalog> {
    if lang != Lang::Python || source.file.lang != lang {
        return None;
    }
    let f = &source.file;
    let t = |i| f.text(&source.text, i);
    let token = f.tokens.get(receiver)?;
    let gap = |a: usize, b: usize| {
        let a = f.tokens.get(a)?;
        let b = f.tokens.get(b)?;
        source.text.get(a.end as usize..b.start as usize)
    };
    let horizontal = |a, b| gap(a, b).is_some_and(|g| g.bytes().all(|b| b == b' '));
    let indent_after = |a, b| {
        let g = gap(a, b)?;
        if !g.bytes().all(|b| matches!(b, b' ' | b'\r' | b'\n')) {
            return None;
        }
        let (_, indent) = g.rsplit_once(['\r', '\n'])?;
        (!indent.is_empty()).then_some(indent.len())
    };
    if token.kind != Tk::Ident
        || f.declaration(receiver).is_some()
        || f.roles.contains_key(&(receiver as u32))
        || receiver > 0 && matches!(t(receiver - 1), "." | "::" | "@")
        || !horizontal(receiver, receiver + 1)
        || !f.errors.is_empty()
        || f.rename_incomplete
        || f.rename_member_incomplete
    {
        return None;
    }
    let scope_id = *f.scope_of.get(receiver)?;
    let scope = f.scopes.get(scope_id as usize)?;
    if scope.kind != ScopeKind::Function || scope.parent != 0 {
        return None;
    }
    // Exact simple top-level def header, no decorators, generic, annotation,
    // default, nested scope or implicit class receiver. Scope starts at '('.
    let open = f.tokens.partition_point(|tok| tok.start < scope.span.0);
    let def = open.checked_sub(2)?;
    let name = open - 1;
    if f.tokens.get(open)?.start != scope.span.0
        || t(open) != "("
        || t(def) != "def"
        || f.tokens[name].kind != Tk::Ident
        || !horizontal(def, name)
        || !horizontal(name, open)
    {
        return None;
    }
    let function = &f.symbols[f.declaration(name)?];
    let end = f.tokens.partition_point(|tok| tok.start < function.full.1);
    let close = *f.mate.get(open)? as usize;
    let end_token = f.tokens.get(end.checked_sub(1)?)?;
    if open >= close
        || close >= end
        || end <= receiver
        || end - def > 256
        || function.full.1.checked_sub(function.full.0)? > 8192
        || t(close) != ")"
        || f.mate.get(close).copied() != Some(open as u32)
        || t(close + 1) != ":"
        || !horizontal(close, close + 1)
        || function.kind != Kind::Function
        || function.scope != 0
        || function.full.0 != f.tokens[def].start
        || function.head != (function.full.0, f.tokens[close].end)
        || function.args != Some((f.tokens[open].end, f.tokens[close].start))
        || function.full.1 != end_token.end
        || scope.span.1 < function.full.1
    {
        return None;
    }
    // Ordinary bare formal names only, never a candidate that is itself
    // a parameter, or a default/annotation that can execute other code.
    let mut i = open + 1;
    while i < close {
        let p = &f.symbols[f.declaration(i)?];
        if f.tokens[i].kind != Tk::Ident
            || p.kind != Kind::Parameter
            || p.scope != scope_id
            || p.at != (f.tokens[i].start, f.tokens[i].end)
            || t(i) == t(receiver)
            || !horizontal(i - 1, i)
        {
            return None;
        }
        i += 1;
        if i == close {
            break;
        }
        if t(i) != "," || !horizontal(i - 1, i) {
            return None;
        }
        i += 1;
    }
    if !horizontal(close - 1, close) {
        return None;
    }
    // The first statement directly follows the colon on an indented line.
    // Match parser identity and declaration's exact RHS extent.
    let decl = close + 2;
    let indent = indent_after(close + 1, decl)?;
    if t(decl) != t(receiver)
        || t(decl + 1) != "="
        || !horizontal(decl, decl + 1)
        || !horizontal(decl + 1, decl + 2)
        || f.tokens.get(decl)?.kind != Tk::Ident
    {
        return None;
    }
    let id = f.declaration(decl)?;
    let sym = &f.symbols[id];
    let literal_open = decl + 2;
    let literal_close = *f.mate.get(literal_open)? as usize;
    let (actual_open, table) = simple_python_container(source, literal_close)?;
    if actual_open != literal_open
        || sym.kind != Kind::Variable
        || sym.scope != scope_id
        || sym.at != (f.tokens[decl].start, f.tokens[decl].end)
        || sym.full != (sym.at.0, f.tokens[literal_close].end)
        || sym.head != sym.full
        || sym.from != sym.full.1
        || f.lookup(t(receiver), scope_id, token.start, |_| true) != Some(id)
    {
        return None;
    }
    let mut next = literal_close + 1;
    if t(next) == ";" {
        if !horizontal(literal_close, next) || !horizontal(next, next + 1) {
            return None;
        }
        next += 1;
    } else if indent_after(literal_close, next) != Some(indent) {
        return None;
    }
    // Direct receiver statement, return, or exact different simple target
    // assignment. No intervening executable expression or branch.
    if t(next) == "return" {
        if !horizontal(next, next + 1) {
            return None;
        }
        next += 1;
    } else if f.tokens.get(next)?.kind == Tk::Ident && t(next + 1) == "=" {
        let target = &f.symbols[f.declaration(next)?];
        if target.kind != Kind::Variable
            || target.scope != scope_id
            || target.at == sym.at
            || !horizontal(next, next + 1)
            || !horizontal(next + 1, next + 2)
        {
            return None;
        }
        next += 2;
    }
    if next != receiver {
        return None;
    }
    // Bounded full-scope guard. Python's binder merges reassignments. Do
    // not accept later same-name mentions (including alias/del/loop/
    // subscript/closure) or other control constructs in this initial proof.
    for i in decl..end {
        if f.scope_of.get(i) != Some(&scope_id)
            || (f.tokens[i].kind == Tk::Ident && t(i) == t(receiver) && i != decl && i != receiver)
            || matches!(
                t(i),
                "global"
                    | "nonlocal"
                    | "def"
                    | "class"
                    | "lambda"
                    | "if"
                    | "elif"
                    | "else"
                    | "for"
                    | "while"
                    | "with"
                    | "try"
                    | "except"
                    | "finally"
                    | "match"
                    | "case"
                    | "await"
                    | "yield"
                    | "del"
                    | ":="
                    | "async"
            )
        {
            return None;
        }
    }
    let found = resolver.resolve(receiver);
    (found.certain
        && matches!(found.defs.as_slice(), [d] if d.local && d.key == source.key
            && d.symbol.as_ref().is_some_and(|s| s.at == sym.at)))
    .then_some(table)
}

/// Recognize ordinary direct/grouped literals or an exact local binding.
/// No inferred or merely matching type names.
pub(super) fn for_member(
    source: &Source,
    resolver: &Resolver<'_>,
    member: usize,
    lang: Lang,
) -> Option<Catalog> {
    let table = catalog(lang)?;
    let f = &source.file;
    let op = member.checked_sub(1)?;
    let mut receiver = op.checked_sub(1)?;
    if f.text(&source.text, op) != if lang == Lang::Lua { ":" } else { "." } {
        return None;
    }
    if f.tokens.get(receiver)?.kind == Tk::Ident {
        if let Some(local) = python_adjacent_local(source, resolver, receiver, lang) {
            return Some(local);
        }
        return proven_local(source, resolver, receiver, lang).then_some(table);
    }
    if let Some(container) = python_container_receiver(source, receiver, lang) {
        return Some(container);
    }
    if let Some(container) = ruby_container_receiver(source, receiver, lang) {
        return Some(container);
    }
    if js_array_receiver(source, receiver, lang) {
        return Some(Catalog {
            owner: "Array",
            members: JS_ARRAY,
        });
    }
    let grouped = f.text(&source.text, receiver) == ")";
    if grouped {
        let open = *f.mate.get(receiver)?;
        if open == NONE || open as usize + 2 != receiver {
            return None;
        }
        let open = open as usize;
        // A preceding identifier or closed expression can make this a call.
        if open > 0 {
            let prev = f.text(&source.text, open - 1);
            if !matches!(prev, "=" | "(" | "[" | "{" | "," | ";" | "return" | "=>") {
                return None;
            }
        }
        receiver = open + 1;
    } else if lang == Lang::Lua {
        // Lua needs parentheses around a literal used as a method receiver.
        return None;
    }
    let token = f.tokens.get(receiver)?;
    if token.kind != Tk::Str
        || f.lang_at(token.start) != lang
        || f.lang_at(f.tokens.get(op)?.start) != lang
        || !plain_string(f.text(&source.text, receiver), lang)
    {
        return None;
    }
    // Account for lexers that split a source prefix from a string literal.
    if receiver > 0 {
        let prev = f.tokens[receiver - 1];
        let spelling = f.text(&source.text, receiver - 1);
        if (prev.kind == Tk::Ident && prev.end == token.start)
            || ((matches!(spelling, "@" | "#") || (spelling == ":" && lang == Lang::Ruby))
                && prev.end == token.start)
            || (prev.kind == Tk::Str
                && !source.text[prev.end as usize..token.start as usize].contains(['\r', '\n']))
        {
            return None;
        }
    }
    Some(table)
}

/// A local receiver is supported only where the original declaration's exact
/// token shape proves the string type, not from a shortened or inferred
/// Symbol::ty. This is a read-only hint and intentionally not data-flow analysis.
fn proven_local(source: &Source, resolver: &Resolver<'_>, receiver: usize, lang: Lang) -> bool {
    if !matches!(
        lang,
        Lang::JS | Lang::Jsx | Lang::CSharp | Lang::Rust | Lang::Java | Lang::Kotlin
    ) {
        return false;
    }
    let f = &source.file;
    let t = |n| f.text(&source.text, n);
    let token = f.tokens[receiver];
    if f.lang_at(token.start) != lang
        || f.lang_at(f.tokens[receiver + 1].start) != lang
        || receiver > 0 && matches!(t(receiver - 1), "." | "?." | "::" | "->" | "@")
        || f.declaration(receiver).is_some()
        || f.roles.contains_key(&(receiver as u32))
    {
        return false;
    }
    // Reject unrelated names before the more expensive full resolver.
    let Some(id) = f.lookup(t(receiver), f.scope_of[receiver], token.start, |_| true) else {
        return false;
    };
    let sym = &f.symbols[id];
    if !matches!(
        f.scopes[sym.scope as usize].kind,
        ScopeKind::Function | ScopeKind::Block
    ) || !matches!(sym.kind, Kind::Variable | Kind::Constant | Kind::Parameter)
        || sym.from > token.start
        || sym.at.1 >= token.start
    {
        return false;
    }
    let n = f.tokens.partition_point(|t| t.start < sym.at.0);
    let Some(decl) = f.tokens.get(n) else {
        return false;
    };
    if (decl.start, decl.end) != sym.at
        || decl.kind != Tk::Ident
        || t(n) != t(receiver)
        || f.declaration(n)
            .is_none_or(|id| f.symbols[id].at != sym.at || f.symbols[id].kind != sym.kind)
        || f.lang_at(decl.start) != lang
    {
        return false;
    }
    let Some(prev) = n.checked_sub(1) else {
        return false;
    };
    let declaration_starts = |i: usize| f.tokens.get(i).is_some_and(|tok| tok.start == sym.full.0);
    let head_starts = |i: usize| f.tokens.get(i).is_some_and(|tok| tok.start == sym.head.0);
    let exact_end = |i: usize| f.tokens.get(i).is_some_and(|tok| tok.end == sym.full.1);
    let literal = |i: usize| {
        f.tokens.get(i).is_some_and(|tok| {
            tok.kind == Tk::Str && f.lang_at(tok.start) == lang && plain_string(t(i), lang)
        })
    };
    let proved = match lang {
        Lang::JS | Lang::Jsx => {
            // A with-statement can change name resolution. Keep the proof in
            // the declaration's own lexical scope; don't make guesses across
            // closures or intervening nested scopes.
            if f.scope_of[receiver] != sym.scope
                || receiver.saturating_sub(n) > 256
                || (n + 1..receiver).any(|i| t(i) == "with" && t(i + 1) == "(")
            {
                return false;
            }
            let ts_uri = [".ts", ".tsx", ".mts", ".cts"]
                .iter()
                .any(|ext| source.key.ends_with(ext));
            let annotated = ts_uri && t(n + 1) == ":" && t(n + 2) == "string";
            if sym.kind == Kind::Parameter {
                annotated
                    && declaration_starts(n)
                    && exact_end(n + 2)
                    && matches!(t(n + 3), "," | ")")
            } else if !declaration_starts(prev) || !matches!(t(prev), "const" | "let") {
                false
            } else if annotated {
                matches!(t(n + 3), "=" | ";") && sym.full.1 <= token.start
            } else {
                t(prev) == "const"
                    && sym.kind == Kind::Constant
                    && t(n + 1) == "="
                    && literal(n + 2)
                    && exact_end(n + 2)
                    && t(n + 3) == ";"
            }
        }
        Lang::CSharp => {
            declaration_starts(prev)
                && t(prev) == "string"
                && match sym.kind {
                    Kind::Parameter => exact_end(n) && matches!(t(n + 1), "," | ")"),
                    _ => matches!(t(n + 1), "=" | ";") && sym.full.1 <= token.start,
                }
        }
        Lang::Rust => {
            // Only an ordinary immutable let declaration, not a pattern,
            // conditional binding, macro, coercion or call. Ignore uncertain
            // macro scope changes, with a bounded scan per request.
            sym.kind == Kind::Variable
                && head_starts(prev)
                && t(prev) == "let"
                && matches!(prev.checked_sub(1).map(t), Some("{" | ";" | "}"))
                && t(n + 1) == "="
                && literal(n + 2)
                && t(n + 3) == ";"
                && f.tokens.get(n + 3).is_some_and(|tok| tok.end == sym.from)
                && f.scope_of[receiver] == sym.scope
                && receiver.saturating_sub(n + 3) <= 256
                && !(n + 4..receiver).any(|i| t(i) == "!")
        }
        Lang::Kotlin => {
            // Reuse the intrinsic literal and declaration proof for inlay
            // hints. Limit this independent hint to a nearby immutable
            // ordinary local val in its own lexical scope.
            sym.kind == Kind::Constant
                && t(prev) == "val"
                && f.scope_of[receiver] == sym.scope
                && receiver.saturating_sub(n) <= 256
                && f.errors.is_empty()
                && !f.rename_incomplete
                && kotlin_binding(source, prev) == Some((decl.end as usize, "kotlin.String"))
        }
        Lang::Java => {
            // Java 10+ local inference of a single ordinary literal. The
            // explicit spelling String can instead denote a project type.
            sym.kind == Kind::Variable
                && declaration_starts(prev)
                && t(prev) == "var"
                && t(n + 1) == "="
                && literal(n + 2)
                && exact_end(n + 2)
                && t(n + 3) == ";"
        }
        _ => false,
    };
    if !proved {
        return false;
    }
    let found = resolver.resolve(receiver);
    found.certain
        && matches!(found.defs.as_slice(), [def]
        if def.local && def.key == source.key && def.symbol.as_ref().is_some_and(|d| d.at == sym.at))
}
