; 雷神时长助手 V4.1 — Windows 10 / 11 x64 标准安装脚本 (Inno Setup 6)
; P1 整改要点:
; 1. 优先通过当前用户命名管道 IPC (--stop-running) 优雅退出，绝不跨用户强杀同名进程
; 2. 静默卸载默认保留用户配置与历史数据库；仅显式传入 /PURGEDATA 或交互确认时彻底清理
; 3. 升级安装前自动备份旧二进制，失败或中断时自动回滚，保障升级安全
; 4. 完整支持中文路径、空格路径、普通用户权限及多用户会话隔离

#define MyAppName "雷神时长助手"
#define MyAppVersion "4.1.0"
#define MyAppPublisher "Leishen Helper Project"
#define MyAppDaemonExe "leishen-daemon.exe"
#define MyAppUiExe "leishen-ui.exe"

[Setup]
AppId={{8F4E2D19-6A3C-4B8F-9C21-7D5E4A0B9400}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppVerName={#MyAppName} V{#MyAppVersion}
AppPublisher={#MyAppPublisher}
DefaultDirName={localappdata}\Programs\LeishenHelperV4
DefaultGroupName={#MyAppName} V4.1
DisableProgramGroupPage=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
OutputDir=..\dist
OutputBaseFilename=LeishenHelper_V4.1.0_Setup_x64
SetupIconFile=..\assets\leishen_v4.ico
UninstallDisplayIcon={app}\{#MyAppUiExe}
UninstallDisplayName={#MyAppName} V{#MyAppVersion}
WizardStyle=modern
WizardImageFile=..\assets\wizard_banner.bmp
WizardSmallImageFile=..\assets\wizard_small.bmp
Compression=lzma2/ultra64
SolidCompression=yes
CloseApplications=no
RestartApplications=no
VersionInfoVersion=4.1.0.0
VersionInfoProductName={#MyAppName}
VersionInfoDescription={#MyAppName} V4.1 安装程序

[Languages]
Name: "chinesesimplified"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "创建桌面快捷方式（不修改原有雷神加速器快捷方式）"; GroupDescription: "附加选项:"
Name: "autostart"; Description: "开机自动启动后台监听（雷神未启动时不加载悬浮窗）"; GroupDescription: "附加选项:"

[Files]
Source: "..\dist\release\leishen-daemon.exe"; DestDir: "{tmp}"; DestName: "stop-helper.exe"; Flags: dontcopy
Source: "..\dist\release\leishen-daemon.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\dist\release\leishen-ui.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\assets\leishen_v4.ico"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\docs\USER_GUIDE.md"; DestDir: "{app}"; DestName: "使用说明.md"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\{#MyAppName} V4.1"; Filename: "{app}\{#MyAppDaemonExe}"; Parameters: "--show-ui"; IconFilename: "{app}\leishen_v4.ico"; Comment: "启动雷神时长助手 V4.1"
Name: "{autoprograms}\{#MyAppName} V4.1 设置中心"; Filename: "{app}\{#MyAppDaemonExe}"; Parameters: "--settings"; IconFilename: "{app}\leishen_v4.ico"
Name: "{autodesktop}\{#MyAppName} V4.1"; Filename: "{app}\{#MyAppDaemonExe}"; Parameters: "--show-ui"; IconFilename: "{app}\leishen_v4.ico"; Tasks: desktopicon; Comment: "雷神时长助手 V4.1（不修改原雷神快捷方式）"

[Registry]
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "LeishenHelperV4"; ValueData: """{app}\{#MyAppDaemonExe}"" --autostart"; Flags: uninsdeletevalue; Tasks: autostart

[Run]
Filename: "{app}\{#MyAppDaemonExe}"; Parameters: "--show-ui"; Description: "立即启动 雷神时长助手 V4.1"; Flags: nowait postinstall skipifsilent

[Code]
var
  DetectedLeishenPath: string;
  UpgradeBackupDir: string;
  InstallCommitted: Boolean;

function HasCmdSwitch(SwitchName: string): Boolean;
var
  i: Integer;
begin
  Result := False;
  for i := 1 to ParamCount do
  begin
    if CompareText(ParamStr(i), SwitchName) = 0 then
    begin
      Result := True;
      Exit;
    end;
  end;
end;

function IsValidLeishenDir(Dir: string): Boolean;
begin
  Result := (Dir <> '') and FileExists(AddBackslash(Dir) + 'leigod.exe') and
            (FileExists(AddBackslash(Dir) + 'leigod_launcher.exe') or
             FileExists(AddBackslash(Dir) + 'resources\app.asar'));
end;

function DetectLeishenDir(): string;
var
  Drives: array[0..3] of string;
  Parents: array[0..3] of string;
  Folders: array[0..2] of string;
  RegVal: string;
  i, j, k: Integer;
  Candidate: string;
begin
  Result := '';
  if RegQueryStringValue(HKCU, 'Software\LeiTimeLocal', 'ClientFolder', RegVal) then
  begin
    if IsValidLeishenDir(RegVal) then
    begin
      Result := RegVal;
      Exit;
    end;
  end;

  Drives[0] := 'C:\'; Drives[1] := 'D:\'; Drives[2] := 'E:\'; Drives[3] := 'F:\';
  Parents[0] := 'Program Files (x86)\'; Parents[1] := 'Program Files\'; Parents[2] := ''; Parents[3] := 'Games\';
  Folders[0] := 'LeiGod_Acc'; Folders[1] := 'LeiGod'; Folders[2] := '雷神加速器';

  for i := 0 to 3 do
    for j := 0 to 3 do
      for k := 0 to 2 do
      begin
        Candidate := Drives[i] + Parents[j] + Folders[k];
        if IsValidLeishenDir(Candidate) then
        begin
          Result := Candidate;
          Exit;
        end;
      end;
end;

{ Gracefully stop ONLY the current user's V4 instance via Named Pipe IPC (--stop-running). }
procedure GracefulStopViaIpc(AppDir: string);
var
  DaemonExe: string;
  ResultCode: Integer;
begin
  DaemonExe := AddBackslash(AppDir) + '{#MyAppDaemonExe}';
  if FileExists(DaemonExe) then
  begin
    Exec(DaemonExe, '--stop-running', AppDir, SW_HIDE, ewWaitUntilTerminated, ResultCode);
  end;
end;

procedure BackupForUpgradeRollback(AppDir: string);
var
  SrcDaemon, SrcUi: string;
begin
  UpgradeBackupDir := '';
  SrcDaemon := AddBackslash(AppDir) + '{#MyAppDaemonExe}';
  SrcUi := AddBackslash(AppDir) + '{#MyAppUiExe}';
  if FileExists(SrcDaemon) or FileExists(SrcUi) then
  begin
    UpgradeBackupDir := AddBackslash(AppDir) + '.upgrade_backup';
    ForceDirectories(UpgradeBackupDir);
    if FileExists(SrcDaemon) then
      CopyFile(SrcDaemon, AddBackslash(UpgradeBackupDir) + '{#MyAppDaemonExe}', False);
    if FileExists(SrcUi) then
      CopyFile(SrcUi, AddBackslash(UpgradeBackupDir) + '{#MyAppUiExe}', False);
  end;
end;

procedure RestoreUpgradeRollback(AppDir: string);
begin
  if (UpgradeBackupDir <> '') and DirExists(UpgradeBackupDir) then
  begin
    if FileExists(AddBackslash(UpgradeBackupDir) + '{#MyAppDaemonExe}') then
      CopyFile(AddBackslash(UpgradeBackupDir) + '{#MyAppDaemonExe}', AddBackslash(AppDir) + '{#MyAppDaemonExe}', False);
    if FileExists(AddBackslash(UpgradeBackupDir) + '{#MyAppUiExe}') then
      CopyFile(AddBackslash(UpgradeBackupDir) + '{#MyAppUiExe}', AddBackslash(AppDir) + '{#MyAppUiExe}', False);
    DelTree(UpgradeBackupDir, True, True, True);
  end;
end;

function InitializeSetup(): Boolean;
begin
  DetectedLeishenPath := DetectLeishenDir();
  InstallCommitted := False;
  Result := True;
end;

function HelperRunning(): Boolean;
begin
  Result := CheckForMutexes('Local\LeishenHelperV4_Daemon_Mutex') or
            CheckForMutexes('Local\LeishenHelperV4_UI_Mutex');
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  I, Code: Integer;
begin
  Result := '';
  if not HelperRunning() then Exit;
  { V4.0 ignores --stop-running. Always use the bundled V4.1 executable. }
  ExtractTemporaryFile('stop-helper.exe');
  if not Exec(ExpandConstant('{tmp}\stop-helper.exe'), '--stop-running',
      ExpandConstant('{tmp}'), SW_HIDE, ewNoWait, Code) then
  begin
    Result := '无法请求旧版助手退出。请先从托盘退出雷神时长助手，再重试。';
    Exit;
  end;
  for I := 1 to 60 do
  begin
    Sleep(100);
    if not HelperRunning() then
    begin
      Sleep(250);
      Exit;
    end;
  end;
  Result := '旧版助手仍在运行。请从托盘退出雷神时长助手后重试。无需关闭雷神加速器。';
end;

procedure CurStepChanged(CurStep: TSetupStep);
var
  AppDir: string;
begin
  AppDir := ExpandConstant('{app}');
  if CurStep = ssInstall then
  begin
    { 2. Create rollback backup before overwriting existing binaries }
    BackupForUpgradeRollback(AppDir);
  end
  else if CurStep = ssPostInstall then
  begin
    { Verify both new binaries exist cleanly before committing upgrade }
    if FileExists(AddBackslash(AppDir) + '{#MyAppDaemonExe}') and
       FileExists(AddBackslash(AppDir) + '{#MyAppUiExe}') then
    begin
      InstallCommitted := True;
      if (UpgradeBackupDir <> '') and DirExists(UpgradeBackupDir) then
        DelTree(UpgradeBackupDir, True, True, True);
    end;
  end;
end;

procedure DeinitializeSetup();
begin
  if (not InstallCommitted) and (UpgradeBackupDir <> '') then
  begin
    RestoreUpgradeRollback(ExpandConstant('{app}'));
  end;
end;

function UpdateReadyMemo(Space, NewLine, MemoUserInfoInfo, MemoDirInfo, MemoTypeInfo,
  MemoComponentsInfo, MemoGroupInfo, MemoTasksInfo: String): String;
begin
  Result := '';
  if MemoDirInfo <> '' then Result := Result + MemoDirInfo + NewLine + NewLine;
  if MemoTasksInfo <> '' then Result := Result + MemoTasksInfo + NewLine + NewLine;
  if DetectedLeishenPath <> '' then
    Result := Result + '已自动检测到雷神加速器目录:' + NewLine + Space + DetectedLeishenPath + NewLine
  else
    Result := Result + '雷神加速器检测:' + NewLine + Space + '暂未在常见路径发现，安装后可在设置中心自动检测或手动指定。' + NewLine;
  Result := Result + NewLine + '升级与数据保护说明:' + NewLine +
            Space + '• 不会自动修改您原有的雷神加速器快捷方式或官方文件。' + NewLine +
            Space + '• 升级失败时将自动回滚至升级前版本，用户配置与历史数据库全程保留。' + NewLine +
            Space + '• 卸载默认保留用户数据（静默卸载如需彻底清除请显式传入 /PURGEDATA）。';
end;

function InitializeUninstall(): Boolean;
begin
  { Gracefully close ONLY current user's running V4.1 daemon+UI via IPC }
  GracefulStopViaIpc(ExpandConstant('{app}'));
  Result := True;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  DataPath: string;
  PurgeRequested: Boolean;
begin
  if CurUninstallStep = usPostUninstall then
  begin
    RegDeleteValue(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Run', 'LeishenHelperV4');
    DataPath := ExpandConstant('{localappdata}\LeishenHelperV4');
    if DirExists(DataPath) then
    begin
      if UninstallSilent then
      begin
        { P1 requirement: Silent uninstall PRESERVES user data by default unless /PURGEDATA is explicitly passed! }
        PurgeRequested := HasCmdSwitch('/PURGEDATA');
      end
      else
      begin
        PurgeRequested := (MsgBox('是否彻底清除本地用户配置、游戏进程绑定与历史统计数据库？' + #13#10 +
          '（默认选择「否」将保留您的数据以便日后重装恢复）' + #13#10 + DataPath,
          mbConfirmation, MB_YESNO or MB_DEFBUTTON2) = IDYES);
      end;
      if PurgeRequested then
      begin
        DelTree(DataPath, True, True, True);
      end;
    end;
  end;
end;
