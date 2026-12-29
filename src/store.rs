//! Lưu cài đặt, lịch sử, bản nháp và giọng của người dùng (JSON, ghi an toàn).
use crate::config as C;
use crate::error::lock;
use anyhow::{Context, Result};
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

pub type Object = Map<String, Value>;

fn write_json(path: &Path, data: &impl serde::Serialize) -> Result<()> {
    let tmp = path.with_extension("json.tmp");
    let save = || -> Result<()> {
        std::fs::write(&tmp, serde_json::to_vec(data)?)?;
        std::fs::rename(&tmp, path)?;           // mất điện giữa chừng cũng không hỏng file cũ
        Ok(())
    };
    save().with_context(|| format!("Không ghi được {}", path.display()))
}

fn read_json<T: serde::de::DeserializeOwned + Default>(path: &Path) -> T {
    let raw = match std::fs::read(path) {
        Ok(r) => r,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return T::default(),
        Err(_) => Vec::new(),
    };
    serde_json::from_slice(&raw).unwrap_or_else(|_| {
        let _ = std::fs::rename(path, path.with_extension("hong.json"));       // giữ lại để còn cứu dữ liệu
        T::default()
    })
}

pub fn number(v: &Value) -> f64 {
    v.as_f64().unwrap_or(0.0)
}

fn valid(key: &str, v: &Value, default: &Value) -> bool {
    let range = |a: f64, b: f64| v.as_f64().is_some_and(|x| (a..=b).contains(&x));
    let one_of = |set: &[&str]| v.as_str().is_some_and(|x| set.contains(&x));
    match key {
        "theme" => one_of(&["system", "light", "dark"]),
        "format" => v.as_str().is_some_and(|f| C::format_args(f, C::BITRATES[0]).is_some()),
        "bitrate" => v.as_i64().is_some_and(|x| C::BITRATES.contains(&x)),
        "precision" => one_of(&["fp32", "int8"]),
        "speed" => range(C::TEMPO_RANGE.0, C::TEMPO_RANGE.1),
        "temperature" => range(0.1, 1.2),
        "gap" => range(0.0, 5.0),
        "music_volume" => range(0.0, 1.0),
        "rtf" => range(0.01, 100.0),
        "favorites" => v.as_array().is_some_and(|a| a.iter().all(Value::is_string)),
        "dictionary" => v.as_array().is_some_and(|a| a.iter().all(|x| x["from"].is_string() && x["to"].is_string())),
        "speakers" => v.as_object().is_some_and(|o| o.values().all(Value::is_string)),
        _ => std::mem::discriminant(v) == std::mem::discriminant(default) || (v.is_boolean() && default.is_boolean()),
    }
}

/// Bỏ khoá lạ và giá trị sai.
pub fn clean(data: &Object) -> Object {
    let defaults = C::default_settings();
    data.iter().filter(|(k, v)| defaults.get(k.as_str()).is_some_and(|d| valid(k, v, d)))
        .map(|(k, v)| (k.clone(), v.clone())).collect()
}

struct Data {
    settings: Object,
    history: Vec<Object>,
    drafts: Object,
    voices: Object,
}

pub struct Store {
    pub root: PathBuf,
    pub music_dir: PathBuf,
    sample_dir: PathBuf,
    data: Mutex<Data>,
}

/// Lần đầu mở VieSay: chép dữ liệu của bản cũ sang, bản cũ vẫn giữ nguyên.
pub fn migrate(old: &Path, new: &Path) -> Result<bool> {
    if new.exists() || !old.is_dir() {
        return Ok(false);
    }
    let tmp = new.with_extension("dang-chep");
    if tmp.exists() {
        std::fs::remove_dir_all(&tmp)?;
    }
    std::fs::create_dir_all(&tmp)?;
    for name in ["settings.json", "history.json", "drafts.json", "voices.json"] {
        if old.join(name).is_file() {
            std::fs::copy(old.join(name), tmp.join(name))?;
        }
    }
    for dir in ["music", "samples"] {
        if !old.join(dir).is_dir() {
            continue;
        }
        std::fs::create_dir_all(tmp.join(dir))?;
        for f in std::fs::read_dir(old.join(dir))?.flatten().filter(|f| f.path().is_file()) {
            std::fs::copy(f.path(), tmp.join(dir).join(f.file_name()))?;
        }
    }
    std::fs::rename(&tmp, new)?;                // chép đủ mới đổi tên: không bao giờ có dữ liệu nửa vời
    Ok(true)
}

impl Store {
    pub fn open(root: PathBuf) -> Result<Self> {
        let (music_dir, sample_dir) = (root.join("music"), root.join("samples"));
        for d in [&music_dir, &sample_dir] {
            std::fs::create_dir_all(d).with_context(|| format!("Không tạo được thư mục {}", d.display()))?;
        }
        let mut settings = C::default_settings().as_object().cloned().unwrap_or_default();
        settings.extend(clean(&read_json(&root.join("settings.json"))));
        let mut history: Vec<Object> = read_json(&root.join("history.json"));
        history.retain(|h| ["id", "path", "text", "mode"].iter().all(|k| h.get(*k).is_some_and(Value::is_string)));
        let mut voices: Object = read_json(&root.join("voices.json"));
        voices.retain(|_, v| v["speaker_emb"].is_array());
        let data = Data { settings, history, drafts: read_json(&root.join("drafts.json")), voices };
        Ok(Self { root, music_dir, sample_dir, data: Mutex::new(data) })
    }

    fn data(&self) -> MutexGuard<'_, Data> {
        lock(&self.data)
    }

    // ---------- cài đặt ----------
    pub fn settings(&self) -> Object {
        self.data().settings.clone()
    }

    pub fn setting(&self, key: &str) -> Value {
        self.data().settings.get(key).cloned().unwrap_or(Value::Null)
    }

    pub fn text_setting(&self, key: &str) -> String {
        self.setting(key).as_str().unwrap_or_default().to_string()
    }

    pub fn update_settings(&self, change: &Object) -> Result<()> {
        let mut d = self.data();
        d.settings.extend(clean(change));
        write_json(&self.root.join("settings.json"), &d.settings)
    }

    pub fn out_dir(&self) -> PathBuf {
        match self.text_setting("out_dir") {
            s if s.is_empty() => C::default_output_dir(),
            s => PathBuf::from(s),
        }
    }

    /// Từ điển đọc: [(chữ gốc, cách đọc)].
    pub fn overrides(&self) -> Vec<(String, String)> {
        let text = |v: &Value| v.as_str().unwrap_or_default().trim().to_string();
        self.setting("dictionary").as_array().into_iter().flatten().map(|x| (text(&x["from"]), text(&x["to"])))
            .filter(|(a, b)| !a.is_empty() && !b.is_empty()).collect()
    }

    pub fn drafts(&self) -> Object {
        self.data().drafts.clone()
    }

    pub fn save_draft(&self, mode: &str, text: &str) -> Result<()> {
        let mut d = self.data();
        d.drafts.insert(mode.into(), text.into());
        write_json(&self.root.join("drafts.json"), &d.drafts)
    }

    // ---------- lịch sử ----------
    pub fn add_history(&self, mut item: Object) -> Result<String> {
        let id = new_id();
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |t| t.as_secs_f64());
        item.insert("id".into(), id.clone().into());
        item.insert("created".into(), json!(now));
        let mut d = self.data();
        d.history.insert(0, item);
        d.history.truncate(C::HISTORY_MAX);
        write_json(&self.root.join("history.json"), &d.history)?;
        Ok(id)
    }

    pub fn find(&self, id: &str) -> Option<Object> {
        self.data().history.iter().find(|h| h["id"] == id).cloned()
    }

    pub fn remove_history(&self, id: &str) -> Result<()> {
        let mut d = self.data();
        d.history.retain(|h| h["id"] != id);
        write_json(&self.root.join("history.json"), &d.history)
    }

    pub fn history_view(&self) -> Vec<Value> {
        let items = self.data().history.clone();
        items.into_iter().map(|mut h| {
            let text = h.remove("text");
            let text = text.as_ref().and_then(Value::as_str).unwrap_or_default();
            h.insert("excerpt".into(), crate::textio::head(text, 220).into());
            let missing = !h["path"].as_str().is_some_and(|p| Path::new(p).is_file());
            h.insert("missing".into(), missing.into());
            Value::Object(h)
        }).collect()
    }

    // ---------- giọng riêng ----------
    pub fn voices(&self) -> Object {
        self.data().voices.clone()
    }

    pub fn has_voice(&self, name: &str) -> bool {
        self.data().voices.contains_key(name)
    }

    pub fn save_voice(&self, name: &str, voice: Value) -> Result<()> {
        let mut d = self.data();
        d.voices.insert(name.into(), voice);
        write_json(&self.root.join("voices.json"), &d.voices)
    }

    pub fn remove_voice(&self, name: &str) -> Result<()> {
        let mut d = self.data();
        d.voices.shift_remove(name);
        write_json(&self.root.join("voices.json"), &d.voices)?;
        drop(d);
        let _ = std::fs::remove_file(self.sample_path(name));
        Ok(())
    }

    pub fn sample_path(&self, name: &str) -> PathBuf {
        let hex: String = name.bytes().map(|b| format!("{b:02x}")).collect();
        self.sample_dir.join(format!("{}.mp3", &hex[..hex.len().min(120)]))
    }

    // ---------- nhạc nền ----------
    pub fn music_files(&self) -> Vec<String> {
        let mut out: Vec<String> = std::fs::read_dir(&self.music_dir).into_iter().flatten().flatten()
            .filter(|f| f.path().is_file()).filter_map(|f| f.file_name().into_string().ok()).collect();
        out.sort();
        out
    }

    pub fn music_path(&self, name: &str) -> Option<PathBuf> {
        (!name.is_empty() && self.music_files().iter().any(|m| m == name)).then(|| self.music_dir.join(name))
    }
}

pub fn random_hex(bytes: usize) -> String {
    use rand::RngCore;
    let mut b = vec![0u8; bytes];
    rand::rng().fill_bytes(&mut b);
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub fn new_id() -> String {
    random_hex(6)
}
