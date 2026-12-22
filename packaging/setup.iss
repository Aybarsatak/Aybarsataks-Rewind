; Installer for Aybarsatak's Rewind (Inno Setup 6).
; Build: put the release files in ..\release\stage, then run
;   ISCC.exe packaging\setup.iss
; Installs for the current user only (no admin prompt), adds Start menu and desktop
; shortcuts, optionally starts with Windows, and registers an uninstaller.

#define AppVersion "3.0.1"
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
SetupIconFile=..\assets\icon.ico
VersionInfoVersion={#AppVersion}
OutputBaseFilename=Aybarsataks-Rewind-Setup-{#AppVersion}
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
UninstallDisplayName={#AppName}
UninstallDisplayIcon={app}\Rewind.exe
CloseApplications=yes
RestartApplications=no
Uninstallable=not IsPortable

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
Name: "{autoprograms}\{#AppName}"; Filename: "{app}\Rewind.exe"; Check: not IsPortable
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\Rewind.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\Rewind.exe"; Parameters: "--autostart=on"; Flags: runhidden waituntilterminated; Tasks: startup; Check: not IsUpdate
Filename: "{app}\Rewind.exe"; Parameters: "--autostart=off"; Flags: runhidden waituntilterminated; Tasks: not startup; Check: not IsUpdate
Filename: "{app}\Rewind.exe"; Description: "Open {#AppName} now"; Flags: postinstall nowait skipifsilent
Filename: "{app}\Rewind.exe"; Parameters: "--updated"; Flags: nowait; Check: IsUpdate

[UninstallRun]
; Closes a running Rewind, then removes start-with-Windows, sign-ins and its data folder.
Filename: "{app}\Rewind.exe"; Parameters: "--cleanup"; Flags: runhidden waituntilterminated; RunOnceId: "RewindCleanup"

[Code]
// Rewind's own updater runs this setup with /UPDATE=1: keep the user's choices, wait for
// Rewind to close, and open it again afterwards.
function IsUpdate: Boolean;
begin
  Result := ExpandConstant('{param:UPDATE|0}') = '1';
end;

// Updating the ZIP version: only its files change.
function IsPortable: Boolean;
begin
  Result := ExpandConstant('{param:PORTABLE|0}') = '1';
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  I: Integer;
begin
  Result := '';
  if IsUpdate then
  begin
    for I := 1 to 60 do
    begin
      if not CheckForMutexes('Local\Rewind.SingleInstance') then
        Exit;
      Sleep(500);
    end;
    Result := 'Rewind is still running. Close it and try the update again.';
  end;
end;
