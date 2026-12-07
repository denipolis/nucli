#define Version GetEnv("NUCLI_VERSION")
#define Target GetEnv("NUCLI_TARGET")

[Setup]
AppId={{22C329B2-44DD-4FCD-BF7A-D98A95CB330A}
AppName=Nucli
AppVersion={#Version}
AppPublisher=Denys Polishchuk
AppPublisherURL=https://github.com/denipolis/nucli
AppSupportURL=https://github.com/denipolis/nucli/issues
AppUpdatesURL=https://github.com/denipolis/nucli/releases
DefaultDirName={autopf}\Nucli
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
ChangesEnvironment=yes
WizardStyle=modern
SetupIconFile=..\assets\icon\nucli.ico
UninstallDisplayIcon={app}\nucli.exe
UninstallDisplayName=Nucli
OutputDir=..\dist
OutputBaseFilename=Nucli-{#Target}-setup
Compression=lzma2/max
SolidCompression=yes

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[InstallDelete]
Type: filesandordirs; Name: "{app}\.nucli-update"

[Files]
Source: "..\dist\stage\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{autoprograms}\Nucli"; Filename: "{app}\nucli.exe"
Name: "{autodesktop}\Nucli"; Filename: "{app}\nucli.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\nucli.exe"; Description: "{cm:LaunchProgram,Nucli}"; Flags: nowait postinstall skipifsilent

[UninstallDelete]
Type: filesandordirs; Name: "{app}\.nucli-update"
Type: filesandordirs; Name: "{app}\grammars"

[Code]
function UserPath(var Path: String): Boolean;
begin
  Result := RegQueryStringValue(HKCU, 'Environment', 'Path', Path);
end;

procedure CurStepChanged(CurStep: TSetupStep);
var
  Path, Dir: String;
begin
  if CurStep <> ssPostInstall then
    Exit;
  Dir := ExpandConstant('{app}');
  if not UserPath(Path) then
    Path := '';
  if Pos(';' + Uppercase(Dir) + ';', ';' + Uppercase(Path) + ';') > 0 then
    Exit;
  if (Path <> '') and (Copy(Path, Length(Path), 1) <> ';') then
    Path := Path + ';';
  RegWriteExpandStringValue(HKCU, 'Environment', 'Path', Path + Dir);
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Path, Dir: String;
  Index: Integer;
begin
  if (CurUninstallStep <> usPostUninstall) or not UserPath(Path) then
    Exit;
  Dir := ExpandConstant('{app}');
  Path := ';' + Path + ';';
  Index := Pos(';' + Uppercase(Dir) + ';', Uppercase(Path));
  if Index = 0 then
    Exit;
  Delete(Path, Index, Length(Dir) + 1);
  Path := Copy(Path, 2, Length(Path) - 2);
  if Path = '' then
    RegDeleteValue(HKCU, 'Environment', 'Path')
  else
    RegWriteExpandStringValue(HKCU, 'Environment', 'Path', Path);
end;
