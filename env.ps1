# Dドライブ内で完結するRust環境を、このPowerShellウィンドウだけに適用します。
#   使い方:  . .\env.ps1
# このフォルダーに rustup\ がなければ何もせず、インストール済みの Rust を使います。
if (Test-Path "$PSScriptRoot\rustup\toolchains") {
    $env:RUSTUP_HOME = "$PSScriptRoot\rustup"
    $env:CARGO_HOME  = "$PSScriptRoot\cargo"
    $toolchain = "$env:RUSTUP_HOME\toolchains\stable-x86_64-pc-windows-msvc\bin"
    if (($env:PATH -split ';') -notcontains $toolchain) { $env:PATH = "$toolchain;$env:PATH" }
}
if (-not $env:CARGO_TARGET_DIR) {
    $env:CARGO_TARGET_DIR = "$PSScriptRoot\target"
} else {
    # Resolve once in the caller's PowerShell location, before build.ps1 enters editor/.
    $env:CARGO_TARGET_DIR = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($env:CARGO_TARGET_DIR)
}
