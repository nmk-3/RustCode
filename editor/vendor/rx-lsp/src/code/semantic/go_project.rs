//! Complete, current same-directory Go package evidence. The inventory is
//! metadata only. Sources must be synchronized open buffers, except for
//! one exact indexed closed source read through the sealed inventory.
//! No arbitrary path reads, external Go tool output or persistent cache.
use crate::{
    code::{
        index::{go_package, key, text_stamp, Index, Source},
        keywords,
        model::Tk,
    },
    scan::Lang,
};
use std::collections::{HashMap, HashSet};

const MAX_FILES: usize = 32;
const MAX_BYTES: usize = 512 * 1024;
const MAX_TOKENS: usize = 64 * 1024;
const MAX_SINGLE_BYTES: usize = 256 * 1024;
const MAX_SINGLE_TOKENS: usize = 32 * 1024;
const MAX_INDEX_KEYS: usize = 4096;
const MAX_INDEX_KEY_BYTES: usize = 1024 * 1024;

pub(in crate::code::semantic) struct GoPackageProof<'a> {
    sources: Vec<&'a Source>,
    closed: Option<Source>,
}

impl GoPackageProof<'_> {
    pub(in crate::code::semantic) fn sources(&self) -> impl Iterator<Item = &Source> {
        self.sources.iter().copied().chain(self.closed.iter())
    }

    pub(in crate::code::semantic) fn source(&self, key: &str) -> Option<&Source> {
        self.sources().find(|source| source.key == key)
    }

    pub(in crate::code::semantic) fn is_closed(&self, key: &str) -> bool {
        self.closed.as_ref().is_some_and(|source| source.key == key)
    }

    #[cfg(test)]
    fn contains(&self, target: &Source) -> bool {
        self.sources().any(|source| std::ptr::eq(source, target))
    }
}

/// Bounded directory inventory per diagnostic pull, with revalidation around
/// a closed-source read, not once per candidate call.
pub(in crate::code::semantic) fn prove_go_package<'a>(
    index: &Index,
    open: &'a HashMap<String, Source>,
    caller: &Source,
) -> Option<GoPackageProof<'a>> {
    if !index.complete_for_semantic() {
        return None;
    }
    let mut inventory = index.semantic_go_package_inventory(&caller.key)?;
    // A sealed inventory, not a guessed candidate name, selects one
    // optional closed member. Never substitute a snapshot for any live
    // buffer, even when that live buffer has no usable analysis.
    let closed = if let Some(key) = inventory.closed_key() {
        if open.contains_key(key) {
            return None;
        }
        Some(index.semantic_closed_go_source(&mut inventory)?)
    } else {
        None
    };
    lexical_package(index, open, caller, inventory.keys(), closed)
}

fn ordinary_go_key(path: &str) -> bool {
    if !super::ordinary_key(path) {
        return false;
    }
    let Some((_, base)) = path.rsplit_once('/') else {
        return false;
    };
    let Some(stem) = base.strip_suffix(".go") else {
        return false;
    };
    stem.len() <= 125
        && stem.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
        && stem.bytes().all(|b| b.is_ascii_alphanumeric())
}

fn ordinary_ident(name: &str) -> bool {
    let mut bytes = name.bytes();
    name.len() <= 128
        && bytes
            .next()
            .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && name != "_"
        && !keywords(Lang::Go).contains(&name)
}

// A package-wide declaration can shadow the predeclared type or constant
// used in another file. The checker has no full Go declaration/type system.
fn predeclared(name: &str) -> bool {
    matches!(
        name,
        "bool"
            | "byte"
            | "complex64"
            | "complex128"
            | "error"
            | "float32"
            | "float64"
            | "int"
            | "int8"
            | "int16"
            | "int32"
            | "int64"
            | "rune"
            | "string"
            | "uint"
            | "uint8"
            | "uint16"
            | "uint32"
            | "uint64"
            | "uintptr"
            | "any"
            | "comparable"
            | "true"
            | "false"
            | "iota"
            | "nil"
    )
}

fn eligible(index: &Index, source: &Source, package: &str) -> bool {
    let file = &source.file;
    ordinary_go_key(&source.key)
        && ordinary_go_key(&source.uri)
        && source.key == key(&source.uri)
        && source.text.len() <= MAX_SINGLE_BYTES
        && file.lang == Lang::Go
        && file.tokens.len() <= MAX_SINGLE_TOKENS
        && file.errors.is_empty()
        && !file.rename_incomplete
        && !file.rename_member_incomplete
        && file.globs.is_empty()
        && go_package(source) == Some(package)
        && index.entries.get(&source.key).is_some_and(|entry| {
            entry.uri == source.uri
                && entry.lang == Lang::Go
                && entry.stamp == text_stamp(&source.text)
                && entry.go_package.as_deref() == Some(package)
                && !entry.rename_incomplete
                && !entry.rename_member_incomplete
        })
        && !source.text.lines().any(|line| {
            let l = line.trim_start();
            l.strip_prefix("//").is_some_and(|comment| {
                let c = comment.trim_start();
                c.starts_with("go:") || c.starts_with("+build") || c.starts_with("line ")
            })
        })
        && !source.text.contains("#cgo")
        && !file.tokens.iter().enumerate().any(|(i, t)| {
            let word = file.text(&source.text, i);
            t.kind == Tk::Ident && (!word.is_ascii() || word == "import")
        })
        && !file
            .symbols
            .iter()
            .any(|s| s.import.is_some() || predeclared(&s.name))
}

fn lexical_package<'a>(
    index: &Index,
    open: &'a HashMap<String, Source>,
    caller: &Source,
    inventory: &[String],
    closed: Option<Source>,
) -> Option<GoPackageProof<'a>> {
    if inventory.is_empty()
        || inventory.len() > MAX_FILES
        || index.entries.len() > MAX_INDEX_KEYS
        || open.len() > MAX_INDEX_KEYS
        || !open
            .get(&caller.key)
            .is_some_and(|source| std::ptr::eq(source, caller))
    {
        return None;
    }
    let (directory, _) = caller.key.rsplit_once('/')?;
    let package = go_package(caller)?;
    if !ordinary_ident(package) || package.ends_with("_test") {
        return None;
    }
    let mut exact = HashSet::new();
    let mut folded = HashSet::new();
    let mut sources = Vec::with_capacity(inventory.len());
    let mut bytes = 0usize;
    let mut tokens = 0usize;
    for path in inventory {
        if !ordinary_go_key(path)
            || path.rsplit_once('/').map(|(dir, _)| dir) != Some(directory)
            || !exact.insert(path.as_str())
            || !folded.insert(path.to_ascii_lowercase())
        {
            return None;
        }
        let live = open.get(path);
        let snapshot = closed.as_ref().filter(|s| s.key == *path);
        let source = match (live, snapshot) {
            (Some(source), None) | (None, Some(source)) => source,
            _ => return None,
        };
        if source.key != *path || !eligible(index, source, package) {
            return None;
        }
        bytes = bytes.checked_add(source.text.len())?;
        tokens = tokens.checked_add(source.file.tokens.len())?;
        if bytes > MAX_BYTES || tokens > MAX_TOKENS {
            return None;
        }
        if let Some(live) = live {
            sources.push(live);
        }
    }
    if !exact.contains(caller.key.as_str())
        || closed
            .as_ref()
            .is_some_and(|s| !exact.contains(s.key.as_str()))
    {
        return None;
    }

    // Reject stale index/open records and same-directory spelling aliases.
    // Work is independently bounded even if the workspace contains many
    // non-Go files. A non-inventoried Go buffer cannot affect the proof.
    let directory_folded = directory.to_ascii_lowercase();
    let mut key_bytes = 0usize;
    for path in index.entries.keys().chain(open.keys()) {
        key_bytes = key_bytes.checked_add(path.len())?;
        if key_bytes > MAX_INDEX_KEY_BYTES {
            return None;
        }
        if let Some((dir, base)) = path.rsplit_once('/') {
            if dir.to_lowercase() == directory_folded
                && base.to_ascii_lowercase().ends_with(".go")
                && !exact.contains(path.as_str())
            {
                return None;
            }
        }
    }
    Some(GoPackageProof { sources, closed })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn uri(path: &str) -> String {
        if cfg!(windows) {
            format!("file:///c:/project/{path}")
        } else {
            format!("file:///project/{path}")
        }
    }

    #[derive(Default)]
    struct Fixture {
        index: Index,
        open: HashMap<String, Source>,
    }

    impl Fixture {
        fn add(&mut self, path: &str, text: &str) {
            let source = Source::new(uri(path), Lang::Go, text.to_owned()).unwrap();
            self.index.put(&source);
            self.open.insert(source.key.clone(), source);
        }
        fn proof(&self, paths: &[&str]) -> Option<GoPackageProof<'_>> {
            let paths: Vec<_> = paths.iter().map(|p| uri(p)).collect();
            lexical_package(
                &self.index,
                &self.open,
                &self.open[&uri("a.go")],
                &paths,
                None,
            )
        }
    }

    #[test]
    fn complete_current_same_package_inventory() {
        let mut f = Fixture::default();
        f.add("a.go", "package main\nfunc f(){take(1)}");
        f.add("b.go", "package main\nfunc take(x bool) {}");
        f.add("c.go", "package main\nfunc other(){}");
        f.add("other/d.go", "package other\nfunc d(){}");
        let proof = f.proof(&["a.go", "b.go", "c.go"]).unwrap();
        assert!(proof.contains(&f.open[&uri("b.go")]));
        assert!(!proof.contains(&f.open[&uri("other/d.go")]));
        assert!(f.proof(&["a.go", "b.go"]).is_none()); // omitted inventory
        assert!(f.proof(&["a.go", "b.go", "c.go", "missing.go"]).is_none());
        assert!(f.proof(&["a.go", "b.go", "c.go", "b.go"]).is_none());
    }

    #[test]
    fn refuses_unknown_package_imports_directives_aliases_stale_and_unopened() {
        for text in [
            "package other\nfunc take(x bool) {}",
            "package main\nimport \"fmt\"\nfunc take(x bool) {}",
            "//go:build linux\npackage main\nfunc take(x bool) {}",
            "// +build linux\npackage main\nfunc take(x bool) {}",
            "package main\ntype bool int\nfunc take(x bool) {}",
        ] {
            let mut f = Fixture::default();
            f.add("a.go", "package main\nfunc f(){take(1)}");
            f.add("b.go", text);
            assert!(f.proof(&["a.go", "b.go"]).is_none(), "{text}");
        }
        let mut f = Fixture::default();
        f.add("a.go", "package main\nfunc f(){take(1)}");
        f.add("b.go", "package main\nfunc take(x bool) {}");
        f.open.remove(&uri("b.go"));
        assert!(f.proof(&["a.go", "b.go"]).is_none());
        f.add("b.go", "package main\nfunc take(x bool) {}");
        let stale = Source::new(
            uri("b.go"),
            Lang::Go,
            "package main\nfunc take(x int) {}".into(),
        )
        .unwrap();
        f.index.put(&stale);
        assert!(f.proof(&["a.go", "b.go"]).is_none());
        f.add("b.go", "package main\nfunc take(x bool) {}");
        f.add("B.go", "package main\nfunc other(){}");
        assert!(f.proof(&["a.go", "b.go", "B.go"]).is_none());
    }

    #[test]
    fn exact_single_snapshot_still_checks_whole_package() {
        let mut f = Fixture::default();
        f.add("a.go", "package main\nfunc f(){take(1)}");
        f.add("b.go", "package main\nfunc take(x bool) {}");
        f.add("c.go", "package main\nfunc other(){}");
        let paths = [uri("a.go"), uri("b.go"), uri("c.go")];
        let closed = f.open.remove(&uri("b.go")).unwrap();
        let proof = lexical_package(
            &f.index,
            &f.open,
            &f.open[&uri("a.go")],
            &paths,
            Some(closed),
        )
        .unwrap();
        assert!(proof.is_closed(&uri("b.go")));
        assert!(!proof.is_closed(&uri("a.go")));
        assert_eq!(proof.sources().count(), 3);
        assert_eq!(proof.source(&uri("b.go")).unwrap().key, uri("b.go"));
        let stale = Source::new(
            uri("b.go"),
            Lang::Go,
            "package main\nfunc take(x int) {}".into(),
        )
        .unwrap();
        assert!(lexical_package(
            &f.index,
            &f.open,
            &f.open[&uri("a.go")],
            &paths,
            Some(stale)
        )
        .is_none());
        let other = Source::new(
            uri("b.go"),
            Lang::Go,
            "package other\nfunc take(x bool) {}".into(),
        )
        .unwrap();
        assert!(lexical_package(
            &f.index,
            &f.open,
            &f.open[&uri("a.go")],
            &paths,
            Some(other)
        )
        .is_none());
        let exact = Source::new(
            uri("b.go"),
            Lang::Go,
            "package main\nfunc take(x bool) {}".into(),
        )
        .unwrap();
        f.open.remove(&uri("c.go"));
        assert!(lexical_package(
            &f.index,
            &f.open,
            &f.open[&uri("a.go")],
            &paths,
            Some(exact)
        )
        .is_none());
    }
    #[test]
    fn no_platform_test_hidden_or_unusual_go_names() {
        for name in [
            "a_linux.go",
            "a_test.go",
            "_main.go",
            ".hidden.go",
            "x.y.go",
            "other-file.go",
            "a.GO",
            "1.go",
        ] {
            assert!(!ordinary_go_key(&uri(name)), "{name}");
        }
        assert!(ordinary_go_key(&uri("File1.go")));
    }
}
