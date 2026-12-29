//! Python, PHP, Ruby, Lua and shell scripts.
mod bash;
mod infer;
mod lua;
mod php;
mod python;
mod ruby;

use super::model::{Builder, File};
use crate::scan::Lang;

pub fn parse(lang: Lang, src: &str) -> File {
    match lang {
        Lang::Bash => bash::parse(src),
        Lang::Lua => lua::parse(src),
        Lang::Ruby => ruby::parse(src),
        Lang::Python => python::parse(src),
        Lang::Php => php::parse(src),
        _ => Builder::new(src, lang, Vec::new(), &[]).finish(),
    }
}
pub fn keywords(lang: Lang) -> &'static [&'static str] {
    match lang {
        Lang::Bash => bash::KEYWORDS,
        Lang::Lua => lua::KEYWORDS,
        Lang::Ruby => ruby::KEYWORDS,
        Lang::Python => python::KEYWORDS,
        Lang::Php => php::KEYWORDS,
        _ => &[],
    }
}
pub fn builtins(lang: Lang) -> &'static [&'static str] {
    match lang {
        Lang::Bash => bash::BUILTINS,
        Lang::Lua => lua::BUILTINS,
        Lang::Ruby => ruby::BUILTINS,
        Lang::Python => python::BUILTINS,
        Lang::Php => php::BUILTINS,
        _ => &[],
    }
}

#[cfg(test)]
mod tests {
    use crate::code::{
        analyze, builtins, language_of, model::Tk, resolve::member_op, testing::outline,
    };

    /// `RX_FILE=path cargo test show_outline -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn show_outline() {
        let path = std::env::var("RX_FILE").unwrap();
        let src = std::fs::read_to_string(&path).unwrap();
        let lang = language_of(std::path::Path::new(&path)).unwrap();
        for line in outline(lang, &src) {
            println!("{line}");
        }
    }

    /// `RX_CORPUS=dir RX_EXT=py cargo test unresolved -- --ignored --nocapture`
    /// lists plain names that are declared nowhere in their file. In real code
    /// most of them are globals; the others point at declarations we miss.
    #[test]
    #[ignore]
    fn unresolved_names() {
        let mut dirs = vec![std::path::PathBuf::from(
            std::env::var("RX_CORPUS").unwrap(),
        )];
        let wanted = std::env::var("RX_EXT").unwrap();
        let (mut all, mut missing) = (0, 0);
        while let Some(dir) = dirs.pop() {
            for item in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                let path = item.path();
                if path.is_dir() {
                    dirs.push(path);
                    continue;
                }
                let Some(lang) = language_of(&path) else {
                    continue;
                };
                if path.extension().and_then(|e| e.to_str()) != Some(&wanted) {
                    continue;
                }
                let Ok(src) = std::fs::read_to_string(&path) else {
                    continue;
                };
                let f = analyze(lang, &src).unwrap();
                for (i, t) in f.tokens.iter().enumerate() {
                    let text = f.text(&src, i);
                    let member = i > 0
                        && f.tokens[i - 1].kind == Tk::Op
                        && member_op(lang, f.text(&src, i - 1));
                    if t.kind != Tk::Ident
                        || super::keywords(lang).contains(&text)
                        || member
                        || f.roles.contains_key(&(i as u32))
                        || f.aliased.contains_key(&(i as u32))
                        || f.declaration(i).is_some()
                    {
                        continue;
                    }
                    all += 1;
                    let bare = crate::code::model::bare(lang, text);
                    let known = f.lookup(bare, f.scope_of[i], t.start, |_| true).is_some();
                    if !known && f.globs.is_empty() && !builtins(lang).contains(&text) {
                        missing += 1;
                        let line = src[..t.start as usize].matches('\n').count() + 1;
                        println!("UNRESOLVED {text} {}:{line}", path.display());
                    }
                }
            }
        }
        println!("{missing} of {all} names unresolved");
    }

    /// `RX_CORPUS=dir RX_FILE=name cargo test show_links -- --ignored
    /// --nocapture` shows where the names of one file lead within a directory.
    #[test]
    #[ignore]
    fn show_links() {
        use crate::code::{
            features::Code,
            index::{path_to_uri, Source},
            resolve::Resolver,
        };
        let mut dirs = vec![std::path::PathBuf::from(
            std::env::var("RX_CORPUS").unwrap(),
        )];
        let wanted = std::env::var("RX_FILE").unwrap();
        let mut code = Code::default();
        let mut uris = Vec::new();
        while let Some(dir) = dirs.pop() {
            for item in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                let path = item.path();
                if path.is_dir() {
                    dirs.push(path);
                } else if let Some(lang) = language_of(&path) {
                    if let Ok(src) = std::fs::read_to_string(&path) {
                        let Some(uri) = path_to_uri(&path) else {
                            continue;
                        };
                        if uri.ends_with(&wanted) {
                            uris.push(uri.clone());
                        }
                        code.update(&uri, lang, src);
                    }
                }
            }
        }
        let index = code.shared.lock();
        for uri in uris {
            let s: &Source = code.source(&uri).unwrap();
            let r = Resolver::new(&index, s);
            for (i, line) in s.text.lines().enumerate() {
                println!("{:4} {line}", i + 1);
                let mut out = String::new();
                for (k, t) in s.file.tokens.iter().enumerate() {
                    if t.kind != Tk::Ident || s.lines.position(&s.text, t.start).0 != i as u32 {
                        continue;
                    }
                    if s.file.declaration(k).is_some() {
                        continue;
                    }
                    let found = r.resolve(k);
                    let mut to: Vec<String> = found
                        .defs
                        .iter()
                        .take(3)
                        .map(|d| {
                            let file = match d.key == s.key {
                                true => "",
                                false => d.key.rsplit('/').next().unwrap_or(""),
                            };
                            let owner = d.symbol.as_ref().map_or("", |s| &s.container);
                            format!("{file}:{} {owner}", d.range[0] + 1)
                        })
                        .collect();
                    if found.defs.len() > 3 {
                        to.push(format!("+{}", found.defs.len() - 3));
                    }
                    if !to.is_empty() {
                        let sure = if found.certain { "" } else { "?" };
                        out += &format!("  {}{sure}={}", s.file.text(&s.text, k), to.join(","));
                    }
                }
                if !out.is_empty() {
                    println!("     >>{out}");
                }
            }
        }
    }
}
