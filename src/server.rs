//! Máy chủ nội bộ (chỉ 127.0.0.1, có mã riêng mỗi lần mở) nối giao diện với phần xử lý.
use crate::config as C;
use crate::error::UserError;
use crate::store::random_hex;
use crate::studio::{route, Body, Kind, Query, Studio};
use anyhow::Result;
use serde_json::{json, Value};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Component, Path};
use std::sync::Arc;
use tiny_http::{Header, Method, Request, Response, Server, StatusCode};

const CSP: &str = "default-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; \
                   media-src 'self' blob:; frame-ancestors 'none'";

fn mime(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()).unwrap_or_default().to_lowercase().as_str() {
        "html" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" => "text/javascript; charset=utf-8",
        "txt" => "text/plain; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "ico" => "image/x-icon",
        "woff2" => "font/woff2",
        "mp3" => "audio/mpeg",
        "m4a" => "audio/mp4",
        "wav" => "audio/wav",
        _ => "application/octet-stream",
    }
}

/// Giải mã %XX; dấu + chỉ là khoảng trắng trong phần sau dấu hỏi.
fn unquote(s: &str, plus: bool) -> String {
    let (b, mut out, mut i) = (s.as_bytes(), Vec::with_capacity(s.len()), 0);
    while i < b.len() {
        let hex = |c: u8| (c as char).to_digit(16);
        match (b[i], b.get(i + 1).copied().and_then(hex), b.get(i + 2).copied().and_then(hex)) {
            (b'%', Some(x), Some(y)) => {
                out.push((x * 16 + y) as u8);
                i += 2;
            }
            (b'+', ..) if plus => out.push(b' '),
            (c, ..) => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0, |d, (x, y)| d | (x ^ y)) == 0
}

struct Reply {
    code: u16,
    headers: Vec<(&'static str, String)>,
    body: Box<dyn Read + Send>,
    len: usize,
}

impl Reply {
    fn bytes(code: u16, mime: &str, body: Vec<u8>) -> Self {
        let headers = vec![("Content-Type", mime.to_string()), ("Cache-Control", "no-store".into()),
                           ("X-Content-Type-Options", "nosniff".into())];
        Self { code, headers, len: body.len(), body: Box::new(std::io::Cursor::new(body)) }
    }
    fn json(code: u16, v: &Value) -> Self {
        Self::bytes(code, "application/json; charset=utf-8", v.to_string().into_bytes())
    }
    fn fail(code: u16, msg: &str) -> Self {
        Self::json(code, &json!({"error": msg}))
    }
    fn send(self, req: Request) {
        let headers = self.headers.iter().filter_map(|(k, v)| Header::from_bytes(k.as_bytes(), v.as_bytes()).ok()).collect();
        let res = Response::new(StatusCode(self.code), headers, self.body, Some(self.len), None);
        // Luôn gửi kèm độ dài để trình phát tua được. Lỗi ở đây là do giao diện đổi bài giữa chừng: bỏ qua.
        let _ = req.respond(res.with_chunked_threshold(usize::MAX));
    }
}

fn header(req: &Request, name: &str) -> String {
    req.headers().iter().find(|h| h.field.as_str().as_str().eq_ignore_ascii_case(name))
        .map(|h| h.value.as_str().to_string()).unwrap_or_default()
}

struct Site {
    studio: Arc<Studio>,
    token: String,
    port: u16,
}

impl Site {
    fn handle(&self, req: &mut Request) -> Reply {
        let host = header(req, "Host");
        if host != format!("127.0.0.1:{}", self.port) && host != format!("localhost:{}", self.port) {
            return Reply::fail(403, "Sai địa chỉ.");
        }
        let url = req.url().to_string();
        let (path, query) = url.split_once('?').unwrap_or((&url, ""));
        let q: Query = query.split('&').filter(|p| !p.is_empty()).map(|p| {
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            (unquote(k, true), unquote(v, true))
        }).collect();
        let path = unquote(path, false);
        let (api, media) = (path.strip_prefix("/api/"), path.strip_prefix("/media/"));
        if api.is_none() && media.is_none() {
            return page(&path);
        }
        let mut token = header(req, "X-Token");
        if token.is_empty() {
            token = q.get("t").cloned().unwrap_or_default();
        }
        if !same(&token, &self.token) {
            return Reply::fail(403, "Phiên làm việc không hợp lệ, hãy mở lại ứng dụng.");
        }
        if let Some(rest) = media {
            let (kind, key) = rest.split_once('/').unwrap_or((rest, ""));
            let found = self.studio.media(kind, key).filter(|p| p.is_file());
            return found.and_then(|p| play(&p, &header(req, "Range")).ok())
                .unwrap_or_else(|| Reply::fail(404, "Không tìm thấy file âm thanh."));
        }
        self.command(req, api.unwrap_or_default(), &q)
    }

    fn command(&self, req: &mut Request, name: &str, q: &Query) -> Reply {
        let (limit, file) = match (route(name), req.method()) {
            (Some(Kind::Get), Method::Get) => return self.run(name, q, Body::None),
            (Some(Kind::Json), Method::Post) => (C::JSON_MAX_BYTES, false),
            (Some(Kind::File(max)), Method::Post) => (max, true),
            _ => return Reply::fail(404, "Không có lệnh này."),
        };
        let Ok(size) = header(req, "Content-Length").parse::<usize>() else {
            return Reply::fail(411, "Thiếu độ dài dữ liệu.");
        };
        if size > limit {
            return Reply::fail(413, &format!("File quá lớn (tối đa {} MB).", limit / 1_048_576));
        }
        let mut raw = Vec::with_capacity(size);
        match req.as_reader().take(size as u64).read_to_end(&mut raw) {
            Ok(n) if n == size => {}
            _ => return Reply::fail(400, "Dữ liệu gửi lên bị ngắt giữa chừng."),
        }
        let body = if file {
            Body::File(raw)
        } else if raw.is_empty() {
            Body::Json(Default::default())
        } else {
            match serde_json::from_slice(&raw) {
                Ok(Value::Object(o)) => Body::Json(o),
                _ => return Reply::fail(400, "Dữ liệu gửi lên không hợp lệ."),
            }
        };
        self.run(name, q, body)
    }

    fn run(&self, name: &str, q: &Query, body: Body) -> Reply {
        match self.studio.call(name, q, body) {
            Ok(v) => Reply::json(200, &v),
            Err(e) => {
                if !e.is::<UserError>() {
                    self.studio.log(&format!("Lỗi {name}: {e:#}"));
                }
                Reply::fail(400, &format!("{e:#}"))
            }
        }
    }
}

fn page(path: &str) -> Reply {
    let rel = path.trim_start_matches('/');
    let rel = Path::new(if rel.is_empty() { "index.html" } else { rel });
    let inside = rel.components().all(|c| matches!(c, Component::Normal(n) if !n.to_string_lossy().contains(':')));
    let target = C::ui_dir().join(rel);
    match std::fs::read(&target) {
        Ok(data) if inside => {
            let mut r = Reply::bytes(200, mime(&target), data);
            r.headers.push(("Content-Security-Policy", CSP.into()));
            r
        }
        _ => Reply::fail(404, "Không có trang này."),
    }
}

/// "bytes=10-19", "bytes=10-", "bytes=-5" -> (đầu, cuối). None nếu ngoài phạm vi.
fn range(text: &str, size: u64) -> Option<(u64, u64)> {
    let last = size.checked_sub(1)?;
    let (a, b) = text.split_once('-')?;
    let (start, end) = match (a, b) {
        ("", b) => (size.saturating_sub(b.parse().ok()?), last),
        (a, "") => (a.parse().ok()?, last),
        (a, b) => (a.parse().ok()?, b.parse::<u64>().ok()?.min(last)),
    };
    (start <= end).then_some((start, end))
}

/// Gửi file âm thanh, có hỗ trợ tua (Range).
fn play(path: &Path, ask: &str) -> Result<Reply> {
    let mut file = File::open(path)?;
    let size = file.metadata()?.len();
    let mut headers = vec![("Content-Type", mime(path).to_string()), ("Accept-Ranges", "bytes".into())];
    let (mut code, mut start, mut len) = (200, 0, size);
    if let Some(r) = ask.strip_prefix("bytes=").filter(|r| !r.contains(',')) {
        let Some((a, b)) = range(r, size) else {
            let mut r = Reply::bytes(416, "text/plain", vec![]);
            r.headers.push(("Content-Range", format!("bytes */{size}")));
            return Ok(r);
        };
        (code, start, len) = (206, a, b - a + 1);
        headers.push(("Content-Range", format!("bytes {a}-{b}/{size}")));
    }
    file.seek(SeekFrom::Start(start))?;
    Ok(Reply { code, headers, body: Box::new(file.take(len)), len: len as usize })
}

/// Mở máy chủ, trả về địa chỉ kèm mã. Máy chủ chạy tới khi ứng dụng thoát.
pub fn start(studio: Arc<Studio>, port: u16) -> Result<String> {
    let server = Server::http(("127.0.0.1", port)).map_err(|e| anyhow::anyhow!("Không mở được máy chủ nội bộ: {e}"))?;
    let port = server.server_addr().to_ip().map_or(port, |a| a.port());
    let site = Arc::new(Site { studio, token: random_hex(24), port });
    let url = format!("http://127.0.0.1:{port}/?t={}", site.token);
    std::thread::spawn(move || {
        for mut req in server.incoming_requests() {
            let site = site.clone();
            std::thread::spawn(move || {
                let reply = catch_unwind(AssertUnwindSafe(|| site.handle(&mut req))).unwrap_or_else(|_| {
                    Reply::fail(500, "Có lỗi ngoài dự kiến. Xem nhật ký trong Cài đặt.")
                });
                reply.send(req);
            });
        }
    });
    Ok(url)
}
