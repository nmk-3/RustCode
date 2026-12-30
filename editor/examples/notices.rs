//! 配布用のライセンス一覧。ソースの絶対パスは出力しない。
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
use std::path::Path;
use std::process::Command;

fn cargo(args: &[&str]) -> String {
    let output = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()))
        .args(args)
        .args(["--locked", "--color", "never"])
        .output()
        .expect("cargo");
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8(output.stdout).expect("cargo output")
}

fn main() {
    let destination = std::env::args_os().nth(1).expect("output file");
    let platform = std::env::args_os().nth(2);
    let (target, platform_name) = match platform.as_deref().map(|arg| arg.to_str().expect("UTF-8 target triple")) {
        None | Some("x86_64-pc-windows-msvc") => ("x86_64-pc-windows-msvc", "Windows x64"),
        Some("x86_64-unknown-linux-gnu") => ("x86_64-unknown-linux-gnu", "Linux x86_64"),
        Some("aarch64-apple-darwin") => ("aarch64-apple-darwin", "macOS Apple Silicon"),
        Some("x86_64-apple-darwin") => ("x86_64-apple-darwin", "macOS Intel"),
        Some(other) => panic!("Unsupported notices target: {other}"),
    };
    // Cargo.lock には他の OS 専用のクレートもあるので、実際の依存ツリーと照合する。
    let tree = cargo(&["tree", "--target", target, "--edges", "normal", "--prefix", "none"]);
    let mut required: BTreeSet<_> = tree
        .lines()
        .map(|line| {
            let mut parts = line.split_whitespace();
            (parts.next().unwrap(), parts.next().unwrap().trim_start_matches('v'))
        })
        .collect();
    let json = cargo(&["metadata", "--format-version", "1", "--filter-platform", target]);
    let metadata: serde_json::Value = serde_json::from_str(&json).expect("cargo metadata");
    let mut listing = format!("Third-party notices for RustCode ({platform_name})\n\n");
    listing.push_str("Package versions, declared licenses and links to the corresponding source code\n\n");
    // 同じ本文は一度だけ載せ、対象のパッケージを列挙する。
    let mut texts: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for package in metadata["packages"].as_array().unwrap() {
        let name = package["name"].as_str().unwrap();
        let version = package["version"].as_str().unwrap();
        if !required.remove(&(name, version)) || name == env!("CARGO_PKG_NAME") {
            continue;
        }
        let license = package["license"].as_str().unwrap_or("See license text below");
        let vendor_dir = match name {
            "vt100" => Some("vt100"),
            "epaint" => Some("epaint-0.38.1"),
            "egui" => Some("egui-0.38.1"),
            "egui-winit" => Some("egui-winit-0.38.1"),
            _ => None,
        };
        if name == "rx-lsp" && package["source"].is_null() {
            writeln!(listing, "{name} {version} (bundled; stdio library adapter) | {license} | https://github.com/nmk-3/rx-lsp/ | exact vendored source: https://github.com/nmk-3/RustCode/tree/main/editor/vendor/rx-lsp (reviewed Stage31; source pins in SOURCE-SHA256SUMS)").unwrap();
        } else if let Some(dir) = vendor_dir.filter(|_| package["source"].is_null()) {
            writeln!(listing, "{name} {version} (locally modified) | {license} | https://github.com/nmk-3/RustCode/tree/main/editor/vendor/{dir} | upstream https://crates.io/crates/{name}/{version}").unwrap();
        } else {
            writeln!(listing, "{name} {version} | {license} | https://crates.io/crates/{name}/{version}").unwrap();
        }
        let dir = Path::new(package["manifest_path"].as_str().unwrap()).parent().unwrap();
        let mut files: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| {
                let file = path.file_name().unwrap().to_string_lossy().to_ascii_uppercase();
                path.is_file()
                    && ["LICENSE", "LICENCE", "NOTICE", "COPYRIGHT", "COPYING", "UNLICENSE"]
                        .iter()
                        .any(|prefix| file.starts_with(prefix))
            })
            .collect();
        if name == "epaint_default_fonts" {
            files.extend(
                std::fs::read_dir(dir.join("fonts"))
                    .unwrap()
                    .map(|e| e.unwrap().path())
                    .filter(|path| path.extension().is_some_and(|ext| ext == "txt")),
            );
        }
        if name == "aws-lc-sys" {
            files.push(dir.join("aws-lc/LICENSE"));
        }
        files.sort();
        for file in files {
            let text = std::fs::read_to_string(&file).unwrap_or_else(|e| panic!("{}: {e}", file.display()));
            let relative = file.strip_prefix(dir).unwrap().to_string_lossy().replace('\\', "/");
            texts.entry(text.trim().to_owned()).or_default().push(format!("{name} {version} / {relative}"));
        }
    }
    assert!(required.is_empty(), "Missing package metadata: {required:?}");
    listing.push_str("\nEmbedded syntax definitions and themes\n");
    writeln!(listing, "{}", two_face::acknowledgement::url()).unwrap();
    let data = two_face::acknowledgement::listing();
    for item in data.for_syntaxes().iter().chain(data.for_themes()) {
        texts.entry(item.text.trim().to_owned()).or_default().push(format!("two-face / {}", item.rel_path.display()));
    }
    listing.push_str("\nEmbedded language and file-type logos\n");
    listing.push_str(include_str!("../assets/language-icons/NOTICE.txt"));
    listing.push_str("\nEmbedded open-source fonts\n");
    listing.push_str(include_str!("../assets/fonts/NOTICE.txt"));
    for (label, license) in [
        ("Microsoft Selawik 1.01 / Selawik-LICENSE.txt", include_str!("../assets/fonts/Selawik-LICENSE.txt")),
        ("Microsoft Cascadia Code v2407.24 / Cascadia-LICENSE.txt", include_str!("../assets/fonts/Cascadia-LICENSE.txt")),
    ] {
        texts.entry(license.trim().to_owned()).or_default().push(label.into());
    }
    listing.push_str("\nLicense texts and notices included with the packages\n");
    for (text, sources) in texts {
        write!(
            listing,
            "\n----------------------------------------------------------------------\n{}\n\n{text}\n",
            sources.join("\n")
        )
        .unwrap();
    }
    std::fs::write(destination, listing).expect("write notices");
}
