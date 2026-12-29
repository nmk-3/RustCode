use std::path::PathBuf;
use std::sync::LazyLock;

use eframe::egui::{Key, KeyboardShortcut, Modifiers};

use crate::git::GitAction;
use crate::i18n::mark;

/// 各パネルが「アプリにやってほしいこと」を返すための型。
#[derive(Clone, Debug)]
pub enum AppAction {
    OpenFile(PathBuf),
    /// line / col は 1 始まり。col は文字数。
    OpenFileAt { path: PathBuf, line: usize, col: usize },
    ApplyWorkspaceReplace(Box<crate::search::replace::Plan>),
    /// A path published by a plugin is not an ordinary user/LSP open request.
    OpenPluginDiagnosticAt { path: PathBuf, line: usize, col: usize },
    FileRenamed { from: PathBuf, to: PathBuf },
    FileDeleted(PathBuf),
    /// コマンドパレットと同じ ID。プラグインは "plugin.<plugin>.<command>"。
    RunCommand(String),
    Notify(String),
    SetPluginEnabled { id: String, enabled: bool },
    /// プラグインのメニューなど。引数つきでコマンドを実行する。
    PluginCommand { id: String, arg: serde_json::Value },
    /// プラグインの画面の部品を操作した。
    PluginUi(Box<crate::plugin::contrib::UiEvent>),
    /// プラグインのダイアログの回答(取り消しは null)。
    PluginDialog(serde_json::Value),
    /// 設定画面でプラグインの設定を変えた。
    PluginSetting { plugin: String, key: String, value: serde_json::Value },
    /// 設定タブの、そのプラグインの設定を開く。値はプラグイン ID。
    OpenPluginSettings(String),
    OpenPluginsFolder,
    EditShortcut(&'static str),
    ResetShortcut(&'static str),
    ResetAllShortcuts,
    ReviewPermissions(String),
    RevokePermissions(String),
    /// 差分のタブを開く。`path` は絶対パス。
    OpenDiff { path: PathBuf, staged: bool },
    /// 履歴のコミットでのファイルの変更を開く。
    OpenCommitDiff { path: PathBuf, orig: Option<String>, id: String },
    /// git の操作などでディスクの内容が変わった。未編集のドキュメントを読み直す。
    FilesChangedOnDisk,
    /// git 固有の操作(app/git_glue.rs が処理する)。
    Git(GitAction),
}

/// 組み込みコマンド: (ID, 表示名, ショートカット)。
/// ショートカットは "Ctrl+Shift+P" の形式。
pub const BUILTIN_COMMANDS: &[(&str, &str, &str)] = &[
    // ---- 全般 -----------------------------------------------------------
    ("workbench.commandPalette", mark("View: Command Palette"), "Ctrl+Shift+P"),
    ("workbench.quickOpen", mark("Go: Go to File…"), "Ctrl+P"),
    ("file.new", mark("File: New File"), "Ctrl+N"),
    ("file.open", mark("File: Open File…"), "Ctrl+O"),
    ("file.openFolder", mark("File: Open Folder…"), "Ctrl+Shift+O"),
    ("file.openRecent", mark("File: Open Recent Folder…"), "Ctrl+R"),
    ("file.closeFolder", mark("File: Close Folder"), ""),
    ("file.save", mark("File: Save"), "Ctrl+S"),
    ("file.saveAs", mark("File: Save As…"), "Ctrl+Shift+S"),
    ("file.saveAll", mark("File: Save All"), ""),
    ("file.close", mark("View: Close Editor"), "Ctrl+W"),
    ("file.closeOthers", mark("View: Close Other Editors"), ""),
    ("file.closeAll", mark("View: Close All Editors"), ""),
    ("file.reopenClosed", mark("View: Reopen Closed Editor"), "Ctrl+Shift+T"),
    ("workbench.quit", mark("File: Exit"), ""),
    ("workspace.trust", mark("Folder: Trust This Folder"), ""),
    ("workspace.manageTrust", mark("Folder: Manage Trusted Folders"), ""),
    // ---- 表示 -----------------------------------------------------------
    ("view.explorer", mark("View: Explorer"), "Ctrl+Shift+E"),
    ("view.search", mark("View: Search"), "Ctrl+Shift+F"),
    ("view.replace", mark("View: Replace in Files"), "Ctrl+Shift+H"),
    ("view.scm", mark("View: Source Control"), "Ctrl+Shift+G"),
    ("view.extensions", mark("View: Extensions"), "Ctrl+Shift+X"),
    ("view.problems", mark("View: Problems"), "Ctrl+Shift+M"),
    ("view.output", mark("View: Output"), "Ctrl+Shift+U"),
    ("view.settings", mark("Preferences: Open Settings"), "Ctrl+,"),
    ("view.welcome", mark("View: Welcome"), ""),
    ("view.splitEditor", mark("View: Split Editor"), "Ctrl+\\"),
    ("view.focusFirstGroup", mark("View: Focus Left Editor Group"), "Ctrl+1"),
    ("view.focusSecondGroup", mark("View: Focus Right Editor Group"), "Ctrl+2"),
    ("view.closeEditorGroup", mark("View: Close Editor Group"), ""),
    ("view.nextTab", mark("View: Next Editor"), if cfg!(target_os = "macos") { "Control+Tab" } else { "Ctrl+Tab" }),
    ("view.previousTab", mark("View: Previous Editor"), if cfg!(target_os = "macos") { "Control+Shift+Tab" } else { "Ctrl+Shift+Tab" }),
    ("view.toggleSidebar", mark("View: Toggle Sidebar"), "Ctrl+B"),
    ("view.toggleTerminal", mark("View: Toggle Terminal"), "Ctrl+J"),
    ("view.togglePanel", mark("View: Toggle Panel"), ""),
    ("view.toggleActivityBar", mark("View: Toggle Activity Bar"), ""),
    ("view.toggleStatusBar", mark("View: Toggle Status Bar"), ""),
    ("view.toggleBreadcrumbs", mark("View: Toggle Breadcrumbs"), ""),
    ("view.toggleZenMode", mark("View: Toggle Zen Mode"), ""),
    ("view.toggleWordWrap", mark("View: Toggle Word Wrap"), "Alt+Z"),
    ("view.toggleMinimap", mark("View: Toggle Minimap"), ""),
    ("view.toggleRenderWhitespace", mark("View: Toggle Render Whitespace"), ""),
    ("view.toggleIndentGuides", mark("View: Toggle Indent Guides"), ""),
    ("view.zoomIn", mark("View: Zoom In"), "Ctrl+="),
    ("view.zoomOut", mark("View: Zoom Out"), "Ctrl+-"),
    ("view.zoomReset", mark("View: Reset Zoom"), "Ctrl+0"),
    ("preferences.theme", mark("Preferences: Color Theme"), ""),
    ("preferences.displayLanguage", mark("Preferences: Configure Display Language"), ""),
    ("preferences.openSettingsJson", mark("Preferences: Open settings.json"), ""),
    ("editor.changeLanguage", mark("Edit: Change Language Mode"), ""),
    ("preferences.toggleAutoSave", mark("File: Toggle Auto Save"), ""),
    ("view.toggleMaximizedPanel", mark("View: Toggle Maximized Panel"), ""),
    // ---- 実行とターミナル ------------------------------------------------
    ("run.start", mark("Run: Run Current File"), "F5"),
    ("run.build", mark("Run: Build"), "Ctrl+Shift+B"),
    ("run.test", mark("Run: Test"), ""),
    ("terminal.new", mark("Terminal: New Terminal"), ""),
    ("terminal.kill", mark("Terminal: Kill Current Terminal"), ""),
    // ---- ヘルプ ---------------------------------------------------------
    ("help.shortcuts", mark("Help: Keyboard Shortcuts"), ""),
    ("help.plugins", mark("Help: How to Write Plugins"), ""),
    ("help.checkUpdates", mark("Help: Check for Updates"), ""),
    ("help.about", mark("Help: About RustCode"), ""),
    // ---- メニューから使う標準の編集操作(キーは本文の入力欄が処理する)-----
    ("edit.undo", mark("Edit: Undo"), ""),
    ("edit.redo", mark("Edit: Redo"), ""),
    ("edit.cut", mark("Edit: Cut"), ""),
    ("edit.copy", mark("Edit: Copy"), ""),
    ("edit.paste", mark("Edit: Paste"), ""),
    ("edit.selectAll", mark("Selection: Select All"), ""),
    // ---- 編集 -----------------------------------------------------------
    ("edit.find", mark("Edit: Find"), "Ctrl+F"),
    ("edit.replace", mark("Edit: Replace"), if cfg!(target_os = "macos") { "Ctrl+Alt+F" } else { "Ctrl+H" }),
    ("edit.gotoLine", mark("Go: Go to Line…"), if cfg!(target_os = "macos") { "Control+G" } else { "Ctrl+G" }),
    ("edit.toggleComment", mark("Edit: Toggle Line Comment"), "Ctrl+/"),
    ("edit.moveLineUp", mark("Edit: Move Line Up"), "Alt+Up"),
    ("edit.moveLineDown", mark("Edit: Move Line Down"), "Alt+Down"),
    ("edit.copyLineUp", mark("Edit: Copy Line Up"), "Shift+Alt+Up"),
    ("edit.copyLineDown", mark("Edit: Copy Line Down"), "Shift+Alt+Down"),
    ("edit.deleteLine", mark("Edit: Delete Line"), "Ctrl+Shift+K"),
    ("edit.selectLine", mark("Selection: Select Line"), "Ctrl+L"),
    ("edit.selectNextOccurrence", mark("Selection: Add Next Occurrence"), "Ctrl+D"),
    ("edit.jumpToBracket", mark("Go: Go to Matching Bracket"), "Ctrl+Shift+\\"),
    ("edit.foldCode", mark("Edit: Fold Code Block"), "Ctrl+Shift+["),
    ("edit.unfoldCode", mark("Edit: Unfold Code Block"), "Ctrl+Shift+]"),
    ("edit.unfoldAllCode", mark("Edit: Unfold All Code Blocks"), ""),
    ("edit.indentLines", mark("Edit: Indent Line"), "Ctrl+]"),
    ("edit.outdentLines", mark("Edit: Outdent Line"), "Ctrl+["),
    ("edit.joinLines", mark("Edit: Join Lines"), ""),
    ("edit.sortLines", mark("Edit: Sort Lines Ascending"), ""),
    ("edit.toUpperCase", mark("Edit: Transform to Uppercase"), ""),
    ("edit.toLowerCase", mark("Edit: Transform to Lowercase"), ""),
    ("edit.trimTrailingWhitespace", mark("Edit: Trim Trailing Whitespace"), ""),
    ("markdown.preview", mark("Markdown: Open Preview to the Side"), "Ctrl+Shift+V"),
    // ---- Git ------------------------------------------------------------
    ("git.refresh", mark("Git: Refresh"), ""),
    ("git.checkout", mark("Git: Checkout to…"), ""),
    ("git.fetch", mark("Git: Fetch"), ""),
    ("git.pull", mark("Git: Pull"), ""),
    ("git.push", mark("Git: Push"), ""),
    ("git.cancel", mark("Git: Cancel Running Operation"), ""),
    ("git.openChanges", mark("Git: Open Changes of Current File"), ""),
    ("git.stageFile", mark("Git: Stage Current File"), ""),
    ("git.unstageFile", mark("Git: Unstage Current File"), ""),
    ("git.stageAll", mark("Git: Stage All Changes"), ""),
    ("git.unstageAll", mark("Git: Unstage All Changes"), ""),
    ("git.commit", mark("Git: Commit"), ""),
    ("git.discardFile", mark("Git: Discard Changes of Current File"), ""),
    ("git.init", mark("Git: Initialize Repository"), ""),
    ("git.nextChange", mark("Git: Go to Next Change"), "Alt+F5"),
    ("git.previousChange", mark("Git: Go to Previous Change"), "Shift+Alt+F5"),
    // ---- 言語サーバー ----------------------------------------------------
    ("editor.triggerSuggest", mark("Edit: Trigger Suggest"), if cfg!(target_os = "macos") { "Ctrl+Shift+Space" } else { "Ctrl+Space" }),
    ("editor.formatDocument", mark("Edit: Format Document"), "Shift+Alt+F"),
    ("editor.showHover", mark("View: Show Hover"), "Shift+F1"),
    ("editor.goToDefinition", mark("Go: Go to Definition"), "F12"),
    ("editor.findReferences", mark("Go: Find All References"), "Shift+F12"),
    ("editor.documentSymbols", mark("Go: Document Symbols / Outline"), "Ctrl+Alt+O"),
    ("editor.workspaceSymbols", mark("Go: Workspace Symbols"), "Ctrl+T"),
    ("editor.renameSymbol", mark("Edit: Rename Symbol"), "F2"),
    ("editor.quickFix", mark("Edit: Quick Fix / Refactor"), "Ctrl+."),
    ("editor.nextProblem", mark("Go: Go to Next Problem"), "F8"),
    ("editor.previousProblem", mark("Go: Go to Previous Problem"), "Shift+F8"),
    ("lsp.setup", mark("Language Server: Setup"), ""),
    ("lsp.restart", mark("Language Server: Restart"), ""),
    ("preferences.toggleLsp", mark("Language Server: Toggle Enabled"), ""),
    // ---- プラグイン ------------------------------------------------------
    ("plugins.reload", mark("Plugins: Reload"), ""),
    ("plugins.create", mark("Plugins: Create New Plugin"), ""),
    ("plugins.install", mark("Plugins: Install from Folder…"), ""),
];

/// 本文を編集・選択するコマンド。エディター以外の入力欄にいるときは、キーを横取りしない。
pub const EDITOR_KEY_COMMANDS: &[&str] = &[
    "edit.toggleComment",
    "edit.moveLineUp",
    "edit.moveLineDown",
    "edit.copyLineUp",
    "edit.copyLineDown",
    "edit.deleteLine",
    "edit.selectLine",
    "edit.selectNextOccurrence",
    "edit.jumpToBracket",
    "edit.foldCode",
    "edit.unfoldCode",
    "edit.unfoldAllCode",
    "edit.indentLines",
    "edit.outdentLines",
    "edit.joinLines",
    "edit.sortLines",
    "edit.toUpperCase",
    "edit.toLowerCase",
    "edit.trimTrailingWhitespace",
    "editor.triggerSuggest",
    "editor.formatDocument",
    "editor.findReferences",
    "editor.documentSymbols",
    "editor.workspaceSymbols",
    "editor.renameSymbol",
    "editor.quickFix",
];

/// 画面に表示するショートカット。入力欄が自分で処理するキーは `BUILTIN_COMMANDS` に
/// 書けない(横取りしてしまう)ので、ここで補う。
pub fn shortcut_label(id: &str) -> &'static str {
    match id {
        "edit.undo" => "Ctrl+Z",
        "edit.redo" if cfg!(target_os = "macos") => "Ctrl+Shift+Z",
        "edit.redo" => "Ctrl+Y",
        "edit.cut" => "Ctrl+X",
        "edit.copy" => "Ctrl+C",
        "edit.paste" => "Ctrl+V",
        "edit.selectAll" => "Ctrl+A",
        #[cfg(target_os = "macos")]
        "workbench.quit" => "Cmd+Q",
        #[cfg(not(target_os = "macos"))]
        "workbench.quit" => "Alt+F4",
        _ => BUILTIN_COMMANDS.iter().find(|c| c.0 == id).map_or("", |c| c.2),
    }
}

/// 組み込みとプラグインで同じ規則を使う。未知のキーを含む割り当ては受け付けない。
pub(crate) fn parse_shortcut(text: &str) -> Option<KeyboardShortcut> {
    let mut modifiers = Modifiers::NONE;
    let mut key = None;
    for part in text.split('+').map(str::trim).filter(|p| !p.is_empty()) {
        // Existing portable "Ctrl" labels mean the platform command modifier (Command on macOS).
        if part.eq_ignore_ascii_case("ctrl") || (cfg!(target_os = "macos") && part.eq_ignore_ascii_case("cmd")) {
            modifiers |= Modifiers::COMMAND;
        } else if cfg!(target_os = "macos") && part.eq_ignore_ascii_case("control") {
            modifiers |= Modifiers::CTRL;
        } else if part.eq_ignore_ascii_case("shift") {
            modifiers |= Modifiers::SHIFT;
        } else if part.eq_ignore_ascii_case("alt") {
            modifiers |= Modifiers::ALT;
        } else {
            // Normalized labels already match the key table; only uncommon aliases
            // need the allocating fallback.
            key = Some(Key::from_name(part).or_else(|| Key::from_name(&part.to_ascii_uppercase()))?);
        }
    }
    // Ctrl や Shift そのものをキーにすると、押すたびに動いてしまう。
    let key = key.filter(|&key| !crate::shortcuts::is_modifier_key(key))?;
    let name = key.name();
    let is_function_key = name.len() > 1 && name.starts_with('F') && name[1..].parse::<u8>().is_ok();
    // 修飾キーなしの 1 文字は入力を妨げるので認めない。
    (modifiers.command || modifiers.ctrl || modifiers.alt || is_function_key).then(|| KeyboardShortcut::new(modifiers, key))
}

/// 組み込みの割り当ては固定。プラグインとの衝突検査と入力処理で共有する。
pub(crate) static BUILTIN_SHORTCUTS: LazyLock<Vec<(KeyboardShortcut, &str)>> = LazyLock::new(|| {
    BUILTIN_COMMANDS.iter().filter_map(|&(id, _, key)| Some((parse_shortcut(key)?, id))).collect()
});
