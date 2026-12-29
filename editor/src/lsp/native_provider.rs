//! Native LuaLS and clangd, pinned to exact publisher assets. No workspace
//! settings, package managers or shell invocations take part in installation.
use std::{
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
};

use super::{
    discover::ServerKind,
    managed::Failure,
    pinned_archive::{self, RangePin},
    process::Program,
    provision::{self, FilePin, Offer},
};

#[path = "native_assets.rs"]
mod assets;

struct Package {
    offer: Offer,
    directory: &'static str,
    executable: &'static str,
    files: &'static [FilePin],
    ranges: &'static [RangePin],
}

fn package(kind: ServerKind) -> Option<Package> {
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    use assets::{
        CLANG_LINUX_ASSETS as CLANG_ASSETS, CLANG_LINUX_FILES as CLANG_FILES,
        CLANG_LINUX_RANGES as CLANG_RANGES, LUA_LINUX_ASSETS as LUA_ASSETS,
        LUA_LINUX_FILES as LUA_FILES, LUA_LINUX_RANGES as LUA_RANGES,
    };
    #[cfg(all(
        target_os = "macos",
        any(target_arch = "x86_64", target_arch = "aarch64")
    ))]
    use assets::{
        CLANG_MAC_ASSETS as CLANG_ASSETS, CLANG_MAC_FILES as CLANG_FILES,
        CLANG_MAC_RANGES as CLANG_RANGES,
    };
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    use assets::{
        CLANG_WIN_ASSETS as CLANG_ASSETS, CLANG_WIN_FILES as CLANG_FILES,
        CLANG_WIN_RANGES as CLANG_RANGES, LUA_WIN_ASSETS as LUA_ASSETS, LUA_WIN_FILES as LUA_FILES,
        LUA_WIN_RANGES as LUA_RANGES,
    };
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    use assets::{
        LUA_MAC_ARM64_ASSETS as LUA_ASSETS, LUA_MAC_ARM64_FILES as LUA_FILES,
        LUA_MAC_ARM64_RANGES as LUA_RANGES,
    };
    #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
    use assets::{
        LUA_MAC_X64_ASSETS as LUA_ASSETS, LUA_MAC_X64_FILES as LUA_FILES,
        LUA_MAC_X64_RANGES as LUA_RANGES,
    };

    #[cfg(any(
        all(
            any(target_os = "windows", target_os = "linux"),
            target_arch = "x86_64"
        ),
        all(
            target_os = "macos",
            any(target_arch = "x86_64", target_arch = "aarch64")
        )
    ))]
    {
        match kind {
            ServerKind::Lua => Some(Package {
                offer: Offer {
                    id: "lua-language-server",
                    kinds: &[ServerKind::Lua],
                    name: "Lua Language Server",
                    publisher: "LuaLS",
                    version: "3.19.4",
                    release_page: "https://github.com/LuaLS/lua-language-server/releases/tag/3.19.4",
                    prerequisite: "Lua runtime optional for running programs",
                    assets: &LUA_ASSETS,
                },
                directory: "lua-language-server-3.19.4",
                executable: if cfg!(windows) {
                    "bin/lua-language-server.exe"
                } else {
                    "bin/lua-language-server"
                },
                files: LUA_FILES,
                ranges: LUA_RANGES,
            }),
            ServerKind::Clang => Some(Package {
                offer: Offer {
                    id: "clangd",
                    kinds: &[ServerKind::Clang],
                    name: "clangd",
                    publisher: "clangd / LLVM",
                    version: "23.1.0",
                    release_page: "https://github.com/clangd/clangd/releases/tag/23.1.0",
                    prerequisite: "C/C++ toolchain, SDK and compilation database for project-aware analysis",
                    assets: &CLANG_ASSETS,
                },
                directory: "clangd-23.1.0",
                executable: if cfg!(windows) {
                    "bin/clangd.exe"
                } else {
                    "bin/clangd"
                },
                files: CLANG_FILES,
                ranges: CLANG_RANGES,
            }),
            _ => None,
        }
    }
    #[cfg(not(any(
        all(
            any(target_os = "windows", target_os = "linux"),
            target_arch = "x86_64"
        ),
        all(
            target_os = "macos",
            any(target_arch = "x86_64", target_arch = "aarch64")
        )
    )))]
    {
        let _ = kind;
        None
    }
}

pub(super) fn offers() -> Vec<Offer> {
    [ServerKind::Lua, ServerKind::Clang]
        .into_iter()
        .filter_map(package)
        .map(|p| p.offer)
        .collect()
}

fn verify(p: &Package, root: &Path) -> Result<(), Failure> {
    provision::verify_tree(root, p.files)
}

pub(super) fn install(id: &str, stop: &AtomicBool) -> Result<(), Failure> {
    let p = [ServerKind::Lua, ServerKind::Clang]
        .into_iter()
        .filter_map(package)
        .find(|p| p.offer.id == id)
        .ok_or(Failure::Unsupported)?;
    provision::install_private(
        p.directory,
        stop,
        |root| verify(&p, root),
        |stage| {
            let asset = &p.offer.assets[0];
            let mut archive = tempfile::tempfile_in(stage).map_err(|_| Failure::Storage)?;
            provision::download_verified(asset, &mut archive, stop)?;
            if asset.name.ends_with(".zip") {
                pinned_archive::extract_zip(&mut archive, stage, p.files, p.ranges, stop)?;
            } else {
                pinned_archive::extract_targz(&mut archive, stage, p.files, p.ranges, stop)?;
            }
            Ok(())
        },
    )?;
    if p.offer.kinds == [ServerKind::Lua] {
        let dir = provision::private_dir(p.directory).ok_or(Failure::Storage)?;
        let meta = provision::private_state_dir("luals-3.19.4-meta")?;
        provision::private_state_dir("luals-3.19.4-logs")?;
        for source in dictionary_pins(&p)? {
            let pin = FilePin {
                relative: source
                    .relative
                    .strip_prefix("meta/")
                    .ok_or(Failure::Integrity)?,
                ..*source
            };
            if provision::verify_pinned_file(&meta, &pin).is_err() {
                // create_new refuses substitutions or existing modified files.
                let input =
                    std::fs::File::open(dir.join(source.relative)).map_err(|_| Failure::Storage)?;
                provision::write_pinned_file(&meta, &pin, input, stop)?;
            }
            provision::verify_pinned_file(&meta, &pin)?;
        }
    }
    Ok(())
}

fn dictionary_pins(p: &Package) -> Result<[&FilePin; 2], Failure> {
    let find = |name: &str| {
        p.files
            .iter()
            .find(|f| f.relative == name)
            .ok_or(Failure::Integrity)
    };
    Ok([
        find("meta/spell/dictionary.txt")?,
        find("meta/spell/lua_dict.txt")?,
    ])
}

fn launcher(kind: ServerKind, p: &Package, dir: PathBuf) -> Option<Program> {
    let mut args = Vec::new();
    if kind == ServerKind::Lua {
        let logs = provision::private_state_dir("luals-3.19.4-logs").ok()?;
        let meta = provision::private_state_dir("luals-3.19.4-meta").ok()?;
        for source in dictionary_pins(p).ok()? {
            let pin = FilePin {
                relative: source.relative.strip_prefix("meta/")?,
                ..*source
            };
            provision::verify_pinned_file(&meta, &pin).ok()?;
        }
        args.push(format!("--logpath={}", logs.to_str()?));
        args.push(format!("--metapath={}", meta.to_str()?));
    }
    Some(Program {
        program: dir.join(p.executable),
        args,
        env: Vec::new(),
    })
}

pub(super) fn program(kind: ServerKind) -> Option<Program> {
    let p = package(kind)?;
    let dir = provision::private_dir(p.directory)?;
    provision::fixed_file(&dir, p.executable)?;
    launcher(kind, &p, dir)
}

pub(super) fn validate_launch(kind: ServerKind, candidate: &Program) -> bool {
    let Some(expected) = program(kind) else { return false; };
    if expected.program != candidate.program || expected.args != candidate.args || expected.env != candidate.env {
        return false;
    }
    package(kind).is_some_and(|p| provision::private_dir(p.directory).is_some_and(|dir| verify(&p, &dir).is_ok()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{collections::BTreeSet, fs::File, io};

    #[test]
    fn native_offers_are_exact_and_complete() {
        for kind in [ServerKind::Lua, ServerKind::Clang] {
            let Some(p) = package(kind) else { continue };
            assert_eq!(p.offer.kinds, &[kind]);
            assert_eq!(p.offer.assets.len(), 1);
            assert_eq!(p.files.len(), p.ranges.len());
            assert!(
                p.files
                    .iter()
                    .any(|f| f.relative == p.executable && f.executable)
            );
            assert!(
                p.files
                    .iter()
                    .any(|f| f.relative.to_ascii_lowercase().starts_with("license"))
            );
            let mut names = BTreeSet::new();
            let mut previous_end = 0;
            for (pin, range) in p.files.iter().zip(p.ranges) {
                assert!(names.insert(pin.relative.to_ascii_lowercase()));
                assert_eq!(pin.sha256.len(), 64);
                assert!(range.offset >= previous_end);
                previous_end = range.offset.checked_add(range.packed_bytes).unwrap();
                if p.offer.assets[0].name.ends_with(".zip") {
                    assert!(previous_end <= p.offer.assets[0].bytes);
                } else {
                    assert!(!range.deflate);
                    assert_eq!(range.packed_bytes, pin.bytes);
                }
            }
            if kind == ServerKind::Lua {
                assert!(dictionary_pins(&p).is_ok());
            } else {
                assert!(
                    p.files.iter().any(|f| f.relative.starts_with("lib/clang/")
                        && f.relative.ends_with("stddef.h"))
                );
            }
        }
    }

    // Runs only with explicitly supplied, downloaded publisher archives.
    // Exactly the installer extraction and tree verifier, without network.
    #[test]
    #[ignore = "requires official pinned asset fixture directory"]
    fn native_extract_verified_fixture() {
        let Some(fixtures) = std::env::var_os("RUSTCODE_NATIVE_ASSETS_TEST_DIR") else {
            panic!("RUSTCODE_NATIVE_ASSETS_TEST_DIR required");
        };
        let stop = AtomicBool::new(false);
        for kind in [ServerKind::Lua, ServerKind::Clang] {
            let p = package(kind).unwrap();
            let asset = &p.offer.assets[0];
            let temp = tempfile::tempdir().unwrap();
            let stage = temp.path().join("stage");
            crate::update::ensure_managed_directory(&stage).unwrap();
            let path = PathBuf::from(&fixtures).join(asset.name);
            let mut archive = File::open(&path).unwrap();
            super::super::managed::verified_copy(
                &mut archive,
                io::sink(),
                asset.bytes,
                asset.sha256,
                &stop,
                Failure::Integrity,
            )
            .unwrap();
            let mut archive = File::open(path).unwrap();
            if asset.name.ends_with(".zip") {
                pinned_archive::extract_zip(&mut archive, &stage, p.files, p.ranges, &stop)
                    .unwrap();
            } else {
                pinned_archive::extract_targz(&mut archive, &stage, p.files, p.ranges, &stop)
                    .unwrap();
            }
            verify(&p, &stage).unwrap();
        }
    }
}
