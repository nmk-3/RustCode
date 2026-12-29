//! Managed official Go SDK plus release-built gopls companion. Normal developer
//! builds are intentionally unable to offer an unpublished companion.
use std::{
    collections::BTreeSet,
    ffi::OsString,
    fs::{self, File},
    path::{Path, PathBuf},
    sync::{OnceLock, atomic::AtomicBool},
};

use super::{
    discover::ServerKind,
    managed::{self, Failure},
    pinned_archive::{self, RangePin},
    process::Program,
    provision::{self, AssetInfo, FilePin, Offer},
};

mod gate {
    include!(concat!(env!("OUT_DIR"), "/gopls_release_gate.rs"));
}

const ID: &str = "gopls";
const SDK_DIR: &str = "go-sdk-1.27.5";
const GOPLS_DIR: &str = "gopls-0.24.0-go1.27.5";

#[derive(Clone, Copy)]
struct Target {
    assets: &'static [AssetInfo; 2],
    sdk_manifest: &'static str,
    gopls_manifest: &'static str,
    sdk_total: u64,
    gopls_total: u64,
    sdk_zip: bool,
}
macro_rules! target {
    ($label:literal,$sdk:literal,$sdk_bytes:literal,$sdk_sha:literal,$sdk_total:literal,
        $companion_bytes:literal,$companion_sha:literal,$companion_total:literal,$zip:expr) => {
        fn target() -> Option<Target> {
            const ASSETS: [AssetInfo; 2] = [
                AssetInfo {
                    name: $sdk,
                    url: concat!("https://go.dev/dl/", $sdk),
                    bytes: $sdk_bytes,
                    sha256: $sdk_sha,
                },
                AssetInfo {
                    name: concat!("RustCode-gopls-v0.24.0-go1.27.5-", $label, ".zip"),
                    url: concat!(
                        "https://github.com/nmk-3/RustCode/releases/download/v",
                        env!("CARGO_PKG_VERSION"),
                        "/RustCode-gopls-v0.24.0-go1.27.5-",
                        $label,
                        ".zip"
                    ),
                    bytes: $companion_bytes,
                    sha256: $companion_sha,
                },
            ];
            Some(Target {
                assets: &ASSETS,
                sdk_manifest: include_str!(concat!("go_pins/sdk-", $label, ".tsv")),
                gopls_manifest: include_str!(concat!("go_pins/gopls-", $label, ".tsv")),
                sdk_total: $sdk_total,
                gopls_total: $companion_total,
                sdk_zip: $zip,
            })
        }
    };
}
#[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
target!(
    "linux-x86_64",
    "go1.27.5.linux-amd64.tar.gz",
    70771336,
    "174b28eaedab04ef98bf14ee72d24122d14f66fcde618c76028b61d9f88fff91",
    244595927,
    44159433,
    "8e9efa75abaa785700b710496653ffb27c550b150c5e8fcc8754bf9c308a623e",
    44152347,
    false
);
#[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
target!(
    "windows-x86_64",
    "go1.27.5.windows-amd64.zip",
    79174232,
    "d32fac0b088b92c35df5c230fd5e8a71f3b68c5196c5c53dd349cbcb989e1847",
    247623631,
    44807733,
    "46b57643211c31d949570abe22dd15ea159744013338c876d9da35e793785ba0",
    44800639,
    true
);
#[cfg(all(target_os = "macos", target_arch = "x86_64"))]
target!(
    "macos-x86_64",
    "go1.27.5.darwin-amd64.tar.gz",
    71849432,
    "830cfc7aa9cac957f03908131bee2a0e0e5d5b22f1596e2b5dcdd8740e1ee597",
    246616319,
    45341672,
    "533eadedfe821fe00e219d2fb3f51131fb40fe411480bcfec93d9e1035a3b7ef",
    45334586,
    false
);
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
target!(
    "macos-aarch64",
    "go1.27.5.darwin-arm64.tar.gz",
    68324942,
    "fc3e42ad253316ca380b8c79650e5949a2070035240bcba14020400eef19d2b0",
    240446415,
    42500364,
    "ef245c996e94ea692e069df4ca88ff47060792d8f8d9755358939478375a80c1",
    42493278,
    false
);
#[cfg(not(any(
    all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"),
    all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"),
    all(
        target_os = "macos",
        any(target_arch = "x86_64", target_arch = "aarch64")
    )
)))]
fn target() -> Option<Target> {
    None
}

fn enabled() -> bool {
    gate::GO_COMPANION_TAG == Some(concat!("v", env!("CARGO_PKG_VERSION")))
        && crate::update::runtime_mutation_allowed()
        && target().is_some()
}

pub(super) fn offers() -> Vec<Offer> {
    if !enabled() {
        return vec![];
    }
    target().into_iter().map(|t|Offer{id:ID,kinds:&[ServerKind::Go],name:"gopls",
        publisher:"Go project / RustCode reproducible companion",version:"0.24.0 / Go 1.27.5",
        release_page:concat!("https://github.com/nmk-3/RustCode/releases/tag/v",env!("CARGO_PKG_VERSION")),
        prerequisite:"Private Go SDK 1.27.5 included (~275–279 MiB + project caches); trusted project modules may require network",
        assets:t.assets}).collect()
}

pub(super) fn prerequisite(kind: ServerKind) -> Option<&'static str> {
    (kind == ServerKind::Go && !enabled()).then_some(
        "Managed Go companion unavailable in this build; existing gopls/Go setup can be used",
    )
}

struct Pins {
    files: Vec<FilePin>,
    ranges: Vec<RangePin>,
}
static SDK_PINS: OnceLock<Result<Pins, Failure>> = OnceLock::new();
static GOPLS_PINS: OnceLock<Result<Pins, Failure>> = OnceLock::new();

fn parse(
    raw: &'static str,
    count: usize,
    total: u64,
    archive_bytes: u64,
    zip: bool,
) -> Result<Pins, Failure> {
    let mut files = Vec::with_capacity(count);
    let mut ranges = Vec::with_capacity(count);
    let mut names = BTreeSet::new();
    let mut sum = 0u64;
    let mut previous = 0u64;
    for line in raw.lines() {
        if files.len() >= count {
            return Err(Failure::Integrity);
        }
        let mut parts = line.split('\t');
        let relative = parts.next().ok_or(Failure::Integrity)?;
        let bytes = parts
            .next()
            .and_then(|s| s.parse::<u64>().ok())
            .ok_or(Failure::Integrity)?;
        let sha256 = parts.next().ok_or(Failure::Integrity)?;
        let executable = match parts.next() {
            Some("0") => false,
            Some("1") => true,
            _ => return Err(Failure::Integrity),
        };
        let offset = parts
            .next()
            .and_then(|s| s.parse::<u64>().ok())
            .ok_or(Failure::Integrity)?;
        let packed_bytes = parts
            .next()
            .and_then(|s| s.parse::<u64>().ok())
            .ok_or(Failure::Integrity)?;
        let deflate = match parts.next() {
            Some("0") => false,
            Some("1") => true,
            _ => return Err(Failure::Integrity),
        };
        if parts.next().is_some()
            || crate::update::identity::lower_hex(sha256).is_none()
            || relative.is_empty()
            || !names.insert(relative.to_lowercase())
            || offset < previous
            || (!zip && (deflate || packed_bytes != bytes))
        {
            return Err(Failure::Integrity);
        }
        previous = offset
            .checked_add(packed_bytes)
            .filter(|end| {
                *end <= if zip {
                    archive_bytes
                } else {
                    1024 * 1024 * 1024
                }
            })
            .ok_or(Failure::Integrity)?;
        sum = sum
            .checked_add(bytes)
            .filter(|n| *n <= total)
            .ok_or(Failure::Integrity)?;
        files.push(FilePin {
            relative,
            bytes,
            sha256,
            executable,
        });
        ranges.push(RangePin {
            offset,
            packed_bytes,
            deflate,
        });
    }
    if files.len() != count || sum != total {
        return Err(Failure::Integrity);
    }
    Ok(Pins { files, ranges })
}
fn sdk_pins(t: Target) -> Result<&'static Pins, Failure> {
    SDK_PINS
        .get_or_init(|| {
            parse(
                t.sdk_manifest,
                15674,
                t.sdk_total,
                t.assets[0].bytes,
                t.sdk_zip,
            )
        })
        .as_ref()
        .map_err(|e| *e)
}
fn companion_pins(t: Target) -> Result<&'static Pins, Failure> {
    GOPLS_PINS
        .get_or_init(|| parse(t.gopls_manifest, 38, t.gopls_total, t.assets[1].bytes, true))
        .as_ref()
        .map_err(|e| *e)
}
fn install_part(
    name: &str,
    asset: &AssetInfo,
    pins: &Pins,
    zip: bool,
    stop: &AtomicBool,
    fetch: &impl Fn(&AssetInfo, &mut File, &AtomicBool) -> Result<(), Failure>,
) -> Result<(), Failure> {
    provision::install_private(
        name,
        stop,
        |root| provision::verify_tree(root, &pins.files),
        |stage| {
            let mut archive = tempfile::tempfile_in(stage).map_err(managed::bad)?;
            fetch(asset, &mut archive, stop)?;
            // The authenticated archive's generated offsets and exact per-file
            // hashes, not archive filenames, specify all destinations.
            if zip {
                pinned_archive::extract_zip(&mut archive, stage, &pins.files, &pins.ranges, stop)
            } else {
                pinned_archive::extract_targz(&mut archive, stage, &pins.files, &pins.ranges, stop)
            }
        },
    )
}
fn install_from(
    t: Target,
    stop: &AtomicBool,
    fetch: impl Fn(&AssetInfo, &mut File, &AtomicBool) -> Result<(), Failure>,
) -> Result<(), Failure> {
    // The provider's two independent installations use the same private lease
    // sequentially (never recursively). A valid SDK can survive a failed gopls
    // download and be reused on an explicit retry.
    install_part(SDK_DIR, &t.assets[0], sdk_pins(t)?, t.sdk_zip, stop, &fetch)?;
    managed::running(stop)?;
    install_part(
        GOPLS_DIR,
        &t.assets[1],
        companion_pins(t)?,
        true,
        stop,
        &fetch,
    )?;
    setup_state()?;
    Ok(())
}

pub(super) fn install(id: &str, stop: &AtomicBool) -> Result<(), Failure> {
    if id != ID || !enabled() {
        return Err(Failure::Unsupported);
    }
    install_from(
        target().ok_or(Failure::Unsupported)?,
        stop,
        provision::download_verified,
    )
}

fn exe(name: &str) -> String {
    if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.into()
    }
}
fn executable_at(root: &Path, dirs: &[&str], name: &str) -> Option<PathBuf> {
    let mut dir = root.to_path_buf();
    for part in dirs {
        dir.push(part);
        if !managed::plain_dir(&dir) || !crate::update::private_data_member(&dir) {
            return None;
        }
    }
    let path = dir.join(exe(name));
    let file = managed::open_private(&path).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if file.metadata().ok()?.mode() & 0o7777 != 0o700 {
            return None;
        }
    }
    Some(path)
}

// Separate private writable state for project caches and the telemetry mode,
// never part of pin-verified immutable SDK/gopls installations.
struct State {
    home: PathBuf,
    config: PathBuf,
    cache: PathBuf,
    gopath: PathBuf,
    modules: PathBuf,
    temp: PathBuf,
    gopls_cache: PathBuf,
}
fn setup_state() -> Result<State, Failure> {
    let home = provision::private_state_dir("go-home")?;
    let config = provision::private_state_dir("go-config")?;
    let cache = provision::private_state_dir("go-cache")?;
    let gopath = provision::private_state_dir("go-path")?;
    let modules = provision::private_state_dir("go-modules")?;
    let temp = provision::private_state_dir("go-temp")?;
    let gopls_cache = provision::private_state_dir("gopls-cache")?;
    // Go's telemetry mode is read from os.UserConfigDir() (HOME on macOS,
    // APPDATA on Windows, XDG_CONFIG_HOME on Linux). The pinned private
    // mode file disables telemetry rather than contacting a service.
    let (telemetry_root, relative) = if cfg!(target_os = "macos") {
        (&home, "Library/Application Support/go/telemetry/mode")
    } else {
        (&config, "go/telemetry/mode")
    };
    let pin = FilePin {
        relative,
        bytes: 4,
        sha256: "b470b84cf0cd3189e10615bffea7d5cbd9f61134ba1c2cfd513ddd45b776a5f6",
        executable: false,
    };
    // SHA below is verified from the exact byte sequence; no execution of
    // go telemetry command during setup.
    if provision::verify_pinned_file(telemetry_root, &pin).is_err() {
        provision::write_pinned_file(telemetry_root, &pin, &b"off\n"[..], &AtomicBool::new(false))?;
    }
    provision::verify_pinned_file(telemetry_root, &pin)?;
    Ok(State {
        home,
        config,
        cache,
        gopath,
        modules,
        temp,
        gopls_cache,
    })
}

pub(super) fn present(kind: ServerKind) -> bool {
    kind == ServerKind::Go
        && managed::root(false).ok().is_some_and(|base| {
            [SDK_DIR, GOPLS_DIR]
                .into_iter()
                .any(|name| fs::symlink_metadata(base.join(name)).is_ok())
        })
}

pub(super) fn program(kind: ServerKind) -> Option<Program> {
    if kind != ServerKind::Go || target().is_none() {
        return None;
    }
    let sdk = provision::private_dir(SDK_DIR)?;
    let server = provision::private_dir(GOPLS_DIR)?;
    let bin = executable_at(&sdk, &["go", "bin"], "go")?;
    let gopls = executable_at(&server, &["bin"], "gopls")?;
    let state = setup_state().ok()?;
    let mut paths = vec![bin.parent()?.to_path_buf()];
    // The verified private compiler is always first. Existing absolute PATH
    // entries may supply optional project tools; no OS PATH is changed.
    paths.extend(crate::platform::vcs_lsp::tool_path());
    let path = std::env::join_paths(paths).ok()?;
    let mut env: Vec<(String, OsString)> = vec![
        ("PATH".into(), path),
        ("GOROOT".into(), sdk.join("go").into_os_string()),
        ("GOTOOLCHAIN".into(), "local".into()),
        ("GOENV".into(), "off".into()),
        ("GOPATH".into(), state.gopath.into_os_string()),
        ("GOMODCACHE".into(), state.modules.into_os_string()),
        ("GOCACHE".into(), state.cache.clone().into_os_string()),
        ("GOPLSCACHE".into(), state.gopls_cache.into_os_string()),
        ("GOTMPDIR".into(), state.temp.clone().into_os_string()),
        ("TMPDIR".into(), state.temp.clone().into_os_string()),
        ("TMP".into(), state.temp.clone().into_os_string()),
        ("TEMP".into(), state.temp.into_os_string()),
        ("HOME".into(), state.home.clone().into_os_string()),
        ("USERPROFILE".into(), state.home.into_os_string()),
        (
            "XDG_CONFIG_HOME".into(),
            state.config.clone().into_os_string(),
        ),
        ("APPDATA".into(), state.config.clone().into_os_string()),
        (
            "XDG_CACHE_HOME".into(),
            state.cache.clone().into_os_string(),
        ),
        ("LOCALAPPDATA".into(), state.cache.into_os_string()),
        ("GOPROXY".into(), "https://proxy.golang.org".into()),
        ("GOSUMDB".into(), "sum.golang.org".into()),
        ("GOVCS".into(), "*:off".into()),
        ("GOPRIVATE".into(), "".into()),
        ("GONOPROXY".into(), "".into()),
        ("GONOSUMDB".into(), "".into()),
        ("GOINSECURE".into(), "".into()),
        ("GOFLAGS".into(), "".into()),
    ];
    // CGO is optional and depends on the project toolchain; the managed Go
    // distribution itself never installs a native compiler or system SDK.
    env.sort_by(|a, b| a.0.cmp(&b.0));
    Some(Program {
        program: gopls,
        args: vec!["serve".into()],
        env,
    })
}

pub(super) fn validate_launch(kind: ServerKind, candidate: &Program) -> bool {
    let Some(expected) = program(kind) else {
        return false;
    };
    if expected.program != candidate.program
        || expected.args != candidate.args
        || expected.env != candidate.env
    {
        return false;
    }
    let Some(t) = target() else { return false };
    let Some(sdk) = provision::private_dir(SDK_DIR) else {
        return false;
    };
    let Some(server) = provision::private_dir(GOPLS_DIR) else {
        return false;
    };
    sdk_pins(t).is_ok_and(|pins| provision::verify_tree(&sdk, &pins.files).is_ok())
        && companion_pins(t).is_ok_and(|pins| provision::verify_tree(&server, &pins.files).is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_go_manifests_and_disabled_unpublished_offer() {
        if let Some(t) = target() {
            assert_eq!(sdk_pins(t).unwrap().files.len(), 15674);
            assert_eq!(companion_pins(t).unwrap().files.len(), 38);
            if gate::GO_COMPANION_TAG.is_none() {
                assert!(offers().is_empty());
            }
        }
    }

    #[test]
    #[ignore = "requires authenticated local SDK and companion fixtures, isolated private app profile"]
    fn local_fixture_install_and_program() {
        let path = PathBuf::from(std::env::var_os("RUSTCODE_GO_FIXTURES").unwrap());
        let t = target().unwrap();
        install_from(t, &AtomicBool::new(false), |asset, output, stop| {
            let file = File::open(path.join(asset.name)).map_err(managed::bad)?;
            managed::verified_copy(
                file,
                output,
                asset.bytes,
                asset.sha256,
                stop,
                Failure::Integrity,
            )
        })
        .unwrap();
        let program = program(ServerKind::Go).unwrap();
        assert!(validate_launch(ServerKind::Go, &program));
        let version = std::process::Command::new(&program.program)
            .arg("version")
            .envs(program.env.iter().map(|(k, v)| (k, v)))
            .output()
            .unwrap();
        assert!(version.status.success());
        assert!(String::from_utf8_lossy(&version.stdout).contains("0.24.0"));
        assert!(
            program
                .env
                .iter()
                .any(|(k, v)| k == "GOROOT" && Path::new(v).join("VERSION").is_file())
        );
    }
}
