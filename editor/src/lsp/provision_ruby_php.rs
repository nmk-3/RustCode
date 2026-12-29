//! Pinned interpreter-based managed servers. Runtime installation is deliberately
//! separate: Ruby requires its ABI-matched native gems; PHPActor requires POSIX.
//! The editor does not run gem/composer, follow archive-supplied paths, or install
//! system software. The PHPActor PHAR and Ruby pure-gem contents are byte pinned.
use super::{
    discover::ServerKind,
    managed::Failure,
    process::Program,
    provision::{
        AssetInfo, FilePin, Offer, download_verified, install_private, private_dir, verify_tree,
        write_pinned_file,
    },
    ruby_runtime as private_ruby,
};
use crate::{job::Job, platform::vcs_lsp, update};
use flate2::read::GzDecoder;
use std::{
    ffi::{OsStr, OsString},
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};

struct GemMember {
    offset: u64,
    pin: FilePin,
}
#[path = "provision_ruby_php_pins.rs"]
mod pins;

const RUBY_ID: &str = "ruby-lsp-0.26.11";
const PHP_ID: &str = "phpactor-2026.11.22.0";
const RUBY_ENTRY: &str = "gems/ruby-lsp-0.26.11/exe/ruby-lsp";
const RUBY_PREREQ: &str = "Ruby 3.4 with Prism 1.5.3, RBS 3.8.0, logger 1.6.4 and Bundler 2.6.9 (compatible native runtime)";
fn ruby_fallback_prerequisite() -> &'static str {
    if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        "Private Ruby runtime requires a future verified release; this build needs Ruby 3.4 + exact Prism/RBS/logger/Bundler runtime"
    } else {
        RUBY_PREREQ
    }
}

const PHP_PREREQ: &str = "PHP 8.2+ (8.x CLI), including mbstring, posix, tokenizer, phar, filter, json, openssl, ctype, iconv and date";
const PHP_WINDOWS: &str =
    "Phpactor requires POSIX and does not support native Windows PHP (WSL not provisioned)";
const RUBY_ASSETS: &[AssetInfo] = &[
    AssetInfo {
        name: "ruby-lsp-0.26.11.gem",
        url: "https://rubygems.org/gems/ruby-lsp-0.26.11.gem",
        bytes: 151552,
        sha256: "4cc8f1587237ff8c9031680b5491df901a82559eeaa1ae96863ffe700b32583d",
    },
    AssetInfo {
        name: "language_server-protocol-3.17.0.6.gem",
        url: "https://rubygems.org/gems/language_server-protocol-3.17.0.6.gem",
        bytes: 121856,
        sha256: "5ef2c0c138f8267e1bc631d3328347d354f96724b0af22f2c79516120443b7f0",
    },
];
const RUBY_ASSETS_WITH_RUNTIME: &[AssetInfo] =
    &[RUBY_ASSETS[0], RUBY_ASSETS[1], private_ruby::ASSET];
const PHP_ASSETS: &[AssetInfo] = &[AssetInfo {
    name: "phpactor.phar",
    url: "https://github.com/phpactor/phpactor/releases/download/2026.11.22.0/phpactor.phar",
    bytes: 4816289,
    sha256: "1ae84e18348754a94ad28b14d3ec341aded0d2c082be61e155bc33fc42690659",
}];
const PHP_PIN: FilePin = FilePin {
    relative: "phpactor.phar",
    bytes: 4816289,
    sha256: "1ae84e18348754a94ad28b14d3ec341aded0d2c082be61e155bc33fc42690659",
    executable: false,
};

pub(super) fn prerequisite(kind: ServerKind) -> Option<&'static str> {
    match kind {
        ServerKind::Ruby if private_ruby::active() || private_ruby::present() => None,
        ServerKind::Ruby => Some(ruby_fallback_prerequisite()),
        ServerKind::Php if cfg!(windows) => Some(PHP_WINDOWS),
        ServerKind::Php => Some(PHP_PREREQ),
        _ => None,
    }
}
pub(super) fn offers() -> Vec<Offer> {
    if !matches!(
        (std::env::consts::OS, std::env::consts::ARCH),
        ("windows", "x86_64") | ("linux", "x86_64") | ("macos", "x86_64") | ("macos", "aarch64")
    ) {
        return Vec::new();
    }
    let mut out = vec![Offer {
        id: RUBY_ID,
        kinds: &[ServerKind::Ruby],
        name: "ruby-lsp",
        publisher: "Shopify/ruby-lsp",
        version: "0.26.11",
        release_page: "https://github.com/Shopify/ruby-lsp/tree/v0.26.11",
        prerequisite: if private_ruby::active() || private_ruby::present() {
            "Private Ruby 3.4.13 runtime provided; project-specific Ruby toolchain optional"
        } else {
            ruby_fallback_prerequisite()
        },
        assets: if private_ruby::active() {
            RUBY_ASSETS_WITH_RUNTIME
        } else {
            RUBY_ASSETS
        },
    }];
    if !cfg!(windows) {
        out.push(Offer {
            id: PHP_ID,
            kinds: &[ServerKind::Php],
            name: "Phpactor",
            publisher: "phpactor/phpactor",
            version: "2026.11.22.0",
            release_page: "https://github.com/phpactor/phpactor/releases/tag/2026.11.22.0",
            prerequisite: PHP_PREREQ,
            assets: PHP_ASSETS,
        });
    }
    out
}

fn ruby_pins() -> Vec<FilePin> {
    pins::RUBY_MEMBERS
        .iter()
        .chain(pins::PROTOCOL_MEMBERS)
        .map(|m| m.pin)
        .chain(pins::LOCAL_FILES.iter().map(|(_, p)| *p))
        .collect()
}
fn verify_ruby(root: &Path) -> Result<(), Failure> {
    verify_tree(root, &ruby_pins())
}
fn verify_php(root: &Path) -> Result<(), Failure> {
    verify_tree(root, std::slice::from_ref(&PHP_PIN))
}

fn not_cancelled(stop: &AtomicBool) -> Result<(), Failure> {
    if stop.load(Ordering::Acquire) {
        Err(Failure::Cancelled)
    } else {
        Ok(())
    }
}
fn skip_exact(reader: &mut impl Read, count: u64, stop: &AtomicBool) -> Result<(), Failure> {
    let mut remaining = count;
    let mut buf = [0u8; 32768];
    while remaining != 0 {
        not_cancelled(stop)?;
        let len = remaining.min(buf.len() as u64) as usize;
        let n = reader
            .read(&mut buf[..len])
            .map_err(|_| Failure::Integrity)?;
        if n == 0 {
            return Err(Failure::Integrity);
        }
        remaining -= n as u64;
    }
    Ok(())
}

/// Known range of the gzip data.tar.gz member in the SHA-pinned outer .gem.
/// All offsets inside that tar stream are also fixed; no tar metadata is read.
#[allow(clippy::too_many_arguments)]
fn extract_gem_archive(
    root: &Path,
    archive: &mut File,
    offset: u64,
    packed: u64,
    expanded: u64,
    members: &[GemMember],
    stop: &AtomicBool,
) -> Result<(), Failure> {
    archive
        .seek(SeekFrom::Start(offset))
        .map_err(|_| Failure::Integrity)?;
    let mut reader = GzDecoder::new(archive.take(packed));
    let mut position = 0u64;
    for member in members {
        let gap = member
            .offset
            .checked_sub(position)
            .ok_or(Failure::Integrity)?;
        skip_exact(&mut reader, gap, stop)?;
        position = member
            .offset
            .checked_add(member.pin.bytes)
            .filter(|&n| n <= expanded)
            .ok_or(Failure::Integrity)?;
        write_pinned_file(
            root,
            &member.pin,
            reader.by_ref().take(member.pin.bytes),
            stop,
        )?;
    }
    skip_exact(
        &mut reader,
        expanded.checked_sub(position).ok_or(Failure::Integrity)?,
        stop,
    )?;
    if reader.read(&mut [0u8; 1]).map_err(|_| Failure::Integrity)? != 0 {
        return Err(Failure::Integrity);
    }
    not_cancelled(stop)
}

fn build_ruby(root: &Path, stop: &AtomicBool) -> Result<(), Failure> {
    for (index, (offset, packed, expanded, members)) in [
        (2560, 146506, 770048, pins::RUBY_MEMBERS),
        (5632, 113958, 1401856, pins::PROTOCOL_MEMBERS),
    ]
    .into_iter()
    .enumerate()
    {
        let mut file = tempfile::tempfile_in(root).map_err(|_| Failure::Storage)?;
        download_verified(&RUBY_ASSETS[index], &mut file, stop)?;
        extract_gem_archive(root, &mut file, offset, packed, expanded, members, stop)?;
    }
    for (contents, pin) in pins::LOCAL_FILES {
        write_pinned_file(root, pin, *contents, stop)?;
    }
    Ok(())
}
fn build_php(root: &Path, stop: &AtomicBool) -> Result<(), Failure> {
    let mut file = tempfile::tempfile_in(root).map_err(|_| Failure::Storage)?;
    download_verified(&PHP_ASSETS[0], &mut file, stop)?;
    file.seek(SeekFrom::Start(0))
        .map_err(|_| Failure::Integrity)?;
    write_pinned_file(root, &PHP_PIN, file, stop)
}

/// The user's ambient PATH is an existing tool-discovery input, but never run
/// an arbitrary executable from a workspace or temp directory just to check a
/// prerequisite. Native runtimes must live in known installation locations.
fn known_runtime_location(path: &Path) -> bool {
    if cfg!(windows) {
        let profile = std::env::home_dir();
        if profile.as_ref().is_some_and(|home| {
            [
                "AppData/Local/Programs",
                "AppData/Local/Ruby/rubies",
                ".local/share/mise/installs/ruby",
            ]
            .into_iter()
            .any(|root| path.starts_with(home.join(root)))
        }) {
            return true;
        }
        if ["ProgramFiles", "ProgramFiles(x86)"]
            .into_iter()
            .filter_map(std::env::var_os)
            .map(PathBuf::from)
            .any(|root| root.is_absolute() && path.starts_with(root))
        {
            return true;
        }
        // RubyInstaller's normal C:\Ruby34-x64 style installation.
        return path.ancestors().any(|dir| {
            dir.file_name()
                .and_then(OsStr::to_str)
                .is_some_and(|n| n.eq_ignore_ascii_case("Ruby34-x64"))
                && dir.parent().is_some_and(|p| p.parent().is_none())
        });
    }
    if [
        "/usr/bin",
        "/usr/local/bin",
        "/usr/lib",
        "/usr/local/lib",
        "/opt/homebrew",
        "/opt/local",
    ]
    .into_iter()
    .any(|root| path.starts_with(root))
    {
        return true;
    }
    std::env::home_dir().is_some_and(|home| {
        [
            ".rbenv/versions",
            ".rubies",
            ".asdf/installs/ruby",
            ".asdf/installs/php",
            ".local/share/mise/installs/ruby",
            ".local/share/mise/installs/php",
        ]
        .into_iter()
        .any(|root| path.starts_with(home.join(root)))
    })
}
fn safe_runtime(path: &Path) -> Option<PathBuf> {
    let physical = path.canonicalize().ok()?;
    let normal = super::text::normalize(&physical);
    if !normal.is_absolute()
        || normal.canonicalize().ok()? != physical
        || !known_runtime_location(&normal)
    {
        return None;
    }
    let parent = normal.parent()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if !parent.ancestors().all(update::trusted_data_ancestor) {
            return None;
        }
        let m = normal.symlink_metadata().ok()?;
        if !m.is_file()
            || m.is_symlink()
            || (m.uid() != 0 && m.uid() != unsafe { libc::getuid() })
            || m.mode() & 0o022 != 0
            || m.mode() & 0o111 == 0
        {
            return None;
        }
        // Never execute a shell/shebang shim during the prerequisite probe.
        let mut bytes = [0; 4];
        File::open(&normal).ok()?.read_exact(&mut bytes).ok()?;
        #[cfg(target_os = "linux")]
        if bytes != *b"\x7fELF" {
            return None;
        }
        #[cfg(target_os = "macos")]
        if !matches!(
            bytes,
            [0xcf, 0xfa, 0xed, 0xfe]
                | [0xfe, 0xed, 0xfa, 0xcf]
                | [0xca, 0xfe, 0xba, 0xbe]
                | [0xca, 0xfe, 0xba, 0xbf]
        ) {
            return None;
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        let m = normal.symlink_metadata().ok()?;
        if !m.is_file()
            || m.file_attributes() & 0x400 != 0
            || !update::private_data_member(&normal)
            || !parent
                .ancestors()
                .filter(|p| p.parent().is_some())
                .all(update::trusted_data_ancestor)
        {
            return None;
        }
        let mut bytes = [0; 2];
        File::open(&normal).ok()?.read_exact(&mut bytes).ok()?;
        if bytes != *b"MZ" {
            return None;
        }
    }
    Some(normal)
}
fn runtime_path_env(runtime: &Path) -> Option<OsString> {
    let mut dirs = vec![runtime.parent()?.to_path_buf()];
    if cfg!(windows) {
        if let Some(root) = std::env::var_os("SystemRoot")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
        {
            let system = root.join("System32");
            if system.is_dir() {
                dirs.push(system);
            }
        }
    } else {
        for root in [
            "/usr/bin",
            "/bin",
            "/usr/local/bin",
            "/opt/homebrew/bin",
            "/opt/local/bin",
        ] {
            let path = PathBuf::from(root);
            if let Ok(real) = path.canonicalize()
                && real.ancestors().all(update::trusted_data_ancestor)
                && !dirs.contains(&real)
            {
                dirs.push(real);
            }
        }
    }
    std::env::join_paths(dirs).ok()
}

const PHP_PROBE: &str = "if(PHP_SAPI==='cli' && PHP_VERSION_ID>=80200 && PHP_VERSION_ID<90000 && !array_filter(['mbstring','posix','tokenizer','phar','filter','json','openssl','ctype','iconv','date'],fn($e)=>!extension_loaded($e))){echo 'RUSTCODE_PHP_OK';}else{exit(1);}";
const RUBY_PROBE: &str = r#"
require 'rubygems'
raise 'Ruby version' unless RUBY_ENGINE == 'ruby' && RUBY_VERSION.start_with?('3.4.')
dir=Gem.default_dir
Gem.use_paths(dir,[dir])
gem 'prism', '= 1.5.3'
gem 'rbs', '= 3.8.0'
gem 'logger', '= 1.6.4'
gem 'bundler', '= 2.6.9'
require 'prism'
require 'rbs'
require 'logger'
require 'bundler'
require 'json'
raise 'native parser' unless Prism.parse('x=1').success?
RBS::Parser.parse_signature("class X\nend\n")
raise 'logger/bundler' unless Logger::VERSION=='1.6.4' && Bundler::VERSION=='2.6.9'
puts JSON.generate({'gem_dir'=>dir})
"#;
const PHP_OPTIONS: &[&str] = &[
    "-d",
    "auto_prepend_file=",
    "-d",
    "auto_append_file=",
    "-d",
    "display_errors=stderr",
];

/// Probe in a disposable, private non-workspace directory with no inherited
/// RUBY/GEM/BUNDLE, PHP configuration overrides or dynamic-loader overrides.
/// Child job receives no window, bounded output and timeout; no shell wrappers.
fn probe(
    path: &Path,
    args: &[&str],
    extra_env: &[(String, OsString)],
    stop: Option<&AtomicBool>,
) -> Option<Vec<u8>> {
    let cwd = tempfile::Builder::new()
        .prefix("rustcode-runtime-probe-")
        .tempdir()
        .ok()?;
    let cwd_path = cwd.path().canonicalize().ok()?;
    if !update::private_data_member(&cwd_path) {
        return None;
    }
    let mut file = tempfile::tempfile_in(&cwd_path).ok()?;
    let output = file.try_clone().ok()?;
    let mut cmd = Command::new(path);
    cmd.args(args)
        .env_clear()
        .current_dir(&cwd_path)
        .stdin(Stdio::null())
        .stdout(Stdio::from(output))
        .stderr(Stdio::null())
        .env("PATH", runtime_path_env(path)?)
        .env("HOME", &cwd_path)
        .env("TMPDIR", &cwd_path)
        .env("TMP", &cwd_path)
        .env("TEMP", &cwd_path);
    #[cfg(windows)]
    {
        cmd.env("NoDefaultCurrentDirectoryInExePath", "1")
            .env("USERPROFILE", &cwd_path)
            .env("LOCALAPPDATA", &cwd_path)
            .env("APPDATA", &cwd_path);
        if let Some(v) = std::env::var_os("SystemRoot") {
            cmd.env("SystemRoot", v);
        }
    }
    for (k, v) in extra_env {
        cmd.env(k, v);
    }
    let (mut child, job) = Job::spawn(&mut cmd).ok()?;
    let deadline = Instant::now() + Duration::from_secs(5);
    let result = loop {
        if stop.is_some_and(|s| s.load(Ordering::Acquire))
            || Instant::now() >= deadline
            || file.metadata().ok().is_none_or(|m| m.len() > 8192)
        {
            job.terminate();
            let _ = job.wait(&mut child);
            break None;
        }
        match job.try_wait(&mut child) {
            Ok(Some(status)) => break status.success().then_some(()),
            Ok(None) => thread::sleep(Duration::from_millis(20)),
            Err(_) => {
                job.terminate();
                let _ = job.wait(&mut child);
                break None;
            }
        }
    };
    job.terminate();
    result?;
    file.seek(SeekFrom::Start(0)).ok()?;
    let mut bytes = Vec::new();
    file.take(8193).read_to_end(&mut bytes).ok()?;
    (bytes.len() <= 8192).then_some(bytes)
}
fn php_runtime(stop: Option<&AtomicBool>) -> Option<PathBuf> {
    if cfg!(windows) {
        return None;
    }
    let dirs = vcs_lsp::tool_path();
    let mut args = PHP_OPTIONS.to_vec();
    args.extend(["-r", PHP_PROBE]);
    vcs_lsp::executables_on_path(&dirs, "php", &[".exe"])
        .take(8)
        .filter_map(|p| safe_runtime(&p))
        .find(|path| probe(path, &args, &[], stop).is_some_and(|b| b == b"RUSTCODE_PHP_OK"))
}
struct RubyRuntime {
    binary: PathBuf,
    gem_dir: PathBuf,
}
fn ruby_runtime(stop: Option<&AtomicBool>) -> Option<RubyRuntime> {
    let dirs = vcs_lsp::tool_path();
    vcs_lsp::executables_on_path(&dirs, "ruby", &[".exe"])
        .take(8)
        .filter_map(|p| safe_runtime(&p))
        .find_map(|binary| {
            let bytes = probe(&binary, &["-e", RUBY_PROBE], &[], stop)?;
            let json: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
            let gem_dir = PathBuf::from(json.get("gem_dir")?.as_str()?);
            let physical = gem_dir.canonicalize().ok()?;
            let gem_dir = super::text::normalize(&physical);
            if !known_runtime_location(&gem_dir)
                || !gem_dir.is_dir()
                || !gem_dir
                    .ancestors()
                    .filter(|p| !cfg!(windows) || p.parent().is_some())
                    .all(update::trusted_data_ancestor)
            {
                return None;
            }
            Some(RubyRuntime { binary, gem_dir })
        })
}

pub(super) fn install(id: &str, stop: &AtomicBool) -> Result<(), Failure> {
    not_cancelled(stop)?;
    if !offers().iter().any(|o| o.id == id) {
        return Err(Failure::Unsupported);
    }
    match id {
        RUBY_ID => {
            if private_ruby::active() {
                private_ruby::install(stop)?;
            }
            if private_ruby::active() || private_ruby::present() {
                if !private_ruby::verify_installed() {
                    return Err(Failure::Integrity);
                }
                let runtime = private_ruby::program().ok_or(Failure::Storage)?;
                let args =
                    private_ruby::prefix_args(&runtime.root, RUBY_PROBE).ok_or(Failure::Storage)?;
                let refs: Vec<_> = args.iter().map(String::as_str).collect();
                // A capability probe uses its disposable HOME, not server state.
                let env: Vec<_> = runtime
                    .env
                    .iter()
                    .filter(|(k, _)| {
                        matches!(
                            k.as_str(),
                            "LD_LIBRARY_PATH"
                                | "OPENSSL_CONF"
                                | "OPENSSL_MODULES"
                                | "SSL_CERT_FILE"
                        )
                    })
                    .cloned()
                    .collect();
                let bytes = probe(&runtime.binary, &refs, &env, Some(stop));
                not_cancelled(stop)?;
                let ok = bytes
                    .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
                    .and_then(|v| v.get("gem_dir").and_then(|s| s.as_str()).map(PathBuf::from))
                    .is_some_and(|dir| {
                        dir.canonicalize()
                            .ok()
                            .zip(runtime.gem_dir.canonicalize().ok())
                            .is_some_and(|(a, b)| a == b)
                    });
                if !ok {
                    return Err(Failure::Prerequisite);
                }
            } else if ruby_runtime(Some(stop)).is_none() {
                not_cancelled(stop)?;
                return Err(Failure::Prerequisite);
            }
            install_private(RUBY_ID, stop, verify_ruby, |root| build_ruby(root, stop))
        }
        PHP_ID => {
            if php_runtime(Some(stop)).is_none() {
                not_cancelled(stop)?;
                return Err(Failure::Prerequisite);
            }
            install_private(PHP_ID, stop, verify_php, |root| build_php(root, stop))
        }
        _ => Err(Failure::Unsupported),
    }
}
fn php_program(runtime: PathBuf, root: &Path) -> Option<Program> {
    let mut args = PHP_OPTIONS
        .iter()
        .map(|s| (*s).to_owned())
        .collect::<Vec<_>>();
    args.extend([
        root.join(PHP_PIN.relative).to_str()?.to_owned(),
        "language-server".to_owned(),
    ]);
    Some(Program {
        env: vec![("PATH".into(), runtime_path_env(&runtime)?)],
        program: runtime,
        args,
    })
}
fn ruby_program(runtime: RubyRuntime, root: &Path) -> Option<Program> {
    let gem_path = std::env::join_paths([root, &runtime.gem_dir]).ok()?;
    let env = vec![
        ("PATH".into(), runtime_path_env(&runtime.binary)?),
        ("GEM_HOME".into(), root.as_os_str().to_owned()),
        ("GEM_PATH".into(), gem_path),
        (
            "BUNDLE_GEMFILE".into(),
            root.join("Gemfile").into_os_string(),
        ),
        ("BUNDLE_FROZEN".into(), OsString::from("true")),
        ("BUNDLE_IGNORE_CONFIG".into(), OsString::from("true")),
        (
            "BUNDLE_DISABLE_VERSION_CHECK".into(),
            OsString::from("true"),
        ),
    ];
    let args = vec![
        "-rbundler/setup".to_owned(),
        root.join(RUBY_ENTRY).to_str()?.to_owned(),
    ];
    Some(Program {
        program: runtime.binary,
        args,
        env,
    })
}
fn managed_ruby_program(runtime: private_ruby::Runtime, root: &Path) -> Option<Program> {
    let mut args = private_ruby::prefix_args(
        &runtime.root,
        "require 'rubygems'; require 'bundler/setup'; $0=ARGV.shift; load $0",
    )?;
    args.push(root.join(RUBY_ENTRY).to_str()?.into());
    let mut program = ruby_program(
        RubyRuntime {
            binary: runtime.binary,
            gem_dir: runtime.gem_dir,
        },
        root,
    )?;
    program.args = args;
    program.env.extend(runtime.env);
    Some(program)
}
pub(super) fn program(kind: ServerKind) -> Option<Program> {
    match kind {
        ServerKind::Ruby => {
            let root = super::text::normalize(&private_dir(RUBY_ID)?);
            verify_ruby(&root).ok()?;
            if private_ruby::active() || private_ruby::present() {
                managed_ruby_program(private_ruby::program()?, &root)
            } else {
                ruby_program(ruby_runtime(None)?, &root)
            }
        }
        ServerKind::Php if !cfg!(windows) => {
            let root = super::text::normalize(&private_dir(PHP_ID)?);
            verify_php(&root).ok()?;
            php_program(php_runtime(None)?, &root)
        }
        _ => None,
    }
}
pub(super) fn present(kind: ServerKind) -> bool {
    if kind == ServerKind::Ruby && private_ruby::present() {
        return true;
    }
    let id = match kind {
        ServerKind::Ruby => RUBY_ID,
        ServerKind::Php if !cfg!(windows) => PHP_ID,
        _ => return false,
    };
    // A corrupt or linked managed target is present but must fail launch,
    // not silently fall back to a different executable found on PATH.
    super::managed::root(false).ok().is_some_and(|base| {
        !std::fs::symlink_metadata(base.join(id))
            .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
    })
}

pub(super) fn validate_launch(kind: ServerKind, actual: &Program) -> bool {
    if kind == ServerKind::Ruby
        && (private_ruby::active() || private_ruby::present())
        && !private_ruby::verify_installed()
    {
        return false;
    }
    program(kind).is_some_and(|p| {
        p.program == actual.program && p.args == actual.args && p.env == actual.env
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io;

    #[test]
    fn ruby_pins_exclude_automatic_install_and_bundle_composition() {
        let files = ruby_pins();
        assert!(files.iter().any(|p| p.relative == RUBY_ENTRY));
        assert!(files.iter().any(|p| p.relative == "Gemfile.lock"));
        assert!(
            !files
                .iter()
                .any(|p| p.relative.ends_with("ruby-lsp-launcher")
                    || p.relative.ends_with("setup_bundler.rb"))
        );
        let mut names = std::collections::BTreeSet::new();
        assert!(files.iter().all(|p| names.insert(p.relative)
            && !p.executable
            && p.relative.split('/').all(|s| !matches!(s, "" | "." | ".."))));
        assert_eq!(RUBY_ASSETS.iter().map(|a| a.bytes).sum::<u64>(), 273408);
    }
    #[test]
    fn php_probe_requires_pinned_runtime_extension_set() {
        // Pinned Phpactor and production transitive dependencies require these.
        for extension in [
            "mbstring",
            "posix",
            "tokenizer",
            "phar",
            "filter",
            "json",
            "openssl",
            "ctype",
            "iconv",
            "date",
        ] {
            assert!(PHP_PROBE.contains(&format!("'{extension}'")));
            assert!(PHP_PREREQ.contains(extension));
        }
        assert!(PHP_PROBE.contains("!array_filter"));
        assert!(PHP_PROBE.contains("!extension_loaded($e)"));
    }

    #[test]
    fn php_native_windows_not_advertised() {
        assert_eq!(
            offers().iter().any(|o| o.id == PHP_ID),
            !cfg!(windows) && matches!(std::env::consts::OS, "linux" | "macos")
        );
        assert!(prerequisite(ServerKind::Php).is_some());
        if cfg!(windows) {
            assert!(php_runtime(None).is_none());
        }
    }
    #[test]
    fn ruby_command_has_no_global_package_manager_and_exact_bundle() {
        let root = Path::new(if cfg!(windows) {
            "C:/local/ruby-lsp"
        } else {
            "/local/ruby-lsp"
        });
        let runtime = RubyRuntime {
            binary: root.join("ruby"),
            gem_dir: root.join("runtime-gems"),
        };
        let command = ruby_program(runtime, root).unwrap();
        assert_eq!(command.args[0], "-rbundler/setup");
        assert!(Path::new(&command.args[1]).ends_with(Path::new(RUBY_ENTRY)));
        assert!(
            command
                .env
                .iter()
                .any(|(k, v)| k == "BUNDLE_FROZEN" && v == "true")
        );
        assert!(
            command
                .env
                .iter()
                .any(|(k, v)| k == "GEM_HOME" && v == root.as_os_str())
        );
        assert!(
            !command
                .args
                .iter()
                .any(|s| s.contains("install") || s.contains("update"))
        );
    }
    #[test]
    fn fixed_gzip_range_extracts_only_pinned_file_and_rejects_stale_offset() {
        use std::io::Write;
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(b"headerabcfooter").unwrap();
        let packed = encoder.finish().unwrap();
        let mut archive = tempfile::tempfile().unwrap();
        archive.write_all(b"outer").unwrap();
        archive.write_all(&packed).unwrap();
        archive.write_all(b"other members").unwrap();
        let pin = FilePin {
            relative: "gems/example/lib/test.rb",
            bytes: 3,
            sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
            executable: false,
        };
        let member = GemMember { offset: 6, pin };
        let stop = AtomicBool::new(false);
        let target = tempfile::tempdir().unwrap();
        extract_gem_archive(
            target.path(),
            &mut archive,
            5,
            packed.len() as u64,
            15,
            std::slice::from_ref(&member),
            &stop,
        )
        .unwrap();
        verify_tree(target.path(), std::slice::from_ref(&pin)).unwrap();
        let bad = GemMember { offset: 7, pin };
        assert!(
            extract_gem_archive(
                tempfile::tempdir().unwrap().path(),
                &mut archive,
                5,
                packed.len() as u64,
                15,
                std::slice::from_ref(&bad),
                &stop
            )
            .is_err()
        );
    }

    // Real upstream assets are never downloaded by the test suite. An
    // integration audit may supply already hash-verified local inputs.
    #[test]
    fn real_rubygems_extract_if_verified_fixtures_supplied() {
        let Some(fixtures) = std::env::var_os("RUSTCODE_PROVIDER_RUBY_FIXTURES").map(PathBuf::from)
        else {
            return;
        };
        let target = tempfile::tempdir().unwrap();
        let stop = AtomicBool::new(false);
        for (index, (offset, packed, expanded, members)) in [
            (2560, 146506, 770048, pins::RUBY_MEMBERS),
            (5632, 113958, 1401856, pins::PROTOCOL_MEMBERS),
        ]
        .into_iter()
        .enumerate()
        {
            let pin = RUBY_ASSETS[index];
            let mut archive = File::open(fixtures.join(pin.name)).unwrap();
            crate::lsp::managed::verified_copy(
                &mut archive,
                io::sink(),
                pin.bytes,
                pin.sha256,
                &stop,
                Failure::Integrity,
            )
            .unwrap();
            extract_gem_archive(
                target.path(),
                &mut archive,
                offset,
                packed,
                expanded,
                members,
                &stop,
            )
            .unwrap();
        }
        for (bytes, pin) in pins::LOCAL_FILES {
            write_pinned_file(target.path(), pin, *bytes, &stop).unwrap();
        }
        verify_ruby(target.path()).unwrap();
    }

    #[test]
    fn skipped_member_bytes_fail_closed() {
        assert_eq!(
            skip_exact(&mut io::Cursor::new([1, 2]), 3, &AtomicBool::new(false)),
            Err(Failure::Integrity)
        );
        assert_eq!(
            skip_exact(&mut io::Cursor::new([1, 2]), 1, &AtomicBool::new(true)),
            Err(Failure::Cancelled)
        );
    }
}
