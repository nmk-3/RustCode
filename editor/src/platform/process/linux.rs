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
