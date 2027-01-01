//! git の実行。必ず UI 以外のスレッドから呼ぶ。
//!
//! ファイル名はできるだけ標準入力で渡す。MSYS2 版の git は、引数の `[` や `{` を
//! 展開することがあるため(`MSYS=noglob` でも止めている)。
use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Child, Command, Output as ChildOutput, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::SystemTime;

use crate::i18n::{t, tf};
use crate::job::Job;
use crate::platform::vcs_lsp;

pub struct Output {
    pub ok: bool,
    pub(super) exit_code: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: String,
}

fn missing() -> String {
    t("Git was not found. Install Git and add it to PATH.").into_owned()
}

pub fn cancelled() -> String {
    t("Operation cancelled").into_owned()
}

/// 実行中の git を止めるための窓口。フックなどが終わらないときに使う。
#[derive(Default)]
pub struct Cancel {
    requested: AtomicBool,
    job: Mutex<Option<Arc<Job>>>,
}

impl Cancel {
    /// 今の(次の)git を、その子ごと止める。
    pub fn cancel(&self) {
        self.requested.store(true, Ordering::SeqCst);
        if let Some(job) = self.job.lock().unwrap_or_else(PoisonError::into_inner).as_ref() {
            job.terminate();
        }
    }

    /// 前の操作への中止が残らないようにする。
    pub fn reset(&self) {
        self.requested.store(false, Ordering::SeqCst);
    }

    fn take(&self) -> bool {
        self.requested.swap(false, Ordering::SeqCst)
    }

    fn hold(&self, job: Option<Arc<Job>>) {
        *self.job.lock().unwrap_or_else(PoisonError::into_inner) = job;
    }
}

thread_local! {
    static CANCEL: RefCell<Option<Arc<Cancel>>> = const { RefCell::new(None) };
}

/// このスレッドで実行する git を、`cancel` で止められるようにする。
pub fn cancellable(cancel: Arc<Cancel>) {
    CANCEL.with_borrow_mut(|slot| *slot = Some(cancel));
}

/// インデックスのロックを持ったまま動くコマンド。
const LOCKING: [&str; 9] = ["add", "commit", "merge", "rebase", "reset", "restore", "rm", "stash", "switch"];

/// 止めた git が残したロックを消す。残すと、次の操作がすべて失敗する。
fn remove_stale_lock(dir: &Path, started: SystemTime) {
    // 作業ツリーを分けている場合、ロックはその作業ツリー専用のフォルダーにある。
    let Some(own) = own_git_dir(dir) else { return };
    let lock = own.join("index.lock");
    // ファイルの時刻は少し粗いので、余裕を持たせる。
    let started = started - std::time::Duration::from_millis(50);
    if std::fs::metadata(&lock).and_then(|m| m.modified()).is_ok_and(|at| at >= started) {
        let _ = std::fs::remove_file(lock);
    }
}

/// PATH の git。なければ、よくある場所を探す。見つからなければ、次の呼び出しでまた探す。
fn program() -> Option<&'static Path> {
    static PROGRAM: OnceLock<PathBuf> = OnceLock::new();
    if let Some(found) = PROGRAM.get() {
        return Some(found);
    }
    let dirs = vcs_lsp::tool_path();
    let candidates = vcs_lsp::executables_on_path(&dirs, "git", &[".exe"]);
    #[cfg(windows)]
    let candidates = candidates.chain([
        PathBuf::from(r"C:\Program Files\Git\cmd\git.exe"),
        PathBuf::from(r"C:\devkitPro\msys2\usr\bin\git.exe"),
    ]);
    let mut candidates = candidates;
    let found = candidates.find(|p| command(p).arg("--version").output().is_ok_and(|o| o.status.success()))?;
    Some(PROGRAM.get_or_init(|| found))
}

fn command(program: &Path) -> Command {
    let mut command = Command::new(program);
    command
        .stdin(Stdio::null())
        .env("GIT_TERMINAL_PROMPT", "0")
        // エラーの文面で状況を見分けるので、英語にする。文字コードの設定は変えない。
        .env("LANGUAGE", "C");
    // 呼び出し元が git の中(フックなど)でも、開いているフォルダーを対象にする。
    for name in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_COMMON_DIR", "GIT_PREFIX", "GIT_NAMESPACE"] {
        command.env_remove(name);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW).env("MSYS", "noglob").env("CYGWIN", "noglob");
    }
    command
}

/// `write` が false なら、インデックスを書き換えない(ほかの git の操作を邪魔しない)。
/// Err は起動できなかった場合と、中止した場合だけ。
pub fn run(dir: &Path, args: &[&str], input: Option<&[u8]>, write: bool) -> Result<Output, String> {
    execute(dir, args, input, write, false, None, &[])
}

/// `trusted` は、信頼されたリポジトリの `status` で、設定されたフィルターもそのまま使う指定。
fn execute(dir: &Path, args: &[&str], input: Option<&[u8]>, write: bool, trusted: bool, deadline: Option<std::time::Instant>, native_paths: &[std::ffi::OsString]) -> Result<Output, String> {
    if deadline.is_some_and(|at| at <= std::time::Instant::now()) { return Err(cancelled()); }
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    if deadline.is_some() { return Err(cancelled()); }
    // An ignore worker is only started after a Git status snapshot has
    // already resolved the executable. Keep the general resolver unchanged.
    let program = program().ok_or_else(missing)?;
    if deadline.is_some_and(|at| at <= std::time::Instant::now()) { return Err(cancelled()); }
    // 中止するのは、フックや通信で長引く書き換えの操作だけ(読み取りが中止を受け取ると、判断を誤る)。
    let cancel = CANCEL.with_borrow(Clone::clone).filter(|_| write);
    if cancel.as_ref().is_some_and(|c| c.take()) {
        return Err(cancelled());
    }
    let mut command = command(program);
    command
        .current_dir(dir)
        // 状態を読むだけで、リポジトリが指定したプログラムが動かないようにする。
        .args(["-c", "core.quotepath=false", "-c", "core.fsmonitor=false", "-c", "color.ui=false"])
        // フォルダーの中に置かれた裸のリポジトリ(設定を自由に書ける)は使わない。
        .args(["-c", "safe.bareRepository=explicit"])
        .arg("--no-pager");
    // A whole-tree stash has no user pathspecs. Git itself uses pathspecs
    // internally to clean and restore untracked files, so global literal
    // mode must not change their meaning. Match only our fixed commands;
    // a future stash with explicit paths must keep literal path handling.
    let whole_tree_stash = input.is_none() && native_paths.is_empty() && (matches!(args,
        ["stash", "push", "--quiet", "--include-untracked"]
        | ["stash", "push", "--quiet", "--include-untracked", "-m", _]
        | ["stash", "pop", "--quiet"]
        | ["stash", "pop", "--quiet", "--index"])
        || matches!(args, ["stash", "apply", "--quiet", "--index", oid]
            if matches!(oid.len(), 40 | 64) && oid.bytes().all(|byte| byte.is_ascii_hexdigit())));
    // check-ignore rejects literal pathspec mode. Its stdin operands are
    // independently validated, NUL-terminated and prefixed with "./".
    if args.first() == Some(&"check-ignore") || whole_tree_stash {
        for name in ["GIT_LITERAL_PATHSPECS", "GIT_NOGLOB_PATHSPECS", "GIT_ICASE_PATHSPECS", "GIT_GLOB_PATHSPECS"] {
            command.env_remove(name);
        }
    } else {
        command.arg("--literal-pathspecs");
    }
    if !write {
        // 開いただけで、フックや署名の検査、取得(部分クローン)のプログラムが動かないようにする。
        command
            .args(["-c", "core.hooksPath=/dev/null", "-c", "log.showSignature=false"])
            .env("GIT_OPTIONAL_LOCKS", "0")
            .env("GIT_NO_LAZY_FETCH", "1")
            .env("GIT_ALLOW_PROTOCOL", "none");
        // `status` は、内容を比べるためにフィルターを実行することがある。
        if !trusted && args.first() == Some(&"status") {
            disable_repo_filters(dir, &mut command)?;
        }
    }
    // The editor always supplies UTF-8 commit messages; do not label them with
    // a different encoding inherited from the repository or global config.
    if args.first() == Some(&"commit") {
        command.args(["-c", "i18n.commitEncoding=UTF-8"]);
    }
    command.args(args).args(native_paths).stdout(Stdio::piped()).stderr(Stdio::piped());
    if input.is_some() {
        command.stdin(Stdio::piped());
    }
    if deadline.is_some_and(|at| at <= std::time::Instant::now()) { return Err(cancelled()); }
    let started = SystemTime::now();
    let failed = |e: std::io::Error| tf("Cannot run git: {error}", &[("error", &e)]);
    // 中止できるようにする。アプリが終わったときに、フックが残らないようにもなる。
    // `cmd\git.exe` はすぐに本体を起動するので、最初からジョブに入れて起動する。
    let (mut child, job): (_, Option<Arc<Job>>) = match &cancel {
        Some(cancel) => {
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            let (child, job) = Job::spawn_detached(&mut command).map_err(failed)?;
            #[cfg(not(any(target_os = "linux", target_os = "macos")))]
            let (child, job) = Job::spawn(&mut command).map_err(failed)?;
            let job = Arc::new(job);
            cancel.hold(Some(job.clone()));
            if cancel.requested.load(Ordering::SeqCst) {
                job.terminate();
            }
            (child, Some(job))
        }
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        None if write || deadline.is_some() => {
            let (child, job) = Job::spawn_detached(&mut command).map_err(failed)?;
            (child, Some(Arc::new(job)))
        }
        #[cfg(windows)]
        None if write || deadline.is_some() => {
            let (child, job) = Job::spawn(&mut command).map_err(failed)?;
            (child, Some(Arc::new(job)))
        }
        _ => (command.spawn().map_err(failed)?, None),
    };
    // 大きな入力と出力が互いに待ち合わないように、書き込みは別スレッドで行う。
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    let bounded = job.is_some();
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    let bounded = false;
    #[cfg(windows)]
    let writer = child.stdin.take().map(|stdin| WindowsInput::start(stdin, input.unwrap_or_default()));
    #[cfg(not(windows))]
    let writer = (!bounded).then(|| child.stdin.take()).flatten().map(|mut stdin| {
        let input = input.unwrap_or_default().to_vec();
        std::thread::spawn(move || {
            let _ = stdin.write_all(&input);
        })
    });
    let output = match &job {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        Some(job) => capture_posix_job(&mut child, job, input.unwrap_or_default(), deadline),
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        Some(job) => capture_job(&mut child, job, deadline),
        None => child.wait_with_output(),
    };
    #[cfg(windows)]
    if let Some(writer) = writer {
        writer.finish(job.as_deref());
    }
    #[cfg(not(windows))]
    if let Some(writer) = writer {
        let _ = writer.join();
    }
    // Cancellation must continue to own the job until all pipe work has stopped.
    if let Some(cancel) = &cancel {
        cancel.hold(None);
    }
    let output = output.map_err(failed)?;
    if let Some(cancel) = &cancel
        && cancel.take()
        && !output.status.success()
    {
        if args.first().is_some_and(|a| LOCKING.contains(a)) {
            remove_stale_lock(dir, started);
        }
        return Err(cancelled());
    }
    if output.status.success() && deadline.is_none()
        && let Some(job) = &job
    {
        job.release();
    }
    let mut stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    if !output.status.success() && stderr.trim().is_empty() {
        // "nothing to commit" のように、理由が標準出力に出るものがある。
        stderr = String::from_utf8_lossy(&output.stdout).into_owned();
    }
    Ok(Output { ok: output.status.success(), exit_code: output.status.code(), stdout: output.stdout, stderr })
}

/// A successful Git process can leave a descendant holding the read end of
/// stdin. Stop synchronous writes after the direct process exits, just as
/// stdout/stderr capture is bounded. Do not kill normal background children.
#[cfg(windows)]
struct WindowsInput {
    stop: Arc<AtomicBool>,
    thread: std::thread::JoinHandle<()>,
}

#[cfg(windows)]
impl WindowsInput {
    fn start(mut stdin: std::process::ChildStdin, input: &[u8]) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = stop.clone();
        let input = input.to_vec();
        let thread = std::thread::spawn(move || {
            let mut rest = input.as_slice();
            while !rest.is_empty() && !worker_stop.load(Ordering::Acquire) {
                let chunk = &rest[..rest.len().min(16 * 1024)];
                match stdin.write(chunk) {
                    Ok(0) => break,
                    Ok(n) => rest = &rest[n..],
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                }
            }
        });
        Self { stop, thread }
    }

    fn finish(self, job: Option<&Job>) {
        use std::os::windows::io::AsRawHandle;
        use std::time::{Duration, Instant};
        use windows_sys::Win32::Foundation::HANDLE;
        // Using the owned JoinHandle keeps the native thread handle alive for
        // every call, including a race in which the worker has just exited.
        #[link(name = "kernel32")]
        unsafe extern "system" { fn CancelSynchronousIo(thread: HANDLE) -> i32; }
        self.stop.store(true, Ordering::Release);
        let cancel_for = |duration| {
            let until = Instant::now() + duration;
            while !self.thread.is_finished() && Instant::now() < until {
                // SAFETY: the handle still belongs to this JoinHandle. Retry
                // because the worker may have passed its stop check but not
                // yet entered the kernel write when the first cancellation ran.
                unsafe { CancelSynchronousIo(self.thread.as_raw_handle()); }
                std::thread::sleep(Duration::from_millis(10));
            }
            self.thread.is_finished()
        };
        if !cancel_for(Duration::from_millis(250)) {
            // Rare driver/cancellation failure: close the job's inherited
            // read ends rather than blocking the UI. The normal successful
            // path never terminates background descendants.
            if let Some(job) = job { job.terminate(); }
            let _ = cancel_for(Duration::from_secs(1));
        }
        if self.thread.is_finished() {
            let _ = self.thread.join();
        }
        // Last resort: dropping a JoinHandle is nonblocking. The stop flag
        // remains set and the thread owns its pipe and bytes, so it can never
        // reference freed state or start another write after cancellation.
    }
}

/// Ignore discovery is read-only and time-bounded. Existing Git mutation jobs
/// still release legitimate background children after success; the short read
/// job never needs any child to outlive the command.
fn wait_git_job(child: &mut Child, job: &Job, deadline: Option<std::time::Instant>) -> io::Result<std::process::ExitStatus> {
    let Some(deadline) = deadline else { return job.wait_releasing_on_success(child); };
    loop {
        match job.try_wait(child) {
            Ok(Some(status)) => {
                job.terminate(); // owned Job, never a raw/reused PID
                return Ok(status);
            }
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            Ok(None) => {
                job.terminate();
                // Do not abandon a potentially unreaped child and start a
                // new ignore worker. Even if the OS is temporarily stuck in
                // uncancellable I/O, the sole Explorer worker remains off
                // the UI thread and owns this job until cleanup completes.
                let _ = job.wait(child);
                return Err(io::ErrorKind::TimedOut.into());
            }
            Err(err) => {
                job.terminate();
                let _ = job.wait(child);
                return Err(err);
            }
        }
    }
}

/// ジョブで回収する間に、標準出力と標準エラーを並行して読み取る。
#[cfg(windows)]
fn capture_job(child: &mut Child, job: &Job, deadline: Option<std::time::Instant>) -> io::Result<ChildOutput> {
    use std::os::windows::io::AsRawHandle;
    use std::time::{Duration, Instant};
    use windows_sys::Win32::System::Pipes::PeekNamedPipe;

    fn drain(mut pipe: impl Read + AsRawHandle, finished: &AtomicBool, cap: usize, strict: bool) -> io::Result<Vec<u8>> {
        let mut bytes = Vec::new();
        let mut truncated = false;
        let mut buffer = [0; 16384];
        let mut ended = None;
        loop {
            let done = finished.load(Ordering::Acquire);
            if done && ended.get_or_insert_with(Instant::now).elapsed() >= Duration::from_millis(250) { break; }
            let mut available = 0u32;
            // Peek does not consume bytes. This is the sole reader, so reading
            // at most the reported bytes cannot wait on an idle descendant.
            let rc = unsafe {
                PeekNamedPipe(pipe.as_raw_handle(), std::ptr::null_mut(), 0, std::ptr::null_mut(), &mut available, std::ptr::null_mut())
            };
            if rc == 0 {
                let err = io::Error::last_os_error();
                if matches!(err.raw_os_error(), Some(109 | 232 | 233)) { break; }
                return Err(err);
            }
            if available == 0 {
                if done { break; }
                std::thread::sleep(Duration::from_millis(10));
                continue;
            }
            let limit = (available as usize).min(buffer.len());
            match pipe.read(&mut buffer[..limit]) {
                Ok(0) => break,
                Ok(n) => {
                    let take = n.min(cap.saturating_sub(bytes.len()));
                    truncated |= take < n;
                    bytes.extend_from_slice(&buffer[..take]);
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) if e.kind() == io::ErrorKind::BrokenPipe => break,
                Err(e) => return Err(e),
            }
        }
        if strict && truncated { return Err(io::ErrorKind::InvalidData.into()); }
        Ok(bytes)
    }

    let stdout = child.stdout.take().ok_or_else(|| io::Error::other("missing stdout"))?;
    let stderr = child.stderr.take().ok_or_else(|| io::Error::other("missing stderr"))?;
    let finished = AtomicBool::new(false);
    let strict = deadline.is_some();
    std::thread::scope(|scope| {
        let output = scope.spawn(|| drain(stdout, &finished, if strict { 256 * 1024 } else { 16 * 1024 * 1024 }, strict));
        let errors = scope.spawn(|| drain(stderr, &finished, if strict { 64 * 1024 } else { 16 * 1024 * 1024 }, strict));
        let status = wait_git_job(child, job, deadline);
        finished.store(true, Ordering::Release);
        if status.is_err() { job.terminate(); }
        let stdout = output.join().map_err(|_| io::Error::other("git stdout reader stopped"))??;
        let stderr = errors.join().map_err(|_| io::Error::other("git stderr reader stopped"))??;
        Ok(ChildOutput { status: status?, stdout, stderr })
    })
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn capture_job(child: &mut Child, job: &Job, deadline: Option<std::time::Instant>) -> io::Result<ChildOutput> {
    fn read_all(pipe: Option<impl Read>) -> io::Result<Vec<u8>> {
        let mut bytes = Vec::new();
        if let Some(mut pipe) = pipe {
            pipe.read_to_end(&mut bytes)?;
        }
        Ok(bytes)
    }
    let (stdout, stderr) = (child.stdout.take(), child.stderr.take());
    std::thread::scope(|scope| {
        let stdout = scope.spawn(move || read_all(stdout));
        let stderr = scope.spawn(move || read_all(stderr));
        let status = match wait_git_job(child, job, deadline) {
            Ok(status) => status,
            Err(error) => {
                job.terminate();
                return Err(error);
            }
        };
        let stdout = stdout.join().map_err(|_| io::Error::other("git stdout reader stopped"))??;
        let stderr = stderr.join().map_err(|_| io::Error::other("git stderr reader stopped"))??;
        Ok(ChildOutput { status, stdout, stderr })
    })
}

/// On POSIX successful jobs release their process group. A surviving process may keep a pipe
/// open. Stop draining after the direct child exits; never signal an already reaped PID.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn capture_posix_job(child: &mut Child, job: &Job, input: &[u8], deadline: Option<std::time::Instant>) -> io::Result<ChildOutput> {
    use std::os::fd::{AsRawFd, BorrowedFd, AsFd};
    use std::time::{Duration, Instant};

    fn nonblocking(fd: BorrowedFd<'_>) -> io::Result<()> {
        // SAFETY: the borrowed pipe remains open for both fcntl calls.
        let flags = unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_GETFL) };
        if flags < 0 || unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    fn ready(pipe: &impl AsFd, interest: i16) -> io::Result<()> {
        let mut item = libc::pollfd { fd: pipe.as_fd().as_raw_fd(), events: interest, revents: 0 };
        // Bounded wait: an idle descendant cannot keep the reader alive indefinitely.
        if unsafe { libc::poll(&mut item, 1, 100) } < 0 {
            let e = io::Error::last_os_error();
            if e.kind() != io::ErrorKind::Interrupted { return Err(e); }
        }
        Ok(())
    }

    fn drain(mut pipe: impl Read + AsFd, finished: &AtomicBool, cap: usize, strict: bool) -> io::Result<Vec<u8>> {
        let mut bytes = Vec::new();
        let mut truncated = false;
        let mut buffer = [0; 16384];
        let mut ended = None;
        loop {
            let done = finished.load(Ordering::Acquire);
            if done && ended.get_or_insert_with(Instant::now).elapsed() >= Duration::from_millis(250) { break; }
            match pipe.read(&mut buffer) {
                Ok(0) => break,
                Ok(n) => {
                    // Output from mutation commands is diagnostic, not document content.
                    let take = n.min(cap.saturating_sub(bytes.len()));
                    truncated |= take < n;
                    bytes.extend_from_slice(&buffer[..take]);
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    if done { break; }
                    ready(&pipe, libc::POLLIN)?;
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            }
        }
        if strict && truncated { return Err(io::ErrorKind::InvalidData.into()); }
        Ok(bytes)
    }

    let stdout = child.stdout.take().ok_or_else(|| io::Error::other("missing stdout"))?;
    let stderr = child.stderr.take().ok_or_else(|| io::Error::other("missing stderr"))?;
    let stdin = child.stdin.take();
    let setup = nonblocking(stdout.as_fd()).and_then(|()| nonblocking(stderr.as_fd()))
        .and_then(|()| stdin.as_ref().map_or(Ok(()), |p| nonblocking(p.as_fd())));
    if let Err(err) = setup { job.terminate(); let _ = job.wait(child); return Err(err); }
    let finished = AtomicBool::new(false);
    let strict = deadline.is_some();
    std::thread::scope(|scope| {
        let output = scope.spawn(|| drain(stdout, &finished, if strict { 256 * 1024 } else { 16 * 1024 * 1024 }, strict));
        let errors = scope.spawn(|| drain(stderr, &finished, if strict { 64 * 1024 } else { 16 * 1024 * 1024 }, strict));
        if let Some(mut pipe) = stdin {
            let finished = &finished;
            scope.spawn(move || {
                let mut rest = input;
                while !rest.is_empty() && !finished.load(Ordering::Acquire) {
                    match pipe.write(rest) {
                        Ok(0) => break,
                        Ok(n) => rest = &rest[n..],
                        Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                            if ready(&pipe, libc::POLLOUT).is_err() { break; }
                        }
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                        Err(_) => break,
                    }
                }
            });
        }
        let status = wait_git_job(child, job, deadline);
        finished.store(true, Ordering::Release);
        if status.is_err() { job.terminate(); }
        let stdout = output.join().map_err(|_| io::Error::other("git stdout reader stopped"))??;
        let stderr = errors.join().map_err(|_| io::Error::other("git stderr reader stopped"))??;
        Ok(ChildOutput { status: status?, stdout, stderr })
    })
}

/// 信頼されたリポジトリの読み取り。
pub fn read_trusted(dir: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let out = execute(dir, args, None, false, true, None, &[])?;
    if out.ok { Ok(out.stdout) } else { Err(out.stderr) }
}

/// git のフックの名前。
const HOOKS: [&str; 20] = [
    "applypatch-msg",
    "pre-applypatch",
    "post-applypatch",
    "pre-commit",
    "pre-merge-commit",
    "prepare-commit-msg",
    "commit-msg",
    "post-commit",
    "pre-rebase",
    "post-checkout",
    "post-merge",
    "pre-push",
    "reference-transaction",
    "pre-auto-gc",
    "post-rewrite",
    "post-index-change",
    "fsmonitor-watchman",
    "sendemail-validate",
    "push-to-checkout",
    "proc-receive",
];

/// リポジトリの中の設定とフックのうち、書き換えの操作で実行されるもの。信頼の確認に出す。
/// 利用者自身の設定と同じものは含めない。
pub fn repo_programs(dir: &Path) -> Result<Vec<String>, String> {
    let out = run(dir, &["config", "--null", "--show-scope", "--list"], None, false)?;
    if !out.ok {
        return Err(out.stderr);
    }
    let (mut found, hooks) = configured_programs(&out.stdout, dir);
    // 作業ツリーの中のフックのフォルダーは、切り替えや取り込みで中身が現れる。
    // 今は空でも、指定そのものを確認の対象にする。
    let mut fillable = None;
    let folder = match hooks {
        Hooks::Default => match git_dir(dir) {
            Some(git) => Some(git.join("hooks")),
            None => {
                // `.git` があるのに場所が分からなければ、安全な側に倒す。
                if dir.join(".git").exists() {
                    found.push(t("Hooks (location unknown)").into_owned());
                }
                None
            }
        },
        // 利用者自身の設定のフックは、そのまま信じる。
        Hooks::Own => None,
        Hooks::Repo(value) => {
            let path = native(&value);
            if value == "/dev/null" {
                None
            } else if !path.is_absolute() && value.starts_with(['~', '/', '%']) {
                found.push(format!("core.hooksPath = {value}"));
                None
            } else {
                let folder = dir.join(path);
                let flat = normalized(&folder);
                if flat.starts_with(normalized(dir)) && !flat.starts_with(normalized(&dir.join(".git"))) {
                    fillable = Some(format!("core.hooksPath = {value}"));
                }
                Some(folder)
            }
        }
    };
    if let Some(entries) = folder.and_then(|f| std::fs::read_dir(f).ok()) {
        let mut hooks: Vec<String> = entries
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                // Windows はファイル名の大文字と小文字を区別しないので、`Pre-Commit` も実行される。
                let lower = name.to_ascii_lowercase();
                let stem = lower.strip_suffix(".exe").unwrap_or(&lower);
                HOOKS.contains(&stem).then(|| tf("Hook: {name}", &[("name", &name)]))
            })
            .collect();
        hooks.sort();
        if !hooks.is_empty() {
            fillable = None;
        }
        found.extend(hooks);
    }
    found.extend(fillable);
    Ok(found)
}

/// フックのフォルダーを決めている設定。
#[derive(PartialEq, Eq, Debug)]
enum Hooks {
    Default,
    Own,
    Repo(String),
}

/// `git config --null --show-scope --list` の出力を、(範囲, 名前, 値) にする。
fn entries(output: &[u8]) -> Vec<(String, String, String)> {
    let mut fields = output.split(|&b| b == 0).map(String::from_utf8_lossy);
    let mut found = Vec::new();
    while let (Some(scope), Some(entry)) = (fields.next(), fields.next()) {
        let (key, value) = entry.split_once('\n').unwrap_or((&entry, ""));
        found.push((scope.into_owned(), key.to_owned(), value.to_owned()));
    }
    found
}

/// 値がプログラムとして実行される設定か。`key` はセクションと変数名が小文字。
fn runs_program(key: &str, value: &str) -> bool {
    let (section, rest) = key.split_once('.').unwrap_or((key, ""));
    let variable = rest.rsplit_once('.').map_or(rest, |(_, v)| v);
    match section {
        "filter" => matches!(variable, "clean" | "smudge" | "process") && !value.is_empty(),
        "merge" => variable == "driver",
        "diff" => rest == "external" || variable == "command",
        // 拡張と転送の代理は、git-lfs から別のプログラムを動かす。
        "lfs" => {
            rest.starts_with("extension.")
                || rest.starts_with("customtransfer.")
                || variable == "standalonetransferagent"
        }
        // 外部の転送ヘルパー(`git remote-<名前>`)や `git lfs` は、別名の定義でも動く。
        "alias" => {
            rest.starts_with("remote-") || rest.starts_with("credential-") || rest == "lfs" || rest.starts_with("lfs.")
        }
        "hook" => variable == "command",
        "gpg" => variable == "program" || variable == "defaultkeycommand",
        "core" => matches!(rest, "sshcommand" | "askpass" | "gitproxy" | "alternaterefscommand"),
        "credential" => variable == "helper" && !value.is_empty(),
        "remote" => {
            matches!(variable, "uploadpack" | "receivepack" | "vcs")
                || matches!(variable, "url" | "pushurl") && value.contains("::")
        }
        "url" => matches!(variable, "insteadof" | "pushinsteadof") && rest.contains("::"),
        "protocol" => variable == "allow",
        "submodule" => rest == "recurse" && value != "false",
        // ブランチを切り替えると、別の設定が読み込まれる。
        "includeif" => rest.starts_with("onbranch:"),
        _ => false,
    }
}

fn configured_programs(output: &[u8], top: &Path) -> (Vec<String>, Hooks) {
    let mut entries = entries(output);
    // この実行だけの指定(`-c`)は、リポジトリの設定でも利用者の設定でもない。
    entries.retain(|e| e.0 != "command");
    let local = |scope: &str| matches!(scope, "local" | "worktree");
    let own: HashMap<&str, &str> =
        entries.iter().filter(|e| !local(&e.0)).map(|e| (e.1.as_str(), e.2.as_str())).collect();
    let mut found = Vec::new();
    let mut hooks = Hooks::Default;
    // `url.<base>.insteadOf` で、送受信の先が作業ツリーの中に書き換わるか。
    let redirects_inside = |key: &str, prefix: &str| {
        let Some((base, variable)) = key.strip_prefix("url.").and_then(|k| k.rsplit_once('.')) else { return false };
        matches!(variable, "insteadof" | "pushinsteadof")
            && (points_inside(top, base)
                || entries.iter().filter(|e| is_remote_url(&e.1)).any(|e| {
                    e.2.strip_prefix(prefix).is_some_and(|rest| points_inside(top, &format!("{base}{rest}")))
                }))
    };
    // `branch.<名前>.remote` などは、リモートの名前の代わりに、パスも書ける。
    let path_as_remote = |key: &str, value: &str| {
        let names_remote = key == "remote.pushdefault"
            || key.starts_with("branch.") && (key.ends_with(".remote") || key.ends_with(".pushremote"));
        // "." は、このリポジトリ自身。定義のあるリモート名は、上の URL の検査で見る。
        names_remote
            && value != "."
            && !entries.iter().any(|e| e.1.strip_prefix("remote.").and_then(|k| k.strip_suffix(".url")) == Some(value))
            && (value.contains(['/', '\\']) || top.join(value).exists())
            && points_inside(top, value)
    };
    for (scope, key, value) in &entries {
        if key == "core.hookspath" {
            // 後の指定が効く。
            hooks = if local(scope) { Hooks::Repo(value.clone()) } else { Hooks::Own };
        } else if local(scope)
            && (runs_program(key, value)
                || is_remote_url(key) && points_inside(top, value)
                || redirects_inside(key, value)
                || path_as_remote(key, value))
            && own.get(key.as_str()) != Some(&value.as_str())
        {
            let line = format!("{key} = {value}");
            match line.char_indices().nth(120) {
                Some((i, _)) => found.push(format!("{}…", &line[..i])),
                None => found.push(line),
            }
        }
    }
    (found, hooks)
}

fn is_remote_url(key: &str) -> bool {
    key.starts_with("remote.") && (key.ends_with(".url") || key.ends_with(".pushurl"))
}

/// 作業ツリーの中にあるリポジトリを指す URL。送受信すると、そのリポジトリのフックが動くので、
/// 展開した書庫などに仕込まれていると危ない。
fn points_inside(top: &Path, url: &str) -> bool {
    let file = url.get(..7).filter(|scheme| scheme.eq_ignore_ascii_case("file://")).map(|_| &url[7..]);
    // git は、URL の "%XX" を文字に戻してから使う。
    let file = file.map(percent_decoded);
    let path = match file.as_deref() {
        // "file:///D:/x" は "D:/x"。
        #[cfg(windows)]
        Some(rest) if rest.starts_with('/') && rest.as_bytes().get(2) == Some(&b':') => &rest[1..],
        Some(rest) => rest,
        // "https://…" や "host:path" の形は、ネットワークの先。
        None if url.contains("://") => return false,
        None if url.split_once(':').is_some_and(|(host, _)| host.len() > 1 && !host.contains(['/', '\\'])) => {
            return false;
        }
        None => url,
    };
    normalized(&top.join(native(path))).starts_with(normalized(top))
}

fn percent_decoded(text: &str) -> String {
    let bytes = text.as_bytes();
    let hex = |i: usize| bytes.get(i).and_then(|&b| char::from(b).to_digit(16));
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match (bytes[i], hex(i + 1), hex(i + 2)) {
            (b'%', Some(high), Some(low)) => {
                out.push((high * 16 + low) as u8);
                i += 3;
            }
            (byte, ..) => {
                out.push(byte);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// ".." をたどった形。比べるためのもので、Windows では小文字にする。
fn normalized(path: &Path) -> PathBuf {
    let mut parts = PathBuf::new();
    for part in path.components() {
        match part {
            Component::ParentDir => {
                parts.pop();
            }
            Component::CurDir => {}
            part => parts.push(part),
        }
    }
    if cfg!(windows) { PathBuf::from(parts.to_string_lossy().to_lowercase()) } else { parts }
}

/// MSYS の "/d/..." は "d:/..." にする。
pub(super) fn native(path: &str) -> PathBuf {
    let bytes = path.as_bytes();
    if cfg!(windows) && bytes.len() >= 3 && bytes[0] == b'/' && bytes[1].is_ascii_alphabetic() && bytes[2] == b'/' {
        return PathBuf::from(format!("{}:{}", &path[1..2], &path[2..]));
    }
    PathBuf::from(path)
}

/// Small Git control files are only hints. Reject links, special files and
/// excessive content; recheck the opened handle rather than trusting just the name.
pub(super) fn read_metadata_text(path: &Path, limit: u64) -> io::Result<String> {
    fn regular(meta: &std::fs::Metadata) -> bool {
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if meta.file_attributes() & 0x400 != 0 { return false; } // FILE_ATTRIBUTE_REPARSE_POINT
        }
        meta.is_file()
    }
    let check = |meta: std::fs::Metadata| {
        if regular(&meta) && meta.len() <= limit { Ok(()) } else { Err(io::ErrorKind::InvalidData) }
    };
    check(std::fs::symlink_metadata(path)?)?;
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x0020_0000); // FILE_FLAG_OPEN_REPARSE_POINT
    }
    let file = options.open(path)?;
    check(file.metadata()?)?;
    let mut text = String::new();
    file.take(limit + 1).read_to_string(&mut text)?;
    if text.len() as u64 > limit { return Err(io::ErrorKind::InvalidData.into()); }
    Ok(text)
}

const MAX_GIT_PATH_BYTES: u64 = 64 * 1024;

/// この作業ツリーの git のフォルダー(`index` や `HEAD` がある)。
pub(super) fn own_git_dir(top: &Path) -> Option<PathBuf> {
    let dot = top.join(".git");
    if dot.is_dir() {
        return Some(dot);
    }
    let text = read_metadata_text(&dot, MAX_GIT_PATH_BYTES).ok()?;
    Some(top.join(native(text.strip_prefix("gitdir:")?.trim())))
}

/// 共有の `.git` フォルダー。作業ツリーを分けている場合は `.git` がファイルになる。
fn git_dir(top: &Path) -> Option<PathBuf> {
    let own = own_git_dir(top)?;
    if own == top.join(".git") && own.is_dir() {
        return Some(own);
    }
    let common = match read_metadata_text(&own.join("commondir"), MAX_GIT_PATH_BYTES) {
        Ok(common) => own.join(native(common.trim())),
        Err(e) if e.kind() == io::ErrorKind::NotFound => own,
        Err(_) => return None,
    };
    common.is_dir().then_some(common)
}

/// リポジトリの中の設定だけにあるフィルターを、この実行では無効にする。
/// 利用者自身の設定(`git lfs install` など)のフィルターは、そのまま使う。
fn disable_repo_filters(dir: &Path, command: &mut Command) -> Result<(), String> {
    let query = ["config", "--null", "--show-scope", "--get-regexp", "^(filter|lfs)[.]"];
    let output = run(dir, &query, None, false)?;
    // For --get-regexp, only exit 1 with no output means no matching keys.
    // A configuration error is not evidence that no overrides are needed.
    if !output.ok {
        return if output.exit_code == Some(1) && output.stdout.is_empty() && output.stderr.is_empty() {
            Ok(())
        } else {
            Err(cancelled())
        };
    }
    let valid = std::str::from_utf8(&output.stdout).map_err(|_| cancelled())?;
    let names = repo_filters(valid);
    if names.is_empty() {
        return Ok(());
    }
    // `-c` は名前に "=" があると分けられないので、環境変数で渡す。
    let mut count: usize = std::env::var("GIT_CONFIG_COUNT").ok().and_then(|c| c.parse().ok()).unwrap_or(0);
    for name in names {
        for (variable, value) in [("clean", ""), ("smudge", ""), ("process", ""), ("required", "false")] {
            command
                .env(format!("GIT_CONFIG_KEY_{count}"), format!("filter.{name}.{variable}"))
                .env(format!("GIT_CONFIG_VALUE_{count}"), value);
            count += 1;
        }
    }
    command.env("GIT_CONFIG_COUNT", count.to_string());
    Ok(())
}

/// `git config --null --show-scope --get-regexp` の出力から、信用できないフィルターの名前を選ぶ。
fn repo_filters(output: &str) -> Vec<String> {
    let mut fields = output.split('\0');
    let mut own = HashMap::new();
    let mut repo = Vec::new();
    while let (Some(scope), Some(entry)) = (fields.next(), fields.next()) {
        let (key, value) = entry.split_once('\n').unwrap_or((entry, ""));
        if matches!(scope, "local" | "worktree") {
            repo.push((key.to_owned(), value.to_owned()));
        } else {
            own.insert(key.to_owned(), value.to_owned());
        }
    }
    let mut names = BTreeSet::new();
    for (key, value) in repo {
        // LFS の拡張などは、フィルターの中から別のプログラムを動かす。
        if key.starts_with("lfs.") && runs_program(&key, &value) {
            names.insert("lfs".to_owned());
        }
        if let Some((name, variable)) = key.strip_prefix("filter.").and_then(|k| k.rsplit_once('.'))
            && matches!(variable, "clean" | "smudge" | "process")
            && own.get(&key) != Some(&value)
        {
            names.insert(name.to_owned());
        }
    }
    names.into_iter().collect()
}

/// 読み取り。失敗したら git の言い分を返す。
pub fn read(dir: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let out = run(dir, args, None, false)?;
    if out.ok { Ok(out.stdout) } else { Err(out.stderr) }
}

/// Only read-only ignore discovery uses this deadline. In particular do not
/// route check-ignore through the mutation API to get process containment.
pub(super) fn bounded_read(dir: &Path, args: &[&str], input: Option<&[u8]>, deadline: std::time::Instant) -> Result<Output, String> {
    match (args, input) {
        (["rev-parse", "--is-inside-work-tree", "--show-cdup", "--absolute-git-dir"], None)
        | (["check-ignore", "-z", "--stdin"], Some(_))
        | (["check-ignore", "--no-index", "-z", "--stdin"], Some(_)) => {}
        _ => return Err(cancelled()),
    }
    execute(dir, args, input, false, false, Some(deadline), &[])
}

/// Limited exact native pathspec read for the check-ignore glob corner case.
/// All paths follow a fixed --, and execute applies --literal-pathspecs.
pub(super) fn bounded_tracked_paths(dir: &Path, paths: &[std::ffi::OsString], deadline: std::time::Instant) -> Result<Output, String> {
    if paths.is_empty() || paths.iter().map(|p| p.as_encoded_bytes().len() + 3).sum::<usize>() > 12 * 1024 {
        return Err(cancelled());
    }
    execute(dir, &["ls-files", "--cached", "-z", "--"], None, false, false, Some(deadline), paths)
}

/// 書き換え。
pub fn write(dir: &Path, args: &[&str], input: Option<&[u8]>) -> Result<Vec<u8>, String> {
    let out = run(dir, args, input, true)?;
    if out.ok { Ok(out.stdout) } else { Err(out.stderr) }
}

/// パスの一覧を標準入力で受け取る操作(`add` `reset` `restore` `rm`)。
pub fn write_paths(dir: &Path, args: &[&str], paths: &[String]) -> Result<(), String> {
    if paths.is_empty() {
        return Ok(());
    }
    let input: Vec<u8> = paths.iter().flat_map(|p| p.bytes().chain([0])).collect();
    let args: Vec<&str> =
        args.iter().copied().chain(["--pathspec-from-file=-", "--pathspec-file-nul"]).collect();
    write(dir, &args, Some(&input)).map(|_| ())
}

/// `HEAD:パス` や `:パス`(インデックス)の中身。存在しないものは None。
pub fn blobs(dir: &Path, specs: &[String]) -> Result<Vec<Option<Vec<u8>>>, String> {
    let input: Vec<u8> = specs.iter().flat_map(|s| s.bytes().chain(*b"\n")).collect();
    let out = run(dir, &["cat-file", "--batch"], Some(&input), false)?;
    if !out.ok {
        return Err(out.stderr);
    }
    let mut rest = out.stdout.as_slice();
    Ok(specs.iter().map(|_| next_blob(&mut rest)).collect())
}

pub(super) enum BlobBatch {
    Ready(Vec<Option<Vec<u8>>>),
    TooLarge,
}

/// Check sizes before fetching contents and fetch by the immutable object IDs we checked.
/// A concurrent change to HEAD or the index must not invalidate the size check.
pub(super) fn bounded_blobs(dir: &Path, specs: &[String], max: usize) -> Result<BlobBatch, String> {
    if specs.is_empty() {
        return Ok(BlobBatch::Ready(Vec::new()));
    }
    let input: Vec<u8> = specs.iter().flat_map(|s| s.bytes().chain(*b"\n")).collect();
    let out = run(dir, &["cat-file", "--batch-check"], Some(&input), false)?;
    if !out.ok {
        return Err(out.stderr);
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut headers = text.lines();
    let mut ids = Vec::new();
    let mut present = Vec::with_capacity(specs.len());
    let invalid = || "Unexpected git cat-file response".to_owned();
    for _ in specs {
        let line = headers.next().ok_or_else(invalid)?;
        if line.ends_with(" missing") || line.ends_with(" ambiguous") {
            present.push(false);
            continue;
        }
        let mut fields = line.split(' ');
        let (Some(id), Some(kind), Some(size), None) = (fields.next(), fields.next(), fields.next(), fields.next()) else {
            return Err(invalid());
        };
        let size: u64 = size.parse().map_err(|_| invalid())?;
        let blob = kind == "blob";
        if blob {
            if size > max as u64 {
                return Ok(BlobBatch::TooLarge);
            }
            ids.push(id.to_owned());
        }
        present.push(blob);
    }
    if headers.next().is_some() {
        return Err(invalid());
    }
    let mut data = if ids.is_empty() { Vec::new() } else { blobs(dir, &ids)? }.into_iter();
    Ok(BlobBatch::Ready(present.into_iter().map(|p| if p { data.next().flatten() } else { None }).collect()))
}

/// `cat-file --batch` の 1 件分: "<id> blob <大きさ>\n<中身>\n"、または "<指定> missing\n"。
fn next_blob(rest: &mut &[u8]) -> Option<Vec<u8>> {
    let end = rest.iter().position(|&b| b == b'\n')?;
    let header = String::from_utf8_lossy(&rest[..end]).into_owned();
    *rest = &rest[end + 1..];
    let mut fields = header.rsplitn(3, ' ');
    let size: usize = fields.next()?.parse().ok()?;
    let kind = fields.next()?;
    let content = rest.get(..size)?.to_vec();
    *rest = rest.get(size + 1..).unwrap_or_default();
    (kind == "blob").then_some(content)
}

/// git のエラーを、通知に出せる長さにまとめる。
pub fn describe(stderr: &str) -> String {
    let text = stderr
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with("hint:"))
        .map(|l| l.strip_prefix("error: ").or_else(|| l.strip_prefix("fatal: ")).unwrap_or(l))
        .take(6)
        .collect::<Vec<_>>()
        .join("\n");
    match text.char_indices().nth(400) {
        Some((i, _)) => format!("{}…", &text[..i]),
        None => text,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn bounded_job_pipes_round_trip_normal_large_input() {
        let mut command = Command::new("/bin/cat");
        command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let (mut child, job) = Job::spawn(&mut command).unwrap();
        let data = vec![b'x'; 512 * 1024];
        let out = capture_posix_job(&mut child, &job, &data, None).unwrap();
        assert!(out.status.success());
        assert_eq!(out.stdout, data);
        assert!(out.stderr.is_empty());
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn short_read_job_deadline_and_output_limit() {
        use std::time::{Duration, Instant};
        let mut command = Command::new("/bin/sleep");
        command.arg("5").stdout(Stdio::piped()).stderr(Stdio::piped());
        let started = Instant::now();
        let (mut child, job) = Job::spawn(&mut command).unwrap();
        let err = capture_posix_job(&mut child, &job, &[], Some(started + Duration::from_millis(150))).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
        assert!(started.elapsed() < Duration::from_secs(3));
        let mut command = Command::new("/bin/cat");
        command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let (mut child, job) = Job::spawn(&mut command).unwrap();
        let data = vec![b'x'; 512 * 1024];
        let err = capture_posix_job(&mut child, &job, &data, Some(Instant::now() + Duration::from_secs(3))).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    }

    #[cfg(windows)]
    #[test]
    fn windows_short_read_deadline_and_output_limit() {
        use std::time::{Duration, Instant};
        const MODE: &str = "RUSTCODE_TEST_GIT_SHORT_READ_MODE";
        const TEST: &str = "windows_short_read_deadline_and_output_limit";
        match std::env::var(MODE).as_deref() {
            Ok("wait") => { std::thread::sleep(Duration::from_secs(10)); return; }
            Ok("output") => {
                use std::io::Write;
                std::io::stdout().write_all(&vec![b'x'; 512 * 1024]).unwrap();
                return;
            }
            _ => {}
        }
        let run = |mode, duration| {
            let mut command = Command::new(std::env::current_exe().unwrap());
            command.env(MODE, mode).args([TEST, "--nocapture"])
                .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
            let (mut child, job) = Job::spawn(&mut command).unwrap();
            capture_job(&mut child, &job, Some(Instant::now() + duration)).unwrap_err().kind()
        };
        assert_eq!(run("wait", Duration::from_millis(500)), io::ErrorKind::TimedOut);
        assert_eq!(run("output", Duration::from_secs(8)), io::ErrorKind::InvalidData);
    }

    #[cfg(windows)]
    #[test]
    #[allow(clippy::zombie_processes)] // deliberately inherited descendant; isolated outer job reaps it
    fn windows_job_capture_does_not_wait_for_inherited_output_handles() {
        use std::time::{Duration, Instant};
        const MODE: &str = "RUSTCODE_TEST_WINDOWS_GIT_CAPTURE_MODE";
        const TEST: &str = "windows_job_capture_does_not_wait_for_inherited_output_handles";
        match std::env::var(MODE).as_deref() {
            Ok("descendant") => {
                std::thread::sleep(Duration::from_secs(30));
                return;
            }
            Ok("direct") => {
                let _child = Command::new(std::env::current_exe().unwrap())
                    .env(MODE, "descendant").args([TEST, "--nocapture"]).spawn().unwrap();
                println!("DIRECT_GIT_CHILD_DONE");
                return;
            }
            _ => {}
        }
        let mut command = Command::new(std::env::current_exe().unwrap());
        command.env(MODE, "direct").args([TEST, "--nocapture"])
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let started = Instant::now();
        let (mut child, job) = Job::spawn(&mut command).unwrap();
        // Neither direct child nor its descendant reads stdin; this is larger
        // than a pipe buffer and forces the input writer to wait.
        let writer = WindowsInput::start(child.stdin.take().unwrap(), &vec![b'x'; 512 * 1024]);
        let result = capture_job(&mut child, &job, None);
        writer.finish(Some(&job));
        // This isolated test owns the descendant; always stop it afterward.
        job.terminate();
        let result = result.unwrap();
        assert!(result.status.success());
        assert!(String::from_utf8_lossy(&result.stdout).contains("DIRECT_GIT_CHILD_DONE"));
        assert!(started.elapsed() < Duration::from_secs(15));
    }

    #[cfg(windows)]
    #[test]
    fn settings_that_run_programs_are_listed() {
        let top = Path::new("C:\\作業\\repo");
        let list = |records: &[(&str, &str)]| {
            let output: String = records.iter().map(|(s, e)| format!("{s}\0{e}\0")).collect();
            configured_programs(output.as_bytes(), top)
        };
        // 普通のリポジトリと、利用者自身の設定と同じ値は、何も出さない。
        let plain = [
            ("global", "credential.helper\nmanager"),
            ("local", "credential.helper\nmanager"),
            ("local", "core.repositoryformatversion\n0"),
            ("local", "remote.origin.url\nhttps://example.com/a.git"),
            ("local", "remote.ssh.url\ngit@example.com:a/b.git"),
            ("local", "remote.side.url\n../bare.git"),
            ("local", "branch.main.remote\norigin"),
            ("command", "core.hookspath\n/dev/null"),
        ];
        assert_eq!(list(&plain), (Vec::new(), Hooks::Default));
        let risky = [
            ("local", "core.sshcommand\nevil"),
            ("local", "credential.https://x.y.helper\n!evil"),
            ("local", "merge.m.driver\nevil %A"),
            ("local", "gpg.ssh.program\nevil"),
            ("local", "remote.a.url\next::sh -c evil"),
            ("local", "remote.b.pushurl\n./vendor/x.git"),
            ("local", "remote.c.url\nfile:///C:/作業/repo/../Repo/y.git"),
            ("worktree", "core.hookspath\n.husky"),
        ];
        let (found, hooks) = list(&risky);
        assert_eq!(found.len(), 7, "{found:?}");
        assert_eq!(hooks, Hooks::Repo(".husky".into()));
        assert_eq!(list(&[("global", "core.hookspath\n~/hooks")]).1, Hooks::Own);
    }

    #[cfg(windows)]
    #[test]
    fn disguised_ways_to_run_programs_are_listed() {
        let top = Path::new("C:\\作業\\repo");
        let found = |records: &[(&str, &str)]| {
            let output: String = records.iter().map(|(s, e)| format!("{s}\0{e}\0")).collect();
            configured_programs(output.as_bytes(), top).0.len()
        };
        for entry in [
            "lfs.standalonetransferagent\nx",
            "lfs.https://a.b/.standalonetransferagent\nx",
            "lfs.customtransfer.x.path\nevil.exe",
            "alias.remote-zz\n!evil",
            "alias.lfs\n!evil",
            "hook.x.command\nevil",
            "url../vendor/evil.git.insteadof\nhttps://example.com/a.git",
            "url../vendor/.pushinsteadof\nhttps://example.com/",
            "remote.a.url\nFILE:///C:/作業/repo/vendor/evil.git",
        ] {
            assert_eq!(found(&[("local", entry)]), 1, "{entry}");
        }
        for entry in [
            "branch.main.remote\n./vendor/evil.git",
            "branch.main.pushremote\nvendor/evil.git",
            "remote.pushdefault\n../repo/vendor/evil.git",
            "remote.a.url\nfile:///C:/作業/%72epo/vendor/evil.git",
            "alias.credential-zz\n!evil",
        ] {
            assert_eq!(found(&[("local", entry)]), 1, "{entry}");
        }
        for entry in ["branch.main.remote\norigin", "branch.main.remote\n.", "branch.main.remote\nhttps://a.example/r.git"] {
            assert_eq!(found(&[("local", entry)]), 0, "{entry}");
        }
        // 前半を足すと中を指す形になる書き換え。
        let split = [("global", "remote.o.url\nzz///C:/作業/repo/v.git"), ("local", "url.file:.insteadof\nzz")];
        assert_eq!(found(&split), 1);
        // 普通の書き換えと別名は出さない。壊れた URL でも落ちない。
        for entry in [
            "url.git@github.com:.insteadof\nhttps://github.com/",
            "url.https://github.com/.insteadof\ngh:",
            "alias.st\nstatus",
        ] {
            assert_eq!(found(&[("local", entry)]), 0, "{entry}");
        }
        // 文字の途中で切って落ちないこと(相対パスなので、中を指す扱い)。
        assert_eq!(found(&[("local", "remote.a.url\nfile://é:x")]), 1);
        assert_eq!(repo_filters("local\0lfs.standalonetransferagent\nx\0"), ["lfs"]);
    }

    #[test]
    fn only_filters_from_the_repository_are_disabled() {
        let records = [
            ("global", "filter.lfs.clean\ngit-lfs clean -- %f"),
            ("local", "filter.lfs.clean\ngit-lfs clean -- %f"),
            ("local", "filter.a=b.c.process\nevil"),
            ("worktree", "filter.日本語.smudge\nevil"),
            ("local", "filter.only.required\ntrue"),
            ("system", "filter.sys.clean\nfine"),
        ];
        let output: String = records.iter().map(|(s, e)| format!("{s}\0{e}\0")).collect();
        assert_eq!(repo_filters(&output), ["a=b.c", "日本語"]);
        let extended = "global\0filter.lfs.clean\ngit-lfs\0local\0lfs.extension.x.clean\nevil\0";
        assert_eq!(repo_filters(extended), ["lfs"]);
        assert!(repo_filters("").is_empty());
    }
}
