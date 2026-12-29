//! Helpers for the parsers' tests. In sources, `§` stands right before the
//! identifier under the cursor and `¤` before each expected target.
use super::{features::Code, index::key, language_of};
use crate::scan::Lang;
use serde_json::{json, Value};
use std::path::Path;

pub struct Project {
    pub code: Code,
    files: Vec<(String, String)>,
    cursor: Option<(usize, u32)>,
    targets: Vec<(usize, u32)>,
}

fn offset_to_position(text: &str, offset: u32) -> Value {
    let before = &text[..offset as usize];
    let line = before.matches('\n').count();
    let start = before.rfind('\n').map_or(0, |n| n + 1);
    json!({"line":line,"character":before[start..].encode_utf16().count()})
}

impl Project {
    /// Files by name; the extension selects the language.
    pub fn new(files: &[(&str, &str)]) -> Self {
        let mut p = Self {
            code: Code::default(),
            files: Vec::new(),
            cursor: None,
            targets: Vec::new(),
        };
        for (n, (name, marked)) in files.iter().enumerate() {
            let mut text = String::new();
            for c in marked.chars() {
                match c {
                    '§' => p.cursor = Some((n, text.len() as u32)),
                    '¤' => p.targets.push((n, text.len() as u32)),
                    c => text.push(c),
                }
            }
            let uri = format!("file:///w/{name}");
            let lang = language_of(Path::new(name)).unwrap();
            p.code.update(&uri, lang, text.clone());
            p.files.push((uri, text));
        }
        p
    }
    /// Send a request with the cursor's position.
    pub fn ask(&self, method: &str, extra: Value) -> Result<Value, (i32, String)> {
        let (n, offset) = self.cursor.expect("no § in the sources");
        let (uri, text) = &self.files[n];
        let mut params = json!({
            "textDocument":{"uri":uri},"position":offset_to_position(text, offset)
        });
        for (k, v) in extra.as_object().into_iter().flatten() {
            params[k] = v.clone();
        }
        if method == "hover" {
            return Ok(self.code.hover(&params).unwrap_or_default());
        }
        self.code
            .request(&format!("textDocument/{method}"), &params)
            .unwrap()
    }
    fn expected(&self) -> Vec<String> {
        let mut out: Vec<String> = self
            .targets
            .iter()
            .map(|&(n, o)| {
                let (uri, text) = &self.files[n];
                format!("{} {}", key(uri), offset_to_position(text, o))
            })
            .collect();
        out.sort();
        out
    }
    fn places(answer: &Value) -> Vec<String> {
        let mut out: Vec<String> = answer
            .as_array()
            .into_iter()
            .flatten()
            .map(|l| {
                let uri = key(l["uri"].as_str().unwrap());
                format!("{uri} {}", l["range"]["start"])
            })
            .collect();
        out.sort();
        out
    }
    /// All files after renaming what is under the cursor.
    pub fn rename(&self, new: &str) -> Result<Vec<String>, String> {
        let answer = self
            .ask("rename", json!({"newName":new}))
            .map_err(|e| e.1)?;
        Ok(self
            .files
            .iter()
            .map(|(uri, text)| {
                let mut edits: Vec<(usize, usize, String)> = answer["changes"][uri]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|e| {
                        let at = |p: &Value| {
                            let lines: Vec<&str> = text.split('\n').collect();
                            let line = p["line"].as_u64().unwrap() as usize;
                            let before: usize = lines[..line].iter().map(|l| l.len() + 1).sum();
                            let units = p["character"].as_u64().unwrap() as usize;
                            let mut left = units;
                            let mut bytes = 0;
                            for c in lines[line].chars() {
                                if left == 0 {
                                    break;
                                }
                                left -= c.len_utf16();
                                bytes += c.len_utf8();
                            }
                            before + bytes
                        };
                        (
                            at(&e["range"]["start"]),
                            at(&e["range"]["end"]),
                            e["newText"].as_str().unwrap().to_owned(),
                        )
                    })
                    .collect();
                edits.sort();
                let mut out = text.clone();
                for (a, b, new) in edits.into_iter().rev() {
                    out.replace_range(a..b, &new);
                }
                out
            })
            .collect())
    }
    pub fn labels(&self) -> Vec<String> {
        let answer = self.ask("completion", json!({})).unwrap();
        answer["items"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|i| i["label"].as_str().unwrap().to_owned())
            .collect()
    }
}

/// The definition of `§name` is exactly the set of `¤` marks.
#[track_caller]
pub fn goto(files: &[(&str, &str)]) {
    let p = Project::new(files);
    let answer = p.ask("definition", json!({})).unwrap();
    assert_eq!(Project::places(&answer), p.expected(), "{files:#?}");
}

/// The references to `§name`, declaration included, are the `¤` marks.
#[track_caller]
pub fn refs(files: &[(&str, &str)]) {
    let p = Project::new(files);
    let answer = p.ask("references", json!({})).unwrap();
    assert_eq!(Project::places(&answer), p.expected(), "{files:#?}");
}

/// Declarations in source order: `Kind container.name: type`.
pub fn outline(lang: Lang, src: &str) -> Vec<String> {
    let f = super::analyze(lang, src).unwrap();
    let mut list: Vec<_> = f.symbols.iter().collect();
    list.sort_by_key(|s| s.at);
    list.iter()
        .map(|s| {
            let dot = if s.container.is_empty() { "" } else { "." };
            let ty = if s.ty.is_empty() {
                String::new()
            } else {
                format!(": {}", s.ty)
            };
            format!("{:?} {}{dot}{}{ty}", s.kind, s.container, s.name)
        })
        .collect()
}

/// Properties that must hold for any input, however broken. Every parser
/// should pass this on all prefixes of its samples.
#[track_caller]
pub fn sound(lang: Lang, src: &str) {
    let f = super::analyze(lang, src).unwrap();
    let mut last = 0;
    for t in &f.tokens {
        assert!(last <= t.start && t.start < t.end, "tokens overlap: {t:?}");
        assert!(src.get(t.start as usize..t.end as usize).is_some());
        last = t.end;
    }
    let n = src.len() as u32;
    for s in &f.symbols {
        assert!(s.full.0 <= s.at.0 && s.at.1 <= s.full.1, "{s:?}");
        assert!(s.at.0 < s.at.1 && s.full.1 <= n, "{s:?}");
        assert!(s.head.0 <= s.head.1 && s.head.1 <= n, "{s:?}");
        assert!(s.args.is_none_or(|a| a.0 <= a.1 && a.1 <= n), "{s:?}");
        assert!(src.get(s.head.0 as usize..s.head.1 as usize).is_some());
        assert!((s.scope as usize) < f.scopes.len());
    }
    for (i, c) in f.scopes.iter().enumerate().skip(1) {
        let parent = &f.scopes[c.parent as usize];
        assert!((c.parent as usize) < i, "{c:?}");
        assert!(
            parent.span.0 <= c.span.0 && c.span.1 <= parent.span.1,
            "{c:?} outside {parent:?}"
        );
    }
}

/// `sound` on every prefix, and with every line removed in turn.
#[track_caller]
pub fn robust(lang: Lang, src: &str) {
    for (i, _) in src.char_indices() {
        sound(lang, &src[..i]);
    }
    let lines: Vec<&str> = src.lines().collect();
    for skip in 0..lines.len() {
        let mut rest = lines.clone();
        rest.remove(skip);
        sound(lang, &rest.join("\n"));
    }
}

#[track_caller]
pub fn no_errors(lang: Lang, src: &str) {
    let f = super::analyze(lang, src).unwrap();
    let shown: Vec<_> = f
        .errors
        .iter()
        .map(|(s, m)| (&src[..s.0 as usize].matches('\n').count() + 1, m))
        .collect();
    assert!(shown.is_empty(), "{shown:?}");
}

/// Run the parser over real code: `RX_CORPUS=dir RX_EXT=rs,go cargo test
/// --release corpus -- --ignored --nocapture`. Reports files that break the
/// invariants, have bracket errors, or take long.
#[test]
#[ignore]
fn corpus() {
    let Ok(root) = std::env::var("RX_CORPUS") else {
        return;
    };
    let wanted = std::env::var("RX_EXT").unwrap_or_default();
    let mut dirs = vec![std::path::PathBuf::from(root)];
    let (mut files, mut bytes, mut symbols, mut bad) = (0, 0, 0, 0);
    let mut spent = std::time::Duration::ZERO;
    while let Some(dir) = dirs.pop() {
        for item in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = item.path();
            if path.is_dir() {
                dirs.push(path);
                continue;
            }
            let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
            let Some(lang) = language_of(&path).filter(|_| wanted.split(',').any(|w| w == ext))
            else {
                continue;
            };
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            if text.len() > super::index::MAX_CODE {
                continue;
            }
            files += 1;
            bytes += text.len();
            let start = std::time::Instant::now();
            let result = std::panic::catch_unwind(|| {
                let f = super::analyze(lang, &text).unwrap();
                (f.symbols.len(), f.errors.first().cloned())
            });
            let took = start.elapsed();
            spent += took;
            match result {
                Ok((n, error)) => {
                    symbols += n;
                    if let Some((at, message)) = error {
                        bad += 1;
                        let line = text[..at.0 as usize].matches('\n').count() + 1;
                        println!("BRACKETS {}:{line} {message}", path.display());
                    }
                    if std::panic::catch_unwind(|| sound(lang, &text)).is_err() {
                        println!("UNSOUND {}", path.display());
                    }
                }
                Err(_) => println!("PANIC {}", path.display()),
            }
            if took.as_millis() > 50 + text.len() as u128 / 5000 {
                println!("SLOW {took:?} {} bytes {}", text.len(), path.display());
            }
        }
    }
    println!(
        "{files} files, {bytes} bytes, {symbols} symbols, {bad} with bracket errors, {spent:?}"
    );
}
