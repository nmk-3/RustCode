use super::DateTime;

pub(crate) fn process_memory() -> Option<usize> {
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
    (ok != 0 && counters.pagefile != 0).then_some(counters.pagefile)
}

pub(crate) fn local_now() -> Option<DateTime> {
    /// Win32 の SYSTEMTIME と同じ並び。
    #[repr(C)]
    #[derive(Default)]
    struct SystemTime {
        year: u16,
        month: u16,
        day_of_week: u16,
        day: u16,
        hour: u16,
        minute: u16,
        second: u16,
        milliseconds: u16,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetLocalTime(out: *mut SystemTime);
    }
    let mut t = SystemTime::default();
    // SAFETY: GetLocalTime は渡された SYSTEMTIME 1 個分を書き込むだけで失敗しない。
    unsafe { GetLocalTime(&mut t) };
    Some(DateTime {
        year: t.year,
        month: t.month,
        weekday: t.day_of_week,
        day: t.day,
        hour: t.hour,
        minute: t.minute,
        second: t.second,
    })
}
