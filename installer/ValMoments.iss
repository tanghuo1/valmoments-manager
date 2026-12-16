; 无畏契约精彩瞬间管理器 安装程序（Inno Setup 6）
; AppId 固定不变：新版本安装包会直接覆盖升级旧版本。
; 用户数据（收藏、设置、封面缓存）在 %APPDATA%\ValMomentsManager 和 %LOCALAPPDATA%\ValMomentsManager，不在安装目录，覆盖安装和卸载都不会删除。

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif

[Setup]
AppId={{F930C2F7-B878-41C3-915A-44DE2275324E}
AppName=无畏契约精彩瞬间管理器
AppVersion={#AppVersion}
AppVerName=无畏契约精彩瞬间管理器 {#AppVersion}
AppPublisher=ValMoments
DefaultDirName={localappdata}\Programs\ValMoments
DefaultGroupName=无畏契约精彩瞬间管理器
DisableProgramGroupPage=yes
DisableDirPage=auto
PrivilegesRequired=lowest
OutputDir=..\Output
OutputBaseFilename=ValMoments_Setup_{#AppVersion}
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
CloseApplications=force
RestartApplications=no
UninstallDisplayIcon={app}\ValMoments.exe
UninstallDisplayName=无畏契约精彩瞬间管理器

[Languages]
Name: "chs"; MessagesFile: "ChineseSimplified.isl"

[Tasks]
Name: "desktopicon"; Description: "创建桌面快捷方式"; GroupDescription: "附加选项:"

[InstallDelete]
; 覆盖安装前清掉旧程序文件，避免旧版本残留的库和新版本冲突（不影响用户数据）
Type: filesandordirs; Name: "{app}\_internal"
Type: filesandordirs; Name: "{app}\ffmpeg"

[Files]
Source: "..\dist\ValMoments\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs
Source: "..\LICENSE-lucide.txt"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\无畏契约精彩瞬间管理器"; Filename: "{app}\ValMoments.exe"
Name: "{group}\卸载"; Filename: "{uninstallexe}"
Name: "{userdesktop}\无畏契约精彩瞬间管理器"; Filename: "{app}\ValMoments.exe"; Tasks: desktopicon

[UninstallDelete]
Type: filesandordirs; Name: "{app}\logs"

[Run]
Filename: "{app}\ValMoments.exe"; Description: "立即运行"; Flags: nowait postinstall skipifsilent
