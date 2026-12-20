# Windows x64 向けセットアップ、ポータブル ZIP とそれぞれの SHA-256 を作る。
param(
    [switch] $PortableOnly,
    [string] $CompilerPath,
    [string] $Tag
)
$ErrorActionPreference = 'Stop'
$version = (Select-String -LiteralPath "$PSScriptRoot\editor\Cargo.toml" -Pattern '^version\s*=\s*"(\d+\.\d+\.\d+)"').Matches[0].Groups[1].Value
if ($Tag -and $Tag -cne "v$version") { throw "Tag $Tag does not match v$version in editor/Cargo.toml." }
# 該当バージョンの節だけを下書きに使う。
$changes = Get-Content -LiteralPath "$PSScriptRoot\CHANGELOG.md" -Raw -Encoding UTF8
$pattern = '(?ms)^## v' + [regex]::Escape($version) + '[ \t]*\r?\n(.*?)(?=^## |\z)'
$notes = [regex]::Match($changes, $pattern).Groups[1].Value.Trim()
if (!$notes) { throw "Missing release notes for v$version in CHANGELOG.md." }
$name = "RustCode-v$version-windows-x64"
$dist = (New-Item -ItemType Directory -Force -Path "$PSScriptRoot\dist").FullName
$tmp = (New-Item -ItemType Directory -Path (Join-Path $dist ("package-" + [guid]::NewGuid()))).FullName
$stage = Join-Path $tmp $name
$previousTarget = $env:CARGO_TARGET_DIR

try {
    # 開発中に target\release\rustcode.exe を起動していても、配布ビルドと競合させない。
    if (!$previousTarget) { $env:CARGO_TARGET_DIR = Join-Path $PSScriptRoot 'target-dist-release' }
    New-Item -ItemType Directory -Path $stage | Out-Null
    & "$PSScriptRoot\build.ps1" -Notices "$stage\THIRD-PARTY-NOTICES.txt"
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
        Copy-Item -LiteralPath (Join-Path $PSScriptRoot $file) -Destination $destination
    }

    Add-Type -AssemblyName System.IO.Compression.FileSystem
    [IO.Compression.ZipFile]::CreateFromDirectory($stage, "$tmp\$name.zip", 'Optimal', $true)
    $products = @("$name.zip")
    if (!$PortableOnly) {
        if (!$CompilerPath) { $CompilerPath = & "$PSScriptRoot\installer\Get-Compiler.ps1" -Directory $tmp }
        & $CompilerPath '--quiet' '--no-ide-signtools' "--define=AppVersion=$version" "--define=Payload=$stage" "--output-dir=$tmp" "$PSScriptRoot\installer\RustCode.iss"
        if ($LASTEXITCODE -ne 0) { throw "ISCC failed (exit $LASTEXITCODE)." }
        $products += "$name-setup.exe"
    }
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
