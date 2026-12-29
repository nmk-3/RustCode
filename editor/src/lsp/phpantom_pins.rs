//! Exact immutable PHPantom 1.1.0 assets and single archive-member ranges.
use super::{AssetInfo, FilePin, RangePin};
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
pub(super) const ASSETS: &[AssetInfo] = &[AssetInfo {
    name: "phpantom_lsp-x86_64-unknown-linux-gnu.tar.gz",
    url: "https://github.com/PHPantom-dev/phpantom_lsp/releases/download/1.1.0/phpantom_lsp-x86_64-unknown-linux-gnu.tar.gz",
    bytes: 22091197,
    sha256: "f374e72ebd51d5e991bb0e7e395ec3a49b3dc75f101e69e4743f908515e9d7e7",
}];
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
pub(super) const FILES: &[FilePin] = &[FilePin {
    relative: "phpantom_lsp",
    bytes: 69120408,
    sha256: "9648c635cd5c9e87e19ee021c32af6aa80b5e258f0d6328c52c67b4e5eaa317f",
    executable: true,
}];
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
pub(super) const RANGES: &[RangePin] = &[RangePin {
    offset: 512,
    packed_bytes: 69120408,
    deflate: false,
}];
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub(super) const ASSETS: &[AssetInfo] = &[AssetInfo {
    name: "phpantom_lsp-aarch64-apple-darwin.tar.gz",
    url: "https://github.com/PHPantom-dev/phpantom_lsp/releases/download/1.1.0/phpantom_lsp-aarch64-apple-darwin.tar.gz",
    bytes: 18864016,
    sha256: "7ce64bbb0aea4e421cbc055f1b5b0cde36eaeb0ccb14da235f136447d29c6b70",
}];
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub(super) const FILES: &[FilePin] = &[FilePin {
    relative: "phpantom_lsp",
    bytes: 61252080,
    sha256: "f764a7202ef669486d60f882fe30f95aee9227b0349b389d8cf328efef67ddfd",
    executable: true,
}];
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub(super) const RANGES: &[RangePin] = &[RangePin {
    offset: 512,
    packed_bytes: 61252080,
    deflate: false,
}];
#[cfg(all(target_os = "macos", target_arch = "x86_64"))]
pub(super) const ASSETS: &[AssetInfo] = &[AssetInfo {
    name: "phpantom_lsp-x86_64-apple-darwin.tar.gz",
    url: "https://github.com/PHPantom-dev/phpantom_lsp/releases/download/1.1.0/phpantom_lsp-x86_64-apple-darwin.tar.gz",
    bytes: 20748452,
    sha256: "6f66e490f41b2d013b3aba0abe60d5909af1a83f10417dc253a0dfbaebab7866",
}];
#[cfg(all(target_os = "macos", target_arch = "x86_64"))]
pub(super) const FILES: &[FilePin] = &[FilePin {
    relative: "phpantom_lsp",
    bytes: 63913904,
    sha256: "bb923af07443a81e4960ec09c4b5676c4683cdafcef596070a829b279002183c",
    executable: true,
}];
#[cfg(all(target_os = "macos", target_arch = "x86_64"))]
pub(super) const RANGES: &[RangePin] = &[RangePin {
    offset: 512,
    packed_bytes: 63913904,
    deflate: false,
}];
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
pub(super) const ASSETS: &[AssetInfo] = &[AssetInfo {
    name: "phpantom_lsp-x86_64-pc-windows-msvc.zip",
    url: "https://github.com/PHPantom-dev/phpantom_lsp/releases/download/1.1.0/phpantom_lsp-x86_64-pc-windows-msvc.zip",
    bytes: 20244772,
    sha256: "9b5b93400171881517a36dc34ac330db733399a6faaec7e88eec18d3189d11bd",
}];
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
pub(super) const FILES: &[FilePin] = &[FilePin {
    relative: "phpantom_lsp.exe",
    bytes: 60227584,
    sha256: "27f917285c40c7763f709c0cb321b741a397209ddf01c345e47142bd94c01f4e",
    executable: true,
}];
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
pub(super) const RANGES: &[RangePin] = &[RangePin {
    offset: 46,
    packed_bytes: 20244642,
    deflate: true,
}];
