#ifndef MyAppVersion
  #define MyAppVersion "1.0.0"
#endif

[Setup]
AppId={{7C3D4B6A-5D8E-4E2A-9F1B-3C8A4B7D2E1F}
AppName=Grade Menu
AppVersion={#MyAppVersion}
AppPublisher=KohiFish
DefaultDirName={localappdata}\Programs\Grade Menu
DefaultGroupName=Grade Menu
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
OutputDir=..\dist
OutputBaseFilename=Grade-Menu-Setup-x86_64
SetupIconFile=..\assets\icon.ico
UninstallDisplayIcon={app}\grade-menu.exe
Compression=lzma2/ultra64
SolidCompression=yes
WizardStyle=modern
CloseApplications=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "..\target\release\grade-menu.exe"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\Grade Menu"; Filename: "{app}\grade-menu.exe"; IconFilename: "{app}\grade-menu.exe"
Name: "{group}\Uninstall Grade Menu"; Filename: "{uninstallexe}"
Name: "{autodesktop}\Grade Menu"; Filename: "{app}\grade-menu.exe"; IconFilename: "{app}\grade-menu.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\grade-menu.exe"; Description: "{cm:LaunchProgram,Grade Menu}"; Flags: nowait postinstall skipifsilent
