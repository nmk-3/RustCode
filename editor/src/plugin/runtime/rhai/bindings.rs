//! スクリプトに公開する関数(担当: host API)。
//!
//! アプリへの依頼は、すべて `Shared::request` / `Shared::later` で `api::dispatch` に渡す。
//! ファイル・ネットワーク・プロセスに直接触る関数は、ここには書かない。
use std::rc::Rc;

use rhai::{Array, Dynamic, Engine, EvalContext, Expression, INT, ImmutableString, Map};
use serde_json::{Value, json};

use super::convert::{from_json, to_json};
use super::{MAX_STRING, ScriptResult, Shared, fail};
use crate::plugin::api::HostCall;
use crate::plugin::contrib::{self, PickItem};
use crate::plugin::datetime;
use crate::plugin::log::push_plugin_log;

const MAX_STORE_KEYS: usize = 256;
const MAX_STORE_BYTES: usize = 32 * 1024 * 1024;

/// スクリプトの値を JSON にする。
pub(super) fn json_of(value: &Dynamic) -> ScriptResult<Value> {
    let mut budget = contrib::MAX_VIEW_BYTES * 2;
    to_json(value, 0, &mut budget).or_else(fail)
}

/// 呼び出しをまたいで保持する値を調べ、おおよそのバイト数を返す。
/// 深すぎる入れ子は、後で複製や破棄をするときにスタックがあふれてアプリごと落ちる。
fn measure(value: &Dynamic, depth: usize) -> ScriptResult<usize> {
    if depth > super::convert::MAX_VALUE_DEPTH {
        return fail(crate::tr!("Saved values can be nested up to 32 levels"));
    }
    if value.is::<rhai::FnPtr>() {
        return fail(crate::tr!("Functions cannot be saved"));
    }
    let mut size = std::mem::size_of::<Dynamic>();
    if let Ok(array) = value.as_array_ref() {
        for item in array.iter() {
            size += measure(item, depth + 1)?;
        }
    } else if let Ok(map) = value.as_map_ref() {
        for (key, item) in map.iter() {
            size += key.len() + measure(item, depth + 1)?;
        }
    } else if let Ok(text) = value.as_immutable_string_ref() {
        size += text.len();
    } else if let Ok(blob) = value.as_blob_ref() {
        size += blob.len();
    }
    Ok(size)
}

pub(super) fn text_of(value: Value) -> String {
    match value {
        Value::String(text) => text,
        _ => String::new(),
    }
}

pub(super) fn to_dynamic(value: &Value) -> Dynamic {
    from_json(value)
}

/// 負の数は 0 にする。
pub(super) fn unsigned(n: INT) -> u64 {
    u64::try_from(n).unwrap_or(0)
}

/// `snake_case` を `camelCase` にする(スクリプトでは `timeout_ms` と書ける)。
fn camel_case(key: &str) -> String {
    let mut out = String::with_capacity(key.len());
    let mut upper = false;
    for c in key.chars() {
        if c == '_' {
            upper = !out.is_empty();
        } else if upper {
            out.extend(c.to_uppercase());
            upper = false;
        } else {
            out.push(c);
        }
    }
    out
}

/// オブジェクトのキーを `camelCase` にする。`deep` なら中身も。
pub(super) fn camelize(value: Value, deep: bool) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.into_iter().map(|(k, v)| (camel_case(&k), if deep { camelize(v, true) } else { v })).collect(),
        ),
        Value::Array(items) if deep => Value::Array(items.into_iter().map(|v| camelize(v, true)).collect()),
        other => other,
    }
}

/// 設定のマップ(`#{ cwd: "..", timeout_ms: 1000 }` など)に、位置引数を足して依頼の引数にする。
pub(super) fn merge(options: Map, extra: Value) -> ScriptResult<Value> {
    let Value::Object(mut params) = camelize(json_of(&Dynamic::from(options))?, false) else {
        return fail(crate::tr!("Specify the settings as a map"));
    };
    if let Value::Object(extra) = extra {
        params.extend(extra);
    }
    Ok(Value::Object(params))
}

/// JSON の形で作った依頼の引数から、依頼にする。
pub(super) fn parse(method: &str, params: Value) -> ScriptResult<HostCall> {
    HostCall::parse(method, params).or_else(|e| fail(e.message))
}

/// 文字列の配列。
pub(super) fn strings(items: Array) -> ScriptResult<Vec<String>> {
    serde_json::from_value(json_of(&Dynamic::from(items))?).or_else(|_| fail(crate::tr!("Specify an array of strings")))
}

pub(super) fn register(engine: &mut Engine, shared: &Rc<Shared>) -> Result<(), String> {
    let id = shared.info.id.clone();
    let s = shared.clone();
    engine.on_print(move |text| push_plugin_log(&s.log, &id, text));
    let (s, id) = (shared.clone(), shared.info.id.clone());
    engine.on_debug(move |text, _, pos| push_plugin_log(&s.log, &id, &format!("debug ({pos}): {text}")));
    let s = shared.clone();
    engine.register_fn("log", move |message: &str| -> ScriptResult<()> {
        s.request(HostCall::Log { message: message.to_owned() }).map(drop)
    });

    editor(engine, shared)?;
    window(engine, shared);
    values(engine, shared);
    helpers(engine);
    super::io::register(engine, shared);
    super::text::register(engine);
    Ok(())
}

fn editor(engine: &mut Engine, shared: &Rc<Shared>) -> Result<(), String> {
    // ---- 読み取り ----
    for (name, call) in [("get_text", HostCall::EditorGetText {}), ("selection", HostCall::EditorGetSelection {})] {
        let s = shared.clone();
        engine.register_fn(name, move || -> ScriptResult<String> { s.request(call.clone()).map(text_of) });
    }
    for (name, key) in [("cursor_line", "line"), ("cursor_col", "col")] {
        let s = shared.clone();
        engine.register_fn(name, move || -> ScriptResult<INT> {
            s.with_call(|c| {
                let (line, col) = c.line_col();
                Ok(if key == "line" { line } else { col } as INT)
            })
        });
    }
    let s = shared.clone();
    engine.register_fn("file_path", move || {
        s.with_call(|c| Ok(c.file_path.as_ref().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default()))
    });
    let s = shared.clone();
    engine.register_fn("file_name", move || {
        s.with_call(|c| {
            let name = c.file_path.as_ref().and_then(|p| p.file_name());
            Ok(name.map(|n| n.to_string_lossy().into_owned()).unwrap_or_default())
        })
    });
    let s = shared.clone();
    engine.register_fn("language", move || s.with_call(|c| Ok(c.language.clone())));
    let s = shared.clone();
    engine.register_fn("workspace_root", move || -> ScriptResult<String> {
        s.request(HostCall::WorkspaceRoot {}).map(text_of)
    });

    // ---- 操作 ----
    let s = shared.clone();
    engine.register_fn("set_text", move |text: &str| -> ScriptResult<()> {
        s.request(HostCall::EditorSetText { text: text.to_owned(), path: None }).map(drop)
    });
    for name in ["replace_selection", "insert"] {
        let s = shared.clone();
        engine.register_fn(name, move |text: &str| -> ScriptResult<()> {
            s.request(HostCall::EditorReplaceSelection { text: text.to_owned(), path: None }).map(drop)
        });
    }
    // goto は Rhai の予約語なので、独自構文として登録する。
    let s = shared.clone();
    engine
        .register_custom_syntax(
            ["goto", "(", "$expr$", ",", "$expr$", ")"],
            false,
            move |context: &mut EvalContext, inputs: &[Expression]| {
                let mut number = |i: usize| -> ScriptResult<usize> {
                    match context.eval_expression_tree(&inputs[i])?.as_int() {
                        Ok(n) => Ok(usize::try_from(n).unwrap_or(1)),
                        Err(_) => fail(crate::tr!("goto(line, col) needs integers")),
                    }
                };
                let (line, col) = (number(0)?, number(1)?);
                s.request(HostCall::EditorGoto { line, col })?;
                Ok(Dynamic::UNIT)
            },
        )
        .map_err(|e| e.to_string())?;
    let s = shared.clone();
    engine.register_fn("new_document", move |text: &str| -> ScriptResult<()> {
        s.request(HostCall::EditorNewDocument { text: text.to_owned(), language: None }).map(drop)
    });
    let s = shared.clone();
    engine.register_fn("new_document", move |text: &str, language: &str| -> ScriptResult<()> {
        s.request(HostCall::EditorNewDocument { text: text.to_owned(), language: Some(language.to_owned()) }).map(drop)
    });
    let s = shared.clone();
    engine.register_fn("open_file", move |path: &str| -> ScriptResult<()> {
        s.request(HostCall::EditorOpen { path: path.to_owned() }).map(drop)
    });
    // 2 つ目の引数は「表示中のファイルがこのパスのときだけ」編集する、という確認(非同期の結果で使う)。
    let s = shared.clone();
    engine.register_fn("set_text", move |text: &str, path: &str| -> ScriptResult<()> {
        s.request(HostCall::EditorSetText { text: text.to_owned(), path: Some(path.to_owned()) }).map(drop)
    });
    for name in ["replace_selection", "insert"] {
        let s = shared.clone();
        engine.register_fn(name, move |text: &str, path: &str| -> ScriptResult<()> {
            let call = HostCall::EditorReplaceSelection { text: text.to_owned(), path: Some(path.to_owned()) };
            s.request(call).map(drop)
        });
    }
    bind!(engine, shared, "editor_state", |s| -> Dynamic { s.request(HostCall::EditorGet {}).map(|v| to_dynamic(&v)) });

    // ---- 本文の飾り・指摘・補完候補 ----
    for (name, method, key) in [
        ("set_decorations", "editor.setDecorations", "decorations"),
        ("set_diagnostics", "editor.setDiagnostics", "diagnostics"),
    ] {
        let s = shared.clone();
        engine.register_fn(name, move |items: Array| -> ScriptResult<()> {
            let items = camelize(json_of(&Dynamic::from(items))?, true);
            s.request(parse(method, json!({ key: items }))?).map(drop)
        });
        let s = shared.clone();
        engine.register_fn(name, move |path: &str, items: Array| -> ScriptResult<()> {
            let items = camelize(json_of(&Dynamic::from(items))?, true);
            s.request(parse(method, json!({ "path": path, key: items }))?).map(drop)
        });
    }
    // 候補は #{ label, insert, detail } か、文字列だけ。
    bind!(engine, shared, "set_completions", |s, language: &str, items: Array| -> () {
        let items = match camelize(json_of(&Dynamic::from(items))?, true) {
            Value::Array(items) => items
                .into_iter()
                .map(|item| match item {
                    Value::String(label) => json!({ "label": label }),
                    other => other,
                })
                .collect(),
            other => other,
        };
        s.request(parse("languages.setCompletions", json!({ "language": language, "items": items }))?).map(drop)
    });
    Ok(())
}

fn window(engine: &mut Engine, shared: &Rc<Shared>) {
    let s = shared.clone();
    engine.register_fn("notify", move |message: &str| -> ScriptResult<()> {
        s.request(HostCall::Notify { message: message.to_owned() }).map(drop)
    });
    let s = shared.clone();
    engine.register_fn("run_command", move |command: &str| -> ScriptResult<()> {
        s.request(HostCall::CommandRun { command: command.to_owned(), arg: Value::Null }).map(drop)
    });
    // 2 つ目の引数は、コマンドの `command_arg()` で読める。
    let s = shared.clone();
    engine.register_fn("run_command", move |command: &str, arg: Dynamic| -> ScriptResult<()> {
        let arg = json_of(&arg)?;
        s.request(HostCall::CommandRun { command: command.to_owned(), arg }).map(drop)
    });

    // ---- ステータスバー ----
    let s = shared.clone();
    engine.register_fn("set_status", move |text: &str| -> ScriptResult<()> {
        let call =
            HostCall::SetStatus { id: String::new(), text: text.to_owned(), tooltip: String::new(), command: None };
        s.request(call).map(drop)
    });
    // 区画の id を付けると、1 つのプラグインで複数の区画を出せる。
    bind!(engine, shared, "set_status", |s, id: &str, text: &str| -> () {
        let call = HostCall::SetStatus { id: id.to_owned(), text: text.to_owned(), tooltip: String::new(), command: None };
        s.request(call).map(drop)
    });
    // #{ id, text, tooltip, command }。command を付けると、押したときにそのコマンドを実行する。
    bind!(engine, shared, "set_status", |s, options: Map| -> () {
        s.request(parse("window.setStatus", merge(options, Value::Null)?)?).map(drop)
    });

    // ---- パネルと画面 ----
    let s = shared.clone();
    engine.register_fn("set_panel", move |items: Array| -> ScriptResult<()> {
        let widgets = json_of(&Dynamic::from(items))?;
        s.request(HostCall::SetPanel { widgets }).map(drop)
    });
    let s = shared.clone();
    engine.register_fn("set_view", move |view: &str, items: Array| -> ScriptResult<()> {
        let widgets = json_of(&Dynamic::from(items))?;
        s.request(HostCall::SetView { view: view.to_owned(), widgets }).map(drop)
    });
    bind!(engine, shared, "show_view", |s, view: &str| -> () {
        s.request(HostCall::ShowView { view: view.to_owned() }).map(drop)
    });

    // ---- ダイアログ(結果は最後の引数の関数に届く。値は result.value)----
    for with_title in [false, true] {
        let s = shared.clone();
        let pick = move |title: &str, items: Array, callback: &str| -> ScriptResult<INT> {
            let items: Vec<PickItem> = serde_json::from_value(json_of(&Dynamic::from(items))?)
                .or_else(|e| fail(crate::tr!("Invalid quick_pick items: {error}", error = e)))?;
            let call = HostCall::QuickPick {
                title: title.to_owned(),
                placeholder: String::new(),
                items,
                multiple: false,
            };
            s.later(call, callback)
        };
        if with_title {
            engine.register_fn("quick_pick", move |title: &str, items: Array, callback: &str| {
                pick(title, items, callback)
            });
        } else {
            engine.register_fn("quick_pick", move |items: Array, callback: &str| pick("", items, callback));
        }
    }
    // #{ title, placeholder, items, multiple }。multiple なら、選んだ値の配列が届く。
    bind!(engine, shared, "quick_pick", |s, options: Map, callback: &str| -> INT {
        s.later(parse("window.quickPick", merge(options, Value::Null)?)?, callback)
    });
    bind!(engine, shared, "input_box", |s, prompt: &str, callback: &str| -> INT {
        let call = parse("window.inputBox", json!({ "prompt": prompt }))?;
        s.later(call, callback)
    });
    bind!(engine, shared, "input_box", |s, prompt: &str, value: &str, callback: &str| -> INT {
        let call = parse("window.inputBox", json!({ "prompt": prompt, "value": value }))?;
        s.later(call, callback)
    });
    // #{ title, prompt, value, placeholder, password }
    bind!(engine, shared, "input_box", |s, options: Map, callback: &str| -> INT {
        s.later(parse("window.inputBox", merge(options, Value::Null)?)?, callback)
    });
    bind!(engine, shared, "confirm", |s, message: &str, callback: &str| -> INT {
        s.later(parse("window.confirm", json!({ "message": message }))?, callback)
    });
    bind!(engine, shared, "confirm", |s, message: &str, buttons: Array, callback: &str| -> INT {
        let buttons = strings(buttons)?;
        s.later(parse("window.confirm", json!({ "message": message, "buttons": buttons }))?, callback)
    });
    // #{ title, message, buttons }。押したボタンの文字列が届く。
    bind!(engine, shared, "confirm", |s, options: Map, callback: &str| -> INT {
        s.later(parse("window.confirm", merge(options, Value::Null)?)?, callback)
    });
}

fn values(engine: &mut Engine, shared: &Rc<Shared>) {
    let s = shared.clone();
    engine.register_fn("load_value", move |key: &str| -> Dynamic {
        s.state.borrow().memory.get(key).cloned().unwrap_or_default()
    });
    let s = shared.clone();
    engine.register_fn("store_value", move |key: &str, value: Dynamic| -> ScriptResult<()> {
        let value = value.flatten();
        let mut state = s.state.borrow_mut();
        if value.is_unit() {
            state.memory.remove(key);
        } else if state.memory.len() >= MAX_STORE_KEYS && !state.memory.contains_key(key) {
            return fail(crate::tr!("store_value can save up to {max} keys", max = MAX_STORE_KEYS));
        } else {
            let mut total = key.len() + measure(&value, 0)?;
            for (other, kept) in state.memory.iter().filter(|(other, _)| *other != key) {
                total += other.len() + measure(kept, 0)?;
            }
            if total > MAX_STORE_BYTES {
                return fail(crate::tr!("This exceeds the size store_value can save (32 MB in total)"));
            }
            state.memory.insert(key.to_owned(), value);
        }
        Ok(())
    });
    let s = shared.clone();
    engine.register_fn("command_arg", move || -> Dynamic { s.arg.borrow().clone() });
    let s = shared.clone();
    engine.register_fn("view_values", move |view: &str| -> ScriptResult<Map> {
        let values = s.request(HostCall::ViewValues { view: view.to_owned() })?;
        Ok(from_json(&json!(values)).try_cast::<Map>().unwrap_or_default())
    });
    // 拡張機能のカードのパネルの入力値。
    bind!(engine, shared, "panel_values", |s| -> Map {
        let values = s.request(HostCall::ViewValues { view: String::new() })?;
        Ok(from_json(&values).try_cast::<Map>().unwrap_or_default())
    });
    // plugin.toml の `[[settings]]` の現在の値。
    bind!(engine, shared, "get_setting", |s, key: &str| -> Dynamic {
        s.request(HostCall::ConfigGet { key: key.to_owned() }).map(|v| to_dynamic(&v))
    });
}

fn helpers
(engine: &mut Engine) {
    let formatted_now = |format: &str| -> ScriptResult<String> {
        match datetime::local_now() {
            Some(now) => Ok(datetime::format(&now, format)),
            None => fail(crate::tr!("Cannot read the current local time")),
        }
    };
    engine.register_fn("now", move || formatted_now("%Y-%m-%d %H:%M:%S"));
    engine.register_fn("now", move |format: &str| -> ScriptResult<String> {
        if format.len() > 1_000 {
            return fail(crate::tr!("The format passed to now is too long"));
        }
        formatted_now(format)
    });
    engine.register_fn("join", |items: &mut Array, separator: &str| -> ScriptResult<String> {
        let mut out = String::new();
        for (i, item) in items.iter().enumerate() {
            if i > 0 {
                out.push_str(separator);
            }
            match item.flatten_clone().into_immutable_string() {
                Ok(s) => out.push_str(&s),
                Err(_) => out.push_str(&item.to_string()),
            }
            if out.len() > MAX_STRING {
                return fail(crate::tr!("The result of join is too large"));
            }
        }
        Ok(out)
    });
    engine.register_fn("trim_end", |s: &str| s.trim_end().to_owned());
    // `s.trim()` は文字列そのものを書き換えて () を返す(Rhai の仕様)。値として使うときはこちら。
    engine.register_fn("strip", |s: &str| s.trim().to_owned());
    engine.register_fn("trim_start", |s: &str| s.trim_start().to_owned());

    // ---- 標準ライブラリの危険な関数を差し替える ----
    // 置換後の長さを先に調べ、巨大なメモリ確保でアプリごと落ちないようにする。
    // 文字(char)を受け取る版も、すべて差し替える必要がある。
    engine.register_fn("replace", |text: &mut ImmutableString, from: &str, to: &str| {
        replace_checked(text, from, to)
    });
    engine.register_fn("replace", |text: &mut ImmutableString, from: char, to: &str| {
        replace_checked(text, from.encode_utf8(&mut [0; 4]), to)
    });
    engine.register_fn("replace", |text: &mut ImmutableString, from: &str, to: char| {
        replace_checked(text, from, to.encode_utf8(&mut [0; 4]))
    });
    // sleep は UI を止めてしまうので使わせない。
    engine.register_fn("sleep", |_: INT| -> ScriptResult<()> { fail(crate::tr!("sleep cannot be used")) });
    engine.register_fn("sleep", |_: f64| -> ScriptResult<()> { fail(crate::tr!("sleep cannot be used")) });
}

fn replace_checked(text: &mut ImmutableString, from: &str, to: &str) -> ScriptResult<()> {
    let count = text.matches(from).count();
    let size = count
        .checked_mul(to.len())
        .and_then(|n| n.checked_add(text.len().saturating_sub(count * from.len())));
    if size.is_none_or(|n| n > MAX_STRING) {
        return fail(crate::tr!("The result of replace is too large"));
    }
    *text = text.replace(from, to).into();
    Ok(())
}

#[cfg(test)]
#[test]
fn review_plugin_a5_4_options_budget_remains_bounded() {
    let mut options = Map::new();
    options.insert("stdin".into(), Dynamic::from("x".repeat(64)));
    assert_eq!(merge(options, Value::Null).unwrap()["stdin"].as_str().unwrap().len(), 64);
    let mut options = Map::new();
    options.insert("stdin".into(), Dynamic::from("x".repeat(contrib::MAX_VIEW_BYTES * 2)));
    assert!(merge(options, Value::Null).is_err());
}
