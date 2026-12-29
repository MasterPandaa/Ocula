; Ocula Inno Setup 6 installer script (Plug-and-Play, 0 background services, zero UPX).
#ifndef AppVersion
  #define AppVersion "0.1.0.0"
#endif
#ifndef AppArch
  #define AppArch "x64"
#endif
#ifndef PayloadDir
  #define PayloadDir "..\..\target\release"
#endif
#ifndef OutputDir
  #define OutputDir "..\..\target\release-dist"
#endif

[Setup]
AppId={{9C7A2F40-6B1E-4D83-A154-2E9F8B70D112}
AppName=Ocula
AppVersion={#AppVersion}
AppPublisher=Ocula Contributors
AppPublisherURL=https://github.com/MasterPandaa/Ocula
AppSupportURL=https://github.com/MasterPandaa/Ocula/issues
DefaultDirName={autopf}\Ocula
DefaultGroupName=Ocula
DisableProgramGroupPage=yes
LicenseFile=..\..\THIRD_PARTY_NOTICES.md
Compression=lzma2/ultra64
SolidCompression=yes
UsePreviousAppDir=yes
PrivilegesRequired=admin
PrivilegesRequiredOverridesAllowed=dialog commandline
OutputDir={#OutputDir}
OutputBaseFilename=Ocula-Setup-{#AppVersion}-{#AppArch}
WizardStyle=modern
SetupIconFile=..\..\assets\windows\ocula.ico
UninstallDisplayIcon={app}\ocula-ctl.exe
WizardImageFile=assets\wizard-sidebar.bmp,assets\wizard-sidebar-200.bmp
WizardSmallImageFile=assets\wizard-small.bmp,assets\wizard-small-200.bmp
UninstallDisplayName=Ocula (Native Image & Video Extensions)
VersionInfoVersion={#AppVersion}
VersionInfoCompany=Ocula Contributors
VersionInfoDescription=Ocula Native Image & Video Extensions Setup
VersionInfoProductName=Ocula
#if AppArch == "x64"
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
#elif AppArch == "arm64"
ArchitecturesAllowed=arm64
ArchitecturesInstallIn64BitMode=arm64
#endif

[Messages]
FinishedLabel=Setup has finished installing [name].%n%nNative image and video thumbnails and previews are now active automatically in File Explorer, Windows Photos, and Media Player (0 MB idle RAM, no application window needs to be opened).

[Files]
Source: "{#PayloadDir}\ocula_shell.dll"; DestDir: "{app}"; Flags: ignoreversion restartreplace uninsrestartdelete
Source: "{#PayloadDir}\ocula_wic.dll";   DestDir: "{app}"; Flags: ignoreversion restartreplace uninsrestartdelete
Source: "{#PayloadDir}\ocula_mf.dll";    DestDir: "{app}"; Flags: ignoreversion restartreplace uninsrestartdelete
Source: "{#PayloadDir}\ocula-ctl.exe";   DestDir: "{app}"; Flags: ignoreversion
Source: "{#PayloadDir}\av*.dll";         DestDir: "{app}"; Flags: ignoreversion restartreplace uninsrestartdelete
Source: "{#PayloadDir}\sw*.dll";         DestDir: "{app}"; Flags: ignoreversion restartreplace uninsrestartdelete
Source: "{#PayloadDir}\THIRD_PARTY_NOTICES.md"; DestDir: "{app}"; Flags: ignoreversion

[Run]
Filename: "{app}\ocula-ctl.exe"; Parameters: "install --scope {code:GetOculaScope} --dir ""{app}"""; StatusMsg: "Registering Ocula codecs and refreshing thumbnails..."; Flags: runhidden waituntilterminated

[UninstallRun]
Filename: "{app}\ocula-ctl.exe"; Parameters: "uninstall --scope {code:GetOculaScope}"; Flags: runhidden waituntilterminated; RunOnceId: "OculaUnregister"

[Code]
const
  OculaUninstallKey = 'Software\Microsoft\Windows\CurrentVersion\Uninstall\{9C7A2F40-6B1E-4D83-A154-2E9F8B70D112}_is1';
  OculaClsidKey     = 'Software\Classes\CLSID\{7F4B2C10-9D3E-4A81-B6E2-1C5A8D90E301}\InprocServer32';

var
  MaintenancePage: TInputOptionWizardPage;
  IsAlreadyInstalled: Boolean;
  ExistingFromInno: Boolean;
  ExistingInstallDir: String;
  ExistingUninstallExe: String;
  ExistingScope: String;
  MaintenanceDone: Boolean;

function GetOculaScope(Param: String): String;
begin
  if IsAdminInstallMode then
    Result := 'machine'
  else
    Result := 'user';
end;

procedure SafeNotifyShellIconCache;
var
  ResultCode: Integer;
begin
  // Non-destructive Windows shell icon/thumbnail notification (NEVER kills explorer.exe).
  Exec(ExpandConstant('{sys}\ie4uinit.exe'), '-show', '', SW_HIDE, ewNoWait, ResultCode);
end;

function QueryExistingUninstall(RootKey: Integer): Boolean;
var
  UninstStr: String;
  InstLoc: String;
begin
  Result := False;
  if RegQueryStringValue(RootKey, OculaUninstallKey, 'UninstallString', UninstStr) then
  begin
    ExistingUninstallExe := RemoveQuotes(Trim(UninstStr));
    if RegQueryStringValue(RootKey, OculaUninstallKey, 'InstallLocation', InstLoc) then
      ExistingInstallDir := RemoveBackslashUnlessRoot(Trim(InstLoc))
    else
      ExistingInstallDir := ExtractFileDir(ExistingUninstallExe);
    ExistingFromInno := True;
    if RootKey = HKCU then
      ExistingScope := 'user'
    else
      ExistingScope := 'machine';
    Result := True;
  end;
end;

procedure DetectExistingInstall;
var
  DllPath: String;
begin
  IsAlreadyInstalled := False;
  ExistingFromInno := False;
  ExistingInstallDir := '';
  ExistingUninstallExe := '';
  ExistingScope := 'machine';

  if QueryExistingUninstall(HKLM64) or QueryExistingUninstall(HKLM32) or QueryExistingUninstall(HKCU) then
  begin
    IsAlreadyInstalled := True;
    Exit;
  end;

  if RegQueryStringValue(HKLM64, OculaClsidKey, '', DllPath) or RegQueryStringValue(HKLM32, OculaClsidKey, '', DllPath) then
  begin
    IsAlreadyInstalled := True;
    ExistingFromInno := False;
    ExistingInstallDir := ExtractFileDir(RemoveQuotes(Trim(DllPath)));
    ExistingScope := 'machine';
    Exit;
  end;

  if RegQueryStringValue(HKCU, OculaClsidKey, '', DllPath) then
  begin
    IsAlreadyInstalled := True;
    ExistingFromInno := False;
    ExistingInstallDir := ExtractFileDir(RemoveQuotes(Trim(DllPath)));
    ExistingScope := 'user';
  end;
end;

procedure InitializeWizard;
begin
  MaintenanceDone := False;
  DetectExistingInstall;

  MaintenancePage := CreateInputOptionPage(
    wpWelcome,
    'Modify, Repair, or Uninstall Ocula',
    'Ocula is already installed on this computer.',
    'Detected installation: ' + ExistingInstallDir + #13#10 + 'Select how you want to continue:',
    True,
    False
  );
  MaintenancePage.Add('Re-install / Repair Ocula (update files, re-register codecs, and refresh thumbnails)');
  MaintenancePage.Add('Uninstall Ocula (remove codecs, restore original Windows handlers, and clear thumbnail cache)');
  MaintenancePage.SelectedValueIndex := 0;

  if IsAlreadyInstalled and (ExistingInstallDir <> '') then
    WizardForm.DirEdit.Text := ExistingInstallDir;
end;

function ShouldSkipPage(PageID: Integer): Boolean;
begin
  Result := False;
  if IsAlreadyInstalled then
  begin
    if (PageID = wpWelcome) or (PageID = wpLicense) or (PageID = wpSelectDir) then
      Result := True;
  end
  else
  begin
    if PageID = MaintenancePage.ID then
      Result := True;
  end;
end;

function NextButtonClick(CurPageID: Integer): Boolean;
var
  ResultCode: Integer;
  CtlPath: String;
begin
  Result := True;
  if IsAlreadyInstalled and (CurPageID = MaintenancePage.ID) and (MaintenancePage.SelectedValueIndex = 1) then
  begin
    if MsgBox(
      'Uninstall Ocula and restore original Windows image and video settings?',
      mbConfirmation,
      MB_YESNO
    ) <> IDYES then
    begin
      Result := False;
      Exit;
    end;

    WizardForm.NextButton.Enabled := False;
    WizardForm.CancelButton.Enabled := False;
    try
      if ExistingFromInno and (ExistingUninstallExe <> '') and FileExists(ExistingUninstallExe) then
      begin
        Exec(ExistingUninstallExe, '/VERYSILENT /SUPPRESSMSGBOXES /NORESTART', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
      end
      else
      begin
        CtlPath := AddBackslash(ExistingInstallDir) + 'ocula-ctl.exe';
        if FileExists(CtlPath) then
          Exec(CtlPath, 'uninstall --scope ' + ExistingScope, '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
      end;

      SafeNotifyShellIconCache;
      MsgBox(
        'Ocula has been completely uninstalled. Original Windows handlers and thumbnail cache have been refreshed.',
        mbInformation,
        MB_OK
      );
      MaintenanceDone := True;
      WizardForm.Close;
    finally
      WizardForm.NextButton.Enabled := True;
      WizardForm.CancelButton.Enabled := True;
    end;
    Result := False;
  end;
end;

procedure CancelButtonClick(CurPageID: Integer; var Cancel, Confirm: Boolean);
begin
  if MaintenanceDone then
  begin
    Cancel := True;
    Confirm := False;
  end;
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if CurStep = ssPostInstall then
    SafeNotifyShellIconCache;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usPostUninstall then
    SafeNotifyShellIconCache;
end;
