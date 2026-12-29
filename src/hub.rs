//! Tìm mô hình trong bộ nhớ đệm Hugging Face trên máy; thiếu thì tải về, tải tiếp được khi đứt mạng.
use crate::config as C;
use anyhow::{bail, ensure, Context, Result};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::Duration;

#[derive(Deserialize)]
pub struct RemoteFile {
    pub path: String,
    pub size: u64,
    /// Rỗng nếu kho không công bố mã kiểm tra (file cấu hình nhỏ): khi đó chỉ kiểm dung lượng.
    pub sha256: String,
}

#[derive(Deserialize)]
pub struct VoiceRepo {
    repo: String,
    revision: String,
    fp32: Vec<RemoteFile>,
    int8: Vec<RemoteFile>,
    clone: Vec<RemoteFile>,
}

#[derive(Deserialize)]
pub struct CodecRepo {
    repo: String,
    revision: String,
    decode: Vec<RemoteFile>,
    encode: Vec<RemoteFile>,
}

#[derive(Deserialize)]
struct Manifest {
    voice: VoiceRepo,
    codec: CodecRepo,
}

#[derive(Clone, Copy)]
pub enum Part {
    Voice { int8: bool },
    Clone,
    CodecDecode,
    CodecEncode,
}

fn manifest() -> &'static Manifest {
    static M: OnceLock<Manifest> = OnceLock::new();
    M.get_or_init(|| serde_json::from_str(include_str!("../assets/models.json")).expect("assets/models.json hỏng"))
}

fn cache_root() -> PathBuf {
    let var = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    var("HF_HUB_CACHE").or_else(|| var("HF_HOME").map(|p| p.join("hub")))
        .unwrap_or_else(|| C::home().join(".cache").join("huggingface").join("hub"))
}

/// Trả về thư mục chứa đủ các file của phần này. `got` cộng dồn số byte đã tải.
pub fn fetch(part: Part, got: &AtomicU64) -> Result<PathBuf> {
    let m = manifest();
    let (repo, revision, files) = match part {
        Part::Voice { int8: false } => (&m.voice.repo, &m.voice.revision, &m.voice.fp32),
        Part::Voice { int8: true } => (&m.voice.repo, &m.voice.revision, &m.voice.int8),
        Part::Clone => (&m.voice.repo, &m.voice.revision, &m.voice.clone),
        Part::CodecDecode => (&m.codec.repo, &m.codec.revision, &m.codec.decode),
        Part::CodecEncode => (&m.codec.repo, &m.codec.revision, &m.codec.encode),
    };
    let folder = cache_root().join(format!("models--{}", repo.replace('/', "--")));
    let pinned = folder.join("snapshots").join(revision);
    if files.iter().all(|f| size_of(&pinned.join(&f.path)) == Some(f.size)) {
        return Ok(pinned);
    }
    // Máy đã có phiên bản khác do bản cũ tải: dùng luôn, khỏi tải lại vài trăm MB.
    if let Ok(main) = std::fs::read_to_string(folder.join("refs").join("main")) {
        let dir = folder.join("snapshots").join(main.trim());
        if dir != pinned && files.iter().all(|f| size_of(&dir.join(&f.path)).is_some_and(|s| s > 0)) {
            return Ok(dir);
        }
    }
    for f in files {
        let target = pinned.join(&f.path);
        if size_of(&target) != Some(f.size) {
            let url = format!("{}/{repo}/resolve/{revision}/{}", C::HUB_URL, f.path);
            download(&url, &target, f, got).with_context(|| format!("Chưa tải được {}", f.path))?;
        }
    }
    Ok(pinned)
}

fn size_of(path: &Path) -> Option<u64> {
    std::fs::metadata(path).ok().filter(|m| m.is_file()).map(|m| m.len())
}

fn agent() -> &'static ureq::Agent {
    use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        let limit = Some(Duration::from_secs(C::DOWNLOAD_TIMEOUT_S));
        ureq::Agent::config_builder()
            .tls_config(TlsConfig::builder().provider(TlsProvider::NativeTls).root_certs(RootCerts::PlatformVerifier).build())
            .user_agent(concat!("VieSay/", env!("CARGO_PKG_VERSION")))
            .timeout_connect(limit).timeout_recv_response(limit).timeout_recv_body(limit)
            .build().into()
    })
}

/// Tải một trang chữ ngắn, quá `max` byte thì báo lỗi.
pub fn get_text(url: &str, max: u64) -> Result<String> {
    Ok(agent().get(url).call()?.into_body().with_config().limit(max).read_to_string()?)
}

fn part_of(target: &Path) -> PathBuf {
    let mut name = target.file_name().unwrap_or_default().to_os_string();
    name.push(".part");
    target.with_file_name(name)
}

/// Số byte đã tải dở từ trước.
pub fn partial(target: &Path) -> u64 {
    size_of(&part_of(target)).unwrap_or(0)
}

pub fn matches(path: &Path, f: &RemoteFile) -> bool {
    size_of(path) == Some(f.size) && sha256(path).is_ok_and(|s| s == f.sha256)
}

pub fn download(url: &str, target: &Path, f: &RemoteFile, got: &AtomicU64) -> Result<()> {
    std::fs::create_dir_all(target.parent().context("đường dẫn lạ")?)?;
    let part = part_of(target);
    let mut failures = 0;
    while size_of(&part) != Some(f.size) {
        let before = size_of(&part).unwrap_or(0);
        if before > f.size {
            std::fs::remove_file(&part)?;
            continue;
        }
        let result = append(url, &part, before, got);
        // Hết giờ mà vẫn có thêm dữ liệu thì cứ tải tiếp; đứng yên nhiều lần mới báo lỗi.
        if size_of(&part).unwrap_or(0) > before {
            failures = 0;
            continue;
        }
        failures += 1;
        if failures >= C::DOWNLOAD_RETRIES {
            return Err(result.err().unwrap_or_else(|| anyhow::anyhow!("máy chủ không gửi dữ liệu")))
                .context("Không kết nối được máy chủ tải về, hãy kiểm tra mạng rồi thử lại");
        }
        std::thread::sleep(Duration::from_secs(1 << failures));
    }
    if !f.sha256.is_empty() && sha256(&part)? != f.sha256 {
        std::fs::remove_file(&part)?;
        bail!("Dữ liệu tải về bị sai lệch, hãy thử lại.");
    }
    std::fs::rename(&part, target)?;
    Ok(())
}

fn append(url: &str, part: &Path, from: u64, got: &AtomicU64) -> Result<()> {
    let mut req = agent().get(url);
    if from > 0 {
        req = req.header("Range", format!("bytes={from}-"));
    }
    let res = req.call()?;
    ensure!(from == 0 || res.status() == 206, "Máy chủ không cho tải tiếp");
    let mut body = res.into_body().into_reader();
    let mut file = OpenOptions::new().create(true).append(true).open(part)?;
    let mut buf = vec![0; 256 * 1024];
    loop {
        let n = body.read(&mut buf)?;
        if n == 0 {
            return Ok(());
        }
        file.write_all(&buf[..n])?;
        got.fetch_add(n as u64, Ordering::Relaxed);
    }
}

fn sha256(path: &Path) -> Result<String> {
    let (mut file, mut hash, mut buf) = (File::open(path)?, Sha256::new(), vec![0; 1 << 20]);
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            return Ok(hash.finalize().iter().map(|b| format!("{b:02x}")).collect());
        }
        hash.update(&buf[..n]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    /// Máy chủ giả: mỗi lần chỉ gửi tối đa `cut` byte rồi ngắt kết nối, có hỗ trợ tải tiếp.
    fn flaky(data: Vec<u8>, cut: usize) -> String {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/f", server.local_addr().unwrap());
        std::thread::spawn(move || {
            for mut s in server.incoming().flatten() {
                let (mut head, mut b) = (Vec::new(), [0; 1]);
                while !head.ends_with(b"\r\n\r\n") && s.read(&mut b).unwrap_or(0) == 1 {
                    head.push(b[0]);
                }
                let head = String::from_utf8_lossy(&head).to_lowercase();
                let from: usize = head.split("bytes=").nth(1).map_or(0, |r| r.split('-').next().unwrap().parse().unwrap());
                let code = if from > 0 { "206 Partial Content" } else { "200 OK" };
                let _ = write!(s, "HTTP/1.1 {code}\r\nContent-Length: {}\r\n\r\n", data.len() - from);
                let _ = s.write_all(&data[from..data.len().min(from + cut)]);
            }
        });
        url
    }

    fn file(data: &[u8], sha: Option<&str>) -> RemoteFile {
        let hash = Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect();
        RemoteFile { path: "f".into(), size: data.len() as u64, sha256: sha.map_or(hash, String::from) }
    }

    #[test]
    fn resumes_after_disconnects() {
        let data: Vec<u8> = (0..1_000_000u32).map(|i| (i * 7 % 251) as u8).collect();
        let dir = tempfile::tempdir().unwrap();
        let (target, got) = (dir.path().join("a").join("f"), AtomicU64::new(0));
        download(&flaky(data.clone(), 300_000), &target, &file(&data, None), &got).unwrap();
        assert!(std::fs::read(&target).unwrap() == data);
        assert_eq!(got.into_inner(), data.len() as u64);
        assert_eq!(std::fs::read_dir(target.parent().unwrap()).unwrap().count(), 1, "còn sót file .part");
    }

    #[test]
    fn rejects_wrong_data_and_dead_server() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("f");
        let wrong = file(b"abc", Some("00"));
        assert!(download(&flaky(b"abc".to_vec(), 9), &target, &wrong, &AtomicU64::new(0)).is_err());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
        assert!(download(&flaky(b"abc".to_vec(), 0), &target, &file(b"abc", None), &AtomicU64::new(0)).is_err());
        assert!(!target.exists());
    }

    #[test]
    #[ignore = "cần mạng"]
    fn downloads_from_hugging_face() {
        let dir = tempfile::tempdir().unwrap();
        for (repo, rev, files) in [(&manifest().voice.repo, &manifest().voice.revision, &manifest().voice.fp32),
                                   (&manifest().codec.repo, &manifest().codec.revision, &manifest().codec.decode)] {
            let small = files.iter().min_by_key(|f| f.size).unwrap();
            let url = format!("{}/{repo}/resolve/{rev}/{}", C::HUB_URL, small.path);
            download(&url, &dir.path().join(&small.path), small, &AtomicU64::new(0)).unwrap();
        }
    }
}
