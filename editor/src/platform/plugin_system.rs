//! プラグインが使う OS 固有の時刻とプロセスメモリの計測。
#[cfg(target_os = "linux")]
mod linux;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod posix;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod clipboard;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "linux")]
pub(crate) use linux::process_memory;
#[cfg(target_os = "macos")]
pub(crate) use macos::process_memory;
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) use clipboard::{ClipboardError, read_clipboard};
#[cfg(any(target_os = "linux", target_os = "macos"))]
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

