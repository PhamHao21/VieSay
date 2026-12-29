//! VieSay.exe                 mở ứng dụng
//! VieSay.exe --serve [cổng]  chỉ chạy máy chủ, mở giao diện bằng trình duyệt (dành cho lập trình)
//! VieSay.exe --selftest      kiểm tra bản đóng gói có đủ thành phần, ghi ra selftest.txt
#![windows_subsystem = "windows"]
use anyhow::{ensure, Context, Result};
use std::sync::Arc;
use tao::dpi::LogicalSize;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoop};
use tao::platform::windows::{WindowBuilderExtWindows, WindowExtWindows};
use tao::window::{Icon, WindowBuilder};
use viesay::engine::{builtin_voices, Engine};
use viesay::store::{migrate, Store};
use viesay::studio::{logger, Studio};
use viesay::{audio, config as C, error::lock, server, system, tts};
use wry::{PermissionKind, PermissionResponse, WebContext, WebViewBuilder};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let log = logger(&C::data_dir());
    let hook_log = log.clone();
    std::panic::set_hook(Box::new(move |info| hook_log(&format!("Sự cố: {info}"))));
    let result = match args.first().map(String::as_str) {
        Some("--selftest") => std::process::exit(selftest()),
        Some("--serve") => serve(args.get(1).and_then(|p| p.parse().ok()).unwrap_or(0)),
        _ => run_window(),
    };
    if let Err(e) = result {
        log(&format!("Lỗi khởi động: {e:#}"));
        system::message(&format!("Không mở được ứng dụng: {e:#}\n\nChi tiết nằm trong:\n{}",
                                 C::data_dir().join("log.txt").display()), C::APP_NAME);
        std::process::exit(1);
    }
}

fn open_studio() -> Result<Arc<Studio>> {
    let root = C::data_dir();
    let moved = C::old_data_dir().map(|old| migrate(&old, &root));
    let studio = Arc::new(Studio::new(Store::open(root)?, Arc::new(Engine::default())));
    match moved {
        Some(Ok(true)) => studio.log("Đã chép dữ liệu từ bản cũ sang."),
        Some(Err(e)) => studio.log(&format!("Chưa chép được dữ liệu bản cũ: {e:#}")),
        _ => {}
    }
    studio.reload_model();
    studio.update.clean();
    if studio.store.setting("auto_update") == true {
        studio.update.check(false);
    }
    Ok(studio)
}

fn serve(port: u16) -> Result<()> {
    println!("{}", server::start(open_studio()?, port)?);
    loop {
        std::thread::park();
    }
}

/// Cửa sổ chính, gửi được sang luồng khác để làm cha cho hộp thoại chọn thư mục.
#[derive(Clone, Copy)]
struct Parent(isize);

impl wry::raw_window_handle::HasWindowHandle for Parent {
    fn window_handle(&self) -> Result<wry::raw_window_handle::WindowHandle<'_>, wry::raw_window_handle::HandleError> {
        use wry::raw_window_handle::{HandleError, RawWindowHandle, Win32WindowHandle, WindowHandle};
        let hwnd = std::num::NonZeroIsize::new(self.0).ok_or(HandleError::Unavailable)?;
        // SAFETY: cửa sổ chính sống tới khi tiến trình thoát.
        Ok(unsafe { WindowHandle::borrow_raw(RawWindowHandle::Win32(Win32WindowHandle::new(hwnd))) })
    }
}
impl wry::raw_window_handle::HasDisplayHandle for Parent {
    fn display_handle(&self) -> Result<wry::raw_window_handle::DisplayHandle<'_>, wry::raw_window_handle::HandleError> {
        Ok(wry::raw_window_handle::DisplayHandle::windows())
    }
}

fn run_window() -> Result<()> {
    if !system::is_first_instance(C::APP_ID, C::WINDOW_CLASS) {
        return Ok(());
    }
    if wry::webview_version().is_err() {
        system::message("Máy này thiếu Microsoft Edge WebView2 nên chưa mở được giao diện.\n\n\
                         Trang tải của Microsoft sẽ mở ra. Cài xong rồi mở lại ứng dụng.", C::APP_NAME);
        return system::open(C::WEBVIEW2_URL);
    }
    let studio = open_studio()?;
    let url = server::start(studio.clone(), 0)?;
    let home = url.split("/?").next().unwrap_or_default().to_string() + "/";
    let events = EventLoop::new();
    let icon = image(include_bytes!("../assets/icon.rgba"))?;
    let window = WindowBuilder::new().with_title(C::APP_NAME).with_window_icon(Some(icon))
        .with_window_classname(C::WINDOW_CLASS)
        .with_inner_size(LogicalSize::new(C::WINDOW_SIZE.0, C::WINDOW_SIZE.1))
        .with_min_inner_size(LogicalSize::new(C::WINDOW_MIN.0, C::WINDOW_MIN.1))
        .with_background_color(C::WINDOW_COLOR).build(&events)?;
    let parent = Parent(window.hwnd());
    *lock(&studio.pick_folder) = Some(Box::new(move |start| {
        rfd::FileDialog::new().set_parent(&parent).set_directory(start).pick_folder()
    }));
    let mut context = WebContext::new(Some(C::data_dir().join("webview")));
    let webview = WebViewBuilder::new_with_web_context(&mut context).with_url(&url)
        .with_background_color(C::WINDOW_COLOR)
        .with_navigation_handler(move |to| to.starts_with(&home))
        .with_permission_handler(|kind| match kind {
            PermissionKind::Microphone => PermissionResponse::Allow,     // ghi âm mẫu giọng ngay trong ứng dụng
            _ => PermissionResponse::Default,
        })
        .build(&window).context("Không mở được giao diện")?;
    events.run(move |event, _, flow| {
        *flow = ControlFlow::Wait;
        let _alive = (&webview, &window);
        if let Event::WindowEvent { event: WindowEvent::CloseRequested, .. } = event {
            let ask = "Đang tạo giọng nói. Thoát bây giờ sẽ mất phần đang đọc.\n\nVẫn thoát?";
            if !studio.queue.busy() || system::confirm(parent.0, ask, C::APP_NAME) {
                *flow = ControlFlow::Exit;
            }
        }
    })
}

/// Biểu tượng cửa sổ: ảnh vuông RGBA thô (assets/icon.rgba, tạo từ icon.png), kích thước suy ra từ độ dài.
fn image(rgba: &[u8]) -> Result<Icon> {
    let side = ((rgba.len() / 4) as f64).sqrt() as u32;
    Icon::from_rgba(rgba.to_vec(), side, side).context("Biểu tượng hỏng")
}

/// Kết quả ghi ra selftest.txt vì bản exe không có console.
fn selftest() -> i32 {
    let mut lines = Vec::new();
    let mut ok = true;
    let mut check = |name: &str, r: Result<String>| {
        ok &= r.is_ok();
        lines.push(match r {
            Ok(s) => format!("{name}: OK {s}"),
            Err(e) => format!("{name}: LOI {e:#}"),
        });
    };
    check("chuan_hoa", (|| {
        let p = tts::phonemize::Phonemizer::new(&C::app_dir().join("sea_g2p.bin"))?;
        let over = tts::phonemize::Overrides::new(&[("BTC".into(), "ban tổ chức".into())])?;
        let c = p.chunks("Rộng 40.000 m², BTC.", C::MAX_CHARS, C::MIN_CHUNK_CHARS, over.as_ref()).0;
        ensure!(c[0].contains("ban tổ chức") && !p.phonemes(&c[0]).is_empty(), "{c:?}");
        Ok(format!("{c:?}"))
    })());
    check("onnxruntime", tts::model::runtime(&C::app_dir().join("onnxruntime.dll")).map(|_| String::new()));
    check("giao_dien", (|| {
        let mut need: Vec<String> = ["index.html", "app.js", "style.css"].map(String::from).to_vec();
        need.extend(builtin_voices().iter().filter_map(|v| Some(format!("samples/{}.mp3", v["id"].as_str()?))));
        need.retain(|f| !C::ui_dir().join(f).is_file());
        ensure!(need.is_empty(), "thiếu {need:?}");
        Ok(format!("{} giọng", builtin_voices().len()))
    })());
    check("cua_so", Ok(format!("WebView2 {}", wry::webview_version().unwrap_or_else(|_| "chưa cài trên máy này".into()))));
    check("ffmpeg", (|| {
        audio::run_ffmpeg(&["-version"], None)?;
        Ok(audio::find_ffmpeg().unwrap_or_default().display().to_string())
    })());
    lines.push(format!("KET QUA: {}", if ok { "DAT" } else { "LOI" }));
    let text = lines.join("\n");
    println!("{text}");
    let _ = std::fs::create_dir_all(C::data_dir());
    let _ = std::fs::write(C::data_dir().join("selftest.txt"), text);
    !ok as i32
}
