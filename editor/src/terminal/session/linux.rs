//! POSIX PTY: 一つのワーカーで入力・出力・子の回収を行う。
use std::collections::VecDeque;
use std::ffi::CString;
use std::io::{self, ErrorKind, Read, Write};
use std::os::fd::{AsRawFd, BorrowedFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc::Receiver};
use std::time::{Duration, Instant};

use portable_pty::{Child, CommandBuilder, MasterPty};

use super::{Parser, feed, lock};

fn executable(path: &Path) -> bool {
    path.is_absolute() && path.is_file()
        && CString::new(path.as_os_str().as_bytes()).is_ok_and(|name| {
            // SAFETY: name は C 文字列として呼び出し中有効。
            unsafe { libc::access(name.as_ptr(), libc::X_OK) == 0 }
        })
}

pub(super) fn shell(runner: bool) -> CommandBuilder {
    let path = if runner {
        PathBuf::from("/bin/sh")
    } else {
        std::env::var_os("SHELL").map(PathBuf::from).filter(|path| executable(path))
            .or_else(|| cfg!(target_os = "macos").then(|| PathBuf::from("/bin/zsh")).filter(|path| executable(path)))
            .or_else(|| executable(Path::new("/bin/bash")).then(|| PathBuf::from("/bin/bash")))
            .unwrap_or_else(|| PathBuf::from("/bin/sh"))
    };
    shell_for_path(path, runner)
}

/// Construct the selected shell without changing the caller's process environment.
pub(super) fn shell_for_path(path: PathBuf, runner: bool) -> CommandBuilder {
    let mut command = CommandBuilder::new(&path);
    // Finder-launched terminals should behave like macOS Terminal: login
    // shells read their login profiles (e.g. zsh's .zprofile). Do not pass
    // shell-specific arguments to unknown custom shells or the Run command.
    #[cfg(target_os = "macos")]
    if !runner && matches!(
        path.file_name().and_then(|name| name.to_str()),
        Some("zsh" | "bash" | "sh" | "ksh" | "csh" | "tcsh" | "fish")
    ) {
        command.arg("-l");
    }
    if runner {
        command.env_remove("ENV");
    }
    #[cfg(target_os = "macos")]
    if let Some(path) = crate::platform::vcs_lsp::tool_path_env() {
        command.env("PATH", path);
    }
    command.env("TERM", "xterm-256color");
    for inherited in ["TMUX", "TMUX_PANE", "STY", "WINDOW"] {
        command.env_remove(inherited);
    }
    command
}

pub(super) fn nonblocking(master: &dyn MasterPty) -> io::Result<OwnedFd> {
    let fd = master.as_raw_fd().ok_or_else(|| io::Error::other("PTY has no file descriptor"))?;
    // SAFETY: master が所有する有効な fd を借り、ワーカー用に複製する。
    let fd = unsafe { BorrowedFd::borrow_raw(fd) };
    let flags = unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_GETFL) };
    // Master の複製に共有される状態。スレーブ側は別なのでシェルの入出力は変えない。
    if flags == -1 || unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK) } == -1 {
        return Err(io::Error::last_os_error());
    }
    fd.try_clone_to_owned()
}

pub(super) struct Control {
    closing: Arc<AtomicBool>,
    signal: UnixStream,
}

pub(super) fn control() -> io::Result<(Control, UnixStream)> {
    let (signal, listener) = UnixStream::pair()?;
    signal.set_nonblocking(true)?;
    listener.set_nonblocking(true)?;
    Ok((Control { closing: Arc::new(AtomicBool::new(false)), signal }, listener))
}

impl Control {
    pub(super) fn closing(&self) -> Arc<AtomicBool> {
        self.closing.clone()
    }

    pub(super) fn wake(&self) {
        // バッファが一杯なら既にワーカーを起こす信号がある。
        let _ = (&self.signal).write_all(&[1]);
    }

    pub(super) fn close(&self) {
        self.closing.store(true, Ordering::Release);
        self.wake();
    }
}

pub(super) struct Worker {
    pub(super) reader: Box<dyn Read + Send>,
    pub(super) child: Box<dyn Child + Send + Sync>,
    pub(super) queue: Receiver<Vec<u8>>,
    pub(super) parser: Arc<Mutex<Parser>>,
    pub(super) exit: Arc<Mutex<Option<u32>>>,
    pub(super) closing: Arc<AtomicBool>,
    pub(super) fd: OwnedFd,
    pub(super) listener: UnixStream,
}

// 1 回の読み出し量を制限し、フォアグラウンド以外からの連続出力で終了が遅れないようにする。
fn read_burst(
    reader: &mut dyn Read,
    parser: &Mutex<Parser>,
    pending: &mut VecDeque<u8>,
    wake: &dyn Fn(),
    chunks: usize,
) -> bool {
    let mut buffer = [0u8; 8192];
    let mut read_chunks = 0;
    while read_chunks < chunks {
        match reader.read(&mut buffer) {
            Ok(0) => return false,
            Ok(n) => {
                read_chunks += 1;
                pending.extend(feed(&mut lock(parser), &buffer[..n]));
                wake();
            }
            Err(err) if err.kind() == ErrorKind::Interrupted => continue,
            Err(err) if err.kind() == ErrorKind::WouldBlock => break,
            Err(_) => return false,
        }
    }
    true
}

impl Worker {
    pub(super) fn run(self, wake: &dyn Fn()) {
        let Self { mut reader, mut child, queue, parser, exit, closing, fd, mut listener } = self;
        // A plain file has no write-on-drop behavior. Use the same nonblocking fd for writes and poll.
        let mut fd = std::fs::File::from(fd);
        let mut pending = VecDeque::new();
        let mut signal = [0u8; 256];
        let status = 'running: loop {
            if closing.load(Ordering::Acquire) {
                break None;
            }
            if !read_burst(reader.as_mut(), &parser, &mut pending, wake, 8) {
                break None;
            }
            match child.try_wait() {
                Ok(Some(status)) => {
                    // シェルが終了しても、最後の出力が master に残っていることがある。
                    read_burst(reader.as_mut(), &parser, &mut pending, wake, 128);
                    break Some(status);
                }
                Ok(None) => {}
                // 回収できる子の所有権を確認できない場合は、新たな信号を送らない。
                Err(_) => {
                    *lock(&exit) = Some(1);
                    wake();
                    return;
                }
            }
            while listener.read(&mut signal).is_ok_and(|n| n != 0) {}
            if closing.load(Ordering::Acquire) {
                break None;
            }
            let mut queued = 0;
            for _ in 0..8 {
                if let Ok(bytes) = queue.try_recv() {
                    queued += 1;
                    pending.extend(bytes);
                } else {
                    break;
                }
            }
            for _ in 0..8 {
                if pending.is_empty() {
                    break;
                }
                match fd.write(pending.as_slices().0) {
                    Ok(0) => break 'running None,
                    Ok(n) => drop(pending.drain(..n)),
                    Err(err) if err.kind() == ErrorKind::Interrupted => continue,
                    Err(err) if err.kind() == ErrorKind::WouldBlock => break,
                    Err(_) => break 'running None,
                }
            }

            if queued == 8 && pending.is_empty() {
                continue;
            }

            let mut poll = [
                libc::pollfd { fd: fd.as_raw_fd(), events: libc::POLLIN | if pending.is_empty() { 0 } else { libc::POLLOUT }, revents: 0 },
                libc::pollfd { fd: listener.as_raw_fd(), events: libc::POLLIN, revents: 0 },
            ];
            // 子の終了を読み書きから独立に検出する。普段は poll で待つ。
            // SAFETY: poll は有効な fd を保持する範囲でのみ呼ぶ。
            let rc = unsafe { libc::poll(poll.as_mut_ptr(), poll.len() as libc::nfds_t, 250) };
            if rc < 0 && io::Error::last_os_error().kind() != ErrorKind::Interrupted {
                break None;
            }
        };

        // master の全複製を閉じれば、カーネルが端末の通常のハングアップを行う。
        // 端末由来でない別グループの PID を探して停止することはしない。
        drop((reader, fd));
        let status = status.or_else(|| {
            let deadline = Instant::now() + Duration::from_millis(300);
            loop {
                match child.try_wait() {
                    Ok(Some(status)) => return Some(status),
                    Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
                    Ok(None) => {
                        // このワーカーだけが子を停止・回収する。回収後の PID は使わない。
                        let _ = child.kill();
                        return child.wait().ok();
                    }
                    Err(_) => return None,
                }
            }
        });
        *lock(&exit) = Some(status.map_or(1, |status| status.exit_code()));
        wake();
    }
}
