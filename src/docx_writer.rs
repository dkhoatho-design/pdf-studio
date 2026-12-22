//! 100% Pure-Rust OOXML (.docx) writer supporting:
//! - Mode 1: Exact Layout Word (portrait/landscape sections, zero margins, PNG/JPEG images)
//! - Mode 2: Editable Word with Times New Roman Vietnamese text, native OMML MS Equations, and inline figures.

use std::fs::File;
use std::io::Write;
use std::path::Path;

use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use crate::latex_omml::{latex_to_omml_fragment, xml_escape};
use crate::math_detector::{group_multiline_math_structures, parse_line_into_segments, LineBlock, Segment};

const EMU_PER_PT: f64 = 12_700.0;
const TWIPS_PER_PT: f64 = 20.0;

#[derive(Debug, Clone)]
pub struct ExactPageImage {
    pub width_pt: f64,
    pub height_pt: f64,
    pub ext: &'static str, // "png" or "jpg"
    pub bytes: Vec<u8>,
}

struct MediaItem {
    rel_id: String,
    filename: String,
    ext: &'static str,
    bytes: Vec<u8>,
}

/// Write Mode 1 ('Word giữ nguyên trang'): each selected PDF page as an exact-proportion image section.
pub fn write_exact_layout_docx(output_path: &Path, pages: &[ExactPageImage]) -> Result<(), String> {
    if pages.is_empty() {
        return Err("Không có trang nào để xuất Word.".to_string());
    }
    if let Some(parent) = output_path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("Không tạo được thư mục lưu: {}", e))?;
    }

    let mut media = Vec::with_capacity(pages.len());
    let mut body_xml = String::new();
    let total = pages.len();

    for (idx, p) in pages.iter().enumerate() {
        let rel_id = format!("rId{}", idx + 2); // rId1 reserved for styles.xml
        let filename = format!("page_{}.{}", idx + 1, p.ext);
        let doc_pr_id = idx + 1;

        media.push(MediaItem {
            rel_id: rel_id.clone(),
            filename,
            ext: p.ext,
            bytes: p.bytes.clone(),
        });

        let cx = (p.width_pt * EMU_PER_PT).round() as u64;
        let cy = ((p.height_pt - 0.5).max(10.0) * EMU_PER_PT).round() as u64;

        let drawing_xml = build_inline_drawing_xml(&rel_id, doc_pr_id, cx, cy, &format!("Page {}", idx + 1));

        let w_twips = (p.width_pt * TWIPS_PER_PT).round() as u64;
        let h_twips = (p.height_pt * TWIPS_PER_PT).round() as u64;
        let orient = if p.width_pt > p.height_pt { "landscape" } else { "portrait" };
        let sect_pr = format!(
            "<w:sectPr><w:pgSz w:w=\"{}\" w:h=\"{}\" w:orient=\"{}\"/><w:pgMar w:top=\"0\" w:right=\"0\" w:bottom=\"0\" w:left=\"0\" w:header=\"0\" w:footer=\"0\" w:gutter=\"0\"/></w:sectPr>",
            w_twips, h_twips, orient
        );

        let is_last = idx + 1 == total;
        if is_last {
            body_xml.push_str(&format!(
                "<w:p><w:pPr><w:spacing w:before=\"0\" w:after=\"0\" w:line=\"240\" w:lineRule=\"auto\"/></w:pPr><w:r>{}</w:r></w:p>",
                drawing_xml
            ));
            body_xml.push_str(&sect_pr);
        } else {
            // Attach section break directly to the paragraph of this page so Word inserts no extra blank page
            body_xml.push_str(&format!(
                "<w:p><w:pPr><w:spacing w:before=\"0\" w:after=\"0\" w:line=\"240\" w:lineRule=\"auto\"/>{}</w:pPr><w:r>{}</w:r></w:p>",
                sect_pr, drawing_xml
            ));
        }
    }

    write_ooxml_zip(output_path, &body_xml, &media)
}

/// Builder for Mode 2 ('Word chỉnh sửa được') with Times New Roman text, native OMML equations, and inline figures.
pub struct EditableDocxBuilder {
    body_xml: String,
    media: Vec<MediaItem>,
    pub equations_created: usize,
    pub figures_embedded: usize,
}

impl EditableDocxBuilder {
    pub fn new() -> Self {
        Self {
            body_xml: String::new(),
            media: Vec::new(),
            equations_created: 0,
            figures_embedded: 0,
        }
    }

    pub fn add_heading(&mut self, text: &str) {
        self.body_xml.push_str(&format!(
            "<w:p><w:pPr><w:spacing w:before=\"120\" w:after=\"120\"/></w:pPr><w:r><w:rPr><w:b/><w:sz w:val=\"28\"/><w:szCs w:val=\"28\"/></w:rPr><w:t xml:space=\"preserve\">{}</w:t></w:r></w:p>",
            xml_escape(text)
        ));
    }

    pub fn add_bold_paragraph(&mut self, text: &str) {
        self.body_xml.push_str(&format!(
            "<w:p><w:r><w:rPr><w:b/></w:rPr><w:t xml:space=\"preserve\">{}</w:t></w:r></w:p>",
            xml_escape(text)
        ));
    }

    pub fn add_display_equation(&mut self, latex: &str) {
        let omml = latex_to_omml_fragment(latex, true);
        self.body_xml.push_str(&format!(
            "<w:p><w:pPr><w:jc w:val=\"center\"/><w:spacing w:before=\"80\" w:after=\"80\"/></w:pPr>{}</w:p>",
            omml
        ));
        self.equations_created += 1;
    }

    pub fn add_page_break(&mut self) {
        self.body_xml
            .push_str("<w:p><w:r><w:br w:type=\"page\"/></w:r></w:p>");
    }

    pub fn add_lines(&mut self, lines: &[String]) {
        let blocks = group_multiline_math_structures(lines);
        for block in blocks {
            match block {
                LineBlock::DisplayMath(latex) => {
                    self.add_display_equation(&latex);
                }
                LineBlock::Line(raw_line) => {
                    let segs = parse_line_into_segments(&raw_line);
                    if segs.is_empty() {
                        continue;
                    }
                    if segs.len() == 1 {
                        if let Segment::Math { ref latex, display: true } = segs[0] {
                            self.add_display_equation(latex);
                            continue;
                        }
                    }

                    self.body_xml.push_str("<w:p>");
                    for seg in segs {
                        match seg {
                            Segment::Text(t) => {
                                self.body_xml.push_str(&format!(
                                    "<w:r><w:t xml:space=\"preserve\">{}</w:t></w:r>",
                                    xml_escape(&t)
                                ));
                            }
                            Segment::Math { latex, .. } => {
                                let omml = latex_to_omml_fragment(&latex, false);
                                self.body_xml.push_str(&omml);
                                self.equations_created += 1;
                            }
                        }
                    }
                    self.body_xml.push_str("</w:p>");
                }
            }
        }
    }

    pub fn add_inline_png(&mut self, png_bytes: Vec<u8>, width_pt: f64, height_pt: f64) {
        let idx = self.media.len() + 1;
        let rel_id = format!("rId{}", idx + 1); // rId1 = styles.xml
        let filename = format!("figure_{}.png", idx);
        let cx = (width_pt * EMU_PER_PT).round() as u64;
        let cy = (height_pt * EMU_PER_PT).round() as u64;

        self.media.push(MediaItem {
            rel_id: rel_id.clone(),
            filename,
            ext: "png",
            bytes: png_bytes,
        });

        let drawing = build_inline_drawing_xml(&rel_id, idx, cx, cy, &format!("Figure {}", idx));
        self.body_xml.push_str(&format!(
            "<w:p><w:pPr><w:jc w:val=\"center\"/><w:spacing w:before=\"100\" w:after=\"100\"/></w:pPr><w:r>{}</w:r></w:p>",
            drawing
        ));
        self.figures_embedded += 1;
    }

    pub fn save(mut self, output_path: &Path) -> Result<(), String> {
        if let Some(parent) = output_path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("Không tạo được thư mục lưu: {}", e))?;
        }
        // Standard A4 portrait section with comfortable 1-inch margins
        self.body_xml.push_str(
            "<w:sectPr><w:pgSz w:w=\"11906\" w:h=\"16838\"/><w:pgMar w:top=\"1134\" w:right=\"1134\" w:bottom=\"1134\" w:left=\"1417\" w:header=\"708\" w:footer=\"708\" w:gutter=\"0\"/></w:sectPr>",
        );
        write_ooxml_zip(output_path, &self.body_xml, &self.media)
    }
}

pub fn export_formulas_to_docx(formulas: &[(&str, &str)], output_path: &Path) -> Result<(), String> {
    let mut builder = EditableDocxBuilder::new();
    builder.add_heading("Công thức Toán học xuất sang phương trình Word (OMML)");
    for (idx, (label, latex)) in formulas.iter().enumerate() {
        if !label.is_empty() {
            builder.add_bold_paragraph(&format!("{}. {}", idx + 1, label));
        }
        builder.add_display_equation(latex);
    }
    builder.save(output_path)
}

fn build_inline_drawing_xml(rel_id: &str, doc_pr_id: usize, cx: u64, cy: u64, name: &str) -> String {
    format!(
        "<w:drawing>\
         <wp:inline distT=\"0\" distB=\"0\" distL=\"0\" distR=\"0\">\
           <wp:extent cx=\"{cx}\" cy=\"{cy}\"/>\
           <wp:effectExtent l=\"0\" t=\"0\" r=\"0\" b=\"0\"/>\
           <wp:docPr id=\"{doc_pr_id}\" name=\"{name}\"/>\
           <wp:cNvGraphicFramePr><a:graphicFrameLocks xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" noChangeAspect=\"1\"/></wp:cNvGraphicFramePr>\
           <a:graphic xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\">\
             <a:graphicData uri=\"http://schemas.openxmlformats.org/drawingml/2006/picture\">\
               <pic:pic xmlns:pic=\"http://schemas.openxmlformats.org/drawingml/2006/picture\">\
                 <pic:nvPicPr>\
                   <pic:cNvPr id=\"{doc_pr_id}\" name=\"{name}\"/>\
                   <pic:cNvPicPr/>\
                 </pic:nvPicPr>\
                 <pic:blipFill>\
                   <a:blip r:embed=\"{rel_id}\"/>\
                   <a:stretch><a:fillRect/></a:stretch>\
                 </pic:blipFill>\
                 <pic:spPr>\
                   <a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"{cx}\" cy=\"{cy}\"/></a:xfrm>\
                   <a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom>\
                 </pic:spPr>\
               </pic:pic>\
             </a:graphicData>\
           </a:graphic>\
         </wp:inline>\
         </w:drawing>",
        cx = cx,
        cy = cy,
        doc_pr_id = doc_pr_id,
        name = xml_escape(name),
        rel_id = rel_id,
    )
}

fn write_ooxml_zip(output_path: &Path, body_xml: &str, media: &[MediaItem]) -> Result<(), String> {
    let file = File::create(output_path).map_err(|e| format!("Không tạo được tệp .docx: {}", e))?;
    let mut zip = ZipWriter::new(file);
    let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

    // 1. [Content_Types].xml
    let has_png = media.iter().any(|m| m.ext == "png");
    let has_jpg = media.iter().any(|m| m.ext == "jpg");
    let mut ct = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
         <Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">\
         <Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>\
         <Default Extension=\"xml\" ContentType=\"application/xml\"/>",
    );
    if has_png {
        ct.push_str("<Default Extension=\"png\" ContentType=\"image/png\"/>");
    }
    if has_jpg {
        ct.push_str("<Default Extension=\"jpg\" ContentType=\"image/jpeg\"/>");
    }
    ct.push_str(
        "<Override PartName=\"/word/document.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml\"/>\
         <Override PartName=\"/word/styles.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml\"/>\
         </Types>",
    );

    zip.start_file("[Content_Types].xml", opts).map_err(|e| e.to_string())?;
    zip.write_all(ct.as_bytes()).map_err(|e| e.to_string())?;

    // 2. _rels/.rels
    let root_rels = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
        <Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">\
        <Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument\" Target=\"word/document.xml\"/>\
        </Relationships>";
    zip.start_file("_rels/.rels", opts).map_err(|e| e.to_string())?;
    zip.write_all(root_rels.as_bytes()).map_err(|e| e.to_string())?;

    // 3. word/_rels/document.xml.rels
    let mut doc_rels = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
         <Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">\
         <Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles\" Target=\"styles.xml\"/>",
    );
    for m in media {
        doc_rels.push_str(&format!(
            "<Relationship Id=\"{}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/image\" Target=\"media/{}\"/>",
            m.rel_id, m.filename
        ));
    }
    doc_rels.push_str("</Relationships>");
    zip.start_file("word/_rels/document.xml.rels", opts).map_err(|e| e.to_string())?;
    zip.write_all(doc_rels.as_bytes()).map_err(|e| e.to_string())?;

    // 4. word/styles.xml (Times New Roman 12pt Vietnamese default)
    let styles_xml = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
        <w:styles xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\">\
        <w:docDefaults><w:rPrDefault><w:rPr>\
          <w:rFonts w:ascii=\"Times New Roman\" w:hAnsi=\"Times New Roman\" w:cs=\"Times New Roman\" w:eastAsia=\"Times New Roman\"/>\
          <w:sz w:val=\"24\"/><w:szCs w:val=\"24\"/>\
        </w:rPr></w:rPrDefault></w:docDefaults>\
        <w:style w:type=\"paragraph\" w:default=\"1\" w:styleId=\"Normal\">\
          <w:name w:val=\"Normal\"/>\
          <w:pPr><w:spacing w:after=\"100\" w:line=\"276\" w:lineRule=\"auto\"/></w:pPr>\
        </w:style>\
        </w:styles>";
    zip.start_file("word/styles.xml", opts).map_err(|e| e.to_string())?;
    zip.write_all(styles_xml.as_bytes()).map_err(|e| e.to_string())?;

    // 5. word/document.xml
    let doc_xml = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
         <w:document xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\" \
                     xmlns:m=\"http://schemas.openxmlformats.org/officeDocument/2006/math\" \
                     xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\" \
                     xmlns:wp=\"http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing\">\
         <w:body>{}</w:body></w:document>",
        body_xml
    );
    zip.start_file("word/document.xml", opts).map_err(|e| e.to_string())?;
    zip.write_all(doc_xml.as_bytes()).map_err(|e| e.to_string())?;

    // 6. Media images
    let img_opts = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    for m in media {
        zip.start_file(format!("word/media/{}", m.filename), img_opts)
            .map_err(|e| e.to_string())?;
        zip.write_all(&m.bytes).map_err(|e| e.to_string())?;
    }

    zip.finish().map_err(|e| format!("Lỗi hoàn tất tệp .docx: {}", e))?;
    Ok(())
}
