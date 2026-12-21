; Installer for Aybarsatak's Rewind (Inno Setup 6).
; Build: put the release files in ..\release\stage, then run
;   ISCC.exe packaging\setup.iss
; Installs for the current user only (no admin prompt), adds Start menu and desktop
; shortcuts, optionally starts with Windows, and registers an uninstaller.

#define AppVersion "2.1.0"
#define AppName "Aybarsatak's Rewind"

[Setup]
AppId={{B8F4D2A1-7C3E-4F5A-9D21-6E8A0C4B3F17}
AppName={#AppName}
AppVersion={#AppVersion}
AppVerName={#AppName} {#AppVersion}
AppPublisher=Aybarsatak
AppPublisherURL=https://github.com/Aybarsatak/Aybarsataks-Rewind
AppSupportURL=https://github.com/Aybarsatak/Aybarsataks-Rewind/issues
DefaultDirName={localappdata}\Programs\Aybarsataks Rewind
DisableProgramGroupPage=yes
DisableDirPage=auto
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.19041
OutputDir=..\release
OutputBaseFilename=Aybarsataks-Rewind-Setup-{#AppVersion}
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
UninstallDisplayName={#AppName}
UninstallDisplayIcon={app}\Rewind.exe
CloseApplications=yes
RestartApplications=no

[Tasks]
Name: "desktopicon"; Description: "Create a desktop shortcut"
Name: "startup"; Description: "Start Rewind when Windows starts (hidden in the tray, ready to clip)"

[Files]
Source: "..\release\stage\Rewind.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\release\stage\ffmpeg.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\release\stage\README.txt"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\release\stage\LICENSE.txt"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\release\stage\FFmpeg-LICENSE.txt"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\release\stage\FFmpeg-SOURCE.txt"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\{#AppName}"; Filename: "{app}\Rewind.exe"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\Rewind.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\Rewind.exe"; Parameters: "--autostart=on"; Flags: runhidden waituntilterminated; Tasks: startup
Filename: "{app}\Rewind.exe"; Parameters: "--autostart=off"; Flags: runhidden waituntilterminated; Tasks: not startup
Filename: "{app}\Rewind.exe"; Description: "Open {#AppName} now"; Flags: postinstall nowait skipifsilent

[UninstallRun]
; Closes a running Rewind, then removes start-with-Windows, sign-ins and its data folder.
Filename: "{app}\Rewind.exe"; Parameters: "--cleanup"; Flags: runhidden waituntilterminated; RunOnceId: "RewindCleanup"
