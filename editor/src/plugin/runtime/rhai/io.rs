//! ファイル・外部プログラム・ネットワーク・クリップボード・保存領域・タイマーの関数。
//!
//! どれも権限の確認と実際の処理は `api::dispatch` が行う(権限がなければ、関数がエラーになる)。
//! 時間のかかるものは **待たずに** task 番号を返し、結果は最後の引数に渡した関数
//! (`fn 名前(result)`)に届く。`result` は `#{ task, ok, value, error, done }`。
use std::rc::Rc;

use rhai::{Array, Dynamic, Engine, INT, Map};
use serde_json::{Value, json};

use super::bindings::{json_of, merge, parse, strings, text_of, to_dynamic, unsigned};
use super::{ScriptResult, Shared};
use crate::plugin::api::HostCall;

pub(super) fn register(engine: &mut Engine, shared: &Rc<Shared>) {
    tasks(engine, shared);
    storage(engine, shared);
    workspace(engine, shared);
    fs(engine, shared);
    process(engine, shared);
    network(engine, shared);
    clipboard(engine, shared);
}

fn tasks(engine: &mut Engine, shared: &Rc<Shared>) {
    // ms ミリ秒後に 1 回、callback を呼ぶ。
    bind!(engine, shared, "after", |s, ms: INT, callback: &str| -> INT {
        s.later(HostCall::TimerStart { delay_ms: unsigned(ms), repeat: false }, callback)
    });
    // ms ミリ秒ごとに callback を呼ぶ(100 ミリ秒以上)。cancel_task で止める。
    bind!(engine, shared, "every", |s, ms: INT, callback: &str| -> INT {
        s.later(HostCall::TimerStart { delay_ms: unsigned(ms), repeat: true }, callback)
    });
    // 実行中の非同期の処理(タイマー・検索・プロセス・通信)を止める。
    bind!(engine, shared, "cancel_task", |s, task: INT| -> bool {
        let stopped = s.request(HostCall::TaskCancel { task: unsigned(task) })?.as_bool().unwrap_or(false);
        if stopped {
            // 止めた処理の結果は届かないので、結果を受け取る関数の記録を片づける。
            s.forget(unsigned(task));
        }
        Ok(stopped)
    });
}

fn storage(engine: &mut Engine, shared: &Rc<Shared>) {
    // アプリを終了しても残る保存領域(`store_value` はメモリだけ)。
    bind!(engine, shared, "storage_get", |s, key: &str| -> Dynamic {
        s.request(HostCall::StorageGet { key: key.to_owned() }).map(|v| to_dynamic(&v))
    });
    bind!(engine, shared, "storage_set", |s, key: &str, value: Dynamic| -> () {
        let value = json_of(&value)?;
        s.request(HostCall::StorageSet { key: key.to_owned(), value }).map(drop)
    });
    bind!(engine, shared, "storage_remove", |s, key: &str| -> () {
        s.request(HostCall::StorageSet { key: key.to_owned(), value: Value::Null }).map(drop)
    });
    bind!(engine, shared, "storage_keys", |s| -> Array {
        let keys = s.request(HostCall::StorageKeys {})?;
        Ok(to_dynamic(&keys).try_cast::<Array>().unwrap_or_default())
    });
}

fn workspace(engine: &mut Engine, shared: &Rc<Shared>) {
    // フォルダー内の一覧。要素は #{ name, path, isDir, size }。
    bind!(engine, shared, "workspace_list", |s, path: &str, callback: &str| -> INT {
        s.later(HostCall::WorkspaceList { path: path.to_owned(), recursive: false }, callback)
    });
    bind!(engine, shared, "workspace_list", |s, path: &str, recursive: bool, callback: &str| -> INT {
        s.later(HostCall::WorkspaceList { path: path.to_owned(), recursive }, callback)
    });
    // glob に合うファイルのパスの配列。
    bind!(engine, shared, "workspace_find", |s, pattern: &str, callback: &str| -> INT {
        s.later(HostCall::WorkspaceFindFiles { pattern: pattern.to_owned(), limit: None }, callback)
    });
    bind!(engine, shared, "workspace_find", |s, pattern: &str, limit: INT, callback: &str| -> INT {
        let limit = Some(unsigned(limit) as usize);
        s.later(HostCall::WorkspaceFindFiles { pattern: pattern.to_owned(), limit }, callback)
    });
    // 全文検索。要素は #{ path, line, col, endCol, text }。
    bind!(engine, shared, "workspace_search", |s, query: &str, callback: &str| -> INT {
        s.later(parse("workspace.search", json!({ "query": query }))?, callback)
    });
    // options: #{ regex, case_sensitive, include, limit }
    bind!(engine, shared, "workspace_search", |s, query: &str, options: Map, callback: &str| -> INT {
        s.later(parse("workspace.search", merge(options, json!({ "query": query }))?)?, callback)
    });
    bind!(engine, shared, "workspace_read", |s, path: &str| -> String {
        s.request(HostCall::WorkspaceReadFile { path: path.to_owned() }).map(text_of)
    });
    bind!(engine, shared, "workspace_write", |s, path: &str, text: &str| -> () {
        s.request(HostCall::WorkspaceWriteFile { path: path.to_owned(), text: text.to_owned() }).map(drop)
    });
    bind!(engine, shared, "workspace_mkdir", |s, path: &str| -> () {
        s.request(HostCall::WorkspaceCreateDir { path: path.to_owned() }).map(drop)
    });
    bind!(engine, shared, "workspace_rename", |s, from: &str, to: &str| -> () {
        s.request(HostCall::WorkspaceRename { from: from.to_owned(), to: to.to_owned() }).map(drop)
    });
    // ごみ箱に移す。
    bind!(engine, shared, "workspace_delete", |s, path: &str, callback: &str| -> INT {
        s.later(HostCall::WorkspaceDelete { path: path.to_owned(), permanent: false }, callback)
    });
    // permanent が true なら、ごみ箱を通さずに完全に削除する。
    bind!(engine, shared, "workspace_delete", |s, path: &str, permanent: bool, callback: &str| -> INT {
        s.later(HostCall::WorkspaceDelete { path: path.to_owned(), permanent }, callback)
    });
    // #{ exists, isFile, isDir, size, modifiedMs }
    bind!(engine, shared, "workspace_stat", |s, path: &str| -> Dynamic {
        s.request(HostCall::WorkspaceStat { path: path.to_owned() }).map(|v| to_dynamic(&v))
    });
}

fn fs(engine: &mut Engine, shared: &Rc<Shared>) {
    // パスは "C:\\Users\\..." のような絶対パス。
    bind!(engine, shared, "fs_read", |s, path: &str| -> String {
        s.request(HostCall::FsReadFile { path: path.to_owned() }).map(text_of)
    });
    bind!(engine, shared, "fs_write", |s, path: &str, text: &str| -> () {
        s.request(HostCall::FsWriteFile { path: path.to_owned(), text: text.to_owned() }).map(drop)
    });
    bind!(engine, shared, "fs_list", |s, path: &str, callback: &str| -> INT {
        s.later(HostCall::FsList { path: path.to_owned() }, callback)
    });
    bind!(engine, shared, "fs_stat", |s, path: &str| -> Dynamic {
        s.request(HostCall::FsStat { path: path.to_owned() }).map(|v| to_dynamic(&v))
    });
    bind!(engine, shared, "fs_mkdir", |s, path: &str| -> () {
        s.request(HostCall::FsCreateDir { path: path.to_owned() }).map(drop)
    });
    bind!(engine, shared, "fs_rename", |s, from: &str, to: &str| -> () {
        s.request(HostCall::FsRename { from: from.to_owned(), to: to.to_owned() }).map(drop)
    });
    bind!(engine, shared, "fs_delete", |s, path: &str, callback: &str| -> INT {
        s.later(HostCall::FsDelete { path: path.to_owned(), permanent: false }, callback)
    });
    bind!(engine, shared, "fs_delete", |s, path: &str, permanent: bool, callback: &str| -> INT {
        s.later(HostCall::FsDelete { path: path.to_owned(), permanent }, callback)
    });
}

fn process(engine: &mut Engine, shared: &Rc<Shared>) {
    // 終了まで待たずに、終わったら callback を呼ぶ。result.value は #{ code, stdout, stderr }。
    bind!(engine, shared, "process_exec", |s, command: Array, callback: &str| -> INT {
        let command = strings(command)?;
        s.later(parse("process.exec", json!({ "command": command }))?, callback)
    });
    // options: #{ cwd, stdin, timeout_ms }
    bind!(engine, shared, "process_exec", |s, command: Array, options: Map, callback: &str| -> INT {
        let command = strings(command)?;
        s.later(parse("process.exec", merge(options, json!({ "command": command }))?)?, callback)
    });
    // 出力が届くたびに callback を呼ぶ。result.value は #{ type: "stdout" | "stderr", data } か #{ type: "exit", code }。
    bind!(engine, shared, "process_spawn", |s, command: Array, callback: &str| -> INT {
        let command = strings(command)?;
        s.later(parse("process.spawn", json!({ "command": command }))?, callback)
    });
    bind!(engine, shared, "process_spawn", |s, command: Array, options: Map, callback: &str| -> INT {
        let command = strings(command)?;
        s.later(parse("process.spawn", merge(options, json!({ "command": command }))?)?, callback)
    });
    // process_spawn したプロセスの標準入力に送る / 入力を閉じる。
    bind!(engine, shared, "process_write", |s, task: INT, data: &str| -> () {
        s.request(HostCall::ProcessWrite { task: unsigned(task), data: data.to_owned(), close: false }).map(drop)
    });
    bind!(engine, shared, "process_close", |s, task: INT| -> () {
        s.request(HostCall::ProcessWrite { task: unsigned(task), data: String::new(), close: true }).map(drop)
    });
}

fn network(engine: &mut Engine, shared: &Rc<Shared>) {
    // result.value は #{ status, headers, body }。
    bind!(engine, shared, "http_get", |s, url: &str, callback: &str| -> INT {
        s.later(parse("http.request", json!({ "url": url }))?, callback)
    });
    bind!(engine, shared, "http_post", |s, url: &str, body: &str, callback: &str| -> INT {
        s.later(parse("http.request", json!({ "url": url, "method": "POST", "body": body }))?, callback)
    });
    // options: #{ method, url, headers: #{ ... }, body, timeout_ms }
    bind!(engine, shared, "http_request", |s, options: Map, callback: &str| -> INT {
        s.later(parse("http.request", merge(options, Value::Null)?)?, callback)
    });
}

fn clipboard(engine: &mut Engine, shared: &Rc<Shared>) {
    bind!(engine, shared, "clipboard_text", |s| -> String { s.request(HostCall::ClipboardRead {}).map(text_of) });
    bind!(engine, shared, "set_clipboard", |s, text: &str| -> () {
        s.request(HostCall::ClipboardWrite { text: text.to_owned() }).map(drop)
    });
}
