//! C, C++, Java and C#.
mod common;
mod cpp;
mod csharp;
mod java;
mod managed;

use super::model::File;
use crate::scan::Lang;

pub fn parse(lang: Lang, src: &str) -> File {
    match lang {
        Lang::Java => java::parse(src),
        Lang::CSharp => csharp::parse(src),
        _ => cpp::parse(lang, src),
    }
}
pub fn keywords(lang: Lang) -> &'static [&'static str] {
    match lang {
        Lang::Java => java::KEYWORDS,
        Lang::CSharp => csharp::KEYWORDS,
        Lang::C => cpp::C_KEYWORDS,
        _ => cpp::KEYWORDS,
    }
}
pub fn builtins(lang: Lang) -> &'static [&'static str] {
    match lang {
        Lang::Java => java::BUILTINS,
        Lang::CSharp => csharp::BUILTINS,
        Lang::C => cpp::C_BUILTINS,
        _ => cpp::BUILTINS,
    }
}

#[cfg(test)]
mod tests {
    /// Print every n-th declaration under a directory, for reading.
    #[test]
    #[ignore]
    fn survey() {
        let var = |n: &str| std::env::var(n).unwrap_or_default();
        let every: usize = var("RX_EVERY").parse().unwrap_or(1000);
        let (only, wanted) = (var("RX_KIND"), var("RX_EXT"));
        let mut dirs = vec![std::path::PathBuf::from(var("RX_CORPUS"))];
        let mut n = 0;
        while let Some(dir) = dirs.pop() {
            for item in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                let path = item.path();
                if path.is_dir() {
                    dirs.push(path);
                    continue;
                }
                let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
                let Ok(text) = std::fs::read_to_string(&path) else {
                    continue;
                };
                if !wanted.split(',').any(|w| w == ext) || text.len() > 1024 * 1024 {
                    continue;
                }
                let lang = crate::code::language_of(&path).unwrap();
                let f = crate::code::analyze(lang, &text).unwrap();
                for s in &f.symbols {
                    if !only.is_empty() && !only.split(',').any(|k| k == format!("{:?}", s.kind)) {
                        continue;
                    }
                    n += 1;
                    if n % every != 0 {
                        continue;
                    }
                    let line = text[..s.at.0 as usize].matches('\n').count() + 1;
                    let head = text[s.head.0 as usize..s.head.1 as usize].split_whitespace();
                    let head: String = head
                        .collect::<Vec<_>>()
                        .join(" ")
                        .chars()
                        .take(110)
                        .collect();
                    let file = path.file_name().unwrap().to_string_lossy();
                    println!(
                        "{file}:{line}\t{:?} {}.{}: {}\t| {head}",
                        s.kind, s.container, s.name, s.ty
                    );
                }
            }
        }
    }

    /// Print the outline of a file: `RX_FILE=path cargo test dump -- --ignored`.
    #[test]
    #[ignore]
    fn dump() {
        let path = std::env::var("RX_FILE").unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        let lang = crate::code::language_of(path.as_ref()).unwrap();
        let start = std::time::Instant::now();
        let f = crate::code::analyze(lang, &text).unwrap();
        println!("TIME {:?} {}", start.elapsed(), text.len());
        let mut list: Vec<_> = f.symbols.iter().collect();
        list.sort_by_key(|s| s.at);
        for s in list {
            let line = text[..s.at.0 as usize].matches('\n').count() + 1;
            let head = &text[s.head.0 as usize..s.head.1 as usize];
            let head = head.split_whitespace().collect::<Vec<_>>().join(" ");
            let head: String = head.chars().take(90).collect();
            println!(
                "{line}\t{:?} {}.{}: {}{:?}{}\t| {head}",
                s.kind,
                s.container,
                s.name,
                s.ty,
                s.bases,
                if s.private { " private" } else { "" }
            );
        }
        println!("{:?}", f.errors);
    }
}
