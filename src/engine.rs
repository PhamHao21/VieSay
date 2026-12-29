//! Giọng nói: tải mô hình, đọc từng đoạn, nhân bản giọng. Không biết gì về giao diện.
use crate::config as C;
use crate::error::{lock, user, Cancelled};
use crate::hub::{self, Part};
use crate::store::Object;
use crate::tts::{chunk, dsp, model, phonemize};
use anyhow::{anyhow, bail, Context, Result};
use model::{Model, Voice};
use phonemize::{Overrides, Phonemizer};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Status {
    Loading,
    Ready,
    Error,
}

#[derive(Clone, Debug)]
pub struct State {
    pub status: Status,
    pub error: String,
    pub precision: String,
    pub downloaded_mb: u64,
}

impl State {
    pub fn view(&self) -> Value {
        let status = match self.status {
            Status::Loading => "loading",
            Status::Ready => "ready",
            Status::Error => "error",
        };
        json!({"status": status, "error": self.error, "precision": self.precision, "downloaded_mb": self.downloaded_mb})
    }
}

pub struct Request<'a> {
    pub text: &'a str,
    pub voice: &'a str,
    pub temperature: f32,
    pub overrides: &'a [(String, String)],
    pub math: bool,
}

/// Những gì phần còn lại của ứng dụng cần ở một bộ đọc; bài test thay bằng bộ đọc giả.
pub trait Speech: Send + Sync {
    fn state(&self) -> State;
    fn load(&self, precision: &str, custom: &Object) -> Result<()>;
    /// Báo "đang tải" ngay, trước khi luồng tải kịp chạy.
    fn mark_loading(&self);
    fn has_voice(&self, name: &str) -> bool;
    fn forget(&self, name: &str);
    /// Trả về dữ liệu giọng để lưu lại.
    fn clone_voice(&self, name: &str, wav: &[f32], sr: usize, denoise: bool) -> Result<Value>;
    /// Đọc một đoạn. progress(0..1); cancelled() trả true thì dừng với lỗi Cancelled.
    fn speak(&self, req: &Request, progress: &mut dyn FnMut(f64), cancelled: &dyn Fn() -> bool) -> Result<Vec<f32>>;

    fn wait_ready(&self, cancelled: &dyn Fn() -> bool) -> Result<()> {
        loop {
            let s = self.state();
            match s.status {
                Status::Ready => return Ok(()),
                Status::Error => bail!("Mô hình giọng nói chưa tải được. {}", s.error),
                Status::Loading if cancelled() => return Err(Cancelled.into()),
                Status::Loading => std::thread::sleep(Duration::from_millis(200)),
            }
        }
    }
}

// ---------- giọng có sẵn ----------
fn presets() -> &'static Object {
    static P: OnceLock<Object> = OnceLock::new();
    P.get_or_init(|| {
        let mut v: Value = serde_json::from_str(include_str!("../assets/voices.json")).expect("assets/voices.json hỏng");
        v["presets"].as_object_mut().map(std::mem::take).unwrap_or_default()
    })
}

pub fn builtin_voices() -> &'static [Value] {
    static V: OnceLock<Vec<Value>> = OnceLock::new();
    V.get_or_init(|| {
        let mut out: Vec<Value> = presets().iter().map(|(name, v)| {
            let region = v["description"].as_str().and_then(|d| d.split('·').nth(1)).map(str::trim)
                .filter(|r| ["Bắc", "Trung", "Nam"].contains(r)).unwrap_or("");
            let style = match v["style"].as_str() {
                Some("doc_truyen") => "Kể chuyện",
                Some("tin_tuc") => "Tin tức",
                _ => "Tự nhiên",
            };
            json!({"id": name, "gender": if v["gender"] == "female" { "Nữ" } else { "Nam" }, "region": region,
                   "style": style, "featured": v["featured"].as_i64().unwrap_or(0), "custom": false})
        }).collect();
        out.sort_by_key(|v| match v["featured"].as_i64() { Some(0) | None => i64::MAX, Some(n) => n });
        out
    })
}

fn read_voice(v: &Value) -> Result<Voice> {
    /// Khung đệm do bộ mã hoá bản cũ để lại ở cuối, nghe như một tiếng lạ.
    const PAD_CODE: i64 = 455;
    let speaker_emb: Vec<f32> = serde_json::from_value(v["speaker_emb"].clone()).context("Dữ liệu giọng hỏng")?;
    let mut codes: Option<Vec<Vec<i64>>> = serde_json::from_value(v["codes"].clone()).context("Dữ liệu giọng hỏng")?;
    if let Some(c) = codes.as_mut().filter(|c| c.len() > 1 && c[c.len() - 1].first() == Some(&PAD_CODE)) {
        c.pop();
    }
    Ok(Voice { speaker_emb, codes })
}

// ---------- bộ đọc thật ----------
struct Cloner {
    denoiser: ort::session::Session,
    speaker: ort::session::Session,
    encoder: ort::session::Session,
}

#[derive(Default)]
struct Loaded {
    model: Option<Model>,
    text: Option<Phonemizer>,
    cloner: Option<Cloner>,
}

pub struct Engine {
    state: Mutex<State>,
    downloaded: Arc<AtomicU64>,
    loaded: Mutex<Loaded>,                       // mô hình chỉ làm một việc mỗi lúc
    voices: Mutex<HashMap<String, Voice>>,
}

impl Default for Engine {
    fn default() -> Self {
        let state = State { status: Status::Loading, error: String::new(), precision: String::new(), downloaded_mb: 0 };
        Self { state: Mutex::new(state), downloaded: Arc::default(), loaded: Mutex::default(), voices: Mutex::default() }
    }
}

impl Engine {
    fn open(&self, precision: &str) -> Result<Model> {
        let graphs = hub::fetch(Part::Voice { int8: precision == "int8" }, &self.downloaded)?;
        let folder = if precision == "int8" { "onnx_int8" } else { "onnx_update" };
        let codec = hub::fetch(Part::CodecDecode, &self.downloaded)?;
        Model::load(&model::Paths { graphs: graphs.join(folder), codec })
    }

    fn register_all(&self, custom: &Object) -> Result<()> {
        let mut all = HashMap::new();
        for (name, v) in presets() {
            let voice = read_voice(v)?;
            for alias in v["aliases"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                if !presets().contains_key(alias) {
                    all.insert(alias.to_string(), voice.clone());
                }
            }
            all.insert(name.clone(), voice);
        }
        for (name, v) in custom {
            // Một giọng hỏng không được làm cả ứng dụng ngừng chạy.
            if let Ok(voice) = read_voice(v) {
                all.insert(name.clone(), voice);
            }
        }
        *lock(&self.voices) = all;
        Ok(())
    }
}

impl Speech for Engine {
    fn state(&self) -> State {
        let mut s = lock(&self.state).clone();
        s.downloaded_mb = self.downloaded.load(Ordering::Relaxed) / 1_000_000;
        s
    }

    fn mark_loading(&self) {
        let mut s = lock(&self.state);
        s.status = Status::Loading;
        s.error.clear();
    }

    fn load(&self, precision: &str, custom: &Object) -> Result<()> {
        let mut loaded = lock(&self.loaded);
        self.mark_loading();
        self.downloaded.store(0, Ordering::Relaxed);
        loaded.model = None;                     // nhả bản cũ trước để không tốn gấp đôi RAM
        let mut work = || -> Result<()> {
            if loaded.text.is_none() {
                loaded.text = Some(Phonemizer::new(&C::app_dir().join("sea_g2p.bin"))?);
            }
            self.register_all(custom)?;
            loaded.model = Some(self.open(precision)?);
            Ok(())
        };
        let result = work();
        let mut s = lock(&self.state);
        match &result {
            Ok(()) => (s.status, s.precision) = (Status::Ready, precision.to_string()),
            Err(e) => (s.status, s.error) = (Status::Error, format!("{e:#}")),
        }
        result
    }

    fn has_voice(&self, name: &str) -> bool {
        lock(&self.voices).contains_key(name)
    }

    fn forget(&self, name: &str) {
        lock(&self.voices).remove(name);
    }

    fn clone_voice(&self, name: &str, wav: &[f32], sr: usize, denoise: bool) -> Result<Value> {
        let mut loaded = lock(&self.loaded);
        if loaded.cloner.is_none() {
            let root = hub::fetch(Part::Clone, &self.downloaded)?;
            let codec = hub::fetch(Part::CodecEncode, &self.downloaded)?;
            loaded.cloner = Some(Cloner {
                denoiser: model::open(&root.join("denoiser.onnx"))?,
                speaker: model::open(&root.join("speaker_encoder.onnx"))?,
                encoder: model::open(&codec.join("moss_audio_tokenizer_encode.onnx"))?,
            });
        }
        // Lấy ra khỏi `loaded`: xong việc là nhả RAM, vì nhân bản giọng hiếm khi làm liên tục.
        let mut c = loaded.cloner.take().context("Chưa mở được phần nhân bản giọng")?;
        let voice = make_voice(&mut c.denoiser, &mut c.speaker, &mut c.encoder, wav, sr, denoise)?;
        let emb: Vec<f64> = voice.speaker_emb.iter().map(|&x| (x as f64 * 1e6).round() / 1e6).collect();
        let data = json!({"speaker_emb": emb, "codes": voice.codes});
        lock(&self.voices).insert(name.to_string(), voice);
        Ok(data)
    }

    fn speak(&self, req: &Request, progress: &mut dyn FnMut(f64), cancelled: &dyn Fn() -> bool) -> Result<Vec<f32>> {
        let mut loaded = lock(&self.loaded);
        let Loaded { model: Some(model), text: Some(phonemizer), .. } = &mut *loaded else {
            bail!("Mô hình giọng nói chưa sẵn sàng.");
        };
        let voice = lock(&self.voices).get(req.voice).cloned().ok_or_else(|| user(format!("Không có giọng “{}”.", req.voice)))?;
        let text = if req.math {
            phonemize::read_math(req.text).map_err(|e| user(format!(
                "Có công thức chưa đọc được ở đoạn “{}”. Hãy sửa công thức hoặc tắt “Đọc công thức toán” trong Cài đặt. ({e})",
                crate::textio::head(req.text, 60))))?
        } else {
            req.text.to_string()
        };
        let over = Overrides::new(req.overrides)?;
        let (chunks, gaps) = phonemizer.chunks(&text, C::MAX_CHARS, C::MIN_CHUNK_CHARS, over.as_ref());
        let total = chunks.iter().map(|c| chunk::len(c)).sum::<usize>().max(1) as f64;
        let sampling = model::Sampling { temperature: req.temperature };
        let (mut before, mut wavs) = (0.0, Vec::with_capacity(chunks.len()));
        for c in &chunks {
            let size = chunk::len(c) as f64;
            let expect = (C::FRAMES_PER_CHAR * size).max(1.0);
            let mut frames = 0.0;
            let mut on_frame = || -> Result<()> {
                if cancelled() {
                    return Err(Cancelled.into());
                }
                frames += 1.0;
                progress(((before + size * f64::min(frames / expect, 1.0)) / total).min(0.99));
                Ok(())
            };
            wavs.push(model.speak(&phonemizer.phonemes(c), &voice, &sampling, &mut on_frame)?);
            before += size;
        }
        if cancelled() {
            return Err(Cancelled.into());
        }
        Ok(chunk::join(wavs, &gaps, C::SAMPLE_RATE))
    }
}

/// Âm thanh mẫu -> giọng: cắt lặng, khử ồn, rút đặc trưng và mã âm thanh.
pub fn make_voice(denoiser: &mut ort::session::Session, speaker: &mut ort::session::Session, encoder: &mut ort::session::Session,
                  wav: &[f32], sr: usize, denoise: bool) -> Result<Voice> {
    let wav = dsp::trim(wav, C::CLONE_TRIM_DB);
    let wav = &wav[..wav.len().min((C::CLONE_BEST_S * sr as f64) as usize)];
    if wav.is_empty() {
        return Err(user("Đoạn mẫu không có tiếng nói."));
    }
    let clean = if denoise { model::denoise(denoiser, &dsp::resample(wav, sr, dsp::DENOISE_RATE))? } else { wav.to_vec() };
    let rate = if denoise { dsp::DENOISE_RATE } else { sr };
    let speaker_emb = model::speaker_embedding(speaker, &clean, rate)?;
    if speaker_emb.iter().any(|x| !x.is_finite()) {
        return Err(anyhow!("Không rút được đặc trưng giọng từ đoạn mẫu này."));
    }
    Ok(Voice { speaker_emb, codes: Some(model::encode_reference(encoder, &clean, rate)?) })
}

/// Đọc WAV rồi nhân bản; tiện cho máy chủ.
pub fn clone_from_file(engine: &dyn Speech, name: &str, wav: &Path, denoise: bool) -> Result<Value> {
    let (audio, sr) = crate::audio::read_wav(wav)?;
    engine.clone_voice(name, &audio, sr, denoise)
}
