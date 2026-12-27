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
            auto_update: true,
            recent_folders: Vec::new(),
            recent_commands: Vec::new(),
            shortcut_overrides: Default::default(),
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
        Self::parse_with_default(&std::fs::read_to_string(path).ok()?, default_theme)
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
    pub fn load(window_theme: Option<winit::window::Theme>) -> (Self, Option<PathBuf>) {
        let path = Self::path();
        #[cfg(windows)]
        if path.symlink_metadata().is_err_and(|err| err.kind() == io::ErrorKind::NotFound)
            && let Some(language) = crate::update::installer_language()
        {
            return Self::load_from_with_language(&path, system_theme::initial(window_theme), Some(&language));
        }
        Self::load_from(&path, system_theme::initial(window_theme))
    }

    fn load_from(path: &Path, default_theme: &'static str) -> (Self, Option<PathBuf>) {
        Self::load_from_with_language(path, default_theme, None)
    }

    fn load_from_with_language(path: &Path, default_theme: &'static str, initial_language: Option<&str>) -> (Self, Option<PathBuf>) {
        let defaults = || Settings { theme: default_theme.into(), default_theme, ..Self::default() };
        let bytes = match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) => {
                let mut settings = defaults();
                if error.kind() == io::ErrorKind::NotFound
                    && let Some(language) = initial_language
                    && crate::i18n::valid_language_id(language)
                {
                    language.clone_into(&mut settings.language);
                }
                return (settings, None);
            }
        };
        if let Some(settings) = std::str::from_utf8(&bytes).ok().and_then(|s| Self::parse_with_default(s, default_theme)) {
            return (settings, None);
        }
        // 次の保存で上書きされるので、手で直せるように控えを残す。
        (defaults(), backup_broken(path, &bytes))
    }

    /// Persist only changes made in this editor since its last successful
    /// save/load. Another editor's untouched settings must not be overwritten.
    pub(crate) fn save_delta(&self, baseline: &Self, path: &Path) -> io::Result<()> {
        let lock = crate::plugin::private_write_lock(&path.with_extension("json.write-lock"))?;
        let live = match std::fs::read_to_string(path) {
            Ok(text) => Self::parse_with_default(&text, self.default_theme)
                .ok_or(io::ErrorKind::InvalidData)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                lock.verify(path)?;
                return self.save_to(path);
            }
            Err(e) => return Err(e),
        };
        let merged = self.merge_delta(baseline, &live)?;
        lock.verify(path)?;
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
            if matches!(key.as_str(), "disabled_plugins" | "shortcut_overrides") || before.get(key) == after.get(key) { continue; }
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
        merged.sanitize();
        Ok(merged)
    }

    fn save_to(&self, path: &Path) -> io::Result<()> {
        crate::document::write_encoded_file(path, &serde_json::to_vec_pretty(self)?, crate::document::Encoding::Utf8)
    }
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
        assert!(backup.is_none());
        assert_eq!(std::fs::read_dir(&dir.0).unwrap().count(), 1);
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
            assert!(backup.is_none());
            assert!(!missing.exists(), "initialization must not create settings.json");

            for (json, expected) in [
                (r#"{"font_size":18}"#, baseline),
                (r#"{"theme":"Dark Modern"}"#, "Dark Modern"),
                (r#"{"theme":"Light Modern"}"#, "Light Modern"),
                (r#"{"theme":"Plugin Night"}"#, "Plugin Night"),
            ] {
                std::fs::write(&path, json).unwrap();
                let (settings, backup) = Settings::load_from(&path, baseline);
                assert!(backup.is_none());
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
        assert_eq!((s.font_size, backup), (20.0, None));
        std::fs::write(&path, "{\"font_size\":20,}").unwrap();
        let (s, backup) = Settings::load_from(&path, "Light Modern");
        assert_eq!(s.font_size, 14.0);
        assert_eq!(s.theme, "Light Modern", "broken settings still use the native theme");
        assert_eq!(std::fs::read_to_string(backup.unwrap()).unwrap(), "{\"font_size\":20,}");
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
            assert_eq!(Settings::load_from(&path, FALLBACK_THEME).1.as_ref(), Some(&expected));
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
