# Windows x64 向けセットアップ、ポータブル ZIP とそれぞれの SHA-256 を作る。
param(
    [switch] $PortableOnly,
    [string] $CompilerPath,
    [string] $Tag
)
$ErrorActionPreference = 'Stop'
$repoRoot = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
$version = (Select-String -LiteralPath "$repoRoot\editor\Cargo.toml" -Pattern '^version\s*=\s*"(\d+\.\d+\.\d+)"').Matches[0].Groups[1].Value
if ($Tag -and $Tag -cne "v$version") { throw "Tag $Tag does not match v$version in editor/Cargo.toml." }
# 該当バージョンの節だけを下書きに使う。
$changes = Get-Content -LiteralPath "$repoRoot\CHANGELOG.md" -Raw -Encoding UTF8
$pattern = '(?ms)^## v' + [regex]::Escape($version) + '[ \t]*\r?\n(.*?)(?=^## |\z)'
$notes = [regex]::Match($changes, $pattern).Groups[1].Value.Trim()
if (!$notes) { throw "Missing release notes for v$version in CHANGELOG.md." }
$name = "RustCode-v$version-windows-x64"
$dist = (New-Item -ItemType Directory -Force -Path "$repoRoot\dist").FullName
$tmp = (New-Item -ItemType Directory -Path (Join-Path $dist ("package-" + [guid]::NewGuid()))).FullName
$stage = Join-Path $tmp $name
$previousTarget = $env:CARGO_TARGET_DIR

try {
    # 開発中に target\release\rustcode.exe を起動していても、配布ビルドと競合させない。
    if (!$previousTarget) { $env:CARGO_TARGET_DIR = Join-Path $repoRoot 'target-dist-release' }
    New-Item -ItemType Directory -Path $stage | Out-Null
    & "$repoRoot\scripts\build.ps1" -Notices "$stage\THIRD-PARTY-NOTICES.txt"
    $exe = Get-Item -LiteralPath "$dist\rustcode.exe"
    if ($exe.VersionInfo.ProductVersion -cne $version) { throw 'Unexpected rustcode.exe version.' }
    Copy-Item -LiteralPath $exe.FullName -Destination $stage

    # 利用者のプラグイン、承認情報、キャッシュ、作業ファイルは含めない。
    $files = @(
        'LICENSE', 'README.md', 'README.ja.md', 'CHANGELOG.md', 'PLUGINS.md',
        'docs\plugins-process.md', 'docs\plugins-ui.md', 'docs\i18n-keys.json', 'docs\releasing.md',
        'docs\images\screenshot-en.png', 'docs\images\screenshot-ja.png',
        'sdk\javascript\rustcode.js', 'sdk\python\rustcode.py'
    )
    foreach ($sample in 'python-todo', 'python-web-tools', 'js-json-tools') {
        $ext = if ($sample -like 'python-*') { 'py' } else { 'js' }
        foreach ($file in 'plugin.toml', "main.$ext", "rustcode.$ext") {
            $files += "sdk\examples\$sample\$file"
        }
    }
    $packs = [ordered]@{
        'chinese-simplified' = 'zh-CN'; 'chinese-traditional' = 'zh-TW'
        'french' = 'fr'; 'german' = 'de'; 'japanese' = 'ja'; 'korean' = 'ko'
        'portuguese-brazil' = 'pt-BR'; 'russian' = 'ru'; 'spanish' = 'es'
    }
    foreach ($pack in $packs.Keys) {
        foreach ($file in 'README.md', 'plugin.toml', "i18n\$($packs[$pack]).json") {
            $files += "plugins\$pack-language-pack\$file"
        }
    }
    foreach ($file in $files) {
        $destination = Join-Path $stage $file
        New-Item -ItemType Directory -Force -Path (Split-Path -Parent $destination) | Out-Null
        Copy-Item -LiteralPath (Join-Path $repoRoot $file) -Destination $destination
    }

    # Both Setup and the ZIP carry the same current release notes.
    $archiveNotes = $notes + [Environment]::NewLine
    if ([Text.Encoding]::UTF8.GetByteCount($archiveNotes) -gt 64KB) {
        throw "Release notes exceed the updater's 64 KiB limit."
    }
    [IO.File]::WriteAllText("$stage\RELEASE_NOTES.md", $archiveNotes)

    $products = @("$name.zip")
    if (!$PortableOnly) {
        if (!$CompilerPath) { $CompilerPath = & "$PSScriptRoot\Get-Compiler.ps1" -Directory $tmp }
        & $CompilerPath '--quiet' '--no-ide-signtools' "--define=AppVersion=$version" "--define=Payload=$stage" "--output-dir=$tmp" "$PSScriptRoot\RustCode.iss"
        if ($LASTEXITCODE -ne 0) { throw "ISCC failed (exit $LASTEXITCODE)." }
        $products += "$name-setup.exe"
    }
    # The installer has already consumed the common payload. The remaining files
    # belong to the archive updater and must never be copied into a setup build.
    $marker = [ordered]@{ version = $version; kind = 'windows-x64-zip' } | ConvertTo-Json -Compress
    [IO.File]::WriteAllText("$stage\rustcode-archive.json", $marker + [Environment]::NewLine)

    # Record the exact bundled plugin bytes. Do not enumerate plugins from an
    # installed or user-supplied directory, and do not include this in Setup.
    [string[]] $pluginPaths = @(foreach ($file in $files) {
        if ($file.StartsWith('plugins\', [StringComparison]::Ordinal)) { $file.Replace('\', '/') }
    })
    [Array]::Sort($pluginPaths, [StringComparer]::Ordinal)
    $manifest = foreach ($relative in $pluginPaths) {
        $hash = (Get-FileHash -LiteralPath (Join-Path $stage $relative) -Algorithm SHA256).Hash.ToLowerInvariant()
        "$hash  $relative"
    }
    [IO.File]::WriteAllText("$stage\rustcode-plugins.sha256", ($manifest -join "`n") + "`n")

    # Hash every managed payload file for safe verification of a previous
    # package. The marker is checked separately, and the hash list excludes itself.
    [string[]] $payloadPaths = @($files | ForEach-Object { $_.Replace('\', '/') })
    $payloadPaths += @('rustcode.exe', 'THIRD-PARTY-NOTICES.txt', 'RELEASE_NOTES.md', 'rustcode-plugins.sha256')
    [Array]::Sort($payloadPaths, [StringComparer]::Ordinal)
    $payloadManifest = foreach ($relative in $payloadPaths) {
        $hash = (Get-FileHash -LiteralPath (Join-Path $stage $relative) -Algorithm SHA256).Hash.ToLowerInvariant()
        "$hash  $relative"
    }
    $payloadText = ($payloadManifest -join "`n") + "`n"
    if ([Text.Encoding]::UTF8.GetByteCount($payloadText) -gt 16KB) {
        throw "Archive payload manifest exceeds the updater's 16 KiB limit."
    }
    [IO.File]::WriteAllText("$stage\rustcode-payload.sha256", $payloadText)
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    [IO.Compression.ZipFile]::CreateFromDirectory($stage, "$tmp\$name.zip", 'Optimal', $true)
    foreach ($product in $products) {
        $hash = (Get-FileHash -LiteralPath "$tmp\$product" -Algorithm SHA256).Hash.ToLowerInvariant()
        Set-Content -LiteralPath "$tmp\$product.sha256" -Value "$hash  $product" -Encoding Ascii
    }
    foreach ($product in $products) {
        Copy-Item -LiteralPath "$tmp\$product", "$tmp\$product.sha256" -Destination $dist -Force
        Write-Host "OK: $dist\$product"
    }
    [IO.File]::WriteAllText("$dist\RELEASE_NOTES.md", $notes + [Environment]::NewLine)
} finally {
    $env:CARGO_TARGET_DIR = $previousTarget
    # 作成した一時フォルダーのみを片付ける。既存の dist 内のフォルダーには触れない。
    $path = (Resolve-Path -LiteralPath $tmp).Path
    if ((Split-Path -Parent $path) -eq $dist -and (Split-Path -Leaf $path) -match '^package-[0-9a-f-]{36}$') {
        Remove-Item -LiteralPath $path -Recurse -Force
    }
}
