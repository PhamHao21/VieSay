//! Xử lý âm thanh: cắt lặng, sóng âm, đổi tốc độ và xuất file bằng ffmpeg.
use crate::config as C;
use anyhow::{anyhow, bail, ensure, Context, Result};
use std::ffi::OsStr;
use std::fs::File;
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub fn find_ffmpeg() -> Option<PathBuf> {
    let own = C::app_dir().join("ffmpeg.exe");
    if own.is_file() {
        return Some(own);
    }
    std::env::split_paths(&std::env::var_os("PATH")?).map(|d| d.join("ffmpeg.exe")).find(|p| p.is_file())
}

pub fn run_ffmpeg<S: AsRef<OsStr>>(args: &[S], input: Option<Vec<u8>>) -> Result<Vec<u8>> {
    let exe = find_ffmpeg().context("Không tìm thấy ffmpeg (bản cài bị thiếu file ffmpeg.exe).")?;
    let mut cmd = Command::new(exe);
    cmd.args(["-y", "-hide_banner", "-loglevel", "error"]).args(args)
        .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = cmd.spawn().context("Không chạy được ffmpeg")?;
    // Ghi ở luồng riêng: vừa ghi vừa đọc thì hai bên không chờ nhau.
    let feeder = input.zip(child.stdin.take()).map(|(data, mut pipe)| std::thread::spawn(move || {
        let _ = pipe.write_all(&data);
    }));
    let out = child.wait_with_output()?;
    if let Some(t) = feeder {
        let _ = t.join();
    }
    if !out.status.success() {
        let msg = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let skip = msg.chars().count().saturating_sub(300);
        bail!("ffmpeg lỗi: {}", msg.chars().skip(skip).collect::<String>());
    }
    Ok(out.stdout)
}

fn round3(x: f64) -> f64 {
    (x * 1000.0).round() / 1000.0
}

fn mean_square(x: &[f32]) -> f64 {
    x.iter().map(|&v| (v as f64).powi(2)).sum::<f64>() / x.len().max(1) as f64
}

/// Rút mọi khoảng lặng dài hơn mức cho phép. Trả về (audio, số chỗ đã cắt).
pub fn compress_silence(audio: Vec<f32>, sr: usize) -> (Vec<f32>, usize) {
    const STEP_S: f64 = 0.02;
    const SPEECH_PERCENTILE: f64 = 0.95;
    let hop = (STEP_S * sr as f64) as usize;
    let db: Vec<f64> = audio.chunks_exact(hop).map(|c| 20.0 * (mean_square(c).sqrt() + 1e-9).log10()).collect();
    if db.is_empty() {
        return (audio, 0);
    }
    let mut sorted = db.clone();
    sorted.sort_by(f64::total_cmp);
    let at = SPEECH_PERCENTILE * (sorted.len() - 1) as f64;
    let (lo, hi) = (sorted[at.floor() as usize], sorted[at.ceil() as usize]);
    let limit = lo + (hi - lo) * at.fract() - C::SILENCE_BELOW_DB;
    let keep = (C::MAX_SILENCE_S / STEP_S + 1e-9) as usize;
    let (mut out, mut fixed, mut pos, mut i) = (Vec::new(), 0, 0, 0);
    while i < db.len() {
        if db[i] >= limit {
            i += 1;
            continue;
        }
        let mut j = i;
        while j < db.len() && db[j] < limit {
            j += 1;
        }
        if j - i > keep {
            out.extend_from_slice(&audio[pos..(i + keep / 2) * hop]);
            pos = (j - (keep - keep / 2)) * hop;
            fixed += 1;
        }
        i = j;
    }
    if fixed == 0 {
        return (audio, 0);
    }
    out.extend_from_slice(&audio[pos..]);
    (out, fixed)
}

/// Độ cao từng cột sóng âm, 0..1.
pub fn peaks(audio: &[f32], buckets: usize) -> Vec<f64> {
    if audio.is_empty() || buckets == 0 {
        return Vec::new();
    }
    let step = audio.len() as f64 / buckets as f64;
    let edge = |i: usize| if i == buckets { audio.len() } else { ((i as f64 * step) as usize).min(audio.len()) };
    (0..buckets).map(|i| {
        let top = audio[edge(i)..edge(i + 1)].iter().fold(0f32, |m, x| m.max(x.abs()));
        round3((top as f64).min(1.0))
    }).collect()
}

pub fn file_peaks(path: &Path, buckets: usize) -> Result<Vec<f64>> {
    let args = [OsStr::new("-i"), path.as_os_str(), OsStr::new("-ac"), OsStr::new("1"), OsStr::new("-ar"),
                OsStr::new("8000"), OsStr::new("-f"), OsStr::new("s16le"), OsStr::new("-")];
    let raw = run_ffmpeg(&args, None)?;
    let audio: Vec<f32> = raw.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0).collect();
    let p = peaks(&audio, buckets);
    let top = p.iter().cloned().fold(0.0, f64::max);
    Ok(p.iter().map(|x| if top > 0.0 { round3(x / top) } else { 0.0 }).collect())
}

/// Đọc nhanh/chậm mà không đổi cao độ.
pub fn change_tempo(audio: Vec<f32>, sr: usize, factor: f64) -> Result<Vec<f32>> {
    let factor = factor.clamp(C::TEMPO_RANGE.0, C::TEMPO_RANGE.1);
    if (factor - 1.0).abs() < 0.01 || audio.is_empty() {
        return Ok(audio);
    }
    let (rate, filter) = (sr.to_string(), format!("atempo={factor:.4}"));
    let fmt = ["-f", "f32le", "-ar", &rate, "-ac", "1"];
    let args = [&fmt[..], &["-i", "-", "-af", &filter], &fmt[..], &["-"]].concat();
    let data = audio.iter().flat_map(|x| x.to_le_bytes()).collect();
    let raw = run_ffmpeg(&args, Some(data))?;
    Ok(raw.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect())
}

/// Chỗ lặng nhất quanh giây `at`, để mốc phụ đề không rơi vào giữa tiếng.
pub fn quiet_point(audio: &[f32], sr: usize, at: f64) -> f64 {
    let hop = (0.02 * sr as f64) as usize;
    let clip = |t: f64| ((t * sr as f64).max(0.0) as usize).min(audio.len());
    let (a, b) = (clip(at - C::CAPTION_SNAP_S), clip(at + C::CAPTION_SNAP_S));
    let level: Vec<f64> = audio[a..b.max(a)].chunks_exact(hop).map(mean_square).collect();
    if level.len() < 2 {
        return at;
    }
    let quiet = (0..level.len()).min_by(|&x, &y| level[x].total_cmp(&level[y])).unwrap_or(0);
    (a as f64 + (quiet as f64 + 0.5) * hop as f64) / sr as f64
}

/// Ghi dần WAV 16-bit mono ra đĩa để văn bản dài không chiếm RAM.
pub struct WavWriter {
    file: BufWriter<File>,
    sr: usize,
    pub samples: u64,
}

impl WavWriter {
    pub fn create(path: &Path, sr: usize) -> Result<Self> {
        let mut w = Self { file: BufWriter::new(File::create(path)?), sr, samples: 0 };
        w.header()?;
        Ok(w)
    }

    fn header(&mut self) -> Result<()> {
        let size = u32::try_from(self.samples * 2).ok().filter(|s| *s < u32::MAX - 36).context("Âm thanh quá dài cho một file.")?;
        let (rate, f) = (self.sr as u32, &mut self.file);
        f.write_all(b"RIFF")?;
        f.write_all(&(size + 36).to_le_bytes())?;
        f.write_all(b"WAVEfmt \x10\0\0\0\x01\0\x01\0")?;
        f.write_all(&rate.to_le_bytes())?;
        f.write_all(&(rate * 2).to_le_bytes())?;
        f.write_all(b"\x02\0\x10\0data")?;
        f.write_all(&size.to_le_bytes())?;
        Ok(())
    }

    pub fn seconds(&self) -> f64 {
        self.samples as f64 / self.sr as f64
    }

    pub fn write(&mut self, audio: &[f32]) -> Result<()> {
        for x in audio {
            self.file.write_all(&((x.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes())?;
        }
        self.samples += audio.len() as u64;
        Ok(())
    }

    pub fn silence(&mut self, seconds: f64) -> Result<()> {
        let n = (seconds.max(0.0) * self.sr as f64) as u64;
        std::io::copy(&mut std::io::repeat(0).take(n * 2), &mut self.file)?;
        self.samples += n;
        Ok(())
    }

    pub fn finish(mut self) -> Result<()> {
        self.file.seek(SeekFrom::Start(0))?;
        self.header()?;
        self.file.flush()?;
        Ok(())
    }
}

/// Đọc WAV 16-bit mono (do ffmpeg hoặc WavWriter tạo). Trả về (mẫu, tần số mẫu).
pub fn read_wav(path: &Path) -> Result<(Vec<f32>, usize)> {
    let raw = std::fs::read(path)?;
    ensure!(raw.len() >= 12 && raw.starts_with(b"RIFF") && &raw[8..12] == b"WAVE", "Không phải file WAV");
    let (mut at, mut rate) = (12, 0);
    while at + 8 <= raw.len() {
        let size = u32::from_le_bytes(raw[at + 4..at + 8].try_into()?) as usize;
        let body = &raw[at + 8..(at + 8).saturating_add(size).min(raw.len())];
        match &raw[at..at + 4] {
            b"fmt " => {
                ensure!(body.len() >= 16 && body[2] == 1 && body[14] == 16, "WAV phải là 16-bit mono");
                rate = u32::from_le_bytes(body[4..8].try_into()?) as usize;
            }
            b"data" if rate > 0 => {
                return Ok((body.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0).collect(), rate));
            }
            _ => {}
        }
        at = (at + 8).saturating_add(size + size % 2);
    }
    Err(anyhow!("File WAV thiếu dữ liệu"))
}

pub struct Export<'a> {
    pub format: &'a str,
    pub bitrate: i64,
    pub speed: f64,
    pub normalize: bool,
    pub music: Option<PathBuf>,
    pub music_volume: f64,
}

/// WAV thô -> file cuối: đổi tốc độ, cân bằng âm lượng, trộn nhạc nền.
pub fn export(wav: &Path, out: &Path, o: &Export) -> Result<()> {
    let rate = C::SAMPLE_RATE;
    let mut voice: Vec<String> = Vec::new();
    if (o.speed - 1.0).abs() > 1e-3 {
        voice.push(format!("atempo={:.3}", o.speed));
    }
    if o.normalize {
        voice.push(C::LOUDNORM.into());
    }
    voice.push(format!("aresample={rate}"));
    let voice = voice.join(",");
    let mut args: Vec<std::ffi::OsString> = vec!["-i".into(), wav.into()];
    if let Some(music) = &o.music {
        let graph = format!(
            "[0:a]{voice},aformat=channel_layouts=stereo,asplit=2[v][key];\
             [1:a]aresample={rate},aformat=channel_layouts=stereo,volume={:.3}[m];\
             [m][key]sidechaincompress={}[bg];\
             [v][bg]amix=inputs=2:duration=first:normalize=0,alimiter=limit=0.95:level=0[a]", o.music_volume, C::MUSIC_DUCK);
        args.extend(["-stream_loop".into(), "-1".into(), "-i".into(), music.into(),
                     "-filter_complex".into(), graph.into(), "-map".into(), "[a]".into()]);
    } else {
        args.extend(["-af".into(), voice.into(), "-ac".into(), "1".into()]);
    }
    args.extend(["-ar".into(), rate.to_string().into()]);
    args.extend(C::format_args(o.format, o.bitrate).context("Định dạng không hỗ trợ")?.into_iter().map(Into::into));
    args.push(out.into());
    run_ffmpeg(&args, None).map(|_| ())
}
