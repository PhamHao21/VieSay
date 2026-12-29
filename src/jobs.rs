//! Hàng đợi tạo giọng nói: mỗi lúc một việc, có tiến độ, dừng được.
use crate::audio::{self, WavWriter};
use crate::config as C;
use crate::engine::{Request, Speech, Status};
use crate::error::{lock, user, Cancelled};
use crate::store::{new_id, number, Object, Store};
use crate::textio::{self, Cue, Segment};
use anyhow::{Context, Result};
use serde_json::{json, Value};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use std::time::Instant;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    Queued,
    Running,
    Done,
    Error,
    Cancelled,
}

impl Stage {
    fn active(self) -> bool {
        matches!(self, Stage::Queued | Stage::Running)
    }
}

struct Live {
    stage: Stage,
    progress: f64,
    message: String,
    peaks: Vec<f64>,
    started: Option<Instant>,
    history_id: String,
}

pub struct Job {
    id: String,
    mode: String,
    text: String,
    title: String,
    segments: Vec<Segment>,
    options: Object,
    cancel: AtomicBool,
    live: Mutex<Live>,
}

impl Job {
    pub fn view(&self) -> Value {
        let l = lock(&self.live);
        let status = match l.stage {
            Stage::Queued => "queued",
            Stage::Running => "running",
            Stage::Done => "done",
            Stage::Error => "error",
            Stage::Cancelled => "cancelled",
        };
        let eta = l.started.filter(|_| l.stage == Stage::Running && l.progress > 0.03 && l.progress < 1.0)
            .map(|t| t.elapsed().as_secs_f64() * (1.0 - l.progress) / l.progress);
        json!({"id": self.id, "mode": self.mode, "title": self.title, "status": status,
               "progress": (l.progress * 1e4).round() / 1e4, "message": l.message, "eta": eta,
               "peaks": l.peaks[l.peaks.len().saturating_sub(C::PEAK_BUCKETS)..], "history_id": l.history_id})
    }

    fn stopped(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
    fn set(&self, f: impl FnOnce(&mut Live)) {
        f(&mut lock(&self.live));
    }
    fn num(&self, key: &str) -> f64 {
        number(&self.options[key])
    }
    fn flag(&self, key: &str) -> bool {
        self.options[key].as_bool().unwrap_or(false)
    }
    fn word(&self, key: &str) -> &str {
        self.options[key].as_str().unwrap_or_default()
    }
}

fn build_segments(mode: &str, text: &str, options: &Object) -> Result<Vec<Segment>> {
    let voice = options["voice"].as_str().unwrap_or_default();
    Ok(match mode {
        "srt" => textio::parse_srt(text)?.into_iter()
            .map(|(a, b, text)| Segment { text, voice: voice.into(), time: Some((a, b)), ..Default::default() }).collect(),
        "dialogue" => textio::parse_dialogue(text).into_iter().map(|(speaker, text)| {
            let own = options["speakers"][&speaker].as_str().filter(|v| !v.is_empty()).unwrap_or(voice);
            Segment { text, voice: own.into(), speaker, time: None }
        }).collect(),
        _ => textio::split_paragraphs(text).into_iter()
            .map(|text| Segment { text, voice: voice.into(), ..Default::default() }).collect(),
    })
}

pub type Log = Arc<dyn Fn(&str) + Send + Sync>;

struct Worker {
    engine: Arc<dyn Speech>,
    store: Arc<Store>,
    log: Log,
}

pub struct JobQueue {
    jobs: Mutex<Vec<Arc<Job>>>,
    send: Mutex<Sender<Arc<Job>>>,
}

impl JobQueue {
    pub fn new(engine: Arc<dyn Speech>, store: Arc<Store>, log: Log) -> Self {
        let (send, receive) = channel::<Arc<Job>>();
        let worker = Worker { engine, store, log };
        std::thread::spawn(move || receive.iter().for_each(|job| worker.handle(&job)));
        Self { jobs: Mutex::default(), send: Mutex::new(send) }
    }

    pub fn add(&self, mode: &str, text: &str, options: Object, title: &str) -> Result<Arc<Job>> {
        const TITLE_CHARS: usize = 60;
        let segments = build_segments(mode, text, &options)?;
        let first = segments.first().map(|s| s.text.as_str()).ok_or_else(|| user("Văn bản chưa có chữ nào để đọc."))?;
        let title = match title {
            "" if first.chars().count() > TITLE_CHARS => textio::head(first, TITLE_CHARS) + "…",
            "" => first.to_string(),
            t => t.to_string(),
        };
        let live = Live { stage: Stage::Queued, progress: 0.0, message: "Đang chờ".into(), peaks: vec![],
                          started: None, history_id: String::new() };
        let job = Arc::new(Job { id: new_id(), mode: mode.into(), text: text.into(), title, segments, options,
                                 cancel: AtomicBool::new(false), live: Mutex::new(live) });
        let mut jobs = lock(&self.jobs);
        let mut extra = jobs.iter().filter(|j| !lock(&j.live).stage.active()).count().saturating_sub(C::JOBS_KEPT);
        jobs.retain(|j| {
            let drop_it = extra > 0 && !lock(&j.live).stage.active();
            extra -= drop_it as usize;
            !drop_it
        });
        jobs.push(job.clone());
        lock(&self.send).send(job.clone()).ok().context("Hàng đợi đã dừng, hãy mở lại ứng dụng.")?;
        Ok(job)
    }

    pub fn cancel(&self, id: &str) {
        for j in lock(&self.jobs).iter().filter(|j| j.id == id) {
            j.set(|l| match l.stage {
                Stage::Queued => (l.stage, l.message) = (Stage::Cancelled, "Đã bỏ khỏi hàng đợi".into()),
                Stage::Running => l.message = "Đang dừng…".into(),
                _ => {}
            });
            j.cancel.store(true, Ordering::Relaxed);
        }
    }

    pub fn busy(&self) -> bool {
        lock(&self.jobs).iter().any(|j| lock(&j.live).stage.active())
    }

    pub fn view(&self) -> Vec<Value> {
        lock(&self.jobs).iter().map(|j| j.view()).collect()
    }
}

impl Worker {
    fn handle(&self, job: &Job) {
        {
            let mut l = lock(&job.live);
            if l.stage != Stage::Queued {
                return;
            }
            (l.stage, l.started) = (Stage::Running, Some(Instant::now()));
        }
        // Sự cố bất ngờ ở một việc không được làm hàng đợi chết theo.
        let result = catch_unwind(AssertUnwindSafe(|| self.run(job)))
            .unwrap_or_else(|_| Err(anyhow::anyhow!("Có lỗi ngoài dự kiến. Xem nhật ký trong Cài đặt.")));
        match result {
            Ok(id) => job.set(|l| (l.history_id, l.progress, l.message, l.stage) = (id, 1.0, "Xong".into(), Stage::Done)),
            Err(e) if e.is::<Cancelled>() => job.set(|l| (l.stage, l.message) = (Stage::Cancelled, "Đã dừng".into())),
            Err(e) => {
                (self.log)(&format!("Lỗi khi đọc: {e:#}"));
                job.set(|l| (l.stage, l.message) = (Stage::Error, format!("{e:#}")));
            }
        }
    }

    fn run(&self, job: &Job) -> Result<String> {
        let stop = || job.stopped();
        if self.engine.state().status == Status::Loading {
            job.set(|l| l.message = "Đang chờ mô hình khởi động…".into());
        }
        self.engine.wait_ready(&stop)?;
        if let Some(s) = job.segments.iter().find(|s| !self.engine.has_voice(&s.voice)) {
            return Err(user(format!("Không có giọng “{}”.", s.voice)));
        }
        let begin = Instant::now();
        job.set(|l| l.started = Some(begin));
        let tmp = tempfile::Builder::new().prefix("viesay_").tempdir()?;
        let wav = tmp.path().join("voice.wav");
        let made = self.speak_all(job, &wav)?;
        job.set(|l| (l.message, l.progress) = ("Đang lưu file…".into(), 0.99));
        self.export(job, &wav, tmp.path(), made, begin)
    }

    fn speak_all(&self, job: &Job, wav: &Path) -> Result<Spoken> {
        let (n, sr) = (job.segments.len(), C::SAMPLE_RATE);
        let srt = job.mode == "srt";
        let (keep, fit) = (srt && job.flag("srt_keep_timing"), srt && job.flag("srt_fit"));
        let (speed, overrides) = (job.num("speed"), self.store.overrides());
        let weights: Vec<f64> = job.segments.iter().map(|s| s.text.chars().count() as f64 + 10.0).collect();
        let total: f64 = weights.iter().sum();
        let (mut before, mut cuts, mut late, mut late_max) = (0.0, 0, 0, 0.0f64);
        let mut timing: Vec<Cue> = Vec::new();
        let mut out = WavWriter::create(wav, sr)?;
        for (i, seg) in job.segments.iter().enumerate() {
            let who = if seg.speaker.is_empty() { String::new() } else { format!(" · {}", seg.speaker) };
            let unit = if srt { "câu" } else { "đoạn" };
            let mut progress = |part: f64| job.set(|l| {
                l.progress = l.progress.max(((before + part * weights[i]) / total).min(0.98));
            });
            progress(0.0);
            job.set(|l| if !job.stopped() { l.message = format!("Đang đọc {unit} {}/{n}{who}", i + 1) });
            let req = Request { text: &seg.text, voice: &seg.voice, temperature: job.num("temperature") as f32,
                                overrides: &overrides, math: job.flag("math_mode") };
            let clip = self.engine.speak(&req, &mut progress, &|| job.stopped())?;
            let (mut clip, c) = audio::compress_silence(clip, sr);
            cuts += c;
            before += weights[i];
            let (start, end) = seg.time.unwrap_or_default();
            if srt {                             // phụ đề: đổi tốc độ từng câu để mốc thời gian còn đúng
                let mut factor = speed;
                if keep && fit {
                    let next = job.segments.get(i + 1).and_then(|s| s.time).map_or(end, |t| t.0);
                    let (room, length) = (next - start.max(out.seconds()), clip.len() as f64 / sr as f64);
                    if room > 0.2 && length / factor > room {
                        factor = (length / room).min(factor.max(C::SRT_MAX_FIT));
                    }
                }
                clip = audio::change_tempo(clip, sr, factor)?;
            }
            if keep {
                let behind = out.seconds() - start;
                if behind > 0.05 {
                    (late, late_max) = (late + 1, late_max.max(behind));
                }
                out.silence(-behind)?;
            } else if i > 0 {
                out.silence(job.num("gap"))?;
            }
            let at = out.seconds();
            out.write(&clip)?;
            caption(&mut timing, seg, &clip, at);
            let buckets = (clip.len() as f64 / sr as f64 * C::LIVE_BUCKETS_PER_S) as usize;
            let peaks = audio::peaks(&clip, buckets.max(1));
            job.set(|l| l.peaks.extend(peaks));
        }
        let seconds = out.seconds();
        if !lock(&job.live).peaks.iter().any(|&p| p > 0.0) {
            return Err(user("Văn bản này không tạo ra âm thanh nào."));
        }
        out.finish()?;
        let mut notes = Vec::new();
        if cuts > 0 {
            notes.push(format!("đã rút ngắn {cuts} chỗ im lặng"));
        }
        if late > 0 {
            notes.push(format!("{late} câu trễ hơn mốc phụ đề, nhiều nhất {late_max:.1} giây"));
        }
        Ok(Spoken { timing, notes, seconds })
    }

    fn export(&self, job: &Job, wav: &Path, tmp: &Path, made: Spoken, begin: Instant) -> Result<String> {
        let speed = if job.mode == "srt" { 1.0 } else { job.num("speed") };
        let format = job.word("format");
        let ready = tmp.join(format!("out.{format}"));
        audio::export(wav, &ready, &audio::Export {
            format, speed, bitrate: job.num("bitrate") as i64, normalize: job.flag("normalize"),
            music: self.store.music_path(job.word("music")), music_volume: job.num("music_volume"),
        })?;
        let peaks = audio::file_peaks(&ready, C::PEAK_BUCKETS)?;
        if job.stopped() {
            return Err(Cancelled.into());
        }
        let folder = PathBuf::from(job.word("out_dir"));
        std::fs::create_dir_all(&folder).with_context(|| format!("Không tạo được thư mục {}", folder.display()))?;
        let base = format!("{}_{}", chrono::Local::now().format("%Y%m%d_%H%M%S"), textio::safe_filename(&job.title));
        let path = std::iter::once(folder.join(format!("{base}.{format}")))
            .chain((2..).map(|k| folder.join(format!("{base}_{k}.{format}"))))
            .find(|p| !p.exists()).context("Không đặt được tên file")?;
        std::fs::copy(&ready, &path).with_context(|| format!("Không lưu được {}", path.display()))?;
        let mut captions = String::new();
        if job.flag("captions") {
            let srt = path.with_extension("srt");
            let cues: Vec<Cue> = made.timing.into_iter().map(|(a, b, t)| (a / speed, b / speed, t)).collect();
            std::fs::write(&srt, textio::to_srt(&cues)).with_context(|| format!("Không lưu được {}", srt.display()))?;
            captions = srt.to_string_lossy().into_owned();
        }
        let (seconds, took) = (made.seconds / speed, begin.elapsed().as_secs_f64());
        let rtf = number(&self.store.setting("rtf")) * 0.5 + took / seconds.max(0.1) * 0.5;
        let rtf = (rtf.clamp(0.05, 20.0) * 1000.0).round() / 1000.0;
        self.store.update_settings(&Object::from_iter([("rtf".to_string(), json!(rtf))]))?;
        let mut voices: Vec<&str> = Vec::new();
        for s in &job.segments {
            if !voices.contains(&s.voice.as_str()) {
                voices.push(&s.voice);
            }
        }
        let options: Object = ["voice", "speed", "temperature", "speakers"].iter()
            .map(|k| (k.to_string(), job.options[*k].clone())).collect();
        let item = json!({
            "title": job.title, "path": path.to_string_lossy(), "srt": captions, "mode": job.mode, "voices": voices,
            "seconds": (seconds * 100.0).round() / 100.0, "took": (took * 10.0).round() / 10.0,
            "size": std::fs::metadata(&path)?.len(), "peaks": peaks, "notes": made.notes, "text": job.text, "options": options});
        self.store.add_history(item.as_object().cloned().unwrap_or_default())
    }
}

struct Spoken {
    timing: Vec<Cue>,
    notes: Vec<String>,
    seconds: f64,
}

/// Mốc phụ đề trong một đoạn: chia theo độ dài chữ rồi dời tới chỗ lặng gần nhất.
fn caption(timing: &mut Vec<Cue>, seg: &Segment, clip: &[f32], at: f64) {
    let lines = textio::split_captions(&seg.text);
    let size = |s: &str| s.chars().count() as f64;
    let (total, length) = (lines.iter().map(|l| size(l)).sum::<f64>(), clip.len() as f64 / C::SAMPLE_RATE as f64);
    let (mut start, mut used, count) = (0.0, 0.0, lines.len());
    for (k, line) in lines.into_iter().enumerate() {
        used += size(&line);
        let end = if k + 1 < count {
            audio::quiet_point(clip, C::SAMPLE_RATE, length * used / total).max(start + 0.2).min(length)
        } else {
            length
        };
        let text = if k == 0 && !seg.speaker.is_empty() { format!("{}: {line}", seg.speaker) } else { line };
        timing.push((at + start, at + end, text));
        start = end;
    }
}
