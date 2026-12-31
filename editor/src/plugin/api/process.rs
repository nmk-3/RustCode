//! 外部プログラムの実行(`process` 権限)。
//!
//! 起動と待ち合わせは別スレッドで行う。子プロセスはジョブに入れ、中止(停止・再読み込み・
//! アプリの終了)や終了のときに、子や孫まで止める。
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, channel, sync_channel};
use std::time::{Duration, Instant};

use encoding_rs::{Decoder, SHIFT_JIS};
use serde_json::{Value, json};

use super::{CallCx, HostCall, HostError, Outcome};
use crate::job::Job;
use crate::plugin::guard::{entry_id, probe_is_safe, verified_under};
#[cfg(windows)]
use crate::plugin::guard::{known_python_launcher, reject_python_launcher};
use crate::plugin::tasks::{RELOAD_DOCUMENTS, TaskSink};

const MAX_ARGS: usize = 256;
const MAX_COMMAND_CHARS: usize = 32_000;
const MAX_STDIN: usize = 16 * 1024 * 1024;
/// `process.exec` で受け取る、標準出力と標準エラーそれぞれの上限。
const MAX_OUTPUT: usize = 8 * 1024 * 1024;
const DEFAULT_TIMEOUT_MS: u64 = 60_000;
const MAX_TIMEOUT_MS: u64 = 60 * 60 * 1000;
/// `process.spawn` で 1 回にまとめて渡す出力の大きさ。
const MAX_CHUNK: usize = 64 * 1024;
const POLL: Duration = Duration::from_millis(10);
/// 終了したあと、残りの出力を待つ時間。
const DRAIN: Duration = Duration::from_secs(2);

struct Spec {
    program: PathBuf,
    args: Vec<String>,
    cwd: PathBuf,
    /// 開いているフォルダーを信頼しているか(していなければ git の環境を固める)。
    trusted_workspace: bool,
    requested_root: PathBuf,
    requested_cwd: PathBuf,
    canonical_root: PathBuf,
    root_id: (u64, u128),
    cwd_id: (u64, u128),
    trust: Option<crate::trust::Trust>,
    workspace_epoch: Arc<AtomicU64>,
    epoch: u64,
}

impl Spec {
    fn authorized(&self) -> bool {
        if self.workspace_epoch.load(Ordering::Acquire) != self.epoch { return false; }
        let Ok((root, cwd)) = verified_under(&self.requested_root, &self.requested_cwd) else { return false };
        root == self.canonical_root && cwd == self.cwd
            && entry_id(&root).is_ok_and(|id| id == self.root_id)
            && entry_id(&cwd).is_ok_and(|id| id == self.cwd_id)
            && (!self.trusted_workspace || self.trust.as_ref().is_some_and(|trust| trust.trusted_now(&root)))
            && self.workspace_epoch.load(Ordering::Acquire) == self.epoch
    }
}

/// パス区切りがあればプラグインのフォルダーが基準。名前だけなら PATH から探す
/// (開いているフォルダーにある同じ名前のプログラムは起動しない)。
///
/// PATH の項目のうち、ネットワークの場所は調べない(つながらないと、UI スレッドが何十秒も止まる)。
/// "D:tool" のようなドライブ名つきの名前は、その場所の「今のフォルダー」を指すので使わない。
#[cfg(windows)]
fn find_program(name: &str, plugin_dir: &Path, path: Option<std::ffi::OsString>) -> Option<PathBuf> {
    if drive_relative(Path::new(name)) {
        return None;
    }
    if name.contains(['/', '\\']) {
        let given = Path::new(name);
        let full = if given.is_absolute() { given.to_path_buf() } else { plugin_dir.join(given) };
        return Some(full);
    }
    if name.contains(':') {
        return None;
    }
    let known_extension = Path::new(name).extension().and_then(|s| s.to_str())
        .is_some_and(|ext| ["exe", "cmd", "bat", "com"].iter().any(|known| ext.eq_ignore_ascii_case(known)));
    let extensions: &[&str] = if known_extension { &[""] }
        else if Path::new(name).extension().is_some() { &["", ".exe", ".cmd", ".bat"] }
        else { &[".exe", ".cmd", ".bat"] };
    let path = path?;
    std::env::split_paths(&path)
        .filter(|dir| dir.is_absolute() && probe_is_safe(dir, None))
        .flat_map(|dir| extensions.iter().map(move |ext| dir.join(format!("{name}{ext}"))))
        .find(|candidate| candidate.is_file() || known_python_launcher(candidate))
}

/// "D:sub\\tool" の形。基準のフォルダーにつながらず、そのドライブの「今のフォルダー」を指す。
fn drive_relative(path: &Path) -> bool {
    matches!(path.components().next(), Some(std::path::Component::Prefix(_))) && !path.is_absolute()
}

fn missing_folder(cwd: &Path) -> HostError {
    HostError::failed(crate::tr!("The working folder does not exist: {path}", path = cwd.display()))
}

fn untrusted_folder(cwd: &Path) -> HostError {
    HostError::failed(crate::tr!("{name}: Untrusted folder", name = cwd.display()))
}

fn spec(cx: &CallCx, command: Vec<String>, cwd: Option<String>) -> Result<Spec, HostError> {
    let mut command = command.into_iter();
    let program = command.next().filter(|p| !p.trim().is_empty());
    let Some(program) = program else {
        return Err(HostError::invalid(crate::tr!("command must be given as [\"program\", \"arg\", ...]")));
    };
    let args: Vec<String> = command.collect();
    if args.len() > MAX_ARGS || args.iter().map(String::len).sum::<usize>() > MAX_COMMAND_CHARS {
        return Err(HostError::limit(crate::tr!("There are too many arguments, or they are too long")));
    }
    let base = cx.call.workspace_root.clone().unwrap_or_else(|| cx.info.dir.clone());
    let cwd = match cwd.filter(|c| !c.is_empty()) {
        Some(cwd) if drive_relative(Path::new(&cwd)) => return Err(missing_folder(Path::new(&cwd))),
        Some(cwd) => base.join(cwd),
        None => base,
    };
    let anchor = cx.call.workspace_root.as_deref();
    let trusted_workspace = anchor.is_some();
    let trust = if trusted_workspace {
        // The UI flag is only a hint. Recheck the actual shared trust store.
        if !cx.call.workspace_trusted {
            return Err(untrusted_folder(&cwd));
        }
        let trust = cx.services.env.workspace_trust.clone();
        #[cfg(test)]
        let trust = trust.or_else(|| Some(crate::trust::Trust::default()));
        let Some(trust) = trust else {
            return Err(untrusted_folder(&cwd));
        };
        Some(trust)
    } else { None };
    let requested_root = anchor.unwrap_or(&cx.info.dir).to_path_buf();
    let requested_cwd = cwd;
    // Without a workspace, only the approved plugin directory is a valid root.
    // Reject lexical outsiders before inspecting any path components.
    let (canonical_root, cwd) = verified_under(&requested_root, &requested_cwd)
        .map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory => missing_folder(&requested_cwd),
            _ if !requested_cwd.starts_with(&requested_root) =>
                HostError::failed(crate::tr!("Locations outside the open folder cannot be used")),
            _ if requested_cwd.components().any(|c| matches!(c, std::path::Component::ParentDir)) =>
                HostError::failed(crate::tr!("Paths containing \"..\" cannot be used")),
            _ => HostError::failed(crate::tr!("Cannot resolve the path")),
        })?;
    if !cwd.is_dir() { return Err(missing_folder(&requested_cwd)); }
    if trust.as_ref().is_some_and(|trust| !trust.trusted_now(&canonical_root)) {
        return Err(untrusted_folder(&cwd));
    }
    let root_id = entry_id(&canonical_root).map_err(|_| missing_folder(&cwd))?;
    let cwd_id = entry_id(&cwd).map_err(|_| missing_folder(&cwd))?;
    let workspace_epoch = cx.services.env.workspace_epoch.clone();
    let epoch = workspace_epoch.load(Ordering::Acquire);
    let path = crate::platform::vcs_lsp::tool_path_env();
    #[cfg(windows)]
    let found = find_program(&program, &cx.info.dir, path);
    #[cfg(not(windows))]
    let found = crate::plugin::runtime::process::resolve::linux_program(&program, &cx.info.dir, path.as_deref(), anchor);
    let found = found.ok_or_else(|| HostError::failed(crate::tr!("Program not found: {program}", program = program)))?;
    let in_plugin = found.starts_with(&cx.info.dir) && !found.components().any(|c| matches!(c, std::path::Component::ParentDir));
    if !probe_is_safe(&found, Some(&cx.info.dir)) && !in_plugin {
        return Err(HostError::failed(crate::tr!("Programs on network locations cannot be started: {path}", path = found.display())));
    }
    #[cfg(windows)]
    reject_python_launcher(&found).map_err(HostError::failed)?;
    Ok(Spec { program: found, args, cwd, trusted_workspace, requested_root, requested_cwd,
        canonical_root, root_id, cwd_id, trust, workspace_epoch, epoch })
}

/// 起動した子プロセス。破棄すると、子や孫まで止める。
struct Running {
    child: Child,
    job: Arc<Job>,
}

/// 環境変数 `name` が、利用者の設定ですでに決まっていなければ設定する。
fn set_default_env(command: &mut Command, name: &str, value: &str) {
    if std::env::var_os(name).is_none() {
        command.env(name, value);
    }
}

/// 信頼していないフォルダーで、リポジトリの設定が別のプログラムを動かさないようにする、git の環境変数。
/// `existing` は、利用者がすでに設定している `GIT_CONFIG_COUNT`(その後ろに足す)。
fn git_environment(existing: usize) -> Vec<(String, String)> {
    let settings = [
        ("core.fsmonitor", "false"),
        ("core.hooksPath", "/dev/null"),
        ("safe.bareRepository", "explicit"),
        ("protocol.ext.allow", "never"),
    ];
    let mut variables = Vec::new();
    for (i, (key, value)) in settings.into_iter().enumerate() {
        variables.push((format!("GIT_CONFIG_KEY_{}", existing + i), key.to_owned()));
        variables.push((format!("GIT_CONFIG_VALUE_{}", existing + i), value.to_owned()));
    }
    variables.push(("GIT_CONFIG_COUNT".to_owned(), (existing + settings.len()).to_string()));
    variables
}

/// 起動するプログラムの環境を整える。開いているフォルダーが、動くプログラムを左右しないようにする。
///
/// - 実行ファイルを探すときに、作業フォルダー(cmd.exe など)を見に行かない。
/// - 信頼していないフォルダーでは、リポジトリの設定が git に別のプログラム(`core.fsmonitor`)や
///   フックを動かさせないようにする。環境変数での設定は、リポジトリの設定より優先される。
pub(crate) fn harden_environment(command: &mut Command, trusted_workspace: bool) {
    #[cfg(windows)]
    command.env("NoDefaultCurrentDirectoryInExePath", "1");
    #[cfg(not(windows))]
    {
        let path = crate::platform::vcs_lsp::tool_path_env().unwrap_or_default();
        let absolute: Vec<_> = std::env::split_paths(&path).filter(|p| probe_is_safe(p, None)).collect();
        let filtered = std::env::join_paths(absolute).ok().filter(|p| !p.is_empty());
        command.env("PATH", filtered.unwrap_or_else(|| "/usr/bin:/bin".into()));
    }
    if trusted_workspace {
        return;
    }
    let existing = std::env::var("GIT_CONFIG_COUNT").ok().and_then(|c| c.parse().ok()).unwrap_or(0);
    command.envs(git_environment(existing));
    set_default_env(command, "GIT_TERMINAL_PROMPT", "0");
}

impl Running {
    fn start(spec: &Spec, stdin: bool, sink: &TaskSink) -> Result<Self, HostError> {
        // 別のスレッドなので、ネットワークの場所でも UI は止まらない。
        if sink.cancelled() {
            return Err(HostError::failed(crate::tr!("Operation cancelled")));
        }
        if !spec.authorized() {
            return Err(untrusted_folder(&spec.cwd));
        }
        let mut command = Command::new(&spec.program);
        command
            .args(&spec.args)
            .current_dir(&spec.cwd)
            .stdin(if stdin { Stdio::piped() } else { Stdio::null() })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        harden_environment(&mut command, spec.trusted_workspace);
        if !spec.trusted_workspace {
            // Do not inherit an unrelated repository context when running
            // without a workspace. This is not an OS sandbox for the program.
            for key in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_COMMON_DIR", "GIT_PREFIX", "GIT_NAMESPACE"] {
                command.env_remove(key);
            }
            command.env("GIT_CEILING_DIRECTORIES", spec.canonical_root.parent().and_then(|parent|
                std::env::join_paths([parent]).ok()).ok_or_else(|| missing_folder(&spec.cwd))?);
        }
        if sink.cancelled() {
            return Err(HostError::failed(crate::tr!("Operation cancelled")));
        }
        if !spec.authorized() {
            return Err(untrusted_folder(&spec.cwd));
        }
        // 止めた状態で作ってジョブに入れてから動かすので、孫のプロセスも必ず止められる。
        // コンソールの窓も出さない。ジョブに入れられなければ起動しない。
        #[cfg(windows)]
        reject_python_launcher(&spec.program).map_err(HostError::failed)?;
        let (child, job) = Job::spawn(&mut command)
            .map_err(|e| HostError::io(crate::tr!("Cannot start {program}: {error}", program = spec.program.display(), error = e)))?;
        let job = Arc::new(job);
        let hook = job.clone();
        sink.on_cancel(move || hook.terminate());
        Ok(Self { child, job })
    }

    fn kill(&mut self) {
        self.job.terminate();
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.kill();
        let _ = self.job.wait(&mut self.child);
    }
}

/// 出力の文字コード。UTF-8 でなければ Shift_JIS(日本語版 Windows のコンソール)とみなす。
fn decode_output(mut bytes: &[u8], truncated: bool) -> String {
    // 上限で文字の途中が切れただけなら、その文字を捨てる(全体を Shift_JIS と取り違えない)。
    if truncated
        && let Err(e) = std::str::from_utf8(bytes)
        && e.error_len().is_none()
    {
        bytes = &bytes[..e.valid_up_to()];
    }
    match std::str::from_utf8(bytes) {
        Ok(text) => text.to_owned(),
        Err(_) if !cfg!(windows) => String::from_utf8_lossy(bytes).into_owned(),
        Err(_) => {
            let (text, bad) = SHIFT_JIS.decode_without_bom_handling(bytes);
            if bad { String::from_utf8_lossy(bytes).into_owned() } else { text.into_owned() }
        }
    }
}

/// 途中で区切られた文字を次の回に回す、`decode_output` の連続版。
#[derive(Default)]
struct StreamDecoder {
    pending: Vec<u8>,
    fallback: Option<Decoder>,
}

impl StreamDecoder {
    fn push(&mut self, bytes: &[u8], last: bool) -> String {
        self.pending.extend_from_slice(bytes);
        if self.fallback.is_none() {
            let valid = match std::str::from_utf8(&self.pending) {
                Ok(_) => Some(self.pending.len()),
                Err(e) if e.error_len().is_none() && !last => Some(e.valid_up_to()),
                Err(_) => None,
            };
            match valid {
                Some(end) => return String::from_utf8_lossy(&self.pending.drain(..end).collect::<Vec<_>>()).into(),
                None => {
                    let encoding = if cfg!(windows) { SHIFT_JIS } else { encoding_rs::UTF_8 };
                    self.fallback = Some(encoding.new_decoder_without_bom_handling());
                }
            }
        }
        let Some(decoder) = &mut self.fallback else { return String::new() };
        let input = std::mem::take(&mut self.pending);
        let mut out = String::with_capacity(decoder.max_utf8_buffer_length(input.len()).unwrap_or(input.len() * 3));
        let _ = decoder.decode_to_string(&input, &mut out, last);
        out
    }
}

/// 上限まで読む。超えた分は読み捨てる(相手が書けずに止まらないように)。
fn read_capped(mut from: impl Read) -> (Vec<u8>, bool) {
    let mut out = Vec::new();
    let mut truncated = false;
    let mut buffer = [0; 16 * 1024];
    while let Ok(n @ 1..) = from.read(&mut buffer) {
        let room = MAX_OUTPUT - out.len();
        out.extend_from_slice(&buffer[..n.min(room)]);
        truncated |= n > room;
    }
    (out, truncated)
}

fn collect<R: Read + Send + 'static>(from: Option<R>) -> Receiver<(Vec<u8>, bool)> {
    let (sender, receiver) = channel();
    if let Some(from) = from {
        std::thread::spawn(move || sender.send(read_capped(from)));
    }
    receiver
}

fn exec(spec: &Spec, stdin: Option<String>, timeout: Duration, sink: &TaskSink) -> Result<Value, HostError> {
    let mut running = Running::start(spec, stdin.is_some(), sink)?;
    if let (Some(input), Some(mut pipe)) = (stdin, running.child.stdin.take()) {
        // 出力を読みながら書かないと、互いに待って止まることがある。
        std::thread::spawn(move || pipe.write_all(input.as_bytes()));
    }
    let stdout = collect(running.child.stdout.take());
    let stderr = collect(running.child.stderr.take());
    let deadline = Instant::now() + timeout;
    let status = loop {
        match running.job.try_wait(&mut running.child) {
            Ok(Some(status)) => break status,
            Ok(None) => {}
            Err(e) => return Err(HostError::io(crate::tr!("Cannot check the process state: {error}", error = e))),
        }
        if sink.cancelled() {
            return Err(HostError::failed(crate::tr!("Cancelled")));
        }
        if Instant::now() >= deadline {
            return Err(HostError::failed(crate::tr!("Cancelled because it did not finish within {seconds} seconds", seconds = timeout.as_secs_f64())));
        }
        std::thread::sleep(POLL);
    };
    // 出力の口を持ったまま残っている子プロセスを止める。
    running.kill();
    let (stdout, cut_out) = stdout.recv_timeout(DRAIN).unwrap_or_default();
    let (stderr, cut_err) = stderr.recv_timeout(DRAIN).unwrap_or_default();
    Ok(json!({
        "code": status.code().unwrap_or(-1),
        "stdout": decode_output(&stdout, cut_out),
        "stderr": decode_output(&stderr, cut_err),
        "truncated": cut_out || cut_err,
    }))
}

/// (標準エラーか, 読んだ内容)。
type Chunk = (bool, Vec<u8>);

fn pump(from: Option<impl Read + Send + 'static>, is_error: bool, to: SyncSender<Chunk>) {
    let Some(mut from) = from else { return };
    std::thread::spawn(move || {
        let mut buffer = vec![0; 16 * 1024];
        while let Ok(n @ 1..) = from.read(&mut buffer) {
            if to.send((is_error, buffer[..n].to_vec())).is_err() {
                break;
            }
        }
    });
}

/// 出力が届くたびに `{type: "stdout"|"stderr", data}` を送り、最後に `{type: "exit", code}` を返す。
fn stream(spec: &Spec, input: Receiver<Vec<u8>>, sink: &TaskSink) -> Result<Value, HostError> {
    let mut running = Running::start(spec, true, sink)?;
    if let Some(mut pipe) = running.child.stdin.take() {
        // 送り口が閉じられると抜けて、相手の標準入力も閉じる。
        std::thread::spawn(move || {
            while let Ok(data) = input.recv() {
                if pipe.write_all(&data).and_then(|()| pipe.flush()).is_err() {
                    break;
                }
            }
        });
    }
    let (sender, chunks) = sync_channel::<Chunk>(64);
    pump(running.child.stdout.take(), false, sender.clone());
    pump(running.child.stderr.take(), true, sender);
    let mut decoders = [StreamDecoder::default(), StreamDecoder::default()];
    let emit = |is_error: bool, text: String| {
        let kind = if is_error { "stderr" } else { "stdout" };
        text.is_empty() || sink.progress(json!({ "type": kind, "data": text }))
    };
    let mut exit: Option<(i32, Instant)> = None;
    let mut next: Option<Chunk> = None;
    loop {
        if sink.cancelled() {
            return Err(HostError::failed(crate::tr!("Cancelled")));
        }
        if exit.is_none() {
            match running.job.try_wait(&mut running.child) {
                Ok(Some(status)) => {
                    running.kill();
                    exit = Some((status.code().unwrap_or(-1), Instant::now() + DRAIN));
                }
                Ok(None) => {}
                Err(e) => return Err(HostError::io(crate::tr!("Cannot check the process state: {error}", error = e))),
            }
        }
        let received = match next.take() {
            Some(chunk) => Ok(chunk),
            None => chunks.recv_timeout(Duration::from_millis(20)),
        };
        match received {
            Ok((is_error, mut data)) => {
                // 続けて届いた同じ出力はまとめて、呼び出しの回数を減らす。
                while data.len() < MAX_CHUNK
                    && let Ok((other, more)) = chunks.try_recv()
                {
                    if other != is_error {
                        next = Some((other, more));
                        break;
                    }
                    data.extend(more);
                }
                let text = decoders[usize::from(is_error)].push(&data, false);
                if !emit(is_error, text) {
                    return Err(HostError::failed(crate::tr!("Cancelled")));
                }
            }
            // 出力がすべて閉じた。
            Err(RecvTimeoutError::Disconnected) if exit.is_some() => break,
            Err(RecvTimeoutError::Disconnected) => std::thread::sleep(POLL),
            Err(RecvTimeoutError::Timeout) => {}
        }
        if exit.is_some_and(|(_, deadline)| Instant::now() >= deadline) {
            break;
        }
    }
    for (index, decoder) in decoders.iter_mut().enumerate() {
        emit(index == 1, decoder.push(&[], true));
    }
    Ok(json!({ "type": "exit", "code": exit.map_or(-1, |e| e.0) }))
}

pub(super) fn handle(cx: &mut CallCx, request: HostCall) -> Result<Outcome, HostError> {
    use HostCall as C;
    let instance = cx.info.instance;
    match request {
        C::ProcessExec { command, cwd, stdin, timeout_ms } => {
            let spec = spec(cx, command, cwd)?;
            if stdin.as_ref().is_some_and(|s| s.len() > MAX_STDIN) {
                return Err(HostError::limit(crate::tr!("stdin is too large")));
            }
            let timeout = Duration::from_millis(timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS).clamp(1, MAX_TIMEOUT_MS));
            let task = cx.services.tasks.spawn(instance, move |sink| {
                if sink.cancelled() {
                    return;
                }
                sink.changes_disk(RELOAD_DOCUMENTS);
                let result = exec(&spec, stdin, timeout, &sink);
                sink.finish(result);
            })?;
            Ok(Outcome::Pending(task))
        }
        C::ProcessSpawn { command, cwd } => {
            let spec = spec(cx, command, cwd)?;
            let sink = cx.services.tasks.open(instance)?;
            let task = sink.task();
            // 起動の前から `process.write` で送れるように、先に受け口を作る。
            let input = cx.services.tasks.open_input(task);
            let started = std::thread::Builder::new().name("plugin-process".into()).spawn(move || {
                if sink.cancelled() {
                    return;
                }
                sink.changes_disk(RELOAD_DOCUMENTS);
                let result = stream(&spec, input, &sink);
                sink.finish(result);
            });
            if let Err(e) = started {
                cx.services.tasks.cancel(instance, task);
                return Err(HostError::io(crate::tr!("Cannot create a thread: {error}", error = e)));
            }
            Ok(Outcome::Stream(task))
        }
        C::ProcessWrite { task, data, close } => {
            if data.len() > MAX_STDIN {
                return Err(HostError::limit(crate::tr!("data is too large")));
            }
            cx.services.tasks.write_input(instance, task, data.into_bytes(), close)?;
            Ok(Outcome::none())
        }
        other => Err(HostError::unavailable(&format!("{other:?}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queued_process_authorization_is_bound_to_trust_and_workspace_generation() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("work");
        std::fs::create_dir(&root).unwrap();
        let (real, cwd) = verified_under(&root, &root).unwrap();
        let trust = crate::trust::Trust::load(None);
        trust.grant(&root).unwrap();
        let id = entry_id(&real).unwrap();
        let epoch = Arc::new(AtomicU64::new(0));
        let spec = Spec { program: PathBuf::new(), args: Vec::new(), cwd,
            trusted_workspace: true, requested_root: root.clone(), requested_cwd: root.clone(),
            canonical_root: real, root_id: id, cwd_id: id, trust: Some(trust.clone()),
            workspace_epoch: epoch.clone(), epoch: 0,
        };
        assert!(spec.authorized());
        trust.revoke(&root).unwrap();
        assert!(!spec.authorized());
        trust.grant(&root).unwrap();
        assert!(spec.authorized());
        // Path spelling alone does not identify the directory.
        std::fs::rename(&root, dir.path().join("old")).unwrap();
        std::fs::create_dir(&root).unwrap();
        assert!(!spec.authorized());
        epoch.fetch_add(1, Ordering::AcqRel);
        assert!(!spec.authorized());
    }

    #[cfg(windows)]
    #[test]
    fn dotted_program_name_can_resolve_an_executable_suffix() {
        let dir = tempfile::tempdir().unwrap();
        let expected = dir.path().join("audit-tool.11.exe");
        std::fs::write(&expected, b"fixture, not executed").unwrap();
        let path = std::env::join_paths([dir.path()]).unwrap();
        assert_eq!(find_program("audit-tool.11", dir.path(), Some(path)), Some(expected));
    }

    #[cfg(windows)]
    #[test]
    fn a_selected_python_manager_shortcut_is_refused_not_replaced() {
        let root = tempfile::tempdir().unwrap();
        let manager = root.path().join("AppData/Local/Python/bin");
        let direct = root.path().join("runtime");
        for dir in [&manager, &direct] {
            std::fs::create_dir_all(dir).unwrap();
            std::fs::write(dir.join("python.exe"), b"ordinary fixture, not executed").unwrap();
        }
        std::fs::write(manager.join("python.exe.__target__"), b"metadata not read").unwrap();
        let search = std::env::join_paths([&manager, &direct]).unwrap();
        let selected = find_program("python", root.path(), Some(search)).unwrap();
        assert_eq!(selected, manager.join("python.exe"));
        assert!(reject_python_launcher(&selected).is_err());
        let selected = find_program(manager.join("python.exe").to_str().unwrap(), root.path(), None).unwrap();
        assert!(reject_python_launcher(&selected).is_err());
        let search = std::env::join_paths([&direct, &manager]).unwrap();
        let selected = find_program("python", root.path(), Some(search)).unwrap();
        assert_eq!(selected, direct.join("python.exe"));
        assert!(reject_python_launcher(&selected).is_ok());
    }

    #[cfg(windows)]
    #[test]
    fn actual_python_app_alias_api_is_refused_when_supplied() {
        let Some(alias) = std::env::var_os("RUSTCODE_TEST_WINDOWS_PYTHON_ALIAS").map(PathBuf::from) else { return };
        let root = tempfile::tempdir().unwrap();
        let search = std::env::join_paths([alias.parent().unwrap()]).unwrap();
        let selected = find_program("python", root.path(), Some(search)).unwrap();
        assert_eq!(selected, alias);
        assert!(reject_python_launcher(&selected).is_err());
        let selected = find_program(alias.to_str().unwrap(), root.path(), None).unwrap();
        assert!(reject_python_launcher(&selected).is_err());
    }

    #[test]
    fn output_split_in_the_middle_of_a_character_is_joined() {
        let mut decoder = StreamDecoder::default();
        let bytes = "日本語".as_bytes();
        let mut out = decoder.push(&bytes[..4], false);
        out += &decoder.push(&bytes[4..], false);
        out += &decoder.push(&[], true);
        assert_eq!(out, "日本語");

        assert_eq!(decode_output(&"日本語".as_bytes()[..7], true), "日本");
    }

    #[test]
    #[cfg(windows)]
    fn windows_console_output_falls_back_to_shift_jis() {
        let mut decoder = StreamDecoder::default();
        let bytes = SHIFT_JIS.encode("日本語の出力").0.into_owned();
        let mut out = decoder.push(&bytes[..3], false);
        out += &decoder.push(&bytes[3..], false);
        out += &decoder.push(&[], true);
        assert_eq!(out, "日本語の出力");
        assert_eq!(decode_output(&bytes, false), "日本語の出力");
        assert_eq!(decode_output(&"日本語".as_bytes()[..7], true), "日本");
    }

    #[test]
    #[cfg(not(windows))]
    fn invalid_linux_output_does_not_switch_the_rest_of_the_stream_to_shift_jis() {
        let mut decoder = StreamDecoder::default();
        let mut out = decoder.push(&[0xb0, 0xe6], false);
        out += &decoder.push(&[0x97, 0xa5], true);
        assert_eq!(out, "�日");
        assert_eq!(decode_output(&[0xb0], false), "�");
    }

    #[cfg(windows)]
    #[test]
    fn programs_are_found_in_path_but_not_in_the_working_folder() {
        let dir = std::env::temp_dir().join(format!("rustcode-find-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        std::fs::write(dir.join("bin/tool.cmd"), "").unwrap();
        let path = std::env::join_paths([Path::new("relative"), &dir.join("bin")]).unwrap();
        let found = find_program("tool", &dir, Some(path.clone()));
        assert_eq!(found, Some(dir.join("bin").join("tool.cmd")));
        assert_eq!(find_program("tool.exe", &dir, Some(path.clone())), None);
        assert_eq!(find_program("Cargo.toml", &dir, Some(path.clone())), None);
        assert_eq!(find_program("bin/tool.cmd", &dir, Some(path)), Some(dir.join("bin/tool.cmd")));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn a_drive_relative_name_does_not_pick_a_file_from_the_current_folder() {
        // "D:Cargo.toml" は、D ドライブの今のフォルダーのファイルを指す。PATH の探索ではないので使わない。
        let current = std::env::current_dir().unwrap();
        let drive = current.to_string_lossy().chars().next().unwrap();
        assert!(current.join("Cargo.toml").is_file(), "this test assumes it runs in the package folder");
        let search = std::env::join_paths([std::env::temp_dir()]).unwrap();
        for name in [format!("{drive}:Cargo.toml"), format!("{drive}:Cargo"), "x:y".to_owned()] {
            assert_eq!(find_program(&name, &std::env::temp_dir(), Some(search.clone())), None, "{name}");
        }
        assert_eq!(find_program(&format!(r"{drive}:sub\tool.exe"), &std::env::temp_dir(), None), None);
    }
}

#[cfg(test)]
mod hardening_tests {
    use super::*;

    #[test]
    fn git_settings_are_appended_after_the_users_own() {
        let variables: std::collections::BTreeMap<_, _> = git_environment(2).into_iter().collect();
        assert_eq!(variables["GIT_CONFIG_COUNT"], "6");
        assert_eq!(variables["GIT_CONFIG_KEY_2"], "core.fsmonitor");
        assert_eq!(variables["GIT_CONFIG_VALUE_2"], "false");
        assert_eq!(variables["GIT_CONFIG_KEY_3"], "core.hooksPath");
        assert!(!variables.contains_key("GIT_CONFIG_KEY_1"), "the user config is not overwritten");
        let mut command = Command::new("x");
        harden_environment(&mut command, true);
        let set: Vec<_> = command.get_envs().map(|(k, _)| k.to_string_lossy().into_owned()).collect();
        #[cfg(windows)]
        assert_eq!(set, ["NoDefaultCurrentDirectoryInExePath"], "git is not touched in trusted folders");
        #[cfg(not(windows))]
        assert_eq!(set, ["PATH"], "git is not touched in trusted folders");
    }
}
