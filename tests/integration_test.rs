//! End-to-end Rust quality verification using the 3 real exam PDFs:
//! 1. 01_de_tu_word.pdf       (Word-exported digital Vietnamese exam)
//! 2. 02_de_scan.pdf          (Scanned image-only PDF -> offline OCR + OMML)
//! 3. 03_de_toan_hinh_hoc.pdf (Complex math + vector geometry + mixed Portrait/Landscape)
//!
//! Includes direct OMML editability verification: opens generated .docx ZIP, edits
//! a fraction numerator (<m:num>), an exponent (<m:sup>), and a matrix cell (<m:m>/<m:mr>/<m:e>),
//! rewrites the .docx, and confirms valid persistence!

use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use pdf_math_studio::docx_writer::export_formulas_to_docx;
use pdf_math_studio::pdf_engine::{
    crop_page_region_png, export_pdf_to_word_editable, export_pdf_to_word_exact,
    extract_region_text, get_pdf_info, merge_pdfs, render_page_rgba_transformed,
    rotate_pdf_pages, split_pdf, ImageQualityPreset,
};
use pdf_math_studio::print_engine::{list_installed_printers, render_print_preview_page};
use pdf_math_studio::view_features::{
    compute_word_count, detect_tts_language, extract_all_pages_text, list_installed_tts_voices,
    TtsLanguage, VisualMode,
};
use zip::write::SimpleFileOptions;
use zip::{ZipArchive, ZipWriter};

fn sample_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("sample_pdfs")
}

fn read_docx_document_xml(docx_path: &Path) -> String {
    let f = File::open(docx_path).expect("open docx");
    let mut zip = ZipArchive::new(f).expect("valid docx zip");
    let mut doc_xml = zip.by_name("word/document.xml").expect("word/document.xml");
    let mut content = String::new();
    doc_xml.read_to_string(&mut content).expect("read document.xml");
    content
}

fn make_temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("pdf_math_rs_test_{}_{}", name, std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn test_local_pdf_ops_preserve_original() {
    let samples = sample_dir();
    let word_pdf = samples.join("01_de_tu_word.pdf");
    let geom_pdf = samples.join("03_de_toan_hinh_hoc.pdf");
    let out = make_temp_dir("pdf_ops");
    let cancel = AtomicBool::new(false);

    let orig_bytes = std::fs::read(&word_pdf).unwrap();

    // Split "1, 3" -> 2 pages
    let split_out = split_pdf(&word_pdf, "1, 3", &out, None, &cancel, |_, _, _| {}).unwrap();
    assert_eq!(get_pdf_info(&split_out).unwrap().page_count, 2);

    // Rotate page 2 by 90°
    let rot_out = rotate_pdf_pages(&word_pdf, "2", 90, &out, None, &cancel, |_, _, _| {}).unwrap();
    assert_eq!(get_pdf_info(&rot_out).unwrap().page_count, 3);

    // Merge 3 + 2 = 5 pages
    let merged_out = merge_pdfs(&[word_pdf.clone(), geom_pdf], &out, None, &cancel, |_, _, _| {}).unwrap();
    assert_eq!(get_pdf_info(&merged_out).unwrap().page_count, 5);

    // Original PDF byte-for-byte untouched
    assert_eq!(std::fs::read(&word_pdf).unwrap(), orig_bytes);
}

#[test]
fn test_word_exact_layout_portrait_landscape_and_quality() {
    let geom_pdf = sample_dir().join("03_de_toan_hinh_hoc.pdf");
    let out = make_temp_dir("word_exact");
    let cancel = AtomicBool::new(false);

    let light = export_pdf_to_word_exact(&geom_pdf, "", &out, ImageQualityPreset::Light, None, &cancel, |_, _, _| {}).unwrap();
    let print = export_pdf_to_word_exact(&geom_pdf, "", &out, ImageQualityPreset::Print, None, &cancel, |_, _, _| {}).unwrap();

    let light_sz = std::fs::metadata(&light).unwrap().len();
    let print_sz = std::fs::metadata(&print).unwrap().len();
    assert!(light_sz < print_sz, "Light ({}) must be smaller than Print ({})", light_sz, print_sz);

    let xml = read_docx_document_xml(&print);
    assert!(xml.contains("w:orient=\"portrait\""), "Page 1 must be portrait");
    assert!(xml.contains("w:orient=\"landscape\""), "Page 2 must be landscape");
}

#[test]
fn test_word_editable_omml_direct_edit_fraction_exponent_matrix() {
    let word_pdf = sample_dir().join("01_de_tu_word.pdf");
    let out = make_temp_dir("word_editable");
    let cancel = AtomicBool::new(false);

    let (docx_path, stats) =
        export_pdf_to_word_editable(&word_pdf, "1-2", &out, None, false, None, true, &cancel, |_, _, _| {}).unwrap();
    assert_eq!(stats.pages_processed, 2);
    assert!(stats.equations_created >= 6, "Expected >= 6 OMML equations, got {}", stats.equations_created);

    let xml = read_docx_document_xml(&docx_path);
    assert!(xml.contains("ĐỀ KIỂM TRA TOÁN HỌC"), "Vietnamese heading missing");
    assert!(xml.contains("<m:f>") && xml.contains("<m:num>") && xml.contains("<m:den>"), "Missing OMML fraction");
    assert!(xml.contains("<m:sSup>") && xml.contains("<m:sup>"), "Missing OMML exponent");
    assert!(xml.contains("<m:m>") && xml.contains("<m:mr>"), "Missing OMML matrix / system");
    assert!(xml.contains("−"), "Missing mathematical minus sign");

    // Directly edit numerator, exponent, and matrix cell in word/document.xml and rewrite .docx
    let edited_xml = xml
        .replacen("<m:num><m:r>", "<m:num><m:r><m:t>TU_SO_DA_SUA</m:t></m:r><m:r>", 1)
        .replacen("<m:sup><m:r>", "<m:sup><m:r><m:t>9</m:t></m:r><m:r>", 1)
        .replacen("<m:mr><m:e>", "<m:mr><m:e><m:r><m:t>MA_TRAN_SUA</m:t></m:r>", 1);

    let edited_path = out.join("edited_verified.docx");
    let src_zip = File::open(&docx_path).unwrap();
    let mut reader = ZipArchive::new(src_zip).unwrap();
    let dst_zip = File::create(&edited_path).unwrap();
    let mut writer = ZipWriter::new(dst_zip);
    for i in 0..reader.len() {
        let mut entry = reader.by_index(i).unwrap();
        let name = entry.name().to_string();
        writer.start_file(&name, SimpleFileOptions::default()).unwrap();
        if name == "word/document.xml" {
            writer.write_all(edited_xml.as_bytes()).unwrap();
        } else {
            let mut buf = Vec::new();
            entry.read_to_end(&mut buf).unwrap();
            writer.write_all(&buf).unwrap();
        }
    }
    writer.finish().unwrap();

    let reopened = read_docx_document_xml(&edited_path);
    assert!(reopened.contains("TU_SO_DA_SUA"));
    assert!(reopened.contains("<m:sup><m:r><m:t>9</m:t>"));
    assert!(reopened.contains("MA_TRAN_SUA"));
}

#[test]
fn test_word_editable_scanned_pdf_and_geometry_pdf() {
    let scan_pdf = sample_dir().join("02_de_scan.pdf");
    let geom_pdf = sample_dir().join("03_de_toan_hinh_hoc.pdf");
    let out = make_temp_dir("scan_geom");
    let cancel = AtomicBool::new(false);

    // Scanned PDF triggers offline OCR
    let (scan_docx, scan_stats) =
        export_pdf_to_word_editable(&scan_pdf, "", &out, None, false, None, true, &cancel, |_, _, _| {}).unwrap();
    assert_eq!(scan_stats.ocr_pages, 2);
    assert!(scan_stats.equations_created >= 1);
    let scan_xml = read_docx_document_xml(&scan_docx);
    assert!(scan_xml.contains("<m:oMath>"));

    // Geometry PDF extracts both OMML equations and vector geometry figures
    let (geom_docx, geom_stats) =
        export_pdf_to_word_editable(&geom_pdf, "", &out, None, false, None, true, &cancel, |_, _, _| {}).unwrap();
    assert_eq!(geom_stats.pages_processed, 2);
    assert!(geom_stats.equations_created >= 3);
    assert!(geom_stats.figures_embedded >= 2);
    let geom_xml = read_docx_document_xml(&geom_docx);
    assert!(geom_xml.contains("<m:f>") && geom_xml.contains("<m:m>") && geom_xml.contains("<w:drawing>"));
}

#[test]
fn test_crop_formula_and_cancel_between_pages() {
    let word_pdf = sample_dir().join("01_de_tu_word.pdf");
    let out = make_temp_dir("crop_cancel");

    let (png, w, h) = crop_page_region_png(&word_pdf, 0, (0.05, 0.12, 0.85, 0.25), 250.0).unwrap();
    assert!(png.len() > 500 && w > 100 && h > 40);

    let single_docx = out.join("single_omml.docx");
    export_formulas_to_docx(&[("Nghiệm bậc hai", r"\frac{-b \pm \sqrt{b^2 - 4ac}}{2a}")], &single_docx).unwrap();
    let xml = read_docx_document_xml(&single_docx);
    assert!(xml.contains("<m:f>") && xml.contains("<m:rad>"));

    // Cancellation mid-export
    let cancel = AtomicBool::new(false);
    let res = export_pdf_to_word_exact(&word_pdf, "1-3", &out, ImageQualityPreset::Light, None, &cancel, |c, _, _| {
        if c >= 1 {
            cancel.store(true, Ordering::Relaxed);
        }
    });
    assert_eq!(res.unwrap_err(), "CANCELLED");
}

#[test]
fn test_continuous_page_metrics_and_print_preview() {
    let geom_pdf = sample_dir().join("03_de_toan_hinh_hoc.pdf");
    let info = get_pdf_info(&geom_pdf).unwrap();
    assert_eq!(info.page_count, 2);
    assert_eq!(info.page_sizes_pt.len(), 2);
    // Page 1 portrait, Page 2 landscape
    assert!(info.page_sizes_pt[0].0 < info.page_sizes_pt[0].1);
    assert!(info.page_sizes_pt[1].0 > info.page_sizes_pt[1].1);

    // Print preview renders both color & grayscale
    let (color_img, _, _) = render_print_preview_page(&geom_pdf, 0, false, 96.0).unwrap();
    let (gray_img, _, _) = render_print_preview_page(&geom_pdf, 0, true, 96.0).unwrap();
    assert_eq!(color_img.dimensions(), gray_img.dimensions());
    assert!(color_img.width() > 300);

    // Installed Windows printers enumeration
    let plist = list_installed_printers();
    assert!(!plist.printers.is_empty(), "Expected at least one Windows printer");
}

#[test]
fn test_view_ribbon_features_word_count_filters_rotation_and_text_select() {
    let word_pdf = sample_dir().join("01_de_tu_word.pdf");

    // 1. Word Count across all 3 pages
    let wc = compute_word_count(&word_pdf, 0).unwrap();
    assert_eq!(wc.page_count, 3);
    assert!(wc.total_words >= 60, "Expected >= 60 words, got {}", wc.total_words);
    assert!(wc.current_page_words >= 30);

    // 2. Reflow / Text Viewer full text extraction
    let pages = extract_all_pages_text(&word_pdf).unwrap();
    assert_eq!(pages.len(), 3);
    assert!(pages[0].contains("ĐỀ KIỂM TRA TOÁN HỌC"));

    // 3. Select Text region extraction (top title area)
    let region_txt = extract_region_text(&word_pdf, 0, (0.05, 0.04, 0.95, 0.14)).unwrap();
    assert!(region_txt.contains("TOÁN HỌC"), "Got region text: {}", region_txt);

    // 4. Non-destructive Rotate View (90 deg swaps width & height) + Visual Mode filters
    let (rot_img, rw, rh) = render_page_rgba_transformed(&word_pdf, 0, 72.0, 90, VisualMode::DarkNight).unwrap();
    assert!(rw > rh, "90-degree rotated portrait page must have width > height");
    assert!(rot_img.width() > rot_img.height());

    // DarkNight transforms white background pixel (0,0) into dark charcoal
    let corner = rot_img.get_pixel(2, 2);
    assert!(corner[0] < 60 && corner[1] < 60 && corner[2] < 65, "Expected dark inverted corner: {:?}", corner);

    let (sepia_img, _, _) = render_page_rgba_transformed(&word_pdf, 0, 72.0, 0, VisualMode::Sepia).unwrap();
    let sp = sepia_img.get_pixel(2, 2);
    assert!(sp[0] > sp[2], "Sepia must warm red channel above blue channel: {:?}", sp);

    // 5. TTS language auto-detection (Vietnamese & English only) & WinRT voice enumeration
    assert_eq!(
        detect_tts_language("Giải phương trình bậc hai với hệ số thực."),
        TtsLanguage::Vietnamese
    );
    assert_eq!(
        detect_tts_language("Solve the quadratic equation with real coefficients."),
        TtsLanguage::English
    );
    let voices = list_installed_tts_voices();
    assert!(!voices.is_empty(), "Expected Windows OneCore WinRT TTS voices");
}

#[test]
fn test_ebook_readers_epub_mobi_docx_and_font_pagination() {
    use pdf_math_studio::ebook_reader::{load_ebook, palmdoc_lz77_decompress, EbookFormat};
    use std::io::Write;
    use zip::write::SimpleFileOptions;

    let out = make_temp_dir("ebooks");

    // 1. Build a real .epub ZIP file with Vietnamese UTF-8 chapters
    let epub_path = out.join("sach_mau.epub");
    {
        let f = std::fs::File::create(&epub_path).unwrap();
        let mut zw = zip::ZipWriter::new(f);
        let opts = SimpleFileOptions::default();
        zw.start_file("META-INF/container.xml", opts).unwrap();
        zw.write_all(
            br#"<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#,
        ).unwrap();
        zw.start_file("OEBPS/content.opf", opts).unwrap();
        zw.write_all(
            r#"<?xml version="1.0" encoding="utf-8"?><package xmlns="http://www.idpf.org/2007/opf"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>Sách Toán Tiếng Việt</dc:title><dc:creator>PDF Studio</dc:creator></metadata><manifest><item id="ch1" href="ch1.xhtml" media-type="application/xhtml+xml"/></manifest><spine><itemref idref="ch1"/></spine></package>"#.as_bytes(),
        ).unwrap();
        zw.start_file("OEBPS/ch1.xhtml", opts).unwrap();
        let long_para = "Đây là đoạn văn thử nghiệm đọc sách EPUB trong PDF Studio với font chữ có thể phóng to thu nhỏ mượt mà. ".repeat(35);
        let xhtml = format!(
            r#"<html><head><title>Ch1</title></head><body><h1>Chương 1: Khởi đầu</h1><p>{}</p></body></html>"#,
            long_para
        );
        zw.write_all(xhtml.as_bytes()).unwrap();
        zw.finish().unwrap();
    }

    let epub_doc = load_ebook(&epub_path).unwrap();
    assert_eq!(epub_doc.format, EbookFormat::Epub);
    assert_eq!(epub_doc.title, "Sách Toán Tiếng Việt");
    assert_eq!(epub_doc.author.as_deref(), Some("PDF Studio"));
    assert!(epub_doc.full_text().contains("Chương 1: Khởi đầu"));

    // Increasing font size must create more pages than small font size
    let pages_small = epub_doc.paginate_for_font_size(14.0);
    let pages_large = epub_doc.paginate_for_font_size(30.0);
    assert!(
        pages_large.len() > pages_small.len(),
        "Expected larger font ({} pgs) to produce more pages than smaller font ({} pgs)",
        pages_large.len(),
        pages_small.len()
    );

    // 2. Build a real .mobi file (PalmDB + MOBI UTF-8 header + PalmDOC LZ77)
    // Verify PalmDOC LZ77 decompressor first: space+char (0xC0 | 'a' = 0xE1 -> " a")
    let mut decomp = Vec::new();
    palmdoc_lz77_decompress(&[b'H', b'i', 0xC0 | b'a'], &mut decomp);
    assert_eq!(decomp, b"Hi a");

    let mobi_path = out.join("sach_mobi.mobi");
    {
        let html_body = "<html><body><h1>Chương MOBI</h1><p>Xin chào bạn đọc PDF Studio từ định dạng MOBI không DRM!</p></body></html>".as_bytes();
        // Record 0: 16-byte PalmDOC + 232-byte MOBI header + full title
        let title_bytes = "Tiểu thuyết MOBI".as_bytes();
        let mut rec0 = vec![0u8; 248 + title_bytes.len()];
        // Compression = 1 (uncompressed)
        rec0[0..2].copy_from_slice(&1u16.to_be_bytes());
        // Text length
        rec0[4..8].copy_from_slice(&(html_body.len() as u32).to_be_bytes());
        // Record count = 1
        rec0[8..10].copy_from_slice(&1u16.to_be_bytes());
        // Max record size = 4096
        rec0[10..12].copy_from_slice(&4096u16.to_be_bytes());
        // Encryption = 0
        rec0[12..14].copy_from_slice(&0u16.to_be_bytes());
        // MOBI magic
        rec0[16..20].copy_from_slice(b"MOBI");
        rec0[20..24].copy_from_slice(&232u32.to_be_bytes());
        // Encoding = 65001 (UTF-8)
        rec0[28..32].copy_from_slice(&65001u32.to_be_bytes());
        // Full name offset & len
        rec0[84..88].copy_from_slice(&248u32.to_be_bytes());
        rec0[88..92].copy_from_slice(&(title_bytes.len() as u32).to_be_bytes());
        rec0[248..].copy_from_slice(title_bytes);

        // PalmDB 78-byte header + 2 records * 8 bytes = 94 bytes
        let mut pdb = vec![0u8; 78 + 16];
        pdb[0..10].copy_from_slice(b"PDFStudioM");
        pdb[76..78].copy_from_slice(&2u16.to_be_bytes());
        let off0 = 94u32;
        let off1 = off0 + rec0.len() as u32;
        pdb[78..82].copy_from_slice(&off0.to_be_bytes());
        pdb[86..90].copy_from_slice(&off1.to_be_bytes());
        pdb.extend_from_slice(&rec0);
        pdb.extend_from_slice(html_body);
        std::fs::write(&mobi_path, pdb).unwrap();
    }

    let mobi_doc = load_ebook(&mobi_path).unwrap();
    assert_eq!(mobi_doc.format, EbookFormat::Mobi);
    assert_eq!(mobi_doc.title, "Tiểu thuyết MOBI");
    assert!(mobi_doc.full_text().contains("định dạng MOBI không DRM"));

    // 3. Test real .docx with OMML equations exported by our own docx_writer!
    let docx_path = out.join("omml_reader_test.docx");
    export_formulas_to_docx(&[("Phương trình bậc hai", r"\frac{-b \pm \sqrt{b^2 - 4ac}}{2a}")], &docx_path).unwrap();
    let docx_doc = load_ebook(&docx_path).unwrap();
    assert_eq!(docx_doc.format, EbookFormat::Docx);
    let txt = docx_doc.full_text();
    assert!(txt.contains("Phương trình bậc hai"), "DOCX text: {}", txt);
    assert!(txt.contains("√(") && txt.contains(")/("), "Expected readable OMML fraction+root in DOCX reader: {}", txt);
}

#[test]
fn test_library_collections_auto_folder_scan_and_recent_row() {
    use pdf_math_studio::library::{LibraryDocKind, LibraryStore};

    let out = make_temp_dir("library_scan");
    let sub = out.join("Toan12");
    std::fs::create_dir_all(&sub).unwrap();

    let f_pdf = sub.join("DeThi.pdf");
    let f_epub = sub.join("SachHay.epub");
    let f_mobi = out.join("TieuThuyet.mobi");
    let f_docx = out.join("BaoCao.docx");
    let f_ignored = out.join("ignore.txt");
    for p in [&f_pdf, &f_epub, &f_mobi, &f_docx, &f_ignored] {
        std::fs::write(p, b"dummy").unwrap();
    }

    let mut store = LibraryStore::default();
    let count = store.add_watched_folder(&out, Some("Sách Học"), true);
    assert_eq!(count, 4, "Should auto-scan 4 supported files (pdf/epub/mobi/docx) and ignore .txt");
    assert!(store.collections.contains(&"Sách Học".to_string()));

    // Filter by collection
    let col_items = store.filtered_items(Some("Sách Học"), "");
    assert_eq!(col_items.len(), 4);
    assert!(col_items.iter().any(|i| i.kind == LibraryDocKind::Pdf));
    assert!(col_items.iter().any(|i| i.kind == LibraryDocKind::Epub));
    assert!(col_items.iter().any(|i| i.kind == LibraryDocKind::Mobi));
    assert!(col_items.iter().any(|i| i.kind == LibraryDocKind::Docx));

    // Record opened -> Row 1 Recently Opened orders newest first
    store.record_opened(&f_pdf, 12);
    store.record_opened(&f_docx, 5);
    let recents = store.recent_items();
    assert_eq!(recents.len(), 2);
    assert_eq!(recents[0].title, "BaoCao");
    assert_eq!(recents[1].title, "DeThi");
}

#[test]
fn test_real_book_cover_extraction_pdf_and_epub() {
    use image::GenericImageView;
    use pdf_math_studio::cover_cache::extract_cover_image;
    use pdf_math_studio::library::LibraryDocKind;
    use std::io::Write;
    use zip::write::SimpleFileOptions;

    // 1. Real PDF cover (Page 1 rendered via PDFium)
    let word_pdf = sample_dir().join("01_de_tu_word.pdf");
    let pdf_cov = extract_cover_image(&word_pdf, LibraryDocKind::Pdf, None)
        .expect("Expected PDF page 1 cover thumbnail");
    assert!(pdf_cov.dimensions().0 >= 100 && pdf_cov.dimensions().1 >= 120);

    // 2. Real EPUB cover embedded inside ZIP with OPF properties="cover-image"
    let out = make_temp_dir("epub_cover");
    let epub_path = out.join("with_cover.epub");
    let mut png_bytes = Vec::new();
    {
        let img = image::RgbImage::from_pixel(120, 160, image::Rgb([234, 88, 12]));
        let mut cursor = std::io::Cursor::new(&mut png_bytes);
        image::DynamicImage::ImageRgb8(img)
            .write_to(&mut cursor, image::ImageFormat::Png)
            .unwrap();
    }
    {
        let f = std::fs::File::create(&epub_path).unwrap();
        let mut zw = zip::ZipWriter::new(f);
        let opts = SimpleFileOptions::default();
        zw.start_file("META-INF/container.xml", opts).unwrap();
        zw.write_all(br#"<container><rootfiles><rootfile full-path="OEBPS/content.opf"/></rootfiles></container>"#).unwrap();
        zw.start_file("OEBPS/content.opf", opts).unwrap();
        zw.write_all(br#"<package><manifest><item id="cov" href="images/cover.png" media-type="image/png" properties="cover-image"/></manifest></package>"#).unwrap();
        zw.start_file("OEBPS/images/cover.png", opts).unwrap();
        zw.write_all(&png_bytes).unwrap();
        zw.finish().unwrap();
    }

    let epub_cov = extract_cover_image(&epub_path, LibraryDocKind::Epub, None)
        .expect("Expected real EPUB cover image");
    assert_eq!(epub_cov.dimensions(), (120, 160));

    // Verify all 4 Neural Voice Profiles (Male/Female x North/South) map cleanly to official Microsoft Neural IDs
    use pdf_math_studio::view_features::{TtsLanguage, TtsVoiceProfile};
    assert_eq!(TtsVoiceProfile::MaleNorth.neural_voice_name(TtsLanguage::Vietnamese), "vi-VN-NamMinhNeural");
    assert_eq!(TtsVoiceProfile::MaleSouth.neural_voice_name(TtsLanguage::Vietnamese), "vi-VN-NamMinhNeural");
    assert_eq!(TtsVoiceProfile::FemaleNorth.neural_voice_name(TtsLanguage::Vietnamese), "vi-VN-HoaiMyNeural");
    assert_eq!(TtsVoiceProfile::FemaleSouth.neural_voice_name(TtsLanguage::Vietnamese), "vi-VN-HoaiMyNeural");
    assert!(TtsVoiceProfile::MaleNorth.base_rate_multiplier() < TtsVoiceProfile::FemaleNorth.base_rate_multiplier());
}

#[test]
fn test_concurrent_multipage_pdf_open_prefetch_never_blank_white() {
    use pdf_math_studio::cover_cache::CoverCachePool;
    use pdf_math_studio::library::LibraryDocKind;
    use pdf_math_studio::prefetch_engine::{PdfPrefetchPool, PrefetchKey};
    use std::time::{Duration, Instant};

    let samples = sample_dir();
    let word_pdf = samples.join("01_de_tu_word.pdf");
    let geom_pdf = samples.join("03_de_toan_hinh_hoc.pdf");
    let out = make_temp_dir("multipage_stress");
    let cancel = AtomicBool::new(false);

    // Build a multi-page PDF with a Vietnamese Unicode filename!
    let inputs: Vec<PathBuf> = (0..4)
        .flat_map(|_| [word_pdf.clone(), geom_pdf.clone()])
        .collect();
    let big_pdf = merge_pdfs(
        &inputs,
        &out,
        Some("Đề_toán_nhiều_trang_20.pdf"),
        &cancel,
        |_, _, _| {},
    )
    .expect("merge multi-page PDF");

    let mut covers = CoverCachePool::new();
    let mut prefetch = PdfPrefetchPool::new();
    prefetch.set_max_texture_side(2400);

    // Hammer concurrent PDFium operations across 3 threads (covers + UI get_pdf_info + prefetch + text extract)
    let text_path = big_pdf.clone();
    let text_thread = std::thread::spawn(move || {
        for _ in 0..3 {
            let pages = extract_all_pages_text(&text_path).expect("concurrent text extract");
            assert!(pages.len() >= 12);
        }
    });

    for cycle in 0..4 {
        covers.request(&big_pdf, LibraryDocKind::Pdf);
        let info = get_pdf_info(&big_pdf).expect("get_pdf_info must succeed on Unicode multi-page PDF");
        assert!(info.page_count >= 12);

        let gen = prefetch.open_document(big_pdf.clone());
        let target_pages = [0usize, 1, 2, info.page_count - 1];
        for &p in &target_pages {
            prefetch.request(
                PrefetchKey {
                    doc_generation: gen,
                    page_idx: p,
                    dpi_key: 110,
                    rot_deg: 0,
                    visual: VisualMode::Normal,
                    is_thumb: false,
                },
                true,
            );
        }

        let deadline = Instant::now() + Duration::from_secs(12);
        let mut got = std::collections::HashSet::new();
        while got.len() < target_pages.len() && Instant::now() < deadline {
            for bmp in prefetch.poll_completed() {
                assert!(bmp.width > 100 && bmp.height > 100, "Cycle {} page {} invalid dimensions", cycle, bmp.key.page_idx);
                // Verify the page is NOT blank solid white (must contain dark ink pixels!)
                let dark_pixels = bmp
                    .rgba
                    .chunks_exact(4)
                    .filter(|px| px[0] < 200 || px[1] < 200 || px[2] < 200)
                    .count();
                assert!(
                    dark_pixels > 200,
                    "Cycle {} page {} rendered blank white! dark_pixels={}",
                    cycle,
                    bmp.key.page_idx,
                    dark_pixels
                );
                got.insert(bmp.key.page_idx);
            }
            let _ = covers.poll();
            if got.len() < target_pages.len() {
                std::thread::sleep(Duration::from_millis(15));
            }
        }
        assert_eq!(
            got.len(),
            target_pages.len(),
            "Cycle {}: expected all {} pages rendered without white screen, got {:?}",
            cycle,
            target_pages.len(),
            got
        );
    }

    text_thread.join().expect("text extract thread must succeed");
}
