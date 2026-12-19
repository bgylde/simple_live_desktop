#define ProjectName "simple_live_desktop"
#define Launcher ProjectName + ".exe"

[Setup]
AppId={#ProjectName}
AppName={#ProjectName}
AppVersion={#AppVersion}
AppPublisher=xiaoyaocz
AppPublisherURL=https://github.com/xiaoyaocz/simple_live_desktop
AppUpdatesURL=https://github.com/xiaoyaocz/simple_live_desktop/releases
VersionInfoVersion={#VersionInfo}
DefaultDirName={localappdata}\Programs\{#ProjectName}
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
DisableProgramGroupPage=yes
UninstallDisplayIcon={app}\{#Launcher}
SetupIconFile=..\..\apps\simple_live_desktop\assets\simple_live_desktop.ico
Compression=lzma2
SolidCompression=yes
WizardStyle=modern

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; Flags: unchecked

[Files]
Source: "{#Stage}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs

[Icons]
Name: "{userprograms}\{#ProjectName}"; Filename: "{app}\{#Launcher}"
Name: "{userdesktop}\{#ProjectName}"; Filename: "{app}\{#Launcher}"; Tasks: desktopicon

[Run]
Filename: "{app}\{#Launcher}"; Description: "{cm:LaunchProgram,{#ProjectName}}"; Flags: nowait postinstall skipifsilent
