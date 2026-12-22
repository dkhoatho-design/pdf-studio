# PDF Studio v3.0 — 100% Pure Rust (MIT License)

Trình đọc **PDF / EPUB / MOBI / DOCX**, quản lý thư viện sách, đọc thành tiếng (TTS) và xuất **Word công thức Toán (MS Equation OMML)** viết hoàn toàn bằng **Rust**, giao diện tone **Cam ấm (`#EA580C`)**, không sử dụng bất kỳ thư viện AGPL/GPL nào.

## Tính năng nổi bật

- **Đa định dạng**: Đọc mượt **PDF**, **EPUB**, **MOBI** và **DOCX** với cache ảnh bìa, thư viện sách theo bộ sưu tập và lịch sử đọc gần đây.
- **Trình đọc PDF tối ưu**:
  - Thanh công cụ icon vector sắc nét, cột trang thu nhỏ, kéo thả tệp trực tiếp vào cửa sổ.
  - Cuộn trang liên tục mượt mà (`Scroll`, `Hand Pan`, `Ctrl + lăn chuột` để zoom) và nạp trước (prefetch) các trang lân cận.
  - Chế độ xem bảo vệ mắt, đếm từ, chọn văn bản, xoay trang.
- **Đọc thành tiếng (TTS)**: Hỗ trợ TTS hệ thống Windows, Azure TTS (tùy chọn), và **Neural TTS (Piper ONNX)** kèm xử lý âm thanh DSP (`audio_dsp.rs`).
- **In & Xem trước in (`Ctrl+P`)**: Tự động liệt kê máy in trên Windows, xem trước từng tờ in (Màu/Trắng đen, Dọc/Ngang, vừa khít trang, phạm vi trang).
- **Thao tác PDF cục bộ (`lopdf` MIT + `PDFium` Apache-2.0)**: Tách trang, ghép nhiều PDF, xoay trang (90°/180°/270°), luôn giữ nguyên tệp gốc.
- **Xuất Word (`.docx`) 2 chế độ**:
  - **Giữ nguyên trang (Offline)**: Đúng tỉ lệ & chiều dọc/ngang, tùy chọn **150 DPI** (nhẹ) hoặc **300 DPI** (in rõ).
  - **Chỉnh sửa được (OMML + OCR)**: Văn bản thành đoạn Word, công thức thành phương trình **MS Equation (OMML)** gốc sửa trực tiếp được; hỗ trợ OCR offline (Tesseract / Windows OCR) và **Gemini / Mathpix** tùy chọn khi người dùng nhập API key riêng.

## Cài đặt & Chạy từ mã nguồn

Yêu cầu: **Rust stable** (Windows) và `pdfium/pdfium.dll` (đã kèm trong thư mục `pdfium/`).

```powershell
# Kiểm tra và chạy kiểm thử (unit + integration)
cargo test

# Chạy ứng dụng (bản debug)
cargo run --bin PDFStudio

# Tự kiểm tra nhanh các mô-đun cốt lõi
cargo run --bin PDFStudio -- --self-check
```

## Đóng gói bản phát hành (Windows)

```powershell
# Tùy chọn: nếu dùng windres/dlltool ngoài PATH
# $env:WINDRES = "C:\path\to\windres.exe"
# $env:DLLTOOL_DIR = "C:\path\to\dlltool_dir"

.\build_all.ps1
```

Script tạo ra 2 gói trong `release_gift/` (nên tải lên mục **GitHub Releases**, không commit vào git):
1. `PDFStudio_Setup.exe` — trình cài đặt tự động 1 tệp duy nhất (dùng feature `installer`).
2. `PDFStudio_v3_0_Portable.zip` — bản portable giải nén chạy ngay.

## Giấy phép

Phát hành theo giấy phép **MIT** — xem [LICENSE](LICENSE) và [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md).
Tệp nhị phân **PDFium** thuộc giấy phép **Apache-2.0 / BSD-3-Clause** của Google/Chromium (xem `pdfium/LICENSE`).
