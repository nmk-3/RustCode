use std::path::PathBuf;

use crate::git::GitAction;

/// 各パネルが「アプリにやってほしいこと」を返すための型。
#[derive(Clone, Debug)]
pub enum AppAction {
    OpenFile(PathBuf),
    /// line / col は 1 始まり。col は文字数。
    OpenFileAt { path: PathBuf, line: usize, col: usize },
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
    ("workbench.commandPalette", crate::i18n::mark("View: Command Palette"), "Ctrl+Shift+P"),
    ("workbench.quickOpen", crate::i18n::mark("Go: Go to File…"), "Ctrl+P"),
    ("file.new", crate::i18n::mark("File: New File"), "Ctrl+N"),
    ("file.open", crate::i18n::mark("File: Open File…"), "Ctrl+O"),
    ("file.openFolder", crate::i18n::mark("File: Open Folder…"), "Ctrl+Shift+O"),
    ("file.openRecent", crate::i18n::mark("File: Open Recent Folder…"), "Ctrl+R"),
    ("file.closeFolder", crate::i18n::mark("File: Close Folder"), ""),
    ("file.save", crate::i18n::mark("File: Save"), "Ctrl+S"),
    ("file.saveAs", crate::i18n::mark("File: Save As…"), "Ctrl+Shift+S"),
    ("file.saveAll", crate::i18n::mark("File: Save All"), ""),
    ("file.close", crate::i18n::mark("View: Close Editor"), "Ctrl+W"),
    ("file.closeOthers", crate::i18n::mark("View: Close Other Editors"), ""),
    ("file.closeAll", crate::i18n::mark("View: Close All Editors"), ""),
    ("file.reopenClosed", crate::i18n::mark("View: Reopen Closed Editor"), "Ctrl+Shift+T"),
    ("workbench.quit", crate::i18n::mark("File: Exit"), ""),
    ("workspace.trust", crate::i18n::mark("Folder: Trust This Folder"), ""),
    ("workspace.manageTrust", crate::i18n::mark("Folder: Manage Trusted Folders"), ""),
    // ---- 表示 -----------------------------------------------------------
    ("view.explorer", crate::i18n::mark("View: Explorer"), "Ctrl+Shift+E"),
    ("view.search", crate::i18n::mark("View: Search"), "Ctrl+Shift+F"),
    ("view.scm", crate::i18n::mark("View: Source Control"), "Ctrl+Shift+G"),
    ("view.extensions", crate::i18n::mark("View: Extensions"), "Ctrl+Shift+X"),
    ("view.problems", crate::i18n::mark("View: Problems"), "Ctrl+Shift+M"),
    ("view.output", crate::i18n::mark("View: Output"), "Ctrl+Shift+U"),
    ("view.settings", crate::i18n::mark("Preferences: Open Settings"), "Ctrl+,"),
    ("view.welcome", crate::i18n::mark("View: Welcome"), ""),
    ("view.splitEditor", crate::i18n::mark("View: Split Editor"), "Ctrl+\\"),
    ("view.focusFirstGroup", crate::i18n::mark("View: Focus Left Editor Group"), "Ctrl+1"),
    ("view.focusSecondGroup", crate::i18n::mark("View: Focus Right Editor Group"), "Ctrl+2"),
    ("view.closeEditorGroup", crate::i18n::mark("View: Close Editor Group"), ""),
    ("view.nextTab", crate::i18n::mark("View: Next Editor"), "Ctrl+Tab"),
    ("view.previousTab", crate::i18n::mark("View: Previous Editor"), "Ctrl+Shift+Tab"),
    ("view.toggleSidebar", crate::i18n::mark("View: Toggle Sidebar"), "Ctrl+B"),
    ("view.toggleTerminal", crate::i18n::mark("View: Toggle Terminal"), "Ctrl+J"),
    ("view.togglePanel", crate::i18n::mark("View: Toggle Panel"), ""),
    ("view.toggleActivityBar", crate::i18n::mark("View: Toggle Activity Bar"), ""),
    ("view.toggleStatusBar", crate::i18n::mark("View: Toggle Status Bar"), ""),
    ("view.toggleBreadcrumbs", crate::i18n::mark("View: Toggle Breadcrumbs"), ""),
    ("view.toggleZenMode", crate::i18n::mark("View: Toggle Zen Mode"), ""),
    ("view.toggleWordWrap", crate::i18n::mark("View: Toggle Word Wrap"), "Alt+Z"),
    ("view.toggleMinimap", crate::i18n::mark("View: Toggle Minimap"), ""),
    ("view.toggleRenderWhitespace", crate::i18n::mark("View: Toggle Render Whitespace"), ""),
    ("view.toggleIndentGuides", crate::i18n::mark("View: Toggle Indent Guides"), ""),
    ("view.zoomIn", crate::i18n::mark("View: Zoom In"), "Ctrl+="),
    ("view.zoomOut", crate::i18n::mark("View: Zoom Out"), "Ctrl+-"),
    ("view.zoomReset", crate::i18n::mark("View: Reset Zoom"), "Ctrl+0"),
    ("preferences.theme", crate::i18n::mark("Preferences: Color Theme"), ""),
    ("preferences.displayLanguage", crate::i18n::mark("Preferences: Configure Display Language"), ""),
    ("preferences.openSettingsJson", crate::i18n::mark("Preferences: Open settings.json"), ""),
    ("editor.changeLanguage", crate::i18n::mark("Edit: Change Language Mode"), ""),
    ("preferences.toggleAutoSave", crate::i18n::mark("File: Toggle Auto Save"), ""),
    ("view.toggleMaximizedPanel", crate::i18n::mark("View: Toggle Maximized Panel"), ""),
    // ---- 実行とターミナル ------------------------------------------------
    ("run.start", crate::i18n::mark("Run: Run Current File"), "F5"),
    ("run.build", crate::i18n::mark("Run: Build"), "Ctrl+Shift+B"),
    ("run.test", crate::i18n::mark("Run: Test"), ""),
    ("terminal.new", crate::i18n::mark("Terminal: New Terminal"), ""),
    ("terminal.kill", crate::i18n::mark("Terminal: Kill Current Terminal"), ""),
    // ---- ヘルプ ---------------------------------------------------------
    ("help.shortcuts", crate::i18n::mark("Help: Keyboard Shortcuts"), ""),
    ("help.plugins", crate::i18n::mark("Help: How to Write Plugins"), ""),
    ("help.checkUpdates", crate::i18n::mark("Help: Check for Updates"), ""),
    ("help.about", crate::i18n::mark("Help: About RustCode"), ""),
    // ---- メニューから使う標準の編集操作(キーは本文の入力欄が処理する)-----
    ("edit.undo", crate::i18n::mark("Edit: Undo"), ""),
    ("edit.redo", crate::i18n::mark("Edit: Redo"), ""),
    ("edit.cut", crate::i18n::mark("Edit: Cut"), ""),
    ("edit.copy", crate::i18n::mark("Edit: Copy"), ""),
    ("edit.paste", crate::i18n::mark("Edit: Paste"), ""),
    ("edit.selectAll", crate::i18n::mark("Selection: Select All"), ""),
    // ---- 編集 -----------------------------------------------------------
    ("edit.find", crate::i18n::mark("Edit: Find"), "Ctrl+F"),
    ("edit.replace", crate::i18n::mark("Edit: Replace"), "Ctrl+H"),
    ("edit.gotoLine", crate::i18n::mark("Go: Go to Line…"), "Ctrl+G"),
    ("edit.toggleComment", crate::i18n::mark("Edit: Toggle Line Comment"), "Ctrl+/"),
    ("edit.moveLineUp", crate::i18n::mark("Edit: Move Line Up"), "Alt+Up"),
    ("edit.moveLineDown", crate::i18n::mark("Edit: Move Line Down"), "Alt+Down"),
    ("edit.copyLineUp", crate::i18n::mark("Edit: Copy Line Up"), "Shift+Alt+Up"),
    ("edit.copyLineDown", crate::i18n::mark("Edit: Copy Line Down"), "Shift+Alt+Down"),
    ("edit.deleteLine", crate::i18n::mark("Edit: Delete Line"), "Ctrl+Shift+K"),
    ("edit.selectLine", crate::i18n::mark("Selection: Select Line"), "Ctrl+L"),
    ("edit.selectNextOccurrence", crate::i18n::mark("Selection: Add Next Occurrence"), "Ctrl+D"),
    ("edit.jumpToBracket", crate::i18n::mark("Go: Go to Matching Bracket"), "Ctrl+Shift+\\"),
    ("edit.indentLines", crate::i18n::mark("Edit: Indent Line"), "Ctrl+]"),
    ("edit.outdentLines", crate::i18n::mark("Edit: Outdent Line"), "Ctrl+["),
    ("edit.joinLines", crate::i18n::mark("Edit: Join Lines"), ""),
    ("edit.sortLines", crate::i18n::mark("Edit: Sort Lines Ascending"), ""),
    ("edit.toUpperCase", crate::i18n::mark("Edit: Transform to Uppercase"), ""),
    ("edit.toLowerCase", crate::i18n::mark("Edit: Transform to Lowercase"), ""),
    ("edit.trimTrailingWhitespace", crate::i18n::mark("Edit: Trim Trailing Whitespace"), ""),
    ("markdown.preview", crate::i18n::mark("Markdown: Open Preview to the Side"), "Ctrl+Shift+V"),
    // ---- Git ------------------------------------------------------------
    ("git.refresh", crate::i18n::mark("Git: Refresh"), ""),
    ("git.checkout", crate::i18n::mark("Git: Checkout to…"), ""),
    ("git.fetch", crate::i18n::mark("Git: Fetch"), ""),
    ("git.pull", crate::i18n::mark("Git: Pull"), ""),
    ("git.push", crate::i18n::mark("Git: Push"), ""),
    ("git.cancel", crate::i18n::mark("Git: Cancel Running Operation"), ""),
    ("git.openChanges", crate::i18n::mark("Git: Open Changes of Current File"), ""),
    ("git.stageFile", crate::i18n::mark("Git: Stage Current File"), ""),
    ("git.unstageFile", crate::i18n::mark("Git: Unstage Current File"), ""),
    ("git.stageAll", crate::i18n::mark("Git: Stage All Changes"), ""),
    ("git.unstageAll", crate::i18n::mark("Git: Unstage All Changes"), ""),
    ("git.commit", crate::i18n::mark("Git: Commit"), ""),
    ("git.discardFile", crate::i18n::mark("Git: Discard Changes of Current File"), ""),
    ("git.init", crate::i18n::mark("Git: Initialize Repository"), ""),
    ("git.nextChange", crate::i18n::mark("Git: Go to Next Change"), "Alt+F5"),
    ("git.previousChange", crate::i18n::mark("Git: Go to Previous Change"), "Shift+Alt+F5"),
    // ---- 言語サーバー ----------------------------------------------------
    ("editor.triggerSuggest", crate::i18n::mark("Edit: Trigger Suggest"), "Ctrl+Space"),
    ("editor.formatDocument", crate::i18n::mark("Edit: Format Document"), "Shift+Alt+F"),
    ("editor.showHover", crate::i18n::mark("View: Show Hover"), "Shift+F1"),
    ("editor.goToDefinition", crate::i18n::mark("Go: Go to Definition"), "F12"),
    ("editor.nextProblem", crate::i18n::mark("Go: Go to Next Problem"), "F8"),
    ("editor.previousProblem", crate::i18n::mark("Go: Go to Previous Problem"), "Shift+F8"),
    ("lsp.restart", crate::i18n::mark("Language Server: Restart"), ""),
    ("preferences.toggleLsp", crate::i18n::mark("Language Server: Toggle Enabled"), ""),
    // ---- プラグイン ------------------------------------------------------
    ("plugins.reload", crate::i18n::mark("Plugins: Reload"), ""),
    ("plugins.create", crate::i18n::mark("Plugins: Create New Plugin"), ""),
    ("plugins.install", crate::i18n::mark("Plugins: Install from Folder…"), ""),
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
    "edit.indentLines",
    "edit.outdentLines",
    "editor.triggerSuggest",
    "editor.formatDocument",
];

/// 画面に表示するショートカット。入力欄が自分で処理するキーは `BUILTIN_COMMANDS` に
/// 書けない(横取りしてしまう)ので、ここで補う。
pub fn shortcut_label(id: &str) -> &'static str {
    match id {
        "edit.undo" => "Ctrl+Z",
        "edit.redo" => "Ctrl+Y",
        "edit.cut" => "Ctrl+X",
        "edit.copy" => "Ctrl+C",
        "edit.paste" => "Ctrl+V",
        "edit.selectAll" => "Ctrl+A",
        "workbench.quit" => "Alt+F4",
        _ => BUILTIN_COMMANDS.iter().find(|c| c.0 == id).map_or("", |c| c.2),
    }
}
