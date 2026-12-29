//! Không cần mô hình, cần ffmpeg. Chạy: cargo test --release
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};
use viesay::audio::{self, WavWriter};
use viesay::config as C;
use viesay::engine::{builtin_voices, Request, Speech, State, Status};
use viesay::error::{lock, Cancelled};
use viesay::store::{migrate, Object, Store};
use viesay::studio::Studio;
use viesay::update::{parse_version, Updater};
use viesay::{server, textio};

const SR: usize = C::SAMPLE_RATE;

fn tone(seconds: f64) -> Vec<f32> {
    (0..(seconds * SR as f64) as usize).map(|i| 0.3 * (std::f32::consts::TAU * 220.0 * i as f32 / SR as f32).sin()).collect()
}
fn near(a: f64, b: f64, delta: f64) {
    assert!((a - b).abs() <= delta, "{a} khác {b} quá {delta}");
}
fn wav_file(path: &Path, audio: &[f32]) -> Vec<u8> {
    let mut w = WavWriter::create(path, SR).unwrap();
    w.write(audio).unwrap();
    w.finish().unwrap();
    std::fs::read(path).unwrap()
}

// ---------- văn bản ----------
#[test]
fn paragraphs_skip_symbols() {
    assert_eq!(textio::split_paragraphs("Một\r\n---\n\n  Hai  \n…"), ["Một", "Hai"]);
}

#[test]
fn dialogue() {
    let got = textio::parse_dialogue("Trời tối.\nLan: Chào anh.\nLâu quá không gặp.\nAnh Ba: Hẹn 10:30 nhé.\nXem http://a.vn");
    let want = [("", "Trời tối."), ("Lan", "Chào anh."), ("Lan", "Lâu quá không gặp."), ("Anh Ba", "Hẹn 10:30 nhé."), ("Anh Ba", "Xem http://a.vn")];
    assert_eq!(got, want.map(|(a, b)| (a.to_string(), b.to_string())));
}

#[test]
fn srt_and_vtt() {
    let srt = "\u{feff}2\r\n00:00:05,500 --> 00:00:07,000\r\n<i>Hai</i>\r\ndòng\r\n\r\n1\r\n00:00:01,000 --> 00:00:02,000\r\nMột\r\n";
    assert_eq!(textio::parse_srt(srt).unwrap(), [(1.0, 2.0, "Một".into()), (5.5, 7.0, "Hai dòng".into())]);
    assert_eq!(textio::parse_srt("WEBVTT\n\n00:01.200 --> 00:02.000 align:start\nChào").unwrap(), [(1.2, 2.0, "Chào".into())]);
    assert!(textio::parse_srt("1\n00:99:00,000 --> 00:99:02,000\nSai").is_err());
}

#[test]
fn srt_round_trip() {
    let cues = vec![(0.0, 1.25, "Một".to_string()), (3661.5, 3662.0, "Hai".to_string())];
    assert_eq!(textio::parse_srt(&textio::to_srt(&cues)).unwrap(), cues);
    assert_eq!(textio::srt_time(3661.5), "01:01:01,500");
}

#[test]
fn captions() {
    let text = format!("Câu đầu tiên. {}", "một vế khá dài có nhiều chữ, ".repeat(8));
    let lines = textio::split_captions(&text);
    assert!(lines.iter().all(|x| x.chars().count() <= C::CAPTION_MAX_CHARS));
    assert_eq!(lines.concat().replace(' ', ""), text.replace(' ', ""));
}

#[test]
fn documents() {
    let docx = |body: &str| {
        let mut z = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        z.start_file("word/document.xml", zip::write::SimpleFileOptions::default()).unwrap();
        z.write_all(body.as_bytes()).unwrap();
        z.finish().unwrap().into_inner()
    };
    let w = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
    let good = docx(&format!("<w:document xmlns:w=\"{w}\"><w:body><w:p><w:r><w:t>Chào</w:t></w:r><w:r><w:t xml:space=\"preserve\"> bạn &amp; tôi</w:t></w:r>\
        </w:p><w:p><w:r><w:t>Đoạn</w:t><w:br/><w:t>hai</w:t></w:r></w:p></w:body></w:document>"));
    assert_eq!(textio::read_document("a.docx", &good).unwrap(), ("text", "Chào bạn & tôi\nĐoạn hai".to_string()));
    let md = "# Tiêu đề\n**Đậm** [liên kết](http://x)";
    assert_eq!(textio::read_document("a.md", md.as_bytes()).unwrap().1, "Tiêu đề\nĐậm liên kết");
    let utf16: Vec<u8> = [0xFEFFu16].into_iter().chain("Tiếng Việt".encode_utf16()).flat_map(u16::to_le_bytes).collect();
    assert_eq!(textio::read_document("a.txt", &utf16).unwrap().1, "Tiếng Việt");
    let bomb = docx("<!DOCTYPE x [<!ENTITY a \"aaaa\">]><x>&a;</x>");
    for (name, raw) in [("a.docx", &b"hong"[..]), ("a.docx", &bomb), ("a.pdf", b"hong"), ("a.pdf", b"%PDF-1.4 hong"), ("a.exe", b"MZ"), ("a.txt", b"--- !!!")] {
        assert!(textio::read_document(name, raw).is_err(), "{name}");
    }
}

#[test]
fn filename() {
    assert_eq!(textio::safe_filename("Đường về quê: phần 1/2"), "duong-ve-que-phan-1-2");
    assert_eq!(textio::safe_filename("***"), "giong-noi");
}

// ---------- âm thanh ----------
#[test]
fn silence_is_shortened() {
    let clip = [tone(1.0), vec![0.0; 4 * SR], tone(1.0)].concat();
    let (out, n) = audio::compress_silence(clip, SR);
    assert_eq!(n, 1);
    near(out.len() as f64 / SR as f64, 2.0 + C::MAX_SILENCE_S, 0.05);
}

#[test]
fn tempo() {
    near(audio::change_tempo(tone(2.0), SR, 1.25).unwrap().len() as f64 / SR as f64, 1.6, 0.06);
}

#[test]
fn quiet_point() {
    let clip = [tone(1.0), vec![0.0; SR / 5], tone(1.0)].concat();
    near(audio::quiet_point(&clip, SR, 0.95), 1.1, 0.12);
}

// ---------- lưu trữ ----------
#[test]
fn bad_values_are_ignored_and_broken_file_is_kept() {
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join("history.json"), "{hong").unwrap();
    std::fs::write(d.path().join("settings.json"), r#"{"speed": 99, "format": "exe", "la": 1, "gap": 1.5, "captions": true}"#).unwrap();
    let s = Store::open(d.path().into()).unwrap();
    assert_eq!((s.setting("speed"), s.setting("format"), s.setting("gap"), s.setting("captions")), (json!(1.0), json!("mp3"), json!(1.5), json!(true)));
    assert_eq!(s.setting("la"), Value::Null);
    assert!(s.history_view().is_empty() && d.path().join("history.hong.json").exists());
}

#[test]
fn old_data_is_copied_once_and_left_alone() {
    let d = tempfile::tempdir().unwrap();
    let (old, new) = (d.path().join("cu"), d.path().join("moi"));
    std::fs::create_dir_all(old.join("music")).unwrap();
    std::fs::create_dir_all(old.join("webview")).unwrap();
    std::fs::write(old.join("voices.json"), r#"{"Giọng tôi": {"speaker_emb": [0.5], "codes": null, "gender": "Nam"}}"#).unwrap();
    std::fs::write(old.join("settings.json"), r#"{"gap": 1.5}"#).unwrap();
    std::fs::write(old.join("music").join("nền.m4a"), "x").unwrap();
    assert!(migrate(&old, &new).unwrap());
    let s = Store::open(new.clone()).unwrap();
    assert!(s.has_voice("Giọng tôi") && s.setting("gap") == 1.5 && s.music_files() == ["nền.m4a"]);
    assert!(!new.join("webview").exists() && old.join("voices.json").exists());
    s.remove_voice("Giọng tôi").unwrap();
    assert!(!migrate(&old, &new).unwrap(), "chỉ chép lần đầu");
    assert!(!Store::open(new).unwrap().has_voice("Giọng tôi"));
}

// ---------- máy chủ với bộ đọc giả ----------
type Said = (String, String, Vec<(String, String)>);

/// Thay mô hình: mỗi ký tự thành 0,05 giây tiếng "bíp".
#[derive(Default)]
struct FakeEngine {
    delay_ms: AtomicU64,
    said: Mutex<Vec<Said>>,
    own: Mutex<Vec<String>>,
}

impl Speech for FakeEngine {
    fn state(&self) -> State {
        State { status: Status::Ready, error: String::new(), precision: "fp32".into(), downloaded_mb: 0 }
    }
    fn load(&self, _: &str, _: &Object) -> anyhow::Result<()> { Ok(()) }
    fn mark_loading(&self) {}
    fn has_voice(&self, name: &str) -> bool {
        builtin_voices().iter().any(|v| v["id"] == name) || lock(&self.own).iter().any(|v| v == name)
    }
    fn forget(&self, name: &str) { lock(&self.own).retain(|v| v != name); }
    fn clone_voice(&self, name: &str, _: &[f32], _: usize, _: bool) -> anyhow::Result<Value> {
        lock(&self.own).push(name.into());
        Ok(json!({"speaker_emb": [0.0, 0.0], "codes": null}))
    }
    fn speak(&self, r: &Request, progress: &mut dyn FnMut(f64), cancelled: &dyn Fn() -> bool) -> anyhow::Result<Vec<f32>> {
        for i in 0..10 {
            if cancelled() {
                return Err(Cancelled.into());
            }
            progress(i as f64 / 10.0);
            std::thread::sleep(Duration::from_millis(self.delay_ms.load(Ordering::Relaxed) / 10));
        }
        assert!(!r.text.contains("SẬP"), "sự cố giả");
        lock(&self.said).push((r.voice.into(), r.text.into(), r.overrides.to_vec()));
        Ok(tone(r.text.chars().count() as f64 * 0.05))
    }
}

struct App {
    dir: tempfile::TempDir,
    engine: Arc<FakeEngine>,
    studio: Arc<Studio>,
    base: String,
    token: String,
}

/// Các bài test dùng chung một máy chủ, mỗi lúc một bài.
fn app() -> MutexGuard<'static, App> {
    static APP: OnceLock<Mutex<App>> = OnceLock::new();
    let guard = lock(APP.get_or_init(|| {
        let dir = tempfile::tempdir().unwrap();
        let engine = Arc::new(FakeEngine::default());
        let studio = Arc::new(Studio::new(Store::open(dir.path().join("data")).unwrap(), engine.clone()));
        let url = server::start(studio.clone(), 0).unwrap();
        let (base, token) = url.split_once("/?t=").unwrap();
        Mutex::new(App { engine, studio, base: base.into(), token: token.into(), dir })
    }));
    guard.engine.delay_ms.store(0, Ordering::Relaxed);
    lock(&guard.engine.said).clear();
    let out = guard.dir.path().join("out");
    guard.post("settings", json!({"out_dir": out.to_string_lossy(), "dictionary": [], "music": "", "voice": C::DEFAULT_VOICE}));
    guard
}

fn encode(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

struct Answer {
    code: u16,
    body: Vec<u8>,
    range: String,
}

impl App {
    fn raw(&self, path: &str, data: Option<&[u8]>, headers: &[(&str, &str)]) -> Answer {
        let agent: ureq::Agent = ureq::Agent::config_builder().http_status_as_error(false).build().into();
        let url = format!("{}{path}", self.base);
        let mut all = vec![("X-Token", self.token.as_str())];
        for h in headers {
            all.retain(|x| x.0 != h.0);
            all.push(*h);
        }
        let mut res = match data {
            Some(d) => all.iter().fold(agent.post(&url), |r, (k, v)| r.header(*k, *v)).send(d),
            None => all.iter().fold(agent.get(&url), |r, (k, v)| r.header(*k, *v)).call(),
        }.unwrap();
        let range = res.headers().get("Content-Range").map(|v| v.to_str().unwrap().to_string()).unwrap_or_default();
        let mut body = Vec::new();
        res.body_mut().as_reader().read_to_end(&mut body).unwrap();
        Answer { code: res.status().as_u16(), body, range }
    }
    fn json(&self, path: &str, data: Option<&[u8]>) -> (u16, Value) {
        let a = self.raw(path, data, &[]);
        (a.code, serde_json::from_slice(&a.body).unwrap())
    }
    fn post(&self, command: &str, body: Value) -> (u16, Value) {
        self.json(&format!("/api/{command}"), Some(body.to_string().as_bytes()))
    }
    fn finish(&self, id: &Value) -> (Value, Option<Object>) {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(30) {
            let s = self.json("/api/state", None).1;
            let j = s["jobs"].as_array().unwrap().iter().find(|j| j["id"] == *id).unwrap().clone();
            if j["status"] != "queued" && j["status"] != "running" {
                let item = self.studio.store.find(j["history_id"].as_str().unwrap());
                return (j, item);
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("việc chạy quá lâu");
    }
    fn start(&self, mode: &str, text: &str, options: Value) -> Value {
        let (code, r) = self.post("jobs", json!({"mode": mode, "text": text, "options": options}));
        assert_eq!(code, 200, "{r}");
        r["job"]["id"].clone()
    }
    fn make(&self, mode: &str, text: &str, options: Value) -> Object {
        let (job, item) = self.finish(&self.start(mode, text, options));
        assert_eq!(job["status"], "done", "{job}");
        item.unwrap()
    }
}

fn cues(item: &Object) -> Vec<textio::Cue> {
    textio::parse_srt(&std::fs::read_to_string(item["srt"].as_str().unwrap()).unwrap()).unwrap()
}

#[test]
fn needs_token_and_right_host() {
    let a = app();
    for (path, h) in [("/api/boot", ("X-Token", "sai")), ("/media/audio/x", ("X-Token", "")), ("/api/boot", ("Host", "evil.example")), ("/", ("Host", "evil.example"))] {
        assert_eq!(a.raw(path, None, &[h]).code, 403, "{path} {h:?}");
    }
    assert_eq!(a.raw("/", None, &[]).code, 200);
    let boot = a.json("/api/boot", None).1;
    assert_eq!((boot["app"].as_str(), boot["voices"].as_array().map(Vec::len)), (Some("VieSay"), Some(25)));
}

#[test]
fn cannot_read_outside_ui() {
    let a = app();
    for path in ["/../Cargo.toml", "/%2e%2e/Cargo.toml", "/..%5cCargo.toml", "/C:/Windows/win.ini", "/%5c%5clocalhost%5cC$%5cWindows%5cwin.ini",
                 "/index.html::$DATA", "/fonts", "/media/music/..%2fsettings.json", "/media/sample/..%2f..%2findex.html"] {
        assert_eq!(a.raw(path, None, &[]).code, 404, "{path}");
    }
}

#[test]
fn bad_requests() {
    let a = app();
    assert_eq!(a.json("/api/khong-co", None).0, 404);
    assert_eq!(a.json("/api/jobs", None).0, 404); // GET thay vì POST
    for body in [&b"[1]"[..], b"{hong", b""] {
        assert_eq!(a.json("/api/jobs", Some(body)).0, 400);
    }
    assert_eq!(a.post("jobs", json!({"mode": "text", "text": "..."})).0, 400);
    assert_eq!(a.post("jobs/cancel", json!({})).0, 400);
    // Khai độ dài quá lớn, hoặc không khai: bị từ chối ngay, không đọc vào bộ nhớ.
    for (line, code) in [("Content-Length: 999999999999\r\n", "413"), ("Transfer-Encoding: chunked\r\n", "411")] {
        let host = a.base.trim_start_matches("http://");
        let mut s = std::net::TcpStream::connect(host).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        write!(s, "POST /api/jobs HTTP/1.1\r\nHost: {host}\r\nX-Token: {}\r\n{line}\r\n", a.token).unwrap();
        let mut head = [0; 12];
        s.read_exact(&mut head).unwrap();
        assert_eq!(&head[9..], code.as_bytes());
    }
}

#[test]
fn text_with_captions_and_dictionary() {
    let a = app();
    a.post("settings", json!({"dictionary": [{"from": "BTC", "to": "ban tổ chức"}, {"from": "", "to": "x"}]}));
    let item = a.make("text", "Đoạn một ở đây.\n\nĐoạn hai do BTC viết.", json!({"captions": true, "speed": 1.25, "gap": 1.0}));
    assert_eq!(lock(&a.engine.said)[0].2, [("BTC".to_string(), "ban tổ chức".to_string())]);
    near(item["seconds"].as_f64().unwrap(), ((15 + 22) as f64 * 0.05 + 1.0) / 1.25, 0.05);
    let c = cues(&item);
    assert_eq!(c.iter().map(|x| x.2.as_str()).collect::<Vec<_>>(), ["Đoạn một ở đây.", "Đoạn hai do BTC viết."]);
    near(c[1].0, (15.0 * 0.05 + 1.0) / 1.25, 0.03);
    assert_eq!(item["peaks"].as_array().unwrap().len(), C::PEAK_BUCKETS);
}

#[test]
fn dialogue_uses_each_voice() {
    let a = app();
    let item = a.make("dialogue", "Lan: Chào anh.\nBa: Chào em.", json!({"speakers": {"Lan": "Mai Anh"}, "voice": "Hải Đăng"}));
    assert_eq!(lock(&a.engine.said).iter().map(|x| x.0.as_str()).collect::<Vec<_>>(), ["Mai Anh", "Hải Đăng"]);
    assert_eq!(item["voices"], json!(["Mai Anh", "Hải Đăng"]));
}

#[test]
fn subtitles_keep_time_and_speed_up() {
    let a = app();
    let text = format!("1\n00:00:01,000 --> 00:00:02,000\n{}\n\n2\n00:00:02,000 --> 00:00:03,000\n{}\n", "a".repeat(24), "b".repeat(10));
    let item = a.make("srt", &text, json!({"captions": true, "format": "wav", "normalize": false}));
    let c = cues(&item);
    near(c[0].0, 1.0, 0.01);
    near(c[0].1 - c[0].0, 1.0, 0.08); // 1,2 giây ép về 1 giây
    near(c[1].0, 2.0, 0.08);
    let (wav, sr) = audio::read_wav(Path::new(item["path"].as_str().unwrap())).unwrap();
    near(wav.len() as f64 / sr as f64, 2.5, 0.1);
}

#[test]
fn music_and_formats() {
    let a = app();
    let src = wav_file(&a.dir.path().join("nhac.wav"), &tone(0.5));
    let (code, r) = a.json(&format!("/api/music/add?name={}", encode("nhạc nền.wav")), Some(&src));
    assert_eq!((code, &r["music"], &r["settings"]["music"]), (200, &json!(["nhạc nền.m4a"]), &json!("nhạc nền.m4a")), "{r}");
    for f in ["mp3", "m4a", "wav"] {
        let item = a.make("text", "Có nhạc nền chạy lặp lại phía sau.", json!({"format": f}));
        assert!(item["path"].as_str().unwrap().ends_with(f));
        near(audio::file_peaks(Path::new(item["path"].as_str().unwrap()), 10).unwrap().len() as f64, 10.0, 0.0);
    }
    assert_eq!(a.post("music/delete", json!({"name": "nhạc nền.m4a"})).1["settings"]["music"], "");
    assert_eq!(a.json("/api/music/add?name=a.mp3", Some(b"rac")).0, 400);
}

#[test]
fn cancel_running_and_queued() {
    let a = app();
    a.engine.delay_ms.store(1000, Ordering::Relaxed);
    let before = a.studio.store.history_view().len();
    let x = a.start("text", "Việc đang chạy.", json!({}));
    let y = a.start("text", "Việc đang chờ.", json!({}));
    a.post("jobs/cancel", json!({"id": y}));
    a.post("jobs/cancel", json!({"id": x}));
    assert_eq!(a.finish(&x).0["status"], "cancelled");
    assert_eq!(a.finish(&y).0["status"], "cancelled");
    assert_eq!(a.studio.store.history_view().len(), before);
}

#[test]
fn errors_are_reported_and_queue_survives_a_crash() {
    let a = app();
    let job = a.finish(&a.start("text", "Xin chào.", json!({"voice": "Không có"}))).0;
    assert_eq!(job["status"], "error");
    assert!(job["message"].as_str().unwrap().contains("Không có"));
    assert_eq!(a.finish(&a.start("text", "Câu này làm SẬP.", json!({}))).0["status"], "error");
    a.make("text", "Việc sau vẫn chạy.", json!({}));
}

#[test]
fn range_and_history() {
    let a = app();
    let item = a.make("text", "Một câu để tua.", json!({}));
    let (id, size) = (item["id"].as_str().unwrap(), item["size"].as_u64().unwrap());
    let url = format!("/media/audio/{id}");
    assert_eq!(a.raw(&url, None, &[]).body.len() as u64, size);
    let r = a.raw(&url, None, &[("Range", "bytes=10-19")]);
    assert_eq!((r.code, r.body.len(), r.range), (206, 10, format!("bytes 10-19/{size}")));
    assert_eq!(a.raw(&url, None, &[("Range", "bytes=-5")]).body.len(), 5);
    assert_eq!(a.raw(&url, None, &[("Range", &format!("bytes={size}-"))]).code, 416);
    assert_eq!(a.json(&format!("/api/history/text?id={id}"), None).1["text"], "Một câu để tua.");
    assert_eq!(a.post("history/delete", json!({"id": id, "files": false})).0, 200);
    assert!(Path::new(item["path"].as_str().unwrap()).exists());
    assert!(a.studio.store.find(id).is_none());
}

#[test]
fn clone_and_delete_voice() {
    let a = app();
    let file = a.dir.path().join("mau.wav");
    let src = wav_file(&file, &tone(4.0));
    let clone = |name: &str, data: &[u8]| a.json(&format!("/api/voices/clone?name={}&gender={}", encode(name), encode("Nữ")), Some(data));
    let (code, r) = clone("Giọng thử", &src);
    assert_eq!(code, 200, "{r}");
    let v = &r["voices"][0];
    assert_eq!((&v["custom"], &v["sample"], &v["gender"]), (&json!(true), &json!(true), &json!("Nữ")));
    assert_eq!(clone("giọng THỬ", &src).0, 400);
    a.post("settings", json!({"voice": "Giọng thử", "favorites": ["Giọng thử"]}));
    let r = a.post("voices/delete", json!({"id": "Giọng thử"})).1;
    assert_eq!((&r["settings"]["voice"], &r["settings"]["favorites"]), (&json!(C::DEFAULT_VOICE), &json!([])));
    assert_eq!(a.post("voices/delete", json!({"id": "Mai Anh"})).0, 400);
    assert_eq!(clone("Ngắn", &wav_file(&file, &tone(1.0))).0, 400);
    assert_eq!(clone("Rác", b"rac").0, 400);
}

#[test]
fn parallel_drafts() {
    let a = app();
    let a = &*a;
    std::thread::scope(|s| {
        for i in 0..12 {
            s.spawn(move || a.post("draft", json!({"mode": format!("m{i}"), "text": "x".repeat(1000)})));
        }
    });
    let again = Store::open(PathBuf::from(&a.studio.store.root)).unwrap();
    assert_eq!(again.drafts().keys().filter(|k| k.starts_with('m')).count(), 12);
}

// ---------- cập nhật ----------
/// Máy chủ giả thay GitHub: danh sách bản phát hành ở /api, bộ cài ở /dl/.
fn release_server(make: impl Fn(&str) -> Value, setup: Vec<u8>) -> String {
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let base = format!("http://{}", server.server_addr().to_ip().unwrap());
    let list = make(&base).to_string();
    std::thread::spawn(move || {
        for r in server.incoming_requests() {
            let body = if r.url() == "/api" { list.clone().into_bytes() } else { setup.clone() };
            let _ = r.respond(tiny_http::Response::from_data(body));
        }
    });
    base
}

fn updater(base: &str, dir: &Path, launched: Arc<Mutex<Vec<PathBuf>>>, refuse: bool) -> Arc<Updater> {
    let launch = move |p: &Path| {
        launched.lock().unwrap().push(p.to_path_buf());
        if refuse { Err(viesay::error::user("Đã từ chối")) } else { Ok(()) }
    };
    Arc::new(Updater::new(&format!("{base}/api"), &format!("{base}/dl/"), "3.1.0", dir.join("updates"), Box::new(launch), Arc::new(|_: &str| {})))
}

fn settle(u: &Updater) -> Value {
    let end = Instant::now() + Duration::from_secs(20);
    loop {
        let v = u.view();
        if !["checking", "downloading", "installing"].contains(&v["status"].as_str().unwrap()) {
            return v;
        }
        assert!(Instant::now() < end, "cập nhật bị treo: {v}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn release(base: &str, tag: &str, setup: &[u8]) -> Value {
    use sha2::Digest;
    let sha: String = sha2::Sha256::digest(setup).iter().map(|b| format!("{b:02x}")).collect();
    json!({"tag_name": tag, "body": format!("Ghi chú {tag}"), "published_at": "2027-01-02T03:04:05Z", "assets": [
        {"name": "VieSay.exe", "size": setup.len(), "digest": format!("sha256:{sha}"), "browser_download_url": format!("{base}/dl/VieSay.exe")}]})
}

#[test]
fn versions() {
    assert_eq!(parse_version("3.0.0"), Some([3, 0, 0]));
    assert_eq!(parse_version("v4.0"), Some([4, 0, 0]));
    assert!(parse_version("3.10") > parse_version("3.9.9"));
    for bad in ["", "moi", "3.1-beta", "1.2.3.4"] {
        assert_eq!(parse_version(bad), None, "{bad}");
    }
}

#[test]
fn update_shows_notes_then_downloads_and_runs() {
    let (dir, setup) = (tempfile::tempdir().unwrap(), vec![7u8; 700_000]);
    let base = release_server(|b| {
        let mut beta = release(b, "9.0.0", &setup);
        beta["prerelease"] = true.into();
        json!([release(b, "3.0.0", &setup), release(b, "3.2.0", &setup), beta, release(b, "v4.0", &setup), release(b, "3.1.0", &setup)])
    }, setup.clone());
    let ran = Arc::new(Mutex::new(Vec::new()));
    let u = updater(&base, dir.path(), ran.clone(), false);
    assert!(u.install().is_err(), "chưa kiểm tra thì chưa có gì để cài");
    u.check(true);
    let v = settle(&u);
    assert_eq!((&v["status"], &v["version"], &v["direct"]), (&json!("available"), &json!("4.0.0"), &json!(true)));
    let notes: Vec<_> = v["notes"].as_array().unwrap().iter().map(|n| (n["version"].as_str().unwrap(), n["text"].as_str().unwrap())).collect();
    assert_eq!(notes, [("4.0.0", "Ghi chú v4.0"), ("3.2.0", "Ghi chú 3.2.0")]);
    assert_eq!(v["notes"][0]["date"], "2027-01-02");
    u.install().unwrap();
    settle(&u);
    let ran = ran.lock().unwrap().clone();
    assert_eq!(ran.len(), 1);
    assert!(std::fs::read(&ran[0]).unwrap() == setup);
    u.clean();
    assert!(!dir.path().join("updates").exists());
}

#[test]
fn update_failures() {
    let dir = tempfile::tempdir().unwrap();
    let none = Arc::new(Mutex::new(Vec::new()));
    // Đang ở bản mới nhất
    let base = release_server(|b| json!([release(b, "3.1.0", b"x")]), vec![]);
    let u = updater(&base, dir.path(), none.clone(), false);
    u.check(true);
    assert_eq!(settle(&u)["status"], "latest");
    // Bộ cài bị sửa sau khi phát hành: không được chạy
    let base = release_server(|b| json!([release(b, "4.0.0", b"dung")]), b"sai!".to_vec());
    let u = updater(&base, dir.path(), none.clone(), false);
    u.check(true);
    settle(&u);
    u.install().unwrap();
    let v = settle(&u);
    assert!(v["status"] == "available" && !v["error"].as_str().unwrap().is_empty(), "{v}");
    // Bộ cài ở địa chỉ khác, hoặc thiếu mã kiểm tra: chỉ mời mở trang tải
    for (key, bad) in [("browser_download_url", json!("http://127.0.0.1:1/VieSay.exe")), ("digest", Value::Null)] {
        let base = release_server(|b| { let mut r = release(b, "4.0.0", b"x"); r["assets"][0][key] = bad.clone(); json!([r]) }, vec![]);
        let u = updater(&base, dir.path(), none.clone(), false);
        u.check(true);
        assert_eq!(settle(&u)["direct"], false);
        assert!(u.install().is_err());
    }
    assert!(none.lock().unwrap().is_empty());
    // Không có mạng: tự kiểm tra thì im lặng, tự bấm thì báo
    let u = updater("http://127.0.0.1:1", dir.path(), none.clone(), false);
    u.check(false);
    assert_eq!(settle(&u)["error"], "");
    u.check(true);
    assert_ne!(settle(&u)["error"], "");
    // Từ chối cấp quyền: báo lỗi và vẫn bấm cài lại được
    let base = release_server(|b| json!([release(b, "4.0.0", b"dung")]), b"dung".to_vec());
    let u = updater(&base, dir.path(), none.clone(), true);
    u.check(true);
    settle(&u);
    for n in 1..=2 {
        u.install().unwrap();
        let v = settle(&u);
        assert_eq!((&v["status"], &v["error"]), (&json!("available"), &json!("Đã từ chối")));
        assert_eq!(none.lock().unwrap().len(), n);
    }
}

#[test]
#[ignore = "cần mạng"]
fn update_from_github() {
    let dir = tempfile::tempdir().unwrap();
    let u = Arc::new(Updater::new(C::UPDATE_API, C::UPDATE_DOWNLOADS, "2.0.0", dir.path().join("updates"), Box::new(|_| Ok(())), Arc::new(|m: &str| println!("{m}"))));
    u.check(true);
    let v = settle(&u);
    assert!(v["status"] == "available" && v["direct"] == true, "{v}");
    println!("{v}");
}
