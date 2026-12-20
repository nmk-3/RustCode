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
