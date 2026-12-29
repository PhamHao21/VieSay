//! Tìm bản mới trên GitHub Releases, tải bộ cài, đối chiếu mã SHA-256 rồi chạy.
use crate::error::{lock, user, UserError};
use crate::hub::{self, RemoteFile};
use crate::jobs::Log;
use crate::{config as C, textio};
use anyhow::{Context, Result};
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// Chạy bộ cài và chờ nó kết thúc. Cài thật thì bộ cài sẽ đóng ứng dụng này giữa chừng.
type Launcher = Box<dyn Fn(&Path) -> Result<()> + Send + Sync>;

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    size: u64,
    #[serde(default)]
    digest: Option<String>,
    browser_download_url: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Status {
    Idle,
    Checking,
    Latest,
    Available,
    Downloading,
    Installing,
}

/// Bản mới nhất tìm thấy.
#[derive(Clone)]
struct Found {
    version: String,
    /// Nội dung mọi bản mới hơn bản đang dùng, mới nhất trước.
    notes: Vec<Value>,
    /// None khi bản phát hành thiếu bộ cài hoặc thiếu mã kiểm tra: chỉ mời mở trang tải.
    file: Option<(String, u64, String)>,
}

struct State {
    status: Status,
    found: Option<Found>,
    error: String,
}

pub struct Updater {
    api: String,
    downloads: String,
    current: String,
    dir: PathBuf,
    launch: Launcher,
    log: Log,
    state: Mutex<State>,
    got: AtomicU64,
}

/// "v3.1.0", "3.1" -> [3, 1, 0]
pub fn parse_version(tag: &str) -> Option<[u64; 3]> {
    let tag = tag.trim().trim_start_matches(['v', 'V']);
    let mut out = [0; 3];
    for (i, part) in tag.split('.').enumerate() {
        *out.get_mut(i)? = part.parse().ok()?;
    }
    Some(out)
}

impl Updater {
    /// `downloads`: chỉ nhận bộ cài có địa chỉ bắt đầu bằng chuỗi này.
    pub fn new(api: &str, downloads: &str, current: &str, dir: PathBuf, launch: Launcher, log: Log) -> Self {
        let state = Mutex::new(State { status: Status::Idle, found: None, error: String::new() });
        Self { api: api.into(), downloads: downloads.into(), current: current.into(), dir, launch, log, state, got: AtomicU64::new(0) }
    }

    pub fn view(&self) -> Value {
        let s = lock(&self.state);
        let status = match s.status {
            Status::Idle => "idle",
            Status::Checking => "checking",
            Status::Latest => "latest",
            Status::Available => "available",
            Status::Downloading => "downloading",
            Status::Installing => "installing",
        };
        let size = s.found.as_ref().and_then(|f| f.file.as_ref()).map_or(0, |f| f.1);
        let progress = if size > 0 { (self.got.load(Ordering::Relaxed) as f64 / size as f64).min(1.0) } else { 0.0 };
        json!({"status": status, "error": s.error, "progress": progress, "size_mb": (size as f64 / 1e6).round(),
               "version": s.found.as_ref().map(|f| f.version.as_str()).unwrap_or_default(),
               "notes": s.found.as_ref().map(|f| f.notes.as_slice()).unwrap_or_default(),
               "direct": size > 0})
    }

    /// Xoá bộ cài còn lại của lần cập nhật trước. Đang bị khoá thì để lần mở sau.
    pub fn clean(&self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }

    /// `manual`: người dùng tự bấm. Tự kiểm tra lúc mở mà lỗi (thường do không có mạng) thì chỉ ghi nhật ký.
    pub fn check(self: &Arc<Self>, manual: bool) {
        {
            let mut s = lock(&self.state);
            if matches!(s.status, Status::Checking | Status::Downloading | Status::Installing) {
                return;
            }
            s.status = Status::Checking;
            s.error.clear();
        }
        let me = self.clone();
        std::thread::spawn(move || {
            let result = me.find();
            let mut s = lock(&me.state);
            match result {
                Ok(found) => {
                    s.status = if found.is_some() { Status::Available } else { Status::Latest };
                    s.found = found;
                }
                Err(e) => {
                    (me.log)(&format!("Chưa kiểm tra được bản mới: {e:#}"));
                    s.status = if s.found.is_some() { Status::Available } else { Status::Idle };
                    if manual {
                        s.error = "Chưa kiểm tra được bản mới. Hãy xem lại mạng rồi thử lại.".into();
                    }
                }
            }
        });
    }

    fn find(&self) -> Result<Option<Found>> {
        let current = parse_version(&self.current).context("số phiên bản lạ")?;
        let list: Vec<Release> = serde_json::from_str(&hub::get_text(&self.api, C::UPDATE_MAX_BYTES)?)?;
        let mut newer: Vec<_> = list.into_iter().filter(|r| !r.draft && !r.prerelease)
            .filter_map(|r| parse_version(&r.tag_name).filter(|v| *v > current).map(|v| (v, r))).collect();
        newer.sort_by_key(|x| std::cmp::Reverse(x.0));
        let name = |v: &[u64; 3]| v.map(|n| n.to_string()).join(".");
        let notes = newer.iter().take(C::UPDATE_NOTES_MAX).map(|(v, r)| json!({
            "version": name(v), "date": r.published_at.as_deref().and_then(|d| d.get(..10)).unwrap_or_default(),
            "text": textio::head(r.body.as_deref().unwrap_or_default(), C::UPDATE_NOTE_CHARS)})).collect();
        Ok(newer.first().map(|(v, r)| Found {
            version: name(v),
            notes,
            file: r.assets.iter().find(|a| a.name == C::UPDATE_ASSET && a.size > 0 && a.browser_download_url.starts_with(&self.downloads))
                .and_then(|a| Some((a.browser_download_url.clone(), a.size, a.digest.as_deref()?.strip_prefix("sha256:")?.to_lowercase()))),
        }))
    }

    pub fn install(self: &Arc<Self>) -> Result<()> {
        let (version, (url, size, sha256)) = {
            let mut s = lock(&self.state);
            let found = s.found.clone().filter(|_| s.status == Status::Available).ok_or_else(|| user("Chưa có bản mới để cài."))?;
            let file = found.file.ok_or_else(|| user("Bản này chưa có bộ cài tự động, hãy mở trang tải."))?;
            s.status = Status::Downloading;
            s.error.clear();
            (found.version, file)
        };
        let me = self.clone();
        std::thread::spawn(move || {
            let work = || -> Result<()> {
                let target = me.dir.join(format!("{}-{version}.exe", C::APP_NAME));
                let file = RemoteFile { path: String::new(), size, sha256 };
                me.got.store(hub::partial(&target), Ordering::Relaxed);
                // Bộ cài đã tải từ lần bấm trước vẫn phải đối chiếu lại trước khi chạy.
                if !hub::matches(&target, &file) {
                    hub::download(&url, &target, &file, &me.got)?;
                }
                me.got.store(size, Ordering::Relaxed);
                lock(&me.state).status = Status::Installing;
                (me.launch)(&target)
            };
            let result = work();
            let mut s = lock(&me.state);
            s.status = Status::Available;
            if let Err(e) = result {
                (me.log)(&format!("Chưa cập nhật được: {e:#}"));
                s.error = match e.downcast_ref::<UserError>() {
                    Some(u) => u.0.clone(),
                    None => "Chưa tải được bản mới. Hãy xem lại mạng rồi thử lại.".into(),
                };
            }
        });
        Ok(())
    }
}
