; SONAIRE by BenniX — Official Windows Setup Script (Inno Setup 6)
; Crafted & Signed by BenniX Acoustic Labs
#define MyAppName "SONAIRE by BenniX"
#define MyAppShort "SONAIRE"
#define MyAppVersion "3.0.0"
#define MyAppPublisher "BenniX Acoustic Labs"
#define MyAppExeName "SONAIRE.exe"

[Setup]
AppId={{50AA1E26-BE11-4CA0-B3AA-1C50AA1E2026}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppVerName={#MyAppName} (Edition 3.0)
AppPublisher={#MyAppPublisher}
DefaultDirName={autopf}\{#MyAppName}
DefaultGroupName={#MyAppName}
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
OutputDir=..\dist
OutputBaseFilename=SONAIRE-by-BenniX-Setup-{#MyAppVersion}-x64
SetupIconFile=..\soundcard\assets\app.ico
UninstallDisplayIcon={app}\{#MyAppExeName}
WizardStyle=modern
WizardImageFile=..\soundcard\assets\wizard_sidebar.bmp
WizardSmallImageFile=..\soundcard\assets\wizard_small.bmp
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
Compression=lzma2/fast
SolidCompression=no
LicenseFile=..\dist\payload\LICENSE_NOTICE.txt
CloseApplications=yes

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "Tao bieu tuong SONAIRE by BenniX ngoai man hinh Desktop"; GroupDescription: "Loi tat & chay ngam:"
Name: "autostart"; Description: "Tu dong khoi chay ngam cung Windows (thu gon trong khay he thong)"; GroupDescription: "Loi tat & chay ngam:"

[Files]
Source: "..\dist\payload\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Registry]
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "SONAIREbyBenniX"; ValueData: """{app}\{#MyAppExeName}"" --minimized"; Flags: uninsdeletevalue; Tasks: autostart

[Icons]
Name: "{group}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; IconFilename: "{app}\{#MyAppExeName}"
Name: "{group}\Cai dat Driver Micro Ao VB-Cable (Admin)"; Filename: "{app}\drivers\vb-cable\Install-VBCable-Safe.cmd"; WorkingDir: "{app}\drivers\vb-cable"
Name: "{group}\Go cai dat {#MyAppName}"; Filename: "{uninstallexe}"
Name: "{autodesktop}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; IconFilename: "{app}\{#MyAppExeName}"; Tasks: desktopicon

[Run]
Filename: "{app}\drivers\vb-cable\Install-VBCable-Safe.cmd"; WorkingDir: "{app}\drivers\vb-cable"; Description: "Cai dat Driver Micro Ao SONAIRE (VB-Cable — bo qua neu da cai)"; Flags: shellexec postinstall skipifsilent unchecked; Verb: runas
Filename: "powershell.exe"; Parameters: "-NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File ""{app}\scripts\Rename-SonaireMic.ps1"""; Description: "Dinh danh Micro Ao thanh 'SONAIRE Studio Mic (SONAIRE by BenniX)' trong Windows"; Flags: shellexec runhidden postinstall skipifsilent; Verb: runas
Filename: "{app}\{#MyAppExeName}"; Description: "Khoi chay SONAIRE by BenniX ngay"; Flags: nowait postinstall

[Code]
procedure StopRunningAudioApps();
var
  ResultCode: Integer;
begin
  Exec(ExpandConstant('{sys}\taskkill.exe'), '/F /IM SONAIRE.exe', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
  Sleep(350);
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  StopRunningAudioApps();
  Result := '';
end;

function InitializeUninstall(): Boolean;
begin
  StopRunningAudioApps();
  RegDeleteValue(HKEY_CURRENT_USER, 'Software\Microsoft\Windows\CurrentVersion\Run', 'SONAIREbyBenniX');
  Result := True;
end;
