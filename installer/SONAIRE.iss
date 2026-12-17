; SONAIRE by BenniX — Official Windows Setup Script (Inno Setup 6)
; Crafted & Signed by BenniX Acoustic Labs
#define MyAppName "SONAIRE by BenniX"
#define MyAppShort "SONAIRE"
#define MyAppVersion "4.1.0"
#define MyAppPublisher "BenniX Acoustic Labs"
#define MyAppExeName "SONAIRE.exe"

[Setup]
AppId={{50AA1E26-BE11-4CA0-B3AA-1C50AA1E2026}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppVerName={#MyAppName} (Edition 4.1)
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
Filename: "powershell.exe"; Parameters: "-NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File ""{app}\scripts\Setup-SonaireAudio.ps1"" -DriverDir ""{app}\drivers\vb-cable"" -InstallDriverIfMissing"; Description: "Cai dat Micro Ao (neu chua co) & Dinh danh thanh 'SONAIRE Studio Mic (by BenniX)' (1 lan UAC duy nhat)"; Flags: shellexec runhidden waituntilterminated postinstall skipifsilent; Verb: runas
Filename: "powershell.exe"; Parameters: "-NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File ""{app}\scripts\Setup-SonaireAudio.ps1"""; Flags: runhidden waituntilterminated postinstall skipifnotsilent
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
