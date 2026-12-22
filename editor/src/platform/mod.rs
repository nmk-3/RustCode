//! OS ごとの機能。Linux 固有の処理を POSIX の共通部分と分けて扱う。

pub(crate) mod desktop;
#[cfg(target_os = "linux")]
pub(crate) mod paths;
pub(crate) mod plugin_system;
#[cfg(target_os = "linux")]
pub(crate) mod process;
pub(crate) mod vcs_lsp;
