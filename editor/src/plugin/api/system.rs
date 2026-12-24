//! 設定、保存領域、タイマー、処理の中止、クリップボード。
use std::path::PathBuf;
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::{Duration, Instant};

use serde_json::{Map, Value};

use super::{CallCx, HostCall, HostError, Outcome};

const STORAGE_DIR: &str = "plugin-storage";
const MAX_KEYS: usize = 1_000;
const MAX_KEY_BYTES: usize = 256;
const MAX_STORE_BYTES: usize = 5 * 1024 * 1024;
/// 深すぎる入れ子は、複製や破棄でスタックがあふれる。
const MAX_DEPTH: usize = 32;
const MAX_DELAY_MS: u64 = 24 * 60 * 60 * 1000;
/// 繰り返しの間隔の下限。
const MIN_INTERVAL_MS: u64 = 100;
const MAX_CLIPBOARD_BYTES: usize = 16 * 1024 * 1024;
/// 1 つのプラグインが保存できる速さ(バイト毎秒)。これを超えるぶんは、間隔があくまで断る。
const MAX_STORAGE_RATE: usize = 8 * 1024 * 1024;

/// プラグイン `id` の `storage.*` を保存するファイル。
pub(crate) fn storage_path(data_dir: &std::path::Path, id: &str) -> std::path::PathBuf {
    data_dir.join(STORAGE_DIR).join(format!("{id}.json"))
}

fn storage_file(cx: &CallCx) -> Option<PathBuf> {
    let dir = cx.services.env.storage_dir.as_ref()?;
    Some(storage_path(dir, &cx.info.id))
}

/// このプラグインの保存領域。初めて使うときに読み込む。
fn store<'a>(cx: &'a mut CallCx) -> Result<&'a mut Map<String, Value>, HostError> {
    let id = cx.info.id.clone();
    if !cx.services.storage.contains_key(&id) {
        let loaded = match storage_file(cx).map(std::fs::read) {
            None => Map::new(),
            Some(Err(e)) if e.kind() == std::io::ErrorKind::NotFound => Map::new(),
            Some(Err(e)) => return Err(HostError::io(crate::tr!("Cannot read the saved value: {error}", error = e))),
            // 壊れている場合に空で上書きしてしまわないように、失敗にする。
            Some(Ok(bytes)) => serde_json::from_slice(&bytes)
                .map_err(|e| HostError::io(crate::tr!("The saved value is corrupted: {error}", error = e)))?,
        };
        cx.services.storage.insert(id.clone(), loaded);
    }
    Ok(cx.services.storage.entry(id).or_default())
}

fn too_deep(value: &Value, depth: usize) -> bool {
    match value {
        Value::Array(items) => depth >= MAX_DEPTH || items.iter().any(|v| too_deep(v, depth + 1)),
        Value::Object(map) => depth >= MAX_DEPTH || map.values().any(|v| too_deep(v, depth + 1)),
        _ => false,
    }
}

fn storage_set(cx: &mut CallCx, key: String, value: Value) -> Result<(), HostError> {
    if key.is_empty() || key.len() > MAX_KEY_BYTES {
        return Err(HostError::invalid(crate::tr!("The key must be 1 to 256 bytes")));
    }
    if too_deep(&value, 0) {
        return Err(HostError::limit(crate::tr!("Saved values can be nested up to 32 levels")));
    }
    let file = storage_file(cx);
    let mut next = store(cx)?.clone();
    if value.is_null() {
        next.remove(&key);
    } else {
        next.insert(key, value);
    }
    let bytes = serde_json::to_vec(&next).map_err(|e| HostError::failed(e.to_string()))?;
    if next.len() > MAX_KEYS || bytes.len() > MAX_STORE_BYTES {
        return Err(HostError::limit(crate::tr!("You can save up to 1000 keys and 5 MB in total")));
    }
    // 毎回ファイル全体を書くので、大きな値を続けて保存させない(UI とディスクが占領される)。
    let now = Instant::now();
    if cx.services.storage_next.get(&cx.info.id).is_some_and(|next_time| now < *next_time) {
        return Err(HostError::limit(crate::tr!("Saving too often. Wait a moment and save again")));
    }
    if let Some(file) = file {
        let write = || -> std::io::Result<()> {
            if let Some(dir) = file.parent() {
                std::fs::create_dir_all(dir)?;
            }
            // 原子的入れ替えと所有者のみの権限(Unix では 0o600)で保存する。
            crate::document::write_file(&file, &bytes)
        };
        write().map_err(|e| HostError::io(crate::tr!("Cannot save the value: {error}", error = e)))?;
    }
    let wait = Duration::from_secs_f64(bytes.len() as f64 / MAX_STORAGE_RATE as f64);
    cx.services.storage_next.insert(cx.info.id.clone(), Instant::now() + wait);
    *store(cx)? = next;
    Ok(())
}

/// `delay` のあと(`repeat` ならその間隔で)、何回目かを結果として返す。
fn timer(cx: &mut CallCx, delay_ms: u64, repeat: bool) -> Result<Outcome, HostError> {
    let delay = delay_ms.min(MAX_DELAY_MS).max(if repeat { MIN_INTERVAL_MS } else { 0 });
    let delay = Duration::from_millis(delay);
    let task = cx.services.tasks.spawn(cx.info.instance, move |sink| {
        let (stop, stopped) = channel::<()>();
        sink.on_cancel(move || {
            let _ = stop.send(());
        });
        let mut count = 0_u64;
        loop {
            if stopped.recv_timeout(delay) != Err(RecvTimeoutError::Timeout) {
                return;
            }
            count += 1;
            if !repeat {
                sink.finish(Ok(Value::from(count)));
                return;
            }
            if !sink.progress(Value::from(count)) {
                return;
            }
        }
    })?;
    // 1 回だけでも、すぐ task 番号を返す(外部プロセス型の呼び出しを、待たせて止めないため)。
    Ok(Outcome::Stream(task))
}

pub(super) fn handle(cx: &mut CallCx, request: HostCall) -> Result<Outcome, HostError> {
    use HostCall as C;
    Ok(Outcome::Ready(match request {
        C::ConfigGet { key } => {
            let Some(spec) = cx.info.settings.iter().find(|s| s.key == key) else {
                return Err(HostError::invalid(crate::tr!("This key is not in settings in plugin.toml")));
            };
            cx.services.settings.get(&cx.info.id, spec)
        }
        C::TaskCancel { task } => {
            let cancelled = cx.services.tasks.cancel(cx.info.instance, task);
            if cancelled {
                // 中止したダイアログは、画面からも下げる。
                let instance = cx.info.instance;
                cx.services.dialogs.retain(|d| !(d.instance == instance && d.task == task));
                (cx.services.tasks.waker)();
            }
            Value::from(cancelled)
        }
        C::StorageGet { key } => store(cx)?.get(&key).cloned().unwrap_or_default(),
        C::StorageSet { key, value } => {
            storage_set(cx, key, value)?;
            Value::Null
        }
        C::StorageKeys {} => Value::from(store(cx)?.keys().cloned().collect::<Vec<_>>()),
        C::TimerStart { delay_ms, repeat } => return timer(cx, delay_ms, repeat),
        // 同じ呼び出しで書いた内容は、まだクリップボードに反映されていない。
        C::ClipboardRead {} => match cx.call.pending_copy() {
            Some(text) => Value::from(text),
            None => Value::from(clipboard::read_text(MAX_CLIPBOARD_BYTES)?),
        },
        C::ClipboardWrite { text } => {
            if text.len() > MAX_CLIPBOARD_BYTES {
                return Err(HostError::limit(crate::tr!("The content for the clipboard is too large")));
            }
            cx.call.copy_text(text)?;
            Value::Null
        }
        other => return Err(HostError::unavailable(&format!("{other:?}"))),
    }))
}

/// User-initiated UI reads use the same bounded OS clipboard reader; this is not a plugin API method.
pub(crate) fn read_clipboard_text(max: usize) -> Result<String, HostError> {
    clipboard::read_text(max)
}

#[cfg(windows)]
mod clipboard {
    use std::ffi::c_void;
    use std::time::Duration;

    use super::HostError;

    const CF_UNICODETEXT: u32 = 13;

    #[link(name = "user32")]
    unsafe extern "system" {
        fn IsClipboardFormatAvailable(format: u32) -> i32;
        fn OpenClipboard(owner: *mut c_void) -> i32;
        fn CloseClipboard() -> i32;
        fn GetClipboardData(format: u32) -> *mut c_void;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GlobalLock(memory: *mut c_void) -> *const u16;
        fn GlobalUnlock(memory: *mut c_void) -> i32;
        fn GlobalSize(memory: *mut c_void) -> usize;
    }

    /// クリップボードの文字列(文字列でなければ "")。
    pub(super) fn read_text(max: usize) -> Result<String, HostError> {
        // SAFETY: 引数は形式の番号だけ。
        if unsafe { IsClipboardFormatAvailable(CF_UNICODETEXT) } == 0 {
            return Ok(String::new());
        }
        // ほかのプログラムが開いていることがあるので、少し待ってやり直す。
        let opened = (0..10).any(|attempt| {
            if attempt > 0 {
                std::thread::sleep(Duration::from_millis(10));
            }
            // SAFETY: 持ち主の窓は指定しなくてよい。
            unsafe { OpenClipboard(std::ptr::null_mut()) != 0 }
        });
        if !opened {
            return Err(HostError::io(crate::tr!("Cannot open the clipboard")));
        }
        // SAFETY: 開いている間だけ参照する。大きさは `GlobalSize` を超えて読まない。
        unsafe {
            let handle = GetClipboardData(CF_UNICODETEXT);
            let mut text = Ok(String::new());
            if !handle.is_null() {
                let data = GlobalLock(handle);
                if !data.is_null() {
                    let units = std::slice::from_raw_parts(data, GlobalSize(handle) / 2);
                    let length = units.iter().position(|&u| u == 0).unwrap_or(units.len());
                    text = if length > max / 2 {
                        Err(HostError::limit(crate::tr!("The clipboard content is too large")))
                    } else {
                        Ok(String::from_utf16_lossy(&units[..length]))
                    };
                    GlobalUnlock(handle);
                }
            }
            CloseClipboard();
            text
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod clipboard {
    use super::HostError;

    pub(super) fn read_text(max: usize) -> Result<String, HostError> {
        use crate::platform::plugin_system::{ClipboardError, read_clipboard};

        read_clipboard(max).map_err(|error| match error {
            ClipboardError::TooLarge => HostError::limit(crate::tr!("The clipboard content is too large")),
            ClipboardError::Unavailable => HostError::io(crate::tr!("Cannot open the clipboard")),
        })
    }
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
mod clipboard {
    use super::HostError;

    pub(super) fn read_text(_max: usize) -> Result<String, HostError> {
        Err(HostError::unavailable("clipboard.readText"))
    }
}
