#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::PathBuf;

use pdf_math_studio::latex_omml::latex_to_omml_fragment;
use pdf_math_studio::page_range::parse_page_range;
use pdf_math_studio::pdf_engine::bind_pdfium;
use pdf_math_studio::print_engine::list_installed_printers;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--self-check") {
        let pages = parse_page_range("1-3, 7, 10-12", 15).expect("page_range failed");
        assert_eq!(pages, vec![0, 1, 2, 6, 9, 10, 11]);
        let omml = latex_to_omml_fragment(r"\frac{-b \pm \sqrt{b^2 - 4ac}}{2a}", true);
        assert!(omml.contains("<m:f>") && omml.contains("<m:num>") && omml.contains("<m:den>"));
        bind_pdfium().expect("pdfium.dll binding failed");
        let printers = list_installed_printers();
        println!(
            "PDF Studio v3.0 (Pure Rust, PDF/EPUB/MOBI/DOCX, Orange UI, MIT License) OK! Printers detected: {}",
            printers.printers.len()
        );
        return;
    }

    let initial_pdf = args
        .iter()
        .skip(1)
        .find(|a| !a.starts_with('-'))
        .map(PathBuf::from);

    if let Err(err) = pdf_math_studio::ui::run_gui(initial_pdf) {
        eprintln!("Lỗi: {}", err);
        std::process::exit(1);
    }
}
