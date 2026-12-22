# Giấy phép các thư viện mã nguồn mở đi kèm (100% giấy phép thoáng — cho/tặng tự do)

Ứng dụng **PDF Math Studio (Pure Rust)** được phát hành theo giấy phép **MIT** và **KHÔNG sử dụng bất kỳ thư viện AGPL/GPL nào**. Bạn có thể tự do sao chép, tặng bạn bè, chia sẻ tệp `.exe` hoặc tùy biến mà không bị ràng buộc công khai mã nguồn.

| Thành phần | Vai trò | Giấy phép |
|---|---|---|
| **PDFium** (`pdfium.dll` — Google/Chromium) | Dựng ảnh xem trước, xuất Word giữ nguyên trang, cắt vùng công thức, trích xuất văn bản Unicode | Apache-2.0 / BSD-3-Clause (xem tệp `LICENSE_PDFIUM.txt`) |
| `pdfium-render` | Liên kết động PDFium trong Rust | MIT / Apache-2.0 |
| `lopdf` | Tách trang, ghép PDF, xoay trang, trích các trang chọn trên máy | MIT |
| `eframe` & `egui` | Giao diện một cửa sổ tiếng Việt native | MIT / Apache-2.0 |
| `rfd` | Hộp thoại chọn tệp & thư mục gốc của Windows | MIT |
| `zip` | Tạo và kiểm tra tệp Word OOXML (`.docx`) | MIT |
| `image` | Mã hóa ảnh PNG (Rõ để in) / JPEG (Nhẹ) | MIT / Apache-2.0 |
| `ureq` | Gửi yêu cầu HTTPS tới Mathpix (chỉ khi người dùng chủ động bật) | MIT / Apache-2.0 |
| `serde`, `serde_json`, `base64`, `regex` | Xử lý dữ liệu JSON và nhận dạng công thức | MIT / Apache-2.0 |
