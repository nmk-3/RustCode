//! Linux 固有の親死亡通知と、子を回収する前に終了状態を確認する処理。
use std::io;

pub(super) fn die_with_parent(parent: libc::pid_t) -> io::Result<()> {
    // SAFETY: prctl にポインターを渡さず、残りの引数は c_ulong の 0 にする。
    if unsafe {
        libc::prctl(
            libc::PR_SET_PDEATHSIG,
            libc::SIGKILL as libc::c_ulong,
            0 as libc::c_ulong,
            0 as libc::c_ulong,
            0 as libc::c_ulong,
        )
    } == -1
    {
        return Err(io::Error::last_os_error());
    }
    // 通知の設定前に親が終了した場合や PID 名前空間が違う場合は実行しない。
    if unsafe { libc::getppid() } != parent {
        return Err(io::Error::from_raw_os_error(libc::ESRCH));
    }
    Ok(())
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
