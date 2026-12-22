//! Pure-Rust PDF processing engine combining:
//! - `pdfium-render` + Google PDFium (Apache-2.0 / BSD-3-Clause) for crisp rendering,
//!   formula cropping, and Unicode Vietnamese text/figure extraction.
//! - `lopdf` (MIT) for lossless local Split, Merge, Rotate, and selected-page subsetting.
//!
//! Guarantees:
//! - Original source PDF files are NEVER modified or overwritten.
//! - Only one page is rendered at a time; bitmaps are dropped immediately after processing.

use std::collections::BTreeMap;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};

use image::codecs::jpeg::JpegEncoder;
use image::{DynamicImage, ImageFormat, RgbaImage};
use lopdf::{Document as LopdfDocument, Object, ObjectId};
use once_cell::sync::Lazy;
use pdfium_render::prelude::*;

use crate::docx_writer::{write_exact_layout_docx, EditableDocxBuilder, ExactPageImage};
use crate::gemini_math::{recognize_formula_image_gemini, recognize_page_lines_gemini, GeminiKeyPool};
use crate::math_detector::{clean_pdf_text, group_multiline_math_structures, normalize_math_to_latex, LineBlock};
use crate::ocr_engine::recognize_png_bytes_offline;
use crate::page_range::parse_page_range;
use crate::view_features::{apply_visual_mode, VisualMode};

#[derive(Debug, Clone)]
pub struct PdfInfo {
    pub path: PathBuf,
    pub page_count: usize,
    pub file_size_bytes: u64,
    pub page_sizes_pt: Vec<(f64, f64)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageQualityPreset {
    Light, // 150 DPI JPEG
    Print, // 300 DPI PNG
}

impl ImageQualityPreset {
    pub fn dpi(self) -> f32 {
        match self {
            Self::Light => 150.0,
            Self::Print => 300.0,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Light => "Nhẹ (150 DPI JPEG — dung lượng nhỏ, gửi nhanh)",
            Self::Print => "Rõ để in (300 DPI PNG — sắc nét công thức & hình học)",
        }
    }

    pub fn suffix(self) -> &'static str {
        match self {
            Self::Light => "nhe",
            Self::Print => "ro_in",
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct EditableExportStats {
    pub mode: String,
    pub pages_processed: usize,
    pub digital_pages: usize,
    pub ocr_pages: usize,
    pub equations_created: usize,
    pub figures_embedded: usize,
    pub ocr_backend: String,
}

#[derive(Debug, Clone)]
pub struct FormulaRecognitionResult {
    pub latex: String,
    pub raw_text: String,
    pub source: String,
}

struct SendPdfiumPtr(*const Pdfium);
// SAFETY: Every access to `pdfium.dll` is strictly serialized through `PDFIUM_SINGLETON`'s Mutex,
// and the single `Pdfium` instance is initialized at most once and never destroyed mid-process.
unsafe impl Send for SendPdfiumPtr {}
unsafe impl Sync for SendPdfiumPtr {}

static PDFIUM_SINGLETON: Lazy<Mutex<Option<SendPdfiumPtr>>> = Lazy::new(|| Mutex::new(None));

/// RAII exclusive guard over the single process-wide PDFium engine.
/// Prevents concurrent FFI calls into non-thread-safe `pdfium.dll` and eliminates the
/// `FPDF_InitLibrary()` / `FPDF_DestroyLibrary()` teardown race that caused intermittent blank white pages.
pub struct PdfiumGuard {
    _guard: MutexGuard<'static, Option<SendPdfiumPtr>>,
    pdfium: &'static Pdfium,
}

impl PdfiumGuard {
    pub fn pdfium(&self) -> &'static Pdfium {
        self.pdfium
    }
}

impl std::ops::Deref for PdfiumGuard {
    type Target = Pdfium;
    fn deref(&self) -> &Self::Target {
        self.pdfium
    }
}

/// Bind dynamically to `pdfium.dll` (Apache-2.0) searching exe dir, `./pdfium/`, `./`, and system path.
fn bind_pdfium_raw() -> Result<Pdfium, String> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.to_path_buf());
            candidates.push(dir.join("pdfium"));
            // When running `cargo test` from target/debug/deps
            if let Some(parent) = dir.parent() {
                candidates.push(parent.join("pdfium"));
                if let Some(grand) = parent.parent() {
                    candidates.push(grand.join("pdfium"));
                    if let Some(root) = grand.parent() {
                        candidates.push(root.join("pdfium"));
                    }
                }
            }
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.clone());
        candidates.push(cwd.join("pdfium"));
    }

    for dir in &candidates {
        let lib_path = Pdfium::pdfium_platform_library_name_at_path(dir);
        if lib_path.exists() {
            if let Ok(bindings) = Pdfium::bind_to_library(&lib_path) {
                return Ok(Pdfium::new(bindings));
            }
        }
    }

    Pdfium::bind_to_system_library()
        .map(Pdfium::new)
        .map_err(|e| {
            format!(
                "Không tìm thấy thư viện pdfium.dll (Apache-2.0) cạnh file .exe hoặc thư mục pdfium/: {}",
                e
            )
        })
}

/// Acquires exclusive serialized access to the single never-dropped process-wide PDFium instance.
pub fn bind_pdfium() -> Result<PdfiumGuard, String> {
    let mut guard = PDFIUM_SINGLETON
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if guard.is_none() {
        let raw = bind_pdfium_raw()?;
        let leaked: &'static Pdfium = Box::leak(Box::new(raw));
        *guard = Some(SendPdfiumPtr(leaked as *const Pdfium));
    }
    let pdfium = unsafe { &*guard.as_ref().unwrap().0 };
    Ok(PdfiumGuard { _guard: guard, pdfium })
}

/// Loads a PDF safely across Windows Unicode / Vietnamese file paths and transient file locks.
/// Falls back to reading the file via native UTF-16 `std::fs::read` + `load_pdf_from_byte_vec`.
pub fn load_pdf_safe<'a>(pdfium: &'a Pdfium, pdf_path: &Path) -> Result<PdfDocument<'a>, String> {
    if let Ok(doc) = pdfium.load_pdf_from_file(pdf_path, None) {
        return Ok(doc);
    }
    let bytes = std::fs::read(pdf_path)
        .map_err(|e| format!("Không đọc được tệp PDF '{}': {}", pdf_path.display(), e))?;
    pdfium
        .load_pdf_from_byte_vec(bytes, None)
        .map_err(|e| format!("Không mở được PDF: {}", e))
}

pub fn get_pdf_info(pdf_path: &Path) -> Result<PdfInfo, String> {
    let meta = std::fs::metadata(pdf_path).map_err(|e| format!("Không đọc được tệp PDF: {}", e))?;
    let pdfium = bind_pdfium()?;
    let doc = load_pdf_safe(&pdfium, pdf_path)?;
    let count = doc.pages().len() as usize;
    let mut page_sizes_pt = Vec::with_capacity(count);
    for i in 0..count {
        if let Ok(p) = doc.pages().get(i as u16) {
            let w = p.width().value as f64;
            let h = p.height().value as f64;
            page_sizes_pt.push((if w > 10.0 { w } else { 595.0 }, if h > 10.0 { h } else { 842.0 }));
        } else {
            page_sizes_pt.push((595.0, 842.0));
        }
    }
    Ok(PdfInfo {
        path: pdf_path.to_path_buf(),
        page_count: count,
        file_size_bytes: meta.len(),
        page_sizes_pt,
    })
}

/// Render ONLY the single requested page to an RGBA image and free PDFium bitmap immediately.
pub fn render_page_rgba(pdf_path: &Path, page_index: usize, dpi: f32) -> Result<(RgbaImage, f64, f64), String> {
    render_page_rgba_transformed(pdf_path, page_index, dpi, 0, VisualMode::Normal)
}

/// Render a single page with temporary view rotation (0/90/180/270) and live VisualMode filter.
pub fn render_page_rgba_transformed(
    pdf_path: &Path,
    page_index: usize,
    dpi: f32,
    view_rotation_deg: i32,
    visual_mode: VisualMode,
) -> Result<(RgbaImage, f64, f64), String> {
    let (mut dyn_img, w_pt, h_pt) = {
        let pdfium = bind_pdfium()?;
        let doc = load_pdf_safe(&pdfium, pdf_path)?;
        let page = doc
            .pages()
            .get(page_index as u16)
            .map_err(|_| format!("Trang {} không tồn tại.", page_index + 1))?;

        let w_pt = page.width().value as f64;
        let h_pt = page.height().value as f64;
        let target_w = ((w_pt * dpi as f64 / 72.0).round() as i32).max(16);

        let config = PdfRenderConfig::new()
            .set_target_width(target_w)
            .render_form_data(true);
        let bitmap = page
            .render_with_config(&config)
            .map_err(|e| format!("Lỗi dựng ảnh trang {}: {}", page_index + 1, e))?;
        let dyn_img = bitmap.as_image();
        drop(bitmap);
        (dyn_img, w_pt, h_pt)
    };

    let rot = view_rotation_deg.rem_euclid(360);
    let (out_w, out_h) = match rot {
        90 => {
            dyn_img = dyn_img.rotate90();
            (h_pt, w_pt)
        }
        180 => {
            dyn_img = dyn_img.rotate180();
            (w_pt, h_pt)
        }
        270 => {
            dyn_img = dyn_img.rotate270();
            (h_pt, w_pt)
        }
        _ => (w_pt, h_pt),
    };

    let mut rgba = dyn_img.to_rgba8();
    apply_visual_mode(&mut rgba, visual_mode);
    Ok((rgba, out_w, out_h))
}

/// Extract Unicode text within a normalized rectangle (x0, y0, x1, y1 in 0..1 top-down) on a page.
pub fn extract_region_text(
    pdf_path: &Path,
    page_index: usize,
    norm_box: (f32, f32, f32, f32),
) -> Result<String, String> {
    let (mut x0, mut y0, mut x1, mut y1) = norm_box;
    if x0 > x1 {
        std::mem::swap(&mut x0, &mut x1);
    }
    if y0 > y1 {
        std::mem::swap(&mut y0, &mut y1);
    }
    let pdfium = bind_pdfium()?;
    let doc = load_pdf_safe(&pdfium, pdf_path)?;
    let page = doc
        .pages()
        .get(page_index as u16)
        .map_err(|_| format!("Trang {} không tồn tại.", page_index + 1))?;

    let w = page.width().value;
    let h = page.height().value;
    let left = PdfPoints::new(x0.clamp(0.0, 1.0) * w);
    let right = PdfPoints::new(x1.clamp(0.0, 1.0) * w);
    let top = PdfPoints::new((1.0 - y0.clamp(0.0, 1.0)) * h);
    let bottom = PdfPoints::new((1.0 - y1.clamp(0.0, 1.0)) * h);

    let rect = PdfRect::new(bottom, left, top, right);
    let text = page
        .text()
        .map_err(|e| format!("Không đọc được lớp chữ PDF: {}", e))?
        .inside_rect(rect);
    Ok(clean_pdf_text(&text).trim().to_string())
}

/// Crop a normalized box (x0, y0, x1, y1 in 0..1) from a single page at high DPI (300 DPI).
pub fn crop_page_region_png(
    pdf_path: &Path,
    page_index: usize,
    norm_box: (f32, f32, f32, f32),
    dpi: f32,
) -> Result<(Vec<u8>, u32, u32), String> {
    let (mut x0, mut y0, mut x1, mut y1) = norm_box;
    if x0 > x1 {
        std::mem::swap(&mut x0, &mut x1);
    }
    if y0 > y1 {
        std::mem::swap(&mut y0, &mut y1);
    }
    x0 = x0.clamp(0.0, 1.0);
    x1 = x1.clamp(0.0, 1.0);
    y0 = y0.clamp(0.0, 1.0);
    y1 = y1.clamp(0.0, 1.0);

    if (x1 - x0) < 0.005 || (y1 - y0) < 0.005 {
        return Err("Vùng khoanh công thức quá nhỏ. Hãy kéo rộng hơn.".into());
    }

    let (rgba, _, _) = render_page_rgba(pdf_path, page_index, dpi)?;
    let (iw, ih) = rgba.dimensions();
    let px0 = ((x0 * iw as f32).floor() as u32).min(iw.saturating_sub(1));
    let py0 = ((y0 * ih as f32).floor() as u32).min(ih.saturating_sub(1));
    let pw = (((x1 - x0) * iw as f32).ceil() as u32).clamp(1, iw - px0);
    let ph = (((y1 - y0) * ih as f32).ceil() as u32).clamp(1, ih - py0);

    let cropped = DynamicImage::ImageRgba8(rgba).crop_imm(px0, py0, pw, ph);
    let mut png_bytes = Vec::new();
    cropped
        .write_to(&mut Cursor::new(&mut png_bytes), ImageFormat::Png)
        .map_err(|e| format!("Lỗi mã hóa ảnh vùng công thức: {}", e))?;

    Ok((png_bytes, pw, ph))
}

fn ensure_safe_output_path(output_path: PathBuf, sources: &[&Path]) -> Result<PathBuf, String> {
    if let Some(parent) = output_path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("Không tạo được thư mục lưu: {}", e))?;
    }
    let out_norm = output_path.to_string_lossy().to_lowercase();
    let collides = sources
        .iter()
        .any(|s| s.to_string_lossy().to_lowercase() == out_norm);
    if collides {
        let stem = output_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("output");
        let ext = output_path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("pdf");
        return Ok(output_path.with_file_name(format!("{}_ketqua.{}", stem, ext)));
    }
    Ok(output_path)
}

/// Split / extract selected pages into a new PDF (pure Rust via `lopdf`), preserving original PDF.
pub fn split_pdf<F>(
    pdf_path: &Path,
    page_spec: &str,
    output_dir: &Path,
    output_name: Option<&str>,
    cancel_flag: &AtomicBool,
    mut on_progress: F,
) -> Result<PathBuf, String>
where
    F: FnMut(usize, usize, String),
{
    let mut doc = LopdfDocument::load(pdf_path).map_err(|e| format!("Không mở được PDF: {}", e))?;
    let total_pages = doc.get_pages().len();
    let selected = parse_page_range(page_spec, total_pages)?;
    let selected_1based: std::collections::HashSet<u32> =
        selected.iter().map(|&idx| (idx + 1) as u32).collect();

    if cancel_flag.load(Ordering::Relaxed) {
        return Err("CANCELLED".into());
    }

    on_progress(1, 2, format!("Đang tách {}/{} trang...", selected.len(), total_pages));

    let to_delete: Vec<u32> = (1..=(total_pages as u32))
        .filter(|p| !selected_1based.contains(p))
        .collect();
    if !to_delete.is_empty() {
        doc.delete_pages(&to_delete);
        doc.prune_objects();
    }

    let stem = pdf_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("tai_lieu");
    let fname = output_name
        .map(|s| s.to_string())
        .unwrap_or_else(|| format!("{}_tach_{}trang.pdf", stem, selected.len()));
    let out_path = ensure_safe_output_path(output_dir.join(fname), &[pdf_path])?;

    if cancel_flag.load(Ordering::Relaxed) {
        return Err("CANCELLED".into());
    }

    doc.save(&out_path)
        .map_err(|e| format!("Không lưu được PDF đã tách: {}", e))?;
    on_progress(2, 2, format!("Đã tách trang xong: {}", out_path.display()));
    Ok(out_path)
}

/// Rotate selected pages clockwise by 90/180/270 degrees (pure Rust via `lopdf`), preserving original PDF.
pub fn rotate_pdf_pages<F>(
    pdf_path: &Path,
    page_spec: &str,
    angle: i64,
    output_dir: &Path,
    output_name: Option<&str>,
    cancel_flag: &AtomicBool,
    mut on_progress: F,
) -> Result<PathBuf, String>
where
    F: FnMut(usize, usize, String),
{
    if angle % 90 != 0 {
        return Err("Góc xoay phải là bội số của 90 độ (90, 180, 270).".into());
    }

    let mut doc = LopdfDocument::load(pdf_path).map_err(|e| format!("Không mở được PDF: {}", e))?;
    let pages_map = doc.get_pages();
    let total_pages = pages_map.len();
    let selected = parse_page_range(page_spec, total_pages)?;
    let total_sel = selected.len();

    for (step, &page_idx) in selected.iter().enumerate() {
        if cancel_flag.load(Ordering::Relaxed) {
            return Err("CANCELLED".into());
        }
        let page_num = (page_idx + 1) as u32;
        if let Some(&page_id) = pages_map.get(&page_num) {
            if let Ok(dict) = doc.get_object_mut(page_id).and_then(Object::as_dict_mut) {
                let current = dict
                    .get(b"Rotate")
                    .ok()
                    .and_then(|o| o.as_i64().ok())
                    .unwrap_or(0);
                let new_rot = (current + angle).rem_euclid(360);
                dict.set("Rotate", Object::Integer(new_rot));
            }
        }
        on_progress(
            step + 1,
            total_sel,
            format!("Đang xoay trang {} ({}/{})...", page_num, step + 1, total_sel),
        );
    }

    let stem = pdf_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("tai_lieu");
    let fname = output_name
        .map(|s| s.to_string())
        .unwrap_or_else(|| format!("{}_xoay_{}do.pdf", stem, angle));
    let out_path = ensure_safe_output_path(output_dir.join(fname), &[pdf_path])?;

    doc.save(&out_path)
        .map_err(|e| format!("Không lưu được PDF đã xoay: {}", e))?;
    Ok(out_path)
}

/// Merge multiple PDFs in order into a new PDF (pure Rust via `lopdf`), preserving all originals.
pub fn merge_pdfs<F>(
    pdf_paths: &[PathBuf],
    output_dir: &Path,
    output_name: Option<&str>,
    cancel_flag: &AtomicBool,
    mut on_progress: F,
) -> Result<PathBuf, String>
where
    F: FnMut(usize, usize, String),
{
    if pdf_paths.len() < 2 {
        return Err("Cần chọn ít nhất 2 tệp PDF để ghép.".into());
    }

    let mut max_id = 1u32;
    let mut documents_pages: BTreeMap<ObjectId, Object> = BTreeMap::new();
    let mut documents_objects: BTreeMap<ObjectId, Object> = BTreeMap::new();
    let mut merged = LopdfDocument::with_version("1.5");
    let total = pdf_paths.len();

    for (step, path) in pdf_paths.iter().enumerate() {
        if cancel_flag.load(Ordering::Relaxed) {
            return Err("CANCELLED".into());
        }
        on_progress(
            step + 1,
            total,
            format!(
                "Đang ghép ({}/{}): {}",
                step + 1,
                total,
                path.file_name().and_then(|n| n.to_str()).unwrap_or("")
            ),
        );

        let mut doc = LopdfDocument::load(path)
            .map_err(|e| format!("Không đọc được {}: {}", path.display(), e))?;
        doc.renumber_objects_with(max_id);
        max_id = doc.max_id + 1;

        for (_, object_id) in doc.get_pages() {
            if let Ok(obj) = doc.get_object(object_id) {
                documents_pages.insert(object_id, obj.to_owned());
            }
        }
        documents_objects.extend(doc.objects);
    }

    let mut catalog_object: Option<(ObjectId, Object)> = None;
    let mut pages_object: Option<(ObjectId, Object)> = None;

    for (object_id, object) in documents_objects.iter() {
        match object.type_name().unwrap_or("") {
            "Catalog" => {
                if catalog_object.is_none() {
                    catalog_object = Some((*object_id, object.clone()));
                }
            }
            "Pages" => {
                if let Ok(dictionary) = object.as_dict() {
                    let mut dictionary = dictionary.clone();
                    if let Some((_, ref existing)) = pages_object {
                        if let Ok(old_dict) = existing.as_dict() {
                            dictionary.extend(old_dict);
                        }
                    }
                    pages_object = Some((
                        pages_object.as_ref().map(|(id, _)| *id).unwrap_or(*object_id),
                        Object::Dictionary(dictionary),
                    ));
                }
            }
            "Page" | "Outlines" | "Outline" => {}
            _ => {
                merged.objects.insert(*object_id, object.clone());
            }
        }
    }

    let (pages_id, pages_obj) = pages_object.ok_or("Không tìm thấy cây trang (/Pages) trong PDF.")?;
    let (catalog_id, catalog_obj) = catalog_object.ok_or("Không tìm thấy Catalog trong PDF.")?;

    for (object_id, object) in documents_pages.iter() {
        if let Ok(dictionary) = object.as_dict() {
            let mut dictionary = dictionary.clone();
            dictionary.set("Parent", pages_id);
            merged.objects.insert(*object_id, Object::Dictionary(dictionary));
        }
    }

    if let Ok(dictionary) = pages_obj.as_dict() {
        let mut dictionary = dictionary.clone();
        dictionary.set("Count", documents_pages.len() as u32);
        dictionary.set(
            "Kids",
            documents_pages
                .keys()
                .map(|&id| Object::Reference(id))
                .collect::<Vec<_>>(),
        );
        merged.objects.insert(pages_id, Object::Dictionary(dictionary));
    }

    if let Ok(dictionary) = catalog_obj.as_dict() {
        let mut dictionary = dictionary.clone();
        dictionary.set("Pages", pages_id);
        dictionary.remove(b"Outlines");
        merged.objects.insert(catalog_id, Object::Dictionary(dictionary));
    }

    merged.trailer.set("Root", catalog_id);
    merged.max_id = merged.objects.len() as u32;
    merged.renumber_objects();
    merged.adjust_zero_pages();

    let refs: Vec<&Path> = pdf_paths.iter().map(|p| p.as_path()).collect();
    let out_path = ensure_safe_output_path(
        output_dir.join(output_name.unwrap_or("pdf_da_ghep.pdf")),
        &refs,
    )?;
    merged
        .save(&out_path)
        .map_err(|e| format!("Không lưu được PDF đã ghép: {}", e))?;
    Ok(out_path)
}

/// Extract ONLY the selected pages into an in-memory PDF byte buffer.
pub fn extract_selected_pages_to_bytes(pdf_path: &Path, indices: &[usize]) -> Result<Vec<u8>, String> {
    let mut doc = LopdfDocument::load(pdf_path).map_err(|e| format!("Không mở được PDF: {}", e))?;
    let total = doc.get_pages().len();
    let keep: std::collections::HashSet<u32> = indices.iter().map(|&i| (i + 1) as u32).collect();
    let del: Vec<u32> = (1..=(total as u32)).filter(|p| !keep.contains(p)).collect();
    if !del.is_empty() {
        doc.delete_pages(&del);
        doc.prune_objects();
    }
    let mut buf = Vec::new();
    doc.save_to(&mut buf)
        .map_err(|e| format!("Lỗi tạo PDF con: {}", e))?;
    Ok(buf)
}

/// Mode 1: Export selected PDF pages to Word (.docx) preserving exact layout (100% offline).
pub fn export_pdf_to_word_exact<F>(
    pdf_path: &Path,
    page_spec: &str,
    output_dir: &Path,
    quality: ImageQualityPreset,
    output_name: Option<&str>,
    cancel_flag: &AtomicBool,
    mut on_progress: F,
) -> Result<PathBuf, String>
where
    F: FnMut(usize, usize, String),
{
    let pdfium = bind_pdfium()?;
    let doc = load_pdf_safe(&pdfium, pdf_path)?;
    let total_pdf = doc.pages().len() as usize;
    let indices = parse_page_range(page_spec, total_pdf)?;
    let total = indices.len();

    let mut page_images: Vec<ExactPageImage> = Vec::with_capacity(total);
    let dpi = quality.dpi();

    for (step, &page_idx) in indices.iter().enumerate() {
        if cancel_flag.load(Ordering::Relaxed) {
            return Err("CANCELLED".into());
        }
        on_progress(
            step + 1,
            total,
            format!(
                "Đang dựng ảnh trang {} ({}/{}, {} DPI)...",
                page_idx + 1,
                step + 1,
                total,
                dpi as u32
            ),
        );

        let page = doc
            .pages()
            .get(page_idx as u16)
            .map_err(|_| format!("Không đọc được trang {}", page_idx + 1))?;
        let w_pt = page.width().value as f64;
        let h_pt = page.height().value as f64;
        let target_w = ((w_pt * dpi as f64 / 72.0).round() as i32).max(16);

        let config = PdfRenderConfig::new()
            .set_target_width(target_w)
            .render_form_data(true);
        let bitmap = page
            .render_with_config(&config)
            .map_err(|e| format!("Lỗi dựng ảnh trang {}: {}", page_idx + 1, e))?;
        let dyn_img = bitmap.as_image();
        drop(bitmap);

        let (ext, bytes) = match quality {
            ImageQualityPreset::Print => {
                let mut buf = Vec::new();
                dyn_img
                    .write_to(&mut Cursor::new(&mut buf), ImageFormat::Png)
                    .map_err(|e| format!("Lỗi mã hóa PNG: {}", e))?;
                ("png", buf)
            }
            ImageQualityPreset::Light => {
                let rgb = dyn_img.to_rgb8();
                let mut buf = Vec::new();
                let mut enc = JpegEncoder::new_with_quality(&mut buf, 82);
                enc.encode_image(&rgb)
                    .map_err(|e| format!("Lỗi mã hóa JPEG: {}", e))?;
                ("jpg", buf)
            }
        };
        drop(dyn_img);

        page_images.push(ExactPageImage {
            width_pt: w_pt,
            height_pt: h_pt,
            ext,
            bytes,
        });
    }

    if cancel_flag.load(Ordering::Relaxed) {
        return Err("CANCELLED".into());
    }

    let stem = pdf_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("tai_lieu");
    let fname = output_name
        .map(|s| s.to_string())
        .unwrap_or_else(|| format!("{}_giu_nguyen_trang_{}.docx", stem, quality.suffix()));
    let out_path = output_dir.join(fname);

    write_exact_layout_docx(&out_path, &page_images)?;
    Ok(out_path)
}

/// Detect significant vector geometry or embedded figure regions on a digital PDFium page.
fn detect_figure_boxes_pdfium(page: &PdfPage) -> Vec<(f32, f32, f32, f32)> {
    let w_pt = page.width().value.max(1.0);
    let h_pt = page.height().value.max(1.0);
    let page_area = w_pt * h_pt;

    // Collect non-trivial path rects and non-full-page image rects in top-down normalized coordinates (0..1)
    let mut raw_rects: Vec<(f32, f32, f32, f32)> = Vec::new();
    let mut img_rects: Vec<(f32, f32, f32, f32)> = Vec::new();

    for obj in page.objects().iter() {
        let Ok(bounds) = obj.bounds() else { continue };
        let bw = (bounds.right().value - bounds.left().value).abs();
        let bh = (bounds.top().value - bounds.bottom().value).abs();
        let area_ratio = (bw * bh) / page_area;

        // Convert PDF bottom-left origin to top-down normalized coordinates
        let nx0 = (bounds.left().value / w_pt).clamp(0.0, 1.0);
        let nx1 = (bounds.right().value / w_pt).clamp(0.0, 1.0);
        let ny0 = (1.0 - (bounds.top().value / h_pt)).clamp(0.0, 1.0);
        let ny1 = (1.0 - (bounds.bottom().value / h_pt)).clamp(0.0, 1.0);

        match obj.object_type() {
            PdfPageObjectType::Image => {
                if area_ratio > 0.01 && area_ratio < 0.78 && bw > 40.0 && bh > 40.0 {
                    img_rects.push((nx0, ny0, nx1, ny1));
                }
            }
            PdfPageObjectType::Path => {
                if (bw < 3.0 && bh < 3.0) || (bh < 3.0 && bw > w_pt * 0.65) || area_ratio > 0.80 {
                    continue;
                }
                raw_rects.push((nx0, ny0, nx1, ny1));
            }
            _ => {}
        }
    }

    // Cluster nearby vector paths into figure boxes
    let mut merged: Vec<(f32, f32, f32, f32)> = Vec::new();
    let pad_x = 16.0 / w_pt;
    let pad_y = 16.0 / h_pt;
    for r in raw_rects {
        let mut hit = false;
        for m in &mut merged {
            let intersects = !(r.2 + pad_x < m.0 || r.0 - pad_x > m.2 || r.3 + pad_y < m.1 || r.1 - pad_y > m.3);
            if intersects {
                m.0 = m.0.min(r.0);
                m.1 = m.1.min(r.1);
                m.2 = m.2.max(r.2);
                m.3 = m.3.max(r.3);
                hit = true;
                break;
            }
        }
        if !hit {
            merged.push(r);
        }
    }

    for m in merged {
        let bw = (m.2 - m.0) * w_pt;
        let bh = (m.3 - m.1) * h_pt;
        if bw >= 55.0 && bh >= 45.0 && ((bw * bh) / page_area) < 0.65 {
            img_rects.push(m);
        }
    }
    img_rects
}

/// Mode 2: Export selected PDF pages to Editable Word (.docx) with native MS Equations (OMML).
/// Supports both 100% Offline mode and Google Gemini Multimodal AI mode (auto-selecting API key).
pub fn export_pdf_to_word_editable<F>(
    pdf_path: &Path,
    page_spec: &str,
    output_dir: &Path,
    output_name: Option<&str>,
    use_gemini: bool,
    gemini_pool: Option<&GeminiKeyPool>,
    include_figures: bool,
    cancel_flag: &AtomicBool,
    mut on_progress: F,
) -> Result<(PathBuf, EditableExportStats), String>
where
    F: FnMut(usize, usize, String),
{
    let total_pdf = {
        let pdfium = bind_pdfium()?;
        let doc = load_pdf_safe(&pdfium, pdf_path)?;
        doc.pages().len() as usize
    };
    let indices = parse_page_range(page_spec, total_pdf)?;
    let total = indices.len();

    let stem = pdf_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("tai_lieu");
    let tag = if use_gemini { "gemini_omml" } else { "chinh_sua_omml" };
    let fname = output_name
        .map(|s| s.to_string())
        .unwrap_or_else(|| format!("{}_{}.docx", stem, tag));
    let out_path = output_dir.join(fname);

    // Opt-in Google Gemini Multimodal AI mode -> Editable Word (.docx) with native OMML Equations
    if use_gemini {
        let pool = gemini_pool
            .ok_or_else(|| "Chưa cung cấp Gemini API key để nhận dạng công thức.".to_string())?;
        pool.validate()?;

        let mut builder = EditableDocxBuilder::new();
        let mut stats = EditableExportStats {
            mode: "gemini".into(),
            ..Default::default()
        };

        for (step, &page_idx) in indices.iter().enumerate() {
            if cancel_flag.load(Ordering::Relaxed) {
                return Err("CANCELLED".into());
            }
            if step > 0 {
                builder.add_page_break();
            }

            on_progress(
                step + 1,
                total,
                format!(
                    "Gemini AI đang nhận dạng tiếng Việt & công thức trang {} ({}/{})...",
                    page_idx + 1,
                    step + 1,
                    total
                ),
            );

            // Render page PNG & optionally crop figures while holding PDFium lock briefly,
            // then RELEASE the lock before calling Gemini over HTTP!
            let (png_bytes, figs_png) = {
                let pdfium = bind_pdfium()?;
                let doc = load_pdf_safe(&pdfium, pdf_path)?;
                let page = doc
                    .pages()
                    .get(page_idx as u16)
                    .map_err(|_| format!("Không đọc được trang {}", page_idx + 1))?;
                let w_pt = page.width().value as f64;
                let target_w = ((w_pt * 220.0 / 72.0).round() as i32).clamp(300, 2200);
                let cfg = PdfRenderConfig::new()
                    .set_target_width(target_w)
                    .render_form_data(true);
                let bitmap = page
                    .render_with_config(&cfg)
                    .map_err(|e| format!("Lỗi dựng ảnh trang {}: {}", page_idx + 1, e))?;
                let dyn_img = bitmap.as_image();
                drop(bitmap);

                let mut page_png = Vec::new();
                dyn_img
                    .write_to(&mut Cursor::new(&mut page_png), ImageFormat::Png)
                    .map_err(|e| format!("Lỗi mã hóa ảnh PNG: {}", e))?;

                let mut cropped_figs = Vec::new();
                if include_figures {
                    let figs = detect_figure_boxes_pdfium(&page);
                    let (iw, ih) = (dyn_img.width(), dyn_img.height());
                    for (fx0, fy0, fx1, fy1) in figs {
                        let pad = 0.015f32;
                        let x0 = ((fx0 - pad).max(0.0) * iw as f32).floor() as u32;
                        let y0 = ((fy0 - pad).max(0.0) * ih as f32).floor() as u32;
                        let x1 = (((fx1 + pad).min(1.0) * iw as f32).ceil() as u32).min(iw);
                        let y1 = (((fy1 + pad).min(1.0) * ih as f32).ceil() as u32).min(ih);
                        if x1 > x0 + 10 && y1 > y0 + 10 {
                            let crop = dyn_img.crop_imm(x0, y0, x1 - x0, y1 - y0);
                            let mut png_buf = Vec::new();
                            if crop.write_to(&mut Cursor::new(&mut png_buf), ImageFormat::Png).is_ok() {
                                let aspect = (y1 - y0) as f64 / (x1 - x0) as f64;
                                let fig_w_pt = ((fx1 - fx0) as f64 * w_pt).clamp(110.0, 390.0);
                                let fig_h_pt = fig_w_pt * aspect;
                                cropped_figs.push((png_buf, fig_w_pt, fig_h_pt));
                            }
                        }
                    }
                }
                (page_png, cropped_figs)
            };

            let (lines, backend_label) = recognize_page_lines_gemini(&png_bytes, pool)?;
            stats.ocr_backend = backend_label;
            builder.add_lines(&lines);
            for (png_buf, fw, fh) in figs_png {
                builder.add_inline_png(png_buf, fw, fh);
            }
            stats.ocr_pages += 1;
            stats.pages_processed += 1;
        }

        if cancel_flag.load(Ordering::Relaxed) {
            return Err("CANCELLED".into());
        }
        stats.equations_created = builder.equations_created;
        stats.figures_embedded = builder.figures_embedded;
        builder.save(&out_path)?;
        return Ok((out_path, stats));
    }

    // 100% Offline Editable Word mode (PDFium text/figures + offline OCR for scanned pages + Rust OMML)
    let pdfium = bind_pdfium()?;
    let doc = load_pdf_safe(&pdfium, pdf_path)?;
    let mut builder = EditableDocxBuilder::new();
    let mut stats = EditableExportStats {
        mode: "offline".into(),
        ..Default::default()
    };

    for (step, &page_idx) in indices.iter().enumerate() {
        if cancel_flag.load(Ordering::Relaxed) {
            return Err("CANCELLED".into());
        }
        if step > 0 {
            builder.add_page_break();
        }

        let page = doc
            .pages()
            .get(page_idx as u16)
            .map_err(|_| format!("Không đọc được trang {}", page_idx + 1))?;

        let raw_text = page
            .text()
            .map(|t| clean_pdf_text(&t.all()))
            .unwrap_or_default();
        let non_ws_len = raw_text.chars().filter(|c| !c.is_whitespace()).count();

        if non_ws_len >= 15 {
            on_progress(
                step + 1,
                total,
                format!(
                    "Trang {}/{}: Trích xuất chữ tiếng Việt & công thức OMML ({}/{})...",
                    page_idx + 1,
                    total_pdf,
                    step + 1,
                    total
                ),
            );
            let lines: Vec<String> = raw_text
                .lines()
                .map(|l| l.trim().to_string())
                .filter(|l| !l.is_empty())
                .collect();
            builder.add_lines(&lines);
            stats.digital_pages += 1;

            if include_figures {
                let figs = detect_figure_boxes_pdfium(&page);
                if !figs.is_empty() {
                    let w_pt = page.width().value as f64;
                    let target_w = ((w_pt * 200.0 / 72.0).round() as i32).max(16);
                    let cfg = PdfRenderConfig::new().set_target_width(target_w);
                    if let Ok(bitmap) = page.render_with_config(&cfg) {
                        let dyn_img = bitmap.as_image();
                        drop(bitmap);
                        let (iw, ih) = (dyn_img.width(), dyn_img.height());
                        for (fx0, fy0, fx1, fy1) in figs {
                            let pad = 0.015f32;
                            let x0 = ((fx0 - pad).max(0.0) * iw as f32).floor() as u32;
                            let y0 = ((fy0 - pad).max(0.0) * ih as f32).floor() as u32;
                            let x1 = (((fx1 + pad).min(1.0) * iw as f32).ceil() as u32).min(iw);
                            let y1 = (((fy1 + pad).min(1.0) * ih as f32).ceil() as u32).min(ih);
                            if x1 > x0 + 10 && y1 > y0 + 10 {
                                let crop = dyn_img.crop_imm(x0, y0, x1 - x0, y1 - y0);
                                let mut png_buf = Vec::new();
                                if crop
                                    .write_to(&mut Cursor::new(&mut png_buf), ImageFormat::Png)
                                    .is_ok()
                                {
                                    let aspect = (y1 - y0) as f64 / (x1 - x0) as f64;
                                    let fig_w_pt = ((fx1 - fx0) as f64 * w_pt).clamp(110.0, 390.0);
                                    let fig_h_pt = fig_w_pt * aspect;
                                    builder.add_inline_png(png_buf, fig_w_pt, fig_h_pt);
                                }
                            }
                        }
                    }
                }
            }
        } else {
            on_progress(
                step + 1,
                total,
                format!(
                    "Trang {} (trang scan): Đang chạy OCR offline ({}/{})...",
                    page_idx + 1,
                    step + 1,
                    total
                ),
            );
            let w_pt = page.width().value as f64;
            let target_w = ((w_pt * 250.0 / 72.0).round() as i32).max(16);
            let cfg = PdfRenderConfig::new().set_target_width(target_w);
            let bitmap = page
                .render_with_config(&cfg)
                .map_err(|e| format!("Lỗi dựng ảnh OCR trang {}: {}", page_idx + 1, e))?;
            let dyn_img = bitmap.as_image();
            drop(bitmap);

            let mut png_bytes = Vec::new();
            dyn_img
                .write_to(&mut Cursor::new(&mut png_bytes), ImageFormat::Png)
                .map_err(|e| format!("Lỗi mã hóa ảnh OCR: {}", e))?;
            drop(dyn_img);

            let ocr_res = recognize_png_bytes_offline(&png_bytes)?;
            stats.ocr_backend = ocr_res.backend;
            builder.add_lines(&ocr_res.lines);
            stats.ocr_pages += 1;
        }

        stats.pages_processed += 1;
    }

    if cancel_flag.load(Ordering::Relaxed) {
        return Err("CANCELLED".into());
    }

    stats.equations_created = builder.equations_created;
    stats.figures_embedded = builder.figures_embedded;
    builder.save(&out_path)?;
    Ok((out_path, stats))
}

/// Recognize a cropped formula PNG image (Google Gemini AI online OR offline OCR fallback).
pub fn recognize_cropped_formula(
    png_bytes: &[u8],
    use_gemini: bool,
    gemini_pool: Option<&GeminiKeyPool>,
) -> Result<FormulaRecognitionResult, String> {
    if use_gemini {
        let pool = gemini_pool
            .ok_or_else(|| "Vui lòng nhập ít nhất 1 Gemini API key.".to_string())?;
        let res = recognize_formula_image_gemini(png_bytes, pool)?;
        return Ok(FormulaRecognitionResult {
            latex: res.latex,
            raw_text: res.text,
            source: format!("Gemini {} ({})", res.model, res.key_hint),
        });
    }

    let ocr = recognize_png_bytes_offline(png_bytes)?;
    let raw_text = ocr.lines.join("\n");
    let latex = if ocr.lines.len() >= 2 {
        let grouped = group_multiline_math_structures(&ocr.lines);
        if grouped.len() == 1 {
            match &grouped[0] {
                LineBlock::DisplayMath(l) => l.clone(),
                LineBlock::Line(l) => normalize_math_to_latex(l),
            }
        } else {
            normalize_math_to_latex(&ocr.lines.join(" "))
        }
    } else {
        normalize_math_to_latex(&raw_text)
    };

    Ok(FormulaRecognitionResult {
        latex,
        raw_text,
        source: format!("Offline ({})", ocr.backend),
    })
}
