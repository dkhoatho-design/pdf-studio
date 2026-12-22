//! Asynchronous Real Book Cover Extractor & Disk Cache for Library Cards (MIT License).
//!
//! Extracts real book covers in the background without blocking the UI:
//! - PDF  : renders Page 1 thumbnail via PDFium
//! - EPUB : parses OPF cover-image / <meta name="cover"> / cover.(jpg|png) from ZIP
//! - MOBI : reads MOBI header `first_image_index` + EXTH record 201 (`CoverOffset`) JPEG/PNG record
//! - DOCX : extracts first embedded image from `word/media/` if present
//!
//! Covers are cached as lightweight JPEGs in `%APPDATA%\PDFStudio\covers\` for instant reloads.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;

use image::imageops::FilterType;
use image::{DynamicImage, GenericImageView};
use once_cell::sync::Lazy;
use pdfium_render::prelude::*;
use regex::Regex;
use zip::ZipArchive;

use crate::library::LibraryDocKind;
use crate::pdf_engine::{bind_pdfium, load_pdf_safe};

pub struct LoadedCover {
    pub path_key: String,
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
}

enum CoverReq {
    Fetch { path: PathBuf, kind: LibraryDocKind },
}

pub struct CoverCachePool {
    tx: Sender<CoverReq>,
    rx: Receiver<LoadedCover>,
    requested: HashSet<String>,
    missing: HashSet<String>,
}

impl CoverCachePool {
    pub fn new() -> Self {
        let (tx, req_rx) = mpsc::channel::<CoverReq>();
        let (res_tx, rx) = mpsc::channel::<LoadedCover>();

        thread::Builder::new()
            .name("pdfstudio-covers".into())
            .spawn(move || cover_worker_loop(req_rx, res_tx))
            .expect("Failed to spawn cover worker");

        Self {
            tx,
            rx,
            requested: HashSet::new(),
            missing: HashSet::new(),
        }
    }

    pub fn request(&mut self, path: &Path, kind: LibraryDocKind) {
        let key = path.to_string_lossy().to_ascii_lowercase();
        if self.missing.contains(&key) || !self.requested.insert(key) {
            return;
        }
        let _ = self.tx.send(CoverReq::Fetch {
            path: path.to_path_buf(),
            kind,
        });
    }

    pub fn poll(&mut self) -> Vec<LoadedCover> {
        let mut out = Vec::new();
        while let Ok(item) = self.rx.try_recv() {
            if item.width == 0 || item.height == 0 {
                self.missing.insert(item.path_key);
            } else {
                out.push(item);
            }
        }
        out
    }

    pub fn is_working(&self) -> bool {
        // Still waiting if requested count exceeds resolved count (handled cleanly via poll)
        false
    }
}

impl Default for CoverCachePool {
    fn default() -> Self {
        Self::new()
    }
}

fn cover_cache_dir() -> Option<PathBuf> {
    std::env::var("APPDATA")
        .ok()
        .map(|base| PathBuf::from(base).join("PDFStudio").join("covers"))
}

fn hash_path_hex(path: &Path) -> String {
    // Fast FNV-1a 64-bit hash of normalized path + file size for stable disk cache filename
    let s = path.to_string_lossy().to_ascii_lowercase();
    let sz = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h ^= sz;
    h = h.wrapping_mul(0x100000001b3);
    format!("{:016x}", h)
}

fn cover_worker_loop(req_rx: Receiver<CoverReq>, res_tx: Sender<LoadedCover>) {
    let cache_dir = cover_cache_dir();
    if let Some(ref d) = cache_dir {
        let _ = fs::create_dir_all(d);
    }

    while let Ok(CoverReq::Fetch { path, kind }) = req_rx.recv() {
        let key = path.to_string_lossy().to_ascii_lowercase();
        let disk_path = cache_dir
            .as_ref()
            .map(|d| d.join(format!("{}.jpg", hash_path_hex(&path))));

        // 1. Check disk cache first for instant load
        if let Some(ref dp) = disk_path {
            if dp.is_file() {
                if let Ok(img) = image::open(dp) {
                    let rgba = img.to_rgba8();
                    let (w, h) = rgba.dimensions();
                    let _ = res_tx.send(LoadedCover {
                        path_key: key,
                        width: w as usize,
                        height: h as usize,
                        rgba: rgba.into_raw(),
                    });
                    continue;
                }
            }
        }

        // 2. Extract real cover from document (acquires PDFium lock briefly only during PDF page-1 render)
        let extracted = extract_cover_image(&path, kind, None);
        if let Some(img) = extracted {
            let thumb = resize_cover_thumbnail(img, 180, 240);
            if let Some(ref dp) = disk_path {
                let _ = thumb.to_rgb8().save(dp);
            }
            let rgba = thumb.to_rgba8();
            let (w, h) = rgba.dimensions();
            let _ = res_tx.send(LoadedCover {
                path_key: key,
                width: w as usize,
                height: h as usize,
                rgba: rgba.into_raw(),
            });
        } else {
            let _ = res_tx.send(LoadedCover {
                path_key: key,
                width: 0,
                height: 0,
                rgba: Vec::new(),
            });
        }
    }
}

fn resize_cover_thumbnail(img: DynamicImage, max_w: u32, max_h: u32) -> DynamicImage {
    let (w, h) = img.dimensions();
    if w <= max_w && h <= max_h {
        return img;
    }
    img.resize(max_w, max_h, FilterType::Triangle)
}

/// Public synchronous cover extractor (also used by unit tests).
pub fn extract_cover_image(
    path: &Path,
    kind: LibraryDocKind,
    pdfium_opt: Option<&Pdfium>,
) -> Option<DynamicImage> {
    match kind {
        LibraryDocKind::Pdf => extract_pdf_cover(path, pdfium_opt),
        LibraryDocKind::Epub => extract_epub_cover(path),
        LibraryDocKind::Mobi => extract_mobi_cover(path),
        LibraryDocKind::Docx => extract_docx_cover(path),
    }
}

fn extract_pdf_cover(path: &Path, pdfium_opt: Option<&Pdfium>) -> Option<DynamicImage> {
    let guard;
    let pdfium: &Pdfium = match pdfium_opt {
        Some(p) => p,
        None => {
            guard = bind_pdfium().ok()?;
            guard.pdfium()
        }
    };
    let doc = load_pdf_safe(pdfium, path).ok()?;
    let page = doc.pages().get(0).ok()?;
    let cfg = PdfRenderConfig::new()
        .set_target_width(180)
        .set_maximum_height(260)
        .render_form_data(true);
    let bmp = page.render_with_config(&cfg).ok()?;
    Some(bmp.as_image())
}

static RE_ROOTFILE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r#"full-path\s*=\s*["']([^"']+)["']"#).unwrap());
static RE_META_COVER: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r#"(?is)<meta\b[^>]*name\s*=\s*["']cover["'][^>]*content\s*=\s*["']([^"']+)["']|<meta\b[^>]*content\s*=\s*["']([^"']+)["'][^>]*name\s*=\s*["']cover["']"#).unwrap()
});
static RE_OPF_ITEM: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?is)<item\b([^>]*)/?>").unwrap());
static RE_ATTR_ID: Lazy<Regex> =
    Lazy::new(|| Regex::new(r#"(?i)\bid\s*=\s*["']([^"']+)["']"#).unwrap());
static RE_ATTR_HREF: Lazy<Regex> =
    Lazy::new(|| Regex::new(r#"(?i)\bhref\s*=\s*["']([^"']+)["']"#).unwrap());
static RE_ATTR_MEDIA: Lazy<Regex> =
    Lazy::new(|| Regex::new(r#"(?i)\bmedia-type\s*=\s*["']([^"']+)["']"#).unwrap());
static RE_ATTR_PROPS: Lazy<Regex> =
    Lazy::new(|| Regex::new(r#"(?i)\bproperties\s*=\s*["']([^"']+)["']"#).unwrap());

fn extract_epub_cover(path: &Path) -> Option<DynamicImage> {
    let file = File::open(path).ok()?;
    let mut archive = ZipArchive::new(file).ok()?;

    let mut candidate_paths: Vec<String> = Vec::new();

    if let Some(container_xml) = read_zip_string(&mut archive, "META-INF/container.xml") {
        if let Some(caps) = RE_ROOTFILE.captures(&container_xml) {
            let opf_path = caps[1].trim().replace('\\', "/");
            if let Some(opf_xml) = read_zip_string(&mut archive, &opf_path) {
                let opf_dir = match opf_path.rfind('/') {
                    Some(pos) => &opf_path[..=pos],
                    None => "",
                };
                let cover_id = RE_META_COVER.captures(&opf_xml).and_then(|c| {
                    c.get(1).or_else(|| c.get(2)).map(|m| m.as_str().trim().to_string())
                });

                let mut id_to_href: HashMap<String, String> = HashMap::new();
                for caps in RE_OPF_ITEM.captures_iter(&opf_xml) {
                    let attrs = &caps[1];
                    let Some(href_c) = RE_ATTR_HREF.captures(attrs) else {
                        continue;
                    };
                    let full = resolve_rel(opf_dir, href_c[1].trim());
                    let is_image = RE_ATTR_MEDIA
                        .captures(attrs)
                        .map(|m| m[1].to_ascii_lowercase().starts_with("image/"))
                        .unwrap_or_else(|| is_image_ext(&full));
                    if let Some(id_c) = RE_ATTR_ID.captures(attrs) {
                        id_to_href.insert(id_c[1].trim().to_string(), full.clone());
                        if is_image && id_c[1].to_ascii_lowercase().contains("cover") {
                            candidate_paths.push(full.clone());
                        }
                    }
                    if let Some(props) = RE_ATTR_PROPS.captures(attrs) {
                        if props[1].to_ascii_lowercase().contains("cover-image") {
                            candidate_paths.insert(0, full);
                        }
                    }
                }
                if let Some(cid) = cover_id {
                    if let Some(href) = id_to_href.get(&cid) {
                        candidate_paths.insert(0, href.clone());
                    }
                }
            }
        }
    }

    // Fallback: look for any image file named *cover* inside ZIP, or first sizable image
    let mut fallback_imgs: Vec<String> = Vec::new();
    for i in 0..archive.len() {
        if let Ok(entry) = archive.by_index(i) {
            let name = entry.name().to_string();
            if is_image_ext(&name) {
                if name.to_ascii_lowercase().contains("cover") {
                    candidate_paths.push(name);
                } else {
                    fallback_imgs.push(name);
                }
            }
        }
    }
    candidate_paths.extend(fallback_imgs.into_iter().take(2));

    for cand in candidate_paths {
        if let Some(bytes) = read_zip_bytes(&mut archive, &cand) {
            if let Ok(img) = image::load_from_memory(&bytes) {
                let (w, h) = img.dimensions();
                if w >= 40 && h >= 40 {
                    return Some(img);
                }
            }
        }
    }
    None
}

fn extract_mobi_cover(path: &Path) -> Option<DynamicImage> {
    let bytes = fs::read(path).ok()?;
    if bytes.len() < 120 {
        return None;
    }
    let num_records = u16::from_be_bytes([bytes[76], bytes[77]]) as usize;
    if num_records < 2 || 78 + num_records * 8 > bytes.len() {
        return None;
    }
    let mut offsets: Vec<usize> = Vec::with_capacity(num_records + 1);
    for i in 0..num_records {
        let off = u32::from_be_bytes([
            bytes[78 + i * 8],
            bytes[79 + i * 8],
            bytes[80 + i * 8],
            bytes[81 + i * 8],
        ]) as usize;
        offsets.push(off.min(bytes.len()));
    }
    offsets.push(bytes.len());

    let rec0 = &bytes[offsets[0]..offsets[1].max(offsets[0])];
    if rec0.len() < 116 || &rec0[16..20] != b"MOBI" {
        return None;
    }
    let mobi_hdr_len = u32::from_be_bytes([rec0[20], rec0[21], rec0[22], rec0[23]]) as usize;
    let first_image_idx = u32::from_be_bytes([rec0[108], rec0[109], rec0[110], rec0[111]]) as usize;
    if first_image_idx == 0 || first_image_idx >= num_records {
        return None;
    }

    // Check EXTH header (if bit 0x40 of exth_flags at offset 128 is set) for CoverOffset (type 201)
    let mut cover_offset: Option<usize> = None;
    if rec0.len() >= 132 {
        let exth_flags = u32::from_be_bytes([rec0[128], rec0[129], rec0[130], rec0[131]]);
        let exth_pos = 16 + mobi_hdr_len;
        if (exth_flags & 0x40) != 0 && exth_pos + 12 <= rec0.len() && &rec0[exth_pos..exth_pos + 4] == b"EXTH" {
            let rec_count = u32::from_be_bytes([
                rec0[exth_pos + 8],
                rec0[exth_pos + 9],
                rec0[exth_pos + 10],
                rec0[exth_pos + 11],
            ]) as usize;
            let mut cur = exth_pos + 12;
            for _ in 0..rec_count.min(128) {
                if cur + 8 > rec0.len() {
                    break;
                }
                let r_type = u32::from_be_bytes([rec0[cur], rec0[cur + 1], rec0[cur + 2], rec0[cur + 3]]);
                let r_len = u32::from_be_bytes([rec0[cur + 4], rec0[cur + 5], rec0[cur + 6], rec0[cur + 7]]) as usize;
                if r_len < 8 || cur + r_len > rec0.len() {
                    break;
                }
                if r_type == 201 && r_len >= 12 {
                    let val = u32::from_be_bytes([rec0[cur + 8], rec0[cur + 9], rec0[cur + 10], rec0[cur + 11]]);
                    if val != 0xFFFF_FFFF {
                        cover_offset = Some(val as usize);
                        break;
                    }
                }
                cur += r_len;
            }
        }
    }

    let mut try_indices: Vec<usize> = Vec::new();
    if let Some(off) = cover_offset {
        try_indices.push(first_image_idx + off);
    }
    try_indices.push(first_image_idx);
    if first_image_idx + 1 < num_records {
        try_indices.push(first_image_idx + 1);
    }

    for rec_i in try_indices {
        if rec_i < num_records {
            let slice = &bytes[offsets[rec_i]..offsets[rec_i + 1]];
            if let Ok(img) = image::load_from_memory(slice) {
                let (w, h) = img.dimensions();
                if w >= 40 && h >= 40 {
                    return Some(img);
                }
            }
        }
    }
    None
}

fn extract_docx_cover(path: &Path) -> Option<DynamicImage> {
    let file = File::open(path).ok()?;
    let mut archive = ZipArchive::new(file).ok()?;
    let mut media_names: Vec<String> = Vec::new();
    for i in 0..archive.len() {
        if let Ok(entry) = archive.by_index(i) {
            let name = entry.name().to_string();
            let lower = name.to_ascii_lowercase();
            if lower.starts_with("word/media/") && is_image_ext(&lower) {
                media_names.push(name);
            }
        }
    }
    media_names.sort();
    for name in media_names.into_iter().take(3) {
        if let Some(bytes) = read_zip_bytes(&mut archive, &name) {
            if let Ok(img) = image::load_from_memory(&bytes) {
                let (w, h) = img.dimensions();
                if w >= 50 && h >= 50 {
                    return Some(img);
                }
            }
        }
    }
    None
}

fn is_image_ext(path: &str) -> bool {
    let l = path.to_ascii_lowercase();
    l.ends_with(".jpg") || l.ends_with(".jpeg") || l.ends_with(".png")
}

fn read_zip_string(archive: &mut ZipArchive<File>, target: &str) -> Option<String> {
    let bytes = read_zip_bytes(archive, target)?;
    String::from_utf8(bytes).ok()
}

fn read_zip_bytes(archive: &mut ZipArchive<File>, target: &str) -> Option<Vec<u8>> {
    if let Ok(mut f) = archive.by_name(target) {
        let mut buf = Vec::new();
        if f.read_to_end(&mut buf).is_ok() {
            return Some(buf);
        }
    }
    let norm = target.trim_start_matches('/').to_ascii_lowercase();
    for i in 0..archive.len() {
        if let Ok(mut f) = archive.by_index(i) {
            if f.name().trim_start_matches('/').to_ascii_lowercase() == norm {
                let mut buf = Vec::new();
                if f.read_to_end(&mut buf).is_ok() {
                    return Some(buf);
                }
            }
        }
    }
    None
}

fn resolve_rel(base_dir: &str, href: &str) -> String {
    let joined = if base_dir.is_empty() {
        href.to_string()
    } else {
        format!("{}{}", base_dir, href)
    };
    let mut parts: Vec<&str> = Vec::new();
    for seg in joined.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    parts.join("/")
}
