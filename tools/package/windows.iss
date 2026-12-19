#define ProjectName "simple_live_desktop"
#define Launcher DisplayName + ".exe"

[Setup]
AppId={#ProjectName}
AppName={#DisplayName}
AppVersion={#AppVersion}
AppPublisher=xiaoyaocz
AppPublisherURL=https://github.com/xiaoyaocz/simple_live_desktop
AppUpdatesURL=https://github.com/xiaoyaocz/simple_live_desktop/releases
VersionInfoVersion={#VersionInfo}
VersionInfoProductName={#DisplayName}
DefaultDirName={localappdata}\Programs\{#DisplayName}
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
DisableProgramGroupPage=yes
UninstallDisplayName={#DisplayName}
UninstallDisplayIcon={app}\{#Launcher}
SetupIconFile=..\..\apps\simple_live_desktop\assets\simple_live_desktop.ico
Compression=lzma2
SolidCompression=yes
WizardStyle=modern

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; Flags: unchecked

[InstallDelete]
; Keep the original AppId and previous installation directory on upgrades.
Type: files; Name: "{userprograms}\{#ProjectName}.lnk"; Check: FileExists(ExpandConstant('{app}\{#ProjectName}.exe'))
Type: files; Name: "{userdesktop}\{#ProjectName}.lnk"; Check: FileExists(ExpandConstant('{app}\{#ProjectName}.exe'))
Type: files; Name: "{app}\{#ProjectName}-cli.exe"
Type: files; Name: "{app}\{#ProjectName}.exe"

[Files]
Source: "{#Stage}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs

[Icons]
Name: "{userprograms}\{#DisplayName}"; Filename: "{app}\{#Launcher}"
Name: "{userdesktop}\{#DisplayName}"; Filename: "{app}\{#Launcher}"; Tasks: desktopicon

[Run]
Filename: "{app}\{#Launcher}"; Description: "{cm:LaunchProgram,{#DisplayName}}"; Flags: nowait postinstall skipifsilent
