; The installer and portable ZIP carry the same GUI executable.
; VER comes from the compiler engine. The ISCC.exe launcher may report 0.0.0.
#if VER < EncodeVer(6, 3, 0)
  #error Xoop requires Inno Setup 6.3 or newer.
#endif
#define XoopPanel "..\assets\windows\installer\Panel.png"
#define XoopMark "..\assets\icons\Classic.png"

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
DisableWelcomePage=no
ShowLanguageDialog=no
LanguageDetectionMethod=uilanguage
; The old English-only installer saved its language even on localized systems.
UsePreviousLanguage=no
UninstallDisplayIcon={app}\Xoop.exe
CloseApplications=yes
RestartApplications=no
; Use the system's appearance for the entire wizard, including the native
; uninstall confirmation, progress and result dialogs. Keep contrast mode.
#if Ver >= EncodeVer(6, 7, 0)
WizardStyle=modern dynamic polar hidebevels
WizardBackColor=#f6f9ff
WizardBackColorDynamicDark=#101b32
#elif Ver >= EncodeVer(6, 6, 0)
WizardStyle=modern dynamic polar
#else
WizardStyle=modern
#endif
#if Ver >= EncodeVer(6, 5, 2)
WizardImageFile={#XoopPanel}
WizardSmallImageFile={#XoopMark}
#else
WizardImageFile={#XoopBmpDir}\Panel.bmp
WizardSmallImageFile={#XoopBmpDir}\Classic.bmp
#endif
#if Ver >= EncodeVer(6, 6, 0)
WizardImageFileDynamicDark={#XoopPanel}
WizardSmallImageFileDynamicDark={#XoopMark}
WizardSmallImageBackColor=clNone
WizardSmallImageBackColorDynamicDark=clNone
#endif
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

#include "installer\windows\languages.iss"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
; Only the executable belongs to the installer. Preserve user-created .loop-data.
Source: "..\dist\xoop-windows-{#XoopArch}.exe"; DestDir: "{app}"; DestName: "Xoop.exe"; Flags: replacesameversion

[Icons]
; Match CPUI's AppUserModelID so pinned shortcuts use the running app's tasks.
Name: "{userprograms}\Xoop"; Filename: "{app}\Xoop.exe"; WorkingDir: "{app}"; AppUserModelID: "app.xoop.gpui"
Name: "{userdesktop}\Xoop"; Filename: "{app}\Xoop.exe"; WorkingDir: "{app}"; AppUserModelID: "app.xoop.gpui"; Tasks: desktopicon

[Run]
Filename: "{app}\Xoop.exe"; Description: "{cm:LaunchProgram,Xoop}"; Flags: nowait postinstall skipifsilent

[Code]
const
  RunKey = 'Software\Microsoft\Windows\CurrentVersion\Run';

procedure InitializeUninstallProgressForm;
begin
  { Inno has already obtained consent. Its Cancel button is disabled for
    the whole removal. Fit the window to the localized status and real bar. }
  if UninstallSilent then Exit;
  with UninstallProgressForm do begin
    if CancelButton.Enabled then Exit;
    CancelButton.Visible := False;
    Bevel.Visible := False;
    BeveledLabel.Visible := False;
    PageDescriptionLabel.AdjustHeight;
    if MainPanel.Height < PageDescriptionLabel.Top + PageDescriptionLabel.Height + ScaleY(6) then
      MainPanel.Height := PageDescriptionLabel.Top + PageDescriptionLabel.Height + ScaleY(6);
    InnerNotebook.Top := MainPanel.Top + MainPanel.Height + ScaleY(6);
    StatusLabel.WordWrap := True;
    StatusLabel.AdjustHeight;
    ProgressBar.Top := StatusLabel.Top + StatusLabel.Height + ScaleY(12);
    ClientHeight := InnerNotebook.Top + ProgressBar.Top + ProgressBar.Height + ScaleY(30);
    OuterNotebook.Height := ClientHeight;
  end;
end;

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
