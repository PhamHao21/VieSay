//! Chạy mô hình VieNeu-TTS v3 Turbo bằng ONNX Runtime.
//! Chuyển từ `vieneu/_v3_turbo_engine/onnx_runtime_lite.py` (Apache-2.0).
use super::{chunk, dsp};
use crate::config as C;
use anyhow::{anyhow, bail, ensure, Context, Result};
use ort::session::{Session, SessionInputValue};
use ort::value::{DynValue, Tensor};
use rustfft::num_complex::Complex;
use serde::Deserialize;
use std::collections::{HashMap, VecDeque};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// Giọng: vector đặc trưng + mã âm thanh mẫu (mỗi khung `n_vq` mã).
#[derive(Clone, Default)]
pub struct Voice {
    pub speaker_emb: Vec<f32>,
    pub codes: Option<Vec<Vec<i64>>>,
}

pub struct Paths {
    pub graphs: PathBuf,
    pub codec: PathBuf,
}

pub struct Sampling {
    pub temperature: f32,
}

#[derive(Deserialize)]
struct ModelConfig {
    n_vq: usize,
    hidden_size: usize,
    num_hidden_layers: usize,
    local_num_hidden_layers: usize,
    local_num_attention_heads: usize,
    audio_pad_token_id: i64,
    text_prompt_start_token_id: i64,
    text_prompt_end_token_id: i64,
    speech_generation_start_token_id: i64,
    speech_generation_end_token_id: i64,
    audio_ref_slot_token_id: i64,
    default_style_token_id: i64,
}

// ---------- ONNX Runtime ----------
pub fn runtime(dll: &Path) -> Result<&'static ort::environment::Environment> {
    static ENV: OnceLock<std::result::Result<ort::environment::Environment, String>> = OnceLock::new();
    ENV.get_or_init(|| {
        ort::init_from(dll).map_err(|e| format!("Không mở được {}: {e}", dll.display()))?
            .with_name(C::APP_NAME).with_telemetry(false).build().map_err(|e| e.to_string())
    }).as_ref().map_err(|e| anyhow!("{e}"))
}

fn threads() -> usize {
    (std::thread::available_parallelism().map_or(8, |n| n.get()) / 2).clamp(1, 8)
}

pub fn open(path: &Path) -> Result<Session> {
    let env = runtime(&crate::config::app_dir().join("onnxruntime.dll"))?;
    let build = || -> std::result::Result<Session, Box<dyn std::error::Error>> {
        Ok(Session::builder(env)?.with_intra_threads(threads())?.with_inter_threads(1)?
            .with_intra_op_spinning(false)?.commit_from_file(path)?)
    };
    build().map_err(|e| anyhow!("Không mở được mô hình {}: {e}", path.display()))
}

type Feed<'v> = Vec<(String, SessionInputValue<'v>)>;

fn tensor_f32(shape: &[usize], data: Vec<f32>) -> Result<DynValue> {
    Ok(Tensor::from_array((shape.to_vec(), data))?.into_dyn())
}
fn tensor_i64(shape: &[usize], data: Vec<i64>) -> Result<DynValue> {
    Ok(Tensor::from_array((shape.to_vec(), data))?.into_dyn())
}
fn tensor_i32(shape: &[usize], data: Vec<i32>) -> Result<DynValue> {
    Ok(Tensor::from_array((shape.to_vec(), data))?.into_dyn())
}
fn take(out: &mut ort::session::SessionOutputs, name: &str) -> Result<DynValue> {
    out.remove(name).with_context(|| format!("Mô hình thiếu đầu ra {name}"))
}
/// Hàng cuối cùng (trên trục áp chót) của tensor.
fn last_row(v: &DynValue, width: usize) -> Result<Vec<f32>> {
    let (_, data) = v.try_extract_tensor::<f32>()?;
    Ok(data[data.len() - width..].to_vec())
}

// ---------- đọc .npz ----------
fn read_npz(path: &Path) -> Result<HashMap<String, Vec<f32>>> {
    let mut zip = zip::ZipArchive::new(std::io::BufReader::new(std::fs::File::open(path)?))?;
    let mut out = HashMap::new();
    for i in 0..zip.len() {
        let mut f = zip.by_index(i)?;
        let name = f.name()?.trim_end_matches(".npy").to_string();
        let mut raw = Vec::with_capacity(f.size() as usize);
        f.read_to_end(&mut raw)?;
        ensure!(raw.len() > 12 && raw.starts_with(b"\x93NUMPY"), "{name}: không phải dữ liệu numpy");
        let start = if raw[6] == 1 {
            10 + u16::from_le_bytes([raw[8], raw[9]]) as usize
        } else {
            12 + u32::from_le_bytes([raw[8], raw[9], raw[10], raw[11]]) as usize
        };
        let head = String::from_utf8_lossy(raw.get(..start).context("dữ liệu numpy bị cụt")?).into_owned();
        ensure!(head.contains("'<f4'") && head.contains("'fortran_order': False"), "{name}: kiểu dữ liệu lạ");
        out.insert(name, raw[start..].chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect());
    }
    Ok(out)
}

// ---------- đại số nhỏ ----------
fn dot(a: &[f32], b: &[f32]) -> f32 {
    let mut acc = [0f32; 16];
    let (ca, cb) = (a.chunks_exact(16), b.chunks_exact(16));
    let tail: f32 = ca.remainder().iter().zip(cb.remainder()).map(|(x, y)| x * y).sum();
    for (x, y) in ca.zip(cb) {
        for i in 0..16 {
            acc[i] += x[i] * y[i];
        }
    }
    acc.iter().sum::<f32>() + tail
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn scores_avx2(v: &[f32], table: &[f32]) -> Vec<f32> {
    use std::arch::x86_64::*;
    table.chunks_exact(v.len()).map(|row| {
        let (mut a, mut b) = (_mm256_setzero_ps(), _mm256_setzero_ps());
        let blocks = v.len() / 16;
        for i in 0..blocks {
            let (p, q) = (v.as_ptr().add(i * 16), row.as_ptr().add(i * 16));
            a = _mm256_fmadd_ps(_mm256_loadu_ps(p), _mm256_loadu_ps(q), a);
            b = _mm256_fmadd_ps(_mm256_loadu_ps(p.add(8)), _mm256_loadu_ps(q.add(8)), b);
        }
        let mut lanes = [0f32; 8];
        _mm256_storeu_ps(lanes.as_mut_ptr(), _mm256_add_ps(a, b));
        lanes.iter().sum::<f32>() + dot(&v[blocks * 16..], &row[blocks * 16..])
    }).collect()
}

/// v · từng hàng của bảng.
fn scores(v: &[f32], table: &[f32]) -> Vec<f32> {
    #[cfg(target_arch = "x86_64")]
    if is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma") {
        // SAFETY: vừa kiểm CPU có đủ lệnh; mọi truy cập nằm trong độ dài của v và row (bằng nhau).
        return unsafe { scores_avx2(v, table) };
    }
    table.chunks_exact(v.len()).map(|row| dot(v, row)).collect()
}

fn argmax(x: &[f32]) -> usize {
    x.iter().enumerate().fold((0, f32::NEG_INFINITY), |b, (i, &v)| if v > b.1 { (i, v) } else { b }).0
}

/// Các mã đã dùng trong cửa sổ gần nhất của một kênh.
#[derive(Clone, Default)]
struct History(VecDeque<usize>);

impl History {
    fn add(&mut self, code: usize) {
        self.0.push_back(code);
        if self.0.len() > C::REPETITION_WINDOW {
            self.0.pop_front();
        }
    }
}

fn sample(mut logits: Vec<f32>, temperature: f32, history: &History) -> usize {
    let mut seen: Vec<usize> = history.0.iter().copied().collect();
    seen.sort_unstable();
    seen.dedup();
    for i in seen {
        let v = &mut logits[i];
        *v = if *v < 0.0 { *v * C::REPETITION_PENALTY } else { *v / C::REPETITION_PENALTY };
    }
    if temperature <= 0.0 {
        return argmax(&logits);
    }
    let mut order: Vec<usize> = (0..logits.len()).collect();
    let by_score = |a: &usize, b: &usize| logits[*b].total_cmp(&logits[*a]);
    let k = C::TOP_K.min(order.len());
    if k < order.len() {
        order.select_nth_unstable_by(k - 1, by_score);
        order.truncate(k);
    }
    order.sort_unstable_by(by_score);
    let top = logits[order[0]];
    let mut p: Vec<f32> = order.iter().map(|&i| ((logits[i] - top) / temperature).exp()).collect();
    let sum: f32 = p.iter().sum();
    // Giữ nhóm mã có tổng xác suất vừa vượt TOP_P.
    let mut before = 0.0;
    for x in p.iter_mut() {
        *x /= sum;
        let keep = before < C::TOP_P;
        before += *x;
        if !keep {
            *x = 0.0;
        }
    }
    let mut left = rand::random::<f32>() * p.iter().sum::<f32>();
    for (i, x) in p.iter().enumerate() {
        left -= x;
        if left < 0.0 {
            return order[i];
        }
    }
    order[p.iter().rposition(|&x| x > 0.0).unwrap_or(0)]
}

// ---------- bộ giải mã âm thanh ----------
struct CodecStep {
    session: Session,
    /// (tên vào, tên ra, hình dạng, giá trị đầu, là số thực)
    state: Vec<(String, String, Vec<usize>, i32, bool)>,
}

impl CodecStep {
    fn open(dir: &Path) -> Result<Self> {
        let meta: serde_json::Value = serde_json::from_slice(&std::fs::read(dir.join("codec_browser_onnx_meta.json"))?)?;
        let spec = &meta["streaming_decode"];
        let text = |v: &serde_json::Value, k: &str| v[k].as_str().map(String::from).with_context(|| format!("thiếu {k}"));
        let shape = |v: &serde_json::Value, k: &str| -> Result<Vec<usize>> { Ok(serde_json::from_value(v[k].clone())?) };
        let mut state = Vec::new();
        for t in spec["transformer_offsets"].as_array().context("thiếu transformer_offsets")? {
            state.push((text(t, "input_name")?, text(t, "output_name")?, shape(t, "shape")?, 0, false));
        }
        for a in spec["attention_caches"].as_array().context("thiếu attention_caches")? {
            for (name, dims, init, float) in [("offset", "offset_shape", 0, false), ("cached_keys", "cache_shape", 0, true),
                                              ("cached_values", "cache_shape", 0, true), ("cached_positions", "positions_shape", -1, false)] {
                state.push((text(a, &format!("{name}_input_name"))?, text(a, &format!("{name}_output_name"))?,
                            shape(a, dims)?, init, float));
            }
        }
        Ok(Self { session: open(&dir.join("moss_audio_tokenizer_decode_step.onnx"))?, state })
    }

    fn decode(&mut self, frames: &[Vec<i64>]) -> Result<Vec<f32>> {
        let mut state: Vec<DynValue> = self.state.iter().map(|(_, _, shape, init, float)| {
            let n = shape.iter().product();
            if *float { tensor_f32(shape, vec![*init as f32; n]) } else { tensor_i32(shape, vec![*init; n]) }
        }).collect::<Result<_>>()?;
        let mut wav = Vec::with_capacity(frames.len() * C::CODEC_SAMPLES_PER_FRAME);
        for part in frames.chunks(C::DECODE_WINDOW) {
            let codes: Vec<i32> = part.iter().flatten().map(|&c| c as i32).collect();
            let mut feed: Feed = vec![
                ("audio_codes".into(), tensor_i32(&[1, part.len(), part[0].len()], codes)?.into()),
                ("audio_code_lengths".into(), tensor_i32(&[1], vec![part.len() as i32])?.into()),
            ];
            feed.extend(self.state.iter().zip(state.drain(..)).map(|(s, v)| (s.0.clone(), v.into())));
            let mut out = self.session.run(feed)?;
            for s in &self.state {
                state.push(take(&mut out, &s.1)?);
            }
            let (audio, lens) = (take(&mut out, "audio")?, take(&mut out, "audio_lengths")?);
            let n = lens.try_extract_tensor::<i32>()?.1[0] as usize;
            let (shape, data) = audio.try_extract_tensor::<f32>()?;
            let (channels, len) = (shape[1] as usize, shape[2] as usize);
            wav.extend((0..n.min(len)).map(|i| (0..channels).map(|c| data[c * len + i]).sum::<f32>() / channels as f32));
        }
        Ok(wav)
    }
}

// ---------- mô hình ----------
pub struct Model {
    cfg: ModelConfig,
    text_emb: Vec<f32>,
    audio_emb: Vec<Vec<f32>>,
    xvec: [Vec<f32>; 5],
    tokenizer: tokenizers::Tokenizer,
    prefill: Session,
    decode: Session,
    acoustic: Session,
    codec: CodecStep,
}

impl Model {
    pub fn load(paths: &Paths) -> Result<Self> {
        let dir = &paths.graphs;
        let cfg: ModelConfig = serde_json::from_slice(&std::fs::read(dir.join("config.json"))?).context("config.json của mô hình")?;
        let mut z = read_npz(&dir.join("vieneu_v3_heads.npz"))?;
        let mut get = |k: &str| z.remove(k).with_context(|| format!("vieneu_v3_heads.npz thiếu {k}"));
        let audio = get("audio_emb")?;
        let xvec = [get("xvec_w")?, get("xvec_b")?, get("xvec_ln_w")?, get("xvec_ln_b")?, get("xvec_ln_eps")?];
        let text_emb = get("text_emb")?;
        ensure!(audio.len() % cfg.n_vq == 0 && text_emb.len() % cfg.hidden_size == 0, "Trọng số không khớp cấu hình");
        let audio_emb = audio.chunks_exact(audio.len() / cfg.n_vq).map(<[f32]>::to_vec).collect();
        Ok(Self {
            tokenizer: tokenizers::Tokenizer::from_file(dir.join("tokenizer.json")).map_err(|e| anyhow!("tokenizer.json: {e}"))?,
            prefill: open(&dir.join("vieneu_prefill.onnx"))?,
            decode: open(&dir.join("vieneu_decode_step.onnx"))?,
            acoustic: open(&dir.join("vieneu_acoustic_cached.onnx"))?,
            codec: CodecStep::open(&paths.codec)?,
            cfg, text_emb, audio_emb, xvec,
        })
    }

    pub fn tokens(&self, phonemes: &str) -> Result<Vec<i64>> {
        let enc = self.tokenizer.encode(phonemes, false).map_err(|e| anyhow!("Tách âm vị lỗi: {e}"))?;
        Ok(enc.get_ids().iter().map(|&i| i as i64).collect())
    }

    /// Vector giọng 192 chiều -> vector neo cộng vào mọi vị trí.
    pub fn anchor(&self, emb: &[f32]) -> Result<Vec<f32>> {
        let [w, b, ln_w, ln_b, eps] = &self.xvec;
        ensure!(emb.len() * self.cfg.hidden_size == w.len() && emb.iter().any(|&x| x != 0.0), "Dữ liệu giọng không hợp lệ");
        let v: Vec<f32> = w.chunks_exact(emb.len()).zip(b).map(|(row, b)| dot(row, emb) + b).collect();
        let mean = v.iter().sum::<f32>() / v.len() as f32;
        let var = v.iter().map(|x| (x - mean).powi(2)).sum::<f32>() / v.len() as f32;
        let scale = (var + eps[0]).sqrt();
        Ok(v.iter().zip(ln_w).zip(ln_b).map(|((x, w), b)| (x - mean) / scale * w + b).collect())
    }

    /// Bảng đầu vào: mỗi hàng = [token chữ, 16 mã âm thanh].
    pub fn rows(&self, phonemes: &str, codes: Option<&[Vec<i64>]>) -> Result<Vec<Vec<i64>>> {
        let c = &self.cfg;
        let row = |id: i64| {
            let mut r = vec![c.audio_pad_token_id; c.n_vq + 1];
            r[0] = id;
            r
        };
        let mut rows = vec![row(c.default_style_token_id), row(c.text_prompt_start_token_id)];
        rows.extend(self.tokens(phonemes)?.into_iter().map(row));
        rows.push(row(c.text_prompt_end_token_id));
        for frame in codes.unwrap_or_default() {
            ensure!(frame.len() == c.n_vq, "Mã giọng mẫu không hợp lệ");
            let mut r = row(c.audio_ref_slot_token_id);
            r[1..].copy_from_slice(frame);
            rows.push(r);
        }
        Ok(rows)
    }

    pub fn embed(&self, rows: &[Vec<i64>], anchor: &[f32]) -> Result<Vec<f32>> {
        let h = self.cfg.hidden_size;
        let pick = |table: &[f32], id: i64| -> Result<std::ops::Range<usize>> {
            let a = usize::try_from(id).ok().map(|i| i * h).filter(|a| a + h <= table.len()).context("Mã ngoài phạm vi")?;
            Ok(a..a + h)
        };
        let mut out = Vec::with_capacity(rows.len() * h);
        for r in rows {
            let mut e = self.text_emb[pick(&self.text_emb, r[0])?].to_vec();
            for (table, &id) in self.audio_emb.iter().zip(&r[1..]) {
                if id != self.cfg.audio_pad_token_id {
                    let range = pick(table, id)?;
                    e.iter_mut().zip(&table[range]).for_each(|(x, y)| *x += y);
                }
            }
            out.extend(e.iter().zip(anchor).map(|(x, y)| x + y));
        }
        Ok(out)
    }

    /// Sinh 16 mã của một khung. Trả về (mã, đã hết câu chưa).
    fn frame(&mut self, cond: &[f32], s: &Sampling, hist: &mut [History]) -> Result<(Vec<i64>, bool)> {
        let (h, layers) = (self.cfg.hidden_size, self.cfg.local_num_hidden_layers);
        let heads = self.cfg.local_num_attention_heads;
        let empty = [1, heads, 0, h / heads];
        let start = self.cfg.speech_generation_start_token_id as usize;
        let mut tok = cond.to_vec();
        tok.extend_from_slice(&self.text_emb[start * h..(start + 1) * h]);
        let mut past: Vec<DynValue> = (0..2 * layers).map(|_| tensor_f32(&empty, vec![])).collect::<Result<_>>()?;
        let mut positions = vec![0i64, 1];
        let mut codes: Vec<i64> = Vec::with_capacity(self.cfg.n_vq);
        let mut eos = false;
        for ch in 0..self.cfg.n_vq {
            let n = positions.len();
            let mut feed: Feed = vec![("token_emb".into(), tensor_f32(&[1, n, h], std::mem::take(&mut tok))?.into()),
                                      ("position_ids".into(), tensor_i64(&[1, n], positions)?.into())];
            for (i, v) in past.drain(..).enumerate() {
                feed.push((format!("past_{}_{}", if i < layers { "k" } else { "v" }, i % layers), v.into()));
            }
            let mut out = self.acoustic.run(feed)?;
            for i in 0..2 * layers {
                past.push(take(&mut out, &format!("present_{}_{}", if i < layers { "k" } else { "v" }, i % layers))?);
            }
            let hidden = take(&mut out, "hidden")?;
            if ch == 0 {
                let (_, data) = hidden.try_extract_tensor::<f32>()?;
                eos = argmax(&scores(&data[..h], &self.text_emb)) as i64 == self.cfg.speech_generation_end_token_id;
            }
            let code = sample(scores(&last_row(&hidden, h)?, &self.audio_emb[ch]), s.temperature, &hist[ch]);
            hist[ch].add(code);
            codes.push(code as i64);
            tok = self.audio_emb[ch][code * h..(code + 1) * h].to_vec();
            positions = vec![ch as i64 + 2];
        }
        Ok((codes, eos))
    }

    /// Sinh các khung cho một câu. `on_frame` được gọi trước mỗi khung và có thể dừng việc bằng cách trả lỗi.
    pub fn generate(&mut self, prompt: &[f32], anchor: &[f32], max_frames: usize, s: &Sampling,
                    on_frame: &mut dyn FnMut() -> Result<()>) -> Result<Vec<Vec<i64>>> {
        let (h, layers) = (self.cfg.hidden_size, self.cfg.num_hidden_layers);
        let len = prompt.len() / h;
        let names: Vec<(String, String)> = (0..2 * layers).map(|i| {
            let kind = if i < layers { "k" } else { "v" };
            (format!("past_{kind}_{}", i % layers), format!("present_{kind}_{}", i % layers))
        }).collect();
        let feed: Feed = vec![("inputs_embeds".into(), tensor_f32(&[1, len, h], prompt.to_vec())?.into())];
        let mut out = self.prefill.run(feed)?;
        let mut past = names.iter().map(|n| take(&mut out, &n.1)).collect::<Result<Vec<_>>>()?;
        let mut cond = last_row(&take(&mut out, "hidden")?, h)?;
        drop(out);
        let mut hist = vec![History::default(); self.cfg.n_vq];
        let mut frames = Vec::new();
        for t in 0..max_frames {
            on_frame()?;
            let (codes, eos) = self.frame(&cond, s, &mut hist)?;
            let mut row = vec![self.cfg.speech_generation_start_token_id];
            row.extend(&codes);
            frames.push(codes);
            if eos || t + 1 == max_frames {
                break;
            }
            let emb = self.embed(&[row], anchor)?;
            let mut feed: Feed = vec![("inputs_embeds".into(), tensor_f32(&[1, 1, h], emb)?.into()),
                                      ("position_ids".into(), tensor_i64(&[1, 1], vec![(len + t) as i64])?.into())];
            feed.extend(names.iter().zip(past.drain(..)).map(|(n, v)| (n.0.clone(), v.into())));
            let mut out = self.decode.run(feed)?;
            for n in &names {
                past.push(take(&mut out, &n.1)?);
            }
            cond = last_row(&take(&mut out, "hidden")?, h)?;
        }
        Ok(frames)
    }

    pub fn to_wav(&mut self, frames: &[Vec<i64>]) -> Result<Vec<f32>> {
        self.codec.decode(frames)
    }

    /// Đọc một câu đã có âm vị. Câu rất ngắn bị đọc thừa thì sinh lại và giữ bản tốt nhất.
    pub fn speak(&mut self, phonemes: &str, voice: &Voice, s: &Sampling,
                 on_frame: &mut dyn FnMut() -> Result<()>) -> Result<Vec<f32>> {
        let cap = C::MAX_NEW_FRAMES.min(chunk::max_expected_frames(phonemes));
        let anchor = self.anchor(&voice.speaker_emb)?;
        let prompt = self.embed(&self.rows(phonemes, voice.codes.as_deref())?, &anchor)?;
        let mut best: Option<(Vec<f32>, chunk::Babble)> = None;
        for _ in 0..=C::BABBLE_MAX_RETRIES {
            let frames = self.generate(&prompt, &anchor, cap, s, on_frame)?;
            let wav = self.to_wav(&frames)?;
            let check = chunk::check_babble(&wav, C::SAMPLE_RATE, phonemes, cap, frames.len());
            if best.as_ref().is_none_or(|b| check.better_than(&b.1)) {
                best = Some((wav, check));
            }
            if best.as_ref().is_some_and(|b| !b.1.suspect) {
                break;
            }
        }
        Ok(best.map(|b| b.0).unwrap_or_default())
    }
}

// ---------- nhân bản giọng ----------
/// Khử ồn. Đầu vào và đầu ra đều ở 44,1 kHz.
pub fn denoise(session: &mut Session, wav: &[f32]) -> Result<Vec<f32>> {
    const TAIL: usize = 441;
    let peak = wav.iter().fold(1e-7f64, |m, &x| m.max(x.abs() as f64));
    let mut x: Vec<f64> = wav.iter().map(|&v| v as f64 / peak).collect();
    x.resize(wav.len() + TAIL, 0.0);
    let scale = x.iter().fold(0.0f64, |m, v| m.max(v.abs())) + 1e-7;
    x.iter_mut().for_each(|v| *v /= scale);
    let (spec, frames) = dsp::stft(&x);
    if frames == 0 {
        bail!("Đoạn mẫu quá ngắn.");
    }
    let shape = [1, dsp::N_BINS, frames];
    let part = |f: &dyn Fn(&Complex<f64>) -> f64| tensor_f32(&shape, spec.iter().map(|c| f(c) as f32).collect());
    let feed: Feed = vec![("mag".into(), part(&|c| c.norm())?.into()),
                          ("cos".into(), part(&|c| c.arg().cos())?.into()),
                          ("sin".into(), part(&|c| c.arg().sin())?.into())];
    let out = session.run(feed)?;
    let get = |k: &str| -> Result<&[f32]> { Ok(out.get(k).with_context(|| format!("thiếu {k}"))?.try_extract_tensor::<f32>()?.1) };
    let (mag, cos, sin) = (get("sep_mag")?, get("sep_cos")?, get("sep_sin")?);
    let clean: Vec<Complex<f64>> = (0..mag.len()).map(|i| {
        Complex::new(cos[i] as f64, sin[i] as f64) * mag[i] as f64
    }).collect();
    let y = dsp::istft(&clean, frames, x.len());
    Ok(y[..wav.len()].iter().map(|&v| (v * peak) as f32).collect())
}

pub fn speaker_embedding(session: &mut Session, wav: &[f32], sr: usize) -> Result<Vec<f32>> {
    let (feat, frames) = dsp::fbank(&dsp::resample(wav, sr, dsp::FBANK_RATE));
    ensure!(frames > 0, "Đoạn mẫu quá ngắn.");
    let feed: Feed = vec![("input".into(), tensor_f32(&[1, frames, dsp::N_MELS], feat)?.into())];
    let out = session.run(feed)?;
    Ok(out[0].try_extract_tensor::<f32>()?.1.to_vec())
}

pub fn encode_reference(session: &mut Session, wav: &[f32], sr: usize) -> Result<Vec<Vec<i64>>> {
    let mut x = dsp::resample(wav, sr, C::SAMPLE_RATE);
    let frames = x.len().div_ceil(C::CODEC_SAMPLES_PER_FRAME);      // đệm cho tròn khung để đuôi không thành tiếng lạ
    x.resize(frames * C::CODEC_SAMPLES_PER_FRAME, 0.0);
    let n = x.len();
    let stereo = [x.as_slice(), x.as_slice()].concat();
    let feed: Feed = vec![("waveform".into(), tensor_f32(&[1, 2, n], stereo)?.into()),
                          ("input_lengths".into(), tensor_i32(&[1], vec![n as i32])?.into())];
    let out = session.run(feed)?;
    let codes = out.get("audio_codes").context("thiếu audio_codes")?;
    let width = *codes.shape().last().context("audio_codes rỗng")? as usize;
    let flat: Vec<i64> = match codes.try_extract_tensor::<i64>() {
        Ok((_, d)) => d.to_vec(),
        Err(_) => codes.try_extract_tensor::<i32>()?.1.iter().map(|&v| v as i64).collect(),
    };
    Ok(flat.chunks_exact(width).take(frames).map(<[i64]>::to_vec).collect())
}
