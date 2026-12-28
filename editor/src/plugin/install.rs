//! プラグインのひな形作成と、フォルダーからのインストール。
use std::io;
use std::path::{Path, PathBuf};

use super::manifest::{MANIFEST_FILE, Manifest, RuntimeKind, validate_id};
use super::runtime::process::find_program;

/// インストールできる大きさ。コピーは UI スレッドで行うので、大きくしすぎない。
const RHAI_LIMITS: Limits = Limits { entries: 500, bytes: 20 * 1024 * 1024 };
/// 外部プロセス型は、ライブラリ(node_modules など)を含められるように広げる。
const PROCESS_LIMITS: Limits = Limits { entries: 3_000, bytes: 50 * 1024 * 1024 };
const MAX_DEPTH: usize = 16;

const TEMPLATE_SCRIPT: &str = r#"// RustCode plugin script (Rhai language).
// After editing and saving, run "Plugins: Reload" from the command palette to apply the changes.
// See PLUGINS.md for the list of available functions.

// The function named by `function` in [[commands]] of plugin.toml is called when the command runs.
fn hello() {
    let selected = selection();
    if selected == "" {
        insert("Hello, world!");
    } else {
        replace_selection("Hello, " + selected + "!");
    }
    notify("Inserted a greeting");
}

// Define a function with one of these names and it is called when that event happens (delete it if you do not need it).
// on_startup() / on_open() / on_save() / on_change()
fn on_save() {
    log("Saved: " + file_name());
}
"#;

fn error(message: impl Into<String>) -> io::Error {
    io::Error::other(message.into())
}

/// フォルダー名か plugin.toml の id が `id` であるプラグインがすでにあるか。
fn id_in_use(plugins_dir: &Path, id: &str) -> bool {
    if plugins_dir.join(id).symlink_metadata().is_ok() {
        return true;
    }
    let Ok(entries) = std::fs::read_dir(plugins_dir) else { return false };
    entries
        .filter_map(Result::ok)
        .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
        .any(|e| Manifest::load(&e.path()).is_ok_and(|m| m.id == id))
}

const PYTHON_SDK: &str = include_str!("../../../sdk/python/rustcode.py");
const JAVASCRIPT_SDK: &str = include_str!("../../../sdk/javascript/rustcode.js");

const PYTHON_MAIN: &str = r#""""RustCode plugin (Python).

After editing and saving, run "Plugins: Reload" from the command palette to apply the changes.
See docs/plugins-process.md and rustcode.py in the same folder for the available features.
"""
import rustcode


# Register one function for each id in [[commands]] of plugin.toml.
@rustcode.command("hello")
def hello(context, arg):
    if context.get("selectionTruncated", True):
        rustcode.window.notify("Selection preview is incomplete; no greeting created")
        return
    # The active editor may have changed while this external command was queued.
    # Create the result atomically in a new tab; never replace the current selection.
    name = context["selection"] or "world"
    rustcode.editor.new_document(f"Hello, {name}!")
    rustcode.window.notify("Created a greeting in a new tab")


# Events: startup open save change close activeEditor config workspace
@rustcode.on("save")
def on_save(context, data):
    print(f"Saved: {context['name']}")  # Shown in the Output panel


rustcode.run()
"#;

const JAVASCRIPT_MAIN: &str = r#"// RustCode plugin (JavaScript / Node.js).
// After editing and saving, run "Plugins: Reload" from the command palette to apply the changes.
// See docs/plugins-process.md and rustcode.js in the same folder for the available features.
"use strict";

const rustcode = require("./rustcode");

// Register one function for each id in [[commands]] of plugin.toml.
rustcode.command("hello", async (context) => {
  if (context.selectionTruncated !== false) {
    await rustcode.window.notify("Selection preview is incomplete; no greeting created");
    return;
  }
  // This command is asynchronous: the selected tab or range may already differ.
  const name = context.selection || "world";
  await rustcode.editor.newDocument(`Hello, ${name}!`);
  await rustcode.window.notify("Created a greeting in a new tab");
});

// Events: startup open save change close activeEditor config workspace
rustcode.on("save", async (context) => {
  console.log(`Saved: ${context.name}`); // Shown in the Output panel
});

rustcode.run();
"#;

const VIEW_SCRIPT: &str = r##"// Template for a plugin with a sidebar view (Rhai language).
// After editing and saving, run "Plugins: Reload" from the command palette to apply the changes.

fn items() {
    let list = load_value("items");
    if list == () { [] } else { list }
}

// Rebuild the contents of the view.
fn draw() {
    let rows = [];
    for (text, i) in items() {
        rows.push(#{ id: `${i}`, label: text });
    }
    set_view("main", [
        #{ type: "input", id: "text", placeholder: "Type an item and press Enter", value: "" },
        #{ type: "row", children: [
            #{ type: "button", text: "Add", command: "add", primary: true },
            #{ type: "button", text: "Clear all", command: "clear" },
        ] },
        #{ type: "list", id: "items", items: rows },
    ]);
}

fn push_item(text) {
    text.trim();
    if text != "" {
        let list = items();
        list.push(text);
        store_value("items", list);
    }
    draw();
}

fn add() {
    let text = view_values("main").text;
    push_item(if text == () { "" } else { text });
}

// Called from the editor's context menu.
fn add_selection() {
    push_item(selection());
}

fn clear() {
    store_value("items", []);
    draw();
}

// Receives actions in the view (widgets without a command).
fn on_ui(event) {
    if event.kind == "open" {
        draw();
    } else if event.kind == "submit" && event.widget == "text" {
        push_item(event.value);
    } else if event.kind == "select" && event.widget == "items" {
        let list = items();
        let index = parse_int(event.value);
        if index < list.len {
            insert(list[index]);
        }
    }
}
"##;

const THEME_EXAMPLE: &str = r##"# Color theme. Colors you do not specify are inherited from the base theme.
# See PLUGINS.md for the list of colors you can set.
[[themes]]
name = "{id}"
base = "Dark Modern"
editor_bg = "#101820"
side_bar = "#0c131a"
activity_bar = "#0c131a"
status_bar = "#13343b"
accent = "#4fd1c5"
"##;

const LANGUAGE_EXAMPLE: &str = r#"# Language definition. Files with the listed extensions get syntax coloring and comment toggling.
[[contributes.languages]]
id = "{id}"
name = "{id}"
extensions = ["{id}"]
line_comment = "//"
block_comment = ["/*", "*/"]
keywords = ["if", "else", "for", "while", "return"]
# Icon shown in the explorer and the status bar: a built-in name (such as "rust") or up to 3 characters.
# If omitted, a badge with the initial of the name is used. color is the badge color.
# icon = "ML"
# color = "8a63d2"

# Snippet shown in completions. $0 is the cursor position after insertion.
[[contributes.snippets]]
language = "{id}"
prefix = "if"
body = "if ($0) {\n\t\n}"
description = "if statement"
"#;

/// 作れるひな形の種類。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TemplateKind {
    #[default]
    Command,
    View,
    Python,
    JavaScript,
    Theme,
    Language,
}

impl TemplateKind {
    pub const ALL: [Self; 6] =
        [Self::Command, Self::View, Self::Python, Self::JavaScript, Self::Theme, Self::Language];

    pub fn title(self) -> &'static str {
        match self {
            Self::Command => crate::i18n::mark("Command (Rhai)"),
            Self::View => crate::i18n::mark("Sidebar view (Rhai)"),
            Self::Python => "Python",
            Self::JavaScript => "JavaScript(Node.js)",
            Self::Theme => crate::i18n::mark("Color theme"),
            Self::Language => crate::i18n::mark("Language and snippets"),
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Command => crate::i18n::mark("Creates a command that runs in a safe sandbox. No extra software is needed."),
            Self::View => crate::i18n::mark("An example with a view that has an input box and a list, plus a context menu."),
            Self::Python => crate::i18n::mark("Write it freely in Python. You must approve it before it can run."),
            Self::JavaScript => crate::i18n::mark("Write it freely in JavaScript. You must approve it before it can run."),
            Self::Theme => crate::i18n::mark("Only defines colors. No code is written."),
            Self::Language => crate::i18n::mark("Defines syntax coloring and completions for a new extension. No code is written."),
        }
    }

    /// このPCに必要なのに見つからないプログラム。
    pub fn missing_program(self) -> Option<&'static str> {
        let program = match self {
            Self::Python => "python",
            Self::JavaScript => "node",
            _ => return None,
        };
        find_program(program, Path::new(".")).is_err().then_some(program)
    }

    /// plugin.toml と、ほかのファイル。先頭のファイルを作成後に開く。
    fn files(self, id: &str) -> Vec<(&'static str, String)> {
        // id は検証済みなので、そのまま TOML の文字列に入れられる。
        let header = |description: &str| {
            format!(
                r#"# Plugin definition. See PLUGINS.md for the syntax.
id = "{id}"
name = "{id}"
version = "0.1.0"
description = "{description}"
author = ""
"#
            )
        };
        let action = if matches!(self, Self::Python | Self::JavaScript) { "Open Greeting in New Tab" } else { "Insert Greeting" };
        let hello = format!(
            r#"
[[commands]]
id = "hello"
title = "{id}: {action}"
function = "hello"
# keybinding = "Ctrl+Alt+H"
"#
        );
        // 外部プロセス型。起動するには、利用者の許可が必要。
        let external = |program: &str, main: &str| {
            format!(
                r#"{}runtime = "process"
command = ["{program}", "{main}"]
# An external program can do anything, so the "process" permission is required.
# To use host features, add permissions such as "workspace.read".
permissions = ["process"]
{hello}"#,
                header("New plugin")
            )
        };
        match self {
            Self::Command => vec![
                ("main.rhai", TEMPLATE_SCRIPT.to_owned()),
                (MANIFEST_FILE, format!("{}main = \"main.rhai\"\n{hello}", header("New plugin"))),
            ],
            Self::View => {
                let manifest = format!(
                    r#"{}
[[commands]]
id = "add"
title = "{id}: Add Entered Item"
hidden = true

[[commands]]
id = "add-selection"
title = "{id}: Add Selected Text"
# keybinding = "Ctrl+Alt+A"

[[commands]]
id = "clear"
title = "{id}: Clear All"

[[contributes.views]]
id = "main"
title = "{id}"
location = "sidebar" # "panel" shows it in the bottom panel

[[contributes.menus]]
location = "editor/context"
command = "add-selection"
selection = true
"#,
                    header("Plugin with a view")
                );
                vec![("main.rhai", VIEW_SCRIPT.to_owned()), (MANIFEST_FILE, manifest)]
            }
            Self::Python => vec![
                ("main.py", PYTHON_MAIN.to_owned()),
                (MANIFEST_FILE, external("python", "main.py")),
                ("rustcode.py", PYTHON_SDK.to_owned()),
            ],
            Self::JavaScript => vec![
                ("main.js", JAVASCRIPT_MAIN.to_owned()),
                (MANIFEST_FILE, external("node", "main.js")),
                ("rustcode.js", JAVASCRIPT_SDK.to_owned()),
            ],
            Self::Theme => vec![(
                MANIFEST_FILE,
                format!("{}\n{}", header("Color theme"), THEME_EXAMPLE.replace("{id}", id)),
            )],
            Self::Language => vec![(
                MANIFEST_FILE,
                format!("{}\n{}", header("Language definition"), LANGUAGE_EXAMPLE.replace("{id}", id)),
            )],
        }
    }
}

/// `plugins_dir` にひな形(Rhai のコマンド)を作り、作った main.rhai のパスを返す。
#[cfg(test)]
pub fn create_template(plugins_dir: &Path, name: &str) -> io::Result<PathBuf> {
    create_template_of(plugins_dir, name, TemplateKind::Command)
}

/// `plugins_dir` に `kind` のひな形を作り、最初に開くファイルのパスを返す。権限は許可しない。
#[cfg(test)]
pub fn create_template_of(plugins_dir: &Path, name: &str, kind: TemplateKind) -> io::Result<PathBuf> {
    create_template_checked(plugins_dir, name, kind, |_| Ok(()))
}

pub(crate) fn create_template_checked(
    plugins_dir: &Path, name: &str, kind: TemplateKind,
    retire_old_grant: impl FnOnce(&str) -> io::Result<()>,
) -> io::Result<PathBuf> {
    let id = name.trim();
    validate_id(id).map_err(error)?;
    std::fs::create_dir_all(plugins_dir)?;
    if id_in_use(plugins_dir, id) {
        return Err(error(crate::tr!("The plugin \"{id}\" already exists", id = id)));
    }
    // Revoke before the new directory can be observed by another host.
    retire_old_grant(id)?;
    let dir = plugins_dir.join(id);
    // create_dir は既存なら失敗するので、上書きすることはない。
    std::fs::create_dir(&dir)?;
    let files = kind.files(id);
    let written = files.iter().try_for_each(|(file, content)| std::fs::write(dir.join(file), content));
    if let Err(e) = written {
        let _ = std::fs::remove_dir_all(&dir);
        return Err(e);
    }
    Ok(dir.join(files.first().map_or(MANIFEST_FILE, |f| f.0)))
}

struct Limits {
    entries: usize,
    bytes: u64,
}

#[derive(Default)]
struct Budget {
    entries: usize,
    bytes: u64,
}

/// シンボリックリンクとジャンクションは辿らずに飛ばす。
fn copy_tree(from: &Path, to: &Path, depth: usize, budget: &mut Budget, limits: &Limits, _official: bool) -> io::Result<()> {
    if depth > MAX_DEPTH {
        return Err(error(crate::tr!("The folder hierarchy is too deep")));
    }
    #[cfg(unix)]
    {
        let mut builder = std::fs::DirBuilder::new();
        if _official {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o755);
        }
        builder.create(to)?;
    }
    #[cfg(not(unix))]
    std::fs::create_dir(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let name = entry.file_name();
        // DirEntry::file_type はリンクを辿らない。
        let kind = entry.file_type()?;
        let text = name.to_string_lossy();
        if kind.is_symlink() || text.to_ascii_lowercase().starts_with(".git") || (kind.is_dir() && text.eq_ignore_ascii_case("__pycache__")) {
            continue;
        }
        budget.entries += 1;
        if budget.entries > limits.entries {
            return Err(error(crate::tr!("There are too many files (up to {max})", max = limits.entries)));
        }
        let target = to.join(&name);
        if kind.is_dir() {
            copy_tree(&entry.path(), &target, depth + 1, budget, limits, _official)?;
        } else if kind.is_file() {
            let too_large = || error(crate::tr!("The plugin is too large (up to {max} MB)", max = limits.bytes / 1024 / 1024));
            if budget.bytes.saturating_add(entry.metadata()?.len()) > limits.bytes {
                return Err(too_large());
            }
            // 一覧の大きさが古いことがあるので、実際に写した量で数える。
            budget.bytes = budget.bytes.saturating_add(std::fs::copy(entry.path(), target)?);
            if budget.bytes > limits.bytes {
                return Err(too_large());
            }
        }
    }
    Ok(())
}

/// `source` フォルダー(plugin.toml を含む)を `plugins_dir` にコピーし、プラグイン ID を返す。
#[cfg(test)]
pub fn install_from_folder(plugins_dir: &Path, source: &Path) -> io::Result<String> {
    install_from_folder_checked(plugins_dir, source, |_| Ok(()))
}

pub(crate) fn install_from_folder_checked(
    plugins_dir: &Path, source: &Path, retire_old_grant: impl FnOnce(&str) -> io::Result<()>,
) -> io::Result<String> {
    let source = source.canonicalize()?;
    let manifest = Manifest::load(&source).map_err(error)?;
    manifest.script_path(&source).map_err(error)?;
    for theme in &manifest.themes {
        theme.build().map_err(error)?;
    }
    let limits = match manifest.runtime {
        RuntimeKind::Rhai => &RHAI_LIMITS,
        RuntimeKind::Process => &PROCESS_LIMITS,
    };
    let (id, runtime) = (manifest.id, manifest.runtime);

    std::fs::create_dir_all(plugins_dir)?;
    let plugins = plugins_dir.canonicalize()?;
    if source.starts_with(&plugins) || plugins.starts_with(&source) {
        return Err(error(crate::tr!("Cannot install from the plugins folder itself or from inside it")));
    }
    if id_in_use(plugins_dir, &id) {
        return Err(error(crate::tr!("The plugin \"{id}\" is already installed", id = id)));
    }
    // 途中で失敗しても中途半端なプラグインが残らないよう、隠しフォルダーにコピーしてから改名する。
    let staging = plugins_dir.join(format!(".installing-{id}-{}", std::process::id()));
    if staging.symlink_metadata().is_ok() {
        std::fs::remove_dir_all(&staging)?;
    }
    let official = source.join(super::official_bundle::MARKER).symlink_metadata().is_ok_and(|m| m.is_file() && !m.is_symlink());
    let result = copy_tree(&source, &staging, 0, &mut Budget::default(), limits, official)
        .and_then(|()| {
            // リンクは飛ばされるので、コピー先でもう一度確認する。
            let copied = Manifest::load(&staging).map_err(error)?;
            copied.script_path(&staging).map_err(error)?;
            for theme in &copied.themes {
                theme.build().map_err(error)?;
            }
            // コピーの間に定義が書き換わっていたら、置かない。
            if copied.id != id || copied.runtime != runtime {
                return Err(error(crate::tr!("The plugin has changed. Please review it again")));
            }
            Ok(())
        })
        .and_then(|()| retire_old_grant(&id))
        .and_then(|()| std::fs::rename(&staging, plugins_dir.join(&id)));
    if result.is_err() {
        let _ = std::fs::remove_dir_all(&staging);
    }
    result.map(|()| id)
}

#[cfg(all(test, unix))]
#[test]
fn review_plugin_a4_1_official_folder_copy_has_protected_directories() {
    if !crate::update::isolated_umasks("plugin::install::review_plugin_a4_1_official_folder_copy_has_protected_directories") { return; }
    use std::os::unix::fs::MetadataExt;
    let tmp = tempfile::tempdir().unwrap();
    let from = tmp.path().join("source");
    let to = tmp.path().join("installed");
    std::fs::create_dir_all(from.join("lib")).unwrap();
    std::fs::write(from.join("lib/file.rhai"), "let a = 1;").unwrap();
    copy_tree(&from, &to, 0, &mut Budget::default(), &RHAI_LIMITS, true).unwrap();
    assert_eq!(std::fs::metadata(&to).unwrap().mode() & 0o022, 0);
    assert_eq!(std::fs::metadata(to.join("lib")).unwrap().mode() & 0o022, 0);
}
