//! Văn bản -> câu đã chuẩn hoá -> âm vị. Chuyển từ `vieneu_utils/phonemize_text.py` (Apache-2.0),
//! phần chuẩn hoá và tra âm vị do thư viện Rust `sea-g2p` làm.
use super::chunk::{self, Gap};
use anyhow::{Context, Result};
use fancy_regex::Regex as FancyRegex;
use regex::Regex;
use sea_g2p_rs::{g2p::G2PEngine, lang::vi::math, lang::vi::Normalizer, punc::apply_punc_norm};
use std::path::Path;
use std::sync::LazyLock;
use unicode_normalization::UnicodeNormalization;

static CUE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[[^\]]+\]|<\|emotion_\d+\|>").unwrap());
/// Dấu câu dính liền vào thẻ cảm xúc đứng trước.
const ATTACHING: &str = ".,!?;:…)]}\"'’”";

/// Từ điển của người dùng: [(chữ gốc, cách đọc)], khớp nguyên từ, phân biệt hoa thường.
pub struct Overrides {
    pattern: FancyRegex,
    table: Vec<(String, String)>,
}

impl Overrides {
    pub fn new(pairs: &[(String, String)]) -> Result<Option<Self>> {
        let mut table: Vec<(String, String)> = Vec::new();
        for (k, v) in pairs {
            let key = k.nfc().collect::<String>().trim().to_string();
            if key.is_empty() {
                continue;
            }
            match table.iter_mut().find(|x| x.0 == key) {
                Some(old) => old.1 = v.clone(),
                None => table.push((key, v.clone())),
            }
        }
        if table.is_empty() {
            return Ok(None);
        }
        table.sort_by_key(|x| std::cmp::Reverse(chunk::len(&x.0)));      // "TT-BTC" được xét trước "BTC"
        let keys = table.iter().map(|x| fancy_regex::escape(&x.0).into_owned()).collect::<Vec<_>>().join("|");
        let pattern = FancyRegex::new(&format!(
            r"(?s)(<en>.*?</en>|<math>.*?</math>)|(?<!\w)(?<!\w[-.@])(?:{keys})(?!\w)(?![-.@]\w)"
        )).context("Từ điển có mục không dùng được")?;
        Ok(Some(Self { pattern, table }))
    }

    fn apply(&self, text: &str) -> String {
        let text: String = text.nfc().collect();
        self.pattern.replace_all(&text, |m: &fancy_regex::Captures<str>| {
            let hit = &m[0];
            if m.get(1).is_some() {
                return hit.to_string();
            }
            self.table.iter().find(|x| x.0 == hit).map_or_else(|| hit.to_string(), |x| x.1.clone())
        }).into_owned()
    }
}

/// "[cười]" -> "<|emotion_1|>". None nếu không phải thẻ cảm xúc.
fn cue_token(tag: &str) -> Option<String> {
    if tag.starts_with("<|") {
        return Some(tag.to_string());
    }
    let k = match tag[1..tag.len() - 1].trim().to_lowercase().as_str() {
        "chuckle" | "cười" | "cuoi" => 1,
        "sigh" | "thở dài" | "tho dai" => 2,
        "clear throat" | "hắng giọng" | "hang giong" => 3,
        _ => return None,
    };
    Some(format!("<|emotion_{k}|>"))
}

fn may_have_cue(text: &str) -> bool {
    text.contains('[') || text.contains("<|emotion_")
}

/// Chia thành [(phần chữ, false), (thẻ, true), ...] theo đúng thứ tự.
fn split_cues(text: &str) -> Vec<(&str, bool)> {
    let (mut out, mut pos) = (Vec::new(), 0);
    for m in CUE.find_iter(text) {
        out.push((&text[pos..m.start()], false));
        out.push((m.as_str(), true));
        pos = m.end();
    }
    out.push((&text[pos..], false));
    out
}

pub fn read_math(text: &str) -> Result<String, String> {
    math::normalize_math_text(text).map_err(|e| e.to_string())
}

pub struct Phonemizer {
    normalizer: Normalizer,
    g2p: G2PEngine,
}

impl Phonemizer {
    pub fn new(dict: &Path) -> Result<Self> {
        let path = dict.to_str().context("Đường dẫn từ điển không hợp lệ")?;
        let g2p = G2PEngine::new(path).with_context(|| format!("Không mở được {path}"))?;
        Ok(Self { normalizer: Normalizer::new("vi", Some(path)), g2p })
    }

    fn normalize(&self, text: &str, over: Option<&Overrides>) -> String {
        match over {
            Some(o) => self.normalizer.normalize(&o.apply(text), false),
            None => self.normalizer.normalize(text, false),
        }
    }

    fn normalize_keep_cues(&self, sentence: &str, over: Option<&Overrides>) -> String {
        if !may_have_cue(sentence) {
            return self.normalize(sentence, over);
        }
        let parts = split_cues(sentence).into_iter().map(|(part, tag)| {
            if tag {
                cue_token(part).unwrap_or_else(|| part.to_string())
            } else if part.trim().is_empty() {
                String::new()
            } else {
                self.normalize(part, over)
            }
        });
        parts.filter(|p| !p.is_empty()).collect::<Vec<_>>().join(" ")
    }

    /// Chia văn bản thành các câu vừa sức mô hình, kèm loại ranh giới giữa chúng.
    pub fn chunks(&self, text: &str, max: usize, min: usize, over: Option<&Overrides>) -> (Vec<String>, Vec<Gap>) {
        let (mut chunks, mut gaps): (Vec<String>, Vec<Gap>) = (Vec::new(), Vec::new());
        for para in text.split(['\r', '\n']).filter(|p| !p.trim().is_empty()) {
            let sentences: Vec<String> =
                chunk::split_sentences(para).iter().map(|s| self.normalize_keep_cues(s, over)).collect();
            for (j, c) in chunk::pack_sentences(&sentences, max).into_iter().enumerate() {
                if !chunks.is_empty() {
                    gaps.push(if j == 0 { Gap::Para } else { Gap::Sentence });
                }
                chunks.push(apply_punc_norm(&c));
            }
        }
        for (g, c) in gaps.iter_mut().zip(&chunks) {
            if *g != Gap::Para {
                *g = chunk::classify_gap(c);
            }
        }
        chunk::merge_short(chunks, gaps, min)
    }

    fn phones(&self, text: &str, punc_norm: bool) -> String {
        if text.is_empty() {
            return String::new();
        }
        self.g2p.phonemize(&self.normalizer.normalize(text, punc_norm))
    }

    /// Âm vị của một câu; thẻ cảm xúc được giữ nguyên thành token riêng.
    pub fn phonemes(&self, text: &str) -> String {
        if !may_have_cue(text) {
            return self.phones(text, true);
        }
        let mut out = String::new();
        for (part, tag) in split_cues(text) {
            let cue = if tag { cue_token(part) } else { None };
            let is_cue = cue.is_some();
            let piece = match cue {
                Some(c) => c,
                None if part.trim().is_empty() => String::new(),
                None => self.phones(part, false),
            };
            let Some(first) = piece.chars().next() else { continue };
            if !out.is_empty() && (is_cue || !ATTACHING.contains(first)) {
                out.push(' ');
            }
            out.push_str(&piece);
        }
        apply_punc_norm(&out)
    }
}
