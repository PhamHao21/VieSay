; Bộ cài Windows cho VieSay, biên dịch bằng Inno Setup 6 (build.ps1 tự gọi và truyền AppVersion)
#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif
#define AppName "VieSay"
#define AppExe "VieSay.exe"

[Setup]
; Giữ nguyên mã này để bản mới cài đè được lên VieNeu Studio
AppId={{8C2E7F0A-3B1D-4C55-9A61-6E2B0D4F7A13}
AppName={#AppName}
AppVersion={#AppVersion}
AppPublisher=VDCD Cần Thơ
AppPublisherURL=https://github.com/PhamHao21/VieSay
DefaultDirName={autopf}\VieSay
DefaultGroupName={#AppName}
DisableProgramGroupPage=yes
UsePreviousGroup=no
OutputDir=Output
OutputBaseFilename=VieSay_Setup
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
SetupIconFile=assets\icon.ico
CloseApplications=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
PrivilegesRequiredOverridesAllowed=dialog
UninstallDisplayIcon={app}\{#AppExe}
UninstallDisplayName={#AppName}
LicenseFile=LICENSE_VieNeu.txt

[Languages]
Name: "en"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "Tạo biểu tượng ngoài màn hình Desktop"; GroupDescription: "Biểu tượng:"

; Nâng cấp từ VieNeu Studio và VieNeu Đọc Văn Bản: dọn chương trình và lối tắt cũ.
; Dữ liệu người dùng nằm ở %LOCALAPPDATA% nên không bị đụng tới.
[InstallDelete]
Type: filesandordirs; Name: "{app}\_internal"
Type: filesandordirs; Name: "{app}\ui"
Type: files; Name: "{app}\VieNeuStudio.exe"
Type: files; Name: "{app}\VieNeuDocVanBan.exe"
Type: filesandordirs; Name: "{autoprograms}\VieNeu Studio"
Type: filesandordirs; Name: "{autoprograms}\VieNeu Đọc Văn Bản"
Type: files; Name: "{autodesktop}\VieNeu Studio.lnk"
Type: files; Name: "{autodesktop}\VieNeu Đọc Văn Bản.lnk"

[Files]
Source: "dist\VieSay\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{group}\{#AppName}"; Filename: "{app}\{#AppExe}"
Name: "{group}\Gỡ cài đặt {#AppName}"; Filename: "{uninstallexe}"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#AppExe}"; Tasks: desktopicon

[Run]
Filename: "{app}\{#AppExe}"; Description: "Mở {#AppName} ngay"; Flags: nowait postinstall skipifsilent
