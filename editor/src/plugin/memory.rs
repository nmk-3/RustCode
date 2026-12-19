//! プロセスが確保しているメモリ量。スクリプトの暴走を止めるために使う。

/// コミット済みのバイト数。分からない環境では 0。
#[cfg(windows)]
pub(super) fn committed() -> usize {
    /// Win32 の PROCESS_MEMORY_COUNTERS と同じ並び。
    #[repr(C)]
    #[derive(Default)]
    struct Counters {
        size: u32,
        page_fault_count: u32,
        peak_working_set: usize,
        working_set: usize,
        quota_peak_paged_pool: usize,
        quota_paged_pool: usize,
        quota_peak_non_paged_pool: usize,
        quota_non_paged_pool: usize,
        pagefile: usize,
        peak_pagefile: usize,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> *mut std::ffi::c_void;
        fn K32GetProcessMemoryInfo(process: *mut std::ffi::c_void, out: *mut Counters, size: u32) -> i32;
    }
    let mut counters = Counters::default();
    let size = std::mem::size_of::<Counters>() as u32;
    // SAFETY: GetCurrentProcess は閉じる必要のない擬似ハンドルを返し、
    // K32GetProcessMemoryInfo は渡した大きさの範囲にだけ書き込む。
    let ok = unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, size) };
    if ok == 0 { 0 } else { counters.pagefile }
}

#[cfg(not(windows))]
pub(super) fn committed() -> usize {
    0
}
