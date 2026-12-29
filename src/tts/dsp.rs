//! Xử lý tín hiệu cho phần nhân bản giọng: đổi tần số mẫu, STFT, đặc trưng fbank kiểu Kaldi, cắt lặng.
use rustfft::{num_complex::Complex, FftPlanner};
use std::f64::consts::PI;

// ---------- đổi tần số mẫu ----------
fn bessel_i0(x: f64) -> f64 {
    let (mut sum, mut term, mut k) = (1.0, 1.0, 1.0);
    while term > 1e-12 * sum {
        term *= (x / (2.0 * k)).powi(2);
        sum += term;
        k += 1.0;
    }
    sum
}

fn gcd(a: usize, b: usize) -> usize {
    if b == 0 { a } else { gcd(b, a % b) }
}

/// Đổi tần số mẫu bằng bộ lọc sinc có cửa sổ Kaiser (chặn ~120 dB, giữ tới 91% dải tần).
pub fn resample(x: &[f32], from: usize, to: usize) -> Vec<f32> {
    if from == to || x.is_empty() {
        return x.to_vec();
    }
    const STOP_DB: f64 = 120.0;
    const PASS: f64 = 0.913;
    let g = gcd(from, to);
    let (up, down) = (to / g, from / g);
    let nyquist = from.min(to) as f64 / 2.0 / from as f64; // tính theo tần số vào
    let cutoff = nyquist * (1.0 + PASS) / 2.0;
    let width = 2.0 * PI * nyquist * (1.0 - PASS);
    let half = ((STOP_DB - 8.0) / (2.285 * width) / 2.0).ceil();
    let beta = 0.1102 * (STOP_DB - 8.7);
    let taps = 2 * half as usize;
    let norm = bessel_i0(beta);
    // Mỗi pha là một bộ hệ số cho phần lẻ phase/up của vị trí đầu ra.
    let table: Vec<f64> = (0..up).flat_map(|phase| {
        let frac = phase as f64 / up as f64;
        (0..taps).map(move |k| {
            let t = frac + half - 1.0 - k as f64;
            let r = t / half;
            if r.abs() >= 1.0 {
                return 0.0;
            }
            let a = 2.0 * cutoff * t;
            let sinc = if a.abs() < 1e-12 { 1.0 } else { (PI * a).sin() / (PI * a) };
            2.0 * cutoff * sinc * bessel_i0(beta * (1.0 - r * r).sqrt()) / norm
        })
    }).collect();
    let n_out = (x.len() as f64 * to as f64 / from as f64).round() as usize;
    (0..n_out).map(|n| {
        let pos = n * down;
        let (base, phase) = ((pos / up) as i64, pos % up);
        let first = base - half as i64 + 1;
        let coef = &table[phase * taps..(phase + 1) * taps];
        let skip = (-first).max(0) as usize;
        let end = (x.len() as i64 - first).clamp(0, taps as i64) as usize;
        let mut sum = 0.0;
        for k in skip..end.max(skip) {
            sum += coef[k] * x[(first + k as i64) as usize] as f64;
        }
        sum as f32
    }).collect()
}

// ---------- STFT của bộ khử ồn ----------
pub const DENOISE_RATE: usize = 44_100;
const N_FFT: usize = 1680;
const HOP: usize = 420;
pub const N_BINS: usize = N_FFT / 2 + 1;

fn hann() -> Vec<f64> {
    (0..N_FFT).map(|i| 0.5 - 0.5 * (2.0 * PI * i as f64 / N_FFT as f64).cos()).collect()
}

/// Phổ dạng [tần số][khung] trải phẳng; bỏ khung cuối giống bản huấn luyện.
pub fn stft(x: &[f64]) -> (Vec<Complex<f64>>, usize) {
    let (pad, n) = (N_FFT / 2, x.len());
    let mirror = |i: i64| -> f64 {
        let period = 2 * (n as i64 - 1);
        let k = i.rem_euclid(period.max(1));
        x[(if k < n as i64 { k } else { period - k }) as usize]
    };
    let frames = n / HOP; // = số khung đủ trừ khung cuối
    let (win, fft) = (hann(), FftPlanner::new().plan_fft_forward(N_FFT));
    let mut out = vec![Complex::default(); N_BINS * frames];
    let mut buf = vec![Complex::default(); N_FFT];
    for t in 0..frames {
        let start = (t * HOP) as i64 - pad as i64;
        for (i, b) in buf.iter_mut().enumerate() {
            *b = Complex::new(mirror(start + i as i64) * win[i], 0.0);
        }
        fft.process(&mut buf);
        for f in 0..N_BINS {
            out[f * frames + t] = buf[f];
        }
    }
    (out, frames)
}

pub fn istft(spec: &[Complex<f64>], frames: usize, out_len: usize) -> Vec<f64> {
    let (pad, total) = (N_FFT / 2, frames + 1); // lặp lại khung cuối
    let (win, fft) = (hann(), FftPlanner::new().plan_fft_inverse(N_FFT));
    let size = N_FFT + HOP * (total - 1);
    let (mut out, mut weight) = (vec![0.0; size], vec![0.0; size]);
    let mut buf = vec![Complex::default(); N_FFT];
    for t in 0..total {
        for f in 0..N_BINS {
            buf[f] = spec[f * frames + t.min(frames - 1)];
        }
        buf[0].im = 0.0;
        buf[N_FFT / 2].im = 0.0;
        for f in 1..N_FFT / 2 {
            buf[N_FFT - f] = buf[f].conj();
        }
        fft.process(&mut buf);
        for i in 0..N_FFT {
            out[t * HOP + i] += buf[i].re / N_FFT as f64 * win[i];
            weight[t * HOP + i] += win[i] * win[i];
        }
    }
    let mut y: Vec<f64> = (pad..size - pad).map(|i| out[i] / weight[i].max(1e-11)).collect();
    y.resize(out_len, 0.0);
    y
}

// ---------- fbank kiểu Kaldi ----------
pub const FBANK_RATE: usize = 16_000;
pub const N_MELS: usize = 80;

/// log-mel 80 chiều (cửa sổ povey 25 ms, bước 10 ms), đã trừ trung bình. Trả về (đặc trưng, số khung).
pub fn fbank(wav: &[f32]) -> (Vec<f32>, usize) {
    const LEN: usize = FBANK_RATE / 40;
    const SHIFT: usize = FBANK_RATE / 100;
    const FFT: usize = 512;
    const LOW_HZ: f64 = 20.0;
    if wav.len() < LEN {
        return (Vec::new(), 0);
    }
    let mel = |f: f64| 1127.0 * (1.0 + f / 700.0).ln();
    let (low, high) = (mel(LOW_HZ), mel(FBANK_RATE as f64 / 2.0));
    let step = (high - low) / (N_MELS + 1) as f64;
    let bank: Vec<Vec<(usize, f64)>> = (0..N_MELS).map(|b| {
        let (left, center) = (low + b as f64 * step, low + (b + 1) as f64 * step);
        let right = center + step;
        (0..FFT / 2).filter_map(|i| {
            let m = mel(FBANK_RATE as f64 / FFT as f64 * i as f64);
            (m > left && m < right).then_some((i, if m <= center { (m - left) / step } else { (right - m) / step }))
        }).collect()
    }).collect();
    let win: Vec<f64> = (0..LEN).map(|i| (0.5 - 0.5 * (2.0 * PI * i as f64 / (LEN - 1) as f64).cos()).powf(0.85)).collect();
    let fft = FftPlanner::new().plan_fft_forward(FFT);
    let frames = 1 + (wav.len() - LEN) / SHIFT;
    let mut out = Vec::with_capacity(frames * N_MELS);
    let mut buf = vec![Complex::default(); FFT];
    for t in 0..frames {
        let x = &wav[t * SHIFT..t * SHIFT + LEN];
        let mean = x.iter().map(|&v| v as f64).sum::<f64>() / LEN as f64;
        buf.fill(Complex::default());
        for i in 0..LEN {
            let prev = x[i.max(1) - 1] as f64 - mean;
            buf[i].re = ((x[i] as f64 - mean) - 0.97 * prev) * win[i];
        }
        fft.process(&mut buf);
        out.extend(bank.iter().map(|b| {
            let e: f64 = b.iter().map(|&(i, w)| w * buf[i].norm_sqr()).sum();
            e.max(f32::EPSILON as f64).ln() as f32
        }));
    }
    for m in 0..N_MELS {
        let mean = (0..frames).map(|t| out[t * N_MELS + m] as f64).sum::<f64>() / frames as f64;
        for t in 0..frames {
            out[t * N_MELS + m] -= mean as f32;
        }
    }
    (out, frames)
}

// ---------- cắt lặng hai đầu ----------
/// Bỏ phần đầu/cuối nhỏ hơn đỉnh `top_db` dB (cách tính giống librosa.effects.trim).
pub fn trim(wav: &[f32], top_db: f64) -> &[f32] {
    const FRAME: usize = 2048;
    const HOP: usize = 512;
    let rms: Vec<f64> = (0..=wav.len() / HOP).map(|t| {
        let a = (t * HOP).saturating_sub(FRAME / 2);
        let b = (t * HOP + FRAME / 2).min(wav.len());
        (wav[a..b].iter().map(|&x| (x as f64).powi(2)).sum::<f64>() / FRAME as f64).sqrt().max(1e-5)
    }).collect();
    let limit = rms.iter().cloned().fold(0.0, f64::max) * 10f64.powf(-top_db / 20.0);
    match (rms.iter().position(|&r| r > limit), rms.iter().rposition(|&r| r > limit)) {
        (Some(a), Some(b)) => &wav[a * HOP..((b + 1) * HOP).min(wav.len())],
        _ => &wav[..0],
    }
}
