//! 言語サーバーのプロセスと JSON-RPC の通信。起動も読み書きもすべて別スレッドで行う。
use std::collections::VecDeque;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, TryLockError};
use std::thread;
use std::time::{Duration, Instant};

use eframe::egui;
use serde_json::{Value, json};

use crate::job::Job;
use crate::trust::Trust;
use super::discover::{self, ServerKind};

/// これより大きい本文は壊れた通信とみなす。
const MAX_MESSAGE_BYTES: usize = 64 * 1024 * 1024;
/// 開いていないファイルの診断の位置を直すために読む大きさの上限。
const MAX_DISK_BYTES: u64 = 4 * 1024 * 1024;
/// 最初の依頼(initialize)の番号。以降の依頼は 1 から。
const INITIALIZE_ID: i64 = 0;

/// 起動するプログラム。
#[derive(Clone, Debug)]
pub struct Program {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub env: Vec<(String, std::ffi::OsString)>,
}

pub(super) struct LaunchRequest {
    pub kind: ServerKind,
    pub program: Program,
    pub cwd: PathBuf,
    pub canonical_root: PathBuf,
    pub trust: Trust,
    pub initialize: Value,
    pub settings: Value,
}

impl LaunchRequest {
    fn authorized(&self) -> bool {
        self.trust.trusted_now(&self.cwd)
            && self.cwd.canonicalize().is_ok_and(|actual| actual == self.canonical_root)
    }
}

/// サーバーから届いたもの。
pub enum Incoming {
    /// 起動して初期化が終わった。中身はサーバーの capabilities。
    Ready(Value),
    /// 返事と通知。
    Message(Value),
    /// 診断の通知。`disk` はディスク上の本文(開いていないファイルの位置の変換に使う)。
    Diagnostics { params: Value, disk: Option<String> },
    /// 終了した。起動できなかったときは `started` が false。
    Exited { reason: String, started: bool },
}

pub type Events = Sender<(u64, Incoming)>;

#[derive(Default)]
struct Proc {
    child: Option<Child>,
    /// 閉じると、子と孫のプロセスがまとめて終わる。
    job: Option<Job>,
    killed: bool,
}

impl Proc {
    /// 終了シグナルを送るだけ。終了確認を待たない。
    fn signal_termination(&mut self) {
        self.killed = true;
        if let Some(job) = &self.job {
            job.terminate();
        } else if let Some(child) = &mut self.child {
            let _ = child.kill();
        }
    }

    fn kill(&mut self) {
        self.killed = true;
        if let Some(child) = &mut self.child {
            if let Some(job) = self.job.take() {
                job.terminate();
                let _ = job.wait(child);
            } else {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }

    fn try_wait(&mut self) -> io::Result<Option<std::process::ExitStatus>> {
        let Some(child) = &mut self.child else { return Ok(None) };
        match &self.job {
            Some(job) => job.try_wait(child),
            None => child.try_wait(),
        }
    }
}

fn lock(proc: &Mutex<Proc>) -> MutexGuard<'_, Proc> {
    proc.lock().unwrap_or_else(|e| e.into_inner())
}

/// 終了待ちのサーバーにも、アプリ終了時に停止を指示できる。
#[derive(Clone)]
pub(super) struct StopHandle {
    proc: Arc<Mutex<Proc>>,
    cancelled: Arc<AtomicBool>,
}

impl StopHandle {
    pub fn force_stop(&self) {
        self.cancelled.store(true, Ordering::Release);
        // ほかの停止処理が子の終了待ちをしていても、アプリの終了は待たせない。
        match self.proc.try_lock() {
            Ok(mut proc) => proc.signal_termination(),
            Err(TryLockError::Poisoned(e)) => e.into_inner().signal_termination(),
            Err(TryLockError::WouldBlock) => {}
        }
    }

    #[cfg(test)]
    pub fn cancellation_requested(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }
}

/// 起動したサーバーとの接続。
pub struct Link {
    tx: Sender<Value>,
    proc: Arc<Mutex<Proc>>,
    cancelled: Arc<AtomicBool>,
    /// 起動スレッドが child を記録し終えるか、起動を断念するまで送信側が残る。
    launch_done: Receiver<()>,
}

impl Link {
    pub fn send(&self, message: Value) {
        // 終了していれば読み取り側が知らせるので、ここでは捨てる。
        let _ = self.tx.send(message);
    }

    pub fn request(&self, id: u64, method: &str, params: Value) {
        self.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
    }

    pub fn notify(&self, method: &str, params: Value) {
        self.send(json!({"jsonrpc": "2.0", "method": method, "params": params}));
    }

    pub fn kill(&self) {
        self.cancel_start();
        lock(&self.proc).kill();
    }

    pub fn stop_handle(&self) -> StopHandle {
        StopHandle { proc: self.proc.clone(), cancelled: self.cancelled.clone() }
    }

    /// 起動途中なら、実行開始をなるべく早く止める。実際の終了待ちは別スレッドで行う。
    pub fn cancel_start(&self) {
        self.cancelled.store(true, Ordering::Release);
    }

    /// 前の起動が完全に決着するまで、再起動を許可しないための待機。
    pub fn retire(self, graceful: bool, deadline: Instant) {
        if graceful {
            self.wait_or_kill(deadline);
        } else {
            self.kill();
        }
        // まだ spawn に入っていた場合、その child の強制終了も確認してから戻る。
        let _ = self.launch_done.recv();
    }

    /// 終了の手順を送る。このあと `wait_or_kill` を呼ぶ。
    pub fn send_shutdown(&self, id: u64) {
        self.send(json!({"jsonrpc": "2.0", "id": id, "method": "shutdown"}));
        self.send(json!({"jsonrpc": "2.0", "method": "exit"}));
    }

    /// `deadline` まで終了を待ち、終わらなければ強制終了する。
    pub fn wait_or_kill(&self, deadline: Instant) {
        loop {
            {
                let mut proc = lock(&self.proc);
                let running = proc.child.is_some() && matches!(proc.try_wait(), Ok(None));
                if !running || self.cancelled.load(Ordering::Acquire) || Instant::now() >= deadline {
                    self.cancelled.store(true, Ordering::Release);
                    proc.kill();
                    return;
                }
            }
            thread::sleep(Duration::from_millis(10));
        }
    }
}

/// サーバーを起動する。失敗も結果も `events` に `generation` を付けて届く。
pub(super) fn launch(
    mut request: LaunchRequest,
    generation: u64,
    events: Events,
    ctx: egui::Context,
) -> Link {
    let (tx, rx) = channel::<Value>();
    let (launching, launch_done) = channel();
    let proc = Arc::new(Mutex::new(Proc::default()));
    let cancelled = Arc::new(AtomicBool::new(false));
    let link = Link { tx: tx.clone(), proc: proc.clone(), cancelled: cancelled.clone(), launch_done };
    let folders = request.initialize["workspaceFolders"].clone();
    let settings = std::mem::take(&mut request.settings);
    let session = Session { proc, cancelled, tx, settings, folders, generation, events: events.clone(), ctx: ctx.clone() };
    let spawned = thread::Builder::new()
        .name("lsp-read".into())
        .spawn(move || session.run(request, rx, launching));
    if let Err(e) = spawned {
        let reason = crate::i18n::tf("Cannot create a thread: {error}", &[("error", &e)]);
        let _ = events.send((generation, Incoming::Exited { reason, started: false }));
        ctx.request_repaint();
    }
    link
}

/// 読み取りスレッドが持つもの。
struct Session {
    proc: Arc<Mutex<Proc>>,
    cancelled: Arc<AtomicBool>,
    tx: Sender<Value>,
    /// workspace/configuration への返事。
    settings: Value,
    /// workspace/workspaceFolders への返事。
    folders: Value,
    generation: u64,
    events: Events,
    ctx: egui::Context,
}

impl Session {
    fn emit(&self, event: Incoming) {
        let _ = self.events.send((self.generation, event));
        self.ctx.request_repaint();
    }

    fn run(self, mut request: LaunchRequest, rx: Receiver<Value>, launching: Sender<()>) {
        let failed = |reason: String| Incoming::Exited { reason, started: false };
        let cancelled = || failed(crate::i18n::t("Operation cancelled").into_owned());
        if self.cancelled.load(Ordering::Acquire) || !request.authorized() {
            return self.emit(cancelled());
        }
        // JDTLS の作業領域は起動ごとに独立させる。プロセスの読み取りと終了処理が済むまで保持する。
        let _java_cache = if request.kind == ServerKind::Java {
            match discover::prepare_java(&mut request.program) {
                Ok(cache) => Some(cache),
                Err(e) => return self.emit(failed(crate::i18n::tf("Cannot start {program}: {error}", &[
                    ("program", &request.program.program.display()), ("error", &e),
                ]))),
            }
        } else {
            None
        };
        let mut command = Command::new(&request.program.program);
        command
            .args(&request.program.args)
            .envs(request.program.env.iter().map(|(k, v)| (k, v)))
            .current_dir(&request.cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // npm の .cmd などが、作業フォルダーの node を起動しないようにする。
        #[cfg(windows)]
        command.env("NoDefaultCurrentDirectoryInExePath", "1");
        if request.kind == ServerKind::Java {
            // JDTLS は stdio を使う。親環境の接続先を引き継がない。
            command.env_remove("CLIENT_PORT").env_remove("CLIENT_HOST").env_remove("CLIENT_PIPE");
        }
        // 起動前の待ち時間にワークスペースや信頼の状態が変わっていないか、ここでも確認する。
        if self.cancelled.load(Ordering::Acquire) || !request.authorized() {
            return self.emit(cancelled());
        }
        let (mut child, job) = match Job::spawn(&mut command) {
            Ok(spawned) => spawned,
            Err(e) => {
                return self.emit(failed(crate::i18n::tf("Cannot start {program}: {error}", &[("program", &request.program.program.display()), ("error", &e)])));
            }
        };
        let (stdin, stdout, stderr) = (child.stdin.take(), child.stdout.take(), child.stderr.take());
        {
            let mut proc = lock(&self.proc);
            proc.child = Some(child);
            proc.job = Some(job);
            if proc.killed || self.cancelled.load(Ordering::Acquire) {
                proc.kill();
                drop(proc);
                // 起動中に止められた(時間切れなど)。知らせないと、状態が「起動中」のまま残る。
                return self.emit(failed(crate::i18n::t("Connection lost").into_owned()));
            }
        }
        // ここから新たにプロセスを起動することはない。取り外した世代の停止待ちを解放できる。
        drop(launching);
        let (Some(stdin), Some(stdout)) = (stdin, stdout) else {
            lock(&self.proc).kill();
            return self.emit(failed(crate::i18n::t("Cannot open standard input/output").into_owned()));
        };

        let errors = Arc::new(Mutex::new(VecDeque::<String>::new()));
        let log = errors.clone();
        let stderr_thread = stderr.map(|stderr| {
            thread::spawn(move || {
                let mut reader = BufReader::new(stderr);
                let mut line = Vec::new();
                // 長い行の 2 つ目以降の塊は残さない。
                let mut rest = false;
                // 読み続けないと、サーバーがパイプの空きを待って止まる。
                // 改行のない大量の出力でメモリが増え続けないように、区切って読む。
                while reader.by_ref().take(8 * 1024).read_until(b'\n', &mut line).is_ok_and(|n| n > 0) {
                    let text = String::from_utf8_lossy(&line).trim().to_owned();
                    let skip = std::mem::replace(&mut rest, !line.ends_with(b"\n"));
                    line.clear();
                    if skip || text.is_empty() {
                        continue;
                    }
                    let mut log = log.lock().unwrap_or_else(|e| e.into_inner());
                    log.push_back(text.chars().take(200).collect());
                    if log.len() > 8 {
                        log.pop_front();
                    }
                }
            })
        });
        thread::spawn(move || write_loop(stdin, rx));

        let _ = self.tx.send(json!({
            "jsonrpc": "2.0", "id": INITIALIZE_ID, "method": "initialize", "params": request.initialize,
        }));
        let mut reader = BufReader::new(stdout);
        let mut ready = false;
        while let Ok(message) = read_message(&mut reader) {
            if !ready && message.get("method").is_none() && message["id"] == json!(INITIALIZE_ID) {
                if let Some(error) = message.get("error") {
                    let reason = crate::i18n::tf("Initialization failed: {error}", &[("error", &error["message"])]);
                    lock(&self.proc).kill();
                    return self.emit(failed(reason));
                }
                let result = &message["result"];
                if !super::protocol::utf16_positions(&result["capabilities"], result.get("offsetEncoding")) {
                    lock(&self.proc).kill();
                    let reason = crate::i18n::tf("Initialization failed: {error}", &[
                        ("error", &"unsupported position encoding (UTF-16 required)"),
                    ]);
                    return self.emit(failed(reason));
                }
                ready = true;
                let _ = self.tx.send(json!({"jsonrpc": "2.0", "method": "initialized", "params": {}}));
                if request.kind != ServerKind::Rust && self.settings.as_object().is_some_and(|s| !s.is_empty()) {
                    let _ = self.tx.send(json!({
                        "jsonrpc": "2.0", "method": "workspace/didChangeConfiguration",
                        "params": { "settings": &self.settings },
                    }));
                }
                self.emit(Incoming::Ready(message["result"]["capabilities"].clone()));
            } else {
                self.handle(message);
            }
        }
        // 出力が壊れただけでプロセスが残っていることがあるので、少し待ってから止める。
        let deadline = Instant::now() + Duration::from_millis(500);
        let status = loop {
            let mut proc = lock(&self.proc);
            let status = proc.try_wait().ok().flatten();
            if status.is_some() || proc.killed || Instant::now() >= deadline {
                proc.kill();
                break status;
            }
            drop(proc);
            thread::sleep(Duration::from_millis(10));
        };
        if let Some(thread) = stderr_thread
            && status.is_some()
        {
            // プロセスは終わったので、残りはすぐ読み終わる。孫がパイプを握っていても待ちすぎない。
            let until = Instant::now() + Duration::from_millis(200);
            while !thread.is_finished() && Instant::now() < until {
                thread::sleep(Duration::from_millis(5));
            }
        }
        let mut reason = match status {
            Some(status) => crate::i18n::tf("Exited ({status})", &[("status", &status)]),
            None => crate::i18n::t("Connection lost").into_owned(),
        };
        if let Some(line) = errors.lock().unwrap_or_else(|e| e.into_inner()).back() {
            reason = format!("{reason}: {line}");
        }
        self.emit(Incoming::Exited { reason, started: true });
    }

    fn handle(&self, mut message: Value) {
        let method = message.get("method").and_then(Value::as_str).map(str::to_owned);
        match (method, message.get("id").cloned()) {
            // サーバーからの依頼は、画面の更新を待たずにここで返事をする。
            (Some(method), Some(id)) => {
                let reply = match method.as_str() {
                    "workspace/workspaceFolders" => Some(self.folders.clone()),
                    _ => server_request(&method, &message["params"], &self.settings),
                };
                let _ = self.tx.send(match reply {
                    Some(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
                    None => json!({
                        "jsonrpc": "2.0", "id": id,
                        "error": {"code": -32601, "message": "unsupported"},
                    }),
                });
            }
            (Some(method), None) => match method.as_str() {
                "textDocument/publishDiagnostics" => {
                    let params = message["params"].take();
                    let disk = read_for_diagnostics(&params);
                    let _ = self.events.send((self.generation, Incoming::Diagnostics { params, disk }));
                    self.ctx.request_repaint_after(Duration::from_millis(30));
                }
                "$/progress" | "experimental/serverStatus" => {
                    let _ = self.events.send((self.generation, Incoming::Message(message)));
                    // 進み具合は細かく届くので、描き直しはまとめる。
                    self.ctx.request_repaint_after(Duration::from_millis(100));
                }
                "window/showMessage" => self.emit(Incoming::Message(message)),
                _ => {}
            },
            (None, Some(_)) => self.emit(Incoming::Message(message)),
            (None, None) => {}
        }
    }
}

/// サーバーが指定した名前から、クライアントが明示した設定だけを返す。
fn configuration_section(settings: &Value, section: &Value) -> Value {
    if section.is_null() {
        return settings.clone();
    }
    let Some(name) = section.as_str() else { return Value::Null };
    if let Some(value) = settings.get(name) {
        return value.clone();
    }
    name.split('.').try_fold(settings, |value, field| value.get(field))
        .cloned().unwrap_or(Value::Null)
}

fn server_request(method: &str, params: &Value, settings: &Value) -> Option<Value> {
    match method {
        "workspace/configuration" => {
            let items = params["items"].as_array().map_or(&[][..], Vec::as_slice);
            Some(Value::Array(
                items
                    .iter()
                    .map(|item| configuration_section(settings, &item["section"]))
                    .collect(),
            ))
        }
        "workspace/applyEdit" => Some(json!({"applied": false})),
        "client/registerCapability"
        | "client/unregisterCapability"
        | "window/workDoneProgress/create"
        | "window/showMessageRequest"
        | "workspace/codeLens/refresh"
        | "workspace/semanticTokens/refresh"
        | "workspace/inlayHint/refresh"
        | "workspace/diagnostic/refresh" => Some(Value::Null),
        _ => None,
    }
}

fn read_for_diagnostics(params: &Value) -> Option<String> {
    if params["diagnostics"].as_array().is_none_or(Vec::is_empty) {
        return None;
    }
    let path = super::text::uri_to_path(params["uri"].as_str()?)?;
    read_text(&path)
}

/// ファイルを読んで、改行を "\n" にそろえる。大きすぎるものとバイナリは None。
pub fn read_text(path: &Path) -> Option<String> {
    let file = std::fs::File::open(path).ok()?;
    let mut bytes = Vec::new();
    file.take(MAX_DISK_BYTES + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > MAX_DISK_BYTES {
        return None;
    }
    crate::document::decode_lf(&bytes)
}

fn write_loop(mut stdin: ChildStdin, rx: Receiver<Value>) {
    for message in rx {
        let exit = message["method"] == "exit";
        if write_message(&mut stdin, &message).is_err() || exit {
            break;
        }
    }
}

pub fn write_message(out: &mut impl Write, message: &Value) -> io::Result<()> {
    let body = serde_json::to_vec(message)?;
    write!(out, "Content-Length: {}\r\n\r\n", body.len())?;
    out.write_all(&body)?;
    out.flush()
}

pub fn read_message(input: &mut impl BufRead) -> io::Result<Value> {
    let broken = |what: &str| io::Error::new(io::ErrorKind::InvalidData, what.to_owned());
    let mut length = None;
    let mut line = Vec::new();
    loop {
        line.clear();
        if input.by_ref().take(8 * 1024).read_until(b'\n', &mut line)? == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        // 切れた残りを別の行として読むと、区切りを取り違える。
        if !line.ends_with(b"\n") {
            return Err(broken("header too long"));
        }
        let header = String::from_utf8_lossy(&line);
        let header = header.trim();
        if header.is_empty() {
            if length.is_some() {
                break;
            }
            continue;
        }
        if let Some((name, value)) = header.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            length = value.trim().parse::<usize>().ok();
        }
    }
    let length = length.filter(|&n| n <= MAX_MESSAGE_BYTES).ok_or_else(|| broken("bad length"))?;
    let mut body = vec![0; length];
    input.read_exact(&mut body)?;
    serde_json::from_slice(&body).map_err(|_| broken("bad json"))
}
