//! プラグインの読み込みと実行。
//!
//! プラグインは `plugin.toml` と、Rhai スクリプトか外部プログラムを持つフォルダー。
//! 書き方は PLUGINS.md を参照。
//!
//! - `manifest` 定義、`permission` 承認、`guard` 書き込み先の制限、`tasks` 非同期の処理
//! - `api` プラグインからの依頼(権限の確認はここ)、`runtime` 実行方式
//! - `host` 呼び出しと結果の受け渡し、`queries` 画面が読む内容、`ui` / `consent` 画面
pub(crate) mod api;
mod consent;
pub(crate) mod contrib;
mod datetime;
#[cfg(test)]
mod foundation_tests;
mod guard;
pub(crate) use guard::{entry_id, inside, private_write_lock, probe_is_safe, settings_path, verified_under};
mod host;
mod install;
mod log;
mod manifest;
mod memory;
mod official_packs;

mod official_release;
mod official_poll;
mod official_bundle;
mod official_bundle_release;
mod official_bundle_apply;
mod official_runtime_poll;
pub(crate) mod permission;
mod queries;
mod runtime;
mod settings;
mod state;
pub(crate) mod tasks;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod test_support;
mod ui;
#[cfg(test)]
mod ui_tests;
#[cfg(test)]
mod i18n_tests;
#[cfg(test)]
mod security_tests;
#[cfg(test)]
mod bundled_tests;

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use eframe::egui::KeyboardShortcut;
use serde_json::Value;

use crate::commands::parse_shortcut;
use crate::theme::Theme;
use api::{PluginInfo, PluginState, Services, SharedServices, SharedState};
use contrib::{EditorContributions, Menus, ViewInfo};
use log::push_log;
use manifest::{Manifest, RuntimeKind, read_text, reserved_keybindings};
use permission::{Approval, Grant, PermissionStore};
use runtime::Runtime;
use runtime::process::ProcessRuntime;
use runtime::rhai::Script;
use settings::PluginSettings;

pub use install::TemplateKind;
pub(crate) use install::{create_template_checked, install_from_folder_checked};
#[cfg(test)]
pub use install::{create_template_of, install_from_folder};
#[cfg(test)]
use install::create_template;
pub(crate) use queries::SettingsSection;
pub(crate) use consent::{ReviewRequest, review_body};

const MAX_PLUGINS: usize = 200;
const MAX_LOG_LINES: usize = 1_000;
const PERMISSION_CHECK_INTERVAL: std::time::Duration = std::time::Duration::from_secs(1);
const PERMISSIONS_FILE: &str = "plugin-permissions.json";
const SETTINGS_FILE: &str = "plugin-settings.json";

/// スクリプトに見せるエディターの状態(呼び出し時点のスナップショット)。
#[derive(Clone, Default, Debug)]
pub struct EditorContext {
    pub file_path: Option<PathBuf>,
    /// `file.save` が書き込むファイル。プレビューの表示中は `file_path` がなくても、こちらはある。
    pub save_path: Option<PathBuf>,
    pub language: String,
    pub text: String,
    pub selection: String,
    /// Exact character-index range from the document view (not inferred from repeated text).
    pub selection_range: Option<std::ops::Range<usize>>,
    /// 1 始まり。
    pub line: usize,
    pub col: usize,
    pub workspace_root: Option<PathBuf>,
    /// 開いているフォルダーを信頼しているか。していなければ、起動するプログラムの環境を固める。
    pub workspace_trusted: bool,
    /// 表示中のファイルは、プラグインが `open_file` で開いたもの。権限なしでは本文を書き換えさせない。
    pub plugin_opened: bool,
}

/// プラグインがエディターに依頼する変更。アプリが順に適用する。
#[derive(Clone, Debug, PartialEq)]
pub enum PluginEffect {
    ReplaceSelection(String),
    SetText(String),
    GotoPosition { line: usize, col: usize },
    /// フォルダー内のファイルを開く。
    OpenFile(PathBuf),
    /// フォルダー外も開く(`fs` 権限を確認済み)。
    OpenAnyFile(PathBuf),
    /// 内容を持つ、名前のない新しいタブを開く。`language` は言語名・トークン・拡張子。
    NewDocument { text: String, language: Option<String> },
    Notify(String),
    RunCommand(String),
    RunCommandWith { id: String, arg: Value },
    /// 表示中のファイルを、保存のイベントを起こさずに保存する。
    SaveFile,
    CopyText(String),
    /// `contrib::view_key` の画面を出す。
    ShowView(u64),
    FilesChanged,
    /// 承認の画面を出す。値はプラグイン ID。
    RequestPermission(String),
}

#[derive(Clone, Debug)]
pub struct PluginCommand {
    /// "plugin.<plugin>.<command>"
    pub id: String,
    pub title: String,
    /// "Ctrl+Alt+D" 形式。なければ空。
    pub keybinding: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PluginEvent {
    Startup,
    Open,
    Save,
    /// カーソル移動や編集(アプリ側で間引いて呼ぶ)。
    Change,
    /// ファイルを閉じた。内容は {path}。
    Close,
    /// 表示中のファイルが切り替わった。内容は {path}。
    ActiveEditor,
    /// このプラグインの設定が変わった。内容は {key, value}。
    Config,
    /// 開いているフォルダーが変わった。内容は {path}。
    Workspace,
}

struct Command {
    /// "plugin.<plugin>.<command>"
    id: String,
    /// plugin.toml の id。
    name: String,
    title: String,
    keybinding: String,
    function: String,
    hidden: bool,
}

/// 一覧に出る 1 フォルダーぶんの情報。
struct Plugin {
    folder: String,
    bundled: bool,
    dir: PathBuf,
    /// 定義が読めなかった場合は空。
    id: String,
    name: String,
    /// Stock manifest version; keep unchanged for official identity checks.
    version: String,
    /// Validated installed official translation overlay, refreshed with translations.
    official_language_version: Option<String>,
    description: String,
    author: String,
    enabled: bool,
    /// 読み込みエラー。
    error: Option<String>,
    /// 直近の実行エラー。
    runtime_error: Option<String>,
    manifest: Option<Rc<Manifest>>,
    commands: Vec<Command>,
    themes: Vec<Theme>,
    approval: Approval,
    info: Rc<PluginInfo>,
    state: SharedState,
    /// 有効で、承認されていて、読み込みに成功したものだけ Some。
    runtime: Option<Box<dyn Runtime>>,
    _storage_owner: Option<std::fs::File>,
    change_failures: u32,
    /// 非同期の結果を受け取る関数の、続けての失敗の回数。
    async_failures: u32,
}

impl Plugin {
    fn new(folder: String, dir: PathBuf, name: String) -> Self {
        Self {
            folder,
            bundled: false,
            dir,
            id: String::new(),
            name,
            version: String::new(),
            official_language_version: None,
            description: String::new(),
            author: String::new(),
            enabled: true,
            error: None,
            runtime_error: None,
            manifest: None,
            commands: Vec::new(),
            themes: Vec::new(),
            approval: Approval::NotRequired,
            info: Rc::default(),
            state: SharedState::default(),
            runtime: None,
            _storage_owner: None,
            change_failures: 0,
            async_failures: 0,
        }
    }

    fn display_version(&self) -> &str {
        self.official_language_version.as_deref().unwrap_or(&self.version)
    }

    fn folder_identity(&self) -> String {
        if self.bundled { format!("bundled/{}", self.folder) } else { self.folder.clone() }
    }

    /// 承認の対象。
    fn grant(&self) -> Option<Grant> {
        let manifest = self.manifest.as_ref()?;
        Some(Grant {
            folder: self.folder_identity(),
            runtime: manifest.runtime,
            command: manifest.command.clone(),
            permissions: manifest.permissions.clone(),
        })
    }

    /// 承認されるまで、コードを実行しない。
    fn awaiting_approval(&self) -> bool {
        self.enabled && self.manifest.is_some() && self.error.is_none() && matches!(self.approval, Approval::Needed | Approval::Changed)
    }
}

/// テーマとコマンドを読み込む(コードは実行しない)。
fn prepare(plugin: &mut Plugin, manifest: &Manifest) -> Result<(), String> {
    plugin.themes = manifest.themes.iter().map(|t| t.build()).collect::<Result<Vec<_>, _>>()?;
    plugin.commands = manifest
        .commands
        .iter()
        .map(|c| Command {
            id: format!("plugin.{}.{}", manifest.id, c.id),
            name: c.id.clone(),
            title: c.title.clone(),
            keybinding: c.keybinding.trim().to_owned(),
            function: c.function.clone(),
            hidden: c.hidden,
        })
        .collect();
    Ok(())
}

/// Verified, inert display metadata for one pending official runtime update.
/// Constructed only when the confirmation is queued, not on every GUI frame.
pub(crate) struct RuntimeUpdateDetails {
    pub(crate) installed_version: String,
    pub(crate) description: String,
    pub(crate) release_url: String,
}

#[derive(Debug)]
pub(crate) struct RuntimeUpdateFailure {
    pub(crate) message: String,
    /// True only when the previous runtime was restarted after the failed update.
    pub(crate) restarted: bool,
}

impl From<String> for RuntimeUpdateFailure {
    fn from(message: String) -> Self { Self { message, restarted: false } }
}

impl From<&str> for RuntimeUpdateFailure {
    fn from(message: &str) -> Self { message.to_owned().into() }
}

fn official_runtime_release_url(tag: &str) -> Option<String> {
    official_release::numbers(tag.strip_prefix('v')?)?;
    Some(format!("https://github.com/nmk-3/RustCode-Plugins/releases/tag/{tag}"))
}

fn official_update_description(text: &str) -> String {
    // Do not let downloaded content create separate lines, directional spoofing
    // or a second warning. The GUI renders only bounded, inert plain text.
    let clean: String = text.chars().map(|c| {
        if c.is_control() || crate::i18n::is_hidden(c) { ' ' } else { c }
    }).collect();
    manifest::display_text(&clean, 240)
}

pub struct PluginHost {
    commands: Vec<PluginCommand>,
    /// (キー割り当て, コマンドの完全な ID)。
    bindings: Vec<(KeyboardShortcut, String)>,
    user_reserved_keys: Vec<KeyboardShortcut>,
    plugins: Vec<Plugin>,
    log: Vec<String>,
    services: SharedServices,
    permissions: PermissionStore,
    permission_check_due: Option<std::time::Instant>,
    official_targets: Vec<official_packs::Target>,
    official_updates: official_poll::Updater,
    runtime_updates: official_runtime_poll::Updater,
    scan_error: Option<String>,
    scan_retry: Option<std::time::Instant>,
    scan_retry_count: u8,
    views: Vec<ViewInfo>,
    menus: Menus,
    contributions: RefCell<Option<(u64, Rc<EditorContributions>)>>,
    /// 承認の画面を出す順番待ち(プラグイン ID)。
    reviews: VecDeque<String>,
    /// この起動中に「許可しない」を選んだもの。
    declined: BTreeSet<String>,
    /// 一度表示した画面。
    opened_views: BTreeSet<u64>,
    next_instance: u64,
    /// 次に依頼を調べ始めるプラグイン。
    poll_cursor: usize,
    /// 次の `next_delivery` で、外部プロセスの依頼を先に調べる。
    requests_first: bool,
}

impl Default for PluginHost {
    /// 承認や設定を保存しない。
    fn default() -> Self {
        let services = Services {
            env: api::Env {
                data_dir: crate::paths::data_dir(),
                config_dir: crate::paths::config_dir(),
                ..Default::default()
            },
            ..Default::default()
        };
        Self {
            commands: Vec::new(),
            bindings: Vec::new(),
            user_reserved_keys: Vec::new(),
            plugins: Vec::new(),
            log: Vec::new(),
            services: Rc::new(RefCell::new(services)),
            permissions: PermissionStore::default(),
            permission_check_due: None,
            official_targets: Vec::new(),
            official_updates: Default::default(),
            runtime_updates: Default::default(),
            scan_error: None,
            scan_retry: None,
            scan_retry_count: 0,
            views: Vec::new(),
            menus: Menus::default(),
            contributions: RefCell::new(None),
            reviews: VecDeque::new(),
            declined: BTreeSet::new(),
            opened_views: BTreeSet::new(),
            next_instance: 1,
            poll_cursor: 0,
            requests_first: false,
        }
    }
}

impl PluginHost {
    /// 承認や設定を `dir` に保存し、`dir` をプラグインから守る。`load` の前に呼ぶ。
    #[cfg(test)]
    pub fn set_data_dir(&mut self, dir: &Path) {
        self.set_paths(dir, dir);
    }

    pub(crate) fn set_workspace_trust(&mut self, trust: crate::trust::Trust) {
        self.services.borrow_mut().env.workspace_trust = Some(trust);
    }

    pub(crate) fn workspace_changed(&self) {
        self.services.borrow().env.workspace_epoch.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
    }

    pub fn set_paths(&mut self, config: &Path, data: &Path) {
        self.permissions = PermissionStore::load(config.join(PERMISSIONS_FILE));
        let mut services = self.services.borrow_mut();
        services.settings = PluginSettings::load(config.join(SETTINGS_FILE));
        services.env.config_dir = config.to_path_buf();
        services.env.data_dir = data.to_path_buf();
        services.env.storage_dir = Some(data.to_path_buf());
        refresh_protection(&mut services.env);
    }

    /// プラグインが依頼した保存を、書き込む直前に確かめる。同じ呼び出しで開いたファイルは、
    /// 依頼を受けた時点ではまだ分からないので、実際の保存先をここで調べる。
    pub(crate) fn may_save(&self, path: &Path) -> Result<(), &'static str> {
        self.path_guard().editable(path)
    }

    pub(crate) fn may_read(&self, path: &Path) -> Result<(), &'static str> {
        self.path_guard().readable(path)
    }

    fn path_guard(&self) -> guard::PathGuard {
        let protected = self.services.borrow().env.protected.clone();
        let protected = protected.unwrap_or_else(|| {
            let env = &self.services.borrow().env;
            Rc::new(guard::Protected::resolve(&[&env.data_dir, &env.config_dir], &env.plugins_dir, &env.plugin_folders, &env.bundled_dirs))
        });
        guard::PathGuard::with(protected, Path::new(""))
    }

    /// 非同期の結果が届いたときに呼ぶ関数(描き直しを頼む)。
    pub fn set_waker(&mut self, waker: tasks::Waker) {
        self.services.borrow_mut().tasks.waker = waker;
    }

    /// `plugins_dir` 直下の各フォルダーを読み直す。`disabled` のプラグインは実行しない。
    #[cfg(test)]
    pub fn load(&mut self, plugins_dir: &Path, disabled: &BTreeSet<String>) {
        self.load_with_bundled(plugins_dir, plugins_dir, disabled);
    }

    pub fn load_with_bundled(&mut self, plugins_dir: &Path, bundled_dir: &Path, disabled: &BTreeSet<String>) {
        // Acquire the scan lease and finish any interrupted replacement before
        // stopping working plugins or pruning an apparently absent owner.
        let owner_scan = self.services.borrow_mut().settings.begin_scan();
        let busy = owner_scan.as_ref().is_err_and(|e| e.kind() == std::io::ErrorKind::WouldBlock);
        let recovery = match &owner_scan {
            Ok(_) => official_bundle_apply::recover_pending(plugins_dir, |id| {
                let services = self.services.borrow();
                let data = services.env.storage_dir.as_deref().ok_or("Missing plugin storage directory")?;
                settings::recovery_owner(data, id).map_err(|e| e.to_string())
            }),
            Err(error) => Err(error.to_string()),
        };
        if let Err(error) = recovery {
            if busy && self.scan_retry_count < 10 {
                self.scan_retry_count += 1;
                self.scan_retry = Some(std::time::Instant::now() + std::time::Duration::from_millis(250));
                self.scan_error = None;
            } else {
                self.record_scan_error(error);
            }
            self.runtime_updates.replace_candidates(Vec::new());
            // A failed scan must not keep a plugin running after the user
            // explicitly disabled it, even though other loaded plugins remain.
            for index in 0..self.plugins.len() {
                if disabled.contains(&self.plugins[index].id) {
                    self.plugins[index].enabled = false;
                    self.stop(index);
                }
            }
            self.register_contributions();
            self.register_translations();
            return;
        }
        self.scan_error = None;
        self.scan_retry = None;
        self.scan_retry_count = 0;
        // store_value の内容は再読み込みしても残す。ID だけでなくフォルダーも同じものだけに引き継ぐ
        // (消したプラグインと同じ ID を名乗る別のフォルダーに、前の値を見せない)。
        let mut stores: BTreeMap<(String, String), _> = BTreeMap::new();
        for index in 0..self.plugins.len() {
            self.stop(index);
            let plugin = &self.plugins[index];
            stores.insert((plugin.id.clone(), plugin.folder_identity()), std::mem::take(&mut plugin.state.borrow_mut().memory));
        }
        self.plugins.clear();
        self.permission_check_due = None;
        self.permissions.refresh();
        // Persistent values may have changed in a different running editor.
        if self.services.borrow().env.storage_dir.is_some() {
            let mut services = self.services.borrow_mut();
            services.storage.clear();
            services.storage_stamps.clear();
        }

        let list = |root: &Path| {
            let mut listed = false;
            let folders: Vec<PathBuf> = match std::fs::read_dir(root) {
                Ok(entries) => {
                    listed = true;
                    entries
                        // 途中で読めなかったら、一覧は不完全なので、承認を捨てない。
                        .filter_map(|entry| {
                            let entry = entry.inspect_err(|_| listed = false).ok()?;
                            if entry.file_name().to_string_lossy().starts_with('.') { return None; }
                            let path = entry.path();
                            // A failed metadata lookup is not evidence of removal.
                            std::fs::metadata(&path).inspect_err(|_| listed = false).ok()?
                                .is_dir().then_some(path)
                        })
                        .collect()
                }
                // フォルダー自体がない(外付けのドライブが外れているときなど)間は、承認を捨てない。
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
                Err(e) => {
                    self.log_line(&crate::tr!("Cannot read the plugins folder: {error}", error = e));
                    Vec::new()
                }
            };
            (folders, listed)
        };
        let same_root = plugins_dir == bundled_dir
            || matches!((plugins_dir.canonicalize(), bundled_dir.canonicalize()), (Ok(left), Ok(right)) if guard::inside(&left, &right) && guard::inside(&right, &left));
        let (mut user, user_listed) = list(plugins_dir);
        let (mut bundled, bundled_listed) = if same_root { (Vec::new(), true) } else { list(bundled_dir) };
        user.sort();
        bundled.sort();
        let mut folders: Vec<_> = user.into_iter().map(|dir| (dir, false))
            .chain(bundled.iter().cloned().map(|dir| (dir, true))).collect();
        // 一覧を読めたときだけ、消えたフォルダーの承認を捨てる(読めないときに、承認を失わないように)。
        if user_listed && bundled_listed {
            let present: BTreeSet<String> = folders.iter().filter_map(|(p, bundled)| {
                let name = plugin_folder_name(p)?;
                let key = if *bundled { format!("bundled/{name}") } else { name.into_owned() };
                Some(normalize_folder(&key))
            }).collect();
            if let Err(e) = self.permissions.retain_folders(&present) {
                self.log_line(&e);
            }
            // 消したプラグインの設定と保存した値も、承認と同じように引き継がせない。
            if let Ok(scan) = &owner_scan {
                let gone = self.services.borrow().settings.absent_owners(&present);
                for id in gone {
                    if let Err(e) = self.claim_storage_owner(scan, &id, None) {
                        self.log_line(&crate::tr!("[{id}] Load error: {error}", id = id, error = e));
                    }
                }
            }
        }
        {
            // 読み込まないものも、ほかのプラグインから守る。
            let env = &mut self.services.borrow_mut().env;
            env.plugins_dir = plugins_dir.to_path_buf();
            env.plugin_folders = folders.iter().map(|(dir, _)| dir.clone()).collect();
            env.bundled_dirs = if same_root {
                Vec::new()
            } else {
                bundled.push(bundled_dir.to_path_buf());
                bundled
            };
            refresh_protection(env);
        }
        folders.retain(|(dir, _)| plugin_folder_name(dir).is_some());
        folders.truncate(MAX_PLUGINS);
        let mut claimed = BTreeSet::new();

        for (dir, bundled) in folders {
            let Some(folder) = plugin_folder_name(&dir).map(std::borrow::Cow::into_owned) else { continue };
            let manifest = Manifest::load(&dir).and_then(|manifest| {
                match self.plugins.iter().find(|p| p.id == manifest.id) {
                    Some(other) => Err(crate::tr!(
                        "The ID \"{id}\" is the same as in the folder \"{folder}\"",
                        id = manifest.id,
                        folder = other.folder
                    )),
                    None => Ok(manifest),
                }
            });
            let manifest = match manifest {
                Ok(manifest) => Rc::new(manifest),
                Err(e) => {
                    self.log_line(&crate::tr!("[{id}] Load error: {error}", id = folder, error = e));
                    let mut plugin = Plugin::new(folder.clone(), dir, folder);
                    plugin.bundled = bundled;
                    plugin.error = Some(e);
                    self.plugins.push(plugin);
                    continue;
                }
            };
            let mut plugin = Plugin::new(folder, dir, manifest.name.clone());
            plugin.bundled = bundled;
            plugin.id = manifest.id.clone();
            plugin.version = manifest.version.clone();
            plugin.description = manifest.description.clone();
            plugin.author = manifest.author.clone();
            plugin.enabled = !disabled.contains(&manifest.id);
            plugin.manifest = Some(manifest.clone());
            // 同じ ID を名乗る別のフォルダーに、設定と保存した値を引き継がせない。
            if claimed.insert(plugin.id.clone()) {
                let lease = owner_scan.as_ref().map_err(|e| e.to_string()).and_then(|scan| {
                    self.claim_storage_owner(scan, &plugin.id, Some(&plugin.folder_identity())).map_err(|e| e.to_string())
                });
                match lease {
                    Ok(lease) => plugin._storage_owner = lease,
                    Err(e) => {
                        self.log_line(&crate::tr!("[{id}] Load error: {error}", id = plugin.id, error = e));
                        // No runtime, contributions or settings section for an unbound owner.
                        plugin.manifest = None;
                        plugin.error = Some(e);
                        self.plugins.push(plugin);
                        continue;
                    }
                }
            }
            if let Some(store) = stores.remove(&(plugin.id.clone(), plugin.folder_identity())) {
                plugin.state.borrow_mut().memory = store;
            }
            if let Some(grant) = plugin.grant() {
                plugin.approval = self.permissions.approval(&plugin.id, &grant);
            }
            if plugin.enabled
                && let Err(e) = prepare(&mut plugin, &manifest)
            {
                self.log_line(&crate::tr!("[{id}] Load error: {error}", id = plugin.id, error = e));
                plugin.error = Some(e);
            }
            self.plugins.push(plugin);
        }
        drop(owner_scan);
        for index in 0..self.plugins.len() {
            self.start(index);
        }
        // 読み込みに失敗したもののコマンドなどは登録しない。
        self.register_contributions();
        self.register_translations();
        let plugins = &self.plugins;
        self.reviews.retain(|id| plugins.iter().any(|p| p.id == *id && p.awaiting_approval()));
        self.refresh_runtime_candidates();
        self.drain_log();
    }

    /// Bind the ID to its folder before the plugin or its settings are exposed.
    fn claim_storage_owner(
        &mut self, scan: &settings::OwnerScan, id: &str, folder: Option<&str>,
    ) -> std::io::Result<Option<std::fs::File>> {
        let mut services = self.services.borrow_mut();
        let Services { settings, env, .. } = &mut *services;
        let (lease, retired) = settings.claim(scan, env.storage_dir.as_deref(), id, folder)?;
        if retired {
            services.storage.remove(id);
            services.storage_next.remove(id);
        }
        Ok(lease)
    }

    /// 有効で承認されたプラグインのコードを読み込む。
    fn start(&mut self, index: usize) {
        self.stop(index);
        let instance = self.next_instance;
        self.next_instance += 1;
        let services = self.services.clone();
        let plugin = &mut self.plugins[index];
        let Some(manifest) = plugin.manifest.clone() else { return };
        if !plugin.enabled || plugin.error.is_some() {
            return;
        }
        if plugin.approval == Approval::Granted && self.permissions.persistent() {
            self.permission_check_due.get_or_insert_with(|| std::time::Instant::now() + PERMISSION_CHECK_INTERVAL);
        }
        let granted = match plugin.approval {
            Approval::Granted => manifest.permissions.clone(),
            _ => BTreeSet::new(),
        };
        plugin.info = Rc::new(PluginInfo {
            id: manifest.id.clone(),
            name: manifest.name.clone(),
            instance,
            dir: plugin.dir.clone(),
            permissions: granted,
            commands: manifest.commands.iter().map(|c| c.id.clone()).collect(),
            views: manifest.contributes.views.clone(),
            settings: manifest.settings.clone(),
        });
        if !plugin.approval.allows_running() {
            return;
        }
        let started: Result<Option<Box<dyn Runtime>>, String> = match manifest.runtime {
            RuntimeKind::Process => {
                let services = services.borrow();
                // Only packages enrolled for official code updates need the
                // extra child-owned replacement lease. Ordinary user/third-party
                // plugins retain their existing folder ownership/reload behavior.
                let owner_data = (!plugin.bundled && plugin.dir.join(official_bundle::MARKER).is_file())
                    .then_some(services.env.storage_dir.as_deref()).flatten();
                ProcessRuntime::start(plugin.info.clone(), &manifest.command, services.tasks.waker.clone(), owner_data).map(Some)
            }
            RuntimeKind::Rhai => load_script(plugin, &manifest, services),
        };
        match started {
            Ok(runtime) => plugin.runtime = runtime,
            Err(e) => {
                let message = crate::tr!("[{id}] Load error: {error}", id = plugin.id, error = e);
                plugin.error = Some(e);
                push_log(&self.services.borrow().log, &message);
            }
        }
    }

    /// コードを止め、非同期の処理と画面の内容を捨てる。
    fn stop(&mut self, index: usize) {
        let plugin = &mut self.plugins[index];
        if let Some(mut runtime) = plugin.runtime.take() {
            runtime.shutdown();
        }
        plugin.change_failures = 0;
        plugin.async_failures = 0;
        {
            let mut state = plugin.state.borrow_mut();
            let memory = std::mem::take(&mut state.memory);
            *state = PluginState { memory, ..Default::default() };
        }
        let instance = plugin.info.instance;
        let key_of = |view: &str| contrib::view_key(&plugin.id, view);
        self.views.iter().filter(|v| v.plugin == plugin.id).for_each(|v| {
            self.opened_views.remove(&key_of(&v.spec.id));
        });
        let mut services = self.services.borrow_mut();
        services.tasks.cancel_instance(instance);
        services.dialogs.retain(|d| d.instance != instance);
        services.revision += 1;
    }

    /// すべてのプラグインを止める(アプリの終了時)。
    pub fn shutdown(&mut self) {
        for index in 0..self.plugins.len() {
            self.stop(index);
        }
    }

    /// 有効で読み込めたプラグインの言語パックを、表示言語の仕組みに渡す。
    /// 言語パックは JSON を読むだけでコードを実行しないので、権限の承認は要らない。
    fn register_translations(&mut self) {
        let mut packs = Vec::new();
        let mut messages = Vec::new();
        let mut official_targets = Vec::new();
        let data = self.services.borrow().env.storage_dir.clone();
        for plugin in &mut self.plugins {
            plugin.official_language_version = None;
            let Some(manifest) = plugin.manifest.as_ref() else { continue };
            if plugin.error.is_some() || !plugin.approval.allows_running() {
                continue;
            }
            let enabled = plugin.enabled;
            // Disabled official packs still have an installed overlay version.
            // Ordinary disabled plugins are not read; no disabled pack is registered
            // or made an update candidate.
            if !enabled && (data.is_none() || official_release::locale(&plugin.id).is_none()
                || manifest.contributes.translations.len() != 1) {
                continue;
            }
            let mut installed_version = None;
            for (spec, path) in manifest.translation_files(&plugin.dir) {
                let label = format!("[{}] {}", plugin.id, spec.file);
                let loaded = path
                    .and_then(|path| read_text(&path, crate::i18n::MAX_PACK_BYTES))
                    .and_then(|text| {
                        let mut warnings = Vec::new();
                        let mut table = crate::i18n::parse_pack(&text, &label, &mut warnings);
                        if enabled { messages.extend(warnings); }
                        if table.is_ok()
                            && let Some(data) = &data
                            && let Some(target) = official_packs::identify(plugin, spec, &text)
                        {
                            if let Some((version, updated)) = official_packs::read_installed(data, &target) {
                                let mut warnings = Vec::new();
                                if let Ok(updated_table) = crate::i18n::parse_pack(&updated, &label, &mut warnings) {
                                    table = Ok(updated_table);
                                    installed_version = Some(version);
                                    if enabled { messages.extend(warnings); }
                                }
                            }
                            if enabled { official_targets.push(target); }
                        }
                        table
                    });
                if enabled {
                    match loaded {
                        Ok(table) => packs.push(crate::i18n::Pack {
                            language: spec.language.clone(),
                            name: spec.name.clone(),
                            table,
                        }),
                        Err(e) => messages.push(format!("{label}: {e}")),
                    }
                }
            }
            plugin.official_language_version = installed_version;
        }
        self.official_targets = official_targets;
        self.official_updates.refresh_selection();
        crate::i18n::set_packs(packs);
        messages.iter().for_each(|m| self.log_line(m));
    }

    pub(crate) fn start_official_updates(&mut self) {
        self.official_updates.activate();
        self.runtime_updates.activate();
    }

    pub(crate) fn check_official_updates_now(&mut self) {
        self.official_updates.check_now();
        self.runtime_updates.check_now();
    }

    fn refresh_runtime_candidates(&mut self) {
        self.runtime_updates.replace_candidates(self.plugins.iter().filter(|p| {
            !p.bundled && p.manifest.is_some() && p._storage_owner.is_some()
                && official_release::locale(&p.id).is_none()
                && p.dir.join(official_bundle::MARKER).is_file()
        }).map(|p| official_runtime_poll::Candidate {
            dir: p.dir.clone(), id: p.id.clone(), version: p.version.clone(),
        }).collect());
    }

    /// The reason remains visible in Extensions until the next successful
    /// scan; a transient notification must not make a blocked scan look empty.
    pub(crate) fn scan_error(&self) -> Option<&str> { self.scan_error.as_deref() }

    pub(crate) fn record_scan_error(&mut self, error: String) {
        self.scan_retry = None;
        self.scan_retry_count = 0;
        self.log_line(&error);
        self.scan_error = Some(error);
    }

    pub(crate) fn scan_retry_pending(&self) -> bool { self.scan_retry.is_some() }

    pub(crate) fn scan_finished(&self) -> bool {
        self.scan_error.is_none() && !self.scan_retry_pending()
    }

    pub(crate) fn scan_retry_due(&mut self, ctx: &eframe::egui::Context) -> bool {
        let Some(when) = self.scan_retry else { return false };
        let now = std::time::Instant::now();
        if when > now {
            ctx.request_repaint_after(when - now);
            return false;
        }
        self.scan_retry = None;
        true
    }

    pub(crate) fn poll_runtime_updates(&mut self, ctx: &eframe::egui::Context, enabled: bool) {
        self.runtime_updates.poll(ctx, enabled);
    }

    pub(crate) fn runtime_update_offer(&self) -> Option<(&str, &str, u64)> {
        let ready = self.runtime_updates.pending.as_ref()?;
        Some((&ready.bundle.receipt.id, &ready.bundle.receipt.version, self.runtime_updates.generation))
    }

    pub(crate) fn runtime_update_details(&self) -> Option<RuntimeUpdateDetails> {
        let ready = self.runtime_updates.pending.as_ref()?;
        let receipt = &ready.bundle.receipt;
        // Use the already authenticated bundle, not files read separately from
        // the installation and not any manifest-provided URL.
        let text = std::str::from_utf8(ready.bundle.files.get(manifest::MANIFEST_FILE)?).ok()?;
        let manifest = manifest::Manifest::parse(text).ok()?;
        if manifest.id != receipt.id || manifest.version != receipt.version
            || ready.installed.id != receipt.id
            || !official_release::newer(&receipt.version, &ready.installed.version)
        {
            return None;
        }
        Some(RuntimeUpdateDetails {
            installed_version: ready.installed.version.clone(),
            description: official_update_description(&manifest.description),
            release_url: official_runtime_release_url(&receipt.release_tag)?,
        })
    }

    pub(crate) fn dismiss_runtime_update(&mut self) {
        self.runtime_updates.pending = None;
    }

    pub(crate) fn confirm_runtime_update(&mut self) -> Result<String, RuntimeUpdateFailure> {
        let ready = self.runtime_updates.pending.take().ok_or("No pending official plugin update")?;
        let id = ready.installed.id.as_str();
        let index = self.plugins.iter().position(|p| !p.bundled && p.id == id
            && p.version == ready.installed.version && p.dir == ready.dir
            && p.manifest.is_some() && p._storage_owner.is_some())
            .ok_or("The installed plugin has changed")?;
        if !self.permissions.persistent() {
            return Err("Persistent permission storage is unavailable".into());
        }
        let (root, data, _scan) = {
            let mut services = self.services.borrow_mut();
            // Hold the scan lease for the whole swap, including revocation
            // and reacquisition of the shared owner lease.
            let scan = services.settings.begin_scan().map_err(|e| e.to_string())?;
            (services.env.plugins_dir.clone(), services.env.storage_dir.clone().ok_or("Missing plugin storage directory")?, scan)
        };
        official_bundle_apply::preflight(&root, &ready)?;
        let exclusive = settings::checked_update_owner(&data, id).map_err(|e| e.to_string())?;
        runtime::ensure_update_quiescent()?;
        if self.services.borrow().tasks.has_background_work() { return Err("Plugin background operations are still running. Try again when they finish.".into()); }
        let stopped = self.plugins[index].runtime.as_mut().map_or(Ok(()), |runtime| runtime.shutdown_for_update());
        self.stop(index);
        let stopped = stopped.and_then(|_| runtime::ensure_update_quiescent()).and_then(|_| {
            if self.services.borrow().tasks.has_background_work() { Err("Plugin background operations are still running.".into()) } else { Ok(()) }
        });
        if let Err(error) = stopped {
            self.plugins[index].error = Some(error.clone());
            self.register_contributions();
            self.register_translations();
            return Err(error.into());
        }
        let lease = self.plugins[index]._storage_owner.take().ok_or("Missing plugin owner lease")?;
        if let Err(error) = lease.unlock().and_then(|_| exclusive.try_lock().map_err(std::io::Error::other)) {
            if lease.try_lock_shared().is_ok() {
                self.plugins[index]._storage_owner = Some(lease);
                drop(_scan);
                self.permissions.refresh();
                if let Some(grant) = self.plugins[index].grant() {
                    self.plugins[index].approval = self.permissions.approval(id, &grant);
                }
                if official_bundle::verify_tree(&ready.dir, &ready.installed, &ready.installed_receipt_bytes).is_ok() {
                    self.start(index);
                } else {
                    self.plugins[index].error = Some("The installed plugin has changed".into());
                }
                self.register_contributions();
                self.register_translations();
            } else {
                self.plugins[index].error = Some(error.to_string());
                self.register_contributions();
                self.register_translations();
            }
            return Err(RuntimeUpdateFailure {
                message: error.to_string(),
                restarted: self.plugins[index].runtime.is_some(),
            });
        }
        drop(lease);
        let lease = exclusive;
        // The newly installed bytes must never inherit an old authorization.
        // Durable failure leaves the plugin stopped, not implicitly approved.
        let revoked = self.permissions.revoke(id);
        let result = match revoked {
            Ok(()) => official_bundle_apply::apply(&root, &ready),
            Err(error) => Err(error),
        };
        let lock = lease.unlock().and_then(|_| lease.try_lock_shared().map_err(std::io::Error::other));
        if lock.is_ok() {
            self.plugins[index]._storage_owner = Some(lease);
        } else {
            self.plugins[index].error = Some("Cannot reacquire plugin owner lease".into());
        }
        if let Err(error) = result {
            drop(_scan);
            let plugin = &mut self.plugins[index];
            if let Some(grant) = plugin.grant() {
                plugin.approval = self.permissions.approval(id, &grant);
            }
            if lock.is_ok()
                && official_bundle::verify_tree(&ready.dir, &ready.installed, &ready.installed_receipt_bytes).is_ok()
            {
                self.start(index);
                // A successful revocation is durable even if applying files
                // failed. The verified old plugin may request fresh consent;
                // never reinstate an authorization for it automatically.
                self.request_review(id);
            } else {
                self.plugins[index].error = Some(error.clone());
            }
            self.register_contributions();
            self.register_translations();
            return Err(RuntimeUpdateFailure {
                message: error,
                restarted: self.plugins[index].runtime.is_some(),
            });
        }
        // Rebuild only this plugin. A verified replacement must not cause
        // unrelated installed runtimes to receive another startup event.
        let verified = official_bundle::verify_tree(&ready.dir, &ready.bundle.receipt, &ready.bundle.receipt_bytes)
            .and_then(|_| Manifest::load(&ready.dir))
            .and_then(|manifest| {
                if manifest.id == id && manifest.version == ready.bundle.receipt.version {
                    Ok(manifest)
                } else {
                    Err("Updated plugin identity changed".into())
                }
            });
        let manifest = match (lock, verified) {
            (Ok(()), Ok(manifest)) => Rc::new(manifest),
            (lock, verified) => {
                let error = lock.err().map(|e| e.to_string()).or_else(|| verified.err())
                    .unwrap_or_else(|| "Cannot activate the installed plugin".into());
                self.plugins[index].error = Some(error.clone());
                self.plugins[index].manifest = None;
                self.register_contributions();
                self.register_translations();
                self.refresh_runtime_candidates();
                return Err(format!("The files were updated, but plugin activation was blocked: {error}").into());
            }
        };
        let old = &mut self.plugins[index];
        let mut plugin = Plugin::new(old.folder.clone(), old.dir.clone(), manifest.name.clone());
        plugin.id = manifest.id.clone();
        plugin.version = manifest.version.clone();
        plugin.description = manifest.description.clone();
        plugin.author = manifest.author.clone();
        plugin.enabled = old.enabled;
        plugin.manifest = Some(manifest.clone());
        plugin._storage_owner = old._storage_owner.take();
        plugin.state.borrow_mut().memory = std::mem::take(&mut old.state.borrow_mut().memory);
        if let Some(grant) = plugin.grant() {
            plugin.approval = self.permissions.approval(id, &grant);
        }
        if plugin.enabled && let Err(error) = prepare(&mut plugin, &manifest) {
            plugin.error = Some(error);
        }
        self.plugins[index] = plugin;
        self.reviews.retain(|review| review != id);
        self.declined.remove(id);
        drop(_scan);
        self.start(index);
        self.register_contributions();
        self.register_translations();
        self.refresh_runtime_candidates();
        self.request_review(id);
        Ok(crate::tr!("Official plugin {id} updated to {version}.", id = id,
            version = ready.bundle.receipt.version))
    }

    pub(crate) fn updated_plugin_startup(&mut self, id: &str, ctx: &EditorContext) -> Vec<PluginEffect> {
        self.emit_to(id, PluginEvent::Startup, &serde_json::Value::Null, ctx)
    }

    pub(crate) fn poll_official_updates(&mut self, ctx: &eframe::egui::Context, enabled: bool) -> Option<String> {
        let ready = {
            let services = self.services.borrow();
            self.official_updates.poll(ctx, enabled, &self.official_targets, services.env.storage_dir.as_deref()?)
        }?;
        let data = self.services.borrow().env.storage_dir.clone()?;
        // Recheck the selected pack and loaded identity before the worker's
        // result is allowed to make a durable change.
        if !enabled || !self.official_targets.contains(&ready.target)
            || !ready.target.locale.eq_ignore_ascii_case(&crate::i18n::effective_language())
        {
            return None;
        }
        match official_packs::apply_overlay(&data, &ready.target, &ready.offer.version, ready.offer.sha256, &ready.text) {
            Ok(true) => {
                // Refresh only the inert translation data; do not restart
                // plugins, re-run scripts or change their permission grants.
                self.register_translations();
                Some(crate::i18n::tf("Official language pack updated to {version}.", &[("version", &ready.offer.version)]))
            }
            Ok(false) => None,
            Err(error) => {
                self.log_line(&format!("Official language pack update was not applied: {error}"));
                Some(crate::i18n::tf("Could not update official plugin: {error}", &[("error", &error)]))
            }
        }
    }

    /// コマンド、画面、メニュー、キー割り当てをまとめる。重複するキーやテーマ名は取り除く。
    fn register_contributions(&mut self) {
        let mut used = reserved_keybindings();
        used.extend(self.user_reserved_keys.iter().copied());
        let mut theme_names = BTreeSet::new();
        let mut owners = std::collections::HashMap::new();
        let mut menus = Vec::new();
        let mut messages = Vec::new();
        self.commands.clear();
        self.bindings.clear();
        self.views.clear();
        for plugin in &mut self.plugins {
            let Some(manifest) = plugin.manifest.clone() else { continue };
            if !plugin.enabled || plugin.error.is_some() {
                continue;
            }
            let id = plugin.id.clone();
            // コマンド自身の指定を先に登録。複数のキーがあれば最初の表記をパレットに出す。
            let direct = plugin.commands.iter().filter(|c| !c.keybinding.is_empty()).map(|c| (c, c.keybinding.as_str()));
            let additional = manifest.contributes.keybindings.iter().filter_map(|binding| {
                let command = plugin.commands.iter().find(|c| c.name == binding.command)?;
                Some((command, binding.key.trim()))
            });
            let mut labels = BTreeMap::new();
            for (command, key) in direct.chain(additional) {
                let Some(shortcut) = parse_shortcut(key) else {
                    messages.push(crate::tr!("[{id}] The key binding {key} has an invalid format", id = id, key = key));
                    continue;
                };
                if crate::shortcuts::backend_consumed(shortcut) || !used.insert(shortcut) {
                    messages.push(crate::tr!("[{id}] The key binding {key} conflicts with another action", id = id, key = key));
                    continue;
                }
                self.bindings.push((shortcut, command.id.clone()));
                labels.entry(&command.id).or_insert(key);
            }
            plugin.themes.retain(|theme| {
                let fresh = theme_names.insert(theme.name.clone());
                if !fresh {
                    messages.push(crate::tr!("[{id}] The theme name {name} is duplicated", id = id, name = theme.name));
                }
                fresh
            });
            for command in &plugin.commands {
                owners.insert(command.id.clone(), manifest.permissions.clone());
                if !command.hidden {
                    self.commands.push(PluginCommand {
                        id: command.id.clone(),
                        title: command.title.clone(),
                        keybinding: labels.get(&command.id).copied().unwrap_or_default().to_owned(),
                    });
                }
            }
            for spec in &manifest.contributes.views {
                let key = contrib::view_key(&id, &spec.id);
                self.views.push(ViewInfo { key, plugin: id.clone(), spec: spec.clone() });
                self.commands.push(PluginCommand {
                    id: format!("pluginview.{key}"),
                    title: crate::tr!("Show: {title}", title = spec.title),
                    keybinding: String::new(),
                });
            }
            for menu in &manifest.contributes.menus {
                let Some(command) = plugin.commands.iter().find(|c| c.name == menu.command) else { continue };
                let mut menu = menu.clone();
                menu.command.clone_from(&command.id);
                if menu.title.is_empty() {
                    menu.title.clone_from(&command.title);
                }
                menus.push(menu);
            }
        }
        self.menus = Menus(Rc::new(menus));
        let mut services = self.services.borrow_mut();
        services.command_owners = owners;
        services.revision += 1;
        messages.iter().for_each(|m| push_log(&services.log, m));
    }

    /// Rebuild only contributions, without restarting user plugins or executing scripts.
    pub(crate) fn reserve_user_shortcuts(&mut self, keys: Vec<KeyboardShortcut>) {
        if keys != self.user_reserved_keys {
            self.user_reserved_keys = keys;
            if !self.plugins.is_empty() {
                self.register_contributions();
            }
        }
    }

    pub fn commands(&self) -> &[PluginCommand] {
        &self.commands
    }

    /// (キー割り当て, コマンド ID)。
    pub fn keybindings(&self) -> &[(KeyboardShortcut, String)] {
        &self.bindings
    }

    /// プラグインが追加した配色テーマ。
    pub fn themes(&self) -> Vec<Theme> {
        self.plugins.iter().filter(|p| p.enabled && p.error.is_none()).flat_map(|p| p.themes.iter().cloned()).collect()
    }

    /// 下部パネル「出力」に出すログ。
    pub fn log_lines(&self) -> &[String] {
        &self.log
    }

    fn log_line(&self, line: &str) {
        push_log(&self.services.borrow().log, line);
    }

    fn drain_log(&mut self) {
        let services = self.services.borrow();
        self.log.append(&mut services.log.borrow_mut());
        let excess = self.log.len().saturating_sub(MAX_LOG_LINES);
        self.log.drain(..excess);
    }
}

impl Drop for PluginHost {
    /// 子プロセスや非同期の処理を残さない。
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn load_script(
    plugin: &Plugin,
    manifest: &Manifest,
    services: SharedServices,
) -> Result<Option<Box<dyn Runtime>>, String> {
    let Some(path) = manifest.script_path(&plugin.dir)? else {
        return match manifest.commands.first() {
            Some(command) => Err(crate::tr!("There is no script to run the command \"{id}\"", id = command.id)),
            None => Ok(None),
        };
    };
    let source = read_text(&path, manifest::MAX_SCRIPT_BYTES)?;
    let script = Script::load(plugin.info.clone(), plugin.state.clone(), services, &source)?;
    for command in &manifest.commands {
        if !script.has_function(&command.function) {
            return Err(crate::tr!(
                "The function {function}() of the command \"{id}\" is not in the script (define it without arguments)",
                function = command.function,
                id = command.id
            ));
        }
    }
    Ok(Some(Box::new(script)))
}

fn plugin_folder_name(dir: &Path) -> Option<std::borrow::Cow<'_, str>> {
    let name = dir.file_name()?;
    #[cfg(windows)]
    return Some(name.to_string_lossy());
    // 表示用の置換文字で、別の場所の承認や保存した値を受け継がない。
    #[cfg(not(windows))]
    return name.to_str().map(std::borrow::Cow::Borrowed);
}

// Windows の既存の扱いは保持し、Linux では大文字小文字が異なる別フォルダーを区別する。
fn normalize_folder(folder: &str) -> String {
    #[cfg(windows)]
    return folder.to_lowercase();
    #[cfg(not(windows))]
    return folder.to_owned();
}

/// 守る場所(データフォルダー、プラグインのフォルダー)を、実際の場所に直して覚える。
fn refresh_protection(env: &mut api::Env) {
    let protected = guard::Protected::resolve(&[&env.data_dir, &env.config_dir], &env.plugins_dir, &env.plugin_folders, &env.bundled_dirs);
    env.protected = Some(Rc::new(protected));
}

/// 同梱のプラグイン(`plugins` フォルダー)がそろっているか。足りなければ、その旨を出して false。
/// プラグインを取り除いた状態でもテストが通るように、同梱のプラグインを読むテストはこれで飛ばす。
#[cfg(test)]
pub(crate) fn bundled_present(ids: &[&str]) -> bool {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../plugins");
    let missing: Vec<&&str> = ids.iter().filter(|id| !dir.join(id).join("plugin.toml").is_file()).collect();
    if !missing.is_empty() {
        eprintln!("skipping: bundled plugins {missing:?} are missing (the plugins folder is empty)");
    }
    missing.is_empty()
}


#[cfg(test)]
mod runtime_update_details_tests {
    use super::*;

    #[test]
    fn official_changes_url_uses_only_the_pinned_repository_and_canonical_tag() {
        assert_eq!(official_runtime_release_url("v1.2.0").as_deref(),
            Some("https://github.com/nmk-3/RustCode-Plugins/releases/tag/v1.2.0"));
        assert!(official_runtime_release_url("v65535.0.1").is_some());
        for bad in ["1.2.0", "v01.2.0", "v1.2.0/", "v1.2.0?next=https://example.org",
            "v1.2.0#x", "v1.2.0%2f", "v65536.0.1", "v1.2.0-beta", "v1.2.0\n"] {
            assert!(official_runtime_release_url(bad).is_none(), "{bad:?}");
        }
    }

    #[test]
    fn official_description_cannot_add_lines_or_invisible_controls() {
        let text = official_update_description("  Format\u{202e}ter\n\n\t\u{200d}features\u{0}   ");
        assert_eq!(text, "Format ter features");
        let long = official_update_description(&"文".repeat(500));
        assert!(long.chars().count() <= 241 && long.ends_with('…'));
    }
}
