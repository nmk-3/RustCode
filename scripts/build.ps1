# リリース版をビルドして dist\rustcode.exe に置きます。
param([string] $Notices)
$ErrorActionPreference = 'Stop'
$repoRoot = Split-Path -Parent $PSScriptRoot
. "$PSScriptRoot\env.ps1"
# 開発者のユーザー名やソースの絶対パスを配布用 exe に残さない。
# --config の配列は .cargo/config.toml の静的 CRT の指定に追加される。
$cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE '.cargo' }
$cargoHome = [IO.Path]::GetFullPath($cargoHome).TrimEnd('\', '/')
$flags = @("--remap-path-prefix=$env:USERPROFILE=/user", "--remap-path-prefix=$repoRoot=/rustcode",
           "--remap-path-prefix=$cargoHome=/cargo")
$previousCl = $env:_CL_
$config = New-TemporaryFile
Push-Location "$repoRoot\editor"
try {
    # 依存ライブラリの C ソースの __FILE__ にも、手元の Cargo のパスが入らないようにする。
    $env:_CL_ = $previousCl + ' "/d1trimfile:' + $cargoHome + '\\"'
    $options = 'target.x86_64-pc-windows-msvc.rustflags = ' + (ConvertTo-Json -InputObject $flags -Compress)
    [IO.File]::WriteAllText($config.FullName, $options)
    # PowerShell 5.1 は、stderr を取り込むと cargo の進捗をエラーにして止まる。成否は終了コードで見る。
    $ErrorActionPreference = 'Continue'
    cargo build --locked --release --config $config.FullName
    if ($LASTEXITCODE -ne 0) { throw "ビルドに失敗しました (exit $LASTEXITCODE)" }
    if ($Notices) {
        cargo run --locked --release --config $config.FullName --example notices -- $Notices
        if ($LASTEXITCODE -ne 0) { throw "ライセンス一覧の作成に失敗しました (exit $LASTEXITCODE)" }
    }
} finally {
    # 以降の失敗（特に起動中の exe へのコピー）は配布処理にも伝える。
    $ErrorActionPreference = 'Stop'
    $env:_CL_ = $previousCl
    Pop-Location
    Remove-Item -LiteralPath $config.FullName -Force
}
New-Item -ItemType Directory -Force "$repoRoot\dist" | Out-Null
Copy-Item -LiteralPath "$env:CARGO_TARGET_DIR\release\rustcode.exe" -Destination "$repoRoot\dist\rustcode.exe" -Force
Write-Host "OK: $repoRoot\dist\rustcode.exe"
