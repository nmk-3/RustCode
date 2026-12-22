//! POSIX のプロセスグループ操作。呼び出し側が PID/PGID の所有権を管理する。
use std::io;

pub(super) fn start_group() -> io::Result<()> {
    // SAFETY: pid=0 と pgid=0 は、呼び出し元を自身の番号のグループにする。
    if unsafe { libc::setpgid(0, 0) } == -1 {
        return Err(io::Error::last_os_error());
    }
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
