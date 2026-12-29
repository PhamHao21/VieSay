# VieSay

Ứng dụng Windows biến văn bản tiếng Việt thành giọng nói. Chạy hoàn toàn trên máy bạn bằng CPU, không cần card đồ hoạ. Viết bằng Rust.

![Đọc văn bản](docs/doc-van-ban.jpg)

## Tính năng

- **Đọc văn bản:** dán chữ hoặc mở file txt, md, docx, pdf. Thả nhiều file để đọc hàng loạt.
- **Hội thoại:** viết `Lan: Chào bạn`, mỗi người nói một giọng riêng.
- **Phụ đề thành giọng nói:** mở file srt hoặc vtt, lời đọc khớp theo mốc thời gian.
- **25 giọng có sẵn:** đủ ba miền, nghe thử ngay, lọc và đánh dấu yêu thích.
- **Giọng của bạn:** thu âm hoặc chọn file 3–8 giây để thêm giọng riêng.
- **Từ điển đọc:** chọn cách đọc cho chữ viết tắt và tên riêng.
- **Xuất MP3, M4A, WAV:** cân bằng âm lượng, thêm nhạc nền tự nhỏ lại khi có tiếng đọc, kèm phụ đề srt.
- **Lịch sử:** nghe lại, mở lại văn bản cũ để sửa.
- **Cập nhật trong ứng dụng:** báo khi có bản mới, xem có gì thay đổi rồi bấm cài.
- Tiếng cười, thở dài, hắng giọng (thử nghiệm); đọc công thức toán; giao diện sáng và tối.

| Thư viện giọng | Phụ đề, giao diện sáng |
|---|---|
| ![Giọng đọc](docs/giong-doc.jpg) | ![Phụ đề](docs/phu-de.jpg) |

## Cài đặt

Tải `VieSay.exe` ở mục Releases rồi chạy. Cần Windows 10 hoặc 11 bản 64-bit.

- Lần mở đầu tiên cần mạng để tải mô hình giọng nói (khoảng 520 MB). Lần đầu thêm giọng riêng tải thêm khoảng 116 MB. Sau đó dùng được khi không có mạng.
- File âm thanh lưu ở `Documents\VieSay`, đổi được trong Cài đặt.
- Lịch sử, giọng của bạn và nhật ký lỗi nằm ở `%LOCALAPPDATA%\VieSay`.
- Đang dùng bản cũ thì cứ cài đè: giọng, lịch sử và cài đặt được chép sang trong lần mở đầu.
- Máy thiếu Microsoft Edge WebView2 thì ứng dụng sẽ mở trang tải của Microsoft.

Chỉ thêm giọng của chính bạn hoặc của người đã đồng ý.

## Tạo bộ cài từ mã nguồn

Cài một lần:

```powershell
winget install Rustlang.Rustup
```

```powershell
winget install Gyan.FFmpeg
```

```powershell
winget install JRSoftware.InnoSetup
```

Ngoài ra cần Visual Studio Build Tools 2022 có phần "Desktop development with C++". Mở lại cửa sổ lệnh rồi chạy:

```powershell
powershell -ExecutionPolicy Bypass -File build.ps1
```

Kết quả nằm ở `Output\VieSay.exe`. Lần đầu script tự lấy các thành phần đi kèm vào thư mục `runtime\`: ffmpeg, ONNX Runtime, từ điển phát âm và thư viện Visual C++.

## Phát hành bản mới

1. Sửa `version` trong `Cargo.toml`, chạy `cargo update --workspace` để cập nhật `Cargo.lock`, rồi chạy `build.ps1`.
2. Tạo release trên GitHub với tag là số phiên bản, ví dụ `3.2.0`. Phần mô tả chính là nội dung "Có gì mới" hiện trong ứng dụng.
3. Đính kèm `Output\VieSay.exe` và giữ nguyên tên file.

Ứng dụng chỉ báo khi tag lớn hơn bản đang dùng, bỏ qua bản nháp và pre-release.

## Lệnh cho lập trình

Các lệnh này cần thư mục `runtime\` do `build.ps1` tạo.

| Lệnh | Việc |
|---|---|
| `cargo run --release` | Mở ứng dụng |
| `cargo run --release -- --serve 8765` | Chỉ chạy máy chủ, in ra địa chỉ để mở bằng trình duyệt |
| `cargo test --release` | Chạy test, không cần mô hình |
| `cargo test --release -- --ignored` | So giọng đọc với bản Python gốc, cần mô hình đã tải về máy |
| `cargo run --release --example make_samples` | Tạo câu nghe thử cho giọng mới |

Đặt biến `VIESAY_DATA` để dùng thư mục dữ liệu khác khi chạy thử.

## Cấu trúc

- `src/main.rs`: mở cửa sổ, tự kiểm tra bản đóng gói
- `src/config.rs`: mọi ngưỡng và tham số
- `src/tts/`: lõi giọng nói gồm chia câu, âm vị, chạy mô hình, xử lý tín hiệu
- `src/hub.rs`: tìm và tải mô hình, kiểm tra SHA-256
- `src/update.rs`: tìm bản mới trên GitHub Releases, tải và chạy bộ cài
- `src/engine.rs`: đọc từng đoạn, thêm giọng
- `src/jobs.rs`: hàng đợi và xuất file
- `src/server.rs`, `src/studio.rs`: máy chủ nội bộ, chỉ nghe ở 127.0.0.1 và có mã riêng cho mỗi lần mở
- `src/textio.rs`, `src/audio.rs`, `src/store.rs`, `src/system.rs`: văn bản, âm thanh, lưu trữ, phần riêng của Windows
- `ui/`: giao diện HTML, CSS, JavaScript thuần

## Nguồn và giấy phép

VieSay dùng mô hình giọng nói mã nguồn mở [VieNeu-TTS](https://github.com/pnnbao97/VieNeu-TTS) của Phạm Nguyễn Ngọc Bảo (Apache 2.0). Các thành phần đi kèm khác: [THIRD_PARTY.md](THIRD_PARTY.md).
