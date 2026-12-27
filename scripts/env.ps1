# Dドライブ内で完結するRust環境を、このPowerShellウィンドウだけに適用します。
#   使い方:  . .\scripts\env.ps1
# このフォルダーに rustup\ がなければ何もせず、インストール済みの Rust を使います。
$repoRoot = Split-Path -Parent $PSScriptRoot
if (Test-Path "$repoRoot\rustup\toolchains") {
    $env:RUSTUP_HOME = "$repoRoot\rustup"
    $env:CARGO_HOME  = "$repoRoot\cargo"
    $toolchain = "$env:RUSTUP_HOME\toolchains\stable-x86_64-pc-windows-msvc\bin"
    if (($env:PATH -split ';') -notcontains $toolchain) { $env:PATH = "$toolchain;$env:PATH" }
}
if (-not $env:CARGO_TARGET_DIR) {
    $env:CARGO_TARGET_DIR = "$repoRoot\target"
} else {
    # Resolve once in the caller's PowerShell location, before build.ps1 enters editor/.
    $env:CARGO_TARGET_DIR = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($env:CARGO_TARGET_DIR)
}
