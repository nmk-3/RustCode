; package.ps1 で検証した配布用フォルダーだけを取り込む。AppId は更新時も変更しない。
#ifndef AppVersion
  #error Run package.ps1 to build RustCode Setup.
#endif

[Setup]
AppId={{FF7ABEB1-9F9B-46F7-8469-BEF3A53259AA}
AppName=RustCode
AppVersion={#AppVersion}
AppPublisher=nmk-3
AppPublisherURL=https://github.com/nmk-3/RustCode
AppSupportURL=https://github.com/nmk-3/RustCode/issues
AppUpdatesURL=https://github.com/nmk-3/RustCode/releases
VersionInfoVersion={#AppVersion}.0
VersionInfoProductName=RustCode
VersionInfoDescription=RustCode Setup
VersionInfoCompany=nmk-3
SetupIconFile=..\editor\assets\rustcode.ico
SetupArchitecture=x64
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
PrivilegesRequired=lowest
DefaultDirName={localappdata}\Programs\RustCode
DisableProgramGroupPage=yes
UninstallDisplayName=RustCode
UninstallDisplayIcon={app}\rustcode.exe
WizardStyle=modern dynamic
Compression=lzma2
SolidCompression=yes
OutputBaseFilename=RustCode-v{#AppVersion}-windows-x64-setup
SetupMutex=RustCode-FF7ABEB1-9F9B-46F7-8469-BEF3A53259AA

[Languages]
Name: "en"; MessagesFile: "compiler:Default.isl"
Name: "ja"; MessagesFile: "compiler:Languages\Japanese.isl"
Name: "zhCN"; MessagesFile: "compiler:Languages\ChineseSimplified.isl"
Name: "zhTW"; MessagesFile: "compiler:Languages\ChineseTraditional.isl"
Name: "ko"; MessagesFile: "compiler:Languages\Korean.isl"
Name: "fr"; MessagesFile: "compiler:Languages\French.isl"
Name: "de"; MessagesFile: "compiler:Languages\German.isl"
Name: "es"; MessagesFile: "compiler:Languages\Spanish.isl"
Name: "ptBR"; MessagesFile: "compiler:Languages\BrazilianPortuguese.isl"
Name: "ru"; MessagesFile: "compiler:Languages\Russian.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
; data や利用者のプラグインを取り込まない。アンインストールも記録したファイルだけに限る。
Source: "{#Payload}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs

[Icons]
Name: "{userprograms}\RustCode"; Filename: "{app}\rustcode.exe"; WorkingDir: "{app}"
Name: "{userdesktop}\RustCode"; Filename: "{app}\rustcode.exe"; WorkingDir: "{app}"; Tasks: desktopicon

[Run]
Filename: "{app}\rustcode.exe"; Description: "{cm:LaunchProgram,RustCode}"; WorkingDir: "{app}"; Flags: nowait postinstall skipifsilent

[Code]
const
  UninstallKey = 'Software\Microsoft\Windows\CurrentVersion\Uninstall\{FF7ABEB1-9F9B-46F7-8469-BEF3A53259AA}_is1';

// 自動更新を開始してから別のインストーラーで版やインストール先が変わったときは中止する。
function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Expected, Installed, Location, Exe: String;
  PreviousVersion, TargetVersion: Int64;
  Retry: Integer;
  FileStream: TFileStream;
begin
  Result := '';
  Expected := ExpandConstant('{param:RUSTCODEUPDATE|}');
  if Expected = '' then Exit;
  Result := 'RustCode installation changed. Please check for updates again.';
  if not RegQueryStringValue(HKCU64, UninstallKey, 'DisplayVersion', Installed) or
     (Installed <> Expected) or
     not RegQueryStringValue(HKCU64, UninstallKey, 'InstallLocation', Location) or
     (CompareText(RemoveBackslashUnlessRoot(Location), RemoveBackslashUnlessRoot(WizardDirValue)) <> 0) then Exit;
  Exe := AddBackslash(WizardDirValue) + 'rustcode.exe';
  if not GetPackedVersion(Exe, PreviousVersion) or
     (VersionToStr(PreviousVersion) <> Expected + '.0') or
     not StrToVersion('{#AppVersion}.0', TargetVersion) or
     (ComparePackedVersion(TargetVersion, PreviousVersion) <= 0) then Exit;
  // 実行ファイルが解放されるまで待つ。ほかのプロセスは閉じない。
  Result := 'RustCode is still running. Please close it and try again.';
  for Retry := 1 to 100 do
  begin
    try
      FileStream := TFileStream.Create(Exe, fmOpenReadWrite or fmShareExclusive);
      FileStream.Free;
      Result := '';
      Exit;
    except
      Sleep(100);
    end;
  end;
end;
