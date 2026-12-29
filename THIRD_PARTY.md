# Thành phần bên thứ ba

| Thành phần | Dùng để | Giấy phép |
|---|---|---|
| [VieNeu-TTS](https://github.com/pnnbao97/VieNeu-TTS) | Mô hình giọng nói và giọng có sẵn. Thư mục `src/tts` là bản chuyển sang Rust từ mã Python của dự án này | Apache 2.0, xem `LICENSE_VieNeu.txt` và `NOTICE_VieNeu.txt` |
| [sea-g2p](https://github.com/pnnbao97/sea-g2p) | Chuẩn hoá văn bản, từ điển phát âm `sea_g2p.bin` | Apache 2.0 |
| [MOSS-Audio-Tokenizer-Nano](https://huggingface.co/OpenMOSS-Team/MOSS-Audio-Tokenizer-Nano-ONNX) | Mã hoá và giải mã âm thanh, tải về trong lần mở đầu | Xem trang của mô hình |
| [ONNX Runtime](https://onnxruntime.ai) | Chạy mô hình, `onnxruntime.dll` | MIT |
| [FFmpeg](https://ffmpeg.org) (bản dựng của [gyan.dev](https://www.gyan.dev/ffmpeg/builds/)) | Xuất và trộn âm thanh. Chạy như chương trình riêng `ffmpeg.exe` | GPL v3. Mã nguồn: https://github.com/FFmpeg/FFmpeg, toàn văn giấy phép: https://www.gnu.org/licenses/gpl-3.0.txt |
| [Be Vietnam Pro](https://github.com/bettergui/BeVietnamPro) | Phông chữ giao diện | SIL Open Font License 1.1, xem `ui/fonts/OFL.txt` |
| Microsoft Visual C++ Runtime | `msvcp140*.dll`, `vcruntime140*.dll` | Giấy phép phân phối lại của Microsoft |
| Các thư viện Rust | Cửa sổ, đọc file, mạng | Danh sách và toàn văn giấy phép nằm trong `THIRD_PARTY_RUST.txt` của bản cài, do `build.ps1` tạo |

Mô hình giọng nói được tải từ Hugging Face trong lần mở đầu tiên, không nằm trong bộ cài.
