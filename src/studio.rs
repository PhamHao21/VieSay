//! Gom các phần lại; mỗi lệnh giao diện gọi được là một nhánh trong `call`.
use crate::audio::{self, Export, WavWriter};
use crate::config as C;
use crate::engine::{builtin_voices, clone_from_file, Request, Speech, Status};
use crate::error::{lock, user};
use crate::jobs::{JobQueue, Log};
use crate::store::{clean, number, Object, Store};
use crate::update::Updater;
use crate::{system, textio};
use anyhow::{Context, Result};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

pub type Query = HashMap<String, String>;
type FolderPicker = Box<dyn Fn(&Path) -> Option<PathBuf> + Send + Sync>;

pub enum Body {
    None,
    Json(Object),
    File(Vec<u8>),
}

/// Kiểu dữ liệu một lệnh nhận.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Get,
    Json,
    File(usize),
}

pub fn route(name: &str) -> Option<Kind> {
    Some(match name {
        "boot" | "state" | "history" | "history/text" => Kind::Get,
        "import" => Kind::File(C::IMPORT_MAX_BYTES),
        "voices/clone" | "music/add" => Kind::File(C::MEDIA_MAX_BYTES),
        "draft" | "parse" | "jobs" | "jobs/cancel" | "settings" | "pick-folder" | "retry-model" | "sound-settings" | "update/check" | "update/install"
        | "update/page"
        | "open-folder" | "open-data" | "history/reveal" | "history/delete" | "voices/delete" | "music/delete" => Kind::Json,
        _ => return None,
    })
}

pub struct Studio {
    pub store: Arc<Store>,
    pub engine: Arc<dyn Speech>,
    pub queue: JobQueue,
    pub pick_folder: Mutex<Option<FolderPicker>>,
    pub update: Arc<Updater>,
    log: Log,
}

pub fn logger(root: &Path) -> Log {
    let path = root.join("log.txt");
    Arc::new(move |msg: &str| {
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
            let _ = writeln!(f, "[{}] {msg}", chrono::Local::now().format("%Y-%m-%d %H:%M:%S"));
        }
    })
}

fn object(v: Value) -> Object {
    match v {
        Value::Object(o) => o,
        _ => Map::new(),
    }
}

fn need<'a>(b: &'a Object, key: &str) -> Result<&'a str> {
    b.get(key).and_then(Value::as_str).ok_or_else(|| user(format!("Thiếu thông tin: {key}")))
}

impl Studio {
    pub fn new(store: Store, engine: Arc<dyn Speech>) -> Self {
        let (log, store) = (logger(&store.root), Arc::new(store));
        let queue = JobQueue::new(engine.clone(), store.clone(), log.clone());
        let update = Arc::new(Updater::new(C::UPDATE_API, C::UPDATE_DOWNLOADS, C::VERSION, store.root.join("updates"),
                                           Box::new(system::run_installer), log.clone()));
        Self { store, engine, queue, pick_folder: Mutex::default(), update, log }
    }

    pub fn log(&self, msg: &str) {
        (self.log)(msg);
    }

    pub fn reload_model(&self) {
        self.engine.mark_loading();
        let (engine, store, log) = (self.engine.clone(), self.store.clone(), self.log.clone());
        std::thread::spawn(move || {
            // Lỗi đã nằm trong trạng thái của bộ đọc để giao diện hiện; ở đây chỉ ghi lại.
            if let Err(e) = engine.load(&store.text_setting("precision"), &store.voices()) {
                log(&format!("Lỗi tải mô hình: {e:#}"));
            }
        });
    }

    // ---------- xem ----------
    fn voice_list(&self) -> Vec<Value> {
        let samples = C::ui_dir().join("samples");
        let own = self.store.voices().into_iter().map(|(name, v)| json!({
            "id": name, "gender": v["gender"].as_str().unwrap_or(""), "region": "", "style": "Giọng của bạn", "featured": 0,
            "custom": true, "sample": self.store.sample_path(&name).is_file()}));
        let builtin = builtin_voices().iter().cloned().map(|mut v| {
            let has = v["id"].as_str().is_some_and(|id| samples.join(format!("{id}.mp3")).is_file());
            v["sample"] = has.into();
            v
        });
        own.chain(builtin).collect()
    }

    fn settings_view(&self) -> Value {
        let mut s = self.store.settings();
        s.insert("out_dir".into(), self.store.out_dir().to_string_lossy().into());
        Value::Object(s)
    }

    fn state(&self) -> Value {
        json!({"engine": self.engine.state().view(), "jobs": self.queue.view(), "update": self.update.view()})
    }

    fn item(&self, id: &str) -> Result<Object> {
        self.store.find(id).ok_or_else(|| user("Mục này không còn trong lịch sử."))
    }

    fn idle(&self, then: &str) -> Result<()> {
        if self.queue.busy() { Err(user(format!("Đang đọc văn bản. Chờ xong rồi {then}."))) } else { Ok(()) }
    }

    /// Chạy một lệnh. Lệnh và kiểu dữ liệu đã được `route` kiểm trước.
    pub fn call(&self, name: &str, q: &Query, body: Body) -> Result<Value> {
        let arg = |k: &str| q.get(k).map(String::as_str).unwrap_or_default();
        let empty = Object::new();
        let (b, raw): (&Object, &[u8]) = match &body {
            Body::Json(b) => (b, &[]),
            Body::File(f) => (&empty, f),
            Body::None => (&empty, &[]),
        };
        let history = || json!({"history": self.store.history_view()});
        let music = || json!({"music": self.store.music_files(), "settings": self.settings_view()});
        Ok(match name {
            "boot" => {
                let mut out = object(json!({
                    "app": C::APP_NAME, "version": C::VERSION, "voices": self.voice_list(), "settings": self.settings_view(),
                    "history": self.store.history_view(), "drafts": self.store.drafts(), "music": self.store.music_files(),
                    "limits": {"chars_per_second": C::CHARS_PER_SECOND, "buckets": C::PEAK_BUCKETS,
                               "clone_min": C::CLONE_MIN_S, "clone_best": C::CLONE_BEST_S}}));
                out.extend(object(self.state()));
                Value::Object(out)
            }
            "state" => self.state(),
            "history" => history(),
            "history/text" => {
                let h = self.item(arg("id"))?;
                json!({"text": h["text"], "mode": h["mode"], "options": h.get("options").cloned().unwrap_or(json!({}))})
            }
            "draft" => {
                self.store.save_draft(need(b, "mode")?, need(b, "text")?)?;
                json!({})
            }
            "parse" => parse(need(b, "mode")?, need(b, "text")?)?,
            "import" => {
                let (kind, text) = textio::read_document(arg("name"), raw)?;
                json!({"kind": kind, "text": text})
            }
            "jobs" => {
                let mode = need(b, "mode")?;
                if !["text", "dialogue", "srt"].contains(&mode) {
                    return Err(user("Chế độ đọc không hợp lệ."));
                }
                let mut options = self.store.settings();
                options.extend(clean(b.get("options").and_then(Value::as_object).unwrap_or(&empty)));
                options.insert("out_dir".into(), self.store.out_dir().to_string_lossy().into());
                let title = textio::head(b.get("title").and_then(Value::as_str).unwrap_or_default(), 80);
                json!({"job": self.queue.add(mode, need(b, "text")?, options, &title)?.view()})
            }
            "jobs/cancel" => {
                self.queue.cancel(need(b, "id")?);
                json!({})
            }
            "settings" => {
                let old = self.store.text_setting("precision");
                if b.get("precision").is_some_and(|p| *p != old.as_str()) {
                    self.idle("đổi chất lượng mô hình")?;
                }
                self.store.update_settings(b)?;
                if self.store.text_setting("precision") != old {
                    self.reload_model();
                }
                json!({"settings": self.settings_view()})
            }
            "pick-folder" => {
                let picked = lock(&self.pick_folder).as_ref().and_then(|pick| pick(&self.store.out_dir()));
                if let Some(p) = picked {
                    self.store.update_settings(&object(json!({"out_dir": p.to_string_lossy()})))?;
                }
                json!({"settings": self.settings_view()})
            }
            "retry-model" => {
                if self.engine.state().status == Status::Error {
                    self.reload_model();
                }
                json!({})
            }
            "update/check" => {
                self.update.check(true);
                json!({"update": self.update.view()})
            }
            "update/install" => {
                self.idle("cập nhật")?;
                self.update.install()?;
                json!({"update": self.update.view()})
            }
            "update/page" => {
                system::open(C::UPDATE_PAGE)?;
                json!({})
            }
            "sound-settings" => {
                system::open("ms-settings:sound")?;
                json!({})
            }
            "open-folder" => {
                system::open_folder(&self.store.out_dir())?;
                json!({})
            }
            "open-data" => {
                system::open_folder(&self.store.root)?;
                json!({})
            }
            "history/reveal" => {
                system::reveal(Path::new(self.item(need(b, "id")?)?["path"].as_str().unwrap_or_default()))?;
                json!({})
            }
            "history/delete" => {
                let h = self.item(need(b, "id")?)?;
                if b.get("files").and_then(Value::as_bool).unwrap_or(false) {
                    for path in ["path", "srt"].iter().filter_map(|k| h.get(*k)?.as_str()).filter(|p| !p.is_empty()) {
                        system::recycle(Path::new(path))?;
                    }
                }
                self.store.remove_history(h["id"].as_str().unwrap_or_default())?;
                history()
            }
            "voices/clone" => self.clone_voice(arg("name"), arg("gender"), arg("denoise") != "0", raw)?,
            "voices/delete" => {
                let name = need(b, "id")?;
                if !self.store.has_voice(name) {
                    return Err(user("Chỉ xoá được giọng do bạn thêm."));
                }
                self.idle("xoá giọng")?;
                self.engine.forget(name);
                self.store.remove_voice(name)?;
                let mut s = self.store.settings();
                if s["voice"] == name {
                    s["voice"] = C::DEFAULT_VOICE.into();
                }
                if let Some(a) = s["favorites"].as_array_mut() {
                    a.retain(|v| v != name);
                }
                if let Some(o) = s["speakers"].as_object_mut() {
                    o.retain(|_, v| v != name);
                }
                self.store.update_settings(&s)?;
                json!({"voices": self.voice_list(), "settings": self.settings_view()})
            }
            "music/add" => {
                self.add_music(arg("name"), raw)?;
                music()
            }
            "music/delete" => {
                let name = need(b, "name")?;
                if let Some(p) = self.store.music_path(name) {
                    std::fs::remove_file(p).context("Không xoá được file nhạc")?;
                }
                if self.store.text_setting("music") == name {
                    self.store.update_settings(&object(json!({"music": ""})))?;
                }
                music()
            }
            _ => return Err(user("Không có lệnh này.")),
        })
    }

    // ---------- giọng riêng ----------
    fn clone_voice(&self, name: &str, gender: &str, denoise: bool, raw: &[u8]) -> Result<Value> {
        let name = textio::head(&name.split_whitespace().collect::<Vec<_>>().join(" "), 40).trim().to_string();
        if name.is_empty() {
            return Err(user("Hãy đặt tên cho giọng."));
        }
        let same = |v: &Value| v["id"].as_str().is_some_and(|id| id.to_lowercase() == name.to_lowercase());
        if self.voice_list().iter().any(same) || self.engine.has_voice(&name) {
            return Err(user(format!("Đã có giọng tên “{name}”, hãy chọn tên khác.")));
        }
        if self.engine.state().status != Status::Ready {
            return Err(user("Mô hình đang khởi động, thử lại sau ít giây."));
        }
        self.idle("thêm giọng")?;
        let tmp = tempfile::Builder::new().prefix("viesay_").tempdir()?;
        let (src, wav, say) = (tmp.path().join("src"), tmp.path().join("ref.wav"), tmp.path().join("say.wav"));
        std::fs::write(&src, raw)?;
        let rate = C::CLONE_RATE.to_string();
        let args = ["-i", &src.to_string_lossy(), "-vn", "-t", "60", "-af", "silenceremove=1:0:-45dB", "-ac", "1", "-ar", &rate,
                    "-c:a", "pcm_s16le", &wav.to_string_lossy()].map(String::from);
        let read = audio::run_ffmpeg(&args, None).and_then(|_| audio::read_wav(&wav));
        let (clip, sr) = read.map_err(|e| {
            self.log(&format!("Không đọc được mẫu giọng: {e:#}"));
            user("Không đọc được file âm thanh này.")
        })?;
        let seconds = clip.len() as f64 / sr as f64;
        if seconds < C::CLONE_MIN_S {
            return Err(user(format!("Đoạn mẫu chỉ có {seconds:.1} giây tiếng nói, cần ít nhất {:.0} giây.", C::CLONE_MIN_S)));
        }
        let mut voice = clone_from_file(self.engine.as_ref(), &name, &wav, denoise)?;
        // Đọc thử không được thì bỏ giọng, tránh để lại một giọng dùng không ra tiếng.
        let sample = || -> Result<()> {
            let text = C::SAMPLE_TEXT.replace("{name}", &name);
            let req = Request { text: &text, voice: &name, temperature: number(&self.store.setting("temperature")) as f32,
                                overrides: &[], math: false };
            let clip = self.engine.speak(&req, &mut |_| {}, &|| false)?;
            let mut out = WavWriter::create(&say, C::SAMPLE_RATE)?;
            out.write(&clip)?;
            out.finish()?;
            audio::export(&say, &self.store.sample_path(&name), &Export {
                format: "mp3", bitrate: C::BITRATES[0], speed: 1.0, normalize: true, music: None, music_volume: 0.0 })
        };
        voice["gender"] = if ["Nam", "Nữ"].contains(&gender) { gender } else { "" }.into();
        if let Err(e) = sample().and_then(|_| self.store.save_voice(&name, voice)) {
            self.engine.forget(&name);
            return Err(e);
        }
        Ok(json!({"voices": self.voice_list(), "name": name}))
    }

    // ---------- nhạc nền ----------
    fn add_music(&self, name: &str, raw: &[u8]) -> Result<()> {
        let base = name.rsplit(['/', '\\']).next().unwrap_or_default();
        let base = base.rsplit_once('.').map_or(base, |x| x.0);
        let safe: String = base.chars().filter(|c| !"<>:\"/\\|?*".contains(*c) && !c.is_control()).take(80).collect();
        let safe = safe.trim_matches([' ', '.']);
        if safe.is_empty() {
            return Err(user("Tên file nhạc không hợp lệ."));
        }
        let tmp = tempfile::Builder::new().prefix("viesay_").tempdir()?;
        let (src, made) = (tmp.path().join("src"), tmp.path().join("m.m4a"));
        std::fs::write(&src, raw)?;
        let args = ["-i", &src.to_string_lossy(), "-vn", "-map", "0:a:0", "-c:a", "aac", "-b:a", "192k",
                    &made.to_string_lossy()].map(String::from);
        audio::run_ffmpeg(&args, None).map_err(|e| {
            self.log(&format!("Không đọc được nhạc: {e:#}"));
            user("Không đọc được file nhạc này.")
        })?;
        let name = format!("{safe}.m4a");
        std::fs::copy(&made, self.store.music_dir.join(&name)).context("Không lưu được file nhạc")?;
        self.store.update_settings(&object(json!({"music": name})))
    }

    // ---------- file phát ----------
    pub fn media(&self, kind: &str, key: &str) -> Option<PathBuf> {
        match kind {
            "audio" => self.store.find(key)?["path"].as_str().map(PathBuf::from),
            "music" => self.store.music_path(key),
            "sample" if self.store.has_voice(key) => Some(self.store.sample_path(key)),
            "sample" if builtin_voices().iter().any(|v| v["id"] == key) => {
                Some(C::ui_dir().join("samples").join(format!("{key}.mp3")))
            }
            _ => None,
        }
    }
}

/// Xem trước hội thoại / phụ đề để giao diện hiện nhân vật và số câu.
fn parse(mode: &str, text: &str) -> Result<Value> {
    if mode == "dialogue" {
        let lines = textio::parse_dialogue(text);
        let mut who: Vec<(&str, usize)> = Vec::new();
        for (name, _) in &lines {
            match who.iter_mut().find(|x| x.0 == name) {
                Some(x) => x.1 += 1,
                None => who.push((name, 1)),
            }
        }
        let speakers: Vec<Value> = who.iter().map(|(n, c)| json!({"name": n, "lines": c})).collect();
        return Ok(json!({"speakers": speakers, "count": lines.len()}));
    }
    let cues = textio::parse_srt(text)?;
    Ok(json!({"count": cues.len(), "end": cues.iter().map(|c| c.1).fold(0.0, f64::max)}))
}
