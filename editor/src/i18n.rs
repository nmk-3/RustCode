//! 表示言語(i18n)。
//!
//! 画面に出す文字列の「キー」は英語の原文そのもの。英語(`en`)は組み込みで、既定の言語。
//! ほかの言語は、プラグインの言語パック(`[[contributes.translations]]`)が `{"英語の原文": "訳文"}` の
//! JSON を足して実現する。訳がなければ原文をそのまま出す。
//!
//! 使い方(キーは文字列リテラルにする。スキャナーが `src/**/*.rs` から取り出す):
//!
//! ```ignore
//! use crate::i18n::{t, tf};
//! use crate::tr;
//! ui.label(t("Open Folder…"));
//! ui.label(tf("Saved {name}", &[("name", &file)]));
//! ui.label(tr!("Saved {name}", name = file));
//! const TITLE: &str = crate::i18n::mark("Display Language"); // const の表に置くとき。表示時に t(TITLE)。
//! ```
//!
//! - 文を継ぎ足して作らない。1 つのキーに `{name}` の穴を開ける(語順は言語で違うため)。
//! - 穴の名前は半角英数字と `_`。`{{` と `}}` は波かっこそのもの(`tf` / `tr!` のときだけ)。
//! - 複数形は、キーを 2 つに分けるか、数に依存しない言い方にする。
//! - 訳文の穴がキーの穴と合わない項目は、英語のまま出す(読み込み時に 1 回だけログに出す)。
//!
//! 状態は全体で 1 つ(スレッドをまたいで読める)。英語のときの読み出しはロックも確保もしない。
//! テストでは、スレッドごとに別の状態にして、並行して走るテストが言語を取り合わないようにする。

use std::borrow::Cow;
use std::collections::{BTreeSet, HashMap};
use std::fmt::{Display, Write as _};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

/// 組み込みの言語。キーそのものが表示になる。
pub const DEFAULT_LANGUAGE: &str = "en";
/// 設定の既定値。言語パックが入っていればそれを使い、なければ英語にする。
/// 英語に固定したいときだけ `en` を選ぶ。
pub const AUTO_LANGUAGE: &str = "auto";

/// OS の表示言語(`ja-JP` など)。分からなければ空。
fn system_locale() -> String {
    #[cfg(windows)]
    {
        unsafe extern "system" {
            fn GetUserPreferredUILanguages(flags: u32, count: *mut u32, buffer: *mut u16, len: *mut u32) -> i32;
            fn GetUserDefaultLocaleName(name: *mut u16, len: i32) -> i32;
        }
        // 表示言語(地域の形式とは別の設定)。一覧の先頭を使う。
        const MUI_LANGUAGE_NAME: u32 = 0x8;
        let mut list = [0u16; 512];
        let (mut count, mut len) = (0u32, list.len() as u32);
        // SAFETY: `len` は `list` の要素数。
        let ok = unsafe { GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &mut count, list.as_mut_ptr(), &mut len) };
        if ok != 0 && count > 0 {
            let first = list.split(|&c| c == 0).next().unwrap_or_default();
            if !first.is_empty() {
                return String::from_utf16_lossy(first);
            }
        }
        // 取れないときは、地域の形式の言語を使う。
        let mut buffer = [0u16; 85];
        // SAFETY: 長さ 85 の領域を渡す(LOCALE_NAME_MAX_LENGTH)。
        let written = unsafe { GetUserDefaultLocaleName(buffer.as_mut_ptr(), buffer.len() as i32) };
        if written > 1 {
            return String::from_utf16_lossy(&buffer[..(written as usize - 1)]);
        }
        String::new()
    }
    #[cfg(not(windows))]
    {
        std::env::var("LC_ALL").or_else(|_| std::env::var("LANG")).unwrap_or_default()
    }
}

/// 自動のとき、入っているパックから使うものを選ぶ。
/// OS の言語に合うもの(`zh-TW` なら `zh-TW`、なければ `zh` 系)を使う。合うものがなく、
/// パックが 1 つだけならそれを使う(入れたパックを優先する)。複数あって合うものがなければ英語。
fn pick_auto(tables: &[(String, Arc<Table>)], locale: &str) -> Option<(String, Arc<Table>)> {
    let locale = locale.to_ascii_lowercase().replace('_', "-");
    let locale = locale.split('.').next().unwrap_or("").to_owned();
    let primary = locale.split('-').next().unwrap_or("").to_owned();
    // 中国語は、地域より文字(簡体字・繁体字)の違いが大きい。
    let traditional = |tag: &str| {
        !tag.split('-').any(|p| p == "hans") && tag.split('-').any(|p| matches!(p, "hant" | "tw" | "hk" | "mo"))
    };
    let score = |id: &str| -> u8 {
        let id = id.to_ascii_lowercase().replace('_', "-");
        if locale.is_empty() {
            0
        } else if id == locale {
            3
        } else if locale.starts_with(&format!("{id}-")) {
            2
        } else if id.split('-').next() == Some(primary.as_str()) {
            if primary == "zh" && traditional(&id) == traditional(&locale) { 2 } else { 1 }
        } else {
            0
        }
    };
    let best = tables.iter().map(|(id, table)| (score(id), id, table)).filter(|(s, ..)| *s > 0).max_by_key(|(s, ..)| *s);
    match best {
        Some((_, id, table)) => Some((id.clone(), table.clone())),
        None if tables.len() == 1 => Some((tables[0].0.clone(), tables[0].1.clone())),
        None => None,
    }
}
/// 言語パック(JSON)の大きさの上限。
pub const MAX_PACK_BYTES: u64 = 2 * 1024 * 1024;
/// 1 つの言語パックの項目数の上限。
pub const MAX_ENTRIES: usize = 20_000;
const MAX_KEY_BYTES: usize = 2_000;
const MAX_VALUE_BYTES: usize = 8_000;
/// 言語の ID(`ja`、`zh-CN` など)の長さの上限。
pub const MAX_LANGUAGE_ID: usize = 16;
/// 言語の名前(選択に出す)の長さの上限(文字数)。
const MAX_LANGUAGE_NAME: usize = 40;
/// 1 つのパックについて、読み込みのログに残す警告の数の上限。
const MAX_WARNINGS: usize = 20;
/// 利用できる言語の数の上限。
const MAX_LANGUAGES: usize = 32;

/// 言語パックでは訳せない原文(常に英語で出す)。
/// 権限の確認、信頼の確認、データを失う操作の確認は、悪意のある言語パックが「許可する」と「許可しない」を
/// 入れ替えたり、危険な権限や操作を安全に見せたりして、利用者をだませないようにするため。
/// ロックするのは、問いの文と、権限を与える・信頼する・捨てるほうのボタン。何もしないボタン(Cancel など)は
/// 訳してよい(どんな訳でも、押して起きるのは取りやめだけ)。
/// ここの項目は、パックにあっても読み込まない。
pub const LOCKED_KEYS: &[&str] = &[
    "Allow",
    "Don't Allow",
    "Unknown",
    "Allow permissions for plugin \"{name}\"?",
    "ID: {id} · Author: {author}\nThis plugin will not run until you allow it.",
    "The permissions or the command to run have changed since you last approved this plugin.",
    "This will start the following program.",
    "Location: {path}",
    "Read files in the folder",
    "Change files in the folder",
    "Access all files on this PC",
    "Run external programs (can do anything)",
    "Network access",
    "Clipboard",
    "Can read the contents of every file in the open folder.",
    "Can create, change and delete files in the open folder. This includes files that other tools run later, such as build scripts.",
    "Can read, change and delete every file on this PC that you can access. For example, by registering a program to start automatically, it can do the same as running a program.",
    "Can run external programs, and can do anything you can do on this PC. Limits on other permissions and the protection of RustCode's settings become meaningless. Approve only if you fully trust the author.",
    "Can connect to the internet and internal networks to send and receive data. It can also send the contents of open files elsewhere.",
    "Can read and change the clipboard. Copied passwords and similar data could be read.",
    "Permissions: approved",
    "Permissions: changed (stopped)",
    "Permissions: not approved (stopped)",
    "Review Permissions",
    "Revoke approval",
    "Do you trust this folder?",
    "Trust",
    "Do you trust this repository?",
    "Trust and Run",
    "{path}\nThis operation may run the following programs specified inside the repository.\nContinue only if you trust its author.",
    "Trusting a folder lets language servers (including build scripts and macros) and git hooks and filters run without asking. Only trust folders whose authors you trust.",
    // 言語サーバーの信頼の確認(trust.rs)。
    "The language server ({server}) may run programs named in the project's build scripts, macros and settings to analyze your code. Enable it only for folders whose authors you trust.",
    "Trust and Enable",
    "Not Now",
    // プラグインのダイアログが、どのプラグインのものかと、入力の行き先。
    "Plugin: {plugin}",
    "Plugin: {plugin} (ID: {id})",
    "What you type is passed to the plugin {plugin}.",
    // 保存していない変更・外部の変更・ファイルを失う確認。
    "Do you want to save the changes to {name}?",
    "Your changes will be lost if you don't save.",
    "Don't Save",
    "You have unsaved changes. Save them before quitting?",
    "Quit Without Saving",
    "{name} was changed outside the editor. Overwrite it?",
    "Overwriting discards the outside changes. If you reload instead, you can get your edits back with Undo (Ctrl+Z).",
    "Overwrite",
    "Reload from Disk",
    "Move \"{name}\" to the Recycle Bin?",
    "All files in the folder will be moved too.",
    "Move to Recycle Bin",
    // git の、変更・ブランチ・コミットを取り消す確認。
    "Discard Changes",
    "{count} changes will be discarded.",
    "\n{count} untracked files will be moved to the Recycle Bin.",
    "\nThe current content is moved to the Recycle Bin, then restored to what git has recorded.",
    "\nUnsaved content in the editor is kept as is.",
    "Delete Branch",
    "Delete branch {name}?\nIt will not be deleted if it has unmerged commits.",
    "Undo Last Commit",
    "\"{subject}\" will be undone.\nIts changes stay staged.",
    "\n\nThis commit may already have been pushed. Undoing it will make your branch differ from the remote.",
];

/// この原文は、言語パックでは訳せない。
pub fn is_locked(key: &str) -> bool {
    LOCKED_KEYS.contains(&key)
}

/// 訳文から、見えない文字・制御文字・向きを変える文字(双方向制御)を取り除く。改行は残す。
/// 表示を偽装したり、文字列の見た目を入れ替えたりするのに使われるため。
pub fn sanitize(text: &str) -> String {
    text.chars().filter(|&c| !is_hidden(c)).collect()
}

fn is_hidden(c: char) -> bool {
    (c.is_control() && c != '\n')
        || matches!(
            c,
            '\u{ad}'
                | '\u{34f}'
                | '\u{61c}'
                | '\u{115f}'
                | '\u{1160}'
                | '\u{3164}'
                | '\u{ffa0}'
                | '\u{180e}'
                | '\u{200b}'..='\u{200f}'
                | '\u{2028}'..='\u{202e}'
                | '\u{2060}'..='\u{206f}'
                | '\u{feff}'
                | '\u{fff9}'..='\u{fffb}'
                | '\u{e0000}'..='\u{e007f}'
        )
}

/// 訳文を受け入れてよいか調べ、きれいにしたものを返す。だめなら理由を返す。
fn accept(key: &str, text: &str) -> Result<String, &'static str> {
    if is_locked(key) {
        return Err("reserved for the security prompts, always shown in English");
    }
    let text = sanitize(text);
    if text.trim().is_empty() {
        return Err("empty after removing hidden characters");
    }
    if text.len() > MAX_VALUE_BYTES.min(key.len() * 6 + 200) {
        return Err("translation is much longer than the English text");
    }
    if text.matches('\n').count() > key.matches('\n').count() {
        return Err("more line breaks than the English text");
    }
    if placeholders(key) != placeholders(&text) {
        return Err("placeholders differ from the English text");
    }
    Ok(text)
}

/// 翻訳の表。キーは英語の原文。
pub type Table = HashMap<String, String>;

/// 1 つの言語のパック(プラグインが足したもの)。
#[derive(Clone, Debug, Default)]
pub struct Pack {
    /// `ja` など。
    pub language: String,
    /// その言語での名前(「日本語」)。言語の選択に出す。
    pub name: String,
    pub table: Table,
}

/// 言語の選択に出す 1 項目。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LanguageInfo {
    pub id: String,
    pub name: String,
}

// ---------------------------------------------------------------------------------------------
// 状態
// ---------------------------------------------------------------------------------------------

struct State {
    /// 設定の `language`。パックがなくなっても、ここは変えない。
    selected: String,
    /// 利用できる言語(英語は含まない)。同じ言語の複数のパックは 1 つにまとめる。
    languages: Vec<LanguageInfo>,
    /// 実際に使う表。英語、または選んだ言語のパックがないときは None。
    active: Option<Arc<Table>>,
    /// 実際に使っている言語の ID(自動のときも、選ばれたパックの ID)。
    active_id: String,
    tables: Vec<(String, Arc<Table>)>,
}

impl State {
    const fn new() -> Self {
        Self { selected: String::new(), languages: Vec::new(), active: None, active_id: String::new(), tables: Vec::new() }
    }

    fn refresh(&mut self) {
        let wanted = normalize(&self.selected);
        let found = if wanted.eq_ignore_ascii_case(DEFAULT_LANGUAGE) {
            None
        } else if wanted.eq_ignore_ascii_case(AUTO_LANGUAGE) {
            pick_auto(&self.tables, &system_locale())
        } else {
            self.tables.iter().find(|(id, _)| id.eq_ignore_ascii_case(&wanted)).map(|(id, t)| (id.clone(), t.clone()))
        };
        match found {
            Some((id, table)) => {
                self.active_id = id;
                self.active = Some(table);
            }
            None => {
                self.active_id.clear();
                self.active = None;
            }
        }
    }
}

/// 空や不正な ID は英語にする。
fn normalize(id: &str) -> String {
    let id = id.trim();
    if valid_language_id(id) { id.to_owned() } else { DEFAULT_LANGUAGE.to_owned() }
}

/// 言語の ID として使えるか(半角英数字と `-`、`_`)。
pub fn valid_language_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_LANGUAGE_ID
        && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// 状態が変わるたびに増える。表示を作り置きしているところが、作り直すかの判断に使える。
static REVISION: AtomicU64 = AtomicU64::new(0);

pub fn revision() -> u64 {
    REVISION.load(Ordering::Relaxed)
}

#[cfg(not(test))]
mod store {
    use super::State;
    use std::sync::RwLock;
    use std::sync::atomic::{AtomicBool, Ordering};

    static STATE: RwLock<State> = RwLock::new(State::new());
    /// 英語のとき true。読み出しがロックを取らずに済む。
    static ENGLISH: AtomicBool = AtomicBool::new(true);

    pub fn is_english() -> bool {
        ENGLISH.load(Ordering::Relaxed)
    }

    pub fn read<R>(f: impl FnOnce(&State) -> R) -> R {
        match STATE.read() {
            Ok(guard) => f(&guard),
            Err(poisoned) => f(&poisoned.into_inner()),
        }
    }

    pub fn write<R>(f: impl FnOnce(&mut State) -> R) -> R {
        let mut guard = STATE.write().unwrap_or_else(|p| p.into_inner());
        let result = f(&mut guard);
        ENGLISH.store(guard.active.is_none(), Ordering::Relaxed);
        result
    }
}

#[cfg(test)]
mod store {
    use super::State;
    use std::cell::RefCell;

    thread_local! {
        static STATE: RefCell<State> = const { RefCell::new(State::new()) };
    }

    pub fn is_english() -> bool {
        STATE.with(|s| s.borrow().active.is_none())
    }

    pub fn read<R>(f: impl FnOnce(&State) -> R) -> R {
        STATE.with(|s| f(&s.borrow()))
    }

    pub fn write<R>(f: impl FnOnce(&mut State) -> R) -> R {
        STATE.with(|s| f(&mut s.borrow_mut()))
    }
}

fn bump() {
    REVISION.fetch_add(1, Ordering::Relaxed);
}

/// 表示言語を選ぶ(設定の `language`)。変わったら true。
/// 毎フレーム呼んでよい(同じなら何もしない)。パックがなくても選択は覚えておき、表示は英語になる。
pub fn set_language(id: &str) -> bool {
    let id = normalize(id);
    if store::read(|s| normalize(&s.selected) == id) {
        return false;
    }
    store::write(|s| {
        s.selected = id;
        s.refresh();
    });
    bump();
    true
}

/// 選んでいる言語の ID(パックがなくて英語で表示していても、選んでいる ID)。
pub fn language() -> String {
    store::read(|s| normalize(&s.selected))
}

/// 実際に表示している言語の ID。パックがないときは `en`。
pub fn effective_language() -> String {
    store::read(|s| {
        if s.active.is_some() { s.active_id.clone() } else { DEFAULT_LANGUAGE.to_owned() }
    })
}

/// 選べる言語。英語が先頭で、あとはパックを足した順。名前は各言語のもの。
pub fn available_languages() -> Vec<LanguageInfo> {
    let mut all = vec![LanguageInfo { id: DEFAULT_LANGUAGE.into(), name: "English".into() }];
    store::read(|s| all.extend(s.languages.iter().cloned()));
    all
}

/// 選択肢に出す言語。先頭は「自動」(入っているパックを使う)、次に英語、あとはパック。
pub fn selectable_languages() -> Vec<LanguageInfo> {
    let mut all = vec![LanguageInfo { id: AUTO_LANGUAGE.into(), name: crate::settings::auto_language_label() }];
    all.extend(available_languages());
    all
}

/// 言語パックをすべて入れ替える(プラグインを読み込み直すたびに呼ぶ)。
/// 同じ言語のパックが複数あれば、先のものを優先して項目を足し合わせる。
pub fn set_packs(packs: Vec<Pack>) {
    let mut languages: Vec<LanguageInfo> = Vec::new();
    let mut tables: Vec<(String, Table)> = Vec::new();
    for pack in packs {
        let reserved = [DEFAULT_LANGUAGE, AUTO_LANGUAGE].iter().any(|r| pack.language.eq_ignore_ascii_case(r));
        if !valid_language_id(&pack.language) || reserved {
            continue;
        }
        // 読み込みの経路によらず、ここでも同じ検査をする(ロックされた原文、見えない文字、長さ)。
        let clean: Table = pack
            .table
            .into_iter()
            .take(MAX_ENTRIES)
            .filter_map(|(key, value)| accept(&key, &value).ok().map(|v| (key, v)))
            .collect();
        match tables.iter_mut().find(|(id, _)| id.eq_ignore_ascii_case(&pack.language)) {
            Some((_, table)) => {
                for (key, value) in clean {
                    if table.len() < MAX_ENTRIES {
                        table.entry(key).or_insert(value);
                    }
                }
            }
            None if languages.len() < MAX_LANGUAGES => {
                let name: String = sanitize(&pack.name).replace('\n', " ").trim().chars().take(MAX_LANGUAGE_NAME).collect();
                let name = if name.is_empty() { pack.language.clone() } else { name };
                languages.push(LanguageInfo { id: pack.language.clone(), name });
                tables.push((pack.language, clean));
            }
            None => {}
        }
    }
    store::write(|s| {
        s.languages = languages;
        s.tables = tables.into_iter().map(|(id, table)| (id, Arc::new(table))).collect();
        s.refresh();
    });
    bump();
}

// ---------------------------------------------------------------------------------------------
// 翻訳
// ---------------------------------------------------------------------------------------------

/// 原文を、選んでいる言語の訳にする。訳がなければ原文のまま。
/// `key` は文字列リテラルにする(英語のとき、確保せずにそのまま返すため)。
pub fn t(key: &'static str) -> Cow<'static, str> {
    if store::is_english() {
        return Cow::Borrowed(key);
    }
    store::read(|s| match s.active.as_ref().and_then(|t| t.get(key)) {
        Some(text) => Cow::Owned(text.clone()),
        None => Cow::Borrowed(key),
    })
}

/// `&str` のまま使える `t`(キーが `'static` でなくてもよい)。英語のときも、確保して返す。
/// 表に入れた原文を表示するときなど、`t` が使えない場面だけに使う。
pub fn t_dyn(key: &str) -> String {
    if !store::is_english()
        && let Some(text) = store::read(|s| s.active.as_ref().and_then(|t| t.get(key)).cloned())
    {
        return text;
    }
    key.to_owned()
}

/// 何もしない印。`const` の表に原文を置くときに使う(キーの抽出が拾う)。表示するときに `t` / `t_dyn` を通す。
pub const fn mark(key: &'static str) -> &'static str {
    key
}

/// 穴(`{name}`)つきの原文を、訳して埋める。
/// 渡されなかった名前の穴は、そのまま残す。
pub fn tf(key: &'static str, args: &[(&str, &dyn Display)]) -> String {
    substitute(&t(key), args)
}

/// `t` と `tf` の短い書き方。`tr!("Open")`、`tr!("Saved {name}", name = file)`。
#[macro_export]
macro_rules! tr {
    ($key:literal) => {
        $crate::i18n::t($key)
    };
    ($key:literal, $($name:ident = $value:expr),+ $(,)?) => {
        $crate::i18n::tf($key, &[$((stringify!($name), &$value as &dyn ::std::fmt::Display)),+])
    };
}

/// `{name}` を埋める。`{{` と `}}` は波かっこそのもの。
pub fn substitute(template: &str, args: &[(&str, &dyn Display)]) -> String {
    let mut out = String::with_capacity(template.len() + 16);
    let mut rest = template;
    while let Some(at) = rest.find(['{', '}']) {
        out.push_str(&rest[..at]);
        let tail = &rest[at..];
        if tail.starts_with("{{") || tail.starts_with("}}") {
            out.push_str(&tail[..1]);
            rest = &tail[2..];
            continue;
        }
        if let Some(inner) = tail.strip_prefix('{')
            && let Some(end) = inner.find('}')
            && is_name(&inner[..end])
        {
            let name = &inner[..end];
            match args.iter().find(|(n, _)| *n == name) {
                Some((_, value)) => {
                    let _ = write!(out, "{value}");
                }
                None => out.push_str(&tail[..end + 2]),
            }
            rest = &inner[end + 1..];
            continue;
        }
        out.push_str(&tail[..1]);
        rest = &tail[1..];
    }
    out.push_str(rest);
    out
}

fn is_name(text: &str) -> bool {
    !text.is_empty() && text.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// 文中の穴の名前(重複なし、並べ替え済み)。`{{` `}}` は数えない。
pub fn placeholders(text: &str) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    let mut rest = text;
    while let Some(at) = rest.find(['{', '}']) {
        let tail = &rest[at..];
        if tail.starts_with("{{") || tail.starts_with("}}") {
            rest = &tail[2..];
            continue;
        }
        if let Some(inner) = tail.strip_prefix('{')
            && let Some(end) = inner.find('}')
            && is_name(&inner[..end])
        {
            names.insert(inner[..end].to_owned());
            rest = &inner[end + 1..];
            continue;
        }
        rest = &tail[1..];
    }
    names
}

// ---------------------------------------------------------------------------------------------
// 言語パックの読み込みと点検
// ---------------------------------------------------------------------------------------------

/// 言語パックの JSON を読む。`{"原文": "訳文"}` の平らな表。
/// `//` で始まるキー(コメント)、文字列でない値、空の訳、大きすぎる項目は読み飛ばす。
/// 訳文の穴が原文と合わない項目も外し、その旨を `warnings` に足す。壊れた JSON は `Err`。
pub fn parse_pack(json: &str, label: &str, warnings: &mut Vec<String>) -> Result<Table, String> {
    let value: serde_json::Value =
        serde_json::from_str(json.trim_start_matches('\u{feff}')).map_err(|e| format!("{label}: not valid JSON: {e}"))?;
    let serde_json::Value::Object(map) = value else {
        return Err(format!("{label}: the top level must be a JSON object"));
    };
    let mut table = Table::new();
    let mut rejected = 0usize;
    let mut warn = |warnings: &mut Vec<String>, message: String| {
        rejected += 1;
        if rejected <= MAX_WARNINGS {
            warnings.push(message);
        }
    };
    for (key, value) in map {
        let serde_json::Value::String(text) = value else { continue };
        if key.starts_with("//") || text.trim().is_empty() {
            continue;
        }
        if key.len() > MAX_KEY_BYTES || text.len() > MAX_VALUE_BYTES {
            warn(warnings, format!("{label}: entry too long, ignored: {}", short(&key)));
            continue;
        }
        if table.len() >= MAX_ENTRIES {
            warn(warnings, format!("{label}: more than {MAX_ENTRIES} entries, the rest are ignored"));
            break;
        }
        match accept(&key, &text) {
            Ok(text) => {
                table.insert(key, text);
            }
            Err(reason) => warn(warnings, format!("{label}: {reason}, using English: {}", short(&key))),
        }
    }
    if rejected > MAX_WARNINGS {
        warnings.push(format!("{label}: {} more entries were ignored", rejected - MAX_WARNINGS));
    }
    Ok(table)
}

fn short(text: &str) -> String {
    let text = sanitize(text).replace('\n', " ");
    let mut shown: String = text.chars().take(60).collect();
    if shown.len() < text.len() {
        shown.push('…');
    }
    format!("\"{shown}\"")
}

/// `audit` の結果。
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Audit {
    /// 原文にあって、パックにない。
    pub missing: Vec<String>,
    /// パックにあって、原文(コードのキー)にない。
    pub extra: Vec<String>,
    /// 穴の名前が原文と合わない(読み込むと英語に戻される)。
    pub placeholder_mismatch: Vec<String>,
    /// JSON が読めないときの理由。
    pub invalid: Option<String>,
}

impl Audit {
    /// 欠けも余りも食い違いもない。
    pub fn is_clean(&self) -> bool {
        self.missing.is_empty() && self.extra.is_empty() && self.placeholder_mismatch.is_empty() && self.invalid.is_none()
    }
}

/// 言語パックの JSON を、コードのキー一覧と突き合わせる(パックの作者向け)。
/// 読み込みと同じ規則で、`//` のキーと文字列でない値は無視する。
pub fn audit<K: AsRef<str>>(pack_json: &str, keys: &[K]) -> Audit {
    let mut result = Audit::default();
    let value: serde_json::Value = match serde_json::from_str(pack_json.trim_start_matches('\u{feff}')) {
        Ok(v) => v,
        Err(e) => {
            result.invalid = Some(format!("not valid JSON: {e}"));
            return result;
        }
    };
    let serde_json::Value::Object(map) = value else {
        result.invalid = Some("the top level must be a JSON object".into());
        return result;
    };
    let entries: Vec<(&String, &str)> = map
        .iter()
        .filter(|(k, _)| !k.starts_with("//"))
        .filter_map(|(k, v)| v.as_str().map(|s| (k, s)))
        .filter(|(_, s)| !s.trim().is_empty())
        .collect();
    let known: BTreeSet<&str> = keys.iter().map(AsRef::as_ref).collect();
    for (key, text) in &entries {
        if is_locked(key) {
            // 訳せない原文。読み込まれないので、パックに入れない。
            result.extra.push((*key).clone());
        } else if !known.contains(key.as_str()) {
            result.extra.push((*key).clone());
        } else if placeholders(key) != placeholders(text) {
            result.placeholder_mismatch.push((*key).clone());
        }
    }
    let present: BTreeSet<&str> = entries.iter().map(|(k, _)| k.as_str()).collect();
    result.missing = known.iter().filter(|k| !present.contains(*k) && !is_locked(k)).map(|k| (*k).to_owned()).collect();
    result.extra.sort();
    result.placeholder_mismatch.sort();
    result
}

#[cfg(test)]
#[path = "i18n_tests.rs"]
pub(crate) mod tests;
