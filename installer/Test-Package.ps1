# 自分でビルドした配布物を検査する。-Launch は画面のある PC でだけ指定する。
param([switch] $Launch, [string] $UpgradeFrom)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$dist = (Resolve-Path -LiteralPath "$root\dist").Path
$version = (Get-Item -LiteralPath "$dist\rustcode.exe").VersionInfo.ProductVersion
if ($version -notmatch '^\d+\.\d+\.\d+$') { throw 'Missing or invalid product version.' }
$name = "RustCode-v$version-windows-x64"
$setup = "$dist\$name-setup.exe"
$zip = "$dist\$name.zip"
$key = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\{FF7ABEB1-9F9B-46F7-8469-BEF3A53259AA}_is1'
$shortcut = Join-Path ([Environment]::GetFolderPath('Programs')) 'RustCode.lnk'
$desktop = Join-Path ([Environment]::GetFolderPath('DesktopDirectory')) 'RustCode.lnk'
foreach ($existing in $key, $shortcut, $desktop) {
    if (Test-Path -LiteralPath $existing) { throw "Existing RustCode installation or shortcut. Test on a clean profile: $existing" }
}
if ($Launch -and $env:RUSTCODE_HOME) { throw 'Run this test without RUSTCODE_HOME.' }
foreach ($file in $setup, $zip) {
    $hash = (Get-FileHash -Algorithm SHA256 -LiteralPath $file).Hash.ToLowerInvariant()
    if ((Get-Content -LiteralPath "$file.sha256" -Raw).Trim() -cne "$hash  $(Split-Path -Leaf $file)") {
        throw "Checksum mismatch: $file"
    }
}

# These root files are created only after Setup is compiled in package.ps1.
$archiveOnlyFiles = @('rustcode-archive.json', 'rustcode-plugins.sha256', 'RELEASE_NOTES.md', 'rustcode-payload.sha256')

function Test-ArchiveOnlyFiles([string] $Folder, [switch] $Absent) {
    foreach ($relative in $archiveOnlyFiles) {
        $path = Join-Path $Folder $relative
        if ($Absent) {
            if (Test-Path -LiteralPath $path) { throw "Portable-only file in Setup: $relative" }
        } elseif (!(Test-Path -LiteralPath $path -PathType Leaf)) {
            throw "Missing portable-only file: $relative"
        }
    }
}

function Test-InstallerPayload([string] $Portable, [string] $Install, [System.IO.FileInfo[]] $Files) {
    Test-ArchiveOnlyFiles $Install -Absent
    foreach ($file in $Files) {
        $relative = $file.FullName.Substring($Portable.Length + 1)
        if ($archiveOnlyFiles -ccontains $relative) { continue }
        if ((Get-FileHash -LiteralPath $file.FullName).Hash -ne (Get-FileHash -LiteralPath (Join-Path $Install $relative)).Hash) {
            throw "Installer payload differs from ZIP: $relative"
        }
    }
}

function Invoke-SilentSetup([string] $File, [string[]] $Options) {
    $options = @('/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', '/SP-') + $Options
    $result = Start-Process -FilePath $File -ArgumentList $options -WindowStyle Hidden -Wait -PassThru
    if ($result.ExitCode -ne 0) { throw "$File failed (exit $($result.ExitCode))." }
}

function Test-Shortcuts {
    if (!(Test-Path -LiteralPath $shortcut -PathType Leaf)) { throw "Missing Start menu shortcut: $shortcut" }
    if (Test-Path -LiteralPath $desktop) { throw "Unexpected desktop shortcut: $desktop" }
    # WScript.Shell の TargetPath は、PC のコードページにない文字を ? に置き換える。
    # シェルのプロパティから Unicode のままリンク先を取得する。
    $shell = New-Object -ComObject Shell.Application
    $folder = $shell.NameSpace((Split-Path -Parent $shortcut))
    $item = $folder.ParseName((Split-Path -Leaf $shortcut))
    $target = $item.ExtendedProperty('System.Link.TargetParsingPath')
    $expected = Join-Path $install 'rustcode.exe'
    if ($target -ne $expected) { throw "Start menu target mismatch. Expected '$expected', got '$target'." }
}

function Test-AppLaunch([string] $Folder) {
    $app = Start-Process -FilePath "$Folder\rustcode.exe" -WorkingDirectory $Folder -WindowStyle Hidden -PassThru
    try {
        $deadline = [datetime]::UtcNow.AddSeconds(30)
        do {
            Start-Sleep -Milliseconds 250
            $app.Refresh()
            if ($app.HasExited) { throw "RustCode exited during startup ($($app.ExitCode))." }
        } until ($app.MainWindowTitle -eq 'RustCode' -or [datetime]::UtcNow -gt $deadline)
        if ($app.MainWindowTitle -ne 'RustCode' -or !$app.Responding) { throw "No responsive RustCode window: $Folder" }
        Write-Host "Launch OK: $($app.MainWindowTitle)"
    } finally {
        if (!$app.HasExited) {
            [void] $app.CloseMainWindow()
            if (!$app.WaitForExit(10000)) {
                $app.Kill()
                $app.WaitForExit()
                throw 'RustCode did not close.'
            }
        }
        $app.Dispose()
    }
}

$temp = (New-Item -ItemType Directory -Path (Join-Path $dist ("verify-" + [guid]::NewGuid()))).FullName
$install = "$temp\RustCode テスト 한글"
$portable = "$temp\$name"
$uninstaller = "$install\unins000.exe"
$options = @(('/DIR="' + $install + '"'), '/MERGETASKS="!desktopicon"')
$userFiles = @("$install\data\settings.json", "$install\plugins\my-plugin\plugin.toml")

function Write-TestData {
    foreach ($file in $userFiles) {
        New-Item -ItemType Directory -Path (Split-Path -Parent $file) -Force | Out-Null
        Set-Content -LiteralPath $file -Value 'keep-me' -Encoding Ascii
    }
}

function Test-UserData {
    foreach ($file in $userFiles) {
        if ((Get-Content -LiteralPath $file) -cne 'keep-me') { throw "User file changed: $file" }
    }
}

try {
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    [IO.Compression.ZipFile]::ExtractToDirectory($zip, $temp)
    $files = Get-ChildItem -LiteralPath $portable -File -Recurse -Force
    $packs = Get-ChildItem -LiteralPath "$portable\plugins" -Directory
    if ($packs.Count -ne 9 -or (Test-Path -LiteralPath "$portable\data")) { throw 'Unexpected ZIP layout.' }
    foreach ($pack in $packs) {
        if ($pack.Name -notlike '*-language-pack' -or !(Test-Path -LiteralPath "$($pack.FullName)\plugin.toml")) {
            throw "Unexpected plugin: $pack"
        }
    }
    foreach ($file in $files) {
        $relative = $file.FullName.Substring($portable.Length + 1)
        if ($relative -match '(^|\\)(HANDOVER\.md|__pycache__|\.git|.*\.(log|pdb|pyc))$') { throw "Unexpected file: $relative" }
    }
    foreach ($file in 'rustcode.exe', 'LICENSE', 'THIRD-PARTY-NOTICES.txt', 'README.md', 'README.ja.md') {
        if (!(Test-Path -LiteralPath "$portable\$file" -PathType Leaf)) { throw "Missing $file" }
    }
    if ((Get-FileHash -LiteralPath "$portable\rustcode.exe").Hash -ne (Get-FileHash -LiteralPath "$dist\rustcode.exe").Hash) {
        throw 'The ZIP does not contain this build.'
    }
    Test-ArchiveOnlyFiles $portable
    Write-Host "ZIP and checksums OK ($($files.Count) files, $($packs.Count) language packs)"
    if ($UpgradeFrom) {
        # 信頼できる旧版を指定した場合は、更新時に /DIR なしで同じ場所が選ばれることも試す。
        $previous = Get-Item -LiteralPath $UpgradeFrom
        $oldVersion = $previous.VersionInfo.ProductVersion.Trim()
        if ($previous.VersionInfo.ProductName.Trim() -ne 'RustCode' -or
            $previous.VersionInfo.FileDescription.Trim() -ne 'RustCode Setup' -or
            [version] $oldVersion -ge [version] $version) { throw 'Expected an older RustCode installer.' }
        Invoke-SilentSetup $previous.FullName ($options + '/LANG=ja')
        $old = Get-ItemProperty -LiteralPath $key
        if ($old.DisplayVersion -ne $oldVersion -or $old.InstallLocation.TrimEnd('\') -ne $install) {
            throw 'Unexpected previous installation.'
        }
        Write-TestData
        Invoke-SilentSetup $setup @('/LANG=en', '/MERGETASKS="!desktopicon"')
        Test-UserData
        Write-Host "Upgrade from $oldVersion to $version preserved user data"
    } else {
        Invoke-SilentSetup $setup ($options + '/LANG=ja')
    }
    $registration = Get-ItemProperty -LiteralPath $key
    if ($registration.DisplayVersion -ne $version -or $registration.InstallLocation.TrimEnd('\') -ne $install) {
        throw 'Incorrect Installed apps registration.'
    }
    Test-Shortcuts
    Test-InstallerPayload $portable $install $files
    Write-Host 'Setup, registration, Start menu and file comparison OK'
    if ($Launch) { Test-AppLaunch $install; Test-AppLaunch $portable }

    # 更新時に同梱ファイルは復元し、設定と後から追加したプラグインは残す。
    Write-TestData
    Set-Content -LiteralPath "$install\README.md" -Value 'old version' -Encoding Ascii
    # 自動更新の保護: 同じ版や版違いの /RUSTCODEUPDATE では上書きしない。
    foreach ($expected in $version, '0.0.1') {
        $guardArgs = @('/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', '/SP-', '/NOCLOSEAPPLICATIONS',
                       '/NORESTARTAPPLICATIONS', "/RUSTCODEUPDATE=$expected")
        $guard = Start-Process -FilePath $setup -ArgumentList $guardArgs -WindowStyle Hidden -Wait -PassThru
        if ($guard.ExitCode -eq 0) { throw "Setup unexpectedly succeeded with /RUSTCODEUPDATE=$expected." }
        if ((Get-Content -LiteralPath "$install\README.md" -Raw).Trim() -cne 'old version') {
            throw "Setup modified files despite /RUSTCODEUPDATE=$expected."
        }
    }
    Write-Host 'Auto-update version guard OK'
    Invoke-SilentSetup $setup ($options + '/LANG=en')
    if ((Get-FileHash -LiteralPath "$install\README.md").Hash -ne (Get-FileHash -LiteralPath "$portable\README.md").Hash) {
        throw 'Reinstall did not restore the bundled files.'
    }
    Test-Shortcuts
    Test-ArchiveOnlyFiles $install -Absent
    Test-UserData
    Write-Host 'In-place reinstall, shortcuts and user data OK'
    Invoke-SilentSetup $uninstaller @()
    foreach ($path in $key, $shortcut, $desktop, $uninstaller) {
        if (Test-Path -LiteralPath $path) { throw "Uninstall left $path" }
    }
    foreach ($file in $files) {
        $relative = $file.FullName.Substring($portable.Length + 1)
        if (Test-Path -LiteralPath "$install\$relative") { throw "Uninstall left $relative" }
    }
    Test-UserData
    Write-Host 'Uninstall and user data OK'
} finally {
    if (Test-Path -LiteralPath $uninstaller -PathType Leaf) { Invoke-SilentSetup $uninstaller @() }
    $path = (Resolve-Path -LiteralPath $temp).Path
    if ((Split-Path -Parent $path) -eq $dist -and (Split-Path -Leaf $path) -match '^verify-[0-9a-f-]{36}$') {
        Remove-Item -LiteralPath $path -Recurse -Force
    }
}
