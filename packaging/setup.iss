; Installer for Aybarsatak's Rewind (Inno Setup 6). packaging\build.ps1 runs it.
; Installs for the current user only (no admin prompt), adds Start menu and desktop
; shortcuts, optionally starts with Windows, and registers an uninstaller.

#ifndef AppVersion
  #error Run packaging\build.ps1 instead: it knows the version and has the files ready
#endif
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
#ifdef Signed
; Setup and the uninstaller start copies of themselves, which have to be signed as well.
SignedUninstaller=yes
#if Signed == "tool"
SignTool=rewind
#else
SignedUninstallerDir=..\release\sign
#endif
#endif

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
// Rewind's own updater runs this setup with /UPDATE=1: keep the user's choices and open
// Rewind again afterwards.
function IsUpdate: Boolean;
begin
  Result := ExpandConstant('{param:UPDATE|0}') = '1';
end;

// Updating the ZIP version: only its files change.
function IsPortable: Boolean;
begin
  Result := ExpandConstant('{param:PORTABLE|0}') = '1';
end;

function OpenEvent(Access: DWORD; Inherit: BOOL; Name: String): THandle;
  external 'OpenEventW@kernel32.dll stdcall';
function SetEvent(Event: THandle): BOOL;
  external 'SetEvent@kernel32.dll stdcall';
function CloseHandle(Handle: THandle): BOOL;
  external 'CloseHandle@kernel32.dll stdcall';

// The name a running Rewind goes by, the same as app_id() in src\util.rs.
function RunningName: String;
begin
  Result := GetEnv('REWIND_PROFILE');
  if Result = '' then
    Result := 'Rewind'
  else
    Result := 'Rewind-' + Result;
end;

// Setup's own way of closing programs doesn't work on Rewind: being asked to close, it only
// goes to the tray and keeps recording. So ask it to quit, like the uninstaller does.
function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  I: Integer;
  Quit: THandle;
begin
  Result := '';
  Quit := OpenEvent(2 { EVENT_MODIFY_STATE }, False, 'Local\' + RunningName + '.Quit');
  if Quit <> 0 then
  begin
    SetEvent(Quit);
    CloseHandle(Quit);
  end;
  for I := 1 to 150 do
  begin
    if not CheckForMutexes('Local\' + RunningName + '.SingleInstance') then
      Exit;
    Sleep(200);
  end;
  Result := 'Rewind is still running. Right-click its icon next to the clock, choose Quit, and try again.';
end;
