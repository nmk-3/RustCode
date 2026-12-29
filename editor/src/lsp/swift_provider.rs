//! Exact Swift.org 6.4.4 Ubuntu24.04 x86_64 toolchain, SourceKit-LSP included.
//! Swift is the only provider using pre-audited internal symlinks and a larger
//! archive. Neither allowance applies to the generic provisioning pipeline.
use super::{discover::ServerKind, managed::Failure, process::Program, provision::Offer};
use std::sync::atomic::AtomicBool;

pub(super) fn offers() -> Vec<Offer> {
    #[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
    if linux::available() {
        return vec![linux::OFFER];
    }
    Vec::new()
}

pub(super) fn prerequisite(kind: ServerKind) -> Option<&'static str> {
    if kind != ServerKind::Swift {
        return None;
    }
    if cfg!(windows) {
        return Some(
            "Swift toolchain / SourceKit-LSP; Visual Studio 2022 C++ tools, Windows SDK, Python 3.10, Git, Developer Mode; external setup",
        );
    }
    if cfg!(target_os = "macos") {
        return Some(
            "Swift toolchain / SourceKit-LSP; Apple SDK / Xcode or Command Line Tools; external setup",
        );
    }
    #[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
    if linux::available() {
        return None;
    }
    Some(
        "Swift private setup: Ubuntu 24.04 x86_64 and required native runtime libraries only; external setup otherwise",
    )
}

pub(super) fn install(id: &str, stop: &AtomicBool) -> Result<(), Failure> {
    if id != "sourcekit-lsp" {
        return Err(Failure::Unsupported);
    }
    #[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
    {
        linux::install(stop)
    }
    #[cfg(not(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu")))]
    {
        let _ = stop;
        Err(Failure::Prerequisite)
    }
}

pub(super) fn program(kind: ServerKind) -> Option<Program> {
    if kind != ServerKind::Swift {
        return None;
    }
    #[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
    {
        linux::program()
    }
    #[cfg(not(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu")))]
    {
        None
    }
}

pub(super) fn present(kind: ServerKind) -> bool {
    if kind != ServerKind::Swift { return false; }
    #[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
    { linux::present() }
    #[cfg(not(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu")))]
    { false }
}
pub(super) fn validate_launch(kind: ServerKind, actual: &Program) -> bool {
    let Some(expected) = program(kind) else { return false; };
    if actual.program != expected.program || actual.args != expected.args || actual.env != expected.env {
        return false;
    }
    #[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
    { linux::validate_tree() }
    #[cfg(not(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu")))]
    { false }
}

#[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
mod linux {
    use super::*;
    use crate::lsp::{
        managed,
        pinned_archive::{self, RangePin},
        provision::{self, AssetInfo, FilePin},
    };
    use std::{
        collections::{BTreeMap, BTreeSet},
        ffi::CString,
        fs::{self, File},
        io::Read,
        os::unix::{
            ffi::OsStrExt,
            fs::{MetadataExt, symlink},
        },
        path::{Component, Path, PathBuf},
        time::Duration,
    };

    const ID: &str = "swift-6.4.4-ubuntu24.04-x86_64";
    const STATE: &str = "swift-state-6.4.4";
    const TOOLCHAIN: &str = "swift-6.4.4-RELEASE-ubuntu24.04";
    const FILES: &str = include_str!("swift_pins/files.tsv");
    const LINKS: &str = include_str!("swift_pins/links.tsv");
    // Runtime downloads are pinned to the exact archive whose detached
    // signature was verified with the official Swift 6.x release key:
    // 52BB7E3DE28A71BE22EC05FFEF80A866B47A981F
    const ASSET: AssetInfo = AssetInfo {
        name: "swift-6.4.4-RELEASE-ubuntu24.04.tar.gz",
        url: "https://download.swift.org/swift-6.4.4-release/ubuntu2404/swift-6.4.4-RELEASE/swift-6.4.4-RELEASE-ubuntu24.04.tar.gz",
        bytes: 1_126_350_734,
        sha256: "d43c5cd756284117b617ffc7a2bfa262073c2777eb13c26ef5f2fc68b6e28ef6",
    };
    const TREE_BYTES: u64 = 3_711_857_643;
    const FILE_COUNT: usize = 2281;
    const LINK_COUNT: usize = 39;
    const MIN_FREE: u64 = ASSET.bytes + TREE_BYTES + 64 * 1024 * 1024;
    pub(super) const OFFER: Offer = Offer {
        id: "sourcekit-lsp",
        kinds: &[ServerKind::Swift],
        name: "Swift / SourceKit-LSP",
        publisher: "Swift Project",
        version: "6.4.4 (Ubuntu 24.04 x86_64)",
        release_page: "https://www.swift.org/install/linux/ubuntu/24_04/",
        prerequisite: "Ubuntu 24.04 x64; native runtime libraries; at least 4.91 GB transient storage (3.72 GB installed). No OS packages installed.",
        assets: &[ASSET],
    };

    pub(super) fn available() -> bool {
        // Cache system prerequisites for this app session, not every UI frame.
        static AVAILABLE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *AVAILABLE.get_or_init(check_available)
    }
    fn check_available() -> bool {
        let mut release = String::new();
        if File::open("/etc/os-release")
            .and_then(|f| f.take(8193).read_to_string(&mut release))
            .is_err()
            || release.len() > 8192
        {
            return false;
        }
        let get = |key: &str| {
            release.lines().find_map(|l| {
                let (k, v) = l.split_once('=')?;
                (k == key).then_some(v.trim_matches('"'))
            })
        };
        if get("ID") != Some("ubuntu") || get("VERSION_ID") != Some("24.04") {
            return false;
        }
        // Official native toolchain's actual tested host dependencies.
        // Check only fixed trusted system locations; do not install anything.
        [
            "libsqlite3.so.0",
            "libncurses.so.6",
            "libtinfo.so.6",
            "libstdc++.so.6",
            "libgcc_s.so.1",
            "libm.so.6",
            "libc.so.6",
            "libz.so.1",
            "libuuid.so.1",
            "libcurl.so.4",
            "libxml2.so.2",
            "libedit.so.2",
            "libpython3.12.so.1.0",
        ]
        .iter()
        .all(|lib| {
            ["/lib/x86_64-linux-gnu", "/usr/lib/x86_64-linux-gnu"]
                .iter()
                .any(|dir| Path::new(dir).join(lib).is_file())
        })
    }

    // The large archive is a single fixed allowlisted exception. Do not use
    // arbitrary URL/size parameters or loosen the ordinary 512MiB asset cap.
    fn download(output: &mut File, stop: &AtomicBool) -> Result<(), Failure> {
        managed::running(stop)?;
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .user_agent(concat!("RustCode/", env!("CARGO_PKG_VERSION")))
            .https_only(true)
            .max_redirects(0)
            .timeout_connect(Some(Duration::from_secs(10)))
            .timeout_global(Some(Duration::from_secs(1800)))
            .timeout_recv_body(Some(Duration::from_secs(1800)))
            .build()
            .into();
        let mut response = agent.get(ASSET.url).call().map_err(|_| Failure::Network)?;
        if response.status() != 200 {
            return Err(Failure::Network);
        }
        managed::verified_copy(
            response.body_mut().as_reader(),
            output,
            ASSET.bytes,
            ASSET.sha256,
            stop,
            Failure::Network,
        )
    }

    // Disk check for the same filesystem hosting the private immutable stage.
    fn disk_ok(root: &Path) -> Result<(), Failure> {
        let path = CString::new(root.as_os_str().as_bytes()).map_err(|_| Failure::Storage)?;
        // SAFETY: statvfs writes a struct to the supplied, valid buffer.
        let mut result = std::mem::MaybeUninit::<libc::statvfs>::uninit();
        if unsafe { libc::statvfs(path.as_ptr(), result.as_mut_ptr()) } != 0 {
            return Err(Failure::Storage);
        }
        // SAFETY: on successful statvfs the output structure is initialized.
        let data = unsafe { result.assume_init() };
        if data
            .f_bavail
            .checked_mul(data.f_frsize)
            .is_none_or(|n| n < MIN_FREE)
        {
            return Err(Failure::Storage);
        }
        Ok(())
    }

    fn safe_name(name: &str) -> bool {
        !name.is_empty()
            && name.len() <= 1024
            && name.split('/').all(|s| {
                !s.is_empty()
                    && s.len() <= 160
                    && s != "."
                    && s != ".."
                    && !s.chars().any(|c| c.is_control() || c == '\\')
            })
    }
    fn next(fields: &mut impl Iterator<Item = &'static str>) -> Result<&'static str, Failure> {
        fields.next().ok_or(Failure::Integrity)
    }
    fn n(v: &str) -> Result<u64, Failure> {
        v.parse().map_err(|_| Failure::Integrity)
    }
    #[derive(Clone, Copy)]
    struct LinkPin {
        relative: &'static str,
        target: &'static str,
        text: &'static str,
    }
    struct Manifest {
        files: Vec<FilePin>,
        ranges: Vec<RangePin>,
        links: BTreeMap<&'static str, LinkPin>,
        dirs: BTreeSet<&'static str>,
        file_names: BTreeSet<&'static str>,
    }
    impl Manifest {
        fn new() -> Result<Self, Failure> {
            let mut files = Vec::new();
            let mut ranges = Vec::new();
            let mut links = BTreeMap::new();
            let mut dirs = BTreeSet::new();
            let mut file_names = BTreeSet::new();
            let mut total = 0u64;
            for row in FILES.lines() {
                let mut parts = row.split('\t');
                let relative = next(&mut parts)?;
                let bytes = n(next(&mut parts)?)?;
                let sha256 = next(&mut parts)?;
                let executable = match next(&mut parts)? {
                    "0" => false,
                    "1" => true,
                    _ => return Err(Failure::Integrity),
                };
                let offset = n(next(&mut parts)?)?;
                let packed_bytes = n(next(&mut parts)?)?;
                if next(&mut parts)? != "0"
                    || parts.next().is_some()
                    || !safe_name(relative)
                    || !file_names.insert(relative)
                    || packed_bytes != bytes
                    || crate::update::identity::lower_hex(sha256).is_none()
                {
                    return Err(Failure::Integrity);
                }
                total = total.checked_add(bytes).ok_or(Failure::Integrity)?;
                files.push(FilePin {
                    relative,
                    bytes,
                    sha256,
                    executable,
                });
                ranges.push(RangePin {
                    offset,
                    packed_bytes,
                    deflate: false,
                });
                for (i, _) in relative.match_indices('/') {
                    dirs.insert(&relative[..i]);
                }
            }
            for row in LINKS.lines() {
                let mut parts = row.split('\t');
                let relative = next(&mut parts)?;
                let target = next(&mut parts)?;
                let text = next(&mut parts)?;
                if parts.next().is_some()
                    || !safe_name(relative)
                    || !safe_name(target)
                    || text.is_empty()
                    || text.chars().any(|c| c.is_control() || c == '\\')
                    || Path::new(text).is_absolute()
                    || links
                        .insert(relative, LinkPin {
                            relative,
                            target,
                            text,
                        })
                        .is_some()
                {
                    return Err(Failure::Integrity);
                }
                // Normalize only logical relative components; never consult
                // filesystem links to decide where a link is created.
                let mut resolved = Path::new(relative)
                    .parent()
                    .ok_or(Failure::Integrity)?
                    .to_path_buf();
                for component in Path::new(text).components() {
                    match component {
                        Component::Normal(part) => resolved.push(part),
                        Component::ParentDir => {
                            if !resolved.pop() {
                                return Err(Failure::Integrity);
                            }
                        }
                        _ => return Err(Failure::Integrity),
                    }
                }
                if resolved != Path::new(target) {
                    return Err(Failure::Integrity);
                }
                for (i, _) in relative.match_indices('/') {
                    dirs.insert(&relative[..i]);
                }
            }
            if files.len() != FILE_COUNT || links.len() != LINK_COUNT || total != TREE_BYTES {
                return Err(Failure::Integrity);
            }
            // Prevent any file/dir/link collision, including case aliases.
            // A link cannot be an ancestor of any pinned entry because every
            // ancestor is a known directory and is disjoint from link names.
            let mut seen = BTreeSet::new();
            for name in file_names
                .iter()
                .copied()
                .chain(dirs.iter().copied())
                .chain(links.keys().copied())
            {
                if !seen.insert(name.to_ascii_lowercase()) {
                    return Err(Failure::Integrity);
                }
            }
            let result = Self {
                files,
                ranges,
                links,
                dirs,
                file_names,
            };
            for link in result.links.values() {
                result.resolve(link.target)?;
            }
            Ok(result)
        }
        fn resolve(&self, mut target: &'static str) -> Result<&'static str, Failure> {
            let mut visited = BTreeSet::new();
            while let Some(link) = self.links.get(target) {
                if !visited.insert(target) {
                    return Err(Failure::Integrity);
                }
                target = link.target;
            }
            if !self.file_names.contains(target) && !self.dirs.contains(target) {
                return Err(Failure::Integrity);
            }
            Ok(target)
        }
    }

    fn private_dir(path: &Path) -> bool {
        managed::plain_dir(path) && crate::update::private_data_member(path)
    }
    fn checked_ancestors(root: &Path, name: &str) -> Result<(), Failure> {
        if !private_dir(root) {
            return Err(Failure::Storage);
        }
        let mut current = root.to_path_buf();
        let mut parts = name.split('/').peekable();
        while let Some(part) = parts.next() {
            current.push(part);
            if parts.peek().is_some() && !private_dir(&current) {
                return Err(Failure::Integrity);
            }
        }
        Ok(())
    }

    fn link_identity(meta: &fs::Metadata) -> Result<(u64, u64), Failure> {
        // SAFETY: geteuid just returns the current effective user ID.
        if !meta.file_type().is_symlink()
            || meta.uid() != unsafe { libc::geteuid() }
            || meta.nlink() != 1
        {
            return Err(Failure::Storage);
        }
        Ok((meta.dev(), meta.ino()))
    }
    fn verify(root: &Path, m: &Manifest) -> Result<(), Failure> {
        if !private_dir(root) {
            return Err(Failure::Storage);
        }
        let original = crate::plugin::entry_id(root).map_err(managed::bad)?;
        let root_canonical = root.canonicalize().map_err(managed::bad)?;
        let file_index: BTreeMap<_, _> = m.files.iter().map(|p| (p.relative, p)).collect();
        let mut pending = vec![String::new()];
        let mut seen = BTreeSet::new();
        let mut link_ids = BTreeMap::new();
        let mut target_ids = BTreeMap::new();
        let expected = m.files.len() + m.dirs.len() + m.links.len();
        while let Some(dir) = pending.pop() {
            let path = root.join(&dir);
            if !private_dir(&path) {
                return Err(Failure::Storage);
            }
            let id = crate::plugin::entry_id(&path).map_err(managed::bad)?;
            if !dir.is_empty() {
                target_ids.insert(dir.clone(), id);
            }
            for file in fs::read_dir(&path).map_err(managed::bad)? {
                let item = file.map_err(managed::bad)?;
                let name = item
                    .file_name()
                    .into_string()
                    .map_err(|_| Failure::Integrity)?;
                let relative = if dir.is_empty() {
                    name
                } else {
                    format!("{dir}/{name}")
                };
                if !seen.insert(relative.clone()) || seen.len() > expected {
                    return Err(Failure::Integrity);
                }
                let item_path = item.path();
                let meta = fs::symlink_metadata(&item_path).map_err(managed::bad)?;
                if m.dirs.contains(relative.as_str()) {
                    if !meta.is_dir() || !private_dir(&item_path) {
                        return Err(Failure::Storage);
                    }
                    pending.push(relative);
                } else if let Some(pin) = file_index.get(relative.as_str()) {
                    if !meta.is_file() || meta.file_type().is_symlink() {
                        return Err(Failure::Integrity);
                    }
                    let id = crate::plugin::entry_id(&item_path).map_err(managed::bad)?;
                    provision::verify_pinned_file(root, pin)?;
                    if crate::plugin::entry_id(&item_path).map_err(managed::bad)? != id {
                        return Err(Failure::Storage);
                    }
                    target_ids.insert(relative, id);
                } else if let Some(link) = m.links.get(relative.as_str()) {
                    // Don't traverse a link during the directory walk.
                    let identity = link_identity(&meta)?;
                    if fs::read_link(&item_path).map_err(managed::bad)? != Path::new(link.text)
                        || link_identity(&fs::symlink_metadata(&item_path).map_err(managed::bad)?)?
                            != identity
                    {
                        return Err(Failure::Integrity);
                    }
                    link_ids.insert(link.relative, identity);
                } else {
                    return Err(Failure::Integrity);
                }
            }
            if crate::plugin::entry_id(&path).map_err(managed::bad)? != id {
                return Err(Failure::Storage);
            }
        }
        if seen.len() != expected {
            return Err(Failure::Integrity);
        }
        // Only after all expected entries/links and no extras were verified
        // follow known links to compare canonical resolutions. Targets may be
        // directories but never select the directory walk or extraction paths.
        for link in m.links.values() {
            checked_ancestors(root, link.relative)?;
            let link_path = root.join(link.relative);
            let resolved = m.resolve(link.target)?;
            checked_ancestors(root, resolved)?;
            let target_path = root.join(resolved);
            let target_id = crate::plugin::entry_id(&target_path).map_err(managed::bad)?;
            if target_ids.get(resolved) != Some(&target_id) {
                return Err(Failure::Integrity);
            }
            let identity = link_identity(&fs::symlink_metadata(&link_path).map_err(managed::bad)?)?;
            if link_ids.get(link.relative) != Some(&identity)
                || fs::read_link(&link_path).map_err(managed::bad)? != Path::new(link.text)
                || link_path.canonicalize().map_err(managed::bad)? != root_canonical.join(resolved)
                || crate::plugin::entry_id(&target_path).map_err(managed::bad)? != target_id
                || link_identity(&fs::symlink_metadata(&link_path).map_err(managed::bad)?)?
                    != identity
            {
                return Err(Failure::Integrity);
            }
        }
        for (relative, id) in target_ids {
            checked_ancestors(root, &relative)?;
            if crate::plugin::entry_id(&root.join(relative)).map_err(managed::bad)? != id {
                return Err(Failure::Storage);
            }
        }
        if crate::plugin::entry_id(root).map_err(managed::bad)? != original {
            return Err(Failure::Storage);
        }
        Ok(())
    }

    fn state(create: bool) -> Result<PathBuf, Failure> {
        let root = managed::root(create)?.join(STATE);
        for p in std::iter::once(root.clone()).chain(
            ["cache", "config", "data", "tmp"]
                .iter()
                .map(|n| root.join(n)),
        ) {
            if create {
                crate::update::ensure_managed_directory(&p).map_err(managed::bad)?;
            }
            if !private_dir(&p) {
                return Err(Failure::Storage);
            }
        }
        Ok(root)
    }

    pub(super) fn install(stop: &AtomicBool) -> Result<(), Failure> {
        if !available() {
            return Err(Failure::Prerequisite);
        }
        let m = Manifest::new()?;
        state(true)?;
        provision::install_private(
            ID,
            stop,
            |root| verify(root, &m),
            |root| {
                disk_ok(root)?;
                let mut archive = tempfile::tempfile_in(root).map_err(managed::bad)?;
                download(&mut archive, stop)?;
                extract(&mut archive, root, &m, stop)
            },
        )
    }
    fn extract(archive: &mut File, root: &Path, m: &Manifest, stop: &AtomicBool) -> Result<(), Failure> {
        pinned_archive::extract_targz(archive, root, &m.files, &m.ranges, stop)?;
        // All regular files and directory ancestors exist before a link is created.
        // Never extract a link supplied by an archive.
        for link in m.links.values() {
            managed::running(stop)?;
            checked_ancestors(root, link.relative)?;
            symlink(link.text, root.join(link.relative)).map_err(managed::bad)?;
        }
        Ok(())
    }
    pub(super) fn present() -> bool {
        managed::root(false).ok().is_some_and(|base| {
            !fs::symlink_metadata(base.join(ID))
                .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
        })
    }
    pub(super) fn validate_tree() -> bool {
        Manifest::new().ok().zip(provision::private_dir(ID)).is_some_and(|(manifest, root)| verify(&root, &manifest).is_ok())
    }
    pub(super) fn program() -> Option<Program> {
        if !available() {
            return None;
        }
        let root = provision::private_dir(ID)?;
        // Cheap fixed regular executable path. Verify the entire 3.71GB
        // payload and all 39 exact links once in the launch worker.
        let executable = provision::fixed_file(&root, "swift-6.4.4-RELEASE-ubuntu24.04/usr/bin/sourcekit-lsp")?;
        let toolchain = root.join(TOOLCHAIN);
        let bin = toolchain.join("usr/bin");
        let state = state(false).ok()?;
        let path =
            std::env::join_paths([bin.as_path(), Path::new("/usr/bin"), Path::new("/bin")]).ok()?;
        Some(Program {
            program: executable,
            args: vec![],
            env: vec![
                ("PATH".into(), path),
                (
                    "SOURCEKIT_TOOLCHAIN_PATH".into(),
                    toolchain.into_os_string(),
                ),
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
                ("TMPDIR".into(), state.join("tmp").into_os_string()),
            ],
        })
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        #[ignore = "requires exact official Swift archive and ~3.75 GB disposable disk"]
        fn swift_real_archive_extract_and_verify() {
            let path = std::env::var_os("RUSTCODE_SWIFT_ARCHIVE_FIXTURE").expect("fixture");
            let stop = AtomicBool::new(false);
            let mut archive = File::open(path).unwrap();
            managed::verified_copy(&mut archive, std::io::sink(), ASSET.bytes, ASSET.sha256, &stop, Failure::Integrity).unwrap();
            let root = tempfile::tempdir().unwrap();
            let manifest = Manifest::new().unwrap();
            extract(&mut archive, root.path(), &manifest, &stop).unwrap();
            verify(root.path(), &manifest).unwrap();
            // A changed exact internal link must not be followed/accepted.
            let link = manifest.links.values().next().unwrap();
            let path = root.path().join(link.relative);
            fs::remove_file(&path).unwrap();
            symlink("/etc/passwd", &path).unwrap();
            assert!(verify(root.path(), &manifest).is_err());
        }
        #[test]
        fn swift_manifest_is_exact_and_internal() {
            let m = Manifest::new().unwrap();
            assert_eq!(m.files.len(), FILE_COUNT);
            assert_eq!(m.links.len(), LINK_COUNT);
            assert_eq!(m.files.iter().map(|p| p.bytes).sum::<u64>(), TREE_BYTES);
            assert!(m.links.values().all(|l| m.resolve(l.target).is_ok()));
            assert_eq!(
                m.resolve("swift-6.4.4-RELEASE-ubuntu24.04/usr/bin/clang")
                    .unwrap(),
                "swift-6.4.4-RELEASE-ubuntu24.04/usr/bin/clang-21"
            );
        }
    }
}
