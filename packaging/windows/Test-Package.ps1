# 自分でビルドした配布物を検査する。-Launch は画面のある PC でだけ指定する。
param([switch] $Launch, [string] $UpgradeFrom, [switch] $AllLanguages)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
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

# Only markers and manifests are ZIP-only. Both variants carry release notes.
$archiveOnlyFiles = @('rustcode-archive.json', 'rustcode-plugins.sha256', 'rustcode-payload.sha256')
$languagePacks = [ordered]@{
    en = @('en', '')
    ja = @('ja', 'japanese-language-pack')
    zhCN = @('zh-CN', 'chinese-simplified-language-pack')
    zhTW = @('zh-TW', 'chinese-traditional-language-pack')
    ko = @('ko', 'korean-language-pack')
    fr = @('fr', 'french-language-pack')
    de = @('de', 'german-language-pack')
    es = @('es', 'spanish-language-pack')
    ptBR = @('pt-BR', 'portuguese-brazil-language-pack')
    ru = @('ru', 'russian-language-pack')
}


# Validate all language identifiers and pack mappings even when the native smoke
# test runs only a representative subset of languages.
function Test-LanguageDefinitions {
    $script = Get-Content -LiteralPath "$PSScriptRoot\RustCode.iss" -Raw -Encoding UTF8
    $entries = [regex]::Matches($script, '(?m)^Source: "\{#Payload\}\\plugins\\([^"\\]+)\\\*"; DestDir: "\{app\}\\plugins\\([^"\\]+)"; Languages: ([A-Za-z]+); Flags: ignoreversion recursesubdirs\r?$')
    if ($entries.Count -ne 9) { throw 'Incorrect number of language-conditioned installer entries.' }
    foreach ($lang in $languagePacks.Keys) {
        if (!($script -cmatch ('(?m)^Name: "' + [regex]::Escape($lang) + '"; MessagesFile:'))) { throw "Missing Setup language: $lang" }
        if ($lang -ceq 'en') { continue }
        $pair = @($entries | Where-Object { $_.Groups[3].Value -ceq $lang })
        $pack = $languagePacks[$lang][1]
        if ($pair.Count -ne 1 -or $pair[0].Groups[1].Value -cne $pack -or $pair[0].Groups[2].Value -cne $pack) {
            throw "Incorrect Setup language mapping: $lang"
        }
    }
    if (!$script.Contains('Excludes: "\plugins\*"') -or !$script.Contains('Name: "{app}\plugins"')) {
        throw 'Missing generic plugin exclusion or local plugin directory.'
    }
}
Test-LanguageDefinitions
$installerScript = Get-Content -LiteralPath "$PSScriptRoot\RustCode.iss" -Raw -Encoding UTF8
if ($installerScript.Contains('Name: "languageservers";') -or
    $installerScript.Contains('LanguageServerLaunchParameters') -or
    $installerScript.Contains('--setup-language-servers') -or
    !$installerScript.Contains('Flags: nowait postinstall skipifsilent runasoriginaluser')) {
    throw 'Bundled rx-lsp must require no language-server installation task or launch download.'
}
function Test-BundledLsp([string] $Folder) {
    python -B "$root\scripts\lsp\smoke-bundled-rx-lsp.py" "$Folder\rustcode.exe" "$Folder\THIRD-PARTY-NOTICES.txt"
    if ($LASTEXITCODE -ne 0) { throw "Bundled rx-lsp smoke failed: $Folder" }
}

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

# For upgrades and reinstalls, nonselected old language packs must stay byte-for-byte
# intact. They are user-owned now; standing Setup must not remove or refresh them.
function Get-UnselectedPackHashes([string] $Folder, [string] $Language) {
    $hashes = @{}
    $selected = $languagePacks[$Language][1]
    foreach ($pair in $languagePacks.Values) {
        $pack = $pair[1]
        if (!$pack -or $pack -ceq $selected) { continue }
        $path = Join-Path $Folder "plugins\$pack"
        if (!(Test-Path -LiteralPath $path -PathType Container)) { continue }
        foreach ($file in (Get-ChildItem -LiteralPath $path -File -Recurse -Force)) {
            $hashes[$file.FullName.Substring($Folder.Length + 1)] = (Get-FileHash -LiteralPath $file.FullName).Hash
        }
    }
    return $hashes
}

function Test-InstallerPayload([string] $Portable, [string] $Install, [System.IO.FileInfo[]] $Files,
                              [string] $Language, [hashtable] $Preserved = @{}, [switch] $Fresh) {
    Test-ArchiveOnlyFiles $Install -Absent
    if (!(Test-Path -LiteralPath "$Install\plugins" -PathType Container)) {
        throw 'Missing local plugin root (required even for English).'
    }
    $selected = $languagePacks[$Language][1]
    foreach ($file in $Files) {
        $relative = $file.FullName.Substring($Portable.Length + 1)
        if ($archiveOnlyFiles -ccontains $relative) { continue }
        if ($relative.StartsWith('plugins\', [StringComparison]::Ordinal) -and
            (!$selected -or !$relative.StartsWith("plugins\$selected\", [StringComparison]::Ordinal))) {
            continue
        }
        if ((Get-FileHash -LiteralPath $file.FullName).Hash -ne (Get-FileHash -LiteralPath (Join-Path $Install $relative)).Hash) {
            throw "Installer payload differs from ZIP: $relative"
        }
    }
    $actual = Get-UnselectedPackHashes $Install $Language
    if ($actual.Count -ne $Preserved.Count) { throw "Unexpected nonselected pack files for /LANG=$Language" }
    foreach ($relative in $actual.Keys) {
        if (!$Preserved.ContainsKey($relative) -or $actual[$relative] -ne $Preserved[$relative]) {
            throw "Nonselected pack was installed or changed: $relative"
        }
    }
    foreach ($pair in $languagePacks.Values) {
        $pack = $pair[1]
        if ($pack -and $pack -cne $selected -and (Test-Path -LiteralPath "$Install\plugins\$pack")) {
            if (!($Preserved.Keys | Where-Object { $_.StartsWith("plugins\$pack\", [StringComparison]::Ordinal) })) {
                throw "Unexpected nonselected language directory: $pack"
            }
        }
    }
    if ($Fresh) {
        $entries = @(Get-ChildItem -LiteralPath "$Install\plugins" -Force)
        if (!$selected) {
            if ($entries.Count -ne 0) { throw 'English fresh install must have an empty plugin root.' }
        } else {
            if ($entries.Count -ne 1 -or !$entries[0].PSIsContainer -or $entries[0].Name -cne $selected) {
                throw "Unexpected plugin root entries for /LANG=$Language"
            }
            $prefix = "plugins\$selected\"
            $expected = @($Files | Where-Object { $_.FullName.Substring($Portable.Length + 1).StartsWith($prefix, [StringComparison]::Ordinal) })
            $installed = @(Get-ChildItem -LiteralPath "$Install\$prefix" -File -Recurse -Force)
            if ($installed.Count -ne $expected.Count) { throw 'Unexpected selected language files.' }
        }
    }
    $reg = Get-ItemProperty -LiteralPath $key
    if ($reg.RustCodeLanguage -cne $languagePacks[$Language][0]) { throw "Incorrect registered language for /LANG=$Language" }
}

function Test-UpgradeRecord([string] $Previous = '') {
    $reg = Get-ItemProperty -LiteralPath $key
    if ($Previous) {
        if ($reg.RustCodeUpdatedFrom -cne $Previous -or $reg.RustCodeUpdateVersion -cne $version) {
            throw 'Missing or incorrect completed upgrade record.'
        }
    } elseif ($reg.RustCodeUpdatedFrom -or $reg.RustCodeUpdateVersion) {
        throw 'A fresh install must not have an upgrade record.'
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
    $expectedPacks = @($languagePacks.Values | ForEach-Object { $_[1] } | Where-Object { $_ })
    if ((Compare-Object $expectedPacks @($packs.Name) -CaseSensitive)) { throw 'Incorrect bundled ZIP language packs.' }
    if (!(Test-Path -LiteralPath "$portable\RELEASE_NOTES.md" -PathType Leaf) -or
        (Get-FileHash -LiteralPath "$portable\RELEASE_NOTES.md").Hash -ne (Get-FileHash -LiteralPath "$dist\RELEASE_NOTES.md").Hash) {
        throw 'Incorrect ZIP release notes.'
    }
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
    Test-BundledLsp $portable
    Write-Host "ZIP and checksums OK ($($files.Count) files, $($packs.Count) language packs)"
    $prior = ''
    $selected = 'ja'
    $preserved = @{}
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
        $prior = $oldVersion
        # A legacy updater passes neither /LANG nor /DIR. Setup must inherit
        # the previous Japanese selection; the explicit English reinstallation
        # below then exercises the new updater's override.
        $selected = 'ja'
        $preserved = Get-UnselectedPackHashes $install $selected
        Invoke-SilentSetup $setup @('/MERGETASKS="!desktopicon"')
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
    Test-InstallerPayload $portable $install $files $selected $preserved -Fresh:(!$UpgradeFrom)
    Test-UpgradeRecord $prior
    Test-BundledLsp $install
    Write-Host 'Setup, registration, selected language, upgrade record and file comparison OK'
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
    # Mark an existing now-nonselected built-in pack as modified and ensure the
    # explicit English reinstall leaves every nonselected file untouched.
    $customized = "$install\plugins\japanese-language-pack\README.md"
    if (Test-Path -LiteralPath $customized -PathType Leaf) {
        Set-Content -LiteralPath $customized -Value 'personal notes' -Encoding Ascii
    }
    $preserved = Get-UnselectedPackHashes $install 'en'
    Invoke-SilentSetup $setup ($options + '/LANG=en')
    Test-InstallerPayload $portable $install $files 'en' $preserved
    Test-UpgradeRecord $prior
    # No /LANG: the previous language is the default for silent reinstallation.
    Invoke-SilentSetup $setup $options
    Test-InstallerPayload $portable $install $files 'en' $preserved
    Test-UpgradeRecord $prior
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

    # Clean installs exercise English (no external language pack), Japanese
    # and the two nontrivial regional identifiers. -AllLanguages exercises all ten.
    # All ten mappings have also been checked above without an installation.
    # An unrelated parent plugin directory must never be the installed app's root.
    New-Item -ItemType Directory -Path "$temp\plugins\unrelated-parent-plugin" -Force | Out-Null
    Set-Content -LiteralPath "$temp\plugins\unrelated-parent-plugin\keep.txt" -Value 'unrelated' -Encoding Ascii
    $smokeLanguages = if ($AllLanguages) { $languagePacks.Keys } else { @('en', 'ja', 'zhTW', 'ptBR') }
    foreach ($lang in $smokeLanguages) {
        if (!$UpgradeFrom -and $lang -ceq 'ja') { continue } # already tested on a clean path
        $install = "$temp\language-$lang"
        $uninstaller = "$install\unins000.exe"
        $langOptions = @(('/DIR="' + $install + '"'), '/MERGETASKS="!desktopicon"', "/LANG=$lang")
        Invoke-SilentSetup $setup $langOptions
        Test-InstallerPayload $portable $install $files $lang -Fresh
        if ((Get-Content -LiteralPath "$temp\plugins\unrelated-parent-plugin\keep.txt") -cne 'unrelated') {
            throw 'Parent plugin directory was changed.'
        }
        Test-UpgradeRecord
        Test-Shortcuts
        Invoke-SilentSetup $uninstaller @()
        foreach ($path in $key, $shortcut, $desktop, $uninstaller) {
            if (Test-Path -LiteralPath $path) { throw "Uninstall left $path after /LANG=$lang" }
        }
        Write-Host "/LANG=$lang fresh install OK"
    }
} finally {
    if (Test-Path -LiteralPath $uninstaller -PathType Leaf) { Invoke-SilentSetup $uninstaller @() }
    $path = (Resolve-Path -LiteralPath $temp).Path
    if ((Split-Path -Parent $path) -eq $dist -and (Split-Path -Leaf $path) -match '^verify-[0-9a-f-]{36}$') {
        Remove-Item -LiteralPath $path -Recurse -Force
    }
}
