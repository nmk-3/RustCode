//! POSIX のプロセスグループ操作。呼び出し側が PID/PGID の所有権を管理する。
use std::io;

pub(super) fn start_group() -> io::Result<()> {
    // SAFETY: pid=0 と pgid=0 は、呼び出し元を自身の番号のグループにする。
    if unsafe { libc::setpgid(0, 0) } == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Create a new session with the child as its session/process-group leader.
/// Group ownership remains the child's PID just as with start_group.
pub(super) fn start_session() -> io::Result<()> {
    // SAFETY: single syscall, no borrowed memory and async-signal-safe.
    if unsafe { libc::setsid() } == -1 { return Err(io::Error::last_os_error()); }
    Ok(())
}

pub(super) fn stop_owned_group(pid: libc::pid_t) {
    if pid <= 0 {
        return;
    }
    // SAFETY: 呼び出し側は正の PID が自分の未回収の子を指すことを保証する。
    // 子自体が別グループに移った場合も、子だけは個別に停止する。
    unsafe {
        libc::killpg(pid, libc::SIGKILL);
        libc::kill(pid, libc::SIGKILL);
    }
}

pub(super) fn observed_exit(pid: libc::pid_t, blocking: bool) -> io::Result<Option<(i32, i32)>> {
    loop {
        // SAFETY: waitid の出力先は十分なサイズで、成功した場合だけ読む。
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        let rc = unsafe {
            libc::waitid(
                libc::P_PID,
                pid as libc::id_t,
                &mut info,
                libc::WEXITED | libc::WNOWAIT | if blocking { 0 } else { libc::WNOHANG },
            )
        };
        if rc == 0 {
            return Ok((unsafe { info.si_pid() } == pid)
                .then(|| (info.si_code, unsafe { info.si_status() })));
        }
        let err = io::Error::last_os_error();
        if err.kind() != io::ErrorKind::Interrupted {
            return Err(err);
        }
    }
}
