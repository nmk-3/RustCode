//! フォルダーの信頼。
//!
//! 開いたフォルダーには、言語サーバーが動かすビルドスクリプトやマクロ、git のフックやフィルターのように、
//! 中に書かれたプログラムがある。それらは、利用者が信頼したフォルダーでだけ実行する。
//! 言語サーバーと git は、同じ一覧を共有する。
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use eframe::egui::{self, Align2, Id, RichText, vec2};

#[cfg(not(unix))]
use crate::lsp::{normalize_path as normalize, path_key};

/// 実際の場所を覚えておく時間。画面は毎フレーム信頼を調べるので、そのたびにディスクを見ない。
const RESOLVE_TTL: Duration = Duration::from_secs(1);
const NETWORK_TTL: Duration = Duration::from_secs(30);

struct State {
    /// 信頼したフォルダーの一覧の保存先。テストでは保存しない。
    store: Option<PathBuf>,
    folders: Vec<String>,
    checked: Instant,
    /// テストで、確認を省く。
    assume: bool,
    /// 調べたフォルダーの実際の場所(`resolve` の結果)。
    resolved: HashMap<PathBuf, (Instant, Option<String>)>,
}

/// 複製しても、同じ一覧を指す。
#[derive(Clone)]
pub struct Trust(Arc<Mutex<State>>);

impl Default for Trust {
    fn default() -> Self {
        let store = (!cfg!(test)).then(|| crate::paths::config_dir().join("trusted-folders.json"));
        let trust = Self::load(store);
        trust.state().assume = cfg!(test);
        trust
    }
}

impl Trust {
    pub fn load(store: Option<PathBuf>) -> Self {
        // 読めなければ、何も信頼していないことにする。
        let folders = store.as_deref().and_then(|p| read_store(p).ok()).unwrap_or_default();
        Self(Arc::new(Mutex::new(State { store, folders, checked: Instant::now(), assume: false, resolved: HashMap::new() })))
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// 信頼したフォルダーの中かどうか。
    ///
    /// 文字のままではなく、実際の場所で比べる。信頼したフォルダーに置かれたジャンクションや ".." で、
    /// 外のフォルダーが信頼を引き継がないようにするため。実際の場所が分からなければ、信頼しない。
    pub fn trusted(&self, root: &Path) -> bool {
        self.check(root, false)
    }

    /// Read the authoritative store and re-resolve the path immediately before privileged work.
    pub fn trusted_now(&self, root: &Path) -> bool {
        self.check(root, true)
    }

    fn check(&self, root: &Path, fresh: bool) -> bool {
        let mut state = self.state();
        if state.assume {
            return true;
        }
        state.refresh(fresh);
        if fresh { state.resolved.remove(root); }
        if state.folders.is_empty() {
            return false;
        }
        let Some(real) = state.real_key(root) else { return false };
        // 一覧には実際の場所を保存しているので、そのまま比べる。一覧の側はディスクで調べ直さない
        // (届かない共有があると画面が止まり、あとでリンクに置き換えられると信頼が移ってしまう)。
        let trusted: Vec<String> = state.folders.iter().filter_map(|f| trust_key(Path::new(f))).collect();
        Path::new(&real).ancestors().filter_map(trust_key).any(|dir| trusted.contains(&dir))
    }

    /// The grant takes effect only after a successful write.
    /// 保存するのは実際の場所(あとでリンクの行き先が変わっても、信頼は移らない)。
    pub fn grant(&self, root: &Path) -> Result<(), String> {
        let mut state = self.state();
        state.resolved.clear();
        let real = {
            let path = root.canonicalize().map_err(save_error)?;
            if !path.is_dir() {
                return Err(save_error(std::io::Error::from(std::io::ErrorKind::NotADirectory)));
            }
            path
        };
        let key = trust_key(&real)
            .ok_or_else(|| save_error(std::io::Error::from(std::io::ErrorKind::InvalidData)))?;
        state.change(move |folders| {
            if !folders.iter().any(|f| trust_key(Path::new(f)).as_ref() == Some(&key)) {
                #[cfg(unix)]
                folders.push(key);
                #[cfg(not(unix))]
                folders.push(normalize(&real).to_string_lossy().into_owned());
            }
        })
    }

    /// 一覧から外す。上のフォルダーの信頼が残っていれば、引き続き信頼される。
    pub fn revoke(&self, folder: &Path) -> Result<(), String> {
        let mut state = self.state();
        state.resolved.clear();
        let key = trust_key(folder);
        let real = resolve(folder).and_then(|p| trust_key(&p));
        state.change(|folders| folders.retain(|f| {
            let Some(f) = trust_key(Path::new(f)) else { return true };
            Some(&f) != key.as_ref() && Some(&f) != real.as_ref()
        }))
    }

    /// 信頼したフォルダーの一覧。
    pub fn folders(&self) -> Vec<String> {
        let mut state = self.state();
        state.refresh(true);
        state.folders.clone()
    }
}

impl State {
    fn refresh(&mut self, force: bool) {
        if let Some(store) = &self.store
            && (force || self.checked.elapsed() >= RESOLVE_TTL)
        {
            self.folders = read_store(store).unwrap_or_default();
            self.checked = Instant::now();
        }
    }

    fn change(&mut self, update: impl FnOnce(&mut Vec<String>)) -> Result<(), String> {
        let Some(store) = &self.store else {
            update(&mut self.folders);
            return Ok(());
        };
        let result = (|| -> std::io::Result<Vec<String>> {
            if let Some(dir) = store.parent() { std::fs::create_dir_all(dir)?; }
            // Keep the sidecar stable: replacing or unlinking it would split the lock domain.
            let lock = std::fs::File::options().read(true).write(true).create(true).truncate(false)
                .open(store.with_extension("json.lock"))?;
            lock.try_lock().map_err(std::io::Error::other)?;
            let mut folders = read_store(store)?;
            update(&mut folders);
            crate::document::write_file(store, &serde_json::to_vec_pretty(&folders)?)?;
            Ok(folders)
        })();
        match result {
            Ok(folders) => { self.folders = folders; self.checked = Instant::now(); Ok(()) }
            Err(error) => { self.refresh(true); Err(save_error(error)) }
        }
    }

    /// 実際の場所の鍵。短い間は覚えた結果を使う。
    fn real_key(&mut self, path: &Path) -> Option<String> {
        // ネットワーク上の場所を調べるのは時間がかかるので、長く覚える。
        let ttl = if crate::plugin::probe_is_safe(path, None) { RESOLVE_TTL } else { NETWORK_TTL };
        if let Some((at, key)) = self.resolved.get(path)
            && at.elapsed() < ttl
        {
            return key.clone();
        }
        let key = resolve(path).and_then(|p| trust_key(&p));
        self.resolved.insert(path.to_path_buf(), (Instant::now(), key.clone()));
        key
    }
}

/// Linux では JSON にそのまま保存できる名前だけを比較する。文字の置換や大小文字の変換はしない。
fn trust_key(path: &Path) -> Option<String> {
    #[cfg(unix)]
    return path.to_str().map(str::to_owned);
    #[cfg(not(unix))]
    Some(path_key(path))
}

/// 存在する部分はリンクをたどって実際の場所にし、まだない部分をつなげる。分からなければ None。
fn resolve(path: &Path) -> Option<PathBuf> {
    // Windows では ".." はここで(OS が開くときと同じように)畳まれる。
    let path = std::path::absolute(path).ok()?;
    let mut missing = Vec::new();
    let mut existing = path.as_path();
    loop {
        match existing.symlink_metadata() {
            Ok(_) => break,
            #[cfg(unix)]
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return None,
            Err(_) => {
                missing.push(existing.file_name()?);
                existing = existing.parent()?;
            }
        }
    }
    // 行き先のないリンクは、どこを指すことになるか分からないので失敗にする。
    let mut real = existing.canonicalize().ok()?;
    real.extend(missing.iter().rev());
    Some(real)
}

fn read_store(store: &Path) -> std::io::Result<Vec<String>> {
    match std::fs::read(store) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e),
    }
}

fn save_error(e: std::io::Error) -> String {
    crate::i18n::tf("Cannot save trust settings: {error}", &[("error", &e)])
}

/// 確認の画面の答え。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Answer {
    Trust,
    NotNow,
}

/// 右下に出す確認。入力は奪わないので、答えずに編集を続けられる。
pub fn prompt(ctx: &egui::Context, server: &str, root: &Path) -> Option<Answer> {
    let mut answer = None;
    egui::Window::new(crate::i18n::t("Do you trust this folder?"))
        .id(Id::unique("lsp-trust"))
        .collapsible(false)
        .resizable(false)
        .anchor(Align2::RIGHT_BOTTOM, vec2(-16.0, -40.0))
        .show(ctx, |ui| {
            ui.set_width(340.0);
            ui.add(egui::Label::new(RichText::new(root.display().to_string()).monospace().small()).truncate());
            ui.add_space(6.0);
            ui.label(crate::i18n::tf(
                "The language server ({server}) may run programs named in the project's build scripts, macros and settings to analyze your code. Enable it only for folders whose authors you trust.",
                &[("server", &server)],
            ));
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui.button(crate::i18n::t("Trust and Enable")).clicked() {
                    answer = Some(Answer::Trust);
                }
                if ui.button(crate::i18n::t("Not Now")).clicked() {
                    answer = Some(Answer::NotNow);
                }
            });
        });
    answer
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Temp(PathBuf);

    impl Temp {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("rustcode-trust-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(dir.join("trusted")).unwrap();
            std::fs::create_dir_all(dir.join("outside")).unwrap();
            Self(dir)
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            // ジャンクションは先に外す(行き先まで消さないように)。
            let _ = std::fs::remove_dir(self.0.join("trusted").join("link"));
            let _ = std::fs::remove_dir(self.0.join("alias"));
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn separate_instances_do_not_restore_revoked_grants() {
        let temp = Temp::new("instances");
        let store = temp.0.join("trust.json");
        let (one, two) = (Trust::load(Some(store.clone())), Trust::load(Some(store.clone())));
        let (a, b) = (temp.0.join("trusted"), temp.0.join("outside"));
        one.grant(&a).unwrap();
        assert!(two.trusted_now(&a));
        one.revoke(&a).unwrap();
        assert!(!two.trusted_now(&a));
        two.grant(&b).unwrap();
        assert!(!one.trusted_now(&a));
        assert!(one.trusted_now(&b));
        std::fs::write(store, b"not json").unwrap();
        assert!(!two.trusted_now(&b));
        assert!(two.grant(&a).is_err());
        assert!(!two.trusted_now(&a));
    }

    #[cfg(windows)]
    fn junction(link: &Path, target: &Path) {
        let status = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .args([link, target])
            .stdout(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(status.success());
    }

    #[test]
    fn dot_dot_does_not_inherit_the_trust_of_a_folder() {
        let temp = Temp::new("dots");
        let trust = Trust::load(None);
        trust.grant(&temp.0.join("trusted")).unwrap();
        assert!(trust.trusted(&temp.0.join("trusted")));
        assert!(trust.trusted(&temp.0.join("trusted").join("not-yet-there")));
        assert!(!trust.trusted(&temp.0.join("trusted").join("..").join("outside")));
    }

    #[cfg(unix)]
    #[test]
    fn trust_persists_the_real_folder_for_an_alias_and_preserves_case() {
        use std::os::unix::fs::symlink;

        let temp = crate::paths::TempDir::new("trust-unix");
        let project = temp.0.join("Project");
        let distinct = temp.0.join("project");
        let alias = temp.0.join("alias");
        let store = temp.0.join("config/trusted-folders.json");
        std::fs::create_dir(&project).unwrap();
        std::fs::create_dir(&distinct).unwrap();
        symlink("Project", &alias).unwrap();
        let trust = Trust::load(Some(store.clone()));
        trust.grant(&alias).unwrap();
        let trust = Trust::load(Some(store));
        assert!(trust.trusted(&project));
        assert!(trust.trusted(&alias));
        assert!(!trust.trusted(&distinct));
        trust.revoke(&alias).unwrap();
        assert!(!trust.trusted(&project));
    }

    #[cfg(windows)]
    #[test]
    fn trust_does_not_move_when_a_trusted_folder_is_replaced_by_a_link() {
        let temp = Temp::new("replaced");
        let (inside, outside) = (temp.0.join("trusted"), temp.0.join("outside"));
        let trust = Trust::load(None);
        trust.grant(&inside).unwrap();
        std::fs::remove_dir(&inside).unwrap();
        junction(&inside, &outside);
        assert!(!trust.trusted(&outside) && !trust.trusted(&inside));
        std::fs::remove_dir(&inside).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn a_junction_is_judged_by_where_it_leads() {
        let temp = Temp::new("junction");
        let (inside, outside) = (temp.0.join("trusted"), temp.0.join("outside"));
        let link = inside.join("link");
        junction(&link, &outside);
        let trust = Trust::load(None);
        trust.grant(&inside).unwrap();
        assert!(!trust.trusted(&link), "a link out of a trusted folder is not trusted");
        assert!(!trust.trusted(&link.join("sub")));

        // リンクから開いて信頼すると、行き先を信頼する。取り消しは、リンクの名前でもできる。
        let alias = temp.0.join("alias");
        junction(&alias, &outside);
        trust.grant(&alias).unwrap();
        assert!(trust.trusted(&alias) && trust.trusted(&outside) && trust.trusted(&link));
        trust.revoke(&alias).unwrap();
        assert!(!trust.trusted(&outside) && !trust.trusted(&alias));
        assert!(trust.trusted(&inside));
    }
}
