//! 同梱のプラグイン(`plugins` フォルダー)を、実際に読み込んで最後まで動かすテスト。
//!
//! 利用者と同じ道筋を通す: フォルダーからインストール → 権限の確認で許可(許可はこのテストの中だけ)→
//! コマンド・画面の操作・ダイアログ・イベント → 結果(編集・通知・画面・ステータス・ファイル)を確かめる。
//! Python / Node.js のプラグインは、PATH にそのプログラムがなければ飛ばす。
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use serde_json::Value;

use super::contrib::{DialogRequest, UiEvent, UiEventKind};
use super::*;

mod plugins_a;
mod plugins_b;

const WAIT: Duration = Duration::from_secs(30);

pub(super) fn bundled_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../plugins")
}

/// 同梱のプラグインの ID(フォルダー名)をすべて返す。
pub(super) fn bundled_ids() -> Vec<String> {
    let mut ids: Vec<String> = std::fs::read_dir(bundled_dir())
        .unwrap()
        .filter_map(Result::ok)
        .filter(|e| e.path().join("plugin.toml").is_file())
        // 言語パック(翻訳だけ)はコードを動かさないので、ここの試験の対象にしない(plugin/i18n_tests.rs で確かめる)。
        .filter(|e| !super::manifest::Manifest::load(&e.path()).is_ok_and(|m| m.is_translations_only()))
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    ids.sort();
    ids
}

pub(super) fn have(program: &str) -> bool {
    let found = super::runtime::process::find_program(program, Path::new(".")).is_ok_and(|path| {
        std::process::Command::new(path).arg("--version").output().is_ok_and(|o| o.status.success())
    });
    if !found {
        eprintln!("{program} がないので飛ばします");
    }
    found
}

/// 1 回の試験用の作業場所。plugins(インストール先)、data(設定フォルダー)、work(開いているフォルダー)。
pub(super) struct Bench {
    pub root: PathBuf,
    pub host: PluginHost,
    pub ctx: EditorContext,
    /// これまでに出た通知。
    pub notes: Vec<String>,
    /// これまでに「開く」と依頼されたファイル。
    pub opened: Vec<PathBuf>,
    /// これまでに「新しいタブを開く」と依頼された (内容, 言語)。
    pub documents: Vec<(String, Option<String>)>,
    /// これまでにクリップボードへ送られた文字列。
    pub copied: Vec<String>,
    /// これまでに「画面を出す」と依頼された画面の番号。
    pub shown: Vec<u64>,
    /// 直近に処理した効果をすべて。
    pub effects: Vec<PluginEffect>,
}

impl Bench {
    pub fn new(ids: &[&str]) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::SeqCst);
        let root = std::env::temp_dir().join(format!("rustcode-bundled-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for dir in ["plugins", "data", "work"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        for id in ids {
            install_from_folder(&root.join("plugins"), &bundled_dir().join(id))
                .unwrap_or_else(|e| panic!("{id} をインストールできません: {e}"));
        }
        let mut host = PluginHost::default();
        host.set_data_dir(&root.join("data"));
        host.load(&root.join("plugins"), &BTreeSet::new());
        let ctx = EditorContext {
            workspace_root: Some(root.join("work")),
            workspace_trusted: true,
            file_path: Some(root.join("work/メモ.txt")),
            language: "Plain Text".into(),
            line: 1,
            col: 1,
            ..Default::default()
        };
        Self {
            root,
            host,
            ctx,
            notes: Vec::new(),
            opened: Vec::new(),
            documents: Vec::new(),
            copied: Vec::new(),
            shown: Vec::new(),
            effects: Vec::new(),
        }
    }

    pub fn work(&self) -> PathBuf {
        self.root.join("work")
    }

    /// 開いているフォルダーにファイルを作る。
    pub fn write(&self, relative: &str, text: &str) -> PathBuf {
        let path = self.work().join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
        path
    }

    pub fn read(&self, relative: &str) -> String {
        std::fs::read_to_string(self.work().join(relative)).unwrap_or_else(|e| panic!("{relative}: {e}"))
    }

    /// エディターに表示中のファイルを差し替える。
    pub fn show_text(&mut self, relative: &str, text: &str) {
        let path = self.write(relative, text);
        self.ctx.file_path = Some(path);
        self.ctx.text = text.to_owned();
        self.ctx.selection.clear();
        self.ctx.line = 1;
        self.ctx.col = 1;
    }

    /// 利用者が確認の画面で「許可する」を押す。
    pub fn approve(&mut self, id: &str) {
        assert!(self.host.awaiting().iter().any(|(a, _)| a == id), "{id} は許可待ちのはず: {:?}", self.host.awaiting());
        self.host.request_review(id);
        let shown = self.host.pending_review().expect("確認の画面が出る");
        assert_eq!(shown.id, id);
        let effects = self.host.approve(&shown, &self.ctx.clone());
        self.apply(effects);
    }

    /// アプリを終了して、同じ設定フォルダーで起動し直す(許可と保存した値が残っているかを確かめる)。
    pub fn restart(&mut self) {
        self.host.shutdown();
        let mut host = PluginHost::default();
        host.set_data_dir(&self.root.join("data"));
        host.load(&self.root.join("plugins"), &BTreeSet::new());
        self.host = host;
    }

    pub fn plugin_error(&self, id: &str) -> Option<String> {
        let plugin = self.host.plugins.iter().find(|p| p.id == id).unwrap_or_else(|| panic!("{id} がない"));
        plugin.error.clone().or_else(|| plugin.runtime_error.clone())
    }

    /// 起動時にエラーがないこと(権限の許可待ちはエラーではない)。
    pub fn assert_healthy(&self, id: &str) {
        assert_eq!(self.plugin_error(id), None, "{id}: {:?}", self.host.log_lines());
    }

    /// 編集の効果を、エディターの代わりに適用する。
    pub fn apply(&mut self, effects: Vec<PluginEffect>) {
        let mut queue = effects;
        let mut rounds = 0;
        while !queue.is_empty() && rounds < 8 {
            rounds += 1;
            let mut follow = Vec::new();
            for effect in std::mem::take(&mut queue) {
                self.effects.push(effect.clone());
                match effect {
                    PluginEffect::SetText(text) => {
                        self.ctx.text = text;
                        self.ctx.selection.clear();
                    }
                    PluginEffect::ReplaceSelection(text) => self.replace_selection(&text),
                    PluginEffect::GotoPosition { line, col } => {
                        self.ctx.line = line;
                        self.ctx.col = col;
                    }
                    PluginEffect::OpenFile(path) | PluginEffect::OpenAnyFile(path) => {
                        self.ctx.text = std::fs::read_to_string(&path).unwrap_or_default();
                        self.ctx.file_path = Some(path.clone());
                        self.ctx.selection.clear();
                        self.ctx.line = 1;
                        self.ctx.col = 1;
                        self.opened.push(path);
                    }
                    PluginEffect::NewDocument { text, language } => {
                        self.ctx.file_path = None;
                        self.ctx.text.clone_from(&text);
                        self.ctx.selection.clear();
                        self.ctx.line = 1;
                        self.ctx.col = 1;
                        self.documents.push((text, language));
                    }
                    PluginEffect::Notify(text) => self.notes.push(text),
                    PluginEffect::CopyText(text) => self.copied.push(text),
                    PluginEffect::ShowView(key) => self.shown.push(key),
                    PluginEffect::SaveFile => {
                        if let Some(path) = &self.ctx.file_path {
                            std::fs::write(path, &self.ctx.text).unwrap();
                        }
                    }
                    PluginEffect::RunCommand(id) => {
                        follow.extend(self.host.run_command(&id, &self.ctx.clone()));
                    }
                    PluginEffect::RunCommandWith { id, arg } => {
                        follow.extend(self.host.run_command_with(&id, arg, &self.ctx.clone()));
                    }
                    PluginEffect::FilesChanged | PluginEffect::RequestPermission(_) => {}
                }
            }
            queue = follow;
        }
    }

    /// 選択範囲(なければカーソル位置)を置き換える。
    fn replace_selection(&mut self, replacement: &str) {
        if !self.ctx.selection.is_empty() {
            let selected = self.ctx.selection.clone();
            self.ctx.text = self.ctx.text.replacen(&selected, replacement, 1);
        } else {
            let offset = line_col_offset(&self.ctx.text, self.ctx.line, self.ctx.col);
            self.ctx.text.insert_str(offset, replacement);
        }
        self.ctx.selection.clear();
    }

    /// コマンドを実行する。`command` は短い ID(`id` を省いた `plugin.<id>.<command>`)。
    pub fn run(&mut self, plugin: &str, command: &str) {
        self.run_with(plugin, command, Value::Null);
    }

    pub fn run_with(&mut self, plugin: &str, command: &str, arg: Value) {
        let id = format!("plugin.{plugin}.{command}");
        let effects = self.host.run_command_with(&id, arg, &self.ctx.clone());
        self.apply(effects);
    }

    /// 1 つぶんの届いたものを処理する。何もなければ false。
    pub fn step(&mut self) -> bool {
        match self.host.next_delivery() {
            Some(delivery) => {
                let effects = self.host.deliver(delivery, &self.ctx.clone());
                self.apply(effects);
                true
            }
            None => false,
        }
    }

    /// 非同期の処理(タイマー・検索・プロセス・通信)がなくなるまで、結果を処理する。
    pub fn settle(&mut self) {
        let end = Instant::now() + WAIT;
        loop {
            while self.step() {}
            if self.host.services.borrow().tasks.running() == 0 {
                // 完了の通知が残っていないか、もう一度確かめる。
                if !self.step() {
                    return;
                }
            }
            assert!(Instant::now() < end, "時間切れ。ログ: {:?}", self.host.log_lines());
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// `done` が真になるまで処理する(外部プロセス型は、終わりが分からないのでこちらを使う)。
    pub fn until(&mut self, what: &str, mut done: impl FnMut(&mut Bench) -> bool) {
        let end = Instant::now() + WAIT;
        while !done(self) {
            if !self.step() {
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(
                Instant::now() < end,
                "時間切れ({what})\n通知: {:?}\nログ: {:?}\n効果: {:?}",
                self.notes,
                self.host.log_lines(),
                self.effects.iter().rev().take(5).collect::<Vec<_>>()
            );
        }
    }

    pub fn run_and_settle(&mut self, plugin: &str, command: &str) {
        self.run(plugin, command);
        self.settle();
    }

    // ---- 画面 ----

    pub fn view_key(&self, plugin: &str, view: &str) -> u64 {
        self.host
            .views()
            .iter()
            .find(|v| v.plugin == plugin && v.spec.id == view)
            .unwrap_or_else(|| panic!("画面 {plugin}/{view} がない"))
            .key
    }

    /// サイドバーの画面を初めて開いたときの通知を届ける。
    pub fn open_view(&mut self, plugin: &str, view: &str) {
        let key = self.view_key(plugin, view);
        if let Some(event) = self.host.open_view(key) {
            let effects = self.host.ui_event(event, &self.ctx.clone());
            self.apply(effects);
        }
    }

    /// 画面の中身(部品の定義)を JSON にしたもの。
    pub fn view_json(&self, plugin: &str, view: &str) -> Value {
        serde_json::to_value(&*self.host.view_state(plugin, view).widgets).unwrap()
    }

    /// 画面の中の文字を 1 つの文字列にしたもの(`contains` で確かめる)。
    pub fn view_text(&self, plugin: &str, view: &str) -> String {
        let mut out = String::new();
        collect_strings(&self.view_json(plugin, view), &mut out);
        out
    }

    /// 画面の部品を、`id` か、ボタンの文字で探す。
    pub fn widget(&self, plugin: &str, view: &str, key: &str) -> Value {
        find_widget(&self.view_json(plugin, view), key)
            .unwrap_or_else(|| panic!("部品 {key} がない: {}", self.view_text(plugin, view)))
    }

    /// 部品を操作する。実際の画面と同じく、部品の `command` と `arg` が付いた通知を送る。
    pub fn interact(&mut self, plugin: &str, view: &str, key: &str, kind: UiEventKind, value: Value) {
        let widget = self.widget(plugin, view, key);
        // 入力欄は、打っている途中(change)ではコマンドを実行しない。実際の画面と同じにする。
        let typing = widget["type"] == "input" && kind == UiEventKind::Change;
        let command = widget["command"].as_str().filter(|_| !typing).map(|c| {
            if c.starts_with("plugin.") { c.to_owned() } else { format!("plugin.{plugin}.{c}") }
        });
        let id = widget["id"].as_str().unwrap_or("").to_owned();
        let event = UiEvent { plugin: plugin.to_owned(), view: view.to_owned(), widget: id, kind, value, command, arg: widget["arg"].clone() };
        let effects = self.host.ui_event(event, &self.ctx.clone());
        self.apply(effects);
    }

    pub fn click(&mut self, plugin: &str, view: &str, key: &str) {
        self.interact(plugin, view, key, UiEventKind::Click, Value::Null);
    }

    // ---- ダイアログ ----

    pub fn dialog(&self) -> DialogRequest {
        self.host.front_dialog().expect("ダイアログが出ているはず").request
    }

    /// ダイアログが出るまで待つ。
    pub fn wait_dialog(&mut self) -> DialogRequest {
        self.until("ダイアログ", |b| b.host.has_dialog());
        self.dialog()
    }

    /// 一番前のダイアログに答える。
    pub fn answer(&mut self, answer: Value) {
        assert!(self.host.has_dialog(), "ダイアログがない");
        self.host.answer_dialog(answer);
    }

    // ---- 確認 ----

    pub fn status(&self) -> Vec<String> {
        self.host.status_items()
    }

    pub fn note_has(&self, text: &str) -> bool {
        self.notes.iter().any(|n| n.contains(text))
    }
}

impl Drop for Bench {
    fn drop(&mut self) {
        self.host.shutdown();
        for _ in 0..100 {
            if std::fs::remove_dir_all(&self.root).is_ok() || !self.root.exists() {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

fn line_col_offset(text: &str, line: usize, col: usize) -> usize {
    let mut offset = 0;
    for (i, l) in text.split('\n').enumerate() {
        if i + 1 == line {
            return offset + l.char_indices().nth(col.saturating_sub(1)).map_or(l.len(), |(b, _)| b);
        }
        offset += l.len() + 1;
    }
    text.len()
}

fn collect_strings(value: &Value, out: &mut String) {
    match value {
        Value::String(s) => {
            out.push_str(s);
            out.push('\n');
        }
        Value::Array(items) => items.iter().for_each(|i| collect_strings(i, out)),
        Value::Object(map) => map.values().for_each(|v| collect_strings(v, out)),
        _ => {}
    }
}

/// `id` が一致する部品を探す。見つからなければ、ボタンの文字が一致するもの。
fn find_widget(value: &Value, key: &str) -> Option<Value> {
    fn walk<'a>(value: &'a Value, matches: &dyn Fn(&Value) -> bool, found: &mut Option<&'a Value>) {
        match value {
            Value::Object(map) => {
                if map.contains_key("type") && matches(value) && found.is_none() {
                    *found = Some(value);
                }
                map.values().for_each(|v| walk(v, matches, found));
            }
            Value::Array(items) => items.iter().for_each(|i| walk(i, matches, found)),
            _ => {}
        }
    }
    let mut found = None;
    walk(value, &|w| w["id"].as_str() == Some(key), &mut found);
    if found.is_none() {
        walk(value, &|w| w["type"] == "button" && w["text"].as_str() == Some(key), &mut found);
    }
    found.cloned()
}


/// この PC の中だけで動く小さな HTTP サーバー。`handler` は要求の全文を受け取り、(状態, Content-Type, 本文) を返す。
/// 受け取った要求の全文は `requests` に入る。
pub(super) struct Server {
    pub port: u16,
    pub requests: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl Server {
    pub fn start(handler: impl Fn(&str) -> (String, String, Vec<u8>) + Send + 'static) -> Self {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let requests = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (seen, halt) = (requests.clone(), stop.clone());
        std::thread::spawn(move || {
            while !halt.load(Ordering::SeqCst) {
                let Ok((mut stream, _)) = listener.accept() else {
                    std::thread::sleep(Duration::from_millis(5));
                    continue;
                };
                stream.set_nonblocking(false).unwrap();
                stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
                let mut request = Vec::new();
                let mut buffer = [0; 4096];
                let mut expected = None;
                loop {
                    let n = stream.read(&mut buffer).unwrap_or(0);
                    request.extend_from_slice(&buffer[..n]);
                    let text = String::from_utf8_lossy(&request).into_owned();
                    if let Some(end) = text.find("\r\n\r\n") {
                        let length = text[..end]
                            .lines()
                            .find_map(|l| {
                                l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse().unwrap_or(0))
                            })
                            .unwrap_or(0);
                        expected.get_or_insert(end + 4 + length);
                    }
                    if n == 0 || expected.is_some_and(|e| request.len() >= e) {
                        break;
                    }
                }
                let text = String::from_utf8_lossy(&request).into_owned();
                let (status, content_type, body) = handler(&text);
                seen.lock().unwrap().push(text);
                let head = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nX-Test: yes\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(&body);
            }
        });
        Self { port, requests, stop }
    }

    pub fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }

    pub fn last_request(&self) -> String {
        self.requests.lock().unwrap().last().cloned().unwrap_or_default()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

// ---- 全体の確認 ----------------------------------------------------------------

#[test]
fn every_bundled_plugin_loads_and_never_runs_before_approval() {
    if bundled_ids().is_empty() {
        eprintln!("同梱のプラグインがない(plugins フォルダーが空)ので飛ばします");
        return;
    }
    let ids = bundled_ids();
    assert!(ids.len() >= 12, "{ids:?}");
    let refs: Vec<&str> = ids.iter().map(String::as_str).collect();
    let bench = Bench::new(&refs);
    assert_eq!(bench.host.plugins.len(), ids.len());
    assert!(bench.host.log_lines().is_empty(), "{:?}", bench.host.log_lines());
    for plugin in &bench.host.plugins {
        assert_eq!(plugin.error, None, "{}", plugin.folder);
        let manifest = plugin.manifest.as_ref().unwrap();
        let needs = !manifest.permissions.is_empty();
        // 権限を宣言したものは許可されるまで動かない(同梱でも自動では許可しない)。
        assert_eq!(plugin.awaiting_approval(), needs, "{}", plugin.id);
    }
    assert!(!bench.root.join("data/plugin-permissions.json").exists(), "テストの前に許可が保存されている");
    // 定義したキーの割り当ては、すべて実際に使える(重複や予約のために捨てられていない)。
    let bound: BTreeSet<&str> = bench.host.keybindings().iter().map(|(_, id)| id.as_str()).collect();
    let mut used_keys = BTreeSet::new();
    for id in &ids {
        let manifest = super::manifest::Manifest::load(&bundled_dir().join(id)).unwrap();
        for command in manifest.commands.iter().filter(|c| !c.keybinding.is_empty()) {
            assert!(bound.contains(format!("plugin.{id}.{}", command.id).as_str()), "{id}: {} のキーが使えません", command.id);
            assert!(used_keys.insert(command.keybinding.clone()), "同梱のプラグインどうしでキー {} が重なっています", command.keybinding);
        }
        // メニューや部品が呼ぶコマンドは、すべて定義されている。
        let commands: BTreeSet<&str> = manifest.commands.iter().map(|c| c.id.as_str()).collect();
        for menu in &manifest.contributes.menus {
            assert!(commands.contains(menu.command.as_str()), "{id}: メニューの {} がコマンドにありません", menu.command);
        }
    }
    // 許可がなければ、画面や効果は何も出ない。
    let mut bench = bench;
    for plugin in bench.host.commands().to_vec() {
        let id = plugin.id.clone();
        let name = id.split('.').nth(1).unwrap().to_owned();
        let waiting = bench.host.awaiting().iter().any(|(a, _)| *a == name);
        if waiting {
            let effects = bench.host.run_command(&id, &bench.ctx.clone());
            assert!(
                matches!(effects.as_slice(), [PluginEffect::RequestPermission(p)] if *p == name),
                "{id}: {effects:?}"
            );
        }
    }
}

#[test]
fn every_bundled_plugin_has_a_driver_test() {
    if bundled_ids().is_empty() {
        eprintln!("同梱のプラグインがない(plugins フォルダーが空)ので飛ばします");
        return;
    }
    // 新しい同梱プラグインを足したら、ここに名前を足し、plugins_a / plugins_b に試験を書くこと。
    const DRIVEN: &[&str] = &[
        "file-stats",
        "file-templates",
        "format-tools",
        "git-log",
        "http-client",
        "insert-datetime",
        "js-markdown-tools",
        "lang-env",
        "monokai-theme",
        "py-outline",
        "text-tools",
        "todo-list",
        "word-count",
    ];
    assert_eq!(bundled_ids(), DRIVEN, "同梱のプラグインと、試験のあるプラグインが食い違っています");
}

#[test]
fn bundled_manifests_declare_only_what_they_use() {
    // 宣言した権限が、本当に使われている(余分な権限を求めない)。
    for id in bundled_ids() {
        let dir = bundled_dir().join(&id);
        let manifest = super::manifest::Manifest::load(&dir).unwrap();
        let mut sources = String::new();
        // 同梱の SDK(rustcode.py / rustcode.js)は、sdk フォルダーのものと同じ。
        for (file, original) in [
            ("rustcode.py", include_str!("../../../sdk/python/rustcode.py")),
            ("rustcode.js", include_str!("../../../sdk/javascript/rustcode.js")),
        ] {
            if let Ok(copy) = std::fs::read_to_string(dir.join(file)) {
                assert_eq!(copy, original, "{id}/{file} が sdk のものと違います");
            }
        }
        for entry in std::fs::read_dir(&dir).unwrap().filter_map(Result::ok) {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name != "rustcode.py" && name != "rustcode.js" && ["rhai", "py", "js"].iter().any(|e| name.ends_with(e)) {
                sources.push_str(&std::fs::read_to_string(entry.path()).unwrap());
            }
        }
        let uses: &[(&str, &[&str])] = &[
            ("workspace.read", &["workspace_read", "workspace_list", "workspace_find", "workspace_search", "workspace_stat", "workspace.read", "workspace.list", "workspace.find", "workspace.search", "workspace.stat", "workspace.exists", "read_file", "list_dir", "find_files", "search(", "stat("]),
            ("workspace.write", &["workspace_write", "workspace_mkdir", "workspace_rename", "workspace_delete", "write_file", "create_dir"]),
            ("process", &["process_exec", "process_spawn", "processes.", "process.exec", "process.spawn"]),
            ("network", &["http_get", "http_post", "http_request", "http.request", "http.get", "http.post"]),
            ("clipboard", &["clipboard_text", "set_clipboard", "clipboard."]),
            ("fs", &["fs_read", "fs_write", "fs_list", "fs.read", "fs.write"]),
        ];
        for permission in manifest.permissions.iter().map(|p| p.name()) {
            if permission == "process" && manifest.runtime == super::manifest::RuntimeKind::Process {
                continue; // 起動そのものに要る
            }
            let words = uses.iter().find(|(name, _)| *name == permission).unwrap().1;
            assert!(words.iter().any(|w| sources.contains(w)), "{id}: {permission} を宣言していますが使っていません");
        }
    }
}
