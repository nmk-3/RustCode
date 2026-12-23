//! 子プロセスを、その子や孫ごと止めるためのジョブ(Windows)。
//!
//! 言語サーバーや git のフックは、さらに別のプログラムを起動する。親だけを止めても残るので、
//! まとめて扱う。ハンドルが閉じる(アプリが終わる)と、中のプロセスはすべて終了する。
#[cfg(windows)]
pub use windows::Job;

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub use crate::platform::process::Job;

#[cfg(windows)]
mod windows {
    use std::ffi::c_void;
    use std::io;
    use std::os::windows::io::AsRawHandle;
    use std::os::windows::process::CommandExt;
    use std::process::{Child, Command, ExitStatus};

    #[repr(C)]
    #[derive(Default)]
    struct BasicLimits {
        per_process_user_time: i64,
        per_job_user_time: i64,
        limit_flags: u32,
        minimum_working_set: usize,
        maximum_working_set: usize,
        active_process_limit: u32,
        affinity: usize,
        priority_class: u32,
        scheduling_class: u32,
    }

    #[repr(C)]
    #[derive(Default)]
    struct ExtendedLimits {
        basic: BasicLimits,
        io: [u64; 6],
        process_memory_limit: usize,
        job_memory_limit: usize,
        peak_process_memory: usize,
        peak_job_memory: usize,
    }

    /// Win32 の THREADENTRY32 と同じ並び。
    #[repr(C)]
    #[derive(Default)]
    struct ThreadEntry {
        size: u32,
        usage: u32,
        thread_id: u32,
        owner_process_id: u32,
        base_priority: i32,
        delta_priority: i32,
        flags: u32,
    }

    const EXTENDED_LIMIT_INFORMATION: i32 = 9;
    const KILL_ON_JOB_CLOSE: u32 = 0x2000;
    const CREATE_SUSPENDED: u32 = 0x4;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const SNAPSHOT_THREADS: u32 = 0x4;
    const THREAD_SUSPEND_RESUME: u32 = 0x2;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateJobObjectW(attributes: *const c_void, name: *const u16) -> *mut c_void;
        fn SetInformationJobObject(job: *mut c_void, class: i32, info: *const c_void, length: u32) -> i32;
        fn AssignProcessToJobObject(job: *mut c_void, process: *mut c_void) -> i32;
        fn TerminateJobObject(job: *mut c_void, exit_code: u32) -> i32;
        fn CloseHandle(handle: *mut c_void) -> i32;
        fn CreateToolhelp32Snapshot(flags: u32, process: u32) -> *mut c_void;
        fn Thread32First(snapshot: *mut c_void, entry: *mut ThreadEntry) -> i32;
        fn Thread32Next(snapshot: *mut c_void, entry: *mut ThreadEntry) -> i32;
        fn OpenThread(access: u32, inherit: i32, thread: u32) -> *mut c_void;
        fn ResumeThread(thread: *mut c_void) -> u32;
    }

    /// 止めた状態で作ったプロセスのスレッドを動かす。動かせたら true。
    fn resume(process: u32) -> bool {
        // SAFETY: 引数は値だけ。失敗は INVALID_HANDLE_VALUE(-1)。
        let snapshot = unsafe { CreateToolhelp32Snapshot(SNAPSHOT_THREADS, 0) };
        if snapshot as isize == -1 {
            return false;
        }
        let mut entry = ThreadEntry { size: size_of::<ThreadEntry>() as u32, ..Default::default() };
        let mut resumed = false;
        // SAFETY: `entry` は大きさを設定した構造体で、呼び出しの間だけ書き込まれる。
        let mut found = unsafe { Thread32First(snapshot, &raw mut entry) } != 0;
        while found {
            if entry.owner_process_id == process {
                // SAFETY: 開けたハンドルは、この場で使って閉じる。
                unsafe {
                    let thread = OpenThread(THREAD_SUSPEND_RESUME, 0, entry.thread_id);
                    if !thread.is_null() {
                        resumed |= ResumeThread(thread) != u32::MAX;
                        CloseHandle(thread);
                    }
                }
            }
            // SAFETY: 上と同じ。
            found = unsafe { Thread32Next(snapshot, &raw mut entry) } != 0;
        }
        // SAFETY: このハンドルはここでだけ閉じる。
        unsafe { CloseHandle(snapshot) };
        resumed
    }

    pub struct Job(isize);

    impl Job {
        pub fn new() -> Option<Self> {
            // SAFETY: 引数はどちらも省略(null)できる。
            let handle = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
            if handle.is_null() {
                return None;
            }
            let job = Self(handle as isize);
            job.limit(KILL_ON_JOB_CLOSE).then_some(job)
        }

        fn limit(&self, flags: u32) -> bool {
            let mut limits = ExtendedLimits::default();
            limits.basic.limit_flags = flags;
            let size = size_of::<ExtendedLimits>() as u32;
            let info = (&raw const limits).cast();
            // SAFETY: `limits` は指定した大きさの構造体で、呼び出しの間だけ参照される。
            unsafe { SetInformationJobObject(self.0 as *mut c_void, EXTENDED_LIMIT_INFORMATION, info, size) != 0 }
        }

        pub fn assign(&self, child: &Child) -> bool {
            // SAFETY: どちらも有効なハンドルで、この呼び出しの間は閉じられない。
            unsafe { AssignProcessToJobObject(self.0 as *mut c_void, child.as_raw_handle()) != 0 }
        }

        /// 画面を出さずに、最初からジョブに入れた状態で起動する。
        ///
        /// 起動してからジョブに入れると、その間に作られた孫プロセスが外に残るので、
        /// 止めた状態で作り、ジョブに入れてから動かす。ジョブに入れられなければ起動しない。
        pub fn spawn(command: &mut Command) -> io::Result<(Child, Self)> {
            let job = Self::new().ok_or_else(|| io::Error::other(crate::i18n::t("Cannot create a job object").into_owned()))?;
            let mut child = command.creation_flags(CREATE_SUSPENDED | CREATE_NO_WINDOW).spawn()?;
            if job.assign(&child) && resume(child.id()) {
                return Ok((child, job));
            }
            let _ = child.kill();
            let _ = child.wait();
            Err(io::Error::other(crate::i18n::t("Cannot add the process to the job object").into_owned()))
        }

        /// 中のプロセスをすべて止める。
        pub fn terminate(&self) {
            // SAFETY: ハンドルは `self` が閉じるまで有効。
            unsafe { TerminateJobObject(self.0 as *mut c_void, 1) };
        }

        /// 正常に終わったあと、裏で動き続けるもの(`git gc --auto` など)は残す。
        pub fn release(&self) {
            self.limit(0);
        }
    }

    impl Job {
        pub fn wait(&self, child: &mut Child) -> io::Result<ExitStatus> {
            child.wait()
        }

        pub fn try_wait(&self, child: &mut Child) -> io::Result<Option<ExitStatus>> {
            child.try_wait()
        }

        pub fn wait_releasing_on_success(&self, child: &mut Child) -> io::Result<ExitStatus> {
            self.wait(child)
        }
    }

    impl Drop for Job {
        fn drop(&mut self) {
            // SAFETY: このハンドルはここでだけ閉じる。
            unsafe { CloseHandle(self.0 as *mut c_void) };
        }
    }
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
pub struct Job;

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
impl Job {
    pub fn new() -> Option<Self> {
        None
    }

    pub fn assign(&self, _: &std::process::Child) -> bool {
        false
    }

    pub fn spawn(_: &mut std::process::Command) -> std::io::Result<(std::process::Child, Self)> {
        Err(std::io::Error::other(crate::i18n::t("Child processes cannot be stopped as a group in this environment").into_owned()))
    }

    pub fn terminate(&self) {}

    pub fn release(&self) {}
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
impl Job {
    pub fn wait(&self, child: &mut std::process::Child) -> std::io::Result<std::process::ExitStatus> {
        child.wait()
    }

    pub fn try_wait(&self, child: &mut std::process::Child) -> std::io::Result<Option<std::process::ExitStatus>> {
        child.try_wait()
    }

    pub fn wait_releasing_on_success(&self, child: &mut std::process::Child) -> std::io::Result<std::process::ExitStatus> {
        self.wait(child)
    }
}
