//! 子プロセスとのやり取りをするスレッド。UI スレッドは、ここを待たない。
//!
//! 1 行に 1 つの JSON を送り合う(JSON-RPC 2.0、UTF-8、改行区切り)。
use std::collections::VecDeque;
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, ChildStderr, ChildStdin, ChildStdout};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, SyncSender, TrySendError, sync_channel, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

use serde_json::{Value, json};

use crate::job::Job;
use crate::plugin::PluginEvent;
use crate::plugin::tasks::Waker;

/// プラグインから届く 1 行の上限。
pub(super) const MAX_LINE: usize = 32 * 1024 * 1024;
/// 受け取り待ちの件数と大きさ。超えると読むのを止め、プラグインの出力が詰まる。
const QUEUE: usize = 256;
const MAX_QUEUED_IN: usize = 64 * 1024 * 1024;
/// プラグインが読まないまま溜められる大きさ。超えると止める。
pub(super) const MAX_QUEUED_OUT: usize = 64 * 1024 * 1024;
const MAX_ERROR_LINE: usize = 4 * 1024;
/// initialize の返事が来るまで溜めるイベントの数と、大きさ。
const MAX_QUEUED_EVENTS: usize = 100;
const MAX_WAITING_BYTES: usize = MAX_QUEUED_OUT / 2;
/// 出力を閉じたのに終わらないプロセスを止めるまでの時間。
const CLOSED_GRACE: Duration = Duration::from_secs(2);

/// initialize の返事を待つ番号。
pub(super) const INITIALIZE_ID: &str = "initialize";

pub(super) fn event_name(event: PluginEvent) -> &'static str {
    match event {
        PluginEvent::Startup => "startup",
        PluginEvent::Open => "open",
        PluginEvent::Save => "save",
        PluginEvent::Change => "change",
        PluginEvent::Close => "close",
        PluginEvent::ActiveEditor => "activeEditor",
        PluginEvent::Config => "config",
        PluginEvent::Workspace => "workspace",
    }
}

fn bit(event: PluginEvent) -> u16 {
    1 << event as u16
}

const EVENTS: [PluginEvent; 8] = [
    PluginEvent::Startup,
    PluginEvent::Open,
    PluginEvent::Save,
    PluginEvent::Change,
    PluginEvent::Close,
    PluginEvent::ActiveEditor,
    PluginEvent::Config,
    PluginEvent::Workspace,
];

pub(super) enum Incoming {
    /// `id` が None なら通知(返事をしない)。
    Request { id: Option<Value>, method: String, params: Value, size: usize },
    /// こちらの依頼が失敗した。
    Failed { id: String, message: String },
    Log(String),
    Exited(String),
}

#[derive(Default)]
struct Outbox {
    /// 止めたら None。書き込むスレッドは、残りを書いて標準入力を閉じる。
    sender: Option<Sender<String>>,
    /// 受け取るイベント。initialize の返事が来るまで None。
    subscribed: Option<u16>,
    waiting: VecDeque<(PluginEvent, String)>,
}

/// UI スレッドと読み書きのスレッドが共有するもの。
pub(super) struct Link {
    outbox: Mutex<Outbox>,
    queued_out: AtomicUsize,
    queued_in: AtomicUsize,
    stopped: AtomicBool,
}

impl Link {
    fn lock(&self) -> MutexGuard<'_, Outbox> {
        self.outbox.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn push(&self, outbox: &Outbox, line: String) -> bool {
        let Some(sender) = &outbox.sender else { return true };
        let size = line.len();
        if self.queued_out.fetch_add(size, Ordering::SeqCst) + size > MAX_QUEUED_OUT {
            // 送らない分は数えない(残すと、以後の送信がすべて「読まれていない」ことになる)。
            self.queued_out.fetch_sub(size, Ordering::SeqCst);
            return false;
        }
        // 書き込めなくなった(終了した)場合は、Exited で分かる。
        let _ = sender.send(line);
        true
    }

    /// 1 行送る。false なら、プラグインが読まずに溜まりすぎた。
    pub(super) fn send(&self, message: &Value) -> bool {
        self.push(&self.lock(), format!("{message}\n"))
    }

    /// 受け取ると分かっていれば送り、まだ分からなければ溜める。
    pub(super) fn send_event(&self, event: PluginEvent, message: &Value) -> bool {
        let mut outbox = self.lock();
        match outbox.subscribed {
            Some(mask) if mask & bit(event) == 0 => true,
            Some(_) => self.push(&outbox, format!("{message}\n")),
            None => {
                let line = format!("{message}\n");
                // 件数だけでなく大きさにも上限をかける。古いものから捨てる。
                let mut bytes = line.len() + outbox.waiting.iter().map(|(_, l)| l.len()).sum::<usize>();
                while outbox.waiting.len() >= MAX_QUEUED_EVENTS || bytes > MAX_WAITING_BYTES {
                    let Some((_, old)) = outbox.waiting.pop_front() else { break };
                    bytes -= old.len();
                }
                if line.len() <= MAX_WAITING_BYTES {
                    outbox.waiting.push_back((event, line));
                }
                true
            }
        }
    }

    pub(super) fn handles(&self, event: PluginEvent) -> bool {
        match self.lock().subscribed {
            Some(mask) => mask & bit(event) != 0,
            // 返事の前の on_change は、本文を毎回写すだけになるので送らない。
            None => event != PluginEvent::Change,
        }
    }

    pub(super) fn initialized(&self) -> bool {
        self.lock().subscribed.is_some()
    }

    fn subscribe(&self, result: &Value) {
        let names: Vec<&str> =
            result["events"].as_array().map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
        let mask = EVENTS.iter().filter(|e| names.contains(&event_name(**e))).fold(0, |m, e| m | bit(*e));
        let mut outbox = self.lock();
        outbox.subscribed = Some(mask);
        for (event, line) in std::mem::take(&mut outbox.waiting) {
            if mask & bit(event) != 0 && !self.push(&outbox, line) {
                // 詰まっている。残りは捨てる(次の送信で、読んでいないと分かれば止める)。
                break;
            }
        }
    }

    /// 標準入力を閉じる(残りの行は書いてから)。以後の受け取りもしない。
    pub(super) fn close(&self) {
        self.stopped.store(true, Ordering::SeqCst);
        let mut outbox = self.lock();
        outbox.sender = None;
        outbox.waiting.clear();
    }

    pub(super) fn received(&self, size: usize) {
        self.queued_in.fetch_sub(size, Ordering::SeqCst);
    }
}

/// 読むスレッドが UI に送る口。
#[derive(Clone)]
struct Inbox {
    sender: SyncSender<Incoming>,
    link: Arc<Link>,
    waker: Waker,
}

impl Inbox {
    /// false なら、もう受け取る側がいない。
    fn send(&self, message: Incoming) -> bool {
        if self.link.stopped.load(Ordering::SeqCst) {
            return false;
        }
        let sent = match self.sender.try_send(message) {
            Ok(()) => true,
            Err(TrySendError::Full(message)) => {
                (self.waker)();
                self.sender.send(message).is_ok()
            }
            Err(TrySendError::Disconnected(_)) => false,
        };
        (self.waker)();
        sent
    }
}

fn parse_line(line: &[u8], link: &Link) -> Option<Incoming> {
    let text = String::from_utf8_lossy(line);
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let stray = || Some(Incoming::Log(crate::tr!("Output: {text}", text = crate::plugin::log::truncate(text, 500))));
    let Ok(Value::Object(mut message)) = serde_json::from_str::<Value>(text) else { return stray() };
    let id = message.remove("id").filter(|id| id.is_string() || id.is_number());
    if let Some(Value::String(method)) = message.remove("method") {
        let params = message.remove("params").unwrap_or(Value::Null);
        return Some(Incoming::Request { id, method, params, size: line.len() });
    }
    // method がないものは、こちらの依頼への返事。
    let Some(Value::String(id)) = id else { return stray() };
    // 成功の返事に "error": null を添える実装がある。
    if let Some(error) = message.remove("error").filter(|e| !e.is_null()) {
        let detail = error["message"].as_str().map_or_else(|| error.to_string(), str::to_owned);
        if id == INITIALIZE_ID {
            link.subscribe(&Value::Null);
        }
        return Some(Incoming::Failed { id, message: detail });
    }
    if id == INITIALIZE_ID {
        link.subscribe(&message.remove("result").unwrap_or_default());
    }
    None
}

fn read_output(stdout: ChildStdout, inbox: Inbox, job: Arc<Job>) {
    let mut reader = BufReader::new(stdout);
    let mut line = Vec::new();
    loop {
        line.clear();
        match (&mut reader).take(MAX_LINE as u64 + 1).read_until(b'\n', &mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) if line.len() > MAX_LINE => {
                inbox.send(Incoming::Log(crate::tr!("Stopped because a single line of output was too large").into_owned()));
                job.terminate();
                return;
            }
            Ok(_) => {}
        }
        let Some(message) = parse_line(&line, &inbox.link) else { continue };
        if let Incoming::Request { size, .. } = &message {
            let size = *size;
            while inbox.link.queued_in.load(Ordering::SeqCst) > MAX_QUEUED_IN {
                if inbox.link.stopped.load(Ordering::SeqCst) {
                    return;
                }
                (inbox.waker)();
                std::thread::sleep(Duration::from_millis(5));
            }
            inbox.link.queued_in.fetch_add(size, Ordering::SeqCst);
        }
        if !inbox.send(message) {
            return;
        }
    }
    // 出力だけ閉じて動き続けるものは、もう何もできないので止める。
    let spawned = std::thread::Builder::new().name("plugin-closed".into()).spawn(move || {
        std::thread::sleep(CLOSED_GRACE);
        job.terminate();
    });
    drop(spawned);
}

/// Python などの日本語の出力が UTF-8 でない場合は、Shift_JIS とみなす。
fn decode(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(text) => text.to_owned(),
        Err(_) if cfg!(windows) => encoding_rs::SHIFT_JIS.decode(bytes).0.into_owned(),
        Err(_) => String::from_utf8_lossy(bytes).into_owned(),
    }
}

fn read_errors(stderr: ChildStderr, inbox: Inbox, last: Arc<Mutex<String>>) {
    let mut reader = BufReader::new(stderr);
    let mut line = Vec::new();
    // 長い行を区切ったときに、途中で切れた文字は次に回す。
    let mut carried = Vec::new();
    loop {
        line.clear();
        line.append(&mut carried);
        let room = (MAX_ERROR_LINE - line.len()) as u64;
        match (&mut reader).take(room).read_until(b'\n', &mut line) {
            Err(_) => return,
            Ok(0) if line.is_empty() => return,
            Ok(0) => {}
            Ok(_) => {
                if !line.ends_with(b"\n")
                    && let Err(e) = std::str::from_utf8(&line)
                    && e.error_len().is_none()
                {
                    carried = line.split_off(e.valid_up_to());
                }
            }
        }
        let text = decode(&line);
        let text = text.trim_end();
        if text.is_empty() {
            continue;
        }
        text.clone_into(&mut last.lock().unwrap_or_else(PoisonError::into_inner));
        if !inbox.send(Incoming::Log(text.to_owned())) {
            // 受け取り手がいなくても、子が詰まらないように読み捨てる。
            let _ = std::io::copy(&mut reader, &mut std::io::sink());
            return;
        }
    }
}

fn write_input(mut stdin: ChildStdin, lines: Receiver<String>, link: Arc<Link>) {
    for line in lines {
        link.queued_out.fetch_sub(line.len(), Ordering::SeqCst);
        if stdin.write_all(line.as_bytes()).and_then(|()| stdin.flush()).is_err() {
            break;
        }
    }
}

fn thread(name: &str, work: impl FnOnce() + Send + 'static) -> std::io::Result<JoinHandle<()>> {
    std::thread::Builder::new().name(name.into()).spawn(work)
}

pub(super) struct Pipes {
    pub link: Arc<Link>,
    pub incoming: Receiver<Incoming>,
    /// OS の wait に成功した場合だけ 1 回届く。
    pub exited: Receiver<()>,
    pub(super) exit_fence: Arc<super::ExitFence>,
}

// 入出力の接続や待機スレッドの作成に失敗しても、起動済みのプロセスを回収する。
struct StartingProcess {
    child: Child,
    job: Arc<Job>,
    waited: bool,
    exit_fence: Arc<super::ExitFence>,
    owner_lease: Option<File>,
}

impl StartingProcess {
    fn wait(&mut self) -> std::io::Result<std::process::ExitStatus> {
        let status = self.job.wait(&mut self.child);
        self.waited = status.is_ok();
        status
    }
}

impl Drop for StartingProcess {
    fn drop(&mut self) {
        if !self.waited {
            self.job.terminate();
            if self.job.wait(&mut self.child).is_ok() {
                drop(self.owner_lease.take());
                self.exit_fence.confirm_exit();
            } else {
                // A failed connection/wait with no remaining Runtime handle
                // must also prevent replacing files under an unverified child.
                self.exit_fence.retire();
                // We cannot establish exit even after the cleanup attempt. Keep
                // the independent OS owner lease until this app exits instead of
                // letting another RustCode instance replace files prematurely.
                if let Some(lease) = self.owner_lease.take() {
                    std::mem::forget(lease);
                }
            }
        }
    }
}

/// 読み書きと、終了を待つスレッドを起こす。
pub(super) fn connect(child: Child, job: &Arc<Job>, waker: Waker, owner_lease: Option<File>) -> std::io::Result<Pipes> {
    let exit_fence = Arc::new(super::ExitFence::default());
    let mut process = StartingProcess { child, job: job.clone(), waited: false, exit_fence: exit_fence.clone(), owner_lease };
    let missing = || std::io::Error::other(crate::tr!("Cannot connect standard input and output").into_owned());
    let stdin = process.child.stdin.take().ok_or_else(missing)?;
    let stdout = process.child.stdout.take().ok_or_else(missing)?;
    let stderr = process.child.stderr.take().ok_or_else(missing)?;
    let (lines, outgoing) = channel();
    let (sender, incoming) = sync_channel(QUEUE);
    let (finished, exited) = channel();
    let link = Arc::new(Link {
        outbox: Mutex::new(Outbox { sender: Some(lines), ..Default::default() }),
        queued_out: AtomicUsize::new(0),
        queued_in: AtomicUsize::new(0),
        stopped: AtomicBool::new(false),
    });
    let inbox = Inbox { sender, link: link.clone(), waker };
    let last = Arc::new(Mutex::new(String::new()));

    let writer_link = link.clone();
    thread("plugin-write", move || write_input(stdin, outgoing, writer_link))?;
    let (output, output_job) = (inbox.clone(), job.clone());
    let output = thread("plugin-read", move || read_output(stdout, output, output_job))?;
    let (errors, errors_last) = (inbox.clone(), last.clone());
    let errors = thread("plugin-errors", move || read_errors(stderr, errors, errors_last))?;
    let job = job.clone();
    thread("plugin-wait", move || {
        let status = process.wait();
        // 孫プロセスが残っていると出力が閉じないので、まとめて止める。
        job.terminate();
        if status.is_ok() {
            drop(process.owner_lease.take());
            process.exit_fence.confirm_exit();
            let _ = finished.send(());
        }
        // A detached descendant can retain a pipe after the plugin itself exits.
        // Let normal output arrive first, but never postpone Exited indefinitely.
        let deadline = std::time::Instant::now() + Duration::from_millis(300);
        while !(output.is_finished() && errors.is_finished()) && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        drop((output, errors));
        let mut reason = match status.ok().and_then(|s| s.code()) {
            Some(code) => crate::tr!("The plugin process exited (exit code {code})", code = code),
            None => crate::tr!("The plugin process exited").into_owned(),
        };
        let last = last.lock().unwrap_or_else(PoisonError::into_inner);
        if !last.is_empty() {
            reason.push_str(": ");
            reason.push_str(&crate::plugin::log::truncate(&last, 300));
        }
        drop(last);
        inbox.send(Incoming::Exited(reason));
    })?;
    Ok(Pipes { link, incoming, exited, exit_fence })
}

/// JSON-RPC の返事。
pub(super) fn response(id: &Value, result: Result<&Value, (i64, &str)>) -> Value {
    match result {
        Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
        Err((code, message)) => {
            json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
        }
    }
}

#[cfg(test)]
mod link_tests {
    use super::*;

    #[test]
    fn refused_and_waiting_messages_do_not_pile_up() {
        let (sender, _lines) = channel();
        let link = Link {
            outbox: Mutex::new(Outbox { sender: Some(sender), ..Default::default() }),
            queued_out: AtomicUsize::new(0),
            queued_in: AtomicUsize::new(0),
            stopped: AtomicBool::new(false),
        };
        // 返事の前に溜めるイベントは、大きさにも上限がある。
        let big = Value::from("x".repeat(9 * 1024 * 1024));
        for _ in 0..8 {
            assert!(link.send_event(PluginEvent::Save, &big));
        }
        assert!(link.lock().waiting.iter().map(|(_, l)| l.len()).sum::<usize>() <= MAX_WAITING_BYTES);
        link.queued_out.store(MAX_QUEUED_OUT - 10, Ordering::SeqCst);
        assert!(!link.send(&big));
        link.subscribe(&json!({ "events": ["save"] }));
        assert_eq!(link.queued_out.load(Ordering::SeqCst), MAX_QUEUED_OUT - 10);
    }
    #[test]
    fn a_null_error_is_a_success() {
        let link = Link {
            outbox: Mutex::default(),
            queued_out: AtomicUsize::new(0),
            queued_in: AtomicUsize::new(0),
            stopped: AtomicBool::new(false),
        };
        let line = br#"{"id":"initialize","result":{"events":["save"]},"error":null}"#;
        assert!(parse_line(line, &link).is_none());
        assert!(link.handles(PluginEvent::Save));
    }
}
