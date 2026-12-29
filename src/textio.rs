//! Đọc file đầu vào, tách đoạn, hội thoại và phụ đề. Không phụ thuộc mô hình.
use crate::config as C;
use crate::error::user;
use anyhow::{Context, Result};
use regex::Regex;
use std::io::{Cursor, Read};
use std::sync::LazyLock;
use unicode_normalization::UnicodeNormalization;

macro_rules! re {
    ($pattern:expr) => {{
        static RE: LazyLock<Regex> = LazyLock::new(|| Regex::new($pattern).unwrap());
        &*RE
    }};
}

/// Một đoạn cần đọc. start/end (giây) chỉ có khi đọc phụ đề.
#[derive(Clone, Debug, Default)]
pub struct Segment {
    pub text: String,
    pub voice: String,
    pub speaker: String,
    pub time: Option<(f64, f64)>,
}

pub type Cue = (f64, f64, String);

pub fn has_words(text: &str) -> bool {
    text.chars().any(char::is_alphanumeric)
}

pub fn head(text: &str, n: usize) -> String {
    text.chars().take(n).collect()
}

/// Mỗi dòng là một đoạn. Bỏ dòng chỉ có ký hiệu ('---', '...', emoji): mô hình đọc thành tiếng lạ.
pub fn split_paragraphs(text: &str) -> Vec<String> {
    text.split(['\r', '\n']).map(str::trim).filter(|l| has_words(l)).map(String::from).collect()
}

// ---------- hội thoại ----------
/// "Lan: Chào bạn" -> ("Lan", "Chào bạn"). Dòng không có tên thuộc về người nói trước đó.
pub fn parse_dialogue(text: &str) -> Vec<(String, String)> {
    let speaker_line = re!(r"^\s*([^\s:\[\]][^:\[\]\n]{0,29}?)\s*:\s+(\S.*)$");
    let mut speaker = String::new();
    let mut out = Vec::new();
    for mut line in split_paragraphs(text) {
        if let Some(m) = speaker_line.captures(&line).filter(|m| has_words(&m[1])) {
            speaker = m[1].trim().to_string();
            line = m[2].trim().to_string();
        }
        if has_words(&line) {
            out.push((speaker.clone(), line));
        }
    }
    out
}

// ---------- phụ đề ----------
fn time_at(s: &str) -> Result<Option<f64>> {
    let Some(m) = re!(r"(?:([0-9]{1,2}):)?([0-9]{1,2}):([0-9]{2})[,.]([0-9]{1,3})").captures(s) else { return Ok(None) };
    let num = |i: usize| m.get(i).map_or(0.0, |x| x.as_str().parse::<f64>().unwrap_or(0.0));
    if num(2) >= 60.0 || num(3) >= 60.0 {
        return Err(user(format!("Mốc thời gian không hợp lệ: {}", &m[0])));
    }
    let ms: f64 = format!("{:0<3}", &m[4]).parse()?;
    Ok(Some(num(1) * 3600.0 + num(2) * 60.0 + num(3) + ms / 1000.0))
}

/// Đọc .srt/.vtt -> [(bắt đầu, kết thúc, lời)], xếp theo thời gian.
pub fn parse_srt(text: &str) -> Result<Vec<Cue>> {
    let text = text.trim_start_matches('\u{feff}').replace("\r\n", "\n").replace('\r', "\n");
    let mut cues: Vec<Cue> = Vec::new();
    for block in re!(r"\n\s*\n").split(text.trim()) {
        let lines: Vec<&str> = block.split('\n').map(str::trim).filter(|l| !l.is_empty()).collect();
        let Some(at) = lines.iter().position(|l| l.contains("-->")) else { continue };
        let (a, b) = lines[at].split_once("-->").unwrap_or_default();
        let body = lines[at + 1..].iter().map(|l| re!(r"<[^>]+>|\{[^}]+\}").replace_all(l, "").into_owned())
            .collect::<Vec<_>>().join(" ");
        let body = body.split_whitespace().collect::<Vec<_>>().join(" ");
        if let (Some(start), Some(end)) = (time_at(a)?, time_at(b)?) {
            if has_words(&body) {
                cues.push((start, end.max(start + 0.1), body));
            }
        }
    }
    if cues.len() > C::SRT_MAX_CUES {
        return Err(user(format!("File có {} câu, vượt giới hạn {} câu.", cues.len(), C::SRT_MAX_CUES)));
    }
    cues.sort_by(|x, y| x.0.total_cmp(&y.0));
    if cues.last().is_some_and(|c| c.0 > C::SRT_MAX_SECONDS) {
        return Err(user(format!("Phụ đề dài quá {} giờ.", C::SRT_MAX_SECONDS / 3600.0)));
    }
    Ok(cues)
}

pub fn srt_time(sec: f64) -> String {
    let ms = (sec * 1000.0).round().max(0.0) as u64;
    format!("{:02}:{:02}:{:02},{:03}", ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60, ms % 1000)
}

pub fn to_srt(cues: &[Cue]) -> String {
    cues.iter().enumerate().map(|(i, (a, b, t))| format!("{}\n{} --> {}\n{t}\n", i + 1, srt_time(*a), srt_time(*b)))
        .collect::<Vec<_>>().join("\n")
}

/// Cắt ở khoảng trắng đứng ngay sau một trong các ký tự `marks`.
fn split_after<'a>(text: &'a str, marks: &str) -> Vec<&'a str> {
    let (mut out, mut from, mut prev) = (Vec::new(), 0, ' ');
    for (i, c) in text.char_indices() {
        if c == ' ' && marks.contains(prev) {
            out.push(&text[from..i]);
            from = i + 1;
        }
        prev = c;
    }
    out.push(&text[from..]);
    out
}

/// Chia một đoạn thành các dòng phụ đề ngắn, ưu tiên cắt ở dấu câu.
pub fn split_captions(text: &str) -> Vec<String> {
    let max = C::CAPTION_MAX_CHARS;
    let size = |s: &str| s.chars().count();
    let text = re!(r"\[[^\]]*\]").replace_all(text, "").split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out: Vec<String> = Vec::new();
    for sentence in split_after(&text, ".!?…") {
        let mut cur = String::new();
        for part in split_after(sentence, ",;:") {
            let mut part = part.to_string();
            while size(&part) > max {                       // vế quá dài: cắt ở khoảng trắng
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
                let limit = part.char_indices().nth(max).map_or(part.len(), |x| x.0);
                let cut = part[..limit].rfind(' ').filter(|&c| c > 0).unwrap_or(limit);
                out.push(part[..cut].trim().to_string());
                part = part[cut..].trim().to_string();
            }
            if !cur.is_empty() && size(&cur) + 1 + size(&part) > max {
                out.push(std::mem::replace(&mut cur, part));
            } else {
                cur = format!("{cur} {part}").trim().to_string();
            }
        }
        if !cur.is_empty() {
            out.push(cur);
        }
    }
    out.retain(|x| has_words(x));
    out
}

// ---------- mở file ----------
fn decode(raw: &[u8]) -> String {
    let (text, _, bad) = encoding_rs::UTF_8.decode(raw);     // tự nhận BOM UTF-8 / UTF-16
    if bad { encoding_rs::WINDOWS_1258.decode(raw).0.into_owned() } else { text.into_owned() }
}

fn docx(raw: &[u8]) -> Result<String> {
    use quick_xml::events::Event;
    use quick_xml::name::ResolveResult;
    const NS: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
    let mut zip = zip::ZipArchive::new(Cursor::new(raw))?;
    let file = zip.by_name("word/document.xml")?;
    let limit = C::IMPORT_MAX_BYTES as u64 * 4;
    let mut xml = Vec::new();
    file.take(limit + 1).read_to_end(&mut xml)?;
    if xml.len() as u64 > limit {
        return Err(user("File Word quá lớn."));
    }
    let mut reader = quick_xml::NsReader::from_reader(xml.as_slice());
    let (mut lines, mut open, mut in_text): (Vec<String>, Vec<String>, bool) = (Vec::new(), Vec::new(), false);
    let mut buf = Vec::new();
    loop {
        let (ns, event) = reader.read_resolved_event_into(&mut buf)?;
        let word = matches!(ns, ResolveResult::Bound(n) if n.as_ref() == NS);
        match event {
            Event::Start(e) | Event::Empty(e) if word && matches!(e.local_name().as_ref(), "br" | "tab") => {
                if let Some(p) = open.last_mut() {
                    p.push(' ');
                }
            }
            Event::Start(e) if word => match e.local_name().as_ref() {
                "p" => open.push(String::new()),
                "t" => in_text = true,
                _ => {}
            },
            Event::End(e) if word => match e.local_name().as_ref() {
                "p" => lines.extend(open.pop().map(|p| p.trim().to_string())),
                "t" => in_text = false,
                _ => {}
            },
            Event::Text(t) if in_text => {
                if let Some(p) = open.last_mut() {
                    p.push_str(&t);
                }
            }
            Event::GeneralRef(r) if in_text => {              // &amp; &lt; &#233; ...
                let ch = match r.resolve_char_ref()? {
                    Some(c) => c.to_string(),
                    None => quick_xml::escape::resolve_predefined_entity(&r).unwrap_or(" ").to_string(),
                };
                if let Some(p) = open.last_mut() {
                    p.push_str(&ch);
                }
            }
            Event::DocType(_) => return Err(user("File Word không hợp lệ.")),       // file Word thật không có DOCTYPE
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
    }
    Ok(lines.join("\n"))
}

fn pdf(raw: &[u8]) -> Result<String> {
    // Thư viện PDF có thể dừng đột ngột khi gặp file hỏng: chặn lại thành lỗi thường.
    let read = std::panic::catch_unwind(|| pdf_extract::extract_text_from_mem_by_pages(raw));
    let pages = match read {
        Ok(Ok(p)) => p,
        Ok(Err(e)) if e.to_string().to_lowercase().contains("crypt") => {
            return Err(user("File PDF có mật khẩu, hãy mở khoá trước."));
        }
        Ok(Err(e)) => return Err(e.into()),
        Err(_) => anyhow::bail!("file PDF hỏng hoặc dùng kiểu chữ chưa hỗ trợ"),
    };
    let text = pages.join("\n\n");
    if !has_words(&text) {
        return Err(user("PDF này chỉ có ảnh quét, không có chữ để đọc."));
    }
    Ok(join_wrapped_lines(&text))
}

/// PDF ngắt dòng giữa câu: nối dòng lại, chỉ xuống đoạn khi hết câu.
fn join_wrapped_lines(text: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    for line in text.split('\n').map(str::trim) {
        match out.last_mut() {
            Some(last) if !line.is_empty() && !last.is_empty() && !last.ends_with(['.', '!', '?', ':', '…', '”', '"']) => {
                if last.ends_with('-') {
                    last.pop();
                } else {
                    last.push(' ');
                }
                last.push_str(line);
            }
            _ => out.push(line.to_string()),
        }
    }
    out.retain(|x| !x.is_empty());
    out.join("\n")
}

fn markdown(text: &str) -> String {
    let text = re!(r"(?s)```.*?```").replace_all(text, "");
    let text = re!(r"!\[[^\]]*\]\([^)]*\)").replace_all(&text, "");
    let text = re!(r"\[([^\]]+)\]\([^)]*\)").replace_all(&text, "$1");
    let text = re!(r"(?m)^\s{0,3}(#{1,6}|>|[-*+])\s+").replace_all(&text, "");
    re!(r"(\*\*|__|`|~~)").replace_all(&text, "").into_owned()
}

/// Trả về (loại, văn bản), loại là "srt" hoặc "text".
pub fn read_document(name: &str, raw: &[u8]) -> Result<(&'static str, String)> {
    let ext = name.rsplit_once('.').map_or(String::new(), |x| x.1.to_lowercase());
    let text = match ext.as_str() {
        "srt" | "vtt" => {
            let text = decode(raw);
            if parse_srt(&text)?.is_empty() {
                return Err(user("File phụ đề không có câu thoại nào."));
            }
            return Ok(("srt", text));
        }
        "docx" => docx(raw),
        "pdf" => pdf(raw),
        "md" => Ok(markdown(&decode(raw))),
        "txt" | "text" | "" => Ok(decode(raw)),
        _ => Err(user(format!("Chưa hỗ trợ file .{ext}. Dùng được: txt, md, docx, pdf, srt, vtt."))),
    };
    let text = match text {
        Err(e) if !e.is::<crate::error::UserError>() => return Err(e).with_context(|| format!("Không đọc được file {name}")),
        other => other?,
    };
    if !has_words(&text) {
        return Err(user(format!("File {name} không có chữ nào.")));
    }
    Ok(("text", text.nfc().collect::<String>().trim().to_string()))
}

/// "Chào mừng quý khách" -> "chao-mung-quy-khach".
pub fn safe_filename(text: &str) -> String {
    const MAX_CHARS: usize = 40;
    let first = split_paragraphs(text).into_iter().next().unwrap_or_default();
    let plain: String = head(&first, MAX_CHARS).replace(['đ', 'Đ'], "d").nfd()
        .filter(|c| !unicode_normalization::char::is_combining_mark(*c)).collect::<String>().to_lowercase();
    let name = plain.split(|c: char| !c.is_ascii_alphanumeric()).filter(|p| !p.is_empty()).collect::<Vec<_>>().join("-");
    if name.is_empty() { "giong-noi".into() } else { name }
}
