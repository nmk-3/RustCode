; package.ps1 で検証した配布用フォルダーだけを取り込む。AppId は更新時も変更しない。
#ifndef AppVersion
  #error Run packaging/windows/package.ps1 to build RustCode Setup.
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
SetupIconFile=..\..\editor\assets\rustcode.ico
SetupArchitecture=x64
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
PrivilegesRequired=lowest
DefaultDirName={localappdata}\Programs\RustCode
DisableProgramGroupPage=yes
UsePreviousLanguage=yes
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

[CustomMessages]
en.LanguageServerGroup=Language server setup
en.SetupLanguageServers=Review and download supported language servers after installation
ja.LanguageServerGroup=言語サーバーのセットアップ
ja.SetupLanguageServers=インストール後に対応言語サーバーを確認してダウンロードする
zhCN.LanguageServerGroup=语言服务器设置
zhCN.SetupLanguageServers=安装后查看并下载受支持的语言服务器
zhTW.LanguageServerGroup=語言伺服器設定
zhTW.SetupLanguageServers=安裝後檢視並下載支援的語言伺服器
ko.LanguageServerGroup=언어 서버 설정
ko.SetupLanguageServers=설치 후 지원되는 언어 서버를 검토하고 다운로드
fr.LanguageServerGroup=Configuration des serveurs de langage
fr.SetupLanguageServers=Vérifier et télécharger les serveurs de langage pris en charge après installation
de.LanguageServerGroup=Sprachserver-Einrichtung
de.SetupLanguageServers=Unterstützte Sprachserver nach der Installation prüfen und herunterladen
es.LanguageServerGroup=Configuración de servidores de lenguaje
es.SetupLanguageServers=Revisar y descargar servidores de lenguaje compatibles después de instalar
ptBR.LanguageServerGroup=Configuração de servidores de linguagem
ptBR.SetupLanguageServers=Revisar e baixar servidores de linguagem compatíveis após a instalação
ru.LanguageServerGroup=Настройка языковых серверов
ru.SetupLanguageServers=Просмотреть и загрузить поддерживаемые языковые серверы после установки

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked
Name: "languageservers"; Description: "{cm:SetupLanguageServers}"; GroupDescription: "{cm:LanguageServerGroup}"

[Dirs]
; The app uses this root even when English needs no external language pack.
Name: "{app}\plugins"

[Files]
; data や利用者のプラグインを取り込まない。アンインストールも記録したファイルだけに限る。
Source: "{#Payload}\*"; DestDir: "{app}"; Excludes: "\plugins\*"; Flags: ignoreversion recursesubdirs
; Only extract the pack for the selected Setup language. English is built in.
; Never delete other language directories from an existing installation.
Source: "{#Payload}\plugins\japanese-language-pack\*"; DestDir: "{app}\plugins\japanese-language-pack"; Languages: ja; Flags: ignoreversion recursesubdirs
Source: "{#Payload}\plugins\chinese-simplified-language-pack\*"; DestDir: "{app}\plugins\chinese-simplified-language-pack"; Languages: zhCN; Flags: ignoreversion recursesubdirs
Source: "{#Payload}\plugins\chinese-traditional-language-pack\*"; DestDir: "{app}\plugins\chinese-traditional-language-pack"; Languages: zhTW; Flags: ignoreversion recursesubdirs
Source: "{#Payload}\plugins\korean-language-pack\*"; DestDir: "{app}\plugins\korean-language-pack"; Languages: ko; Flags: ignoreversion recursesubdirs
Source: "{#Payload}\plugins\french-language-pack\*"; DestDir: "{app}\plugins\french-language-pack"; Languages: fr; Flags: ignoreversion recursesubdirs
Source: "{#Payload}\plugins\german-language-pack\*"; DestDir: "{app}\plugins\german-language-pack"; Languages: de; Flags: ignoreversion recursesubdirs
Source: "{#Payload}\plugins\spanish-language-pack\*"; DestDir: "{app}\plugins\spanish-language-pack"; Languages: es; Flags: ignoreversion recursesubdirs
Source: "{#Payload}\plugins\portuguese-brazil-language-pack\*"; DestDir: "{app}\plugins\portuguese-brazil-language-pack"; Languages: ptBR; Flags: ignoreversion recursesubdirs
Source: "{#Payload}\plugins\russian-language-pack\*"; DestDir: "{app}\plugins\russian-language-pack"; Languages: ru; Flags: ignoreversion recursesubdirs

[Icons]
Name: "{userprograms}\RustCode"; Filename: "{app}\rustcode.exe"; WorkingDir: "{app}"
Name: "{userdesktop}\RustCode"; Filename: "{app}\rustcode.exe"; WorkingDir: "{app}"; Tasks: desktopicon

[Run]
Filename: "{app}\rustcode.exe"; Parameters: "{code:LanguageServerLaunchParameters}"; Description: "{cm:LaunchProgram,RustCode}"; WorkingDir: "{app}"; Flags: nowait postinstall skipifsilent runasoriginaluser

[Code]
const
  UninstallKey = 'Software\Microsoft\Windows\CurrentVersion\Uninstall\{FF7ABEB1-9F9B-46F7-8469-BEF3A53259AA}_is1';

var
  PriorVersion: String;

function LanguageServerLaunchParameters(Param: String): String;
begin
  if WizardIsTaskSelected('languageservers') then
    Result := '--setup-language-servers'
  else
    Result := '--skip-language-server-setup';
end;

// Require path, registered version and actual executable version to agree.
function RegisteredVersionAtTarget(var Installed: String): Boolean;
var
  Location: String;
  Packed: Int64;
begin
  Result := False;
  if not RegQueryStringValue(HKCU64, UninstallKey, 'DisplayVersion', Installed) then Exit;
  if not RegQueryStringValue(HKCU64, UninstallKey, 'InstallLocation', Location) then Exit;
  if CompareText(RemoveBackslashUnlessRoot(Location), RemoveBackslashUnlessRoot(WizardDirValue)) <> 0 then Exit;
  if not GetPackedVersion(AddBackslash(WizardDirValue) + 'rustcode.exe', Packed) then Exit;
  Result := VersionToStr(Packed) = Installed + '.0';
end;

function SelectedLanguageCode: String;
begin
  Result := Lowercase(ActiveLanguage);
  if Result = 'zhcn' then Result := 'zh-CN'
  else if Result = 'zhtw' then Result := 'zh-TW'
  else if Result = 'ptbr' then Result := 'pt-BR';
end;

// ssInstall precedes extraction. ssPostInstall follows successful file and
// registry installation and precedes the optional launch on the finish page.
// Never write user settings; the app uses RustCodeLanguage only as a default.
procedure CurStepChanged(CurStep: TSetupStep);
var
  Installed: String;
  OldPacked, NewPacked: Int64;
begin
  if CurStep = ssInstall then
  begin
    PriorVersion := '';
    if not RegisteredVersionAtTarget(PriorVersion) then PriorVersion := '';
  end
  else if CurStep = ssPostInstall then
  begin
    if not RegisteredVersionAtTarget(Installed) or (Installed <> '{#AppVersion}') then Exit;
    if not RegWriteStringValue(HKCU64, UninstallKey, 'RustCodeLanguage', SelectedLanguageCode) then
      Log('Could not record RustCode installer language.');
    // Same-version reinstall must not create or erase a pending upgrade note.
    if PriorVersion = Installed then Exit;
    // Invalidate the target first. The app accepts only a coherent version pair.
    if RegValueExists(HKCU64, UninstallKey, 'RustCodeUpdateVersion') then
      if not RegDeleteValue(HKCU64, UninstallKey, 'RustCodeUpdateVersion') then
      begin
        Log('Could not invalidate old RustCode update record.');
        Exit;
      end;
    if RegValueExists(HKCU64, UninstallKey, 'RustCodeUpdatedFrom') then
      if not RegDeleteValue(HKCU64, UninstallKey, 'RustCodeUpdatedFrom') then Exit;
    if (PriorVersion <> '') and StrToVersion(PriorVersion + '.0', OldPacked) and
       StrToVersion(Installed + '.0', NewPacked) and
       (ComparePackedVersion(NewPacked, OldPacked) > 0) then
    begin
      if not RegWriteStringValue(HKCU64, UninstallKey, 'RustCodeUpdatedFrom', PriorVersion) then Exit;
      if not RegWriteStringValue(HKCU64, UninstallKey, 'RustCodeUpdateVersion', Installed) then
        Log('Could not record completed RustCode upgrade.');
    end;
  end;
end;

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
