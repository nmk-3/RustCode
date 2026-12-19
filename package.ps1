# 配布用の zip を作ります。  例: powershell -ExecutionPolicy Bypass -File .\package.ps1
$ErrorActionPreference = 'Stop'
& "$PSScriptRoot\build.ps1"
$version = (Select-String -Path "$PSScriptRoot\editor\Cargo.toml" -Pattern '^version\s*=\s*"([^"]+)"').Matches[0].Groups[1].Value
$name = "RustCode-v$version-windows-x64"
$stage = "$PSScriptRoot\dist\$name"
if (Test-Path $stage) { Remove-Item -Recurse -Force $stage }
New-Item -ItemType Directory -Force $stage | Out-Null
Copy-Item "$PSScriptRoot\dist\rustcode.exe" $stage
foreach ($dir in 'plugins', 'sdk', 'docs') { Copy-Item -Recurse "$PSScriptRoot\$dir" $stage }
foreach ($file in 'README.md', 'README.ja.md', 'PLUGINS.md', 'CHANGELOG.md', 'LICENSE') {
    if (Test-Path "$PSScriptRoot\$file") { Copy-Item "$PSScriptRoot\$file" $stage }
}
$zip = "$PSScriptRoot\dist\$name.zip"
Compress-Archive -Path $stage -DestinationPath $zip -Force
Remove-Item -Recurse -Force $stage
$hash = (Get-FileHash $zip -Algorithm SHA256).Hash.ToLower()
Set-Content -Path "$zip.sha256" -Value "$hash  $name.zip" -Encoding ascii
Write-Host "OK: $zip"
