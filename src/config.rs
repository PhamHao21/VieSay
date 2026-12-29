//! Mọi ngưỡng, tham số và đường dẫn của ứng dụng nằm ở đây.
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

pub const APP_NAME: &str = "VieSay";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const APP_ID: &str = "VieSay";
/// Lớp cửa sổ riêng: tìm theo tiêu đề có thể nhầm với cửa sổ thư mục cùng tên.
pub const WINDOW_CLASS: &str = "VieSayMainWindow";
/// Thư mục dữ liệu của bản Python trước đây: lần đầu mở sẽ chép sang để không mất giọng và lịch sử.
pub const OLD_APP_ID: &str = "VieNeuDocVanBan";
pub const DATA_ENV: &str = "VIESAY_DATA";
pub const WEBVIEW2_URL: &str = "https://go.microsoft.com/fwlink/p/?LinkId=2124703";
pub const WINDOW_SIZE: (f64, f64) = (1280.0, 820.0);
pub const WINDOW_MIN: (f64, f64) = (940.0, 640.0);
pub const WINDOW_COLOR: (u8, u8, u8, u8) = (0x10, 0x15, 0x13, 255);

// --- mô hình ---
pub const TOP_K: usize = 25;
pub const TOP_P: f32 = 0.95;
pub const REPETITION_PENALTY: f32 = 1.1;
/// Chỉ phạt lặp trong chừng này khung gần nhất (~2,5 giây).
pub const REPETITION_WINDOW: usize = 64;
/// Số ký tự tối đa của một câu dài đưa vào mô hình.
pub const MAX_CHARS: usize = 256;
/// Câu ngắn hơn mức này được gộp với câu bên cạnh, vì mô hình dễ đọc bịa khi chỉ có một hai chữ.
pub const MIN_CHUNK_CHARS: usize = 20;
pub const MAX_NEW_FRAMES: usize = 300;
/// Số khung mỗi lần giải mã, giữ RAM không phình theo độ dài.
pub const DECODE_WINDOW: usize = 25;
/// Sinh lại tối đa bao nhiêu lần khi câu rất ngắn bị đọc thừa.
pub const BABBLE_MAX_RETRIES: usize = 2;
/// Ước lượng để thanh tiến độ chạy đều.
pub const FRAMES_PER_CHAR: f64 = 0.8;
/// Ước lượng thời lượng audio.
pub const CHARS_PER_SECOND: f64 = 15.0;
pub const SAMPLE_RATE: usize = 48_000;
pub const CODEC_SAMPLES_PER_FRAME: usize = 3840;
/// Khoảng nghỉ tối thiểu (giây) giữa hai câu trong một đoạn, theo loại ranh giới.
pub const GAP_PARA_S: f64 = 0.70;
pub const GAP_SENTENCE_S: f64 = 0.50;
pub const GAP_MINOR_S: f64 = 0.30;

// --- nhân bản giọng ---
pub const CLONE_RATE: usize = 44_100;
pub const CLONE_MIN_S: f64 = 2.0;
pub const CLONE_BEST_S: f64 = 8.0;
/// Bỏ phần đầu/cuối nhỏ hơn đỉnh chừng này dB trước khi lấy giọng.
pub const CLONE_TRIM_DB: f64 = 30.0;

// --- tải mô hình ---
pub const HUB_URL: &str = "https://huggingface.co";
pub const DOWNLOAD_RETRIES: usize = 4;
pub const DOWNLOAD_TIMEOUT_S: u64 = 60;

// --- cập nhật ---
pub const UPDATE_API: &str = "https://api.github.com/repos/PhamHao21/VieSay/releases?per_page=30";
pub const UPDATE_DOWNLOADS: &str = "https://github.com/PhamHao21/VieSay/releases/download/";
pub const UPDATE_PAGE: &str = "https://github.com/PhamHao21/VieSay/releases";
/// Tên bộ cài đính kèm mỗi bản phát hành.
pub const UPDATE_ASSET: &str = "VieSay.exe";
pub const UPDATE_MAX_BYTES: u64 = 4 * 1024 * 1024;
/// Hiện nội dung tối đa bao nhiêu bản, mỗi bản bao nhiêu ký tự.
pub const UPDATE_NOTES_MAX: usize = 10;
pub const UPDATE_NOTE_CHARS: usize = 4000;
/// Khoá gỡ cài đặt do Inno Setup ghi, trùng AppId trong installer.iss.
pub const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\{8C2E7F0A-3B1D-4C55-9A61-6E2B0D4F7A13}_is1";

// --- âm thanh ---
/// Khoảng lặng dài hơn mức này bị rút ngắn.
pub const MAX_SILENCE_S: f64 = 1.2;
/// Thấp hơn mức nói bao nhiêu dB thì coi là im lặng.
pub const SILENCE_BELOW_DB: f64 = 35.0;
pub const LOUDNORM: &str = "loudnorm=I=-16:TP=-1.5:LRA=11";
pub const TEMPO_RANGE: (f64, f64) = (0.5, 2.0);
/// Số cột của sóng âm trên giao diện.
pub const PEAK_BUCKETS: usize = 160;
/// Số cột sóng mỗi giây khi đang đọc.
pub const LIVE_BUCKETS_PER_S: f64 = 5.0;
pub const MUSIC_DUCK: &str = "threshold=0.03:ratio=6:attack=80:release=600";

// --- phụ đề ---
pub const SRT_MAX_CUES: usize = 5000;
pub const SRT_MAX_SECONDS: f64 = 3.0 * 3600.0;
/// Tự đọc nhanh tối đa bao nhiêu lần để khớp mốc phụ đề.
pub const SRT_MAX_FIT: f64 = 1.35;
/// Độ dài tối đa một dòng phụ đề xuất ra.
pub const CAPTION_MAX_CHARS: usize = 84;
/// Dời mốc phụ đề tới chỗ lặng gần nhất trong khoảng này.
pub const CAPTION_SNAP_S: f64 = 0.35;

// --- giới hạn ---
pub const IMPORT_MAX_BYTES: usize = 40 * 1024 * 1024;
pub const MEDIA_MAX_BYTES: usize = 200 * 1024 * 1024;
pub const JSON_MAX_BYTES: usize = 20 * 1024 * 1024;
pub const HISTORY_MAX: usize = 300;
pub const JOBS_KEPT: usize = 20;
pub const SAMPLE_TEXT: &str = "Xin chào, mình là {name}. Rất vui được đọc văn bản cho bạn hôm nay.";

pub const BITRATES: [i64; 4] = [128, 192, 256, 320];
pub const DEFAULT_VOICE: &str = "Thục Đoan";

/// Định dạng xuất -> tham số ffmpeg.
pub fn format_args(format: &str, bitrate: i64) -> Option<Vec<String>> {
    let rate = format!("{bitrate}k");
    let args: Vec<&str> = match format {
        "mp3" => vec!["-c:a", "libmp3lame", "-b:a", &rate],
        "m4a" => vec!["-c:a", "aac", "-b:a", &rate, "-movflags", "+faststart"],
        "wav" => vec!["-c:a", "pcm_s16le"],
        _ => return None,
    };
    Some(args.into_iter().map(String::from).collect())
}

pub fn default_settings() -> Value {
    json!({
        "theme": "system",            // system | light | dark
        "out_dir": "",                // rỗng = Documents\VieSay
        "format": "mp3",              // mp3 | m4a | wav
        "bitrate": 192,
        "precision": "fp32",          // fp32 = chất lượng tốt nhất | int8 = nhanh hơn
        "voice": DEFAULT_VOICE,
        "speed": 1.0,
        "temperature": 0.6,
        "gap": 0.6,                   // nghỉ giữa các đoạn (giây)
        "normalize": true,            // cân bằng âm lượng
        "captions": false,            // xuất kèm file .srt
        "math_mode": false,           // đọc công thức $...$
        "srt_keep_timing": true,
        "srt_fit": true,
        "music": "",                  // tên file nhạc nền đang chọn
        "music_volume": 0.15,
        "auto_update": true,          // tự xem có bản mới mỗi lần mở
        "favorites": [],
        "dictionary": [],             // [{"from": "BTC", "to": "ban tổ chức"}]
        "speakers": {},               // tên nhân vật -> giọng
        "rtf": 1.2                    // giây xử lý / giây audio, tự cập nhật theo máy
    })
}

/// Thư mục chứa chương trình. Khi chạy từ mã nguồn (cargo run/test) thì dùng thư mục `runtime` của dự án.
pub fn app_dir() -> &'static Path {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        let exe = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)).unwrap_or_default();
        if exe.join("ui").is_dir() {
            return exe;
        }
        let project = exe.ancestors().map(|d| d.join("runtime")).find(|r| r.join("sea_g2p.bin").is_file());
        project.unwrap_or(exe)
    })
}

pub fn ui_dir() -> PathBuf {
    let packed = app_dir().join("ui");
    if packed.is_dir() { packed } else { app_dir().parent().unwrap_or(app_dir()).join("ui") }
}

fn local_app_data() -> PathBuf {
    std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(|| home().join(".local").join("share"))
}

pub fn home() -> PathBuf {
    std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).map(PathBuf::from).unwrap_or_default()
}

/// Nơi ghi dữ liệu người dùng. Đặt biến VIESAY_DATA để dùng thư mục khác (khi chạy thử).
pub fn data_dir() -> PathBuf {
    match std::env::var_os(DATA_ENV) {
        Some(d) if !d.is_empty() => PathBuf::from(d),
        _ => local_app_data().join(APP_ID),
    }
}

/// Dữ liệu của bản cũ; None khi đang chạy thử bằng thư mục riêng.
pub fn old_data_dir() -> Option<PathBuf> {
    std::env::var_os(DATA_ENV).is_none().then(|| local_app_data().join(OLD_APP_ID))
}

pub fn default_output_dir() -> PathBuf {
    home().join("Documents").join(APP_NAME)
}
