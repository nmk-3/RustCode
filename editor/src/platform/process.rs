//! POSIX の子プロセス群。起動から回収まで、同じ Job がグループ ID の持ち主になる。
#[cfg(target_os = "linux")]
mod linux;
mod posix;

use std::io;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, ExitStatus};
use std::sync::Mutex;

pub struct Job {
    pid: libc::pid_t,
    // waitid と実際の回収の間に、別スレッドが同じ PID を停止しないようにする。
    owned: Mutex<Ownership>,
}

#[derive(Clone, Copy)]
enum Ownership {
    Active,
    Reaped(ExitStatus),
    Lost,
}

impl Ownership {
    fn cached(self) -> Option<io::Result<ExitStatus>> {
        match self {
            Self::Active => None,
            Self::Reaped(status) => Some(Ok(status)),
            Self::Lost => Some(Err(io::Error::from_raw_os_error(libc::ECHILD))),
        }
    }
}

impl Job {
    pub fn spawn(command: &mut Command) -> io::Result<(Child, Self)> {
        Self::spawn_inner(command, false)
    }

    /// A Git worker must not inherit a controlling tty: interactive SSH must
    /// fail or use an explicit askpass/agent rather than stop on SIGTTIN.
    pub(crate) fn spawn_detached(command: &mut Command) -> io::Result<(Child, Self)> {
        Self::spawn_inner(command, true)
    }

    fn spawn_inner(command: &mut Command, detached: bool) -> io::Result<(Child, Self)> {
        #[cfg(target_os = "linux")]
        let parent = std::process::id() as libc::pid_t;
        // 呼び出し元のスレッドは子を回収するまで生きていること。
        // Linux の親死亡通知はプロセス全体ではなく、子を作ったスレッドに結びつく。
        // SAFETY: fork 後の処理はシステム呼び出しと errno の取得だけで、ロックも確保もしない。
        unsafe {
            command.pre_exec(move || {
                if detached { posix::start_session()?; } else { posix::start_group()?; }
                #[cfg(target_os = "linux")]
                linux::die_with_parent(parent)?;
                Ok(())
            });
        }
        let child = command.spawn()?;
        let job = Self { pid: child.id() as libc::pid_t, owned: Mutex::new(Ownership::Active) };
        Ok((child, job))
    }

    // SAFETY に関する不変条件: グループへのシグナルは、親に未回収の子であることを
    // WNOWAIT で確認した直後だけ。所有している Child は必ず Job 経由で回収する。
    fn observed_exit(&self) -> io::Result<Option<(i32, i32)>> {
        posix::observed_exit(self.pid, false)
    }

    // 未回収の子の PID がある間は、他プロセスが同じ番号のグループを新設できない。
    // 別セッション/グループに自ら移った孫プロセスや権限の異なる子までは対象外。
    fn kill_owned(&self) {
        posix::stop_owned_group(self.pid);
    }

    pub fn terminate(&self) {
        let mut owned = self.owned.lock().unwrap_or_else(|err| err.into_inner());
        if matches!(*owned, Ownership::Active) {
            match self.observed_exit() {
                Ok(_) => self.kill_owned(),
                Err(err) if err.raw_os_error() == Some(libc::ECHILD) => *owned = Ownership::Lost,
                Err(_) => {}
            }
        }
    }

    pub fn release(&self) {
        // 正常終了時の解放は再利用可能な PID になる前、下の wait 内でのみ行う。
    }

    pub fn wait(&self, child: &mut Child) -> io::Result<ExitStatus> {
        self.wait_inner(child, false)
    }

    pub fn try_wait(&self, child: &mut Child) -> io::Result<Option<ExitStatus>> {
        self.check_child(child)?;
        let mut owned = self.owned.lock().unwrap_or_else(|err| err.into_inner());
        if let Some(result) = owned.cached() {
            return result.map(Some);
        }
        self.finish_wait(child, &mut owned, self.observed_exit(), false)
    }

    pub fn wait_releasing_on_success(&self, child: &mut Child) -> io::Result<ExitStatus> {
        self.wait_inner(child, true)
    }

    fn wait_inner(&self, child: &mut Child, release: bool) -> io::Result<ExitStatus> {
        self.check_child(child)?;
        if let Some(result) = self.owned.lock().unwrap_or_else(|err| err.into_inner()).cached() {
            return result;
        }
        // &mut Child で回収者は一人。WNOWAIT は回収せず、terminate だけが並行できる。
        // 実行中はロックを握らず、終了をカーネルで待つ。
        let status = posix::observed_exit(self.pid, true);
        let mut owned = self.owned.lock().unwrap_or_else(|err| err.into_inner());
        self.finish_wait(child, &mut owned, status, release)?
            .ok_or_else(|| io::Error::other("Child exit status is missing"))
    }

    fn check_child(&self, child: &Child) -> io::Result<()> {
        if child.id() != self.pid as u32 {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "Child is not owned by this job"));
        }
        Ok(())
    }

    fn finish_wait(
        &self,
        child: &mut Child,
        owned: &mut Ownership,
        observation: io::Result<Option<(i32, i32)>>,
        release: bool,
    ) -> io::Result<Option<ExitStatus>> {
        if let Some(result) = owned.cached() {
            return result.map(Some);
        }
        match observation {
            Ok(Some((code, status))) => {
                if !(release && code == libc::CLD_EXITED && status == 0) {
                    self.kill_owned();
                }
                // 終了状態を確認済みなので wait は実行中の子を待たない。
                let result = child.wait();
                match result {
                    Ok(status) => {
                        *owned = Ownership::Reaped(status);
                        Ok(Some(status))
                    }
                    Err(err) => {
                        if err.raw_os_error() == Some(libc::ECHILD) {
                            *owned = Ownership::Lost;
                        }
                        Err(err)
                    }
                }
            }
            Ok(None) => Ok(None),
            Err(err) => {
                if err.raw_os_error() == Some(libc::ECHILD) {
                    *owned = Ownership::Lost;
                }
                Err(err)
            }
        }
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        // 起動後のエラーなど通常の回収経路に入れなかった場合も、停止を要求する。
        let active = matches!(*self.owned.get_mut().unwrap_or_else(|err| err.into_inner()), Ownership::Active);
        if active && self.observed_exit().is_ok() {
            self.kill_owned();
            let pid = self.pid;
            let _ = std::thread::Builder::new().name("job-reap".into()).spawn(move || {
                loop {
                    // SAFETY: この Job はもう使えず、所有中の子をここでのみ回収する。
                    if unsafe { libc::waitpid(pid, std::ptr::null_mut(), 0) } != -1
                        || io::Error::last_os_error().kind() != io::ErrorKind::Interrupted
                    {
                        break;
                    }
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn takes_and_reuses_the_real_exit_status() {
        let (mut child, job) = Job::spawn(Command::new("/bin/sh").args(["-c", "exit 7"])).unwrap();
        assert_eq!(job.wait(&mut child).unwrap().code(), Some(7));
        assert_eq!(job.try_wait(&mut child).unwrap().unwrap().code(), Some(7));
    }

    #[test]
    fn detached_job_is_session_and_group_leader() {
        // Start the test binary itself rather than depending on OS-specific ps.
        const CHILD: &str = "RUSTCODE_TEST_DETACHED_JOB_CHILD";
        if std::env::var_os(CHILD).is_some() {
            // SAFETY: these process identity queries take no pointers.
            unsafe {
                assert_eq!(libc::getsid(0), libc::getpid());
                assert_eq!(libc::getpgrp(), libc::getpid());
            }
            println!("DETACHED_JOB_SESSION_OK");
            return;
        }
        use std::io::Read;
        use std::process::Stdio;
        let mut command = Command::new(std::env::current_exe().unwrap());
        command.env(CHILD, "1").args(["detached_job_is_session_and_group_leader", "--nocapture"]).stdout(Stdio::piped());
        let (mut child, job) = Job::spawn_detached(&mut command).unwrap();
        assert!(job.wait(&mut child).unwrap().success());
        let mut stdout = String::new();
        child.stdout.take().unwrap().read_to_string(&mut stdout).unwrap();
        assert!(stdout.contains("DETACHED_JOB_SESSION_OK"), "{stdout}");
    }

    #[test]
    fn can_stop_its_own_child() {
        let (mut child, job) = Job::spawn(Command::new("/bin/sh").args(["-c", "sleep 5"])).unwrap();
        std::thread::scope(|scope| {
            scope.spawn(|| job.terminate());
            assert!(!job.wait(&mut child).unwrap().success());
        });
    }
}
