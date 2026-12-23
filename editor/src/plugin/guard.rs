//! 書き込んでよい場所の判定。すべてのファイル操作はここを通す。
//!
//! どの権限があっても、RustCode のデータフォルダー(権限の承認や信頼の設定がある)、
//! ほかのプラグインのフォルダー、RustCode 自身の実行ファイルと起動用のファイル、`.git` の中は
//! 変更できない。リンク、ジャンクション、大文字小文字、短い名前(8.3 形式)は、実際の場所に直して
//! から比べる。入れ子になったプラグインのフォルダーは、いちばん内側の持ち主だけが書ける。
use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};
#[cfg(windows)]
use std::path::Prefix;

const MAX_PATH_CHARS: usize = 4_096;

/// WindowsApps の Python 起動用アプリを通すと、実行中の Python がジョブの外に残ることがある。
/// 同じ PATH に Python 管理ツールの通常の起動ファイルがある場合に限り、そちらを使う。
/// 明示したパスや先に見つかった仮想環境は変えない。
#[cfg(windows)]
pub(super) fn python_launcher(program: PathBuf, search: &std::ffi::OsStr, plugin: &Path) -> PathBuf {
    if !program.file_name().is_some_and(|f| f.eq_ignore_ascii_case("python.exe")) {
        return program;
    }
    let Some(local) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) else { return program };
    let alias = local.join("Microsoft/WindowsApps/python.exe");
    if folded(&program) != folded(&alias) {
        return program;
    }
    let bin = local.join("Python/bin");
    let launcher = bin.join("python.exe");
    if bin.is_absolute()
        && !inside(&bin, plugin)
        && std::env::split_paths(search).any(|entry| folded(&entry) == folded(&bin))
        && probe_is_safe(&bin, None)
        && bin.join("python.exe.__target__").is_file()
        && launcher.is_file()
    {
        return launcher;
    }
    program
}

/// UNC の場所では、この名前のファイルがあるフォルダーの中は変更しない。
#[cfg(windows)]
const MARKERS: [&str; 3] = ["plugin-permissions.json", "trusted-folders.json", "plugin-settings.json"];

#[cfg(windows)]
fn plain_name(name: &str) -> Result<(), &'static str> {
    // "data." や "data " は Windows が "data" として扱い、":" は別のストリームを指す。
    if name.ends_with(['.', ' ']) || name.contains([':', '*', '?', '"', '<', '>', '|']) {
        return Err(crate::i18n::mark("The path contains characters that cannot be used"));
    }
    // "NUL.txt" のように拡張子が付いても、Windows はデバイス(書いても消える、ポートへ出る)として開く。
    let stem = name.split('.').next().unwrap_or(name).trim_end().to_ascii_uppercase();
    let device = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
        || (stem.len() == 4 && (stem.starts_with("COM") || stem.starts_with("LPT")) && stem.ends_with(|c: char| c.is_ascii_digit()));
    if device {
        return Err(crate::i18n::mark("Device names cannot be used"));
    }
    Ok(())
}

/// 存在する部分をリンクをたどって実際の場所にし、まだ存在しない部分をつなげる。
/// `path` は絶対パスで、".." を含んではいけない。
fn real_path(path: &Path) -> Result<PathBuf, &'static str> {
    if path.as_os_str().len() > MAX_PATH_CHARS {
        return Err(crate::i18n::mark("The path is too long"));
    }
    if !path.is_absolute() {
        return Err(crate::i18n::mark("An absolute path is required"));
    }
    for component in path.components() {
        match component {
            Component::ParentDir => return Err(crate::i18n::mark("Paths containing \"..\" cannot be used")),
            #[cfg(windows)]
            Component::Normal(name) => plain_name(&name.to_string_lossy())?,
            _ => {}
        }
    }
    let mut missing: Vec<OsString> = Vec::new();
    let mut existing = path;
    loop {
        match existing.symlink_metadata() {
            Ok(_) => break,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err(crate::i18n::mark("Cannot resolve the path")),
        }
        let (Some(parent), Some(name)) = (existing.parent(), existing.file_name()) else {
            return Err(crate::i18n::mark("Cannot resolve the path"));
        };
        missing.push(name.to_os_string());
        existing = parent;
    }
    // 行き先のないリンクは、どこに書くことになるか分からないので失敗にする。
    let mut real = existing.canonicalize().map_err(|_| crate::i18n::mark("Cannot resolve the path"))?;
    real.extend(missing.iter().rev());
    Ok(real)
}

#[cfg(windows)]
fn is_local(path: &Path) -> bool {
    matches!(path.components().next(), Some(Component::Prefix(p))
        if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
}

#[cfg(not(any(windows, target_os = "macos")))]
fn is_local(path: &Path) -> bool {
    path.is_absolute() && !["/dev", "/proc", "/sys"].iter().any(|dir| path.starts_with(dir))
}

#[cfg(target_os = "macos")]
fn is_local(path: &Path) -> bool {
    path.is_absolute() && !path.components().nth(1).is_some_and(|part|
        ["dev", "proc", "sys"].iter().any(|name| part.as_os_str().eq_ignore_ascii_case(name)))
}

/// ドライブ文字(大文字)。ドライブ文字のないパスは None。
#[cfg(windows)]
fn drive_of(path: &Path) -> Option<u8> {
    match path.components().next()? {
        Component::Prefix(p) => match p.kind() {
            Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => Some(letter.to_ascii_uppercase()),
            _ => None,
        },
        _ => None,
    }
}

#[cfg(windows)]
fn is_network_drive(letter: u8) -> bool {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetDriveTypeW(root: *const u16) -> u32;
    }
    const DRIVE_REMOTE: u32 = 4;
    let root = [u16::from(letter), u16::from(b':'), u16::from(b'\\'), 0];
    // SAFETY: 終端のある文字列を渡すだけ。ドライブの種類は、ネットワークに触れずに分かる。
    unsafe { GetDriveTypeW(root.as_ptr()) == DRIVE_REMOTE }
}

/// `path` が、`root` とは別のネットワークドライブにあるか。
///
/// 切断されたドライブを調べると、UI スレッドが何十秒も戻らない。開いているフォルダー自体が
/// ネットワークドライブにあるときは、その同じドライブだけを許す。
#[cfg(windows)]
pub(crate) fn on_other_network_drive(path: &Path, root: Option<&Path>) -> bool {
    match drive_of(path) {
        Some(letter) => root.and_then(drive_of) != Some(letter) && is_network_drive(letter),
        None => false,
    }
}

#[cfg(not(windows))]
pub(crate) fn on_other_network_drive(_: &Path, _: Option<&Path>) -> bool {
    false
}

/// 存在を調べても、UI スレッドが待たされない場所か(ローカルのドライブか、`anchor` と同じドライブ)。
///
/// `\\サーバー\共有` や、つながらないネットワークドライブは、調べるだけで何十秒も戻らない。
/// PATH の項目や、起動するプログラムの場所を調べる前に使う。
pub(crate) fn probe_is_safe(path: &Path, anchor: Option<&Path>) -> bool {
    is_local(path) && !on_other_network_drive(path, anchor)
}

#[cfg(windows)]
fn folded(path: &Path) -> Vec<String> {
    path.components()
        .map(|c| {
            // "\\?\C:" と "C:"、"\\?\UNC\h\s" と "\\h\s" は同じ場所。
            let text = match c {
                Component::Prefix(p) => match p.kind() {
                    Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => format!("{}:", char::from(letter)),
                    Prefix::UNC(host, share) | Prefix::VerbatimUNC(host, share) => {
                        format!(r"\\{}\{}", host.to_string_lossy(), share.to_string_lossy())
                    }
                    _ => c.as_os_str().to_string_lossy().into_owned(),
                },
                _ => c.as_os_str().to_string_lossy().into_owned(),
            };
            text.to_lowercase()
        })
        .collect()
}

/// 両方とも実際の場所に直す。Linux では大小文字と非 UTF-8 の名前を区別する。
pub(crate) fn inside(path: &Path, dir: &Path) -> bool {
    #[cfg(windows)]
    return folded(path).starts_with(&folded(dir));
    #[cfg(target_os = "macos")]
    return path.starts_with(dir) || macos_inside(path, dir);
    #[cfg(not(any(windows, target_os = "macos")))]
    return path.starts_with(dir);
}

fn same(path: &Path, other: &Path) -> bool {
    #[cfg(windows)]
    return folded(path) == folded(other);
    #[cfg(target_os = "macos")]
    return path == other || macos_same(path, other);
    #[cfg(not(any(windows, target_os = "macos")))]
    return path == other;
}

// APFS volumes can be case-sensitive or case-insensitive. Compare native directory
// identity instead of widening permissions by lowercasing paths on every volume.
#[cfg(target_os = "macos")]
fn macos_same(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (a.symlink_metadata(), b.symlink_metadata()) {
        (Ok(a), Ok(b)) => !a.file_type().is_symlink() && !b.file_type().is_symlink()
            && a.dev() == b.dev() && a.ino() == b.ino(),
        _ => false,
    }
}

#[cfg(target_os = "macos")]
fn macos_inside(path: &Path, dir: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let Ok(root) = dir.symlink_metadata() else { return false };
    if !root.is_dir() { return false; }
    path.ancestors().any(|ancestor| ancestor.symlink_metadata().is_ok_and(|m|
        m.is_dir() && root.dev() == m.dev() && root.ino() == m.ino()))
}

/// `root` の中の場所にする。相対パスは `root` が基準。外に出る場合は失敗する。
pub(crate) fn within(root: &Path, path: &str) -> Result<PathBuf, &'static str> {
    let root = root.canonicalize().map_err(|_| crate::i18n::mark("Cannot resolve the folder"))?;
    let path = Path::new(path);
    let full = if path.is_absolute() {
        path.to_path_buf()
    } else if path.components().any(|c| matches!(c, Component::Prefix(_) | Component::RootDir)) {
        return Err(crate::i18n::mark("Specify a relative or absolute path"));
    } else {
        root.join(path)
    };
    // ネットワークの場所は、調べるだけで外部に接続してしまう。
    if !is_local(&full) && !full.starts_with(&root) {
        return Err(crate::i18n::mark("Network and device paths cannot be used"));
    }
    if on_other_network_drive(&full, Some(&root)) {
        return Err(crate::i18n::mark("Network drive paths cannot be used"));
    }
    let real = real_path(&full)?;
    #[cfg(not(windows))]
    if !is_local(&real) {
        return Err(crate::i18n::mark("Network and device paths cannot be used"));
    }
    if !inside(&real, &root) {
        return Err(crate::i18n::mark("Locations outside the open folder cannot be used"));
    }
    Ok(real)
}

/// 実行ファイルや起動用のファイルの拡張子。置き換えられると、次の起動や実行で動いてしまう。
const PROGRAM_EXTENSIONS: [&str; 15] = [
    "exe", "dll", "bat", "cmd", "com", "ps1", "vbs", "vbe", "js", "jse", "wsf", "lnk", "msi", "scr", "pif",
];

/// RustCode 自身の実行ファイルと、その置き場(起動用の .bat など)。
#[derive(Default)]
struct Program {
    exe: Option<PathBuf>,
    dirs: Vec<PathBuf>,
    #[cfg(target_os = "macos")]
    bundle: Option<PathBuf>,
}

impl Program {
    /// 起動してからは変わらないので、一度だけ調べる。
    fn get() -> &'static Self {
        static PROGRAM: std::sync::OnceLock<Program> = std::sync::OnceLock::new();
        PROGRAM.get_or_init(Self::find)
    }

    fn find() -> Self {
        let real = |path: PathBuf| {
            let path = std::path::absolute(path).ok()?;
            Some(real_path(&path).unwrap_or(path))
        };
        let exe = std::env::current_exe().ok().and_then(real);
        let root = real(crate::paths::app_root());
        let dirs: Vec<_> = exe.iter().filter_map(|e| e.parent().map(Path::to_path_buf)).chain(root).collect();
        #[cfg(target_os = "macos")]
        let (dirs, bundle) = {
            let bundle = exe.as_deref().and_then(crate::platform::paths::macos::bundle_root).map(Path::to_path_buf);
            let mut dirs = dirs;
            dirs.extend(bundle.iter().cloned());
            (dirs, bundle)
        };
        Self { exe, dirs, #[cfg(target_os = "macos")] bundle }
    }

    fn contains(&self, real: &Path) -> bool {
        #[cfg(target_os = "macos")]
        if self.bundle.as_deref().is_some_and(|bundle| inside(real, bundle)) {
            return true;
        }
        if self.exe.as_deref().is_some_and(|exe| same(exe, real)) {
            return true;
        }
        if !real.parent().is_some_and(|dir| self.dirs.iter().any(|d| same(d, dir))) {
            return false;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if real.metadata().is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0) {
                return true;
            }
        }
        real.extension()
            .is_some_and(|e| PROGRAM_EXTENSIONS.iter().any(|known| e.eq_ignore_ascii_case(known)))
    }
}

/// 実際の場所に直した、守る場所。プラグインを読み込むときに一度だけ作り、書き込みの確認のたびに使う
/// (プラグインが多いと、毎回作るには重い)。
pub(crate) struct Protected {
    private: Vec<PathBuf>,
    bundled: Vec<PathBuf>,
    /// プラグインのフォルダーと、リンクの先にある各プラグインのフォルダー。
    /// プラグインのフォルダーの直下にある普通のフォルダーは、プラグインのフォルダーに含まれる。
    plugins: Vec<PathBuf>,
}

fn resolved(path: &Path) -> Option<PathBuf> {
    let path = std::path::absolute(path).ok()?;
    Some(real_path(&path).unwrap_or(path))
}

impl Protected {
    pub(crate) fn resolve(
        private_dirs: &[&Path], plugins_dir: &Path, folders: &[PathBuf], bundled_dirs: &[PathBuf],
    ) -> Self {
        let linked = |folder: &&PathBuf| {
            // フォルダー自体がリンクなら、実体は別の場所にある。
            let ordinary = folder.parent() == Some(plugins_dir)
                && folder.symlink_metadata().is_ok_and(|m| !m.file_type().is_symlink());
            !ordinary
        };
        let plugins = std::iter::once(plugins_dir)
            .chain(folders.iter().filter(linked).map(PathBuf::as_path))
            .filter(|p| !p.as_os_str().is_empty())
            .filter_map(resolved)
            .collect();
        let private = private_dirs.iter().copied().filter(|p| !p.as_os_str().is_empty()).filter_map(resolved).collect();
        let bundled = bundled_dirs.iter().map(PathBuf::as_path).filter_map(resolved).collect();
        Self { private, bundled, plugins }
    }
}

pub(crate) struct PathGuard {
    protected: std::rc::Rc<Protected>,
    own: Option<PathBuf>,
    program: &'static Program,
}

impl PathGuard {
    /// 毎回すべてを調べ直す(テスト用。ふだんは `with` に、読み込み時に作った `Protected` を渡す)。
    #[cfg(test)]
    pub(crate) fn new(data_dir: &Path, plugins_dir: &Path, folders: &[PathBuf], own: &Path) -> Self {
        Self::with(std::rc::Rc::new(Protected::resolve(&[data_dir], plugins_dir, folders, &[])), own)
    }

    pub(crate) fn with(protected: std::rc::Rc<Protected>, own: &Path) -> Self {
        let own = (!own.as_os_str().is_empty()).then(|| resolved(own)).flatten();
        Self { protected, own, program: Program::get() }
    }

    fn check(&self, real: &Path) -> Result<(), &'static str> {
        let Protected { private, bundled, plugins } = &*self.protected;
        if private.iter().any(|dir| inside(real, dir)) {
            return Err(crate::i18n::mark("Plugins cannot change the RustCode settings folder"));
        }
        if bundled.iter().any(|dir| inside(real, dir)) {
            return Err(crate::i18n::mark("Plugins cannot change the folders of other plugins"));
        }
        #[cfg(not(windows))]
        if !is_local(real) {
            return Err(crate::i18n::mark("Cannot write to network or device paths"));
        }
        // リンクで、プラグインのフォルダーが別のプラグインのフォルダーの中に実体を持つことがある。
        // いちばん内側のフォルダーで決める(外側のプラグインが、内側のプラグインを書き換えられない)。
        let innermost = plugins
            .iter()
            .chain(&self.own)
            .filter(|dir| inside(real, dir))
            .max_by_key(|dir| dir.components().count());
        if let Some(dir) = innermost
            && !self.own.as_deref().is_some_and(|own| same(own, dir))
        {
            return Err(crate::i18n::mark("Plugins cannot change the folders of other plugins"));
        }
        if self.program.contains(real) {
            return Err(crate::i18n::mark("Plugins cannot change RustCode's executable or startup files"));
        }
        // git のフックを置くと、利用者の操作でプログラムが動いてしまう。
        if real.components().any(|c| c.as_os_str().eq_ignore_ascii_case(".git")) {
            return Err(crate::i18n::mark("Plugins cannot change the inside of a .git folder"));
        }
        Ok(())
    }


    /// RustCode の設定フォルダー(ほかのプラグインの保存領域や設定の値がある)。読み取りも許さない。
    pub(crate) fn private_dirs(&self) -> Vec<PathBuf> {
        #[cfg(windows)]
        return self.protected.private.clone();
        #[cfg(not(windows))]
        return self.protected.private.iter().cloned().chain(["/dev", "/proc", "/sys"].map(PathBuf::from)).collect();
    }

    /// 読んでよいファイルか。設定フォルダーの中(ほかのプラグインの保存領域や設定の値、API キーなどの
    /// 入力を含む)は、開いているフォルダーに含まれていても、`workspace.read` や `fs` で読ませない。
    pub(crate) fn readable(&self, path: &Path) -> Result<(), &'static str> {
        // 実際の場所に直して(リンクや短い名前を解いて)比べる。
        let path = std::path::absolute(path).map_err(|_| crate::i18n::mark("Cannot resolve the path"))?;
        #[cfg(not(windows))]
        if !is_local(&path) {
            return Err(crate::i18n::mark("Network and device paths cannot be used"));
        }
        let real = real_path(&path)?;
        #[cfg(not(windows))]
        if !is_local(&real)
            || real.metadata().is_ok_and(|meta| !meta.is_dir() && !meta.is_file())
        {
            return Err(crate::i18n::mark("Network and device paths cannot be used"));
        }
        if self.protected.private.iter().any(|dir| inside(&real, dir)) {
            return Err(crate::i18n::mark("Plugins cannot read the RustCode settings folder"));
        }
        Ok(())
    }

    /// 作成・書き込みをしてよい場所なら、実際の場所を返す。操作には戻り値を使う。
    pub(crate) fn writable(&self, path: &Path) -> Result<PathBuf, &'static str> {
        if !is_local(path) {
            return Err(crate::i18n::mark("Cannot write to network or device paths"));
        }
        let real = real_path(path)?;
        if !is_local(&real) {
            return Err(crate::i18n::mark("Cannot write to network or device paths"));
        }
        self.check(&real)?;
        Ok(real)
    }

    /// 削除や名前の変更をしてよい場所。守る対象を中に含むフォルダーも拒む。
    /// リンクは、リンク自体ではなく行き先で判定する。
    pub(crate) fn removable(&self, path: &Path) -> Result<PathBuf, &'static str> {
        let real = self.writable(path)?;
        let mut protected = self.protected.private.iter().chain(&self.protected.bundled);
        let mut plugins = self.protected.plugins.iter();
        let own = self.own.as_deref();
        // RustCode の実行ファイルや起動用のファイルがあるフォルダーも、中に含めて消させない。
        let program = self.program.dirs.iter().any(|dir| inside(dir, &real));
        if program
            || protected.any(|dir| inside(dir, &real))
            || plugins.any(|dir| inside(dir, &real) && !own.is_some_and(|own| same(own, dir)))
        {
            return Err(crate::i18n::mark("Folders that contain RustCode or plugins cannot be deleted or moved"));
        }
        // リポジトリのフォルダーごと消すと、`.git` の中も消える。調べるのは直下だけ
        // (深くまでたどると、UI スレッドが止まり、依存物の中の `.git` で普通の削除もできなくなる)。
        if real.join(".git").symlink_metadata().is_ok() {
            return Err(crate::i18n::mark("Plugins cannot change the inside of a .git folder"));
        }
        Ok(real)
    }

    /// 開いている本文をプラグインが書き換えてよいか。ネットワーク上のファイルも編集できる。
    pub(crate) fn editable(&self, path: &Path) -> Result<(), &'static str> {
        let Ok(path) = std::path::absolute(path) else { return Err(crate::i18n::mark("Cannot resolve the path")) };
        let real = real_path(&path)?;
        // ネットワーク上でも、`.git` の中やプラグインのフォルダーは、同じように守る。
        self.check(&real)?;
        if is_local(&real) {
            return Ok(());
        }
        // 共有名からは実際の場所が分からないので、目印のファイルでも判定する。
        #[cfg(windows)]
        if real.ancestors().skip(1).any(|dir| MARKERS.iter().any(|m| dir.join(m).is_file())) {
            return Err(crate::i18n::mark("Plugins cannot change the RustCode settings folder"));
        }
        Ok(())
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn verbatim_and_plain_spellings_are_the_same_place() {
        assert!(inside(Path::new(r"\\?\C:\Data\x"), Path::new(r"c:\data")));
        assert!(inside(Path::new(r"\\h\s\a"), Path::new(r"\\?\UNC\H\S")));
        assert!(!inside(Path::new(r"D:\data\x"), Path::new(r"C:\data")));
    }
}

#[cfg(all(test, target_os = "macos"))]
mod macos_tests {
    use super::*;

    #[test]
    fn path_identity_respects_the_actual_volume_case_rules() {
        let temp = crate::paths::TempDir::new("mac-case");
        let root = temp.0.join("Private");
        std::fs::create_dir(&root).unwrap();
        let alias = temp.0.join("PRIVATE");
        // Only admit a spelling variant if this particular volume resolves it.
        assert_eq!(inside(&alias.join("new.txt"), &root), alias.is_dir());
        assert_eq!(same(&alias, &root), alias.is_dir());
        assert!(!is_local(Path::new("/DEV/null")));
        assert!(!inside(&temp.0.join("Other"), &root));
    }
}

#[cfg(all(test, target_os = "linux"))]
mod linux_tests {
    use super::*;

    #[test]
    fn plugin_roots_have_distinct_access_and_unix_names() {
        let temp = crate::paths::TempDir::with_plugins();
        let config = temp.0.join("Config");
        let workspace = temp.0.join("Workspace");
        let own = temp.plugins().join("Me");
        let other = temp.plugins().join("Other");
        let bundled = temp.0.join("bundled");
        for dir in [&config, &workspace, &own, &other, &bundled] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let data = temp.data();
        let protected = Protected::resolve(&[&data, &config], &temp.plugins(), &[own.clone(), other.clone()], std::slice::from_ref(&bundled));
        let guard = PathGuard::with(std::rc::Rc::new(protected), &own);
        assert!(guard.writable(&own.join("notes.txt")).is_ok());
        assert!(guard.writable(&other.join("notes.txt")).is_err());
        assert!(guard.writable(&bundled.join("readme.txt")).is_err());
        assert!(guard.readable(&config.join("preferences.json")).is_err());
        assert!(guard.readable(&data.join("saved.json")).is_err());
        assert!(guard.removable(&temp.0).is_err());
        assert!(guard.writable(&workspace.join("notes.txt")).is_ok());
        assert!(!inside(&workspace, &temp.0.join("workspace")));
    }
}
