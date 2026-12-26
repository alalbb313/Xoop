; The installer and portable ZIP carry the same GUI executable.
[Setup]
AppId=alalbb313.Xoop
AppName=Xoop
AppVersion={#XoopVersion}
AppPublisher=alalbb313
AppPublisherURL=https://github.com/alalbb313/Xoop
AppSupportURL=https://github.com/alalbb313/Xoop/issues
AppUpdatesURL=https://github.com/alalbb313/Xoop/releases/latest
VersionInfoVersion={#XoopVersion}.0
VersionInfoProductVersion={#XoopVersion}.0
VersionInfoProductTextVersion={#XoopVersion}
PrivilegesRequired=lowest
DefaultDirName={localappdata}\Programs\Xoop
DisableProgramGroupPage=yes
UninstallDisplayIcon={app}\Xoop.exe
CloseApplications=yes
RestartApplications=no
WizardStyle=modern
OutputDir=..\dist
OutputBaseFilename=xoop-windows-{#XoopArch}-setup
Compression=lzma2
#ifdef XoopIcon
SetupIconFile={#XoopIcon}
#endif
#if XoopArch == "arm64"
ArchitecturesAllowed=arm64
ArchitecturesInstallIn64BitMode=arm64
#elif XoopArch == "x86_64"
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
#else
ArchitecturesAllowed=x86compatible
#endif

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
; Only the executable belongs to the installer. Preserve user-created .loop-data.
Source: "..\dist\xoop-windows-{#XoopArch}.exe"; DestDir: "{app}"; DestName: "Xoop.exe"; Flags: replacesameversion

[Icons]
Name: "{userprograms}\Xoop"; Filename: "{app}\Xoop.exe"; WorkingDir: "{app}"
Name: "{userdesktop}\Xoop"; Filename: "{app}\Xoop.exe"; WorkingDir: "{app}"; Tasks: desktopicon

[Run]
Filename: "{app}\Xoop.exe"; Description: "{cm:LaunchProgram,Xoop}"; Flags: nowait postinstall skipifsilent

[Code]
const
  RunKey = 'Software\Microsoft\Windows\CurrentVersion\Run';

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  LoginCommand: String;
begin
  { A portable copy can own this login item instead. }
  if CurUninstallStep = usPostUninstall then
    if RegQueryStringValue(HKCU, RunKey, 'Xoop', LoginCommand) then
      if CompareText(LoginCommand, ExpandConstant('"{app}\Xoop.exe" --login')) = 0 then
        RegDeleteValue(HKCU, RunKey, 'Xoop');
end;
