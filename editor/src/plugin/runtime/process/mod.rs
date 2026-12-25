//! 外部プロセス型(`runtime = "process"`)(担当: プロセス)。
//!
//! プラグインは別のプログラム(Python、Node、exe など)で、標準入出力の JSON-RPC で話す。
//! 通信の決まりは docs/plugins-process.md を参照。
//!
//! - `start` は待たずに戻る。読み書きは別スレッドで行い、`waker` で描き直しを頼む。
//! - 子や孫まで `crate::job::Job` に入れ、`shutdown` と `Drop` で必ず止める。
//! - 依頼は `Message::Request` で返すだけ。型への変換と権限の確認はホストが行う。
mod io;
pub(in crate::plugin) mod resolve;

use std::collections::{HashMap, VecDeque};
use std::fs::{File, Metadata, OpenOptions};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use self::io::{INITIALIZE_ID, Incoming, Link, event_name, response};
use super::{Invocation, Message, Runtime};
use crate::job::Job;
use crate::plugin::PluginEvent;
use crate::plugin::api::{HostError, Outcome, PluginInfo, harden_environment};
use crate::plugin::log::truncate;
use crate::plugin::state::CallState;
use crate::plugin::tasks::{TaskId, Waker};

#[cfg(test)]
mod tests;

/// 通信の決まりの版。
const PROTOCOL: u32 = 1;
/// 毎回の呼び出しに付ける選択文字列の上限。全部は editor.getSelection で読める。
const MAX_SELECTION_BYTES: usize = 1024 * 1024;
/// 終了を頼んでから、強制的に止めるまでの時間。
const SHUTDOWN_GRACE: Duration = Duration::from_millis(500);
const UNVERIFIED_EXIT: &str = "The plugin process exit could not be confirmed";
const LIVE: u8 = 0;
const RETIRING: u8 = 1;
const VERIFIED_EXIT: u8 = 2;

// An ordinary asynchronous stop can outlive the Runtime handle. Conservatively
// fence updates while any stopped direct child in this app is unverified.
static RETIRING_PROCESSES: AtomicUsize = AtomicUsize::new(0);

#[derive(Default)]
struct ExitFence(AtomicU8);

impl ExitFence {
    fn retire(&self) { self.retire_with(&RETIRING_PROCESSES); }
    fn confirm_exit(&self) { self.confirm_with(&RETIRING_PROCESSES); }

    fn retire_with(&self, count: &AtomicUsize) {
        // Increment first: a concurrent successful waiter must never decrement
        // before this retirement has been counted.
        count.fetch_add(1, Ordering::SeqCst);
        if self.0.compare_exchange(LIVE, RETIRING, Ordering::SeqCst, Ordering::SeqCst).is_err() {
            count.fetch_sub(1, Ordering::SeqCst);
        }
    }

    fn confirm_with(&self, count: &AtomicUsize) {
        if self.0.swap(VERIFIED_EXIT, Ordering::SeqCst) == RETIRING {
            count.fetch_sub(1, Ordering::SeqCst);
        }
    }
}

pub(super) fn ensure_update_quiescent() -> Result<(), String> {
    if RETIRING_PROCESSES.load(Ordering::SeqCst) == 0 {
        Ok(())
    } else {
        Err(UNVERIFIED_EXIT.into())
    }
}

fn wait_for_verified_exit(exited: &Receiver<()>, timeout: Duration) -> Result<(), String> {
    // Only a successful wait by the child-owning thread sends this message.
    // In particular, a disconnected channel is not evidence of process exit.
    exited.recv_timeout(timeout).map_err(|_| UNVERIFIED_EXIT.into())
}
/// initialize の返事がないときに、知らせるまでの時間。
const INITIALIZE_WARNING: Duration = Duration::from_secs(10);

/// PATH などから、起動するファイルを探す(作成の画面が、言語の有無を調べるのにも使う)。
pub(in crate::plugin) fn find_program(name: &str, dir: &Path) -> Result<PathBuf, String> {
    resolve::program(name, dir, crate::platform::vcs_lsp::tool_path_env().as_deref())
}

struct Process {
    link: Arc<Link>,
    incoming: Receiver<Incoming>,
    exited: Receiver<()>,
    exit_fence: Arc<ExitFence>,
    job: Arc<Job>,
}

pub(crate) struct ProcessRuntime {
    name: String,
    /// 止めたら None。
    process: Option<Process>,
    /// こちらで作った知らせ。
    local: VecDeque<Message>,
    /// ホストに渡して、返事を待っている依頼 → (プラグインの番号, method)。
    requests: HashMap<u64, (Option<Value>, String)>,
    /// 結果があとで届く処理 → プラグインの番号(通知なら None)。
    waiting: HashMap<TaskId, Option<Value>>,
    next_request: u64,
    next_call: u64,
    started: Instant,
    warned: bool,
}

/// 呼び出しに付ける、エディターの状態。本文は大きいので含めない(editor.getText で読む)。
fn context(call: &CallState) -> Value {
    let (line, col) = call.line_col();
    let mut selection = call.shown_selection();
    let truncated = selection.len() > MAX_SELECTION_BYTES;
    if truncated {
        let end = (0..=MAX_SELECTION_BYTES).rev().find(|&i| selection.is_char_boundary(i)).unwrap_or(0);
        selection = &selection[..end];
    }
    let text = |path: Option<&Path>| path.map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    let file = call.file_path.as_deref();
    json!({
        "path": text(file),
        "name": file.and_then(Path::file_name).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        "language": call.language,
        "line": line,
        "col": col,
        "selection": selection,
        "selectionTruncated": truncated,
        "workspace": text(call.workspace_root.as_deref()),
    })
}

// Reopen (not duplicate) the host's existing stable per-ID owner-lock.
// The wait worker holds this independent shared lease until real child exit,
// so clearing/reloading PluginHost cannot release it while the child is alive.
fn ordinary_owner_lock(meta: &Metadata) -> bool {
    if !meta.is_file() || meta.is_symlink() {
        return false;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return false;
        }
    }
    true
}

fn process_owner_lease(data: Option<&Path>, id: &str) -> Result<Option<File>, String> {
    let Some(data) = data else { return Ok(None) };
    crate::plugin::manifest::validate_id(id)?;
    let path = crate::plugin::api::storage_path(data, id).with_extension("owner-lock");
    let failure = || "Cannot acquire the plugin process owner lease".to_owned();
    if !path.symlink_metadata().is_ok_and(|meta| ordinary_owner_lock(&meta)) {
        return Err(failure());
    }
    let mut options = OpenOptions::new();
    options.read(true).write(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x0020_0000); // FILE_FLAG_OPEN_REPARSE_POINT
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(&path).map_err(|_| failure())?;
    if !file.metadata().is_ok_and(|meta| ordinary_owner_lock(&meta)) {
        return Err(failure());
    }
    file.try_lock_shared().map_err(|_| failure())?;
    Ok(Some(file))
}

impl ProcessRuntime {
    /// 承認済みのプラグインだけが、ここに来る。
    pub(crate) fn start(info: Rc<PluginInfo>, command: &[String], waker: Waker, owner_data: Option<&Path>) -> Result<Box<dyn Runtime>, String> {
        Self::launch_owned(&info, command, waker, owner_data).map(|runtime| Box::new(runtime) as Box<dyn Runtime>)
    }

    #[cfg(test)]
    fn launch(info: &PluginInfo, command: &[String], waker: Waker) -> Result<Self, String> {
        Self::launch_owned(info, command, waker, None)
    }

    fn launch_owned(info: &PluginInfo, command: &[String], waker: Waker, owner_data: Option<&Path>) -> Result<Self, String> {
        let (name, args) = command.split_first().ok_or_else(|| crate::tr!("command is empty").into_owned())?;
        let dir = std::path::absolute(&info.dir).map_err(|e| crate::tr!("Cannot resolve the plugin folder: {error}", error = e))?;
        let program = find_program(name, &dir)?;
        let mut child = Command::new(&program);
        child
            .args(args)
            .current_dir(&dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .env("RUSTCODE_PLUGIN_ID", &info.id)
            .env("RUSTCODE_PLUGIN_DIR", &dir)
            // 日本語版の Windows でも UTF-8 で読み書きし、フォルダーに __pycache__ を作らない。
            .env("PYTHONUTF8", "1")
            .env("PYTHONIOENCODING", "utf-8")
            .env("PYTHONDONTWRITEBYTECODE", "1");
        // プラグイン自身が git などを起動しても、開いているフォルダーに左右されないようにする。
        harden_environment(&mut child, false);
        let failed = |e: std::io::Error| crate::tr!("Cannot start {program}: {error}", program = program.display(), error = e);
        let owner_lease = process_owner_lease(owner_data, &info.id)?;
        let (child, job) = Job::spawn(&mut child).map_err(failed)?;
        let job = Arc::new(job);
        let pipes = match io::connect(child, &job, waker, owner_lease) {
            Ok(pipes) => pipes,
            Err(e) => {
                job.terminate();
                return Err(failed(e));
            }
        };
        let permissions: Vec<&str> = info.permissions.iter().map(|p| p.name()).collect();
        pipes.link.send(&json!({
            "jsonrpc": "2.0",
            "id": INITIALIZE_ID,
            "method": "initialize",
            "params": {
                "protocol": PROTOCOL,
                "plugin": { "id": info.id, "name": info.name, "dir": dir.to_string_lossy() },
                "permissions": permissions,
                "commands": info.commands,
            },
        }));
        Ok(Self {
            name: info.name.clone(),
            process: Some(Process { link: pipes.link, incoming: pipes.incoming, exited: pipes.exited, exit_fence: pipes.exit_fence, job }),
            local: VecDeque::new(),
            requests: HashMap::new(),
            waiting: HashMap::new(),
            next_request: 1,
            next_call: 1,
            started: Instant::now(),
            warned: false,
        })
    }

    /// こちらからの依頼。番号に種類を入れ、失敗の返事を見分ける。
    fn call_message(&mut self, method: &str, params: Value) -> Value {
        let id = format!("{method}:{}", self.next_call);
        self.next_call += 1;
        json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })
    }

    fn overflow(&mut self) -> String {
        if let Some(process) = &self.process {
            process.job.terminate();
        }
        crate::tr!("Stopped because the plugin does not read messages").into_owned()
    }

    fn request_id(&mut self, id: Option<Value>, method: String) -> u64 {
        let request = self.next_request;
        self.next_request += 1;
        self.requests.insert(request, (id, method));
        request
    }

    /// プラグインの返事がエラーだった。コマンドと画面の操作は、利用者にも知らせる。
    fn failed(&mut self, id: &str, message: &str) -> Message {
        let kind = id.split(':').next().unwrap_or_default();
        let line = crate::tr!("{kind} failed: {message}", kind = kind, message = message);
        if matches!(kind, "command" | "ui") {
            let text = format!("[{}] {}", self.name, truncate(&line, 400));
            let request = self.request_id(None, "window.notify".into());
            self.local.push_back(Message::Request {
                request,
                method: "window.notify".into(),
                params: json!({ "message": text }),
            });
        }
        Message::Log(line)
    }
}

impl Runtime for ProcessRuntime {
    fn handles(&self, event: PluginEvent) -> bool {
        self.process.as_ref().is_some_and(|p| p.link.handles(event))
    }

    fn is_remote(&self) -> bool {
        true
    }

    fn invoke(&mut self, invocation: Invocation, call: &mut CallState, _limit: Duration) -> Result<(), String> {
        let message = match invocation {
            Invocation::Command { id, function, arg } => self.call_message(
                "command",
                json!({ "id": id, "function": function, "arg": arg, "context": context(call) }),
            ),
            Invocation::Ui(event) => {
                self.call_message("ui", json!({ "event": event, "context": context(call) }))
            }
            Invocation::Event { event, payload } => {
                let message = self.call_message(
                    "event",
                    json!({ "name": event_name(event), "data": payload, "context": context(call) }),
                );
                let sent = self.process.as_ref().is_none_or(|p| p.link.send_event(event, &message));
                return if sent { Ok(()) } else { Err(self.overflow()) };
            }
            Invocation::Completion { task, result, done } => {
                let answered = if done { self.waiting.remove(&task) } else { None };
                match answered {
                    Some(Some(id)) => match result {
                        Ok(value) => response(&id, Ok(value)),
                        Err(e) => response(&id, Err((e.code, &e.message))),
                    },
                    // 通知で頼まれた処理には、返事をしない。
                    Some(None) => return Ok(()),
                    None if self.waiting.contains_key(&task) => return Ok(()),
                    None => {
                        let mut params = json!({ "task": task, "ok": result.is_ok(), "done": done });
                        match result {
                            Ok(value) => params["value"] = value.clone(),
                            Err(e) => params["error"] = json!({ "code": e.code, "message": e.message }),
                        }
                        params["context"] = context(call);
                        json!({ "jsonrpc": "2.0", "method": "task", "params": params })
                    }
                }
            }
        };
        let sent = self.process.as_ref().is_none_or(|p| p.link.send(&message));
        if sent { Ok(()) } else { Err(self.overflow()) }
    }

    fn poll(&mut self) -> Option<Message> {
        if let Some(message) = self.local.pop_front() {
            return Some(message);
        }
        let process = self.process.as_ref()?;
        if !self.warned && self.started.elapsed() > INITIALIZE_WARNING && !process.link.initialized() {
            self.warned = true;
            return Some(Message::Log(
                crate::tr!("No reply to initialize. Events are delivered after the reply").into_owned(),
            ));
        }
        Some(match process.incoming.try_recv().ok()? {
            Incoming::Request { id, method, params, size } => {
                process.link.received(size);
                let request = self.request_id(id, method.clone());
                Message::Request { request, method, params }
            }
            Incoming::Failed { id, message } => self.failed(&id, &message),
            Incoming::Log(line) => Message::Log(line),
            Incoming::Exited(reason) => Message::Exited(reason),
        })
    }

    fn reply(&mut self, request: u64, result: Result<Outcome, HostError>) {
        let Some((id, method)) = self.requests.remove(&request) else { return };
        let message = match (result, id) {
            (Ok(Outcome::Pending(task)), id) => {
                self.waiting.insert(task, id);
                return;
            }
            (Ok(Outcome::Ready(value)), Some(id)) => response(&id, Ok(&value)),
            (Ok(Outcome::Stream(task)), Some(id)) => response(&id, Ok(&json!({ "task": task }))),
            (Err(e), Some(id)) => response(&id, Err((e.code, &e.message))),
            // 通知の失敗は返せないので、作者が分かるように記録する。
            (Err(e), None) => {
                self.local.push_back(Message::Log(format!("{method}: {}", e.message)));
                return;
            }
            (Ok(_), None) => return,
        };
        let sent = self.process.as_ref().is_none_or(|p| p.link.send(&message));
        if !sent {
            let reason = self.overflow();
            self.local.push_back(Message::Log(reason));
        }
    }

    fn forget(&mut self, task: TaskId) {
        self.waiting.remove(&task);
    }

    /// 終了を頼み、少し待ってから、子や孫ごと止める。呼び出し元は待たない。
    fn shutdown(&mut self) {
        self.local.clear();
        self.requests.clear();
        self.waiting.clear();
        let Some(Process { link, incoming, exited, exit_fence, job }) = self.process.take() else { return };
        exit_fence.retire();
        link.send(&json!({ "jsonrpc": "2.0", "method": "shutdown", "params": {} }));
        link.close();
        // 受け取り口を閉じると、読むスレッドは待たされずに終わる。
        drop(incoming);
        let (hand, take) = channel::<(Receiver<()>, Arc<Job>)>();
        let reaper = std::thread::Builder::new().name("plugin-stop".into()).spawn(move || {
            if let Ok((exited, job)) = take.recv() {
                let _ = exited.recv_timeout(SHUTDOWN_GRACE);
                job.terminate();
            }
        });
        match reaper {
            Ok(_) => {
                if let Err(failed) = hand.send((exited, job)) {
                    failed.0.1.terminate();
                }
            }
            Err(_) => job.terminate(),
        }
    }

    fn shutdown_for_update(&mut self) -> Result<(), String> {
        self.local.clear();
        self.requests.clear();
        self.waiting.clear();
        if let Some(Process { link, incoming, exited, exit_fence, job }) = self.process.take() {
            exit_fence.retire();
            link.close();
            drop(incoming);
            // Unlike graceful ordinary stop, replace nothing until the direct
            // child has actually been reaped. The existing waiter continues
            // owning/reaping the child even if this bounded wait times out.
            job.terminate();
            wait_for_verified_exit(&exited, SHUTDOWN_GRACE)?;
        }
        ensure_update_quiescent()
    }
}

impl Drop for ProcessRuntime {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
mod update_exit_tests {
    use super::*;

    #[test]
    fn disconnect_or_timeout_does_not_prove_child_exit() {
        let (sender, receiver) = channel();
        assert!(wait_for_verified_exit(&receiver, Duration::ZERO).is_err());
        drop(sender);
        assert!(wait_for_verified_exit(&receiver, Duration::ZERO).is_err());
        let (sender, receiver) = channel();
        sender.send(()).unwrap();
        assert!(wait_for_verified_exit(&receiver, Duration::ZERO).is_ok());
    }

    #[test]
    fn process_owner_lease_is_independent_and_never_creates_a_lock() {
        let temp = tempfile::tempdir().unwrap();
        let path = crate::plugin::api::storage_path(temp.path(), "official").with_extension("owner-lock");
        assert!(process_owner_lease(Some(temp.path()), "official").is_err());
        assert!(!path.exists());
        assert!(process_owner_lease(None, "official").unwrap().is_none());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let host = OpenOptions::new().read(true).write(true).create_new(true).open(&path).unwrap();
        host.try_lock_shared().unwrap();
        let child = process_owner_lease(Some(temp.path()), "official").unwrap().unwrap();
        drop(host);
        let updater = OpenOptions::new().read(true).write(true).open(&path).unwrap();
        assert!(updater.try_lock().is_err(), "the child still owns a shared lease");
        drop(child);
        updater.try_lock().unwrap();
    }

    #[test]
    fn retirement_fence_requires_positive_exit_and_is_idempotent() {
        let count = AtomicUsize::new(0);
        let retired = ExitFence::default();
        let already_exited = ExitFence::default();
        let second = ExitFence::default();
        retired.retire_with(&count);
        retired.retire_with(&count);
        assert_eq!(count.load(Ordering::SeqCst), 1);
        already_exited.confirm_with(&count);
        already_exited.retire_with(&count);
        assert_eq!(count.load(Ordering::SeqCst), 1);
        second.retire_with(&count);
        retired.confirm_with(&count);
        retired.confirm_with(&count);
        assert_eq!(count.load(Ordering::SeqCst), 1);
        second.confirm_with(&count);
        assert_eq!(count.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn concurrent_retire_and_wait_completion_never_leak_the_fence() {
        for _ in 0..32 {
            let count = AtomicUsize::new(0);
            let exit = ExitFence::default();
            std::thread::scope(|scope| {
                scope.spawn(|| exit.retire_with(&count));
                exit.confirm_with(&count);
            });
            assert_eq!(count.load(Ordering::SeqCst), 0);
        }
    }
}
