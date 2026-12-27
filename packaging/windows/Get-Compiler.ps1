# 公式配布の Inno Setup を一時フォルダーにだけ展開する。PC の設定や PATH は変更しない。
param([Parameter(Mandatory)][string] $Directory)
$ErrorActionPreference = 'Stop'
$url = 'https://github.com/jrsoftware/issrc/releases/download/is-7_1_1/innosetup-7.1.1-x64.exe'
$sha256 = '8a5a6711c3766a6e5fb74f280ba0e3551e719ce94538d901fdbd1f8f9920b3f0'
$setup = Join-Path $Directory 'innosetup-7.1.1-x64.exe'
$tools = Join-Path $Directory 'compiler'
$ProgressPreference = 'SilentlyContinue'
Write-Host 'Downloading the portable Inno Setup 7.1.1 compiler...'
Invoke-WebRequest -UseBasicParsing -Uri $url -OutFile $setup
if ((Get-FileHash -LiteralPath $setup -Algorithm SHA256).Hash -ne $sha256) {
    throw 'Inno Setup SHA-256 mismatch. The download was not run.'
}
$options = @('/PORTABLE=1', '/CURRENTUSER', '/VERYSILENT', '/SUPPRESSMSGBOXES',
             '/SP-', '/NOICONS', '/NORESTART', ('/DIR="' + $tools + '"'))
$result = Start-Process -FilePath $setup -ArgumentList $options -WindowStyle Hidden -Wait -PassThru
$compiler = Join-Path $tools 'ISCC.exe'
if ($result.ExitCode -ne 0 -or !(Test-Path -LiteralPath $compiler -PathType Leaf)) {
    throw "Cannot unpack Inno Setup (exit $($result.ExitCode))."
}
$compiler
