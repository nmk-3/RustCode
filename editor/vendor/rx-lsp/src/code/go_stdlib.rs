//! Curated read-only Go standard package completion/hover catalogue.
//! Not declarations, compiler checks, imports, or navigation targets.
use super::super::{
    index::Source,
    model::{Kind, ScopeKind, Tk},
    resolve::Resolver,
};
use crate::scan::Lang;
use serde_json::{json, Value};

pub(super) struct Api {
    pub name: &'static str,
    pub signature: &'static str,
    pub summary: &'static str,
}
macro_rules! functions {
    ($($name:literal => $signature:literal, $summary:literal;)*) => {
        &[$(Api { name: $name, signature: $signature, summary: $summary }),*]
    }
}
fn catalog(path: &str) -> Option<&'static [Api]> {
    Some(match path {
        "strings" => functions! {
            "Contains" => "func Contains(s, substr string) bool", "Tests whether substr occurs in s.";
            "Count" => "func Count(s, substr string) int", "Counts non-overlapping occurrences.";
            "Fields" => "func Fields(s string) []string", "Splits on whitespace.";
            "HasPrefix" => "func HasPrefix(s, prefix string) bool", "Tests whether s begins with prefix.";
            "HasSuffix" => "func HasSuffix(s, suffix string) bool", "Tests whether s ends with suffix.";
            "Index" => "func Index(s, substr string) int", "Returns the first matching byte offset, or -1.";
            "Join" => "func Join(elems []string, sep string) string", "Joins elements with a separator.";
            "Repeat" => "func Repeat(s string, count int) string", "Repeats a string.";
            "Replace" => "func Replace(s, old, new string, n int) string", "Replaces up to n occurrences.";
            "ReplaceAll" => "func ReplaceAll(s, old, new string) string", "Replaces all non-overlapping occurrences.";
            "Split" => "func Split(s, sep string) []string", "Splits at separators.";
            "ToLower" => "func ToLower(s string) string", "Maps letters to lower case.";
            "ToUpper" => "func ToUpper(s string) string", "Maps letters to upper case.";
            "TrimSpace" => "func TrimSpace(s string) string", "Removes surrounding whitespace.";
            "TrimPrefix" => "func TrimPrefix(s, prefix string) string", "Removes a matching leading prefix.";
            "TrimSuffix" => "func TrimSuffix(s, suffix string) string", "Removes a matching trailing suffix.";
        },
        "fmt" => functions! {
            "Print" => "func Print(a ...interface{}) (n int, err error)", "Writes values to standard output.";
            "Println" => "func Println(a ...interface{}) (n int, err error)", "Writes values followed by a newline.";
            "Printf" => "func Printf(format string, a ...interface{}) (n int, err error)", "Writes formatted output.";
            "Sprint" => "func Sprint(a ...interface{}) string", "Formats values as a string.";
            "Sprintf" => "func Sprintf(format string, a ...interface{}) string", "Returns formatted text.";
            "Sprintln" => "func Sprintln(a ...interface{}) string", "Returns formatted text followed by a newline.";
            "Errorf" => "func Errorf(format string, a ...interface{}) error", "Constructs a formatted error.";
            "Fprintf" => "func Fprintf(w io.Writer, format string, a ...interface{}) (n int, err error)", "Writes formatted text to a writer.";
        },
        "strconv" => functions! {
            "Atoi" => "func Atoi(s string) (int, error)", "Parses a decimal integer.";
            "Itoa" => "func Itoa(i int) string", "Formats a decimal integer.";
            "ParseBool" => "func ParseBool(str string) (bool, error)", "Parses a boolean string.";
            "ParseFloat" => "func ParseFloat(s string, bitSize int) (float64, error)", "Parses a floating-point number.";
            "ParseInt" => "func ParseInt(s string, base int, bitSize int) (i int64, err error)", "Parses a signed integer.";
            "ParseUint" => "func ParseUint(s string, base int, bitSize int) (uint64, error)", "Parses an unsigned integer.";
            "FormatBool" => "func FormatBool(b bool) string", "Formats a boolean.";
            "FormatInt" => "func FormatInt(i int64, base int) string", "Formats a signed integer.";
            "FormatUint" => "func FormatUint(i uint64, base int) string", "Formats an unsigned integer.";
            "Quote" => "func Quote(s string) string", "Returns a quoted Go string literal.";
        },
        "bytes" => functions! {
            "Compare" => "func Compare(a, b []byte) int", "Compares byte slices lexicographically.";
            "Contains" => "func Contains(b, subslice []byte) bool", "Tests for a byte subsequence.";
            "Equal" => "func Equal(a, b []byte) bool", "Tests whether byte slices are identical.";
            "Index" => "func Index(s, sep []byte) int", "Returns the first matching byte offset, or -1.";
            "Join" => "func Join(s [][]byte, sep []byte) []byte", "Joins byte slices.";
            "NewBuffer" => "func NewBuffer(buf []byte) *Buffer", "Creates a byte buffer.";
            "NewReader" => "func NewReader(b []byte) *Reader", "Creates a reader for a byte slice.";
            "Split" => "func Split(s, sep []byte) [][]byte", "Splits a byte slice.";
            "TrimSpace" => "func TrimSpace(s []byte) []byte", "Removes surrounding whitespace.";
        },
        "math" => functions! {
            "Abs" => "func Abs(x float64) float64", "Returns the absolute value.";
            "Ceil" => "func Ceil(x float64) float64", "Rounds toward positive infinity.";
            "Floor" => "func Floor(x float64) float64", "Rounds toward negative infinity.";
            "Max" => "func Max(x, y float64) float64", "Returns the maximum.";
            "Min" => "func Min(x, y float64) float64", "Returns the minimum.";
            "Pow" => "func Pow(x, y float64) float64", "Raises x to the power y.";
            "Round" => "func Round(x float64) float64", "Rounds to the nearest integer.";
            "Sqrt" => "func Sqrt(x float64) float64", "Returns the square root.";
        },
        "sort" => functions! {
            "Ints" => "func Ints(x []int)", "Sorts an integer slice.";
            "Strings" => "func Strings(x []string)", "Sorts a string slice.";
            "Slice" => "func Slice(x interface{}, less func(i, j int) bool)", "Sorts a slice using a comparison function.";
            "Search" => "func Search(n int, f func(int) bool) int", "Finds the first true index using a monotonic predicate.";
        },
        "errors" => functions! {
            "New" => "func New(text string) error", "Creates an error with a message.";
            "Is" => "func Is(err, target error) bool", "Tests whether an error chain matches a target.";
            "As" => "func As(err error, target interface{}) bool", "Finds an error matching the target type.";
            "Unwrap" => "func Unwrap(err error) error", "Returns the error wrapped by an error.";
        },
        "encoding/json" => functions! {
            "Marshal" => "func Marshal(v interface{}) ([]byte, error)", "Encodes a Go value as JSON.";
            "MarshalIndent" => "func MarshalIndent(v interface{}, prefix, indent string) ([]byte, error)", "Encodes indented JSON.";
            "Unmarshal" => "func Unmarshal(data []byte, v interface{}) error", "Decodes JSON into a value.";
            "Valid" => "func Valid(data []byte) bool", "Tests whether bytes represent valid JSON.";
            "NewDecoder" => "func NewDecoder(r io.Reader) *Decoder", "Creates a stream decoder.";
            "NewEncoder" => "func NewEncoder(w io.Writer) *Encoder", "Creates a stream encoder.";
        },
        _ => return None,
    })
}

/// Independently verify the closed block of a preceding short binding.
/// Ordinary brace blocks have reciprocal parser mates. For a control header
/// containing an anonymous struct composite literal, accept the known
/// type+literal brace pairs and verify the following body pair; don't
/// guess arbitrary composite type expressions or an else chain.
fn short_scope_closed(s: &Source, name_at: usize, receiver: usize) -> bool {
    let f = &s.file;
    let Some(sym) = f.declaration(name_at).and_then(|id| f.symbols.get(id)) else {
        return false;
    };
    let Some(scope) = f.scopes.get(sym.scope as usize) else {
        return false;
    };
    if sym.kind != Kind::Variable
        || sym.rename_unsafe
        || sym.import.is_some()
        || f.scope_of.get(name_at) != Some(&sym.scope)
        || scope.kind != ScopeKind::Block
        || scope.span.1 > f.tokens[receiver].start
    {
        return false;
    }
    let start = f.tokens.partition_point(|t| t.start < scope.span.0);
    let end = f.tokens.partition_point(|t| t.end < scope.span.1);
    if end <= start
        || end.saturating_sub(start) > MAX_ARGUMENT_TOKENS
        || f.tokens.get(start).is_none_or(|t| t.start != scope.span.0)
        || f.tokens.get(end).is_none_or(|t| t.end != scope.span.1)
        || name_at <= start
        || name_at >= end
        || f.text(&s.text, end) != "}"
    {
        return false;
    }
    let pair = |open: usize, left: &str, right: &str| -> Option<usize> {
        let close = *f.mate.get(open)? as usize;
        (open < close
            && close <= end
            && f.text(&s.text, open) == left
            && f.text(&s.text, close) == right
            && f.mate.get(close) == Some(&(open as u32)))
        .then_some(close)
    };
    if f.text(&s.text, start) == "{" {
        return pair(start, "{", "}") == Some(end);
    }
    if !matches!(f.text(&s.text, start), "if" | "for") || f.text(&s.text, end + 1) == "else" {
        return false;
    }
    let mut i = start + 1;
    let mut saw_literal = false;
    while i < end {
        match f.text(&s.text, i) {
            "(" | "[" => {
                let (left, right) = if f.text(&s.text, i) == "(" {
                    ("(", ")")
                } else {
                    ("[", "]")
                };
                let Some(close) = pair(i, left, right) else {
                    return false;
                };
                i = close + 1;
            }
            "{" if i > 0 && f.text(&s.text, i - 1) == "struct" => {
                let Some(ty_end) = pair(i, "{", "}") else {
                    return false;
                };
                let Some(literal_end) = pair(ty_end + 1, "{", "}") else {
                    return false;
                };
                saw_literal = true;
                i = literal_end + 1;
            }
            "{" => return saw_literal && pair(i, "{", "}") == Some(end) && name_at < i,
            "}" | "]" | ")" => return false,
            _ => i += 1,
        }
    }
    false
}

/// A Go short declaration can shadow a package even if scope recovery is
/// incomplete (e.g. complex range or if initializers). Inspect only earlier
/// syntactic identifier lists, and restore the import only after an
/// independently verified closed scope. Unknown evidence declines.
fn preceding_short_binding(s: &Source, receiver: usize, name: &str) -> bool {
    let f = &s.file;
    for i in 0..receiver {
        if f.tokens[i].kind != Tk::Op || f.text(&s.text, i) != ":=" {
            continue;
        }
        let mut k = i;
        while k > 0 && f.tokens[k - 1].kind == Tk::Ident {
            if f.text(&s.text, k - 1) == name && !short_scope_closed(s, k - 1, receiver) {
                return true;
            }
            if k < 2 || f.tokens[k - 2].kind != Tk::Op || f.text(&s.text, k - 2) != "," {
                break;
            }
            k -= 2;
        }
    }
    false
}

/// Nearest lexical binding and actual written, direct import path only.
/// Do not guess a package from a receiver spelling or chained expression.
pub(super) fn package<'a>(
    s: &'a Source,
    r: &Resolver<'_>,
    receiver: usize,
) -> Option<(&'a str, &'static [Api])> {
    let f = &s.file;
    let t = f.tokens.get(receiver)?;
    if f.lang != Lang::Go
        || s.text.len() > 256 * 1024
        || f.tokens.len() > 32 * 1024
        || f.rename_incomplete
        || f.rename_member_incomplete
        || !f.globs.is_empty()
        || t.kind != Tk::Ident
        || f.text(&s.text, receiver + 1) != "."
        || receiver
            .checked_sub(1)
            .is_some_and(|i| f.text(&s.text, i) == ".")
    {
        return None;
    }
    let name = f.text(&s.text, receiver);
    let id = f.lookup(name, *f.scope_of.get(receiver)?, t.start, |_| true)?;
    let sym = f.symbols.get(id)?;
    let import = sym.import.as_ref()?;
    let path = import.module.as_ref();
    if sym.kind != Kind::Import
        || sym.scope != 0
        || sym.rename_unsafe
        || !import.name.is_empty()
        || !sym.container.is_empty()
        || f.named(name)
            .any(|other| other != id && f.symbols[other].scope == 0)
        || name == "_"
        || name == "."
    {
        return None;
    }
    let apis = catalog(path)?;
    if preceding_short_binding(s, receiver, name) {
        return None;
    }
    // Confirm a literal recorded by the parser. Default names reside within
    // their literal; explicit aliases must immediately precede that literal.
    let literal = f.links.iter().find(|(span, module)| {
        module.as_ref() == path
            && ((span.0 < sym.at.0 && sym.at.1 < span.1)
                || (sym.at.1 <= span.0
                    && s.text
                        .get(sym.at.1 as usize..span.0 as usize)
                        .is_some_and(|gap| {
                            !gap.is_empty() && gap.chars().all(char::is_whitespace)
                        })))
    })?;
    let ((start, end), _) = literal;
    let token = f.tokens.partition_point(|t| t.start < *start);
    if !f
        .tokens
        .get(token)
        .is_some_and(|t| t.kind == Tk::Str && t.start == *start && t.end == *end)
        || f.scope_of.get(token) != Some(&0)
    {
        return None;
    }
    let written = s.text.get(*start as usize..*end as usize)?;
    let quote = written
        .chars()
        .next()
        .filter(|c| *c == '"' || *c == char::from(96))?;
    let exact = written.strip_prefix(quote)?.strip_suffix(quote)?;
    // Module matching may heuristically match this file by its filename,
    // e.g. json.go. A file cannot import its own package; only other
    // candidate files give us a reason to defer to workspace resolution.
    if exact != path || r.files_of(path).iter().any(|(key, _)| **key != s.key) {
        return None;
    }
    Some((path, apis))
}

const MAX_SIGNATURE: usize = 512;
const MAX_PARAMETERS: usize = 32;
const MAX_ARGUMENT_TOKENS: usize = 256;

/// The immutable signature label is ASCII, so these byte offsets are also
/// exact UTF-16 offsets. Split only commas in the first parameter list, not
/// nested function types, interface{} bodies, slices, or result lists.
fn parameters(api: &Api) -> Option<(Vec<std::ops::Range<usize>>, bool)> {
    let label = api.signature;
    if !label.is_ascii() || label.len() > MAX_SIGNATURE {
        return None;
    }
    let rest = label.strip_prefix("func ")?.strip_prefix(api.name)?;
    if !rest.starts_with('(') {
        return None;
    }
    let start = label.len() - rest.len() + 1;
    let bytes = label.as_bytes();
    let mut out = Vec::new();
    let mut nesting = Vec::new();
    let mut from = start;
    let mut at = start;
    while at < bytes.len() {
        match bytes[at] {
            b'(' | b'[' | b'{' => {
                if nesting.len() >= MAX_PARAMETERS {
                    return None;
                }
                nesting.push(match bytes[at] {
                    b'(' => b')',
                    b'[' => b']',
                    _ => b'}',
                });
            }
            b')' if nesting.is_empty() => {
                if from == at && out.is_empty() {
                    return Some((out, false));
                }
                let range = parameter_range(label, from, at)?;
                let text = &label[range.clone()];
                let variadic = text
                    .split_once(' ')
                    .is_some_and(|(_, ty)| ty.trim_start().starts_with("..."));
                if out.len() >= MAX_PARAMETERS {
                    return None;
                }
                out.push(range);
                return Some((out, variadic));
            }
            b')' | b']' | b'}' => {
                if nesting.pop()? != bytes[at] {
                    return None;
                }
            }
            b',' if nesting.is_empty() => {
                let range = parameter_range(label, from, at)?;
                let text = &label[range.clone()];
                // Our catalogue uses named parameters; variadic is final only.
                if text
                    .split_once(' ')
                    .is_some_and(|(_, ty)| ty.trim_start().starts_with("..."))
                    || out.len() >= MAX_PARAMETERS
                {
                    return None;
                }
                out.push(range);
                from = at + 1;
            }
            _ => {}
        }
        at += 1;
    }
    None
}
fn parameter_range(label: &str, from: usize, end: usize) -> Option<std::ops::Range<usize>> {
    let text = label.get(from..end)?;
    let parameter = text.trim();
    if parameter.is_empty() {
        return None;
    }
    let start = from + text.len() - text.trim_start().len();
    Some(start..start + parameter.len())
}

/// Count only the direct commas before the cursor. A completed nested group
/// is skipped by reciprocal parser mates. An incomplete nested expression
/// is not considered an outer argument, even if the backwards scan found
/// the outer call. Never follow beyond the bounded current argument prefix.
fn active_argument(s: &Source, open: usize, offset: u32) -> Option<usize> {
    let f = &s.file;
    let token = *f.tokens.get(open)?;
    if token.end > offset || token.kind != Tk::Op || f.text(&s.text, open) != "(" {
        return None;
    }
    let mate = *f.mate.get(open)? as usize;
    if mate < f.tokens.len()
        && (mate <= open
            || f.mate.get(mate) != Some(&(open as u32))
            || f.text(&s.text, mate) != ")"
            || offset > f.tokens[mate].start)
    {
        return None;
    }
    let end = f.tokens.partition_point(|t| t.start < offset);
    if end.saturating_sub(open) > MAX_ARGUMENT_TOKENS {
        return None;
    }
    let mut i = open + 1;
    let mut commas = 0usize;
    while i < end {
        let t = f.tokens[i];
        if t.kind == Tk::Op {
            match f.text(&s.text, i) {
                "(" | "[" | "{" => {
                    let close = *f.mate.get(i)? as usize;
                    if close <= i
                        || close >= end
                        || f.tokens[close].end > offset
                        || f.mate.get(close) != Some(&(i as u32))
                        || !matches!(
                            (f.text(&s.text, i), f.text(&s.text, close)),
                            ("(", ")") | ("[", "]") | ("{", "}")
                        )
                    {
                        return None;
                    }
                    i = close;
                }
                ")" | "]" | "}" | ";" => return None,
                "," => commas += 1,
                _ => {}
            }
        }
        i += 1;
    }
    Some(commas)
}

/// Catalogued signature help only for a directly imported Go package call.
/// Some(Null) means the package/function is exact but the active argument is
/// not provable; do not substitute a guessed outer or unrelated signature.
pub(super) fn signature(
    s: &Source,
    r: &Resolver<'_>,
    open: usize,
    offset: u32,
    label_offsets: bool,
) -> Option<Value> {
    let f = &s.file;
    let receiver = open.checked_sub(3)?;
    let callee = f.tokens.get(open - 1)?;
    if callee.kind != Tk::Ident
        || f.text(&s.text, open - 2) != "."
        || f.text(&s.text, open) != "("
        || f.declaration(open - 1).is_some()
    {
        return None;
    }
    let same_line = |a: usize, b: usize| {
        s.text
            .get(f.tokens.get(a)?.end as usize..f.tokens.get(b)?.start as usize)
            .map(|gap| !gap.contains('\n'))
    };
    if !same_line(receiver, receiver + 1)? || !same_line(open - 1, open)? {
        return None;
    }
    let (path, entries) = package(s, r, receiver)?;
    let api = entries
        .iter()
        .find(|api| api.name == f.text(&s.text, open - 1))?;
    let Some(commas) = active_argument(s, open, offset) else {
        return Some(Value::Null);
    };
    let (params, variadic) = parameters(api)?;
    let active = if params.is_empty() {
        if commas != 0 {
            return Some(Value::Null);
        }
        None
    } else if variadic {
        Some(commas.min(params.len() - 1))
    } else if commas < params.len() {
        Some(commas)
    } else {
        return Some(Value::Null);
    };
    let labels: Vec<_> = params
        .into_iter()
        .map(|range| {
            let label = if label_offsets {
                json!([range.start, range.end])
            } else {
                json!(&api.signature[range])
            };
            json!({"label":label})
        })
        .collect();
    let mut result = json!({
        "signatures":[{"label":api.signature,"parameters":labels,
            "documentation":{"kind":"plaintext","value":format!("Go standard package {path} (curated API). {}",api.summary)}}],
        "activeSignature":0,
    });
    if let Some(active) = active {
        result["activeParameter"] = json!(active);
    }
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn all_catalogue_signature_labels_are_exact() {
        let mut count = 0;
        for package in [
            "strings",
            "fmt",
            "strconv",
            "bytes",
            "math",
            "sort",
            "errors",
            "encoding/json",
        ] {
            for api in catalog(package).unwrap() {
                count += 1;
                let (params, variadic) =
                    parameters(api).unwrap_or_else(|| panic!("{}", api.signature));
                assert!(!params.is_empty());
                for p in &params {
                    assert!(!api.signature[p.clone()].is_empty());
                }
                assert!(params.windows(2).all(|p| p[0].end < p[1].start));
                assert_eq!(variadic, api.signature.contains("a ...interface{}"));
            }
        }
        assert_eq!(count, 65);
        let list = |package: &str, name: &str| {
            let api = catalog(package)
                .unwrap()
                .iter()
                .find(|api| api.name == name)
                .unwrap();
            parameters(api)
                .unwrap()
                .0
                .into_iter()
                .map(|r| &api.signature[r])
                .collect::<Vec<_>>()
        };
        assert_eq!(list("strings", "Contains"), ["s", "substr string"]);
        assert_eq!(
            list("sort", "Slice"),
            ["x interface{}", "less func(i, j int) bool"]
        );
        assert_eq!(
            list("fmt", "Fprintf"),
            ["w io.Writer", "format string", "a ...interface{}"]
        );
    }
}
