//! Extra refusal for ambiguous C/C++ multi-file declaration groups.
//! Resolver candidates remain navigation suggestions. A same-spelled declaration
//! in another translation unit is not by itself a shared rename identity.
use super::{read_text, text_stamp, uri_to_path, Code, Def, Index, Source};
use crate::scan::Lang;

const MAX_PROOF_BYTES: usize = 256 * 1024;
const MAX_INCLUDE_COMPONENTS: usize = 32;

fn clike(lang: Lang) -> bool {
    matches!(lang, Lang::C | Lang::Cpp)
}

fn separate_roots(index: &Index, a: &str, b: &str) -> bool {
    let a = index.semantic_root_of(a);
    let b = index.semantic_root_of(b);
    a != b && (a.is_some() || b.is_some())
}

/// A cross-file hit needs the unique selected header's explicit quoted
/// include, not merely a matching spelling. Navigation stays unchanged.
pub(super) fn hit_is_proven(index: &Index, source: &Source, targets: &[Def]) -> bool {
    if !clike(source.file.lang) || targets.iter().all(|d| d.local) {
        return true;
    }
    if targets
        .iter()
        .any(|d| !d.local && separate_roots(index, &source.key, &d.key))
    {
        return false;
    }
    if targets.iter().any(|d| !d.local && d.key == source.key) {
        return true;
    }
    let mut key = None;
    for d in targets
        .iter()
        .filter(|d| !d.local && header(&d.key) == Some(true))
    {
        if key.is_some_and(|old| old != d.key.as_str()) {
            return false;
        }
        key = Some(d.key.as_str());
    }
    key.is_some_and(|header| exact_include(source, header))
}

fn header(key: &str) -> Option<bool> {
    let name = key.rsplit('/').next()?;
    let ext = name.rsplit_once('.')?.1.to_ascii_lowercase();
    match ext.as_str() {
        "h" | "hpp" | "hh" | "hxx" => Some(true),
        "c" | "cpp" | "cc" | "cxx" => Some(false),
        _ => None,
    }
}

/// Exact lexical file URI path, no filesystem search or build-system guess.
/// Open editor buffers can have virtual paths, so avoid host-path conversion
/// here. A closed file is loaded only by the existing bounded indexed read.
fn quoted_path_is(implementation: &str, header: &str, relative: &str) -> bool {
    if relative.is_empty()
        || relative.len() > 1024
        || !relative
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'/' | b' '))
        || relative.starts_with('/')
    {
        return false;
    }
    let Some(directory) = implementation
        .strip_prefix("file:///")
        .and_then(|s| s.rsplit_once('/').map(|(dir, _)| dir))
    else {
        return false;
    };
    let mut parts: Vec<&str> = if directory.is_empty() {
        Vec::new()
    } else {
        directory.split('/').collect()
    };
    if parts.iter().any(|p| matches!(*p, "" | "." | "..")) {
        return false;
    }
    let floor = usize::from(parts.first().is_some_and(|p| {
        let b = p.as_bytes();
        b.len() == 2 && b[0].is_ascii_alphabetic() && b[1] == b':'
    }));
    for (i, part) in relative.split('/').enumerate() {
        if i >= MAX_INCLUDE_COMPONENTS {
            return false;
        }
        match part {
            "" => return false,
            "." => {}
            ".." if parts.len() > floor => {
                parts.pop();
            }
            ".." => return false,
            _ => parts.push(part),
        }
    }
    header == format!("file:///{}", parts.join("/"))
}

fn include_args(line: &str) -> Option<&str> {
    let word = line.trim_start_matches([' ', '\t']).strip_prefix('#')?;
    let args = word
        .trim_start_matches([' ', '\t'])
        .strip_prefix("include")?;
    // No include_next, import, macro include, or arbitrary directive.
    let args = args.trim_start_matches([' ', '\t']);
    args.starts_with(['"', '<']).then_some(args)
}

/// Raw preprocessing lines outside the bounded literal include grammar can
/// hide ordinary declarations from the heuristic token stream.
fn uncertain_directive(source: &Source) -> bool {
    source.text.lines().any(|line| {
        line.contains('#') && (line.matches('#').count() != 1 || include_args(line).is_none())
    }) || source
        .text
        .as_bytes()
        .windows(2)
        .any(|w| w[0] == b'\r' && w[1] != b'\n')
        || source.text.ends_with('\r')
        || source.text.contains("??")
        || source.text.contains("%:")
        || source.text.contains("\\\n")
        || source.text.contains("\\\r")
}

/// A known cross-file source with unproven preprocessing and the exact
/// spelling may contain declarations the parser did not retain. Never
/// silently omit such a file from a multi-file edit. Only existing scanned
/// buffers are inspected; this is a refusal, not a new reference location.
pub(super) fn opaque_target_mention(
    source: &Source,
    targets: &[Def],
    names: &std::collections::HashSet<&str>,
) -> bool {
    if !clike(source.file.lang)
        || targets.iter().all(|d| d.local)
        || targets.iter().any(|d| !d.local && d.key == source.key)
        || !uncertain_directive(source)
    {
        return false;
    }
    let bytes = source.text.as_bytes();
    let ident = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    names.iter().filter(|name| !name.is_empty()).any(|name| {
        source.text.match_indices(*name).any(|(at, word)| {
            (at == 0 || !ident(bytes[at - 1]))
                && bytes.get(at + word.len()).is_none_or(|b| !ident(*b))
        })
    })
}

fn exact_include(source: &Source, header: &str) -> bool {
    if !clike(source.file.lang)
        || source.text.len() > MAX_PROOF_BYTES
        || source.file.rename_incomplete
        || source.file.rename_member_incomplete
        || !source.file.errors.is_empty()
        // Physical lines must not be rewritten by preprocessing.
        || source.text.contains(['\0', '\x0c'])
        || source.text.contains("\\\n")
        || source.text.contains("\\\r")
        || source.text.contains("??")
        || source.text.contains("%:")
    {
        return false;
    }
    if uncertain_directive(source) {
        return false;
    }
    source.file.links.iter().any(|&((start, end), ref module)| {
        let (start, end) = (start as usize, end as usize);
        let Some(raw) = source.text.get(start..end) else {
            return false;
        };
        let Some(path) = raw.strip_prefix('"').and_then(|x| x.strip_suffix('"')) else {
            return false;
        };
        if path != module.as_ref() {
            return false;
        }
        let left = source.text[..start].rfind('\n').map_or(0, |n| n + 1);
        let right = source.text[end..]
            .find('\n')
            .map_or(source.text.len(), |n| end + n);
        // The parser witnessed this literal, and the entire physical line
        // must be a direct quoted #include with only ordinary whitespace.
        include_args(&source.text[left..right])
            .is_some_and(|args| args.trim_end_matches([' ', '\t', '\r']) == raw)
            && quoted_path_is(&source.key, header, path)
    })
}

/// Single-file or local rename keeps its original behavior. For an external
/// multi-file declaration group, accept only one header and one ordinary
/// implementation with an explicit exact relative quoted include witness;
/// two headers or two implementation files are not a proven entity.
/// This veto does not authorize a rename by itself: all old completeness,
/// conflict, symbol and hit checks remain in force.
pub(super) fn group_is_proven(
    code: &Code,
    index: &Index,
    source: &Source,
    targets: &[Def],
) -> bool {
    if !clike(source.file.lang) || targets.iter().all(|d| d.local) {
        return true;
    }
    let mut keys = Vec::new();
    for d in targets.iter().filter(|d| !d.local) {
        if !keys.contains(&d.key.as_str()) {
            if keys.len() == 2 {
                return false;
            }
            keys.push(d.key.as_str());
        }
    }
    if keys.len() < 2 {
        return hit_is_proven(index, source, targets);
    }
    let (header_key, implementation_key) = match (header(keys[0]), header(keys[1])) {
        (Some(true), Some(false)) => (keys[0], keys[1]),
        (Some(false), Some(true)) => (keys[1], keys[0]),
        _ => return false,
    };
    if separate_roots(index, header_key, implementation_key)
        || !hit_is_proven(index, source, targets)
        || !index.ready()
        || index.truncated
        || index.has_unanalyzed_open()
    {
        return false;
    }
    let (Some(implementation), Some(header)) = (
        index.entries.get(implementation_key),
        index.entries.get(header_key),
    ) else {
        return false;
    };
    if !clike(implementation.lang) || !clike(header.lang) {
        return false;
    }
    if let Some(open) = code.open.get(header_key) {
        if open.uri != header.uri || text_stamp(&open.text) != header.stamp {
            return false;
        }
    }
    if let Some(open) = code.open.get(implementation_key) {
        return open.uri == implementation.uri
            && text_stamp(&open.text) == implementation.stamp
            && exact_include(open, header_key);
    }
    // No new scan or arbitrary read path: only this exact existing indexed
    // implementation entry, with the same bounded read/stamp check used by
    // all_hits. A changed/closed unreadable file cannot authorize an edit.
    let Some(text) = uri_to_path(&implementation.uri)
        .and_then(|path| read_text(&path))
        .filter(|text| text.len() <= MAX_PROOF_BYTES && text_stamp(text) == implementation.stamp)
    else {
        return false;
    };
    Source::new(implementation.uri.clone(), implementation.lang, text).is_some_and(|snapshot| {
        snapshot.key == implementation_key && exact_include(&snapshot, header_key)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::code::testing::Project;
    use serde_json::{json, Value};

    #[test]
    fn explicit_relative_quoted_path_matches_only_the_exact_header() {
        for (implementation, header, relative) in [
            ("file:///w/util.c", "file:///w/util.h", "util.h"),
            (
                "file:///w/src/util.cpp",
                "file:///w/include/util.hpp",
                "../include/util.hpp",
            ),
            (
                "file:///c:/w/src/util.cpp",
                "file:///c:/w/include/util.hpp",
                "../include/util.hpp",
            ),
        ] {
            assert!(quoted_path_is(implementation, header, relative));
        }
        for (implementation, header, relative) in [
            ("file:///w/util.c", "file:///w/other/util.h", "util.h"),
            ("file:///w/util.c", "file:///util.h", "../../util.h"),
            (
                "file:///c:/w/util.cpp",
                "file:///w/util.hpp",
                "../../util.hpp",
            ),
            ("file:///w/util.c", "file:///w/util.h", "/w/util.h"),
            ("file:///w/util.c", "file:///w/util.h", "dir//../util.h"),
        ] {
            assert!(!quoted_path_is(implementation, header, relative));
        }
    }

    #[test]
    fn c_and_cpp_unrelated_declarations_cannot_be_renamed_together() {
        for (header, other, caller) in [
            ("util.h", "other/util.h", "main.c"),
            ("util.hpp", "other/util.hpp", "main.cpp"),
        ] {
            let call = format!("#include \"{header}\"\nint f(void){{return §add(1);}}");
            let unmarked = call.replace('§', "");
            for files in [
                vec![
                    (header, "int add(int n);"),
                    (other, "int add(int n);"),
                    (caller, call.as_str()),
                ],
                vec![
                    (header, "int §add(int n);"),
                    (other, "int add(int n);"),
                    (caller, unmarked.as_str()),
                ],
                vec![
                    (header, "int add(int n);"),
                    (other, "int §add(int n);"),
                    (caller, unmarked.as_str()),
                ],
            ] {
                let p = Project::new(&files);
                assert_eq!(p.ask("prepareRename", json!({})).unwrap(), Value::Null);
                assert!(p.rename("sum").is_err());
            }
        }
        let p = Project::new(&[
            ("one.c", "int §add(int n){return n;}"),
            ("other/two.c", "int add(int n){return n;}"),
        ]);
        assert!(p.rename("sum").is_err());
    }

    #[test]
    fn explicit_linked_header_and_implementation_keep_existing_rename() {
        for (header, implementation, caller) in [
            ("include/util.h", "src/util.c", "src/main.c"),
            ("include/util.hpp", "src/util.cpp", "src/main.cpp"),
        ] {
            let include = header.strip_prefix("include/").unwrap();
            let imp = format!("#include \"../include/{include}\"\nint add(int n){{return n;}}");
            let call = format!("#include \"../include/{include}\"\nint f(void){{return §add(1);}}");
            let p = Project::new(&[
                (header, "int add(int n);"),
                (implementation, imp.as_str()),
                (caller, call.as_str()),
            ]);
            let renamed = p.rename("sum").unwrap();
            assert_eq!(renamed[0], "int sum(int n);");
            assert!(renamed[1].contains("int sum(int n)"));
            assert!(renamed[2].contains("return sum(1)"));
        }
        for imp in [
            "int add(int n){return n;}",
            "#include <util.h>\nint add(int n){return n;}",
            "#if 0\n#include \"util.h\"\n#endif\nint add(int n){return n;}",
            "#include \"other/util.h\"\nint add(int n){return n;}",
        ] {
            let p = Project::new(&[("util.h", "int §add(int n);"), ("util.c", imp)]);
            assert!(p.rename("sum").is_err(), "{imp}");
        }
        let p = Project::new(&[
            ("util.h", "int add(int n);"),
            (
                "main.c",
                "#include \"util.h\"\nint f(void){return §add(1);}",
            ),
        ]);
        assert_eq!(
            p.rename("sum").unwrap(),
            [
                "int sum(int n);",
                "#include \"util.h\"\nint f(void){return sum(1);}"
            ]
        );
        let p = Project::new(&[
            ("local.cpp", "int f(int §n){return n;}"),
            ("other/local.cpp", "int g(int n){return n;}"),
        ]);
        assert_eq!(
            p.rename("m").unwrap(),
            ["int f(int m){return m;}", "int g(int n){return n;}"]
        );
    }
}
