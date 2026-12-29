//! Tạo câu nghe thử cho giọng có sẵn còn thiếu (ui/samples). Chạy lại khi mô hình thêm giọng mới:
//! cargo run --release --example make_samples
use viesay::engine::{builtin_voices, Engine, Request, Speech};
use viesay::{audio, config as C};

fn main() -> anyhow::Result<()> {
    const BITRATE: i64 = 96;
    let engine = Engine::default();
    engine.load("fp32", &Default::default())?;
    let temperature = C::default_settings()["temperature"].as_f64().unwrap_or(0.6) as f32;
    for voice in builtin_voices().iter().filter_map(|v| v["id"].as_str()) {
        let target = C::ui_dir().join("samples").join(format!("{voice}.mp3"));
        if target.exists() {
            continue;
        }
        let text = C::SAMPLE_TEXT.replace("{name}", voice);
        let req = Request { text: &text, voice, temperature, overrides: &[], math: false };
        let clip = engine.speak(&req, &mut |_| {}, &|| false)?;
        let tmp = tempfile::tempdir()?;
        let wav = tmp.path().join("a.wav");
        let mut out = audio::WavWriter::create(&wav, C::SAMPLE_RATE)?;
        out.write(&audio::compress_silence(clip, C::SAMPLE_RATE).0)?;
        out.finish()?;
        let o = audio::Export { format: "mp3", bitrate: BITRATE, speed: 1.0, normalize: true, music: None, music_volume: 0.0 };
        audio::export(&wav, &target, &o)?;
        println!("{voice}");
    }
    Ok(())
}
