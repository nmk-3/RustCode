//! OS ごとの機能。Linux 固有の処理を POSIX の共通部分と分けて扱う。

pub(crate) mod desktop;
#[cfg(target_os = "macos")]
pub(crate) mod file_metadata;
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) mod paths;
pub(crate) mod plugin_system;
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) mod process;
pub(crate) mod vcs_lsp;
