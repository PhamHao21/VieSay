//! Kết quả phải giống bản Python của VieNeu-TTS 3.9.2 (ghi sẵn trong tests/data/python.json).
//! Hai bài cuối cần mô hình đã tải về máy: cargo test --release -- --ignored
use serde_json::{json, Value};
use viesay::config as C;
use viesay::tts::{chunk, model, phonemize};
use viesay::{audio, engine, hub};

fn data() -> Value {
    serde_json::from_str(include_str!("data/python.json")).unwrap()
}

fn cosine(a: &[f32], b: &[f32]) -> f64 {
    assert_eq!(a.len(), b.len());
    let dot = |x: &[f32], y: &[f32]| x.iter().zip(y).map(|(a, b)| *a as f64 * *b as f64).sum::<f64>();
    dot(a, b) / (dot(a, a) * dot(b, b)).sqrt()
}

#[test]
fn text_and_phonemes() {
    let d = data();
    let p = phonemize::Phonemizer::new(&C::app_dir().join("sea_g2p.bin")).unwrap();
    let pairs: Vec<(String, String)> =
        d["overrides"].as_object().unwrap().iter().map(|(k, v)| (k.clone(), v.as_str().unwrap().into())).collect();
    let over = phonemize::Overrides::new(&pairs).unwrap();
    let gaps = |g: Vec<chunk::Gap>| json!(g.iter().map(|x| x.name()).collect::<Vec<_>>());
    for c in d["text"].as_array().unwrap() {
        let t = c["text"].as_str().unwrap();
        let (a, ga) = p.chunks(t, C::MAX_CHARS, C::MIN_CHUNK_CHARS, None);
        assert_eq!(json!(a.iter().map(|x| p.phonemes(x)).collect::<Vec<_>>()), c["phonemes"], "{t}");
        assert_eq!((json!(a), gaps(ga)), (c["chunks"].clone(), c["gaps"].clone()), "{t}");
        let (b, gb) = p.chunks(t, 90, C::MIN_CHUNK_CHARS, over.as_ref());
        assert_eq!((json!(b), gaps(gb)), (c["chunks_ov"].clone(), c["gaps_ov"].clone()), "{t}");
        let caps: Vec<usize> =
            c["phonemes"].as_array().unwrap().iter().map(|x| chunk::max_expected_frames(x.as_str().unwrap())).collect();
        assert_eq!(json!(caps), c["cap"], "{t}");
    }
    for m in d["math"].as_array().unwrap() {
        assert_eq!(phonemize::read_math(m[0].as_str().unwrap()).ok().as_deref(), m[1].as_str());
    }
}

#[test]
#[ignore = "cần mô hình trên máy"]
fn speech_frames() {
    let (d, got) = (data(), Default::default());
    let voice = hub::fetch(hub::Part::Voice { int8: false }, &got).unwrap();
    let codec = hub::fetch(hub::Part::CodecDecode, &got).unwrap();
    let mut m = model::Model::load(&model::Paths { graphs: voice.join("onnx_update"), codec }).unwrap();
    for t in d["tokens"].as_array().unwrap() {
        assert_eq!(json!(m.tokens(t[0].as_str().unwrap()).unwrap()), t[1]);
    }
    let presets: Value = serde_json::from_str(include_str!("../assets/voices.json")).unwrap();
    let v = &presets["presets"][C::DEFAULT_VOICE];
    let codes: Vec<Vec<i64>> = serde_json::from_value(v["codes"].clone()).unwrap();
    let emb: Vec<f32> = serde_json::from_value(v["speaker_emb"].clone()).unwrap();
    let anchor = m.anchor(&emb).unwrap();
    let rows = m.rows(d["speech"]["phonemes"].as_str().unwrap(), Some(&codes)).unwrap();
    let prompt = m.embed(&rows, &anchor).unwrap();
    let greedy = model::Sampling { temperature: 0.0 };
    let frames = m.generate(&prompt, &anchor, C::MAX_NEW_FRAMES, &greedy, &mut || Ok(())).unwrap();
    assert_eq!(json!(frames.concat()), d["speech"]["frames"]);
}

#[test]
#[ignore = "cần mô hình trên máy"]
fn cloned_voice() {
    let (d, got) = (data(), Default::default());
    let root = hub::fetch(hub::Part::Clone, &got).unwrap();
    let codec = hub::fetch(hub::Part::CodecEncode, &got).unwrap();
    let mut den = model::open(&root.join("denoiser.onnx")).unwrap();
    let mut spk = model::open(&root.join("speaker_encoder.onnx")).unwrap();
    let mut enc = model::open(&codec.join("moss_audio_tokenizer_encode.onnx")).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let (src, wav) = (C::ui_dir().join("samples").join("Hải Đăng.mp3"), tmp.path().join("ref.wav"));
    let rate = C::CLONE_RATE.to_string();
    audio::run_ffmpeg(&["-i", src.to_str().unwrap(), "-ac", "1", "-ar", &rate, wav.to_str().unwrap()], None).unwrap();
    let (clip, sr) = audio::read_wav(&wav).unwrap();
    let v = engine::make_voice(&mut den, &mut spk, &mut enc, &clip, sr, true).unwrap();
    let want: Vec<f32> = serde_json::from_value(d["clone"]["speaker_emb"].clone()).unwrap();
    assert!(cosine(&v.speaker_emb, &want) > 0.999);
    let codes = v.codes.unwrap().concat();
    let want: Vec<i64> = serde_json::from_value(d["clone"]["codes"].clone()).unwrap();
    let hit = codes.iter().zip(&want).filter(|(a, b)| a == b).count();
    assert!(codes.len() == want.len() && hit * 100 >= want.len() * 95, "{hit}/{}", want.len());
}
