//! Pinned private Java and .NET runtimes; no system installer or PATH mutation.
use std::{
    fs::File,
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
};

use super::{
    discover::ServerKind,
    managed::Failure,
    pinned_archive::{self, RangePin},
    process::Program,
    provision::{self, AssetInfo, FilePin, Offer},
};

#[derive(Clone, Copy)]
struct Package {
    id: &'static str,
    asset: AssetInfo,
    files: &'static str,
    aliases: &'static str,
    zip: bool,
}
struct Manifest {
    files: Vec<FilePin>,
    ranges: Vec<RangePin>,
    aliases: Vec<&'static str>,
}
fn next(fields: &mut impl Iterator<Item = &'static str>) -> Result<&'static str, Failure> {
    fields.next().ok_or(Failure::Integrity)
}
fn number(s: &str) -> Result<u64, Failure> {
    s.parse().map_err(|_| Failure::Integrity)
}
fn flag(s: &str) -> Result<bool, Failure> {
    match s {
        "0" => Ok(false),
        "1" => Ok(true),
        _ => Err(Failure::Integrity),
    }
}
fn pin(fields: &mut impl Iterator<Item = &'static str>) -> Result<FilePin, Failure> {
    Ok(FilePin {
        relative: next(fields)?,
        bytes: number(next(fields)?)?,
        sha256: next(fields)?,
        executable: flag(next(fields)?)?,
    })
}
impl Package {
    fn manifest(self) -> Result<Manifest, Failure> {
        let mut files = Vec::new();
        let mut ranges = Vec::new();
        let mut aliases = Vec::new();
        for row in self.files.lines() {
            let mut f = row.split('\t');
            files.push(pin(&mut f)?);
            ranges.push(RangePin {
                offset: number(next(&mut f)?)?,
                packed_bytes: number(next(&mut f)?)?,
                deflate: flag(next(&mut f)?)?,
            });
            if f.next().is_some() {
                return Err(Failure::Integrity);
            }
        }
        for row in self.aliases.lines() {
            let mut f = row.split('\t');
            let p = pin(&mut f)?;
            let source = next(&mut f)?;
            if f.next().is_some()
                || !files[..ranges.len()].iter().any(|s| {
                    s.relative == source
                        && s.bytes == p.bytes
                        && s.sha256 == p.sha256
                        && s.executable == p.executable
                })
            {
                return Err(Failure::Integrity);
            }
            files.push(p);
            aliases.push(source);
        }
        Ok(Manifest {
            files,
            ranges,
            aliases,
        })
    }

    fn verify(self, root: &Path) -> Result<(), Failure> {
        self.verify_files(root, &self.manifest()?.files)
    }

    fn verify_files(self, root: &Path, pins: &[FilePin]) -> Result<(), Failure> {
        if self.id == "kotlin-lsp-271.6135.0" {
            provision::verify_kotlin_tree(root, pins)
        } else {
            provision::verify_tree(root, pins)
        }
    }

    /// Cheap fixed-directory locator. Exact bytes are checked only on launch
    /// (or explicit setup-manager verification), not during ordinary discovery.
    fn installed(self) -> Option<PathBuf> {
        provision::private_dir(self.id)
    }

    fn verify_installed(self) -> Result<(), Failure> {
        let root = self.installed().ok_or(Failure::Storage)?;
        self.verify(&root)
    }

    fn install(self, stop: &AtomicBool) -> Result<(), Failure> {
        let m = self.manifest()?;
        provision::install_private(
            self.id,
            stop,
            |root| self.verify_files(root, &m.files),
            |root| {
                let mut archive = tempfile::tempfile_in(root).map_err(|_| Failure::Storage)?;
                provision::download_verified(&self.asset, &mut archive, stop)?;
                let n = m.ranges.len();
                if self.zip {
                    pinned_archive::extract_zip(
                        &mut archive,
                        root,
                        &m.files[..n],
                        &m.ranges,
                        stop,
                    )?;
                } else {
                    pinned_archive::extract_targz(
                        &mut archive,
                        root,
                        &m.files[..n],
                        &m.ranges,
                        stop,
                    )?;
                }
                // A pinned symlink in the original distribution is represented by
                // an independent regular file with the exact target digest.
                // Never create or follow archive-supplied paths/symlinks.
                for (p, source) in m.files[n..].iter().zip(&m.aliases) {
                    let input = File::open(root.join(source)).map_err(|_| Failure::Storage)?;
                    provision::write_pinned_file(root, p, input, stop)?;
                }
                Ok(())
            },
        )
    }
}

include!("jvm_pins/packages.rs");

fn java_runtime() -> Option<Package> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => Some(JAVA_LINUX),
        ("windows", "x86_64") => Some(JAVA_WIN),
        ("macos", "x86_64") => Some(JAVA_MAC_X64),
        ("macos", "aarch64") => Some(JAVA_MAC_ARM64),
        _ => None,
    }
}

#[cfg(target_os = "macos")]
fn macos_supported() -> bool {
    let mut value = [0u8; 64];
    let mut size = value.len();
    // SAFETY: fixed name, bounded writable buffer and matching length pointer.
    let rc = unsafe {
        libc::sysctlbyname(
            c"kern.osproductversion".as_ptr(),
            value.as_mut_ptr().cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    rc == 0
        && size > 1
        && size <= value.len()
        && std::str::from_utf8(&value[..size - 1])
            .ok()
            .and_then(|s| s.split('.').next())
            .and_then(|s| s.parse::<u32>().ok())
            .is_some_and(|v| matches!(v, 15 | 26 | 27))
}

fn dotnet_runtime() -> Option<Package> {
    #[cfg(target_os = "macos")]
    if !macos_supported() {
        return None;
    }
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => Some(DOTNET_LINUX),
        ("windows", "x86_64") => Some(DOTNET_WIN),
        ("macos", "x86_64") => Some(DOTNET_MAC_X64),
        ("macos", "aarch64") => Some(DOTNET_MAC_ARM64),
        _ => None,
    }
}

fn kotlin_runtime() -> Option<Package> {
    // Linux x64 and macOS ARM64 were verified natively. Windows x64
    // is enabled only in a release built after its hosted native review.
    // Intel Mac is also enabled only after target-native hosted release review.
    if !cfg!(any(all(target_os = "linux", target_arch = "x86_64"),
                all(target_os = "macos", target_arch = "aarch64"),
                all(target_os = "windows", target_arch = "x86_64", rustcode_kotlin_windows_verified),
                all(target_os = "macos", target_arch = "x86_64", rustcode_kotlin_macos_intel_verified))) {
        return None;
    }
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => Some(KOTLIN_LINUX),
        ("windows", "x86_64") => Some(KOTLIN_WIN),
        ("macos", "x86_64") => Some(KOTLIN_MAC_X64),
        ("macos", "aarch64") => Some(KOTLIN_MAC_ARM64),
        _ => None,
    }
}

pub(super) fn offers() -> Vec<Offer> {
    let mut offers = Vec::new();
    if let Some(runtime) = java_runtime() {
        let assets: &'static [AssetInfo] = match runtime.asset.name {
            x if x == JAVA_LINUX.asset.name => &[JAVA_LINUX.asset, JDTLS.asset],
            x if x == JAVA_WIN.asset.name => &[JAVA_WIN.asset, JDTLS.asset],
            x if x == JAVA_MAC_X64.asset.name => &[JAVA_MAC_X64.asset, JDTLS.asset],
            _ => &[JAVA_MAC_ARM64.asset, JDTLS.asset],
        };
        offers.push(Offer {
            id: "jdtls",
            kinds: &[ServerKind::Java],
            name: "Eclipse JDT LS",
            publisher: "Eclipse Foundation / Amazon Corretto",
            version: "1.64.0 / JDK 25.0.5.1.2",
            release_page: "https://download.eclipse.org/jdtls/milestones/1.64.0/",
            prerequisite: "Private JDK included; project dependencies may require network",
            assets,
        });
    }
    if let Some(runtime) = dotnet_runtime() {
        let assets: &'static [AssetInfo] = match runtime.asset.name {
            x if x == DOTNET_LINUX.asset.name => &[DOTNET_LINUX.asset, CSHARP_LS.asset],
            x if x == DOTNET_WIN.asset.name => &[DOTNET_WIN.asset, CSHARP_LS.asset],
            x if x == DOTNET_MAC_X64.asset.name => &[DOTNET_MAC_X64.asset, CSHARP_LS.asset],
            _ => &[DOTNET_MAC_ARM64.asset, CSHARP_LS.asset],
        };
        offers.push(Offer {id:"csharp-ls", kinds:&[ServerKind::CSharp], name:"csharp-ls",
            publisher:"razzmatazz / Microsoft", version:"0.30.0 / .NET SDK 11.0.101",
            release_page:"https://www.nuget.org/packages/csharp-ls/0.30.0",
            prerequisite:"Private .NET SDK included; supported OS and native runtime dependencies required",assets});
    }
    if let Some(runtime) = kotlin_runtime() {
        let assets: &'static [AssetInfo] = match runtime.asset.name {
            x if x == KOTLIN_LINUX.asset.name => &[KOTLIN_LINUX.asset],
            x if x == KOTLIN_WIN.asset.name => &[KOTLIN_WIN.asset],
            x if x == KOTLIN_MAC_X64.asset.name => &[KOTLIN_MAC_X64.asset],
            _ => &[KOTLIN_MAC_ARM64.asset],
        };
        offers.push(Offer {
            id:"kotlin-lsp", kinds:&[ServerKind::Kotlin], name:"JetBrains Kotlin LSP",
            publisher:"JetBrains", version:"271.6135.0 (EAP)",
            release_page:"https://github.com/Kotlin/kotlin-lsp/releases/tag/kotlin-lsp/v271.6135.0",
            prerequisite:"Direct official standalone archive; bundled JBR; ~1.6GB transient disk space; alpha/EAP",
            assets,
        });
    }
    offers
}

pub(super) fn prerequisite(kind: ServerKind) -> Option<&'static str> {
    match kind {
        ServerKind::Swift => {
            Some("Swift toolchain / SourceKit-LSP; platform SDK and native build tools")
        }
        ServerKind::Kotlin if kotlin_runtime().is_none() => Some(
            "JetBrains Kotlin LSP: private setup requires a target-native verified release; external setup otherwise",
        ),
        ServerKind::CSharp if dotnet_runtime().is_none() => {
            Some(".NET 11 SDK; supported OS required (macOS 15 or later supported releases)")
        }
        ServerKind::Java if java_runtime().is_none() => Some("Java 25 JDK and Eclipse JDT LS"),
        _ => None,
    }
}

pub(super) fn install(id: &str, stop: &AtomicBool) -> Result<(), Failure> {
    match id {
        "jdtls" => {
            java_runtime().ok_or(Failure::Prerequisite)?.install(stop)?;
            JDTLS.install(stop)
        }
        "csharp-ls" => {
            dotnet_runtime()
                .ok_or(Failure::Prerequisite)?
                .install(stop)?;
            CSHARP_LS.install(stop)?;
            provision::private_state_dir("dotnet-cli-11.0.101")?;
            provision::private_state_dir("dotnet-nuget-11.0.101")?;
            Ok(())
        }
        "kotlin-lsp" => {
            let package = kotlin_runtime().ok_or(Failure::Prerequisite)?;
            kotlin_state(true)?;
            package.install(stop)
        }
        _ => Err(Failure::Unsupported),
    }
}

fn java_program() -> Option<Program> {
    let runtime = java_runtime()?.installed()?;
    let server = JDTLS.installed()?;
    let (home, java, config) = match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => (
            "amazon-corretto-25.0.5.1.2-linux-x64",
            "bin/java",
            "config_linux",
        ),
        ("windows", "x86_64") => ("jdk25.0.5_1", "bin/java.exe", "config_win"),
        ("macos", "x86_64") => (
            "amazon-corretto-25.jdk/Contents/Home",
            "bin/java",
            "config_mac",
        ),
        ("macos", "aarch64") => (
            "amazon-corretto-25.jdk/Contents/Home",
            "bin/java",
            "config_mac_arm",
        ),
        _ => return None,
    };
    let program = provision::fixed_file(&runtime, &format!("{home}/{java}"))?;
    let launcher = provision::fixed_file(&server, "plugins/org.eclipse.equinox.launcher_1.8.0.v20260804-1928.jar")?;
    let home = super::text::normalize(&runtime.join(home));
    let server = super::text::normalize(&server);
    let configuration = server.join(config);
    let launcher = super::text::normalize(&launcher);
    let program = super::text::normalize(&program);
    Some(Program {
        program,
        args: vec![
            "-Declipse.application=org.eclipse.jdt.ls.core.id1".into(),
            "-Dosgi.bundles.defaultStartLevel=4".into(),
            "-Declipse.product=org.eclipse.jdt.ls.core.product".into(),
            "-Dosgi.checkConfiguration=true".into(),
            format!(
                "-Dosgi.sharedConfiguration.area={}",
                configuration.to_str()?
            ),
            "-Dosgi.sharedConfiguration.area.readOnly=true".into(),
            "-Dosgi.configuration.cascaded=true".into(),
            "-Xmx1G".into(),
            "-Xms128m".into(),
            "--add-modules=ALL-SYSTEM".into(),
            "--add-opens".into(),
            "java.base/java.util=ALL-UNNAMED".into(),
            "--add-opens".into(),
            "java.base/java.lang=ALL-UNNAMED".into(),
            "-jar".into(),
            launcher.to_str()?.into(),
        ],
        env: vec![("JAVA_HOME".into(), home.into_os_string())],
    })
}

fn csharp_program() -> Option<Program> {
    let runtime = dotnet_runtime()?.installed()?;
    let server = CSHARP_LS.installed()?;
    let exe = super::text::normalize(&provision::fixed_file(&runtime, if cfg!(windows) { "dotnet.exe" } else { "dotnet" })?);
    let dll = super::text::normalize(&provision::fixed_file(&server, "tools/net11.0/any/CSharpLanguageServer.dll")?);
    let runtime = super::text::normalize(&runtime);
    // Nothing is installed outside the app-managed data; .NET first-run,
    // NuGet cache and temporary support files use explicit private state.
    let cli_home = super::text::normalize(&provision::private_state_dir("dotnet-cli-11.0.101").ok()?);
    let nuget = super::text::normalize(&provision::private_state_dir("dotnet-nuget-11.0.101").ok()?);
    Some(Program {
        program: exe.clone(),
        args: vec![dll.to_str()?.into(), "server".into(), "--stdio".into()],
        env: vec![
            ("DOTNET_ROOT".into(), runtime.into_os_string()),
            ("DOTNET_HOST_PATH".into(), exe.into_os_string()),
            ("DOTNET_CLI_HOME".into(), cli_home.into_os_string()),
            ("NUGET_PACKAGES".into(), nuget.into_os_string()),
            ("DOTNET_MULTILEVEL_LOOKUP".into(), "0".into()),
            ("DOTNET_NOLOGO".into(), "1".into()),
            ("DOTNET_CLI_TELEMETRY_OPTOUT".into(), "1".into()),
            ("DOTNET_SKIP_FIRST_TIME_EXPERIENCE".into(), "1".into()),
        ],
    })
}

const KOTLIN_STATE: &str = "kotlin-lsp-state-271.6135.0";

// The native server's Java/JetBrains preferences use the JVM user.home rather
// than the inherited HOME. Keep both, together with native XDG and tmp paths,
// under an application-owned directory separate from the immutable package.
fn kotlin_state(create: bool) -> Result<PathBuf, Failure> {
    let root = super::managed::root(create)?.join(KOTLIN_STATE);
    let root = super::text::normalize(&root);
    // IJ_JAVA_OPTIONS is parsed by the upstream launcher. Quotes around paths
    // with spaces are tested. Reject literal quote/backslash/control chars
    // rather than guessing at their escaping grammar. Windows native paths
    // use backslashes, so only local disk paths are permitted and JVM option
    // values use forward slashes, exactly as in the hosted native gate.
    let text = root.to_str().ok_or(Failure::Prerequisite)?;
    #[cfg(windows)]
    let text = {
        let b = text.as_bytes();
        if b.len() < 3 || !b[0].is_ascii_alphabetic() || b[1] != b':' || !matches!(b[2], b'\\' | b'/') {
            return Err(Failure::Prerequisite);
        }
        text.replace('\\', "/")
    };
    if text
        .chars()
        .any(|c| c.is_control() || matches!(c, '"' | '\\' | '\''))
    {
        return Err(Failure::Prerequisite);
    }
    let checked = |path: &Path| {
        if create {
            crate::update::ensure_managed_directory(path).map_err(|_| Failure::Storage)?;
        }
        if !super::managed::plain_dir(path) || !crate::update::private_data_member(path) {
            return Err(Failure::Storage);
        }
        Ok(())
    };
    checked(&root)?;
    for name in ["cache", "config", "data", "tmp"] {
        checked(&root.join(name))?;
    }
    #[cfg(windows)]
    for name in ["appdata", "localappdata"] {
        checked(&root.join(name))?;
    }
    Ok(root)
}

fn kotlin_program() -> Option<Program> {
    let package = kotlin_runtime()?.installed()?;
    let (exe, options, root) = if cfg!(windows) {
        (
            super::text::normalize(&provision::fixed_file(&package, "bin/intellij-server.exe")?),
            super::text::normalize(&provision::fixed_file(&package, "bin/intellij-server.exe.vmoptions")?),
            super::text::normalize(&package),
        )
    } else {
        (
            super::text::normalize(&provision::fixed_file(&package, "kotlin-server-271.6135.0/bin/intellij-server")?),
            super::text::normalize(&provision::fixed_file(&package, "kotlin-server-271.6135.0/bin/intellij-server.vmoptions")?),
            super::text::normalize(&package).join("kotlin-server-271.6135.0"),
        )
    };
    let state = kotlin_state(false).ok()?;
    let jbr = root.join(if cfg!(target_os = "macos") { "jbr/Contents/Home" } else { "jbr" });
    let tmp = state.join("tmp");
    let vm_state = format!(
        "-Duser.home=\"{}\" -Djava.io.tmpdir=\"{}\"",
        kotlin_jvm_option_path(&state)?,
        kotlin_jvm_option_path(&tmp)?
    );
    let program = Program {
        program: exe,
        args: vec!["--stdio".into()],
        env: vec![
            ("_JDK".into(), jbr.clone().into_os_string()),
            ("JDK_HOME".into(), jbr.clone().into_os_string()),
            ("JAVA_HOME".into(), jbr.into_os_string()),
            ("_VM_OPTIONS".into(), options.into_os_string()),
            ("HOME".into(), state.clone().into_os_string()),
            (
                "XDG_CACHE_HOME".into(),
                state.join("cache").into_os_string(),
            ),
            (
                "XDG_CONFIG_HOME".into(),
                state.join("config").into_os_string(),
            ),
            ("XDG_DATA_HOME".into(), state.join("data").into_os_string()),
            ("TMPDIR".into(), tmp.into_os_string()),
            ("IJ_JAVA_OPTIONS".into(), vm_state.into()),
        ],
    };
    #[cfg(target_os = "macos")]
    let program = {
        let mut program = program;
        program.env.extend([
            ("PATH".into(), "/usr/bin:/bin".into()),
            ("LANG".into(), "en_US.UTF-8".into()),
        ]);
        program
    };
    #[cfg(windows)]
    let program = {
        let mut program = program;
        let system = kotlin_system_directory()?;
        let windows = system.parent()?;
        let profile = state.to_str()?;
        program.env.extend([
            ("PATH".into(), system.clone().into_os_string()),
            ("SystemRoot".into(), windows.as_os_str().to_owned()),
            ("WINDIR".into(), windows.as_os_str().to_owned()),
            ("USERPROFILE".into(), state.clone().into_os_string()),
            ("HOMEDRIVE".into(), profile.get(..2)?.into()),
            ("HOMEPATH".into(), profile.get(2..)?.replace('/', "\\").into()),
            ("APPDATA".into(), state.join("appdata").into_os_string()),
            ("LOCALAPPDATA".into(), state.join("localappdata").into_os_string()),
            ("TEMP".into(), state.join("tmp").into_os_string()),
            ("TMP".into(), state.join("tmp").into_os_string()),
        ]);
        program
    };
    Some(program)
}

fn kotlin_jvm_option_path(path: &Path) -> Option<String> {
    let path = path.to_str()?;
    #[cfg(windows)]
    let path = path.replace('\\', "/");
    #[cfg(windows)]
    { Some(path) }
    #[cfg(not(windows))]
    { Some(path.to_owned()) }
}

#[cfg(windows)]
fn kotlin_system_directory() -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetSystemDirectoryW(buffer: *mut u16, size: u32) -> u32;
    }
    let mut buffer = vec![0u16; 32_768];
    // SAFETY: buffer has the supplied capacity in writable UTF-16 code units.
    let len = unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
    if len == 0 || len >= buffer.len() {
        return None;
    }
    let path = PathBuf::from(std::ffi::OsString::from_wide(&buffer[..len]));
    (path.is_absolute() && path.is_dir() && path.file_name()?.eq_ignore_ascii_case("System32"))
        .then_some(path)
}

pub(super) fn program(kind: ServerKind) -> Option<Program> {
    match kind {
        ServerKind::Java => java_program(),
        ServerKind::CSharp => csharp_program(),
        ServerKind::Kotlin => kotlin_program(),
        _ => None,
    }
}
pub(super) fn present(kind: ServerKind) -> bool {
    let id = match kind {
        ServerKind::Java => JDTLS.id,
        ServerKind::CSharp => CSHARP_LS.id,
        ServerKind::Kotlin => match kotlin_runtime() {
            Some(package) => package.id,
            None => return false,
        },
        _ => return false,
    };
    super::managed::root(false).ok().is_some_and(|base| {
        !std::fs::symlink_metadata(base.join(id))
            .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
    })
}

pub(super) fn validate_launch(kind: ServerKind, actual: &Program) -> bool {
    let Some(expected) = program(kind) else {
        return false;
    };
    if actual.program != expected.program || actual.args != expected.args || actual.env != expected.env {
        return false;
    }
    // Exact original Program is supplied by the common wrapper. Verify every
    // pinned file once after path/argument/environment comparison.
    match kind {
        ServerKind::Java => java_runtime().is_some_and(|p| p.verify_installed().is_ok())
            && JDTLS.verify_installed().is_ok(),
        ServerKind::CSharp => dotnet_runtime().is_some_and(|p| p.verify_installed().is_ok())
            && CSHARP_LS.verify_installed().is_ok(),
        ServerKind::Kotlin => kotlin_runtime().is_some_and(|p| p.verify_installed().is_ok()),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn all_manifests_parse() {
        for package in [
            JDTLS,
            JAVA_LINUX,
            JAVA_WIN,
            JAVA_MAC_X64,
            JAVA_MAC_ARM64,
            CSHARP_LS,
            DOTNET_LINUX,
            DOTNET_WIN,
            DOTNET_MAC_X64,
            DOTNET_MAC_ARM64,
            KOTLIN_LINUX,
            KOTLIN_WIN,
            KOTLIN_MAC_X64,
            KOTLIN_MAC_ARM64,
        ] {
            let m = package.manifest().unwrap();
            assert!(!m.files.is_empty());
            assert_eq!(m.files.len(), m.ranges.len() + m.aliases.len());
            let cap = if package.id == "kotlin-lsp-271.6135.0" {
                1536
            } else {
                1024
            };
            assert!(m.files.iter().map(|p| p.bytes).sum::<u64>() <= cap * 1024 * 1024);
        }
    }
}
