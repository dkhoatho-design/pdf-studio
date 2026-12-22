//! Pure-Rust E-Book & Document Reader for EPUB, MOBI, and DOCX (MIT License).
//!
//! Zero external GPL/AGPL dependencies — uses only `zip` and `regex` already in `Cargo.toml`.
//! Supports:
//! - `.epub`: ZIP + `META-INF/container.xml` + OPF manifest/spine + XHTML/HTML chapter parser
//! - `.mobi` / `.prc`: PalmDB + PalmDOC/MOBI header + PalmDOC LZ77 decompressor + HTML parser
//! - `.docx`: OOXML ZIP + `word/document.xml` paragraphs + readable OMML (`<m:oMath>`) rendering

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

use once_cell::sync::Lazy;
use regex::Regex;
use zip::ZipArchive;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EbookFormat {
    Epub,
    Mobi,
    Docx,
}

impl EbookFormat {
    pub fn label(self) -> &'static str {
        match self {
            EbookFormat::Epub => "EPUB",
            EbookFormat::Mobi => "MOBI",
            EbookFormat::Docx => "DOCX",
        }
    }
}

#[derive(Debug, Clone)]
pub struct EbookChapter {
    pub title: String,
    pub paragraphs: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct EbookPage {
    pub chapter_title: String,
    pub paragraphs: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct EbookDocument {
    pub path: PathBuf,
    pub title: String,
    pub author: Option<String>,
    pub format: EbookFormat,
    pub file_size_bytes: u64,
    pub chapters: Vec<EbookChapter>,
}

impl EbookDocument {
    pub fn full_text(&self) -> String {
        let mut out = String::new();
        for ch in &self.chapters {
            if !ch.title.trim().is_empty() {
                out.push_str(&ch.title);
                out.push_str("\n\n");
            }
            for p in &ch.paragraphs {
                out.push_str(p);
                out.push_str("\n\n");
            }
        }
        out
    }

    /// Reflow chapters into readable pages according to the active font size (`12.0..=36.0`).
    pub fn paginate_for_font_size(&self, font_size: f32) -> Vec<EbookPage> {
        let clamped = font_size.clamp(12.0, 36.0);
        // Scale target character budget inversely with font size area (~1800 chars at 16px)
        let scale = (16.0 / clamped).powf(1.45);
        let budget = ((1800.0 * scale) as usize).clamp(320, 3600);
        paginate_chapters(&self.chapters, budget)
    }
}

pub fn detect_ebook_format(path: &Path) -> Option<EbookFormat> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "epub" => Some(EbookFormat::Epub),
        "mobi" | "prc" | "azw" => Some(EbookFormat::Mobi),
        "docx" => Some(EbookFormat::Docx),
        _ => None,
    }
}

pub fn load_ebook(path: &Path) -> Result<EbookDocument, String> {
    let fmt = detect_ebook_format(path)
        .ok_or_else(|| format!("Định dạng tệp không được hỗ trợ: {}", path.display()))?;
    match fmt {
        EbookFormat::Epub => parse_epub(path),
        EbookFormat::Mobi => parse_mobi(path),
        EbookFormat::Docx => parse_docx(path),
    }
}

pub fn paginate_chapters(chapters: &[EbookChapter], chars_per_page: usize) -> Vec<EbookPage> {
    let limit = chars_per_page.max(200);
    let mut pages: Vec<EbookPage> = Vec::new();

    for ch in chapters {
        let mut current_paras: Vec<String> = Vec::new();
        let mut current_chars: usize = 0;

        for para in &ch.paragraphs {
            let trimmed = para.trim();
            if trimmed.is_empty() {
                continue;
            }
            let p_len = trimmed.chars().count();
            if !current_paras.is_empty() && current_chars + p_len > limit {
                pages.push(EbookPage {
                    chapter_title: ch.title.clone(),
                    paragraphs: std::mem::take(&mut current_paras),
                });
                current_chars = 0;
            }
            // Split oversized single paragraphs along sentence/word boundaries
            if p_len > limit * 2 {
                let mut buf = String::new();
                for word in trimmed.split_whitespace() {
                    if !buf.is_empty() && buf.chars().count() + word.chars().count() + 1 > limit {
                        current_paras.push(std::mem::take(&mut buf));
                        pages.push(EbookPage {
                            chapter_title: ch.title.clone(),
                            paragraphs: std::mem::take(&mut current_paras),
                        });
                        current_chars = 0;
                    }
                    if !buf.is_empty() {
                        buf.push(' ');
                    }
                    buf.push_str(word);
                }
                if !buf.is_empty() {
                    current_chars += buf.chars().count();
                    current_paras.push(buf);
                }
            } else {
                current_chars += p_len + 40;
                current_paras.push(trimmed.to_string());
            }
        }

        if !current_paras.is_empty() {
            pages.push(EbookPage {
                chapter_title: ch.title.clone(),
                paragraphs: current_paras,
            });
        }
    }

    if pages.is_empty() {
        pages.push(EbookPage {
            chapter_title: "Trang 1".into(),
            paragraphs: vec!["(Không có nội dung văn bản để hiển thị.)".into()],
        });
    }
    pages
}

// ======================= EPUB PARSER =======================

static RE_ROOTFILE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r#"full-path\s*=\s*["']([^"']+)["']"#).unwrap()
});
static RE_DC_TITLE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?is)<(?:[a-z0-9_]+:)?title[^>]*>(.*?)</(?:[a-z0-9_]+:)?title>").unwrap()
});
static RE_DC_CREATOR: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?is)<(?:[a-z0-9_]+:)?creator[^>]*>(.*?)</(?:[a-z0-9_]+:)?creator>").unwrap()
});
static RE_OPF_ITEM: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?is)<item\b([^>]*)/?>").unwrap()
});
static RE_OPF_ITEMREF: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r#"(?is)<itemref\b[^>]*\bidref\s*=\s*["']([^"']+)["']"#).unwrap()
});
static RE_ATTR_ID: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r#"(?i)\bid\s*=\s*["']([^"']+)["']"#).unwrap()
});
static RE_ATTR_HREF: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r#"(?i)\bhref\s*=\s*["']([^"']+)["']"#).unwrap()
});

pub fn parse_epub(path: &Path) -> Result<EbookDocument, String> {
    let file_size_bytes = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    let file = File::open(path).map_err(|e| format!("Không mở được tệp EPUB: {}", e))?;
    let mut archive = ZipArchive::new(file).map_err(|e| format!("Tệp EPUB không hợp lệ: {}", e))?;

    let fallback_title = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("EPUB Document")
        .to_string();

    let mut title = fallback_title.clone();
    let mut author: Option<String> = None;
    let mut spine_paths: Vec<String> = Vec::new();

    if let Some(container_xml) = read_zip_text(&mut archive, "META-INF/container.xml") {
        if let Some(caps) = RE_ROOTFILE.captures(&container_xml) {
            let opf_path = caps[1].trim().replace('\\', "/");
            if let Some(opf_xml) = read_zip_text(&mut archive, &opf_path) {
                if let Some(t) = RE_DC_TITLE.captures(&opf_xml) {
                    let clean = decode_xml_entities(&strip_tags(&t[1])).trim().to_string();
                    if !clean.is_empty() {
                        title = clean;
                    }
                }
                if let Some(a) = RE_DC_CREATOR.captures(&opf_xml) {
                    let clean = decode_xml_entities(&strip_tags(&a[1])).trim().to_string();
                    if !clean.is_empty() {
                        author = Some(clean);
                    }
                }

                let opf_dir = match opf_path.rfind('/') {
                    Some(pos) => &opf_path[..=pos],
                    None => "",
                };

                let mut manifest: HashMap<String, String> = HashMap::new();
                for caps in RE_OPF_ITEM.captures_iter(&opf_xml) {
                    let attrs = &caps[1];
                    if let (Some(id_c), Some(href_c)) = (RE_ATTR_ID.captures(attrs), RE_ATTR_HREF.captures(attrs)) {
                        let href_dec = percent_decode(href_c[1].trim());
                        let full = resolve_zip_rel(opf_dir, &href_dec);
                        manifest.insert(id_c[1].trim().to_string(), full);
                    }
                }

                for caps in RE_OPF_ITEMREF.captures_iter(&opf_xml) {
                    let idref = caps[1].trim();
                    if let Some(href) = manifest.get(idref) {
                        spine_paths.push(href.clone());
                    }
                }
            }
        }
    }

    // Fallback: gather all HTML/XHTML files in archive order if spine was empty
    if spine_paths.is_empty() {
        let mut htmls: Vec<String> = Vec::new();
        for i in 0..archive.len() {
            if let Ok(entry) = archive.by_index(i) {
                let name = entry.name().to_string();
                let lower = name.to_ascii_lowercase();
                if (lower.ends_with(".xhtml") || lower.ends_with(".html") || lower.ends_with(".htm"))
                    && !lower.contains("nav.")
                {
                    htmls.push(name);
                }
            }
        }
        htmls.sort();
        spine_paths = htmls;
    }

    let mut chapters: Vec<EbookChapter> = Vec::new();
    for (idx, sp) in spine_paths.iter().enumerate() {
        if let Some(html) = read_zip_text(&mut archive, sp) {
            let (ch_title, paragraphs) = html_to_chapter(&html, &format!("Chương {}", idx + 1));
            if !paragraphs.is_empty() {
                chapters.push(EbookChapter {
                    title: ch_title,
                    paragraphs,
                });
            }
        }
    }

    if chapters.is_empty() {
        return Err("Không trích xuất được nội dung văn bản từ tệp EPUB.".into());
    }

    Ok(EbookDocument {
        path: path.to_path_buf(),
        title,
        author,
        format: EbookFormat::Epub,
        file_size_bytes,
        chapters,
    })
}

// ======================= MOBI PARSER (PalmDB + PalmDOC LZ77) =======================

pub fn parse_mobi(path: &Path) -> Result<EbookDocument, String> {
    let bytes = fs::read(path).map_err(|e| format!("Không đọc được tệp MOBI: {}", e))?;
    let file_size_bytes = bytes.len() as u64;
    if bytes.len() < 86 {
        return Err("Tệp MOBI quá nhỏ hoặc bị hỏng.".into());
    }

    let fallback_title = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("MOBI Document")
        .to_string();

    let pdb_name_raw = &bytes[0..32];
    let pdb_name = pdb_name_raw
        .iter()
        .take_while(|&&b| b != 0)
        .copied()
        .collect::<Vec<u8>>();
    let mut title = String::from_utf8_lossy(&pdb_name).trim().to_string();
    if title.is_empty() {
        title = fallback_title;
    }

    let num_records = read_u16_be(&bytes, 76)? as usize;
    if num_records < 2 || 78 + num_records * 8 > bytes.len() {
        return Err("Cấu trúc PalmDB trong tệp MOBI không hợp lệ.".into());
    }

    let mut record_offsets: Vec<usize> = Vec::with_capacity(num_records + 1);
    for i in 0..num_records {
        let off = read_u32_be(&bytes, 78 + i * 8)? as usize;
        record_offsets.push(off.min(bytes.len()));
    }
    record_offsets.push(bytes.len());

    let rec0 = &bytes[record_offsets[0]..record_offsets[1].max(record_offsets[0])];
    if rec0.len() < 16 {
        return Err("PalmDOC header trong tệp MOBI bị thiếu.".into());
    }

    let compression = read_u16_be(rec0, 0)?;
    let _text_length = read_u32_be(rec0, 4)? as usize;
    let text_record_count = (read_u16_be(rec0, 8)? as usize).min(num_records.saturating_sub(1));
    let encryption_type = read_u16_be(rec0, 12)?;

    if encryption_type != 0 {
        return Err("Tệp MOBI có khóa bản quyền DRM nên không thể giải mã trực tiếp.".into());
    }

    let mut is_utf8 = true;
    let mut extra_data_flags: u32 = 0;

    if rec0.len() >= 100 && &rec0[16..20] == b"MOBI" {
        let header_len = read_u32_be(rec0, 20)? as usize;
        let encoding = read_u32_be(rec0, 28)?;
        is_utf8 = encoding == 65001;

        if rec0.len() >= 92 {
            let fn_off = read_u32_be(rec0, 84)? as usize;
            let fn_len = read_u32_be(rec0, 88)? as usize;
            if fn_len > 0 && fn_off + fn_len <= rec0.len() {
                let candidate = String::from_utf8_lossy(&rec0[fn_off..fn_off + fn_len])
                    .trim()
                    .to_string();
                if !candidate.is_empty() {
                    title = candidate;
                }
            }
        }
        if header_len >= 228 && rec0.len() >= 246 {
            extra_data_flags = read_u32_be(rec0, 242)?;
        }
    }

    let mut raw_text: Vec<u8> = Vec::new();
    for r_idx in 1..=text_record_count {
        let start = record_offsets[r_idx];
        let end = record_offsets[r_idx + 1];
        if start >= end || end > bytes.len() {
            continue;
        }
        let mut slice = &bytes[start..end];
        if extra_data_flags != 0 {
            slice = strip_mobi_trailing_data(slice, extra_data_flags);
        }
        match compression {
            1 => raw_text.extend_from_slice(slice),
            2 => palmdoc_lz77_decompress(slice, &mut raw_text),
            17480 => {
                return Err("Tệp MOBI nén Huff/CDIC chưa được hỗ trợ offline (hãy dùng MOBI chuẩn PalmDOC hoặc EPUB).".into());
            }
            other => {
                return Err(format!("Kiểu nén MOBI không hỗ trợ: {}", other));
            }
        }
    }

    let decoded = if is_utf8 {
        String::from_utf8_lossy(&raw_text).to_string()
    } else {
        decode_cp1252(&raw_text)
    };

    // Split by <mbp:pagebreak> if present
    let re_pb = Regex::new(r"(?i)<mbp:pagebreak[^>]*>").unwrap();
    let sections: Vec<&str> = re_pb.split(&decoded).collect();
    let mut chapters: Vec<EbookChapter> = Vec::new();
    for (idx, sec) in sections.iter().enumerate() {
        let (ch_title, paragraphs) = html_to_chapter(sec, &format!("Phần {}", idx + 1));
        if !paragraphs.is_empty() {
            chapters.push(EbookChapter {
                title: ch_title,
                paragraphs,
            });
        }
    }

    if chapters.is_empty() {
        return Err("Không trích xuất được nội dung văn bản từ tệp MOBI.".into());
    }

    Ok(EbookDocument {
        path: path.to_path_buf(),
        title,
        author: None,
        format: EbookFormat::Mobi,
        file_size_bytes,
        chapters,
    })
}

/// PalmDOC LZ77 decompression (compression type = 2).
pub fn palmdoc_lz77_decompress(input: &[u8], out: &mut Vec<u8>) {
    let mut i = 0;
    while i < input.len() {
        let b = input[i];
        i += 1;
        match b {
            0x00 => out.push(0x00),
            0x01..=0x08 => {
                let count = b as usize;
                let end = (i + count).min(input.len());
                out.extend_from_slice(&input[i..end]);
                i = end;
            }
            0x09..=0x7F => out.push(b),
            0x80..=0xBF => {
                if i >= input.len() {
                    break;
                }
                let next = input[i];
                i += 1;
                let pair = ((b as u16) << 8) | (next as u16);
                let dist = ((pair >> 3) & 0x07FF) as usize;
                let len = ((pair & 0x0007) + 3) as usize;
                if dist == 0 || dist > out.len() {
                    continue;
                }
                for _ in 0..len {
                    let src = out.len() - dist;
                    let byte = out[src];
                    out.push(byte);
                }
            }
            0xC0..=0xFF => {
                out.push(b' ');
                out.push(b ^ 0x80);
            }
        }
    }
}

fn strip_mobi_trailing_data(mut data: &[u8], flags: u32) -> &[u8] {
    // Strip multibyte trailing entries indicated by high bits of extra_data_flags
    let mut flag = flags >> 1;
    while flag != 0 {
        if (flag & 1) != 0 && !data.is_empty() {
            // Read backward-encoded variable-width integer at end of record
            let mut size: usize = 0;
            let mut shift = 0;
            let mut pos = data.len();
            while pos > 0 && shift < 28 {
                pos -= 1;
                let b = data[pos];
                size |= ((b & 0x7F) as usize) << shift;
                shift += 7;
                if (b & 0x80) != 0 {
                    break;
                }
            }
            if size > 0 && size <= data.len() {
                data = &data[..data.len() - size];
            }
        }
        flag >>= 1;
    }
    if (flags & 1) != 0 && !data.is_empty() {
        let overlap = ((data[data.len() - 1] & 0x03) + 1) as usize;
        if overlap <= data.len() {
            data = &data[..data.len() - overlap];
        }
    }
    data
}

fn decode_cp1252(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len());
    for &b in bytes {
        let ch = match b {
            0x80 => '€',
            0x82 => '‚',
            0x83 => 'ƒ',
            0x84 => '„',
            0x85 => '…',
            0x86 => '†',
            0x87 => '‡',
            0x88 => 'ˆ',
            0x89 => '‰',
            0x8A => 'Š',
            0x8B => '‹',
            0x8C => 'Œ',
            0x8E => 'Ž',
            0x91 => '‘',
            0x92 => '’',
            0x93 => '“',
            0x94 => '”',
            0x95 => '•',
            0x96 => '–',
            0x97 => '—',
            0x98 => '˜',
            0x99 => '™',
            0x9A => 'š',
            0x9B => '›',
            0x9C => 'œ',
            0x9E => 'ž',
            0x9F => 'Ÿ',
            _ => b as char,
        };
        s.push(ch);
    }
    s
}

// ======================= DOCX PARSER (OOXML + OMML Math) =======================

static RE_W_PARAGRAPH: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?is)<w:p(?:\s[^>]*)?>(.*?)</w:p>").unwrap()
});
static RE_W_HEADING: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r#"(?i)<w:pStyle[^>]*w:val\s*=\s*["'](Heading\d|Title|Tiêu đề)[^"']*["']"#).unwrap()
});
static RE_OMATH: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?is)<m:oMath[^>]*>(.*?)</m:oMath>").unwrap()
});
static RE_OMML_FRAC: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?is)<m:f\b[^>]*>.*?<m:num[^>]*>(.*?)</m:num>.*?<m:den[^>]*>(.*?)</m:den>.*?</m:f>").unwrap()
});
static RE_OMML_SUP: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?is)<m:sSup\b[^>]*>.*?<m:e[^>]*>(.*?)</m:e>.*?<m:sup[^>]*>(.*?)</m:sup>.*?</m:sSup>").unwrap()
});
static RE_OMML_SUB: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?is)<m:sSub\b[^>]*>.*?<m:e[^>]*>(.*?)</m:e>.*?<m:sub[^>]*>(.*?)</m:sub>.*?</m:sSub>").unwrap()
});
static RE_OMML_RAD: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?is)<m:rad\b[^>]*>.*?<m:e[^>]*>(.*?)</m:e>.*?</m:rad>").unwrap()
});
static RE_W_TOKEN: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?is)<w:t(?:\s[^>]*)?>(.*?)</w:t>|<m:t(?:\s[^>]*)?>(.*?)</m:t>|<w:tab\s*/>|<w:br[^>]*/?>").unwrap()
});

pub fn parse_docx(path: &Path) -> Result<EbookDocument, String> {
    let file_size_bytes = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    let file = File::open(path).map_err(|e| format!("Không mở được tệp DOCX: {}", e))?;
    let mut archive = ZipArchive::new(file).map_err(|e| format!("Tệp DOCX không hợp lệ: {}", e))?;

    let fallback_title = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Word Document")
        .to_string();

    let mut title = fallback_title;
    let mut author: Option<String> = None;

    if let Some(core_xml) = read_zip_text(&mut archive, "docProps/core.xml") {
        if let Some(t) = RE_DC_TITLE.captures(&core_xml) {
            let clean = decode_xml_entities(&strip_tags(&t[1])).trim().to_string();
            if !clean.is_empty() {
                title = clean;
            }
        }
        if let Some(a) = RE_DC_CREATOR.captures(&core_xml) {
            let clean = decode_xml_entities(&strip_tags(&a[1])).trim().to_string();
            if !clean.is_empty() {
                author = Some(clean);
            }
        }
    }

    let doc_xml = read_zip_text(&mut archive, "word/document.xml")
        .ok_or_else(|| "Không tìm thấy word/document.xml trong tệp DOCX.".to_string())?;

    let mut chapters: Vec<EbookChapter> = Vec::new();
    let mut cur_title = title.clone();
    let mut cur_paras: Vec<String> = Vec::new();

    for caps in RE_W_PARAGRAPH.captures_iter(&doc_xml) {
        let p_inner = &caps[1];
        let is_heading = RE_W_HEADING.is_match(p_inner);

        // Pre-format OMML blocks (<m:oMath>...) into readable linear math before token extraction
        let formatted_xml = RE_OMATH.replace_all(p_inner, |mc: &regex::Captures| {
            let math_str = render_omml_readable(&mc[1]);
            format!("<w:t> {} </w:t>", math_str)
        });

        let mut para = String::new();
        for tok in RE_W_TOKEN.captures_iter(&formatted_xml) {
            if let Some(wt) = tok.get(1) {
                para.push_str(&decode_xml_entities(wt.as_str()));
            } else if let Some(mt) = tok.get(2) {
                para.push_str(&decode_xml_entities(mt.as_str()));
            } else {
                let whole = tok.get(0).map(|m| m.as_str()).unwrap_or("");
                if whole.to_ascii_lowercase().starts_with("<w:tab") {
                    para.push_str("    ");
                } else {
                    para.push('\n');
                }
            }
        }

        let clean = para.trim().to_string();
        if clean.is_empty() {
            continue;
        }
        if is_heading && !cur_paras.is_empty() {
            chapters.push(EbookChapter {
                title: cur_title,
                paragraphs: std::mem::take(&mut cur_paras),
            });
            cur_title = clean.clone();
            cur_paras.push(clean);
        } else {
            if is_heading && cur_paras.is_empty() {
                cur_title = clean.clone();
            }
            cur_paras.push(clean);
        }
    }

    if !cur_paras.is_empty() {
        chapters.push(EbookChapter {
            title: cur_title,
            paragraphs: cur_paras,
        });
    }

    if chapters.is_empty() {
        return Err("Tệp DOCX không có nội dung văn bản.".into());
    }

    Ok(EbookDocument {
        path: path.to_path_buf(),
        title,
        author,
        format: EbookFormat::Docx,
        file_size_bytes,
        chapters,
    })
}

fn render_omml_readable(omml_inner: &str) -> String {
    let mut s = omml_inner.to_string();
    // Iteratively resolve nested fractions, roots, superscripts, subscripts
    for _ in 0..4 {
        let prev = s.clone();
        s = RE_OMML_RAD
            .replace_all(&s, |c: &regex::Captures| {
                format!("<m:t>√({})</m:t>", extract_m_text(&c[1]))
            })
            .into_owned();
        s = RE_OMML_SUP
            .replace_all(&s, |c: &regex::Captures| {
                format!("<m:t>{}^({})</m:t>", extract_m_text(&c[1]), extract_m_text(&c[2]))
            })
            .into_owned();
        s = RE_OMML_SUB
            .replace_all(&s, |c: &regex::Captures| {
                format!("<m:t>{}_({})</m:t>", extract_m_text(&c[1]), extract_m_text(&c[2]))
            })
            .into_owned();
        s = RE_OMML_FRAC
            .replace_all(&s, |c: &regex::Captures| {
                format!("<m:t>({})/({})</m:t>", extract_m_text(&c[1]), extract_m_text(&c[2]))
            })
            .into_owned();
        if s == prev {
            break;
        }
    }
    extract_m_text(&s)
}

fn extract_m_text(xml: &str) -> String {
    let mut out = String::new();
    for tok in RE_W_TOKEN.captures_iter(xml) {
        if let Some(wt) = tok.get(1) {
            out.push_str(&decode_xml_entities(wt.as_str()));
        } else if let Some(mt) = tok.get(2) {
            out.push_str(&decode_xml_entities(mt.as_str()));
        }
    }
    if out.is_empty() {
        decode_xml_entities(&strip_tags(xml)).trim().to_string()
    } else {
        out.trim().to_string()
    }
}

// ======================= HTML / XML HELPERS =======================

static RE_SCRIPT_STYLE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?is)<(script|style|head|title)[^>]*>.*?</(script|style|head|title)>").unwrap()
});
static RE_HEADING_TAG: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?is)<h[1-3][^>]*>(.*?)</h[1-3]>").unwrap()
});
static RE_BLOCK_BREAK: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?is)</?(?:p|div|h[1-6]|li|tr|blockquote|section|article|br)\b[^>]*>").unwrap()
});
static RE_ANY_TAG: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?is)<[^>]+>").unwrap());
static RE_SPACES: Lazy<Regex> = Lazy::new(|| Regex::new(r"[ \t\r]+").unwrap());

fn html_to_chapter(html: &str, default_title: &str) -> (String, Vec<String>) {
    let ch_title = RE_HEADING_TAG
        .captures(html)
        .map(|c| decode_xml_entities(&strip_tags(&c[1])).trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| default_title.to_string());

    let no_head = RE_SCRIPT_STYLE.replace_all(html, "\n");
    let with_breaks = RE_BLOCK_BREAK.replace_all(&no_head, "\n");
    let no_tags = RE_ANY_TAG.replace_all(&with_breaks, "");
    let decoded = decode_xml_entities(&no_tags);

    let mut paragraphs: Vec<String> = Vec::new();
    for line in decoded.lines() {
        let collapsed = RE_SPACES.replace_all(line.trim(), " ").trim().to_string();
        if !collapsed.is_empty() {
            paragraphs.push(collapsed);
        }
    }
    (ch_title, paragraphs)
}

fn strip_tags(s: &str) -> String {
    RE_ANY_TAG.replace_all(s, "").into_owned()
}

pub fn decode_xml_entities(input: &str) -> String {
    if !input.contains('&') {
        return input.to_string();
    }
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'&' {
            if let Some(rel_semi) = input[i..].find(';') {
                if rel_semi <= 12 {
                    let entity = &input[i + 1..i + rel_semi];
                    let replacement = match entity {
                        "amp" => Some("&".to_string()),
                        "lt" => Some("<".to_string()),
                        "gt" => Some(">".to_string()),
                        "quot" => Some("\"".to_string()),
                        "apos" => Some("'".to_string()),
                        "nbsp" => Some(" ".to_string()),
                        "ndash" => Some("–".to_string()),
                        "mdash" => Some("—".to_string()),
                        "hellip" => Some("…".to_string()),
                        "lsquo" => Some("‘".to_string()),
                        "rsquo" => Some("’".to_string()),
                        "ldquo" => Some("“".to_string()),
                        "rdquo" => Some("”".to_string()),
                        _ if entity.starts_with("#x") || entity.starts_with("#X") => {
                            u32::from_str_radix(&entity[2..], 16)
                                .ok()
                                .and_then(char::from_u32)
                                .map(|c| c.to_string())
                        }
                        _ if entity.starts_with('#') => entity[1..]
                            .parse::<u32>()
                            .ok()
                            .and_then(char::from_u32)
                            .map(|c| c.to_string()),
                        _ => None,
                    };
                    if let Some(rep) = replacement {
                        out.push_str(&rep);
                        i += rel_semi + 1;
                        continue;
                    }
                }
            }
        }
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn read_zip_text(archive: &mut ZipArchive<File>, target: &str) -> Option<String> {
    if let Ok(mut f) = archive.by_name(target) {
        let mut s = String::new();
        if f.read_to_string(&mut s).is_ok() {
            return Some(s);
        }
    }
    // Case-insensitive / leading-slash fallback
    let norm = target.trim_start_matches('/').to_ascii_lowercase();
    for i in 0..archive.len() {
        if let Ok(mut f) = archive.by_index(i) {
            if f.name().trim_start_matches('/').to_ascii_lowercase() == norm {
                let mut s = String::new();
                if f.read_to_string(&mut s).is_ok() {
                    return Some(s);
                }
            }
        }
    }
    None
}

fn resolve_zip_rel(base_dir: &str, href: &str) -> String {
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

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(val) = u8::from_str_radix(hex, 16) {
                    out.push(val);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn read_u16_be(buf: &[u8], off: usize) -> Result<u16, String> {
    if off + 2 > buf.len() {
        return Err("Dữ liệu MOBI bị cắt ngắn (u16).".into());
    }
    Ok(u16::from_be_bytes([buf[off], buf[off + 1]]))
}

fn read_u32_be(buf: &[u8], off: usize) -> Result<u32, String> {
    if off + 4 > buf.len() {
        return Err("Dữ liệu MOBI bị cắt ngắn (u32).".into());
    }
    Ok(u32::from_be_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]]))
}
