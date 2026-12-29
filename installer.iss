; Bộ cài Windows cho VieSay, biên dịch bằng Inno Setup 6 (build.ps1 tự gọi và truyền AppVersion)
#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif
#define AppName "VieSay"
#define AppExe "VieSay.exe"

[Setup]
; Giữ nguyên mã này để bản mới cài đè được lên bản cũ (trước khi đổi tên)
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
OutputBaseFilename=VieSay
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

[Languages]
Name: "en"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "Tạo biểu tượng ngoài màn hình Desktop"; GroupDescription: "Biểu tượng:"

; Nâng cấp từ bản cũ, khi ứng dụng còn mang tên khác: dọn chương trình và lối tắt cũ.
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
; Cập nhật từ trong ứng dụng: cài xong thì mở lại
Filename: "{app}\{#AppExe}"; Flags: nowait runasoriginaluser; Check: Relaunch

[Code]
function Relaunch: Boolean;
begin
  Result := ExpandConstant('{param:RELAUNCH|0}') = '1';
end;

{ Đóng ứng dụng đang mở rồi chờ nó thoát hẳn. Tên lớp cửa sổ và mutex trùng với src/config.rs. }
function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Window: HWND;
  Waited: Integer;
begin
  Result := '';
  Window := FindWindowByClassName('VieSayMainWindow');
  if Window = 0 then Exit;
  PostMessage(Window, 16, 0, 0);  { WM_CLOSE }
  Waited := 0;
  while CheckForMutexes('VieSay_running') and (Waited < 30000) do
  begin
    Sleep(200);
    Waited := Waited + 200;
  end;
  if CheckForMutexes('VieSay_running') then
    Result := 'VieSay đang mở. Hãy đóng ứng dụng rồi chạy lại bộ cài.';
end;
