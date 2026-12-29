//! Tách câu, đóng gói câu thành chunk và ghép khoảng nghỉ.
//! Chuyển từ `vieneu_utils/core_utils.py` của VieNeu-TTS (Apache-2.0), giữ nguyên quy tắc.
use crate::config as C;
use regex::Regex;
use std::sync::LazyLock;

const CLOSERS: &str = ")]}”’»›」』";
const OPENERS: &str = "([{“‘«‹「『";
const SENT_END: &str = ".!?…";
/// Dấu đóng bám ngay sau dấu kết câu vẫn thuộc về câu đó.
const TRAILING_CLOSE: &str = ")]}”’»›」』\"'";

const CONN_WORDS: [&str; 12] =
    ["và", "nhưng", "hoặc", "song", "rồi", "nên", "vì", "nếu", "khi", "để", "do", "bởi"];
const CONN_PAIRS: [(&str, &str); 16] = [
    ("sau", "khi"), ("trước", "khi"), ("trong", "khi"), ("mỗi", "khi"), ("đến", "khi"), ("tới", "khi"),
    ("cho", "nên"), ("cho", "đến"), ("bởi", "vì"), ("nếu", "như"), ("tuy", "nhiên"), ("thế", "nhưng"),
    ("vì", "vậy"), ("vì", "thế"), ("do", "đó"), ("sau", "đó"),
];
const NUMBER_WORDS: [&str; 25] = [
    "không", "một", "mốt", "hai", "ba", "bốn", "tư", "năm", "lăm", "sáu", "bảy", "tám", "chín", "mười", "mươi",
    "trăm", "nghìn", "ngàn", "triệu", "tỷ", "tỉ", "linh", "lẻ", "phẩy", "chấm",
];
/// Phần dư ngắn hơn mức này được gộp vào chunk trước dù hơi vượt trần.
const TAIL_SLACK: usize = 15;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Gap {
    Para,
    Sentence,
    Minor,
}

impl Gap {
    pub fn seconds(self) -> f64 {
        match self {
            Gap::Para => C::GAP_PARA_S,
            Gap::Sentence => C::GAP_SENTENCE_S,
            Gap::Minor => C::GAP_MINOR_S,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Gap::Para => "para",
            Gap::Sentence => "sentence",
            Gap::Minor => "minor",
        }
    }
}

pub fn len(s: &str) -> usize {
    s.chars().count()
}

// ---------- tách câu ----------
fn scan_sentences(text: &[char], quote_aware: bool) -> (Vec<String>, bool) {
    let has = |set: &str, c: char| set.contains(c);
    let (n, mut start, mut i, mut depth, mut in_quote) = (text.len(), 0, 0, 0usize, false);
    let mut out: Vec<String> = Vec::new();
    while i < n {
        let ch = text[i];
        if quote_aware && ch == '"' {
            in_quote = !in_quote;
        } else if quote_aware && has(OPENERS, ch) {
            depth += 1;
        } else if quote_aware && has(CLOSERS, ch) {
            depth = depth.saturating_sub(1);
        } else if has(SENT_END, ch) && depth == 0 && !in_quote {
            let mut j = i + 1;
            while j < n && has(SENT_END, text[j]) {
                j += 1;
            }
            while j < n && has(TRAILING_CLOSE, text[j]) {
                j += 1;
            }
            // Chỉ là hết câu khi theo sau là khoảng trắng hoặc hết văn bản: "3.5 triệu" không bị cắt.
            if j >= n || text[j].is_whitespace() {
                out.push(text[start..j].iter().collect());
                start = j;
            }
            i = j;
            continue;
        }
        i += 1;
    }
    if start < n {
        out.push(text[start..].iter().collect());
    }
    let out = out.iter().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
    (out, depth == 0 && !in_quote)
}

/// Tách câu, không cắt bên trong ngoặc/trích dẫn. Ngoặc bị lệch thì quét lại và bỏ qua ngoặc.
pub fn split_sentences(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let (out, balanced) = scan_sentences(&chars, true);
    if balanced { out } else { scan_sentences(&chars, false).0 }
}

// ---------- đóng gói ----------
/// Tách thành từ, giữ nguyên mỗi cụm <en>...</en>.
fn tokens(s: &str) -> Vec<String> {
    static RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?is)<en>.*?</en>|\S+").unwrap());
    RE.find_iter(s).map(|m| m.as_str().to_string()).collect()
}

fn conn_key(token: &str) -> String {
    token.trim_matches(|c| "\"'“”‘’()[]«»…".contains(c)).to_lowercase()
}

fn is_number_word(token: &str) -> bool {
    let key = conn_key(token);
    NUMBER_WORDS.contains(&key.as_str()) || (!key.is_empty() && key.chars().all(|c| c.is_ascii_digit()))
}

fn fits(cur: usize, add: usize, max: usize) -> bool {
    let total = if cur > 0 { cur + 1 + add } else { add };
    let slack = TAIL_SLACK.min(max / 8);
    total <= max || (add <= slack && total <= max + slack)
}

fn span_len(lens: &[usize], start: usize, end: usize) -> usize {
    if end <= start { 0 } else { lens[start..end].iter().sum::<usize>() + (end - start - 1) }
}

/// Chọn chỗ cắt gần `target` nhất: ưu tiên trước từ nối, không lọt giữa cặp từ nối hay giữa một con số.
fn balanced_cut(words: &[String], lens: &[usize], start: usize, target: f64, max: usize, min_left: usize) -> usize {
    let is_pair = |a: &str, b: &str| CONN_PAIRS.contains(&(a, b));
    let keys: Vec<String> = words.iter().map(|w| conn_key(w)).collect();
    let (mut natural_best, mut plain_best): (Option<(f64, usize)>, Option<(f64, usize)>) = (None, None);
    let mut end_cap = start + 1;
    for j in start + 1..words.len() {
        let left = span_len(lens, start, j);
        if left > max {
            break;
        }
        end_cap = j;
        let (key, prev) = (keys[j].as_str(), keys[j - 1].as_str());
        let next = keys.get(j + 1).map(String::as_str).unwrap_or("");
        let d = (left as f64 - target).abs();
        let inside = is_pair(prev, key);
        let natural = (CONN_WORDS.contains(&key) || is_pair(key, next)) && !CONN_WORDS.contains(&prev);
        if natural && !inside && left >= min_left && natural_best.is_none_or(|b| d < b.0) {
            natural_best = Some((d, j));
        }
        let plain = !inside && !(is_number_word(&words[j - 1]) && is_number_word(&words[j]));
        if plain && plain_best.is_none_or(|b| d < b.0) {
            plain_best = Some((d, j));
        }
    }
    if let Some((_, j)) = natural_best.or(plain_best) {
        return j;
    }
    let mut end = end_cap;
    while end > start + 1 && is_pair(&keys[end - 1], &keys[end]) {
        end -= 1;
    }
    end
}

/// Cắt một mảnh dài không còn dấu ngắt thành các phần đều nhau theo từ.
fn split_long_part(part: &str, max: usize) -> Vec<String> {
    let words = tokens(part);
    let lens: Vec<usize> = words.iter().map(|w| len(w)).collect();
    let (min_left, total) = (max / 3, words.len());
    let (mut pieces, mut start) = (Vec::new(), 0);
    while start < total {
        let rest = span_len(&lens, start, total);
        let mut full = start + 1;
        while full < total && span_len(&lens, start, full + 1) <= max {
            full += 1;
        }
        if rest <= max || fits(span_len(&lens, start, full), span_len(&lens, full, total), max) {
            pieces.push(words[start..].join(" "));
            break;
        }
        let n = rest.div_ceil(max);
        let end = balanced_cut(&words, &lens, start, rest as f64 / n as f64, max, min_left);
        pieces.push(words[start..end].join(" "));
        start = end;
    }
    pieces
}

/// Cắt ở khoảng trắng đứng ngay sau , ; : hoặc gạch ngang.
fn split_minor(s: &str) -> Vec<&str> {
    let (mut out, mut from) = (Vec::new(), 0);
    let mut prev = ' ';
    let mut it = s.char_indices().peekable();
    while let Some((i, c)) = it.next() {
        if c.is_whitespace() && ",;:-–—".contains(prev) {
            out.push(&s[from..i]);
            while it.peek().is_some_and(|x| x.1.is_whitespace()) {
                it.next();
            }
            from = it.peek().map_or(s.len(), |x| x.0);
        }
        prev = c;
    }
    out.push(&s[from..]);
    out
}

pub fn pack_sentences(sentences: &[String], max: usize) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut buf = String::new();
    let push = |buf: &mut String, part: &str| {
        if !buf.is_empty() {
            buf.push(' ');
        }
        buf.push_str(part);
    };
    for sentence in sentences.iter().map(|s| s.trim()).filter(|s| !s.is_empty()) {
        if len(sentence) <= max {
            if !buf.is_empty() && !fits(len(&buf), len(sentence), max) {
                out.push(std::mem::take(&mut buf));
            }
            push(&mut buf, sentence);
            continue;
        }
        if !buf.is_empty() {
            out.push(std::mem::take(&mut buf));
        }
        for part in split_minor(sentence).into_iter().map(str::trim).filter(|p| !p.is_empty()) {
            if fits(len(&buf), len(part), max) {
                push(&mut buf, part);
                continue;
            }
            if !buf.is_empty() {
                out.push(std::mem::take(&mut buf));
            }
            buf = part.to_string();
            if len(&buf) > max {
                let mut pieces = split_long_part(&buf, max);
                buf = pieces.pop().unwrap_or_default();
                out.extend(pieces);
            }
        }
    }
    if !buf.is_empty() {
        out.push(buf);
    }
    out.iter().map(|c| c.trim().to_string()).filter(|c| !c.is_empty()).collect()
}

pub fn classify_gap(chunk: &str) -> Gap {
    if chunk.trim_end().ends_with(['.', '!', '?']) { Gap::Sentence } else { Gap::Minor }
}

/// Độ dài đọc được: thẻ cảm xúc chiếm ký tự nhưng không phải chữ.
fn effective_len(chunk: &str) -> usize {
    static RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<\|emotion_\d+\|>").unwrap());
    len(RE.replace_all(chunk, "").trim())
}

/// Gộp chunk quá ngắn vào chunk kề: ưu tiên không xuyên đoạn, rồi bên ngắn hơn, rồi bên phải.
pub fn merge_short(mut chunks: Vec<String>, mut gaps: Vec<Gap>, min: usize) -> (Vec<String>, Vec<Gap>) {
    while chunks.len() > 1 {
        let lens: Vec<usize> = chunks.iter().map(|c| effective_len(c)).collect();
        let i = (0..lens.len()).min_by_key(|&k| lens[k]).unwrap();      // hoà thì lấy phần tử đầu
        if lens[i] >= min {
            break;
        }
        let score = |gap: Gap, other: &str| (gap != Gap::Para, -(len(other) as i64));
        let right = (i + 1 < chunks.len()).then(|| score(gaps[i], &chunks[i + 1]));
        let left = (i > 0).then(|| score(gaps[i - 1], &chunks[i - 1]));
        let at = if right.is_some() && right >= left { i } else { i - 1 };
        let next = chunks.remove(at + 1);
        chunks[at] = format!("{} {}", chunks[at], next);
        gaps.remove(at);
    }
    (chunks, gaps)
}

// ---------- ước lượng độ dài ----------
fn strip_markup(phonemes: &str) -> String {
    static RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<\|emotion_\d+\|>|</?en>").unwrap());
    RE.replace_all(phonemes, "").into_owned()
}

fn has_cue(phonemes: &str) -> bool {
    phonemes.contains("<|emotion_")
}

fn is_cue_only(phonemes: &str) -> bool {
    has_cue(phonemes) && !strip_markup(phonemes).chars().any(char::is_alphabetic)
}

/// Số tiếng (âm tiết) ước lượng từ chuỗi âm vị.
pub fn syllable_count(phonemes: &str) -> usize {
    const VOWELS: &str = "aeiouyæɐɑɒɔəɘɛɜɤɯɵøœʉʊʌɪɨɚɝᵻᵿ";
    let mut total = 0;
    for tok in strip_markup(phonemes).split_whitespace() {
        let (mut groups, mut in_vowel, mut consonant) = (0, false, true);
        for ch in tok.chars() {
            if VOWELS.contains(ch) {
                if !in_vowel && consonant {
                    groups += 1;
                }
                (in_vowel, consonant) = (true, false);
            } else if "ːˈˌ".contains(ch) || ch.is_numeric() {
                if "ˈˌ".contains(ch) && groups > 0 {
                    (in_vowel, consonant) = (false, true);
                } else {
                    in_vowel = false;
                }
            } else {
                (in_vowel, consonant) = (false, true);
            }
        }
        if tok.chars().any(char::is_alphabetic) {
            total += groups.max(1);
        }
    }
    total
}

/// Số khung tối đa hợp lý cho chuỗi âm vị này: chặn mô hình "nói thêm" sau khi hết chữ.
pub fn max_expected_frames(phonemes: &str) -> usize {
    const PER_PHONE: usize = 2;
    const SLACK: usize = 24;
    const ONE_SYLLABLE: usize = 13;
    const PER_EXTRA: usize = 5;
    const MAX_SYLLABLES: usize = 4;
    const MAX_PHONES_PER_SYLLABLE: usize = 24;
    let n = len(&strip_markup(phonemes));
    let cap = SLACK + PER_PHONE * n;
    if is_cue_only(phonemes) {
        return cap.min(ONE_SYLLABLE);
    }
    if !has_cue(phonemes) {
        let syl = syllable_count(phonemes).max(1);
        if syl <= MAX_SYLLABLES && n <= MAX_PHONES_PER_SYLLABLE * syl {
            return cap.min(ONE_SYLLABLE + PER_EXTRA * (syl - 1));
        }
    }
    cap
}

// ---------- phát hiện đọc thừa ----------
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Babble {
    pub suspect: bool,
    bursts: usize,
    frames: usize,
}

impl Babble {
    /// Bản sinh lại này có đáng thay bản cũ không.
    pub fn better_than(&self, old: &Babble) -> bool {
        if self.suspect != old.suspect {
            return !self.suspect;
        }
        (self.bursts, self.frames) < (old.bursts, old.frames)
    }
}

/// Số cụm năng lượng (xấp xỉ số tiếng) trong đoạn âm thanh.
pub fn count_bursts(wav: &[f32], sr: usize) -> usize {
    const THRESH_DB: f64 = -18.0;
    const MIN_GAP: usize = 6; // khung 10 ms
    const MIN_LEN: usize = 3;
    let hop = (sr / 100).max(1);
    let env: Vec<f64> = wav.chunks_exact(hop)
        .map(|c| (c.iter().map(|&x| (x as f64).powi(2)).sum::<f64>() / hop as f64).sqrt()).collect();
    let peak = env.iter().cloned().fold(0.0, f64::max);
    if peak <= 1e-6 {
        return 0;
    }
    let limit = peak * 10f64.powf(THRESH_DB / 20.0);
    let mut bursts: Vec<(usize, usize)> = Vec::new();
    for (i, _) in env.iter().enumerate().filter(|(_, &e)| e > limit) {
        match bursts.last_mut() {
            Some(b) if i - b.1 <= MIN_GAP => b.1 = i,
            _ => bursts.push((i, i)),
        }
    }
    bursts.iter().filter(|(a, b)| b - a + 1 >= MIN_LEN).count()
}

pub fn check_babble(wav: &[f32], sr: usize, phonemes: &str, cap: usize, frames: usize) -> Babble {
    const MAX_SYLLABLES: usize = 3;
    let hit_cap = frames + 1 >= cap;
    if is_cue_only(phonemes) {
        return Babble { suspect: hit_cap, bursts: 0, frames };
    }
    let syl = syllable_count(phonemes);
    if syl == 0 || syl > MAX_SYLLABLES || has_cue(phonemes) {
        return Babble { suspect: false, bursts: 0, frames: 0 };
    }
    let bursts = count_bursts(wav, sr);
    Babble { suspect: bursts > syl || (syl <= 2 && hit_cap), bursts, frames }
}

// ---------- ghép ----------
/// (số mẫu im lặng ở đầu, ở cuối).
pub fn edge_silence(wav: &[f32], sr: usize) -> (usize, usize) {
    const THRESH_DB: f64 = -45.0;
    let win = (sr / 100).max(1);
    let limit = 10f64.powf(THRESH_DB / 20.0);
    let loud = |c: &[f32]| c.iter().map(|x| x.abs() as f64).sum::<f64>() / win as f64 > limit;
    let first = wav.chunks_exact(win).position(loud);
    let last = wav.chunks_exact(win).rposition(loud);
    match (first, last) {
        (Some(a), Some(b)) => (a * win, wav.len() - (b + 1) * win),
        _ => (wav.len(), 0),
    }
}

/// Nối các câu, chèn thêm lặng cho đủ khoảng nghỉ tối thiểu theo từng ranh giới.
pub fn join(chunks: Vec<Vec<f32>>, gaps: &[Gap], sr: usize) -> Vec<f32> {
    let mut out: Vec<f32> = Vec::with_capacity(chunks.iter().map(|c| c.len() + sr).sum());
    let mut prev_tail = 0;
    for (i, chunk) in chunks.iter().enumerate() {
        let (lead, tail) = edge_silence(chunk, sr);
        if i > 0 {
            let want = gaps.get(i - 1).map_or(0, |g| (g.seconds() * sr as f64) as usize);
            out.resize(out.len() + want.saturating_sub(prev_tail + lead), 0.0);
        }
        prev_tail = if lead == chunk.len() { chunk.len() } else { tail };
        out.extend_from_slice(chunk);
    }
    out
}
