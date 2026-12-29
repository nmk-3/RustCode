//! PHPantom, an MIT-licensed native PHP LSP distributed as a single
//! executable. Native Windows support does not require PHP, POSIX or WSL.
//! It is only launched in an explicitly trusted workspace; upstream can
//! invoke project-configured analyzers/formatters in such workspaces.
use std::{fs, io, sync::atomic::AtomicBool};

use super::{
    discover::ServerKind,
    managed::{self, Failure},
    pinned_archive::{self, RangePin},
    process::Program,
    provision::{self, AssetInfo, FilePin, Offer},
};

#[cfg(any(
    all(
        any(target_os = "linux", target_os = "windows"),
        target_arch = "x86_64"
    ),
    all(
        target_os = "macos",
        any(target_arch = "x86_64", target_arch = "aarch64")
    )
))]
#[path = "phpantom_pins.rs"]
mod pins;

const ID: &str = "phpantom-1.1.0";
const STATE: &str = "phpantom-1.1.0-state";

type Package = (
    &'static [AssetInfo],
    &'static [FilePin],
    &'static [RangePin],
);

fn package() -> Option<Package> {
    #[cfg(any(
        all(
            any(target_os = "linux", target_os = "windows"),
            target_arch = "x86_64"
        ),
        all(
            target_os = "macos",
            any(target_arch = "x86_64", target_arch = "aarch64")
        )
    ))]
    {
        Some((pins::ASSETS, pins::FILES, pins::RANGES))
    }
    #[cfg(not(any(
        all(
            any(target_os = "linux", target_os = "windows"),
            target_arch = "x86_64"
        ),
        all(
            target_os = "macos",
            any(target_arch = "x86_64", target_arch = "aarch64")
        )
    )))]
    {
        None
    }
}

pub(super) fn offers() -> Vec<Offer> {
    package().map(|(assets, _, _)| Offer {
        id: ID,
        kinds: &[ServerKind::Php],
        name: "PHPantom",
        publisher: "PHPantom-dev",
        version: "1.1.0",
        release_page: "https://github.com/PHPantom-dev/phpantom_lsp/releases/tag/1.1.0",
        prerequisite: "No PHP runtime required for language analysis; workspace-configured external tools may need PHP",
        assets,
    }).into_iter().collect()
}

pub(super) fn install(id: &str, stop: &AtomicBool) -> Result<(), Failure> {
    if id != ID {
        return Err(Failure::Unsupported);
    }
    let (assets, files, ranges) = package().ok_or(Failure::Unsupported)?;
    provision::install_private(
        ID,
        stop,
        |root| provision::verify_tree(root, files),
        |root| {
            let mut archive = tempfile::tempfile_in(root).map_err(|_| Failure::Storage)?;
            provision::download_verified(&assets[0], &mut archive, stop)?;
            if assets[0].name.ends_with(".zip") {
                pinned_archive::extract_zip(&mut archive, root, files, ranges, stop)
            } else {
                pinned_archive::extract_targz(&mut archive, root, files, ranges, stop)
            }
        },
    )?;
    provision::private_state_dir(STATE)?;
    Ok(())
}

pub(super) fn present(kind: ServerKind) -> bool {
    kind == ServerKind::Php
        && package().is_some()
        && managed::root(false).ok().is_some_and(|base| {
            !fs::symlink_metadata(base.join(ID)).is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
        })
}

pub(super) fn program(kind: ServerKind) -> Option<Program> {
    if kind != ServerKind::Php {
        return None;
    }
    let (_, files, _) = package()?;
    let dir = provision::private_dir(ID)?;
    // Fast discovery validates the fixed executable path; full SHA is checked
    // at spawn in validate_launch (not on every UI update).
    let exe = provision::fixed_file(&dir, files[0].relative)?;
    let state = provision::private_state_dir(STATE).ok()?;
    let env = if cfg!(windows) {
        vec![
            ("APPDATA".into(), state.clone().into_os_string()),
            ("LOCALAPPDATA".into(), state.into_os_string()),
        ]
    } else {
        vec![
            ("XDG_CONFIG_HOME".into(), state.clone().into_os_string()),
            ("XDG_CACHE_HOME".into(), state.into_os_string()),
        ]
    };
    Some(Program {
        program: exe,
        args: vec!["--stdio".into()],
        env,
    })
}

pub(super) fn validate_launch(kind: ServerKind, p: &Program) -> bool {
    let Some(expected) = program(kind) else {
        return false;
    };
    expected.program == p.program
        && expected.args == p.args
        && expected.env == p.env
        && package().is_some_and(|(_, files, _)| {
            provision::private_dir(ID)
                .is_some_and(|root| provision::verify_tree(&root, files).is_ok())
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn phpantom_exact_native_offer() {
        let Some((assets, files, ranges)) = package() else {
            return;
        };
        let o = offers();
        assert_eq!(o.len(), 1);
        assert_eq!(o[0].kinds, &[ServerKind::Php]);
        assert_eq!(assets.len(), 1);
        assert_eq!(files.len(), 1);
        assert_eq!(ranges.len(), 1);
        assert!(files[0].executable);
        assert_eq!(files[0].sha256.len(), 64);
        assert_eq!(assets[0].sha256.len(), 64);
        assert!(files[0].bytes > assets[0].bytes);
        assert!(ranges[0].offset > 0);
        assert_eq!(files[0].relative.ends_with(".exe"), cfg!(windows));
    }
}
