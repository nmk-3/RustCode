//! App-owned exact Ruby interpreter. Linux and Windows static release pins,
//! Mac target-native CI-generated exact pins. Ordinary builds do not advertise unpublished data.
use super::{managed::Failure, provision::AssetInfo};
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
};

include!(concat!(env!("OUT_DIR"), "/ruby_release_gate.rs"));

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
pub(super) const ASSET: AssetInfo = AssetInfo {
    name: "RustCode-Ruby-3.4.13-windows-x86_64.zip",
    url: match RUBY_COMPANION_URL {
        Some(url) => url,
        None => "",
    },
    bytes: 13_990_976,
    sha256: "2b1bd11b0dcab44ac0cbd06d14bc573e6c30d6151b319b03cad3e5126c731d49",
};
#[cfg(all(
    target_os = "macos",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
pub(super) const ASSET: AssetInfo = AssetInfo {
    name: if cfg!(target_arch = "aarch64") {
        "RustCode-Ruby-3.4.13-macos-arm64.tar.gz"
    } else {
        "RustCode-Ruby-3.4.13-macos-x86_64.tar.gz"
    },
    url: match RUBY_COMPANION_URL {
        Some(url) => url,
        None => "",
    },
    bytes: mac_pins::BYTES,
    sha256: mac_pins::SHA256,
};
#[cfg(not(any(
    all(target_os = "windows", target_arch = "x86_64"),
    all(
        target_os = "macos",
        any(target_arch = "x86_64", target_arch = "aarch64")
    )
)))]
pub(super) const ASSET: AssetInfo = AssetInfo {
    name: "RustCode-Ruby-3.4.13-linux-x86_64.tar.gz",
    url: match RUBY_COMPANION_URL {
        Some(url) => url,
        None => "",
    },
    bytes: 41_557_666,
    sha256: "e6369ce0913e27ef42196adb3d5e2505ad1a2b4bf34d2af9643f6be11d75d6db",
};

pub(super) fn active() -> bool {
    supported() && RUBY_COMPANION_URL.is_some()
}
fn supported() -> bool {
    cfg!(all(
        any(target_os = "linux", target_os = "windows"),
        target_arch = "x86_64"
    )) || (cfg!(all(
        target_os = "macos",
        any(target_arch = "x86_64", target_arch = "aarch64")
    )) && RUBY_COMPANION_URL.is_some())
}

pub(super) struct Runtime {
    pub binary: PathBuf,
    pub root: PathBuf,
    pub gem_dir: PathBuf,
    pub env: Vec<(String, OsString)>,
}

pub(super) fn present() -> bool {
    // The Windows runtime is not a validated installed provider in an
    // ordinary build lacking the exact hosted native proof gate.
    (!cfg!(windows) || active())
        && supported()
        && super::managed::root(false).ok().is_some_and(|base| {
            !std::fs::symlink_metadata(base.join("ruby-runtime-3.4.13"))
                .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
        })
}

pub(super) fn program() -> Option<Runtime> {
    if !supported() {
        return None;
    }
    let root = super::text::normalize(&super::provision::private_dir("ruby-runtime-3.4.13")?);
    // ':' is a dynamic-loader path separator; never treat a user-selected
    // storage path as more than one search directory.
    if !cfg!(windows) && root.to_str()?.contains(':') {
        return None;
    }
    let binary = super::provision::fixed_file(
        &root,
        if cfg!(windows) {
            "bin/ruby.exe"
        } else {
            "bin/ruby"
        },
    )?;
    let gem_dir = root.join("lib/ruby/gems/3.4.0");
    let state = super::provision::private_state_dir("ruby-runtime-3.4.13-state").ok()?;
    let env = if cfg!(windows) {
        vec![
            ("HOME".into(), state.clone().into_os_string()),
            ("USERPROFILE".into(), state.clone().into_os_string()),
            ("APPDATA".into(), state.clone().into_os_string()),
            ("LOCALAPPDATA".into(), state.clone().into_os_string()),
            ("TEMP".into(), state.clone().into_os_string()),
            ("TMP".into(), state.into_os_string()),
            ("OPENSSL_CONF".into(), "NUL".into()),
            (
                "OPENSSL_MODULES".into(),
                root.join("lib/ruby/3.4.0/lib/ossl-modules")
                    .into_os_string(),
            ),
            (
                "SSL_CERT_FILE".into(),
                root.join("lib/ruby/3.4.0/etc/ssl/cert.pem")
                    .into_os_string(),
            ),
        ]
    } else if cfg!(target_os = "macos") {
        vec![
            ("HOME".into(), state.clone().into_os_string()),
            ("TMPDIR".into(), state.clone().into_os_string()),
            (
                "XDG_CONFIG_HOME".into(),
                state.join("config").into_os_string(),
            ),
            (
                "XDG_CACHE_HOME".into(),
                state.join("cache").into_os_string(),
            ),
            ("XDG_DATA_HOME".into(), state.join("data").into_os_string()),
            ("XDG_STATE_HOME".into(), state.clone().into_os_string()),
            (
                "BUNDLE_USER_HOME".into(),
                state.join("bundle").into_os_string(),
            ),
            (
                "BUNDLE_USER_CACHE".into(),
                state.join("bundle/cache").into_os_string(),
            ),
        ]
    } else {
        vec![
            ("LD_LIBRARY_PATH".into(), root.join("lib").into_os_string()),
            ("OPENSSL_CONF".into(), "/dev/null".into()),
            ("HOME".into(), state.clone().into_os_string()),
            ("XDG_CONFIG_HOME".into(), state.clone().into_os_string()),
            ("XDG_CACHE_HOME".into(), state.clone().into_os_string()),
            ("XDG_DATA_HOME".into(), state.clone().into_os_string()),
            ("XDG_STATE_HOME".into(), state.into_os_string()),
        ]
    };
    Some(Runtime {
        binary,
        root,
        gem_dir,
        env,
    })
}

/// Ruby-builder is not relocatable by itself. Supply pinned private stdlib
/// paths before Ruby VM initialization (encoding lookup), then remove *all*
/// compiled hostedtoolcache load paths before loading rubygems/Bundler.
pub(super) fn prefix_args(root: &Path, code: &str) -> Option<Vec<String>> {
    #[cfg(all(
        target_os = "macos",
        any(target_arch = "x86_64", target_arch = "aarch64")
    ))]
    let arch = mac_pins::ARCH;
    #[cfg(not(all(
        target_os = "macos",
        any(target_arch = "x86_64", target_arch = "aarch64")
    )))]
    let arch = if cfg!(windows) {
        "x64-mingw-ucrt"
    } else {
        "x86_64-linux"
    };
    if arch.is_empty() {
        return None;
    }
    let code = format!(
        "prefix=File.realpath(ARGV.shift); $LOAD_PATH.replace([prefix+'/lib/ruby/3.4.0',prefix+'/lib/ruby/3.4.0/{arch}']); {code}"
    );
    Some(vec![
        "--disable-gems".into(),
        "-I".into(),
        root.join("lib/ruby/3.4.0").to_str()?.into(),
        "-I".into(),
        root.join("lib/ruby/3.4.0").join(arch).to_str()?.into(),
        "-E".into(),
        "UTF-8".into(),
        "-e".into(),
        code,
        "--".into(),
        root.to_str()?.into(),
    ])
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[path = "ruby_runtime_linux_pins.rs"]
mod pins;
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
#[path = "ruby_runtime_windows_pins.rs"]
mod pins;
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
use super::{pinned_archive::RangePin, provision::FilePin};
#[cfg(all(
    target_os = "macos",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
mod mac_pins {
    use super::{FilePin, RangePin};
    include!(concat!(env!("OUT_DIR"), "/ruby_macos_companion_pins.rs"));
}
#[cfg(all(
    target_os = "macos",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
use mac_pins as pins;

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
mod native {
    use super::*;
    use crate::lsp::{pinned_archive, provision};
    const ID: &str = "ruby-runtime-3.4.13";

    pub(super) fn verify_installed() -> bool {
        provision::private_dir(ID)
            .is_some_and(|root| provision::verify_tree(&root, pins::FILES).is_ok())
    }
    pub(super) fn install(stop: &AtomicBool) -> Result<(), Failure> {
        if !active() {
            return Err(Failure::Unsupported);
        }
        provision::install_private(
            ID,
            stop,
            |root| provision::verify_tree(root, pins::FILES),
            |root| {
                let mut archive = tempfile::tempfile_in(root).map_err(|_| Failure::Storage)?;
                provision::download_verified(&ASSET, &mut archive, stop)?;
                if cfg!(windows) {
                    pinned_archive::extract_zip(&mut archive, root, pins::FILES, pins::RANGES, stop)
                } else {
                    pinned_archive::extract_targz(
                        &mut archive,
                        root,
                        pins::FILES,
                        pins::RANGES,
                        stop,
                    )
                }
            },
        )?;
        provision::private_state_dir("ruby-runtime-3.4.13-state")?;
        Ok(())
    }
    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn reviewed_ruby_companion_pins_complete() {
            if cfg!(target_os = "macos") && !active() {
                assert!(pins::FILES.is_empty() && pins::RANGES.is_empty());
                return;
            }
            let (count, total) = if cfg!(target_os = "macos") {
                (
                    pins::FILES.len(),
                    pins::FILES.iter().map(|f| f.bytes).sum::<u64>(),
                )
            } else if cfg!(windows) {
                (2522, 40_973_634)
            } else {
                (2535, 76_943_264)
            };
            assert_eq!(pins::FILES.len(), count);
            assert_eq!(pins::RANGES.len(), count);
            assert_eq!(pins::FILES.iter().map(|p| p.bytes).sum::<u64>(), total);
            let mut end = 0;
            for (f, r) in pins::FILES.iter().zip(pins::RANGES) {
                assert!(r.offset >= end && r.deflate == cfg!(windows));
                if !cfg!(windows) {
                    assert_eq!(r.packed_bytes, f.bytes);
                }
                end = r.offset + r.packed_bytes;
            }
            let exe = if cfg!(windows) {
                "bin/ruby.exe"
            } else {
                "bin/ruby"
            };
            assert!(
                pins::FILES
                    .iter()
                    .any(|f| f.relative == exe && f.executable)
            );
        }
        #[test]
        fn extract_reviewed_local_fixture_when_supplied() {
            // Test only: app runtime never accepts a local fixture or URL override.
            let Some(path) = std::env::var_os("RUSTCODE_RUBY_COMPANION_TEST_FIXTURE") else {
                return;
            };
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path();
            let mut actual = std::fs::File::open(path).unwrap();
            let mut verified = tempfile::tempfile_in(root).unwrap();
            let stop = AtomicBool::new(false);
            crate::lsp::managed::verified_copy(
                &mut actual,
                &mut verified,
                ASSET.bytes,
                ASSET.sha256,
                &stop,
                Failure::Integrity,
            )
            .unwrap();
            if cfg!(windows) {
                pinned_archive::extract_zip(&mut verified, root, pins::FILES, pins::RANGES, &stop)
                    .unwrap();
            } else {
                pinned_archive::extract_targz(
                    &mut verified,
                    root,
                    pins::FILES,
                    pins::RANGES,
                    &stop,
                )
                .unwrap();
            }
            provision::verify_tree(root, pins::FILES).unwrap();
        }
    }
}
pub(super) fn verify_installed() -> bool {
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
        native::verify_installed()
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
        false
    }
}
pub(super) fn install(stop: &AtomicBool) -> Result<(), Failure> {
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
        native::install(stop)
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
        let _ = stop;
        Err(Failure::Unsupported)
    }
}
