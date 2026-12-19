# リリース版をビルドして dist\rustcode.exe に置きます。
$ErrorActionPreference = 'Stop'
. "$PSScriptRoot\env.ps1"
Push-Location "$PSScriptRoot\editor"
try {
    cargo build --release
    if ($LASTEXITCODE -ne 0) { throw "ビルドに失敗しました (exit $LASTEXITCODE)" }
} finally {
    Pop-Location
}
New-Item -ItemType Directory -Force "$PSScriptRoot\dist" | Out-Null
Copy-Item "$env:CARGO_TARGET_DIR\release\rustcode.exe" "$PSScriptRoot\dist\rustcode.exe" -Force
Write-Host "OK: $PSScriptRoot\dist\rustcode.exe"
