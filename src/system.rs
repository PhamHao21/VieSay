//! Việc cần tới Windows: mở thư mục, Thùng rác, hộp thoại, chỉ chạy một bản.
use crate::config as C;
use crate::error::user;
use anyhow::{bail, Context, Result};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS, HWND};
use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::Shell::{
    SHFileOperationW, ShellExecuteW, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FO_DELETE, SHFILEOPSTRUCTW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    FindWindowW, MessageBoxW, SetForegroundWindow, ShowWindow, IDYES, MB_ICONINFORMATION, MB_ICONWARNING, MB_YESNO, SW_RESTORE,
    SW_SHOWNORMAL,
};

fn wide(s: impl AsRef<std::ffi::OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain([0]).collect()
}

/// Mở bằng chương trình mặc định: thư mục, địa chỉ web, trang Cài đặt.
pub fn open(target: impl AsRef<std::ffi::OsStr>) -> Result<()> {
    let (verb, file) = (wide("open"), wide(&target));
    // SAFETY: các chuỗi đều kết thúc bằng 0 và còn sống tới hết lời gọi.
    let r = unsafe { ShellExecuteW(null_mut(), verb.as_ptr(), file.as_ptr(), null(), null(), SW_SHOWNORMAL) };
    if r as isize <= 32 {
        bail!("Windows không mở được {}", target.as_ref().to_string_lossy());
    }
    Ok(())
}

pub fn open_folder(path: &Path) -> Result<()> {
    std::fs::create_dir_all(path).with_context(|| format!("Không tạo được thư mục {}", path.display()))?;
    open(path)
}

/// Mở thư mục và chọn sẵn file.
pub fn reveal(path: &Path) -> Result<()> {
    if !path.exists() {
        return open_folder(path.parent().context("đường dẫn lạ")?);
    }
    let arg = format!("/select,\"{}\"", path.display());        // explorer cần đúng dạng chuỗi này
    std::process::Command::new("explorer").raw_arg(arg).spawn().context("Không mở được File Explorer")?;
    Ok(())
}

/// Đưa vào Thùng rác để còn lấy lại được.
pub fn recycle(path: &Path) -> Result<()> {
    if !path.exists() {
        return Ok(());
    }
    let mut names = wide(path);
    names.push(0);                              // danh sách tên kết thúc bằng hai số 0
    let mut op = SHFILEOPSTRUCTW {
        wFunc: FO_DELETE,
        pFrom: names.as_ptr(),
        fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI) as u16,
        ..Default::default()
    };
    // SAFETY: `op` và `names` còn sống tới hết lời gọi.
    if unsafe { SHFileOperationW(&mut op) } != 0 || path.exists() {
        return Err(user("Không xoá được file, có thể file đang mở ở chương trình khác."));
    }
    Ok(())
}

/// Đã có cửa sổ đang mở thì đưa nó lên trước: hai bản chạy cùng lúc sẽ tốn gấp đôi RAM.
pub fn is_first_instance(app_id: &str, class: &str) -> bool {
    let (name, class) = (wide(format!("{app_id}_running")), wide(class));
    // SAFETY: chuỗi kết thúc bằng 0. Mutex cố ý không đóng, giữ tới khi tiến trình thoát.
    unsafe {
        CreateMutexW(null(), 0, name.as_ptr());
        if GetLastError() != ERROR_ALREADY_EXISTS {
            return true;
        }
        let hwnd = FindWindowW(class.as_ptr(), null());
        if !hwnd.is_null() {
            ShowWindow(hwnd, SW_RESTORE);
            SetForegroundWindow(hwnd);
        }
    }
    false
}

/// Thư mục đã cài, theo khoá gỡ cài đặt trong registry.
fn installed_dir(hive: HKEY) -> Option<String> {
    let (key, name) = (wide(C::UNINSTALL_KEY), wide("InstallLocation"));
    let mut buf = [0u16; 1024];
    let mut bytes = std::mem::size_of_val(&buf) as u32;
    // SAFETY: chuỗi kết thúc bằng 0; `bytes` đúng bằng dung lượng của `buf`.
    let r = unsafe { RegGetValueW(hive, key.as_ptr(), name.as_ptr(), RRF_RT_REG_SZ, null_mut(), buf.as_mut_ptr().cast(), &mut bytes) };
    (r == 0).then(|| String::from_utf16_lossy(&buf[..(bytes as usize / 2).saturating_sub(1)]))
}

/// Chạy bộ cài bản mới và chờ. Bộ cài tự xin quyền, đóng ứng dụng này, cài rồi mở lại;
/// hàm chỉ trở về khi việc cài không diễn ra, ví dụ người dùng từ chối cấp quyền.
pub fn run_installer(setup: &Path) -> Result<()> {
    let here = C::app_dir().to_string_lossy().to_lowercase();
    let same = |hive| installed_dir(hive).is_some_and(|d| d.trim_end_matches('\\').to_lowercase() == here.trim_end_matches('\\'));
    // Cài đúng kiểu cũ (cho mọi người dùng hay chỉ mình tôi), tránh thành hai bản song song.
    let mode = if same(HKEY_LOCAL_MACHINE) { Some("/ALLUSERS") } else if same(HKEY_CURRENT_USER) { Some("/CURRENTUSER") } else { None };
    let mut cmd = std::process::Command::new(setup);
    if let Some(mode) = mode {
        cmd.args(["/SILENT", "/SP-", "/NORESTART", "/RELAUNCH=1", mode]);
    }
    let status = cmd.status().context("Không mở được bộ cài")?;
    if !status.success() {
        return Err(user("Việc cài chưa hoàn tất, bản đang dùng vẫn được giữ nguyên."));
    }
    Ok(())
}

pub fn message(text: &str, title: &str) {
    // SAFETY: chuỗi kết thúc bằng 0 và còn sống tới hết lời gọi.
    unsafe { MessageBoxW(null_mut(), wide(text).as_ptr(), wide(title).as_ptr(), MB_ICONINFORMATION) };
}

pub fn confirm(parent: isize, text: &str, title: &str) -> bool {
    // SAFETY: như trên; `parent` là cửa sổ của chính ứng dụng, đang mở.
    unsafe { MessageBoxW(parent as HWND, wide(text).as_ptr(), wide(title).as_ptr(), MB_YESNO | MB_ICONWARNING) == IDYES }
}
