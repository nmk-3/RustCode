//! プラグインが使う OS 固有の時刻とプロセスメモリの計測。
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
mod posix;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "linux")]
pub(crate) use linux::{ClipboardError, process_memory, read_clipboard};
#[cfg(target_os = "linux")]
pub(crate) use posix::local_now;
#[cfg(windows)]
pub(crate) use windows::{local_now, process_memory};

#[derive(Clone, Copy, Debug)]
pub(crate) struct DateTime {
    pub year: u16,
    pub month: u16,
    /// 0 = 日曜日。
    pub weekday: u16,
    pub day: u16,
    pub hour: u16,
    pub minute: u16,
    pub second: u16,
}

