use std::fmt;

/// Lỗi do người dùng sửa được: hiện nguyên văn trên giao diện, không cần ghi nhật ký.
#[derive(Debug)]
pub struct UserError(pub String);

impl fmt::Display for UserError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for UserError {}

/// Người dùng bấm Dừng.
#[derive(Debug)]
pub struct Cancelled;

impl fmt::Display for Cancelled {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("Đã dừng")
    }
}
impl std::error::Error for Cancelled {}

pub fn user(msg: impl Into<String>) -> anyhow::Error {
    anyhow::Error::new(UserError(msg.into()))
}

/// Khoá mutex; luồng khác từng gặp sự cố khi giữ khoá thì vẫn dùng tiếp được dữ liệu.
pub fn lock<T: ?Sized>(m: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}
