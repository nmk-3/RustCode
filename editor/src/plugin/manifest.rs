//! plugin.toml の読み込みと検証。
use std::path::{Component, Path, PathBuf};

use std::collections::BTreeSet;

use eframe::egui::{Color32, Key};
use serde::{Deserialize, Serialize};

use super::contrib::{
    KeybindingSpec, LanguageSpec, MenuSpec, SettingKind, SettingSpec, SnippetSpec, TranslationSpec, ViewSpec,
};
use super::permission::Permission;
use crate::commands::BUILTIN_COMMANDS;
use crate::theme::Theme;

pub(super) const MANIFEST_FILE: &str = "plugin.toml";
const MAX_MANIFEST_BYTES: u64 = 256 * 1024;
pub(super) const MAX_SCRIPT_BYTES: u64 = 512 * 1024;
const MAX_COMMANDS: usize = 64;
const MAX_THEMES: usize = 32;
const MAX_VIEWS: usize = 8;
const MAX_MENUS: usize = 64;
const MAX_SNIPPETS: usize = 500;
const MAX_LANGUAGES: usize = 32;
const MAX_KEYBINDINGS: usize = 64;
const MAX_TRANSLATIONS: usize = 8;
const MAX_SETTINGS: usize = 64;
const MAX_COMMAND_ARGS: usize = 32;

/// 指定できる配色の名前(syntect の組み込みと two-face の同梱テーマ)。
const SYNTAX_THEMES: &[&str] = &[
    "base16-ocean.dark",
    "base16-eighties.dark",
    "base16-mocha.dark",
    "base16-ocean.light",
    "InspiredGitHub",
    "Solarized (dark)",
    "Solarized (light)",
    "OneHalfDark",
    "OneHalfLight",
    "TwoDark",
    "Dracula",
    "Nord",
    "GitHub",
    "Monokai Extended",
    "gruvbox-dark",
    "gruvbox-light",
    "Catppuccin Latte",
    "Catppuccin Frappe",
    "Catppuccin Macchiato",
    "Catppuccin Mocha",
    "Coldark-Cold",
    "Coldark-Dark",
    "zenburn",
];

/// プラグインのコードの実行方式。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RuntimeKind {
    /// サンドボックス内の Rhai スクリプト。
    #[default]
    Rhai,
    /// 別のプロセス(どの言語でも)。標準入出力の JSON-RPC で話す。
    Process,
}

#[derive(Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub(super) struct Manifest {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub author: String,
    pub main: Option<String>,
    #[serde(default)]
    pub runtime: RuntimeKind,
    /// `runtime = "process"` で起動するプログラムと引数。
    #[serde(default)]
    pub command: Vec<String>,
    #[serde(default)]
    pub permissions: BTreeSet<Permission>,
    #[serde(default)]
    pub settings: Vec<SettingSpec>,
    #[serde(default)]
    pub commands: Vec<CommandSpec>,
    #[serde(default)]
    pub themes: Vec<ThemeSpec>,
    #[serde(default)]
    pub contributes: Contributes,
}

/// `[contributes]`。`commands` と `themes` は読み込み後に上の一覧へ移す。
#[derive(Deserialize, Debug, Default)]
#[serde(deny_unknown_fields)]
pub(super) struct Contributes {
    #[serde(default)]
    pub commands: Vec<CommandSpec>,
    #[serde(default)]
    pub themes: Vec<ThemeSpec>,
    #[serde(default)]
    pub views: Vec<ViewSpec>,
    #[serde(default)]
    pub menus: Vec<MenuSpec>,
    #[serde(default)]
    pub snippets: Vec<SnippetSpec>,
    #[serde(default)]
    pub languages: Vec<LanguageSpec>,
    #[serde(default)]
    pub keybindings: Vec<KeybindingSpec>,
    #[serde(default)]
    pub translations: Vec<TranslationSpec>,
}

#[derive(Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub(super) struct CommandSpec {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub keybinding: String,
    /// Rhai の関数名。省略時は `id`('-' は '_')。
    #[serde(default)]
    pub function: String,
    /// true ならコマンドパレットに出さない(パネルのボタン専用)。
    #[serde(default)]
    pub hidden: bool,
}

macro_rules! theme_spec {
    ($($field:ident),* $(,)?) => {
        #[derive(Deserialize, Debug)]
        #[serde(deny_unknown_fields)]
        pub(super) struct ThemeSpec {
            pub name: String,
            pub dark: Option<bool>,
            /// 指定しない色を引き継ぐ組み込みテーマ。
            pub base: Option<String>,
            pub syntax: Option<String>,
            $(pub $field: Option<String>,)*
        }

        impl ThemeSpec {
            /// 指定のない色は `base`(省略時は Dark+ / Light+)を引き継ぐ。
            pub fn build(&self) -> Result<Theme, String> {
                let name = self.name.trim();
                if name.is_empty() || name.chars().count() > 64 {
                    return Err(crate::tr!("The theme name must be 1 to 64 characters").into_owned());
                }
                let builtin = Theme::builtin();
                if builtin.iter().any(|t| t.name == name) {
                    return Err(crate::tr!("The theme name \"{name}\" is the same as a built-in theme", name = name));
                }
                let mut theme = match &self.base {
                    Some(base) => builtin.into_iter().find(|t| t.name == *base).ok_or_else(|| {
                        crate::tr!("The base of theme \"{name}\" is unknown: {base}", name = name, base = base)
                    })?,
                    None if self.dark.unwrap_or(true) => Theme::dark(),
                    None => Theme::light(),
                };
                theme.dark = self.dark.unwrap_or(theme.dark);
                theme.name = name.to_owned();
                if let Some(syntax) = &self.syntax {
                    if !SYNTAX_THEMES.contains(&syntax.as_str()) {
                        return Err(crate::tr!(
                            "The syntax of theme \"{name}\" is unknown: {syntax} (allowed values: {allowed})",
                            name = name,
                            syntax = syntax,
                            allowed = SYNTAX_THEMES.join(", ")
                        ));
                    }
                    theme.syntax = syntax.clone();
                }
                $(
                    if let Some(hex) = &self.$field {
                        theme.$field = parse_color(hex).ok_or_else(|| {
                            crate::tr!(
                                "The {field} of theme \"{name}\" must be written as \"#RRGGBB\": {hex}",
                                field = stringify!($field),
                                name = name,
                                hex = hex
                            )
                        })?;
                    }
                )*
                Ok(theme)
            }
        }
    };
}

theme_spec!(
    title_bar,
    title_text,
    activity_bar,
    activity_fg,
    activity_inactive,
    side_bar,
    side_bar_heading,
    editor_bg,
    tab_bar,
    tab_inactive,
    tab_inactive_fg,
    tab_active_border,
    panel_bg,
    status_bar,
    status_text,
    border,
    text,
    text_dim,
    accent,
    selection,
    hover,
    widget_bg,
    widget_border,
    focus_border,
    popup_bg,
    button_bg,
    button_fg,
    badge_bg,
    badge_fg,
    git_added,
    git_modified,
    git_deleted,
    git_untracked,
    git_conflict,
    error,
    warning,
    info,
    line_highlight,
    line_number,
    line_number_active,
    indent_guide,
    indent_guide_active,
    whitespace,
    bracket_match,
    find_match,
    find_match_current,
);

/// "#RRGGBB" または "#RRGGBBAA"。
fn parse_color(text: &str) -> Option<Color32> {
    let hex = text.strip_prefix('#')?;
    if !matches!(hex.len(), 6 | 8) || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let byte = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok();
    let alpha = if hex.len() == 8 { byte(6)? } else { 255 };
    Some(Color32::from_rgba_unmultiplied(byte(0)?, byte(2)?, byte(4)?, alpha))
}

/// プラグイン ID は [a-z0-9_-] の 1〜64 文字。フォルダー名にもなるので Windows の予約名は不可。
pub(super) fn validate_id(id: &str) -> Result<(), String> {
    let allowed = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-';
    if id.is_empty() || id.len() > 64 || !id.chars().all(allowed) {
        return Err(crate::tr!(
            "The plugin ID must be 1 to 64 characters of lowercase letters, digits, '-' and '_': \"{id}\"",
            id = id
        ));
    }
    let reserved = matches!(id, "con" | "prn" | "aux" | "nul")
        || (id.len() == 4
            && (id.starts_with("com") || id.starts_with("lpt"))
            && id.ends_with(|c: char| c.is_ascii_digit()));
    if reserved {
        return Err(crate::tr!("\"{id}\" is a reserved Windows name and cannot be used", id = id));
    }
    Ok(())
}

fn is_identifier(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 64
        && text.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// プラグインフォルダー内の相対パスだけを許可する。
fn check_relative(path: &str) -> Result<PathBuf, String> {
    let p = Path::new(path);
    let ok = !path.is_empty()
        && !path.contains(':')
        && p.components().all(|c| matches!(c, Component::Normal(_)));
    if ok {
        Ok(p.to_path_buf())
    } else {
        Err(crate::tr!("The path must be relative and inside the plugin folder: \"{path}\"", path = path))
    }
}

/// サイズ上限つきで UTF-8 のテキストを読む(BOM は除く)。
pub(super) fn read_text(path: &Path, max: u64) -> Result<String, String> {
    use std::io::Read;
    let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let file = std::fs::File::open(path).map_err(|e| crate::tr!("Cannot open {name}: {error}", name = name, error = e))?;
    let mut bytes = Vec::new();
    file.take(max + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| crate::tr!("Cannot read {name}: {error}", name = name, error = e))?;
    if bytes.len() as u64 > max {
        return Err(crate::tr!("{name} is too large (up to {max} KB)", name = name, max = max / 1024));
    }
    let text = String::from_utf8(bytes).map_err(|_| crate::tr!("{name} must be saved as UTF-8", name = name))?;
    Ok(match text.strip_prefix('\u{feff}') {
        Some(rest) => rest.to_owned(),
        None => text,
    })
}

/// 見えない文字や、表示の向きを変える文字(利用者を惑わせるのに使える)。
pub(crate) fn is_invisible(c: char) -> bool {
    c.is_control()
        || matches!(
            u32::from(c),
            0x00AD | 0x034F | 0x061C | 0x115F | 0x1160 | 0x180E | 0x200B | 0x200E | 0x200F | 0x202A..=0x202E
                | 0x2028 | 0x2029 | 0x2060..=0x206F | 0x3164 | 0xFEFF | 0xFFA0 | 0xFFF9..=0xFFFB | 0xE0000..=0xE007F
        )
}

/// プラグインが決めた文字列を、画面に出す 1 行にする。
///
/// 改行や制御文字、見えない文字、向きを変える文字は空白にして、続く空白は 1 つにまとめる。
/// 長いものは `max_chars` 文字で切り詰める。確認の画面や一覧で、別の文章に見せかけられないようにする。
pub(crate) fn display_text(text: &str, max_chars: usize) -> String {
    let mut out = String::new();
    let mut count = 0;
    let mut pending_space = false;
    for c in text.chars() {
        if c.is_whitespace() || is_invisible(c) {
            pending_space = !out.is_empty();
            continue;
        }
        if count >= max_chars {
            out.push('…');
            return out;
        }
        if pending_space {
            out.push(' ');
            pending_space = false;
            count += 1;
        }
        out.push(c);
        count += 1;
    }
    out
}

/// 改行は残して、見えない文字、制御文字、向きを変える文字を取り除く(複数行の表示用)。
pub(crate) fn strip_invisible(text: &str) -> String {
    text.chars()
        .map(|c| if c == '\t' { ' ' } else { c })
        .filter(|&c| c == '\n' || !is_invisible(c))
        .collect()
}

/// 見えない文字を `\u{...}` の形で見えるようにする(起動するコマンドの表示用)。
pub(crate) fn visible_text(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '\n' => "\\n".to_owned(),
            '\r' => "\\r".to_owned(),
            '\t' => "\\t".to_owned(),
            c if is_invisible(c) || matches!(c, '\u{200C}' | '\u{200D}') => format!("\\u{{{:04X}}}", u32::from(c)),
            c => c.to_string(),
        })
        .collect()
}

impl Manifest {
    /// 画面に出す文字列から、見えない文字や改行を取り除き、長さを抑える。
    fn sanitize_texts(&mut self) {
        self.name = display_text(&self.name, 80);
        self.version = display_text(&self.version, 32);
        self.author = display_text(&self.author, 80);
        self.description = display_text(&self.description, 400);
        for command in &mut self.commands {
            command.title = display_text(&command.title, 120);
            command.keybinding = display_text(&command.keybinding, 64);
        }
        for view in &mut self.contributes.views {
            view.title = display_text(&view.title, 80);
        }
        for translation in &mut self.contributes.translations {
            translation.name = display_text(&translation.name, 40);
        }
        for menu in &mut self.contributes.menus {
            menu.title = display_text(&menu.title, 120);
        }
        for setting in &mut self.settings {
            setting.title = display_text(&setting.title, 120);
            setting.description = crate::plugin::log::clip(&strip_invisible(&setting.description), 2_000, 30);
        }
        for language in &mut self.contributes.languages {
            language.name = display_text(&language.name, 80);
        }
        for snippet in &mut self.contributes.snippets {
            snippet.prefix = display_text(&snippet.prefix, 100);
            snippet.description = display_text(&snippet.description, 200);
        }
        for theme in &mut self.themes {
            // 長すぎる名前は、切り詰めずに `build` が断る。
            theme.name = display_text(&theme.name, 1_000);
        }
    }

    pub fn parse(source: &str) -> Result<Self, String> {
        let mut manifest: Self =
            toml::from_str(source).map_err(|e| crate::tr!("{file} has an invalid format: {error}", file = MANIFEST_FILE, error = e))?;
        manifest.commands.append(&mut manifest.contributes.commands);
        manifest.themes.append(&mut manifest.contributes.themes);
        for command in &mut manifest.commands {
            if command.function.is_empty() {
                command.function = command.id.replace('-', "_");
            }
        }
        manifest.sanitize_texts();
        manifest.validate()?;
        Ok(manifest)
    }

    pub fn load(dir: &Path) -> Result<Self, String> {
        let path = dir.join(MANIFEST_FILE);
        if !path.is_file() {
            return Err(crate::tr!("{file} is missing", file = MANIFEST_FILE));
        }
        Self::parse(&read_text(&path, MAX_MANIFEST_BYTES)?)
    }

    fn validate(&self) -> Result<(), String> {
        validate_id(&self.id)?;
        if self.name.trim().is_empty() {
            return Err(crate::tr!("name is empty").into_owned());
        }
        if let Some(main) = &self.main {
            check_relative(main)?;
        }
        self.validate_runtime()?;
        self.validate_contributions()?;
        if self.commands.len() > MAX_COMMANDS || self.themes.len() > MAX_THEMES {
            return Err(crate::tr!("There are too many commands or themes").into_owned());
        }
        for (i, command) in self.commands.iter().enumerate() {
            if !is_identifier(&command.id) {
                return Err(crate::tr!(
                    "The command ID must use only letters, digits, '-' and '_': \"{id}\"",
                    id = command.id
                ));
            }
            if self.commands[..i].iter().any(|c| c.id == command.id) {
                return Err(crate::tr!("Duplicate command ID: \"{id}\"", id = command.id));
            }
            if command.title.trim().is_empty() || command.function.trim().is_empty() {
                return Err(crate::tr!("title and function are required for the command \"{id}\"", id = command.id));
            }
        }
        Ok(())
    }

    fn validate_runtime(&self) -> Result<(), String> {
        match self.runtime {
            RuntimeKind::Rhai if !self.command.is_empty() => {
                Err(crate::tr!("command can only be set when runtime = \"process\"").into_owned())
            }
            RuntimeKind::Rhai => Ok(()),
            RuntimeKind::Process => {
                let valid = |a: &String| !a.is_empty() && a.len() <= 1024 && !a.contains('\0');
                if self.command.is_empty()
                    || self.command.len() > MAX_COMMAND_ARGS
                    || !self.command.iter().all(valid)
                {
                    return Err(crate::tr!("runtime = \"process\" needs the program to start in command = [...]").into_owned());
                }
                if !self.permissions.contains(&Permission::Process) {
                    return Err(crate::tr!("runtime = \"process\" needs permissions = [\"process\"]").into_owned());
                }
                Ok(())
            }
        }
    }

    fn validate_contributions(&self) -> Result<(), String> {
        let c = &self.contributes;
        if c.views.len() > MAX_VIEWS
            || c.menus.len() > MAX_MENUS
            || c.snippets.len() > MAX_SNIPPETS
            || c.languages.len() > MAX_LANGUAGES
            || c.keybindings.len() > MAX_KEYBINDINGS
            || c.translations.len() > MAX_TRANSLATIONS
            || self.settings.len() > MAX_SETTINGS
        {
            return Err(crate::tr!("There are too many items in contributes or settings").into_owned());
        }
        let own = |id: &str| self.commands.iter().any(|command| command.id == id);
        for (i, view) in c.views.iter().enumerate() {
            if !is_identifier(&view.id) || view.title.trim().is_empty() {
                return Err(crate::tr!("The id and title of the view are invalid: \"{id}\"", id = view.id));
            }
            if c.views[..i].iter().any(|v| v.id == view.id) {
                return Err(crate::tr!("Duplicate view id: \"{id}\"", id = view.id));
            }
        }
        for menu in &c.menus {
            if !own(&menu.command) {
                return Err(crate::tr!("The menu command \"{command}\" is not in [[commands]]", command = menu.command));
            }
        }
        for binding in &c.keybindings {
            if !own(&binding.command) {
                return Err(crate::tr!("The key binding command \"{command}\" is not in [[commands]]", command = binding.command));
            }
        }
        for snippet in &c.snippets {
            if snippet.language.is_empty() || snippet.prefix.trim().is_empty() || snippet.body.is_empty() {
                return Err(crate::tr!("snippets need language, prefix and body").into_owned());
            }
        }
        for language in &c.languages {
            if !is_identifier(&language.id) || language.name.trim().is_empty() {
                return Err(crate::tr!("The id and name of the language are invalid: \"{id}\"", id = language.id));
            }
            if !matches!(language.block_comment.len(), 0 | 2) {
                return Err(crate::tr!("block_comment must be two items: [open, close]").into_owned());
            }
            if !language.color.trim().is_empty() && crate::ui::filetype::parse_color(&language.color).is_none() {
                return Err(crate::tr!("The color of the language \"{id}\" must be written as #rrggbb", id = language.id));
            }
            if language.icon.chars().count() > 24 {
                return Err(crate::tr!("The icon of the language \"{id}\" is too long", id = language.id));
            }
        }
        self.validate_translations()?;
        for (i, setting) in self.settings.iter().enumerate() {
            if !is_identifier(&setting.key) || setting.title.trim().is_empty() {
                return Err(crate::tr!("The key and title of the setting are invalid: \"{key}\"", key = setting.key));
            }
            if self.settings[..i].iter().any(|s| s.key == setting.key) {
                return Err(crate::tr!("Duplicate setting key: \"{key}\"", key = setting.key));
            }
            if setting.kind == SettingKind::Select && setting.options.is_empty() {
                return Err(crate::tr!("The setting \"{key}\" needs options", key = setting.key));
            }
            super::settings::accepts(setting, &setting.default_value())?;
        }
        Ok(())
    }

    /// 言語パック(`[[contributes.translations]]`)の宣言を確かめる。ファイルの中身は読み込むときに確かめる。
    fn validate_translations(&self) -> Result<(), String> {
        let list = &self.contributes.translations;
        for (i, t) in list.iter().enumerate() {
            if !crate::i18n::valid_language_id(&t.language) {
                return Err(format!(
                    "translations: language must be 1-{} letters, digits, '-' or '_': \"{}\"",
                    crate::i18n::MAX_LANGUAGE_ID,
                    t.language
                ));
            }
            if t.language.eq_ignore_ascii_case(crate::i18n::DEFAULT_LANGUAGE) {
                return Err("translations: \"en\" is built in and cannot be contributed".into());
            }
            if t.name.trim().is_empty() {
                return Err(format!("translations: name is required (language \"{}\")", t.language));
            }
            if list[..i].iter().any(|o| o.language.eq_ignore_ascii_case(&t.language)) {
                return Err(format!("translations: language \"{}\" is listed twice", t.language));
            }
            check_relative(&t.file)?;
            if !t.file.to_ascii_lowercase().ends_with(".json") {
                return Err(format!("translations: file must be a .json file: \"{}\"", t.file));
            }
        }
        Ok(())
    }

    #[cfg(test)]
    /// 翻訳だけのプラグイン(コードも、コマンドも、権限もない)。
    pub fn is_translations_only(&self) -> bool {
        let c = &self.contributes;
        !c.translations.is_empty()
            && self.main.is_none()
            && self.commands.is_empty()
            && self.permissions.is_empty()
            && c.views.is_empty()
            && self.runtime == RuntimeKind::Rhai
    }

    /// 言語パックの実際の場所。フォルダーの外を指すもの(シンボリックリンク)は断る。
    pub fn translation_files<'a>(&'a self, dir: &Path) -> Vec<(&'a TranslationSpec, Result<PathBuf, String>)> {
        self.contributes
            .translations
            .iter()
            .map(|spec| {
                let path = check_relative(&spec.file).map(|p| dir.join(p));
                let checked = path.and_then(|path| {
                    let real_dir = dir.canonicalize().map_err(|e| e.to_string())?;
                    let real = path.canonicalize().map_err(|e| format!("{}: {e}", spec.file))?;
                    if real.starts_with(&real_dir) {
                        Ok(path)
                    } else {
                        Err(format!("{} points outside the plugin folder", spec.file))
                    }
                });
                (spec, checked)
            })
            .collect()
    }

    /// main スクリプトの実際の場所。テーマだけのプラグインは省略でき、そのとき None。
    /// 外部プロセス型は常に None。
    pub fn script_path(&self, dir: &Path) -> Result<Option<PathBuf>, String> {
        if self.runtime == RuntimeKind::Process {
            return Ok(None);
        }
        let relative = check_relative(self.main.as_deref().unwrap_or("main.rhai"))?;
        let path = dir.join(&relative);
        if !path.is_file() {
            let c = &self.contributes;
            let declarative = !self.themes.is_empty()
                || !c.snippets.is_empty()
                || !c.languages.is_empty()
                || !c.translations.is_empty();
            if self.main.is_none() && self.commands.is_empty() && declarative {
                return Ok(None);
            }
            return Err(crate::tr!("The script {path} does not exist", path = relative.display()));
        }
        // シンボリックリンク等でフォルダーの外を指していないか。
        let real_dir = dir.canonicalize().map_err(|e| e.to_string())?;
        let real = path.canonicalize().map_err(|e| e.to_string())?;
        if !real.starts_with(&real_dir) {
            return Err(crate::tr!("The script points outside the plugin folder").into_owned());
        }
        Ok(Some(path))
    }
}

/// 比較用のショートカット表現: (Ctrl, Shift, Alt, キー)。アプリが受け付けない形式は None。
pub(super) fn parse_keybinding(text: &str) -> Option<(bool, bool, bool, Key)> {
    let (mut ctrl, mut shift, mut alt, mut key) = (false, false, false, None);
    for part in text.split('+').map(str::trim).filter(|p| !p.is_empty()) {
        match part.to_ascii_lowercase().as_str() {
            "ctrl" => ctrl = true,
            "shift" => shift = true,
            "alt" => alt = true,
            _ => {
                key = Some(Key::from_name(part).or_else(|| Key::from_name(&part.to_ascii_uppercase()))?);
            }
        }
    }
    let key = key?;
    let name = key.name();
    let function_key = name.len() > 1 && name.starts_with('F') && name[1..].parse::<u8>().is_ok();
    (ctrl || alt || function_key).then_some((ctrl, shift, alt, key))
}

/// 組み込みコマンド、テキスト編集、ターミナル、ウィンドウ操作で使うキー。
/// プラグインのショートカットはエディターより先に処理されるので、ここに無いキーは奪われる。
pub(super) fn reserved_keybindings() -> Vec<(bool, bool, bool, Key)> {
    // Ctrl、Ctrl+Shift と組み合わせてカーソル移動・選択・単語削除に使う。
    let editing = [
        "Left", "Right", "Up", "Down", "Home", "End", "PageUp", "PageDown", "Backspace", "Delete", "Enter",
        "Tab",
    ];
    BUILTIN_COMMANDS
        .iter()
        .map(|c| c.2)
        .chain(["Ctrl+C", "Ctrl+X", "Ctrl+V", "Ctrl+A", "Ctrl+Z", "Ctrl+Y", "Ctrl+Shift+Z"])
        // ターミナルのコピーと貼り付け、ウィンドウを閉じる。
        .chain(["Ctrl+Shift+C", "Ctrl+Shift+V", "Alt+F4"])
        // エディターの中の検索と置換。
        .chain(["F3", "Shift+F3", "Alt+C", "Alt+W", "Alt+R", "Ctrl+Alt+Enter"])
        .map(str::to_owned)
        .chain(editing.iter().flat_map(|key| [format!("Ctrl+{key}"), format!("Ctrl+Shift+{key}")]))
        .filter_map(|text| parse_keybinding(&text))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_bad_ids_and_paths() {
        for id in ["", "A", "a b", "a.b", "日本語", "../x", "con", "com1"] {
            assert!(validate_id(id).is_err(), "{id}");
        }
        assert!(validate_id("my_plugin-2").is_ok());
        for path in ["../a.rhai", "/a.rhai", "C:\\a.rhai", "a/../../b", "\\\\host\\x", "a.rhai:s", ""] {
            assert!(check_relative(path).is_err(), "{path}");
        }
        assert!(check_relative("src/main.rhai").is_ok());
        assert!(Manifest::parse("id='x'\nname='x'\nmain='../main.rhai'").is_err());
        assert!(Manifest::parse("id='x'\nname='x'\nunknown=1").is_err());
    }

    #[test]
    fn theme_overrides_inherit_from_base() {
        let source = "id='t'\nname='t'\n[[themes]]\nname='青'\ndark=false\neditor_bg='#102030'";
        let theme = Manifest::parse(source).unwrap().themes[0].build().unwrap();
        assert_eq!(theme.editor_bg, Color32::from_rgb(0x10, 0x20, 0x30));
        assert_eq!(theme.side_bar, Theme::light().side_bar);
        assert!(!theme.dark);
        // 多バイト文字や不正な長さで落ちない。
        for bad in ["102030", "#12345", "#あい", "#zzzzzz"] {
            assert_eq!(parse_color(bad), None, "{bad}");
        }
    }

    #[test]
    fn builtin_themes_use_selectable_syntax_colors() {
        for theme in Theme::builtin() {
            assert!(SYNTAX_THEMES.contains(&theme.syntax.as_str()), "{}: {}", theme.name, theme.syntax);
        }
    }

    #[test]
    fn keybindings_follow_app_rules() {
        assert_eq!(parse_keybinding("ctrl+alt+d"), parse_keybinding("Alt+Ctrl+D"));
        assert!(parse_keybinding("D").is_none());
        assert!(parse_keybinding("Ctrl+なし").is_none());
        assert!(reserved_keybindings().contains(&parse_keybinding("Ctrl+S").unwrap()));
    }
}
