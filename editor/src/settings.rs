use std::collections::BTreeSet;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

mod system_theme;

const FALLBACK_THEME: &str = "Dark Modern";
const MAX_RECENT_FOLDERS: usize = 10;
const MAX_RECENT_COMMANDS: usize = 8;

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub font_size: f32,
    pub word_wrap: bool,
    pub minimap: bool,
    /// 選択中のテーマ名。組み込み(`Theme::builtin`)のほか、プラグインが追加できる。
    #[serde(default = "String::new")]
    pub theme: String,
    /// Session-only baseline for missing settings and "Reset to default", never serialized.
    #[serde(skip)]
    pub(crate) default_theme: &'static str,
    /// 表示言語の ID。"auto"(既定)は、入っている言語パックを使う。"en" は英語に固定。ほかは、言語パックのプラグインが足す(i18n.rs)。
    /// 保存名を `display_language` にしてあるのは、最初の版が既定として書き込んだ `language: "en"` を引き継がないため。
    #[serde(rename = "display_language")]
    pub language: String,
    pub disabled_plugins: BTreeSet<String>,
    #[serde(serialize_with = "stored_paths::serialize_one", deserialize_with = "stored_paths::deserialize_one")]
    pub last_folder: Option<PathBuf>,
    /// 1〜16。
    pub tab_size: usize,
    pub insert_spaces: bool,
    /// 入力が止まったら自動で保存する。
    pub auto_save: bool,
    pub render_whitespace: bool,
    pub indent_guides: bool,
    pub breadcrumbs: bool,
    pub show_activity_bar: bool,
    pub show_status_bar: bool,
    /// フォルダーの名前で色を分ける（既定はオフ）。
    pub colored_folders: bool,
    pub lsp_enabled: bool,
    /// Only explicit, user-global external LSP choices. Empty means bundled rx-lsp.
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub(crate) external_lsp_servers: crate::lsp::external::ExternalServers,
    /// Legacy setup preference retained for compatibility with existing profiles; no longer used.
    pub lsp_setup_seen: bool,
    /// 安定版の更新を確認する。アーカイブ版のダウンロードには毎回の同意が必要。
    pub auto_update: bool,
    /// 新しい順。
    #[serde(serialize_with = "stored_paths::serialize_many", deserialize_with = "stored_paths::deserialize_many")]
    pub recent_folders: Vec<PathBuf>,
    /// コマンドパレットで使ったコマンド(新しい順)。
    pub recent_commands: Vec<String>,
    /// Only user-defined keybinding differences from the built-in defaults.
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub(crate) shortcut_overrides: crate::shortcuts::Overrides,
}

/// UI labels may be lossy but actionable file identities must round trip. Ordinary
/// paths stay human readable. NUL cannot start a real filename on either OS.
pub(crate) fn encode_path(path: &Path) -> String {
    path.to_str().map(str::to_owned).unwrap_or_else(|| {
        format!("\0{}", serde_json::to_string(path.as_os_str()).expect("OsStr always serializes to JSON"))
    })
}

pub(crate) fn decode_path(value: &str) -> Result<PathBuf, serde_json::Error> {
    match value.strip_prefix('\0') {
        Some(encoded) => serde_json::from_str::<std::ffi::OsString>(encoded).map(PathBuf::from),
        None => Ok(PathBuf::from(value)),
    }
}

mod stored_paths {
    use super::*;
    use serde::{Deserializer, Serializer, de::Error};

    pub(super) fn serialize_one<S: Serializer>(p: &Option<PathBuf>, s: S) -> Result<S::Ok, S::Error> {
        p.as_deref().map(encode_path).serialize(s)
    }
    pub(super) fn deserialize_one<'de, D: Deserializer<'de>>(d: D) -> Result<Option<PathBuf>, D::Error> {
        Option::<String>::deserialize(d)?.as_deref().map(decode_path).transpose().map_err(D::Error::custom)
    }
    pub(super) fn serialize_many<S: Serializer>(paths: &[PathBuf], s: S) -> Result<S::Ok, S::Error> {
        s.collect_seq(paths.iter().map(|p| encode_path(p)))
    }
    pub(super) fn deserialize_many<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<PathBuf>, D::Error> {
        Vec::<String>::deserialize(d)?.into_iter().map(|s| decode_path(&s).map_err(D::Error::custom)).collect()
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            font_size: 14.0,
            word_wrap: false,
            minimap: true,
            theme: FALLBACK_THEME.into(),
            default_theme: FALLBACK_THEME,
            language: crate::i18n::AUTO_LANGUAGE.into(),
            disabled_plugins: BTreeSet::new(),
            last_folder: None,
            tab_size: 4,
            insert_spaces: true,
            auto_save: false,
            render_whitespace: false,
            indent_guides: true,
            breadcrumbs: true,
            show_activity_bar: true,
            show_status_bar: true,
            colored_folders: false,
            lsp_enabled: true,
            external_lsp_servers: Default::default(),
            lsp_setup_seen: false,
            auto_update: true,
            recent_folders: Vec::new(),
            recent_commands: Vec::new(),
            shortcut_overrides: Default::default(),
        }
    }
}

/// Defaults are a presentation fallback, not proof that a previous plugin
/// enable/disable configuration was read successfully.
#[derive(Debug)]
pub(crate) enum SettingsLoadStatus {
    Loaded,
    Missing,
    Malformed(Option<PathBuf>),
    Unavailable(io::Error),
}

impl SettingsLoadStatus {
    pub(crate) fn is_broken(&self) -> bool {
        matches!(self, Self::Malformed(_) | Self::Unavailable(_))
    }

    #[cfg(test)]
    fn backup(&self) -> Option<&PathBuf> {
        match self {
            Self::Malformed(backup) => backup.as_ref(),
            _ => None,
        }
    }
}

impl Settings {
    pub fn path() -> PathBuf {
        crate::paths::config_dir().join("settings.json")
    }

    /// 読めなければ None。メモ帳などが付ける BOM は読み飛ばす。
    #[cfg(test)]
    fn parse(json: &str) -> Option<Self> {
        Self::parse_with_default(json, FALLBACK_THEME)
    }

    fn parse_with_default(json: &str, default_theme: &'static str) -> Option<Self> {
        let mut settings: Self = serde_json::from_str(json.trim_start_matches('\u{feff}')).ok()?;
        settings.default_theme = default_theme;
        if settings.theme.is_empty() {
            default_theme.clone_into(&mut settings.theme);
        }
        settings.sanitize();
        Some(settings)
    }

    /// ファイルを読む。読めない、または誤りがあれば None。
    pub fn read(path: &Path) -> Option<Self> {
        Self::read_with_default(path, FALLBACK_THEME)
    }

    pub(crate) fn read_with_default(path: &Path, default_theme: &'static str) -> Option<Self> {
        Self::read_result_with_default(path, default_theme).ok()
    }

    pub(crate) fn read_result_with_default(path: &Path, default_theme: &'static str) -> io::Result<Self> {
        let text = std::fs::read_to_string(path)?;
        Self::parse_with_default(&text, default_theme).ok_or_else(|| io::ErrorKind::InvalidData.into())
    }

    /// 手で書き換えられた値でも落ちないように、範囲に収める。
    pub fn sanitize(&mut self) {
        self.font_size = if self.font_size.is_finite() { self.font_size.clamp(8.0, 32.0) } else { 14.0 };
        self.tab_size = self.tab_size.clamp(1, 16);
        self.language = self.language.trim().to_owned();
        if !crate::i18n::valid_language_id(&self.language) {
            self.language = crate::i18n::AUTO_LANGUAGE.into();
        }
        self.recent_folders.truncate(MAX_RECENT_FOLDERS);
        self.recent_commands.truncate(MAX_RECENT_COMMANDS);
        crate::shortcuts::sanitize(&mut self.shortcut_overrides);
    }

    pub fn remember_command(&mut self, id: &str) {
        self.recent_commands.retain(|c| c != id);
        self.recent_commands.insert(0, id.to_owned());
        self.recent_commands.truncate(MAX_RECENT_COMMANDS);
    }

    pub fn remember_folder(&mut self, folder: &Path) {
        self.recent_folders.retain(|p| p != folder);
        self.recent_folders.insert(0, folder.to_path_buf());
        self.recent_folders.truncate(MAX_RECENT_FOLDERS);
        self.last_folder = Some(folder.to_path_buf());
    }

    /// 設定を読む。壊れていて読めなかった場合は、既定値と、控えた先を返す。
    pub(crate) fn load(window_theme: Option<winit::window::Theme>) -> (Self, SettingsLoadStatus) {
        let path = Self::path();
        #[cfg(windows)]
        if path.symlink_metadata().is_err_and(|err| err.kind() == io::ErrorKind::NotFound)
            && let Some(language) = crate::update::installer_language()
        {
            return Self::load_from_with_language(&path, system_theme::initial(window_theme), Some(&language));
        }
        Self::load_from(&path, system_theme::initial(window_theme))
    }

    pub(crate) fn load_from(path: &Path, default_theme: &'static str) -> (Self, SettingsLoadStatus) {
        Self::load_from_with_language(path, default_theme, None)
    }

    fn load_from_with_language(path: &Path, default_theme: &'static str, initial_language: Option<&str>) -> (Self, SettingsLoadStatus) {
        let defaults = || Settings { theme: default_theme.into(), default_theme, ..Self::default() };
        let bytes = match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) => {
                // A broken link, directory, or unavailable entry is not a
                // first launch with no settings file.
                if error.kind() == io::ErrorKind::NotFound
                    && path.symlink_metadata().is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
                {
                    let mut settings = defaults();
                    if let Some(language) = initial_language
                        && crate::i18n::valid_language_id(language)
                    {
                        language.clone_into(&mut settings.language);
                    }
                    return (settings, SettingsLoadStatus::Missing);
                }
                return (defaults(), SettingsLoadStatus::Unavailable(error));
            }
        };
        if let Some(settings) = std::str::from_utf8(&bytes).ok().and_then(|s| Self::parse_with_default(s, default_theme)) {
            return (settings, SettingsLoadStatus::Loaded);
        }
        // Preserve the original and a recovery copy; startup cannot restore defaults over it.
        (defaults(), SettingsLoadStatus::Malformed(backup_broken(path, &bytes)))
    }

    /// Persist only changes made in this editor since its last successful
    /// save/load. Another editor's untouched settings must not be overwritten.
    pub(crate) fn save_delta(&self, baseline: &Self, path: &Path) -> io::Result<()> {
        let resolved = crate::plugin::settings_path(path)?;
        let path = resolved.path();
        let lock = crate::plugin::private_write_lock(&path.with_extension("json.write-lock"))?;
        let verify = || { resolved.verify()?; lock.verify(path) };
        verify()?;
        let live = match std::fs::read_to_string(path) {
            Ok(text) => Self::parse_with_default(&text, self.default_theme)
                .ok_or(io::ErrorKind::InvalidData)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                verify()?;
                return self.save_to(path);
            }
            Err(e) => return Err(e),
        };
        let merged = self.merge_delta(baseline, &live)?;
        verify()?;
        merged.save_to(path)
    }

    fn merge_delta(&self, baseline: &Self, live: &Self) -> io::Result<Self> {
        let before = serde_json::to_value(baseline)?;
        let after = serde_json::to_value(self)?;
        let mut merged = serde_json::to_value(live)?;
        let before = before.as_object().ok_or(io::ErrorKind::InvalidData)?;
        let after = after.as_object().ok_or(io::ErrorKind::InvalidData)?;
        let target = merged.as_object_mut().ok_or(io::ErrorKind::InvalidData)?;
        for key in before.keys().chain(after.keys()).collect::<BTreeSet<_>>() {
            if matches!(key.as_str(), "disabled_plugins" | "shortcut_overrides" | "recent_folders" | "recent_commands" | "external_lsp_servers")
                || before.get(key) == after.get(key) { continue; }
            match after.get(key) {
                Some(value) => { target.insert(key.clone(), value.clone()); }
                None => { target.remove(key); }
            }
        }
        let mut merged: Self = serde_json::from_value(merged)?;
        merged.default_theme = self.default_theme;
        // Apply individual plugin toggles and shortcut differences; these are
        // independent edits even though the serialized field is a collection.
        for id in self.disabled_plugins.difference(&baseline.disabled_plugins) {
            merged.disabled_plugins.insert(id.clone());
        }
        for id in baseline.disabled_plugins.difference(&self.disabled_plugins) {
            merged.disabled_plugins.remove(id);
        }
        for key in baseline.shortcut_overrides.keys().chain(self.shortcut_overrides.keys()).collect::<BTreeSet<_>>() {
            if baseline.shortcut_overrides.get(key) == self.shortcut_overrides.get(key) { continue; }
            match self.shortcut_overrides.get(key) {
                Some(value) => { merged.shortcut_overrides.insert(key.clone(), value.clone()); }
                None => { merged.shortcut_overrides.remove(key); }
            }
        }
        for key in baseline.external_lsp_servers.keys().chain(self.external_lsp_servers.keys()).collect::<BTreeSet<_>>() {
            if baseline.external_lsp_servers.get(key) == self.external_lsp_servers.get(key) { continue; }
            match self.external_lsp_servers.get(key) {
                Some(value) => { merged.external_lsp_servers.insert(key.clone(), value.clone()); }
                None => { merged.external_lsp_servers.remove(key); }
            }
        }
        merge_recent(&baseline.recent_folders, &self.recent_folders, &mut merged.recent_folders, MAX_RECENT_FOLDERS);
        merge_recent(&baseline.recent_commands, &self.recent_commands, &mut merged.recent_commands, MAX_RECENT_COMMANDS);
        merged.sanitize();
        Ok(merged)
    }

    fn save_to(&self, path: &Path) -> io::Result<()> {
        crate::document::write_encoded_file(path, &serde_json::to_vec_pretty(self)?, crate::document::Encoding::Utf8)
    }
}

/// A sequence of remember operations moves entries to the front. Distinguish
/// the promoted prefix from the longest suffix still in baseline order, so a
/// stale window never re-promotes all of its old entries over another window's
/// recent work. Missing entries below the capacity are explicit removals;
/// a full list may have evicted its baseline tail rather than removed it.
fn merge_recent<T: Eq + Clone>(before: &[T], after: &[T], live: &mut Vec<T>, limit: usize) {
    if before == after { return; }
    let mut prefix = after.len();
    let mut end = before.len();
    let mut last_retained = None;
    while prefix != 0 {
        let Some(index) = before[..end].iter().rposition(|entry| entry == &after[prefix - 1]) else { break };
        last_retained.get_or_insert(index);
        end = index;
        prefix -= 1;
    }
    // Do not delete an independently promoted item merely because the local
    // list was full and happened to evict its old tail.
    live.retain(|entry| {
        let Some(index) = before.iter().position(|old| old == entry) else { return true };
        after.contains(entry) || (after.len() == limit && last_retained.is_none_or(|last| index > last))
    });
    for item in after[..prefix].iter().rev() {
        live.retain(|entry| entry != item);
        live.insert(0, item.clone());
    }
    live.truncate(limit);
}

/// 起動を繰り返しても同じ控えは増やさない。別のウィンドウが先に作った場合も上書きしない。
fn backup_broken(path: &Path, bytes: &[u8]) -> Option<PathBuf> {
    for n in 0u64.. {
        let backup = path.with_extension(if n == 0 { "json.bak".to_owned() } else { format!("json.bak{n}") });
        match std::fs::File::create_new(&backup) {
            Ok(mut file) => {
                file.write_all(bytes).ok()?;
                return Some(backup);
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                if std::fs::read(&backup).is_ok_and(|old| old == bytes) {
                    return Some(backup);
                }
            }
            Err(_) => return None,
        }
    }
    None
}

/// 言語の選択肢の先頭に出す「自動」の名前。
pub fn auto_language_label() -> String {
    crate::i18n::t_dyn(crate::i18n::mark("Automatic (use an installed language pack)"))
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_from_two_editors_preserve_independent_settings() {
        let dir = crate::paths::TempDir::new("settings-delta");
        let path = dir.0.join("settings.json");
        let base = Settings::default();
        base.save_to(&path).unwrap();
        let mut first = base.clone();
        first.disabled_plugins.insert("first".into());
        first.theme = "Light Modern".into();
        first.save_delta(&base, &path).unwrap();
        let mut second = base.clone();
        second.disabled_plugins.insert("second".into());
        second.font_size = 20.0;
        second.save_delta(&base, &path).unwrap();
        let saved = Settings::read(&path).unwrap();
        assert_eq!(saved.theme, "Light Modern");
        assert_eq!(saved.font_size, 20.0);
        assert_eq!(saved.disabled_plugins, BTreeSet::from(["first".into(), "second".into()]));
    }


    #[test]
    fn night_review_settings_recent_histories_merge_across_windows() {
        let dir = crate::paths::TempDir::new("recent-merge-a9-4");
        let path = dir.0.join("settings.json");
        let mut base = Settings::default();
        let old = dir.0.join("old");
        let first_folder = dir.0.join("first");
        let second_folder = dir.0.join("second");
        base.remember_folder(&old);
        base.remember_command("old.command");
        base.save_to(&path).unwrap();
        let mut first = base.clone();
        first.remember_folder(&first_folder);
        first.remember_command("first.command");
        first.save_delta(&base, &path).unwrap();
        let mut second = base.clone();
        second.remember_folder(&second_folder);
        second.remember_command("second.command");
        second.save_delta(&base, &path).unwrap();
        let saved = Settings::read(&path).unwrap();
        assert_eq!(saved.recent_folders, vec![second_folder, first_folder, old]);
        assert_eq!(saved.recent_commands, ["second.command", "first.command", "old.command"]);
    }

    #[test]
    fn recent_merge_preserves_external_order_and_explicit_removals() {
        let mut live = vec!["external", "b", "a", "c"];
        merge_recent(&["a", "b", "c"], &["c", "a", "b"], &mut live, 5);
        assert_eq!(live, ["c", "external", "b", "a"]);
        merge_recent(&["a", "b", "c"], &["a", "c"], &mut live, 5);
        assert_eq!(live, ["c", "external", "a"]);
        let mut full = vec!["d", "other", "a", "b"];
        merge_recent(&["a", "b", "c", "d"], &["new", "a", "b", "c"], &mut full, 4);
        assert_eq!(full, ["new", "d", "other", "a"]);
        let mut mixed = vec!["outside", "a", "b", "c", "d"];
        merge_recent(&["a", "b", "c", "d"], &["new", "a", "c", "d"], &mut mixed, 4);
        assert_eq!(mixed, ["new", "outside", "a", "c"]);
    }

    #[cfg(windows)]
    #[test]
    fn night_review_settings_save_relocated_user_owned_parent() {
        // A profile fixture, not the actual app data, gives the same inherited
        // ACLs as a user's relocated configuration folder.
        let home = std::env::home_dir().unwrap();
        let temp = tempfile::tempdir_in(&home).unwrap();
        let real = temp.path().join("physical");
        std::fs::create_dir(&real).unwrap();
        let junction = temp.path().join("alias");
        let made = std::process::Command::new("cmd").args(["/C", "mklink", "/J"])
            .arg(&junction).arg(&real).output().unwrap();
        assert!(made.status.success(), "junction fixture: {made:?}");
        let base = Settings::default();
        let path = real.join("settings.json");
        base.save_to(&path).unwrap();
        let mut first = base.clone();
        first.font_size = 20.0;
        first.save_delta(&base, &path).unwrap();
        let mut alias = base.clone();
        alias.theme = "Light Modern".into();
        let outcome = alias.save_delta(&base, &junction.join("settings.json"));
        // Explicitly remove only our junction, before asserting on the result.
        std::fs::remove_dir(&junction).unwrap();
        assert!(outcome.is_ok(), "relocated settings save: {outcome:?}");
        let saved = Settings::read(&path).unwrap();
        assert_eq!(saved.theme, "Light Modern");
        assert_eq!(saved.font_size, 20.0);
    }

    #[cfg(unix)]
    #[test]
    fn settings_alias_is_private_and_leaf_links_remain_rejected() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let physical = root.join("physical");
        let foreign = root.join("shared");
        for folder in [&physical, &foreign] { std::fs::create_dir(folder).unwrap(); }
        std::fs::set_permissions(&physical, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::set_permissions(&foreign, std::fs::Permissions::from_mode(0o775)).unwrap();
        let alias = root.join("alias");
        symlink(&physical, &alias).unwrap();
        let unsafe_alias = foreign.join("alias");
        symlink(&physical, &unsafe_alias).unwrap();
        let base = Settings::default();
        let path = physical.join("settings.json");
        base.save_to(&path).unwrap();
        let mut first = base.clone();
        first.font_size = 22.0;
        first.save_delta(&base, &alias.join("settings.json")).unwrap();
        assert_eq!(Settings::read(&path).unwrap().font_size, 22.0);
        let mut second = base.clone();
        second.font_size = 18.0;
        assert!(second.save_delta(&base, &unsafe_alias.join("settings.json")).is_err());
        // Group-writable existing state remains fail-closed, with no automatic
        // permissions change or lockless save. A private leaf beneath that
        // same unsafe ancestor must not be admitted through an alias either.
        let shared_state = foreign.join("settings.json");
        base.save_to(&shared_state).unwrap();
        assert!(second.save_delta(&base, &shared_state).is_err());
        assert_eq!(Settings::read(&shared_state).unwrap().font_size, base.font_size);
        assert_eq!(std::fs::metadata(&foreign).unwrap().permissions().mode() & 0o777, 0o775);
        let private_below_shared = foreign.join("private");
        std::fs::create_dir(&private_below_shared).unwrap();
        std::fs::set_permissions(&private_below_shared, std::fs::Permissions::from_mode(0o700)).unwrap();
        let unsafe_target = root.join("unsafe-target");
        symlink(&private_below_shared, &unsafe_target).unwrap();
        assert!(second.save_delta(&base, &unsafe_target.join("settings.json")).is_err());
        assert!(!private_below_shared.join("settings.json").exists());
        let other = root.join("other.json");
        base.save_to(&other).unwrap();
        std::fs::remove_file(&path).unwrap();
        symlink(&other, &path).unwrap();
        assert!(second.save_delta(&base, &alias.join("settings.json")).is_err());
        assert_eq!(Settings::read(&other).unwrap().font_size, base.font_size);
    }

    #[test]
    fn installer_language_is_only_the_initial_default() {
        let dir = crate::paths::TempDir::new("installer-initial-language");
        let path = dir.0.join("settings.json");
        let (initial, _) = Settings::load_from_with_language(&path, FALLBACK_THEME, Some("ja"));
        assert_eq!(initial.language, "ja");
        assert!(!path.exists());
        for existing in ["en", "auto", "fr"] {
            let mut settings = Settings::default();
            existing.clone_into(&mut settings.language);
            settings.save_to(&path).unwrap();
            let (loaded, _) = Settings::load_from_with_language(&path, FALLBACK_THEME, Some("ja"));
            assert_eq!(loaded.language, existing);
        }
    }

    #[test]
    fn shortcut_settings_round_trip_only_overrides() {
        let mut s = Settings::default();
        let initial = serde_json::to_string(&s).unwrap();
        assert!(!initial.contains("shortcut_overrides"));
        crate::shortcuts::assign(&mut s.shortcut_overrides,"file.new","Ctrl+Alt+K",&[]).unwrap();
        let raw = serde_json::to_string(&s).unwrap();
        let back = Settings::parse(&raw).unwrap();
        assert_eq!(back.shortcut_overrides,s.shortcut_overrides);
        assert_eq!(crate::shortcuts::label(&back.shortcut_overrides,"file.save"),"Ctrl+S");
    }



    #[cfg(unix)]
    #[test]
    fn recent_paths_preserve_non_utf8_and_do_not_alias_display_names() {
        use std::os::unix::ffi::OsStringExt;
        let p = PathBuf::from(std::ffi::OsString::from_vec(vec![b'f', 0xff]));
        let other = PathBuf::from(p.to_string_lossy().as_ref());
        assert_ne!(encode_path(&p), encode_path(&other));
        let mut s = Settings::default();
        s.remember_folder(&p);
        let raw = serde_json::to_string(&s).unwrap();
        let back = Settings::parse(&raw).unwrap();
        assert_eq!(back.last_folder.as_deref(), Some(p.as_path()));
        assert_eq!(back.recent_folders, vec![p]);
    }

    #[test]
    fn settings_save_creates_and_replaces_complete_json() {
        let dir = crate::paths::TempDir::new("settings-atomic");
        let path = dir.0.join("settings.json");
        let mut settings = Settings::default();
        settings.save_to(&path).unwrap();
        settings.font_size = 22.0;
        settings.save_to(&path).unwrap();
        let (actual, backup) = Settings::load_from(&path, FALLBACK_THEME);
        assert_eq!(actual.font_size, 22.0);
        assert!(matches!(backup, SettingsLoadStatus::Loaded));
        assert_eq!(std::fs::read_dir(&dir.0).unwrap().count(), 1);
    }

    #[test]
    fn settings_load_distinguishes_missing_valid_malformed_and_unavailable() {
        let dir = crate::paths::TempDir::new("settings-load-status");
        let path = dir.0.join("settings.json");
        let (_, status) = Settings::load_from(&path, FALLBACK_THEME);
        assert!(matches!(status, SettingsLoadStatus::Missing));
        assert!(!path.exists());

        std::fs::write(&path, r#"{"disabled_plugins":["sample"]}"#).unwrap();
        let (settings, status) = Settings::load_from(&path, FALLBACK_THEME);
        assert!(matches!(status, SettingsLoadStatus::Loaded));
        assert!(settings.disabled_plugins.contains("sample"));

        std::fs::write(&path, "{not json").unwrap();
        let (_, status) = Settings::load_from(&path, FALLBACK_THEME);
        assert!(status.is_broken());
        assert!(matches!(status, SettingsLoadStatus::Malformed(_)));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{not json");

        // A directory at the intended settings filename is unavailable, not
        // evidence of a brand-new profile. No mutation is attempted.
        let unavailable = dir.0.join("settings-directory.json");
        std::fs::create_dir(&unavailable).unwrap();
        let (_, status) = Settings::load_from(&unavailable, FALLBACK_THEME);
        assert!(matches!(status, SettingsLoadStatus::Unavailable(_)));
        assert!(unavailable.is_dir());
    }

    #[test]
    fn first_launch_and_missing_theme_use_native_default_but_saved_choices_win() {
        let dir = crate::paths::TempDir::new("native-initial-theme");
        let path = dir.0.join("settings.json");
        for baseline in ["Light Modern", "Dark Modern"] {
            let missing = dir.0.join("no-settings.json");
            let (settings, backup) = Settings::load_from(&missing, baseline);
            assert_eq!(settings.theme, baseline);
            assert_eq!(settings.default_theme, baseline);
            assert!(matches!(backup, SettingsLoadStatus::Missing));
            assert!(!missing.exists(), "initialization must not create settings.json");

            for (json, expected) in [
                (r#"{"font_size":18}"#, baseline),
                (r#"{"theme":"Dark Modern"}"#, "Dark Modern"),
                (r#"{"theme":"Light Modern"}"#, "Light Modern"),
                (r#"{"theme":"Plugin Night"}"#, "Plugin Night"),
            ] {
                std::fs::write(&path, json).unwrap();
                let (settings, backup) = Settings::load_from(&path, baseline);
                assert!(matches!(backup, SettingsLoadStatus::Loaded));
                assert_eq!(settings.theme, expected);
                assert_eq!(settings.default_theme, baseline);
                assert!(!serde_json::to_string(&settings).unwrap().contains("default_theme"));
            }
        }
    }

    #[test]
    fn folder_colors_default_off_and_persist() {
        assert!(!Settings::default().colored_folders);
        assert!(!Settings::parse("{}").unwrap().colored_folders);
        for enabled in [false, true] {
            let settings = Settings { colored_folders: enabled, ..Settings::default() };
            assert_eq!(Settings::parse(&serde_json::to_string(&settings).unwrap()).unwrap().colored_folders, enabled);
        }
    }

    #[test]
    fn old_settings_files_still_load() {
        let old = r#"{"font_size":16.0,"word_wrap":true,"minimap":false,"theme":"Light+","disabled_plugins":["a"],"last_folder":"C:\\w"}"#;
        let s = Settings::parse(old).unwrap();
        assert_eq!((s.font_size, s.word_wrap, s.theme.as_str()), (16.0, true, "Light+"));
        assert_eq!((s.tab_size, s.insert_spaces, s.indent_guides, s.lsp_enabled), (4, true, true, true));
        assert!(s.recent_folders.is_empty());
        assert!(s.auto_update);
        let off = Settings::parse(r#"{"auto_update":false}"#).unwrap();
        assert!(!Settings::parse(&serde_json::to_string(&off).unwrap()).unwrap().auto_update);
        assert_eq!(Settings::parse(r#"{"tab_size":0,"font_size":1000}"#).unwrap().tab_size, 1);
    }

    #[test]
    fn a_bom_is_accepted_and_a_broken_file_is_backed_up() {
        let dir = std::env::temp_dir().join(format!("rustcode-settings-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");
        std::fs::write(&path, "\u{feff}{\"font_size\":20}").unwrap();
        let (s, backup) = Settings::load_from(&path, FALLBACK_THEME);
        assert_eq!(s.font_size, 20.0);
        assert!(matches!(backup, SettingsLoadStatus::Loaded));
        std::fs::write(&path, "{\"font_size\":20,}").unwrap();
        let (s, backup) = Settings::load_from(&path, "Light Modern");
        assert_eq!(s.font_size, 14.0);
        assert_eq!(s.theme, "Light Modern", "broken settings still use the native theme");
        assert_eq!(std::fs::read_to_string(backup.backup().unwrap()).unwrap(), "{\"font_size\":20,}");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn broken_settings_keep_all_previous_backups_and_reuse_identical_ones() {
        let dir = std::env::temp_dir().join(format!("rustcode-settings-many-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");
        for n in 0..100 {
            let name = if n == 0 { "settings.json.bak".to_owned() } else { format!("settings.json.bak{n}") };
            std::fs::write(dir.join(name), format!("earlier {n}")).unwrap();
        }
        std::fs::write(&path, "{broken").unwrap();
        let expected = dir.join("settings.json.bak100");
        for _ in 0..2 {
            assert_eq!(Settings::load_from(&path, FALLBACK_THEME).1.backup(), Some(&expected));
        }
        assert_eq!(std::fs::read_to_string(&expected).unwrap(), "{broken");
        assert_eq!(std::fs::read_to_string(dir.join("settings.json.bak")).unwrap(), "earlier 0");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 102);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn recent_folders_are_unique_and_newest_first() {
        let mut s = Settings::default();
        for i in 0..15 {
            s.remember_folder(Path::new(&format!("C:\\{i}")));
        }
        s.remember_folder(Path::new("C:\\10"));
        assert_eq!(s.recent_folders.len(), MAX_RECENT_FOLDERS);
        assert_eq!(s.recent_folders[..2], [PathBuf::from("C:\\10"), PathBuf::from("C:\\14")]);
    }
}


#[cfg(test)]
mod external_lsp_settings_tests {
    use super::*;

    #[test]
    fn old_profiles_use_bundled_and_independent_provider_edits_merge() {
        let base = Settings::parse(r#"{"lsp_enabled":true}"#).unwrap();
        assert!(base.external_lsp_servers.is_empty());
        assert!(!serde_json::to_value(&base).unwrap().as_object().unwrap().contains_key("external_lsp_servers"));
        let mut first = base.clone();
        let mut second = base.clone();
        first.external_lsp_servers.insert("rust".into(),crate::lsp::external::ExternalServer::default());
        second.external_lsp_servers.insert("python".into(),crate::lsp::external::ExternalServer::default());
        let merged = second.merge_delta(&base,&first).unwrap();
        assert_eq!(merged.external_lsp_servers.len(),2);
        let mut remove = merged.clone();
        remove.external_lsp_servers.remove("rust");
        let result = remove.merge_delta(&merged,&merged).unwrap();
        assert!(result.external_lsp_servers.contains_key("python"));
        assert!(!result.external_lsp_servers.contains_key("rust"));
    }
}
