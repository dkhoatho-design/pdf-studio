//! Modern Warm-Orange PDF Reader & Math Studio UI (100% Pure Rust, `eframe`/`egui`).
//!
//! Highlights:
//! - Bilingual UI & Working Language switcher (Vietnamese / English) inside Option menu
//! - Clean 1-row Microsoft Word Fluent icon-only toolbar (44px) with hover tooltips
//! - Home tab includes Fit One Full Page, Fit Two Full Pages, Print, Print Preview, Option
//! - Narrow half-width right tools panel (195px) leaving maximum reading space
//! - Default save directory set to Desktop, persisted via settings.json
//! - Offline Read Aloud (TTS) for Vietnamese & English (Windows WinRT OneCore)

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

use eframe::egui::{
    self, Color32, ColorImage, CursorIcon, FontData, FontDefinitions, FontFamily, Id, Key, Pos2,
    Rect, RichText, Rounding, Sense, Stroke, TextureHandle, TextureOptions, Vec2,
};
use serde::{Deserialize, Serialize};

use crate::cover_cache::CoverCachePool;
use crate::docx_writer::export_formulas_to_docx;
use crate::ebook_reader::{detect_ebook_format, load_ebook, EbookDocument, EbookPage};
use crate::gemini_math::GeminiKeyPool;
use crate::icons::{
    primary_orange_button, ribbon_compact_button, ribbon_icon_only_button, toolbar_icon_button,
    ToolIcon, INK_DARK, INK_MUTED, ORANGE_BORDER, ORANGE_DARK, ORANGE_PRIMARY, ORANGE_SOFT,
    ORANGE_TINT,
};
use crate::library::{LibraryDocKind, LibraryItem, LibraryStore};
use crate::neural_tts::is_neural_vi_installed;
use crate::page_range::parse_page_range;
use crate::pdf_engine::{
    crop_page_region_png, export_pdf_to_word_editable, export_pdf_to_word_exact,
    extract_region_text, get_pdf_info, merge_pdfs, recognize_cropped_formula,
    rotate_pdf_pages, split_pdf, ImageQualityPreset, PdfInfo,
};
use crate::prefetch_engine::{PdfPrefetchPool, PrefetchKey};
use crate::print_engine::{
    list_installed_printers, print_pdf_pages, render_print_preview_page, PrintOrientation,
    PrintSettings,
};
use crate::view_features::{
    compute_word_count, extract_all_pages_text, DocumentWordStats, PageLayoutMode,
    ReadAloudController, SplitViewMode, TtsLanguage, TtsVoiceProfile, VisualMode,
};
use crate::worker::{BackgroundWorker, WorkerEvent};

const MAX_CACHED_PAGES: usize = 42;
const MAX_CACHED_THUMBS: usize = 80;
const PAGE_GAP_PX: f32 = 16.0;
const BASE_DPI: f32 = 110.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum UiLang {
    Vi,
    En,
}

#[inline]
fn tr(lang: UiLang, vi: &'static str, en: &'static str) -> &'static str {
    match lang {
        UiLang::Vi => vi,
        UiLang::En => en,
    }
}

#[inline]
fn tts_label_for(ui_lang: UiLang, tts_lang: TtsLanguage) -> &'static str {
    match ui_lang {
        UiLang::Vi => tts_lang.label_vi(),
        UiLang::En => tts_lang.label_en(),
    }
}

#[inline]
fn voice_profile_label(ui_lang: UiLang, vp: TtsVoiceProfile) -> &'static str {
    match ui_lang {
        UiLang::Vi => vp.label_vi(),
        UiLang::En => vp.label_en(),
    }
}

fn render_neural_tts_panel(ui: &mut egui::Ui, tts: &ReadAloudController, lang: UiLang) {
    let is_en = matches!(lang, UiLang::En);
    let installed = is_neural_vi_installed();
    let running = tts.neural_installer.is_running();

    egui::Frame::none()
        .fill(if installed { Color32::from_rgb(236, 253, 245) } else { ORANGE_SOFT })
        .stroke(Stroke::new(
            1.0_f32,
            if installed { Color32::from_rgb(110, 231, 183) } else { ORANGE_BORDER },
        ))
        .rounding(Rounding::same(8.0))
        .inner_margin(egui::Margin::symmetric(10.0, 8.0))
        .show(ui, |ui| {
            ui.label(
                RichText::new(format!(
                    "{}: {}",
                    tr(lang, "Bộ đọc hiện tại", "Active Engine"),
                    tts.active_engine_summary(is_en)
                ))
                .small()
                .strong()
                .color(if installed { Color32::from_rgb(6, 95, 70) } else { ORANGE_DARK }),
            );
            if running {
                let pct = tts.neural_installer.progress_pct();
                let msg = tts.neural_installer.status_text(is_en);
                ui.add_space(4.0);
                ui.add(
                    egui::ProgressBar::new((pct as f32) / 100.0)
                        .show_percentage()
                        .animate(true),
                );
                if !msg.is_empty() {
                    ui.label(RichText::new(msg).small().color(INK_DARK));
                }
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(120));
            } else if !installed {
                ui.add_space(4.0);
                ui.label(
                    RichText::new(tr(
                        lang,
                        "Giọng Windows mặc định nghe hơi cứng. Bấm nút dưới để cài gói giọng AI Neural tiếng Việt (Piper VITS, miễn phí 100% offline, tự nhiên như Android).",
                        "Default Windows voice sounds robotic. Click below to install free Offline Vietnamese Neural AI voices (Piper VITS, natural studio quality).",
                    ))
                    .small()
                    .color(INK_MUTED),
                );
                ui.add_space(4.0);
                if ui
                    .add(
                        egui::Button::new(
                            RichText::new(tr(
                                lang,
                                "⬇ Tải giọng AI Neural tiếng Việt (~100 MB, 1 lần duy nhất)",
                                "⬇ Install Vietnamese Neural AI Voices (~100 MB, one-time)",
                            ))
                            .small()
                            .strong()
                            .color(Color32::WHITE),
                        )
                        .fill(ORANGE_PRIMARY)
                        .rounding(Rounding::same(6.0)),
                    )
                    .clicked()
                {
                    tts.neural_installer.start_install();
                }
                if let Some(err) = tts.neural_installer.last_error() {
                    ui.label(RichText::new(err).small().color(Color32::from_rgb(185, 28, 28)));
                }
            } else {
                ui.label(
                    RichText::new(tr(
                        lang,
                        "✓ Đã cài giọng AI Neural Offline (Nữ HD 22kHz + Nam VIVOS). Đọc tự nhiên không cần mạng!",
                        "✓ Offline Neural AI voices installed (22kHz Female HD + Male VIVOS). Natural speech 100% offline!",
                    ))
                    .small()
                    .color(Color32::from_rgb(6, 95, 70)),
                );
            }
        });
}

fn default_voice_id() -> String {
    "male_south".into()
}

fn default_true() -> bool {
    true
}

fn default_azure_region() -> String {
    "southeastasia".into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct AppSettings {
    lang: UiLang,
    output_dir: String,
    tts_lang: String,
    #[serde(default = "default_voice_id")]
    tts_voice_profile: String,
    #[serde(default = "default_true")]
    tts_use_neural: bool,
    #[serde(default)]
    azure_speech_key: String,
    #[serde(default = "default_azure_region")]
    azure_speech_region: String,
    #[serde(default)]
    gemini_api_keys: String,
    #[serde(default)]
    library_current_dir: String,
    show_left_thumbs: bool,
    show_right_tools: bool,
    show_status_bar: bool,
    show_rulers: bool,
    #[serde(default = "default_true")]
    gpu_acceleration: bool,
    #[serde(default = "default_true")]
    open_library_on_start: bool,
}

fn default_desktop_dir() -> String {
    std::env::var("USERPROFILE")
        .map(|h| PathBuf::from(h).join("Desktop").to_string_lossy().to_string())
        .unwrap_or_else(|_| "Desktop".into())
}

fn settings_file_path() -> Option<PathBuf> {
    std::env::var("APPDATA")
        .ok()
        .map(|base| PathBuf::from(base).join("PDFStudio").join("settings.json"))
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            lang: UiLang::Vi,
            output_dir: default_desktop_dir(),
            tts_lang: "auto".into(),
            tts_voice_profile: default_voice_id(),
            tts_use_neural: true,
            azure_speech_key: String::new(),
            azure_speech_region: default_azure_region(),
            gemini_api_keys: String::new(),
            library_current_dir: default_desktop_dir(),
            show_left_thumbs: true,
            show_right_tools: true,
            show_status_bar: true,
            show_rulers: false,
            gpu_acceleration: true,
            open_library_on_start: true,
        }
    }
}

impl AppSettings {
    fn load() -> Self {
        if let Some(path) = settings_file_path() {
            if let Ok(raw) = std::fs::read_to_string(&path) {
                if let Ok(parsed) = serde_json::from_str::<Self>(&raw) {
                    return parsed;
                }
            }
        }
        Self::default()
    }

    fn save(&self) {
        if let Some(path) = settings_file_path() {
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            if let Ok(json) = serde_json::to_string_pretty(self) {
                let _ = std::fs::write(path, json);
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RibbonTab {
    Home,
    View,
    Tools,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WordMode {
    Exact,
    Editable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EditableEngine {
    Offline,
    Gemini,
}

#[derive(Debug, Clone)]
struct DirEbookEntry {
    path: PathBuf,
    file_name: String,
    rel_dir: String,
    kind: LibraryDocKind,
    size_bytes: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CanvasTool {
    HandPan,
    SelectText,
    CropFormula,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ContentDisplayMode {
    PdfCanvas,
    Reflow,
    TextViewer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct PageCacheKey {
    page_idx: usize,
    dpi_key: u32,
    rot_deg: i32,
    visual: VisualMode,
}

struct PrintPreviewState {
    open: bool,
    printers: Vec<String>,
    settings: PrintSettings,
    preview_idx_in_selection: usize,
    preview_texture: Option<TextureHandle>,
    preview_tex_key: Option<(usize, bool)>,
    preview_size: Vec2,
}

impl Default for PrintPreviewState {
    fn default() -> Self {
        Self {
            open: false,
            printers: Vec::new(),
            settings: PrintSettings::default(),
            preview_idx_in_selection: 0,
            preview_texture: None,
            preview_tex_key: None,
            preview_size: Vec2::new(420.0, 594.0),
        }
    }
}

pub struct PdfMathStudioUi {
    lang: UiLang,
    pdf_info: Option<PdfInfo>,
    ebook_doc: Option<EbookDocument>,
    ebook_pages: Vec<EbookPage>,
    ebook_page_heights: Vec<f32>,
    ebook_page_idx: usize,
    ebook_font_size: f32,
    ebook_continuous_scroll: bool,
    ebook_scroll_offset: Vec2,
    ebook_pending_scroll_to_page: Option<usize>,
    current_page: usize,

    // Library 3-Column Browser (Left 1/5 Recents | Middle 3/10 Folder Tree | Right 5/10 Ebooks in Current Folder)
    library: LibraryStore,
    show_library: bool,
    library_search: String,
    library_current_dir: PathBuf,
    library_include_subfolders: bool,
    expanded_dirs: HashSet<PathBuf>,
    dir_tree_cache: HashMap<PathBuf, Vec<PathBuf>>,
    dir_ebooks_cache_key: Option<(PathBuf, bool)>,
    dir_ebooks_cache: Vec<DirEbookEntry>,
    gpu_acceleration: bool,
    open_library_on_start: bool,

    // Background PDFium preloader thread (keeps PDF open in RAM & pre-renders pages for 60-120fps scrolling)
    prefetch: PdfPrefetchPool,
    // Background book-cover extractor (PDF page 1, EPUB/MOBI/DOCX real covers)
    cover_pool: CoverCachePool,
    cover_textures: HashMap<String, TextureHandle>,
    page_jump_text: String,
    zoom: f32,

    // Ribbon & View state
    active_tab: RibbonTab,
    tool_mode: CanvasTool,
    display_mode: ContentDisplayMode,
    read_mode: bool,
    saved_panels_before_read: (bool, bool),
    reverse_view: bool,
    visual_mode: VisualMode,
    view_rotation_deg: i32,
    layout_mode: PageLayoutMode,
    separate_cover_page: bool,
    split_mode: SplitViewMode,

    // AutoScroll
    auto_scroll: bool,
    auto_scroll_speed: f32,
    auto_scroll_up: bool,

    // Assistant & Display flags
    loupe_enabled: bool,
    reading_guide_enabled: bool,
    show_rulers: bool,
    show_status_bar: bool,
    is_fullscreen: bool,

    // Reflow & Text Viewer cache
    cached_text_pages: Option<Vec<String>>,
    reflow_font_size: f32,
    text_viewer_search: String,
    text_viewer_all_pages: bool,

    // Read Aloud TTS (VI / EN)
    tts: ReadAloudController,

    // Modals
    show_option_modal: bool,
    show_word_count_modal: bool,
    word_stats: Option<DocumentWordStats>,
    show_about_modal: bool,

    // Continuous scroll + viewport measurements + LRU cache
    scroll_offset: Vec2,
    scroll_offset_split: Vec2,
    pending_scroll_to_page: Option<usize>,
    last_canvas_width: f32,
    last_canvas_height: f32,
    page_cache: HashMap<PageCacheKey, TextureHandle>,
    page_lru: VecDeque<PageCacheKey>,
    thumb_cache: HashMap<usize, TextureHandle>,
    thumb_lru: VecDeque<usize>,

    // Side panels
    show_left_thumbs: bool,
    show_right_tools: bool,

    // Form controls
    output_dir: String,
    page_range: String,
    rotate_angle: i64,
    word_mode: WordMode,
    quality: ImageQualityPreset,
    editable_engine: EditableEngine,
    include_figures: bool,
    gemini_api_keys: String,

    // Interactive selection
    drag_region_page: Option<usize>,
    drag_region_start: Option<Pos2>,
    selected_crop: Option<(usize, (f32, f32, f32, f32))>,
    selected_text_preview: Option<String>,
    latex_text: String,

    // Print modal
    print_modal: PrintPreviewState,

    // Background worker & status
    worker: BackgroundWorker,
    progress: f32,
    status_text: String,
    last_error: Option<String>,
    last_info: Option<String>,
}

impl PdfMathStudioUi {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        configure_vietnamese_fonts(&cc.egui_ctx);
        apply_orange_theme(&cc.egui_ctx);

        let saved = AppSettings::load();
        let mut tts = ReadAloudController::new();
        tts.language = match saved.tts_lang.as_str() {
            "vi" => TtsLanguage::Vietnamese,
            "en" => TtsLanguage::English,
            _ => TtsLanguage::Auto,
        };
        tts.voice_profile = TtsVoiceProfile::from_id(&saved.tts_voice_profile);
        tts.use_neural_online = saved.tts_use_neural;
        tts.azure_speech_key = saved.azure_speech_key.clone();
        tts.azure_speech_region = if saved.azure_speech_region.trim().is_empty() {
            default_azure_region()
        } else {
            saved.azure_speech_region.clone()
        };

        let library = LibraryStore::load();
        let initial_dir = if !saved.library_current_dir.trim().is_empty()
            && Path::new(saved.library_current_dir.trim()).is_dir()
        {
            PathBuf::from(saved.library_current_dir.trim())
        } else if let Some(first_recent) = library.recent_items().first() {
            Path::new(&first_recent.path)
                .parent()
                .filter(|p| p.is_dir())
                .map(|p| p.to_path_buf())
                .unwrap_or_else(|| PathBuf::from(default_desktop_dir()))
        } else {
            PathBuf::from(default_desktop_dir())
        };
        let mut expanded_dirs = HashSet::new();
        // Expand ancestor chain of initial_dir so the tree opens nicely to the active folder
        let mut cur_anc = initial_dir.clone();
        expanded_dirs.insert(cur_anc.clone());
        while let Some(parent) = cur_anc.parent() {
            if parent.as_os_str().is_empty() {
                break;
            }
            expanded_dirs.insert(parent.to_path_buf());
            cur_anc = parent.to_path_buf();
        }
        let init_status = match saved.lang {
            UiLang::Vi => "Thư viện PDF Studio sẵn sàng — Tăng tốc GPU & nạp trước trang tự động.",
            UiLang::En => "PDF Studio Library Ready — GPU Accelerated & Background Page Preloading enabled.",
        };

        Self {
            lang: saved.lang,
            pdf_info: None,
            ebook_doc: None,
            ebook_pages: Vec::new(),
            ebook_page_heights: Vec::new(),
            ebook_page_idx: 0,
            ebook_font_size: 18.0,
            ebook_continuous_scroll: true,
            ebook_scroll_offset: Vec2::ZERO,
            ebook_pending_scroll_to_page: None,
            current_page: 0,

            library,
            show_library: saved.open_library_on_start,
            library_search: String::new(),
            library_current_dir: initial_dir,
            library_include_subfolders: false,
            expanded_dirs,
            dir_tree_cache: HashMap::new(),
            dir_ebooks_cache_key: None,
            dir_ebooks_cache: Vec::new(),
            gpu_acceleration: saved.gpu_acceleration,
            open_library_on_start: saved.open_library_on_start,
            prefetch: PdfPrefetchPool::new(),
            cover_pool: CoverCachePool::new(),
            cover_textures: HashMap::new(),
            page_jump_text: "0".into(),
            zoom: 1.0,

            active_tab: RibbonTab::Home,
            tool_mode: CanvasTool::HandPan,
            display_mode: ContentDisplayMode::PdfCanvas,
            read_mode: false,
            saved_panels_before_read: (saved.show_left_thumbs, saved.show_right_tools),
            reverse_view: false,
            visual_mode: VisualMode::Normal,
            view_rotation_deg: 0,
            layout_mode: PageLayoutMode::Continuous,
            separate_cover_page: false,
            split_mode: SplitViewMode::None,

            auto_scroll: false,
            auto_scroll_speed: 55.0,
            auto_scroll_up: false,

            loupe_enabled: false,
            reading_guide_enabled: false,
            show_rulers: saved.show_rulers,
            show_status_bar: saved.show_status_bar,
            is_fullscreen: false,

            cached_text_pages: None,
            reflow_font_size: 16.0,
            text_viewer_search: String::new(),
            text_viewer_all_pages: false,

            tts,
            show_option_modal: false,
            show_word_count_modal: false,
            word_stats: None,
            show_about_modal: false,

            scroll_offset: Vec2::ZERO,
            scroll_offset_split: Vec2::ZERO,
            pending_scroll_to_page: None,
            last_canvas_width: 900.0,
            last_canvas_height: 700.0,
            page_cache: HashMap::new(),
            page_lru: VecDeque::new(),
            thumb_cache: HashMap::new(),
            thumb_lru: VecDeque::new(),

            show_left_thumbs: saved.show_left_thumbs,
            show_right_tools: saved.show_right_tools,

            output_dir: saved.output_dir,
            page_range: String::new(),
            rotate_angle: 90,
            word_mode: WordMode::Exact,
            quality: ImageQualityPreset::Print,
            editable_engine: EditableEngine::Offline,
            include_figures: true,
            gemini_api_keys: saved.gemini_api_keys.clone(),

            drag_region_page: None,
            drag_region_start: None,
            selected_crop: None,
            selected_text_preview: None,
            latex_text: r"\frac{-b \pm \sqrt{b^2 - 4ac}}{2a}".to_string(),

            print_modal: PrintPreviewState::default(),

            worker: BackgroundWorker::new(),
            progress: 0.0,
            status_text: init_status.into(),
            last_error: None,
            last_info: None,
        }
    }

    #[inline]
    fn t<'a>(&self, vi: &'a str, en: &'a str) -> &'a str {
        match self.lang {
            UiLang::Vi => vi,
            UiLang::En => en,
        }
    }

    fn tts_lang_label(&self, l: TtsLanguage) -> &'static str {
        match self.lang {
            UiLang::Vi => l.label_vi(),
            UiLang::En => l.label_en(),
        }
    }

    fn visual_mode_label(&self, vm: VisualMode) -> &'static str {
        match (self.lang, vm) {
            (UiLang::Vi, _) => vm.label(),
            (UiLang::En, VisualMode::Normal) => "Normal (Original)",
            (UiLang::En, VisualMode::DarkNight) => "Dark / Night Mode",
            (UiLang::En, VisualMode::Sepia) => "Warm Sepia Paper",
            (UiLang::En, VisualMode::EyeCareGreen) => "Eye-Care Soft Green",
            (UiLang::En, VisualMode::HighContrast) => "High Contrast",
        }
    }

    fn split_mode_label(&self, sm: SplitViewMode) -> &'static str {
        match (self.lang, sm) {
            (UiLang::Vi, _) => sm.label(),
            (UiLang::En, SplitViewMode::None) => "No Split",
            (UiLang::En, SplitViewMode::Horizontal) => "Horizontal Split (Top / Bottom)",
            (UiLang::En, SplitViewMode::Vertical) => "Vertical Split (Left / Right)",
        }
    }

    fn save_current_settings(&self) {
        let s = AppSettings {
            lang: self.lang,
            output_dir: self.output_dir.clone(),
            tts_lang: self.tts.language.bcp47_prefix().to_string(),
            tts_voice_profile: self.tts.voice_profile.id().to_string(),
            tts_use_neural: self.tts.use_neural_online,
            azure_speech_key: self.tts.azure_speech_key.clone(),
            azure_speech_region: self.tts.azure_speech_region.clone(),
            gemini_api_keys: self.gemini_api_keys.clone(),
            library_current_dir: self.library_current_dir.to_string_lossy().to_string(),
            show_left_thumbs: self.show_left_thumbs,
            show_right_tools: self.show_right_tools,
            show_status_bar: self.show_status_bar,
            show_rulers: self.show_rulers,
            gpu_acceleration: self.gpu_acceleration,
            open_library_on_start: self.open_library_on_start,
        };
        s.save();
    }

    fn estimate_ebook_heights(pages: &[EbookPage], font_sz: f32) -> Vec<f32> {
        let chars_per_line = (700.0 / (font_sz * 0.52)).max(26.0);
        let line_h = font_sz * 1.48;
        pages
            .iter()
            .map(|pg| {
                let mut h = 92.0_f32;
                if !pg.chapter_title.trim().is_empty() {
                    h += font_sz + 30.0;
                }
                for para in &pg.paragraphs {
                    let lines = ((para.chars().count() as f32) / chars_per_line).ceil().max(1.0);
                    h += lines * line_h + (font_sz * 0.55).clamp(8.0, 20.0);
                }
                h.max(180.0)
            })
            .collect()
    }

    pub fn load_document(&mut self, path: PathBuf) {
        if detect_ebook_format(&path).is_some() {
            self.load_ebook_file(path);
        } else {
            self.load_pdf(path);
        }
    }

    pub fn load_ebook_file(&mut self, path: PathBuf) {
        self.last_error = None;
        self.last_info = None;
        self.tts.stop();
        match load_ebook(&path) {
            Ok(doc) => {
                let pages = doc.paginate_for_font_size(self.ebook_font_size);
                let total_pages = pages.len();
                let fmt = doc.format.label();
                let title = doc.title.clone();
                self.pdf_info = None;
                self.prefetch.close_document();
                self.page_cache.clear();
                self.page_lru.clear();
                self.thumb_cache.clear();
                self.thumb_lru.clear();
                self.selected_crop = None;
                self.selected_text_preview = None;
                self.word_stats = None;
                self.cached_text_pages = Some(pages.iter().map(|p| p.paragraphs.join("\n\n")).collect());
                self.ebook_page_heights = Self::estimate_ebook_heights(&pages, self.ebook_font_size);
                self.ebook_pages = pages;
                self.ebook_page_idx = 0;
                self.ebook_scroll_offset = Vec2::ZERO;
                self.ebook_pending_scroll_to_page = Some(0);
                self.current_page = 0;
                self.page_jump_text = "1".into();
                self.ebook_doc = Some(doc);
                self.show_library = false;
                self.library.record_opened(&path, total_pages);
                self.library.save();
                self.status_text = match self.lang {
                    UiLang::Vi => format!("Đã mở [{}] {} ({} trang • Cỡ chữ {:.0}px).", fmt, title, total_pages, self.ebook_font_size),
                    UiLang::En => format!("Opened [{}] {} ({} pages • Font {:.0}px).", fmt, title, total_pages, self.ebook_font_size),
                };
            }
            Err(err) => {
                self.last_error = Some(err.clone());
                self.status_text = err;
            }
        }
    }

    fn set_ebook_font_size(&mut self, new_size: f32) {
        let clamped = new_size.round().clamp(12.0, 36.0);
        if (clamped - self.ebook_font_size).abs() < 0.25 {
            return;
        }
        let ratio = if !self.ebook_pages.is_empty() {
            (self.ebook_page_idx as f32) / (self.ebook_pages.len().max(1) as f32)
        } else {
            0.0
        };
        self.ebook_font_size = clamped;
        if let Some(ref doc) = self.ebook_doc {
            let pages = doc.paginate_for_font_size(self.ebook_font_size);
            let new_len = pages.len().max(1);
            let new_idx = ((ratio * new_len as f32).round() as usize).min(new_len - 1);
            self.cached_text_pages = Some(pages.iter().map(|p| p.paragraphs.join("\n\n")).collect());
            self.ebook_page_heights = Self::estimate_ebook_heights(&pages, self.ebook_font_size);
            self.ebook_pages = pages;
            self.ebook_page_idx = new_idx;
            self.ebook_pending_scroll_to_page = Some(new_idx);
            self.current_page = new_idx;
            self.page_jump_text = (new_idx + 1).to_string();
            self.status_text = match self.lang {
                UiLang::Vi => format!("Cỡ chữ: {:.0} px ({} trang)", self.ebook_font_size, self.ebook_pages.len()),
                UiLang::En => format!("Font size: {:.0} px ({} pages)", self.ebook_font_size, self.ebook_pages.len()),
            };
        }
    }

    fn has_any_doc(&self) -> bool {
        self.pdf_info.is_some() || self.ebook_doc.is_some()
    }

    fn total_doc_pages(&self) -> usize {
        if let Some(ref info) = self.pdf_info {
            info.page_count
        } else if self.ebook_doc.is_some() {
            self.ebook_pages.len()
        } else {
            0
        }
    }

    pub fn load_pdf(&mut self, path: PathBuf) {
        self.last_error = None;
        self.last_info = None;
        self.tts.stop();
        match get_pdf_info(&path) {
            Ok(info) => {
                let fname = info.path.file_name().and_then(|n| n.to_str()).unwrap_or("");
                let page_count = info.page_count;
                self.status_text = match self.lang {
                    UiLang::Vi => format!("Đã mở {} ({} trang) — Đang nạp trước trang vào bộ nhớ GPU...", fname, page_count),
                    UiLang::En => format!("Opened {} ({} pages) — Preloading pages into GPU memory...", fname, page_count),
                };
                self.ebook_doc = None;
                self.ebook_pages.clear();
                self.ebook_page_heights.clear();
                self.ebook_page_idx = 0;
                self.prefetch.open_document(info.path.clone());
                self.pdf_info = Some(info);
                self.show_library = false;
                self.current_page = 0;
                self.page_jump_text = "1".into();
                self.scroll_offset = Vec2::ZERO;
                self.scroll_offset_split = Vec2::ZERO;
                self.pending_scroll_to_page = Some(0);
                self.page_cache.clear();
                self.page_lru.clear();
                self.thumb_cache.clear();
                self.thumb_lru.clear();
                self.cached_text_pages = None;
                self.word_stats = None;
                self.selected_crop = None;
                self.selected_text_preview = None;
                self.library.record_opened(&path, page_count);
                self.library.save();
                self.schedule_pdf_prefetch();
            }
            Err(err) => {
                self.last_error = Some(err.clone());
                self.status_text = err;
            }
        }
    }

    fn close_pdf(&mut self) {
        self.tts.stop();
        self.prefetch.close_document();
        self.pdf_info = None;
        self.ebook_doc = None;
        self.ebook_pages.clear();
        self.ebook_page_heights.clear();
        self.ebook_page_idx = 0;
        self.current_page = 0;
        self.page_jump_text = "0".into();
        self.page_cache.clear();
        self.page_lru.clear();
        self.thumb_cache.clear();
        self.thumb_lru.clear();
        self.cached_text_pages = None;
        self.word_stats = None;
        self.selected_crop = None;
        self.selected_text_preview = None;
        self.auto_scroll = false;
        self.show_library = true;
        self.status_text = self.t("Đã đóng tài liệu — Quay lại Thư viện.", "Closed document — Back to Library.").into();
    }

    fn pick_and_load_pdf(&mut self) {
        if let Some(p) = rfd::FileDialog::new()
            .set_title(self.t("Mở tệp PDF / EPUB / MOBI / DOCX", "Open PDF / EPUB / MOBI / DOCX"))
            .add_filter("Tài liệu hỗ trợ (PDF, EPUB, MOBI, DOCX)", &["pdf", "epub", "mobi", "prc", "docx"])
            .add_filter("PDF", &["pdf"])
            .add_filter("EPUB / MOBI", &["epub", "mobi", "prc"])
            .add_filter("Word (.docx)", &["docx"])
            .pick_file()
        {
            self.load_document(p);
        }
    }

    fn ensure_text_pages_loaded(&mut self) {
        if self.cached_text_pages.is_some() {
            return;
        }
        if let Some(ref info) = self.pdf_info {
            match extract_all_pages_text(&info.path) {
                Ok(pages) => self.cached_text_pages = Some(pages),
                Err(e) => self.last_error = Some(e),
            }
        }
    }

    fn toggle_read_mode(&mut self) {
        if !self.read_mode {
            self.saved_panels_before_read = (self.show_left_thumbs, self.show_right_tools);
            self.show_left_thumbs = false;
            self.show_right_tools = false;
            self.read_mode = true;
            self.status_text = self.t("Chế độ đọc tập trung — Bấm Esc để thoát.", "Read Mode — Press Esc to exit.").into();
        } else {
            self.read_mode = false;
            self.show_left_thumbs = self.saved_panels_before_read.0;
            self.show_right_tools = self.saved_panels_before_read.1;
            self.status_text = self.t("Đã thoát Chế độ đọc.", "Exited Read Mode.").into();
        }
    }

    fn open_word_count(&mut self) {
        if let Some(ref info) = self.pdf_info {
            match compute_word_count(&info.path, self.current_page) {
                Ok(st) => {
                    self.word_stats = Some(st);
                    self.show_word_count_modal = true;
                }
                Err(e) => self.last_error = Some(e),
            }
        } else if self.ebook_doc.is_some() {
            let page_count = self.ebook_pages.len();
            let mut total_words = 0usize;
            let mut total_chars_with_spaces = 0usize;
            let mut total_chars_no_spaces = 0usize;
            let mut total_lines = 0usize;
            let mut current_page_words = 0usize;
            for (idx, pg) in self.ebook_pages.iter().enumerate() {
                let txt = pg.paragraphs.join("\n");
                let w = txt.split_whitespace().count();
                total_words += w;
                total_chars_with_spaces += txt.chars().count();
                total_chars_no_spaces += txt.chars().filter(|c| !c.is_whitespace()).count();
                total_lines += pg.paragraphs.len();
                if idx == self.ebook_page_idx {
                    current_page_words = w;
                }
            }
            self.word_stats = Some(DocumentWordStats {
                page_count,
                total_words,
                total_chars_with_spaces,
                total_chars_no_spaces,
                total_lines,
                current_page_index: self.ebook_page_idx,
                current_page_words,
            });
            self.show_word_count_modal = true;
        } else {
            self.last_error = Some(self.t("Vui lòng mở tài liệu trước.", "Please open a document first.").into());
        }
    }

    fn is_continuous_scroll_active(&self) -> bool {
        if self.ebook_doc.is_some() {
            self.ebook_continuous_scroll
        } else {
            matches!(self.layout_mode, PageLayoutMode::Continuous | PageLayoutMode::ContinuousFacing)
        }
    }

    fn speak_current_page(&mut self, to_end: bool) {
        self.ensure_text_pages_loaded();
        let Some(ref pages) = self.cached_text_pages else {
            self.last_error = Some(self.t("Vui lòng mở tài liệu trước.", "Please open a document first.").into());
            return;
        };
        if pages.is_empty() {
            return;
        }
        // In Continuous Scroll mode, reading automatically continues all the way to the end of the file!
        let continuous_to_end = to_end || self.is_continuous_scroll_active();
        let start = self.current_page.min(pages.len() - 1);
        let page_seq: Vec<(usize, String)> = if continuous_to_end {
            pages[start..]
                .iter()
                .enumerate()
                .map(|(offset, txt)| (start + offset, txt.clone()))
                .collect()
        } else {
            vec![(start, pages[start].clone())]
        };

        match self.tts.speak_pages(&page_seq) {
            Ok(resolved_lang) => {
                let lbl = self.tts_lang_label(resolved_lang);
                let vp_lbl = voice_profile_label(self.lang, self.tts.voice_profile);
                self.status_text = match (self.lang, continuous_to_end) {
                    (UiLang::Vi, true) => format!("Đang đọc liên tục [{} • {}] từ trang {} đến hết ({} trang)...", vp_lbl, lbl, start + 1, pages.len()),
                    (UiLang::Vi, false) => format!("Đang đọc to [{} • {}] trang {}...", vp_lbl, lbl, start + 1),
                    (UiLang::En, true) => format!("Reading continuously [{} • {}] from page {} to end ({} pages)...", vp_lbl, lbl, start + 1, pages.len()),
                    (UiLang::En, false) => format!("Reading aloud [{} • {}] page {}...", vp_lbl, lbl, start + 1),
                };
            }
            Err(e) => self.last_error = Some(e),
        }
    }

    /// Immediately applies a newly chosen voice / speed / language while reading aloud.
    fn restart_tts_if_speaking(&mut self) {
        if self.tts.is_speaking() && self.has_any_doc() {
            let cont = self.is_continuous_scroll_active();
            self.speak_current_page(cont);
        }
    }

    fn preview_current_voice(&mut self) {
        let sample = match self.tts.language {
            TtsLanguage::English => "Hello, this is a sample of the selected reading voice in PDF Studio.",
            _ => "Xin chào, đây là giọng đọc thử của ứng dụng PDF Studio. Chúc bạn đọc sách thật thoải mái.",
        };
        if let Err(e) = self.tts.speak_text(sample) {
            self.last_error = Some(e);
        } else {
            let vp_lbl = voice_profile_label(self.lang, self.tts.voice_profile);
            self.status_text = match self.lang {
                UiLang::Vi => format!("Đang nghe thử giọng: {}", vp_lbl),
                UiLang::En => format!("Previewing voice: {}", vp_lbl),
            };
        }
    }

    fn set_zoom(&mut self, new_zoom: f32) {
        let clamped = (new_zoom * 100.0).round().clamp(30.0, 260.0) / 100.0;
        if (clamped - self.zoom).abs() > 0.005 {
            let ratio = clamped / self.zoom;
            self.zoom = clamped;
            self.scroll_offset.y *= ratio;
            self.prefetch.reset_pending();
        }
    }

    fn current_page_base_size(&self) -> (f32, f32) {
        let (w_pt, h_pt) = self
            .pdf_info
            .as_ref()
            .and_then(|i| i.page_sizes_pt.get(self.current_page).copied())
            .unwrap_or((595.0, 842.0));
        let (eff_w, eff_h) = if self.view_rotation_deg % 180 == 0 { (w_pt, h_pt) } else { (h_pt, w_pt) };
        ((eff_w as f32) * (BASE_DPI / 72.0), (eff_h as f32) * (BASE_DPI / 72.0))
    }

    fn fit_width(&mut self) {
        if self.pdf_info.is_none() {
            return;
        }
        let (base_w, _) = self.current_page_base_size();
        let divisor = if matches!(self.layout_mode, PageLayoutMode::Facing | PageLayoutMode::ContinuousFacing) {
            2.06
        } else {
            1.0
        };
        if base_w > 10.0 {
            let avail = (self.last_canvas_width - 52.0).max(200.0) / divisor;
            self.set_zoom(avail / base_w);
        }
    }

    /// Fit entire 1 full page inside the viewport (Single Page mode).
    fn fit_one_full_page(&mut self) {
        if self.pdf_info.is_none() {
            return;
        }
        self.display_mode = ContentDisplayMode::PdfCanvas;
        self.layout_mode = PageLayoutMode::SinglePage;
        self.split_mode = SplitViewMode::None;
        let (base_w, base_h) = self.current_page_base_size();
        if base_w > 10.0 && base_h > 10.0 {
            let avail_w = (self.last_canvas_width - 48.0).max(200.0);
            let avail_h = (self.last_canvas_height - 42.0).max(200.0);
            self.set_zoom((avail_w / base_w).min(avail_h / base_h));
            self.scroll_offset = Vec2::ZERO;
        }
        self.status_text = self.t("Chế độ: Xem toàn bộ 1 trang.", "Mode: Fit One Full Page.").into();
    }

    /// Fit entire 2 full pages side-by-side inside the viewport (Facing mode).
    fn fit_two_full_pages(&mut self) {
        if self.pdf_info.is_none() {
            return;
        }
        self.display_mode = ContentDisplayMode::PdfCanvas;
        self.layout_mode = PageLayoutMode::Facing;
        self.split_mode = SplitViewMode::None;
        let (base_w, base_h) = self.current_page_base_size();
        if base_w > 10.0 && base_h > 10.0 {
            let avail_w = (self.last_canvas_width - 68.0).max(260.0);
            let avail_h = (self.last_canvas_height - 42.0).max(200.0);
            let zw = avail_w / (base_w * 2.0 + PAGE_GAP_PX);
            let zh = avail_h / base_h;
            self.set_zoom(zw.min(zh));
            self.scroll_offset = Vec2::ZERO;
        }
        self.status_text = self.t("Chế độ: Xem toàn bộ 2 trang.", "Mode: Fit Two Full Pages.").into();
    }

    fn jump_to_page(&mut self, page_idx: usize) {
        if let Some(ref info) = self.pdf_info {
            if info.page_count == 0 {
                return;
            }
            let target = page_idx.min(info.page_count - 1);
            self.current_page = target;
            self.page_jump_text = (target + 1).to_string();
            self.pending_scroll_to_page = Some(target);
        } else if !self.ebook_pages.is_empty() {
            let target = page_idx.min(self.ebook_pages.len() - 1);
            self.ebook_page_idx = target;
            self.ebook_pending_scroll_to_page = Some(target);
            self.current_page = target;
            self.page_jump_text = (target + 1).to_string();
        }
    }

    fn ordered_pages(&self) -> Vec<usize> {
        let n = self.pdf_info.as_ref().map(|i| i.page_count).unwrap_or(0);
        if self.reverse_view {
            (0..n).rev().collect()
        } else {
            (0..n).collect()
        }
    }

    fn build_layout_rows(&self) -> Vec<Vec<usize>> {
        let pages = self.ordered_pages();
        if pages.is_empty() {
            return vec![];
        }
        match self.layout_mode {
            PageLayoutMode::SinglePage => vec![vec![self.current_page.min(pages.len() - 1)]],
            PageLayoutMode::Continuous => pages.into_iter().map(|p| vec![p]).collect(),
            PageLayoutMode::Facing => {
                let all_rows = self.build_facing_rows(&pages);
                let found = all_rows
                    .into_iter()
                    .find(|row| row.contains(&self.current_page))
                    .unwrap_or_else(|| vec![self.current_page]);
                vec![found]
            }
            PageLayoutMode::ContinuousFacing => self.build_facing_rows(&pages),
        }
    }

    fn build_facing_rows(&self, pages: &[usize]) -> Vec<Vec<usize>> {
        let mut rows = Vec::new();
        let mut i = 0;
        if self.separate_cover_page && !pages.is_empty() {
            rows.push(vec![pages[0]]);
            i = 1;
        }
        while i < pages.len() {
            if i + 1 < pages.len() {
                rows.push(vec![pages[i], pages[i + 1]]);
                i += 2;
            } else {
                rows.push(vec![pages[i]]);
                i += 1;
            }
        }
        rows
    }

    fn page_display_size(&self, page_idx: usize) -> Vec2 {
        let (w_pt, h_pt) = self
            .pdf_info
            .as_ref()
            .and_then(|i| i.page_sizes_pt.get(page_idx).copied())
            .unwrap_or((595.0, 842.0));
        let (eff_w, eff_h) = if self.view_rotation_deg % 180 == 0 { (w_pt, h_pt) } else { (h_pt, w_pt) };
        let scale = (BASE_DPI * self.zoom) / 72.0;
        Vec2::new((eff_w as f32) * scale, (eff_h as f32) * scale)
    }

    fn current_dpi_key(&self) -> u32 {
        let dpi = (BASE_DPI * self.zoom).clamp(48.0, 260.0);
        ((dpi / 10.0).round() as u32) * 10
    }

    /// Uploads completed background-rendered PDF pages & thumbnails directly into GPU textures (non-blocking).
    fn poll_prefetched_pages(&mut self, ctx: &egui::Context) {
        let gpu_max = ctx.input(|i| i.max_texture_side);
        if gpu_max >= 1024 {
            self.prefetch.set_max_texture_side(gpu_max);
        }
        let completed = self.prefetch.poll_completed();
        let had_any = !completed.is_empty();
        for item in completed {
            let color_img = ColorImage::from_rgba_unmultiplied([item.width, item.height], &item.rgba);
            if item.key.is_thumb {
                let tex = ctx.load_texture(
                    format!("pdf_thumb_{}_{}", item.key.doc_generation, item.key.page_idx),
                    color_img,
                    TextureOptions::LINEAR,
                );
                self.thumb_cache.insert(item.key.page_idx, tex);
                self.thumb_lru.retain(|&idx| idx != item.key.page_idx);
                self.thumb_lru.push_back(item.key.page_idx);
                while self.thumb_lru.len() > MAX_CACHED_THUMBS {
                    if let Some(old) = self.thumb_lru.pop_front() {
                        self.thumb_cache.remove(&old);
                    }
                }
            } else {
                let cache_key = PageCacheKey {
                    page_idx: item.key.page_idx,
                    dpi_key: item.key.dpi_key,
                    rot_deg: item.key.rot_deg,
                    visual: item.key.visual,
                };
                let tex = ctx.load_texture(
                    format!(
                        "pdf_p_{}_{}_{}_{}_{:?}",
                        item.key.doc_generation,
                        item.key.page_idx,
                        item.key.dpi_key,
                        item.key.rot_deg,
                        item.key.visual
                    ),
                    color_img,
                    TextureOptions::LINEAR,
                );
                self.page_cache.insert(cache_key, tex);
                self.page_lru.retain(|k| k != &cache_key);
                self.page_lru.push_back(cache_key);
                while self.page_lru.len() > MAX_CACHED_PAGES {
                    if let Some(old) = self.page_lru.pop_front() {
                        self.page_cache.remove(&old);
                    }
                }
            }
        }
        if had_any || self.prefetch.has_pending() {
            ctx.request_repaint_after(std::time::Duration::from_millis(16));
        }
    }

    /// Preloads current page + 7 pages ahead + 3 pages behind + nearby thumbnails in background RAM.
    fn schedule_pdf_prefetch(&mut self) {
        let Some(ref info) = self.pdf_info else {
            return;
        };
        let n = info.page_count;
        if n == 0 {
            return;
        }
        let gen = self.prefetch.generation();
        let dpi_key = self.current_dpi_key();
        let cur = self.current_page.min(n - 1);

        // Priority prefetch window around current page
        let offsets: [isize; 11] = [0, 1, -1, 2, 3, -2, 4, 5, 6, 7, -3];
        for (rank, off) in offsets.iter().enumerate() {
            let idx_i = cur as isize + *off;
            if idx_i >= 0 && (idx_i as usize) < n {
                let p_idx = idx_i as usize;
                let ck = PageCacheKey {
                    page_idx: p_idx,
                    dpi_key,
                    rot_deg: self.view_rotation_deg,
                    visual: self.visual_mode,
                };
                if !self.page_cache.contains_key(&ck) {
                    self.prefetch.request(
                        PrefetchKey {
                            doc_generation: gen,
                            page_idx: p_idx,
                            dpi_key,
                            rot_deg: self.view_rotation_deg,
                            visual: self.visual_mode,
                            is_thumb: false,
                        },
                        rank <= 2,
                    );
                }
            }
        }

        // Also warm up low-res thumbnails so fast scrubbing always shows instant preview
        let thumb_start = cur.saturating_sub(4);
        let thumb_end = (cur + 14).min(n);
        for p_idx in thumb_start..thumb_end {
            if !self.thumb_cache.contains_key(&p_idx) {
                self.prefetch.request(
                    PrefetchKey {
                        doc_generation: gen,
                        page_idx: p_idx,
                        dpi_key: 28,
                        rot_deg: 0,
                        visual: VisualMode::Normal,
                        is_thumb: true,
                    },
                    false,
                );
            }
        }
    }

    /// Non-blocking GPU texture lookup: NEVER stalls the UI thread during scroll!
    /// Returns exact DPI texture if ready, or instant GPU-upscaled fallback while background thread finishes.
    fn ensure_page_texture(&mut self, _ctx: &egui::Context, page_idx: usize) -> Option<TextureHandle> {
        let dpi_key = self.current_dpi_key();
        let key = PageCacheKey {
            page_idx,
            dpi_key,
            rot_deg: self.view_rotation_deg,
            visual: self.visual_mode,
        };

        if let Some(tex) = self.page_cache.get(&key) {
            return Some(tex.clone());
        }

        // Dispatch high-priority background render on persistent PDFium thread
        let gen = self.prefetch.generation();
        self.prefetch.request(
            PrefetchKey {
                doc_generation: gen,
                page_idx,
                dpi_key,
                rot_deg: self.view_rotation_deg,
                visual: self.visual_mode,
                is_thumb: false,
            },
            true,
        );

        // Instant fallback: reuse any other DPI cached for this page (e.g. while zooming) or thumbnail!
        if let Some((_, fallback)) = self.page_cache.iter().find(|(k, _)| {
            k.page_idx == page_idx && k.rot_deg == self.view_rotation_deg && k.visual == self.visual_mode
        }) {
            return Some(fallback.clone());
        }
        if self.view_rotation_deg == 0 && self.visual_mode == VisualMode::Normal {
            if let Some(thumb) = self.thumb_cache.get(&page_idx) {
                return Some(thumb.clone());
            }
        }
        None
    }

    fn ensure_thumb_texture(&mut self, _ctx: &egui::Context, page_idx: usize) -> Option<TextureHandle> {
        if let Some(tex) = self.thumb_cache.get(&page_idx) {
            return Some(tex.clone());
        }
        let gen = self.prefetch.generation();
        self.prefetch.request(
            PrefetchKey {
                doc_generation: gen,
                page_idx,
                dpi_key: 28,
                rot_deg: 0,
                visual: VisualMode::Normal,
                is_thumb: true,
            },
            false,
        );
        None
    }

    // ---------------- Print & Background Operations ----------------

    fn open_print_preview(&mut self) {
        if self.pdf_info.is_none() {
            self.last_error = Some(self.t("Vui lòng mở tệp PDF trước.", "Please open a PDF file first.").into());
            return;
        }
        let plist = list_installed_printers();
        self.print_modal.printers = plist.printers;
        if self.print_modal.settings.printer_name.is_empty()
            || !self.print_modal.printers.contains(&self.print_modal.settings.printer_name)
        {
            self.print_modal.settings.printer_name = plist.default_printer;
        }
        self.print_modal.settings.page_spec = self.page_range.clone();
        self.print_modal.preview_idx_in_selection = 0;
        self.print_modal.preview_tex_key = None;
        self.print_modal.preview_texture = None;
        self.print_modal.open = true;
    }

    fn start_print_now(&mut self) {
        let Some(ref info) = self.pdf_info else {
            return;
        };
        let pdf_path = info.path.clone();
        let settings = self.print_modal.settings.clone();
        let is_en = self.lang == UiLang::En;
        self.print_modal.open = false;
        self.progress = 0.0;
        self.last_error = None;
        self.last_info = None;

        self.worker.spawn(move |cancel, tx| {
            let res = print_pdf_pages(&pdf_path, &settings, &cancel, |c, t, m| {
                let _ = tx.send(WorkerEvent::Progress { current: c, total: t, message: m });
            });
            match res {
                Ok(n) => {
                    let msg = if is_en {
                        format!("Sent {} page(s) ({} copies) to '{}'.", n, settings.copies, settings.printer_name)
                    } else {
                        format!("Đã gửi {} trang ({} bản) tới máy in '{}'.", n, settings.copies, settings.printer_name)
                    };
                    let _ = tx.send(WorkerEvent::Finished { message: msg, latex_update: None });
                }
                Err(e) if e == "CANCELLED" => { let _ = tx.send(WorkerEvent::Cancelled); }
                Err(e) => { let _ = tx.send(WorkerEvent::Error(e)); }
            }
        });
    }

    fn poll_worker(&mut self) {
        for ev in self.worker.poll() {
            match ev {
                WorkerEvent::Progress { current, total, message } => {
                    self.progress = (current as f32) / (total.max(1) as f32);
                    self.status_text = message;
                }
                WorkerEvent::Finished { message, latex_update } => {
                    self.progress = 1.0;
                    self.status_text = message.lines().next().unwrap_or("Done.").to_string();
                    self.last_info = Some(message);
                    self.last_error = None;
                    if let Some(ltx) = latex_update {
                        self.latex_text = ltx;
                    }
                }
                WorkerEvent::Cancelled => {
                    self.status_text = self.t("Đã hủy tác vụ giữa trang.", "Task cancelled.").into();
                    self.last_info = Some(self.status_text.clone());
                }
                WorkerEvent::Error(err) => {
                    self.status_text = format!("{}: {}", self.t("Lỗi", "Error"), err);
                    self.last_error = Some(err);
                }
            }
        }
    }

    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        let busy = self.worker.running;

        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            if self.read_mode {
                self.toggle_read_mode();
            }
            if self.auto_scroll {
                self.auto_scroll = false;
            }
        }
        if ctx.input(|i| i.key_pressed(Key::F11)) {
            self.is_fullscreen = !self.is_fullscreen;
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(self.is_fullscreen));
        }
        if self.auto_scroll && ctx.input(|i| i.key_pressed(Key::Space)) {
            self.auto_scroll = false;
            self.status_text = self.t("Đã dừng AutoScroll.", "AutoScroll paused.").into();
        }

        let open_pressed = !busy && ctx.input(|i| i.modifiers.ctrl && i.key_pressed(Key::O));
        let print_pressed = !busy && ctx.input(|i| i.modifiers.ctrl && i.key_pressed(Key::P));
        let zoom_in = ctx.input(|i| i.modifiers.ctrl && (i.key_pressed(Key::Plus) || i.key_pressed(Key::Equals)));
        let zoom_out = ctx.input(|i| i.modifiers.ctrl && i.key_pressed(Key::Minus));
        let zoom_reset = ctx.input(|i| i.modifiers.ctrl && i.key_pressed(Key::Num0));

        let wheel_zoom = ctx.input(|i| {
            if i.modifiers.ctrl && i.raw_scroll_delta.y.abs() > 0.1 {
                i.raw_scroll_delta.y
            } else {
                0.0
            }
        });
        if wheel_zoom.abs() > 0.1 {
            if self.ebook_doc.is_some() {
                self.set_ebook_font_size(self.ebook_font_size + if wheel_zoom > 0.0 { 2.0 } else { -2.0 });
            } else {
                self.set_zoom(self.zoom + if wheel_zoom > 0.0 { 0.12 } else { -0.12 });
            }
        }

        if open_pressed { self.pick_and_load_pdf(); }
        if print_pressed { self.open_print_preview(); }
        if zoom_in {
            if self.ebook_doc.is_some() {
                self.set_ebook_font_size(self.ebook_font_size + 2.0);
            } else {
                self.set_zoom(self.zoom + 0.15);
            }
        }
        if zoom_out {
            if self.ebook_doc.is_some() {
                self.set_ebook_font_size(self.ebook_font_size - 2.0);
            } else {
                self.set_zoom(self.zoom - 0.15);
            }
        }
        if zoom_reset {
            if self.ebook_doc.is_some() {
                self.set_ebook_font_size(18.0);
            } else {
                self.set_zoom(1.0);
            }
        }

        // Left / Right arrow keys turn pages in EPUB / MOBI / DOCX
        if self.ebook_doc.is_some() && !ctx.wants_keyboard_input() {
            if ctx.input(|i| i.key_pressed(Key::ArrowRight) || i.key_pressed(Key::PageDown)) {
                if self.ebook_page_idx + 1 < self.ebook_pages.len() {
                    self.jump_to_page(self.ebook_page_idx + 1);
                }
            }
            if ctx.input(|i| i.key_pressed(Key::ArrowLeft) || i.key_pressed(Key::PageUp)) {
                if self.ebook_page_idx > 0 {
                    self.jump_to_page(self.ebook_page_idx - 1);
                }
            }
        }

        let dropped: Option<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .find_map(|f| f.path.clone())
                .filter(|p| {
                    p.extension()
                        .and_then(|e| e.to_str())
                        .map(|e| {
                            let l = e.to_ascii_lowercase();
                            matches!(l.as_str(), "pdf" | "epub" | "mobi" | "prc" | "docx")
                        })
                        .unwrap_or(false)
                })
        });
        if let Some(doc_path) = dropped {
            self.load_document(doc_path);
        }
    }

    fn start_split(&mut self) {
        let Some(ref info) = self.pdf_info else {
            self.last_error = Some(self.t("Vui lòng mở tệp PDF trước.", "Please open a PDF file first.").into());
            return;
        };
        let pdf_path = info.path.clone();
        let spec = self.page_range.clone();
        let out_dir = PathBuf::from(self.output_dir.trim());
        let is_en = self.lang == UiLang::En;
        self.progress = 0.0;
        self.last_error = None;
        self.last_info = None;

        self.worker.spawn(move |cancel, tx| {
            let res = split_pdf(&pdf_path, &spec, &out_dir, None, &cancel, |c, t, m| {
                let _ = tx.send(WorkerEvent::Progress { current: c, total: t, message: m });
            });
            match res {
                Ok(out) => {
                    let msg = if is_en {
                        format!("Split saved:\n{}", out.display())
                    } else {
                        format!("Đã tách trang:\n{}", out.display())
                    };
                    let _ = tx.send(WorkerEvent::Finished { message: msg, latex_update: None });
                }
                Err(e) if e == "CANCELLED" => { let _ = tx.send(WorkerEvent::Cancelled); }
                Err(e) => { let _ = tx.send(WorkerEvent::Error(e)); }
            }
        });
    }

    fn start_merge(&mut self) {
        let Some(files) = rfd::FileDialog::new()
            .set_title(self.t("Chọn từ 2 tệp PDF để ghép", "Select 2 or more PDF files to merge"))
            .add_filter("PDF", &["pdf"])
            .pick_files()
        else {
            return;
        };
        if files.len() < 2 {
            self.last_error = Some(self.t("Cần chọn ít nhất 2 tệp PDF.", "Select at least 2 PDF files.").into());
            return;
        }
        let out_dir = PathBuf::from(self.output_dir.trim());
        let is_en = self.lang == UiLang::En;
        self.progress = 0.0;
        self.last_error = None;
        self.last_info = None;

        self.worker.spawn(move |cancel, tx| {
            let count = files.len();
            let res = merge_pdfs(&files, &out_dir, None, &cancel, |c, t, m| {
                let _ = tx.send(WorkerEvent::Progress { current: c, total: t, message: m });
            });
            match res {
                Ok(out) => {
                    let msg = if is_en {
                        format!("Merged {} PDFs:\n{}", count, out.display())
                    } else {
                        format!("Đã ghép {} tệp PDF:\n{}", count, out.display())
                    };
                    let _ = tx.send(WorkerEvent::Finished { message: msg, latex_update: None });
                }
                Err(e) if e == "CANCELLED" => { let _ = tx.send(WorkerEvent::Cancelled); }
                Err(e) => { let _ = tx.send(WorkerEvent::Error(e)); }
            }
        });
    }

    fn start_rotate(&mut self, angle: i64) {
        let Some(ref info) = self.pdf_info else {
            self.last_error = Some(self.t("Vui lòng mở tệp PDF trước.", "Please open a PDF file first.").into());
            return;
        };
        let pdf_path = info.path.clone();
        let spec = self.page_range.clone();
        let out_dir = PathBuf::from(self.output_dir.trim());
        let is_en = self.lang == UiLang::En;
        self.progress = 0.0;
        self.last_error = None;
        self.last_info = None;

        self.worker.spawn(move |cancel, tx| {
            let res = rotate_pdf_pages(&pdf_path, &spec, angle, &out_dir, None, &cancel, |c, t, m| {
                let _ = tx.send(WorkerEvent::Progress { current: c, total: t, message: m });
            });
            match res {
                Ok(out) => {
                    let msg = if is_en {
                        format!("Rotated {}°:\n{}", angle, out.display())
                    } else {
                        format!("Đã xoay {}°:\n{}", angle, out.display())
                    };
                    let _ = tx.send(WorkerEvent::Finished { message: msg, latex_update: None });
                }
                Err(e) if e == "CANCELLED" => { let _ = tx.send(WorkerEvent::Cancelled); }
                Err(e) => { let _ = tx.send(WorkerEvent::Error(e)); }
            }
        });
    }

    fn start_export_word(&mut self) {
        let Some(ref info) = self.pdf_info else {
            self.last_error = Some(self.t("Vui lòng mở tệp PDF trước.", "Please open a PDF file first.").into());
            return;
        };
        let pdf_path = info.path.clone();
        let spec = self.page_range.clone();
        let out_dir = PathBuf::from(self.output_dir.trim());
        let mode = self.word_mode;
        let quality = self.quality;
        let use_gemini = self.editable_engine == EditableEngine::Gemini;
        let include_figures = self.include_figures;
        let is_en = self.lang == UiLang::En;

        let gemini_pool_opt = if mode == WordMode::Editable && use_gemini {
            let pool = GeminiKeyPool::from_input_with_env(&self.gemini_api_keys);
            if let Err(e) = pool.validate() {
                self.last_error = Some(e);
                return;
            }
            Some(pool)
        } else {
            None
        };

        self.progress = 0.0;
        self.last_error = None;
        self.last_info = None;

        self.worker.spawn(move |cancel, tx| {
            let res: Result<String, String> = match mode {
                WordMode::Exact => export_pdf_to_word_exact(
                    &pdf_path, &spec, &out_dir, quality, None, &cancel,
                    |c, t, m| { let _ = tx.send(WorkerEvent::Progress { current: c, total: t, message: m }); },
                ).map(|p| {
                    if is_en {
                        format!("Saved Exact-Layout Word:\n{}", p.display())
                    } else {
                        format!("Đã xuất Word giữ nguyên trang:\n{}", p.display())
                    }
                }),
                WordMode::Editable => export_pdf_to_word_editable(
                    &pdf_path, &spec, &out_dir, None, use_gemini, gemini_pool_opt.as_ref(), include_figures, &cancel,
                    |c, t, m| { let _ = tx.send(WorkerEvent::Progress { current: c, total: t, message: m }); },
                ).map(|(p, st)| {
                    if is_en {
                        format!(
                            "Saved Editable Word (OMML):\n{}\nPages: {} (OCR: {}), Equations: {}{}",
                            p.display(), st.pages_processed, st.ocr_pages, st.equations_created,
                            if st.ocr_backend.is_empty() { String::new() } else { format!("\nEngine: {}", st.ocr_backend) }
                        )
                    } else {
                        format!(
                            "Đã xuất Word sửa được (OMML):\n{}\nTrang: {} (OCR: {}), Công thức: {}{}",
                            p.display(), st.pages_processed, st.ocr_pages, st.equations_created,
                            if st.ocr_backend.is_empty() { String::new() } else { format!("\nBộ nhận dạng: {}", st.ocr_backend) }
                        )
                    }
                }),
            };
            match res {
                Ok(msg) => { let _ = tx.send(WorkerEvent::Finished { message: msg, latex_update: None }); }
                Err(e) if e == "CANCELLED" => { let _ = tx.send(WorkerEvent::Cancelled); }
                Err(e) => { let _ = tx.send(WorkerEvent::Error(e)); }
            }
        });
    }

    fn start_auto_select_gemini_key(&mut self) {
        let pool = GeminiKeyPool::from_input_with_env(&self.gemini_api_keys);
        if let Err(e) = pool.validate() {
            self.last_error = Some(e);
            return;
        }
        let is_en = self.lang == UiLang::En;
        self.progress = 0.0;
        self.last_error = None;
        self.last_info = None;
        self.worker.spawn(move |_cancel, tx| {
            let _ = tx.send(WorkerEvent::Progress {
                current: 40,
                total: 100,
                message: if is_en {
                    "Testing & auto-selecting Gemini API key...".into()
                } else {
                    "Đang kiểm tra & tự động chọn Gemini API key hoạt động tốt...".into()
                },
            });
            match pool.auto_select_working_key() {
                Ok((idx, masked, model)) => {
                    let msg = if is_en {
                        format!("Auto-selected Gemini Key #{} ({}) • Model: {}", idx, masked, model)
                    } else {
                        format!("Đã tự chọn Gemini Key #{} ({}) • Model: {}", idx, masked, model)
                    };
                    let _ = tx.send(WorkerEvent::Finished {
                        message: msg,
                        latex_update: None,
                    });
                }
                Err(e) => {
                    let _ = tx.send(WorkerEvent::Error(e));
                }
            }
        });
    }

    fn start_recognize_crop(&mut self) {
        let Some(ref info) = self.pdf_info else {
            self.last_error = Some(self.t("Vui lòng mở tệp PDF trước.", "Please open a PDF file first.").into());
            return;
        };
        let Some((page_idx, norm_box)) = self.selected_crop else {
            self.last_error = Some(self.t("Chưa khoanh vùng công thức nào.", "No formula region cropped yet.").into());
            return;
        };
        let pdf_path = info.path.clone();
        let use_gemini = self.editable_engine == EditableEngine::Gemini;
        let gemini_pool_opt = if use_gemini {
            let pool = GeminiKeyPool::from_input_with_env(&self.gemini_api_keys);
            if let Err(e) = pool.validate() {
                self.last_error = Some(e);
                return;
            }
            Some(pool)
        } else {
            None
        };

        self.progress = 0.0;
        self.last_error = None;
        self.last_info = None;

        self.worker.spawn(move |cancel, tx| {
            if cancel.load(Ordering::Relaxed) {
                let _ = tx.send(WorkerEvent::Cancelled);
                return;
            }
            let _ = tx.send(WorkerEvent::Progress { current: 30, total: 100, message: "Cropping 300 DPI...".into() });
            let png = match crop_page_region_png(&pdf_path, page_idx, norm_box, 300.0) {
                Ok((bytes, _, _)) => bytes,
                Err(e) => { let _ = tx.send(WorkerEvent::Error(e)); return; }
            };
            let _ = tx.send(WorkerEvent::Progress { current: 70, total: 100, message: "Recognizing formula...".into() });
            match recognize_cropped_formula(&png, use_gemini, gemini_pool_opt.as_ref()) {
                Ok(res) => {
                    let _ = tx.send(WorkerEvent::Finished {
                        message: format!("Formula recognized ({}).", res.source),
                        latex_update: Some(res.latex),
                    });
                }
                Err(e) => { let _ = tx.send(WorkerEvent::Error(e)); }
            }
        });
    }

    fn export_single_formula(&mut self) {
        let latex = self.latex_text.trim();
        if latex.is_empty() {
            self.last_error = Some(self.t("Chưa có công thức LaTeX.", "No LaTeX formula entered.").into());
            return;
        }
        let stem = self.pdf_info.as_ref().and_then(|i| i.path.file_stem()).and_then(|s| s.to_str()).unwrap_or("formula");
        let out_path = PathBuf::from(self.output_dir.trim()).join(format!("{}_omml.docx", stem));
        match export_formulas_to_docx(&[("Math Equation", latex)], &out_path) {
            Ok(()) => {
                self.last_error = None;
                self.last_info = Some(format!("OMML DOCX:\n{}", out_path.display()));
                self.status_text = format!("Saved: {}", out_path.display());
            }
            Err(e) => self.last_error = Some(e),
        }
    }

    // ---------------- Top Chrome: Orange Menu + Tabs + Option ----------------

    fn ui_top_menu_and_tabs(&mut self, ctx: &egui::Context, busy: bool) {
        let frame = egui::Frame::none()
            .fill(ORANGE_PRIMARY)
            .inner_margin(egui::Margin::symmetric(10.0, 4.0));

        egui::TopBottomPanel::top("menu_bar")
            .frame(frame)
            .show(ctx, |ui| {
                ui.visuals_mut().override_text_color = Some(Color32::WHITE);
                ui.visuals_mut().widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
                ui.visuals_mut().widgets.hovered.weak_bg_fill = ORANGE_DARK;
                ui.visuals_mut().widgets.open.weak_bg_fill = ORANGE_DARK;

                let menu_inner = |ui: &mut egui::Ui| {
                    ui.visuals_mut().override_text_color = Some(INK_DARK);
                    ui.visuals_mut().widgets.hovered.weak_bg_fill = ORANGE_SOFT;
                };

                egui::menu::bar(ui, |ui| {
                    ui.label(RichText::new("PDF Studio").strong().size(14.0).color(Color32::WHITE));
                    ui.add_space(8.0);

                    let file_lbl = self.t("Tệp", "File");
                    ui.menu_button(file_lbl, |ui| {
                        menu_inner(ui);
                        if ui.add_enabled(!busy, egui::Button::new(self.t("Mở PDF / EPUB / MOBI / DOCX... (Ctrl+O)", "Open PDF / EPUB / MOBI / DOCX... (Ctrl+O)"))).clicked() {
                            self.pick_and_load_pdf();
                            ui.close_menu();
                        }
                        if ui.add_enabled(!busy, egui::Button::new(self.t("Ghép nhiều PDF...", "Merge PDFs..."))).clicked() {
                            self.start_merge();
                            ui.close_menu();
                        }
                        ui.separator();
                        if ui.add_enabled(!busy && self.pdf_info.is_some(), egui::Button::new(self.t("Xem trước in... (Ctrl+Shift+P)", "Print Preview... (Ctrl+Shift+P)"))).clicked() {
                            self.open_print_preview();
                            ui.close_menu();
                        }
                        if ui.add_enabled(!busy && self.pdf_info.is_some(), egui::Button::new(self.t("In tài liệu... (Ctrl+P)", "Print... (Ctrl+P)"))).clicked() {
                            self.open_print_preview();
                            ui.close_menu();
                        }
                        ui.separator();
                        if ui.add_enabled(self.has_any_doc(), egui::Button::new(self.t("Đóng tệp", "Close File"))).clicked() {
                            self.close_pdf();
                            ui.close_menu();
                        }
                        if ui.button(self.t("Thoát", "Exit")).clicked() {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                    });

                    ui.add_space(2.0);
                    // Prominent 1-click Library button on top Orange bar!
                    let lib_btn = egui::Button::new(
                        RichText::new(self.t("Thư viện", "Library"))
                            .strong()
                            .color(if self.show_library { ORANGE_DARK } else { Color32::WHITE }),
                    )
                    .fill(if self.show_library { Color32::WHITE } else { Color32::TRANSPARENT })
                    .rounding(Rounding { nw: 6.0, ne: 6.0, sw: 0.0, se: 0.0 });
                    if ui.add(lib_btn).clicked() {
                        self.show_library = !self.show_library || !self.has_any_doc();
                    }

                    let tabs = [
                        (RibbonTab::Home, self.t("Trang chủ", "Home")),
                        (RibbonTab::View, self.t("Hiển thị", "View")),
                        (RibbonTab::Tools, self.t("Công cụ", "Tools")),
                    ];
                    for (tab, title) in tabs {
                        let is_active = !self.show_library && self.active_tab == tab && !self.read_mode;
                        let btn = egui::Button::new(
                            RichText::new(title)
                                .strong()
                                .color(if is_active { ORANGE_DARK } else { Color32::WHITE }),
                        )
                        .fill(if is_active { Color32::WHITE } else { Color32::TRANSPARENT })
                        .rounding(Rounding { nw: 6.0, ne: 6.0, sw: 0.0, se: 0.0 });
                        if ui.add(btn).clicked() {
                            self.active_tab = tab;
                            if self.has_any_doc() {
                                self.show_library = false;
                            }
                            if self.read_mode {
                                self.toggle_read_mode();
                            }
                        }
                    }

                    ui.add_space(4.0);
                    // Main-screen Option button!
                    let opt_btn = egui::Button::new(
                        RichText::new(self.t("Option (Tùy chọn)", "Options"))
                            .strong()
                            .color(if self.show_option_modal { ORANGE_DARK } else { Color32::WHITE }),
                    )
                    .fill(if self.show_option_modal { Color32::WHITE } else { Color32::TRANSPARENT });
                    if ui.add(opt_btn).clicked() {
                        self.show_option_modal = true;
                    }

                    let help_lbl = self.t("Trợ giúp", "Help");
                    ui.menu_button(help_lbl, |ui| {
                        menu_inner(ui);
                        if ui.button(self.t("Giới thiệu & Giấy phép MIT", "About & MIT License")).clicked() {
                            self.show_about_modal = true;
                            ui.close_menu();
                        }
                    });

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        // Quick 1-click VI / EN badge right on top bar
                        let lang_badge = match self.lang {
                            UiLang::Vi => "VI",
                            UiLang::En => "EN",
                        };
                        if ui
                            .add(
                                egui::Button::new(RichText::new(lang_badge).small().strong().color(ORANGE_DARK))
                                    .fill(Color32::from_rgb(255, 237, 213))
                                    .rounding(Rounding::same(4.0)),
                            )
                            .on_hover_text(self.t("Đổi nhanh ngôn ngữ Việt / Anh", "Switch language EN / VI"))
                            .clicked()
                        {
                            self.lang = match self.lang {
                                UiLang::Vi => UiLang::En,
                                UiLang::En => UiLang::Vi,
                            };
                            self.save_current_settings();
                        }

                        ui.add_space(6.0);
                        if self.read_mode {
                            if ui
                                .add(
                                    egui::Button::new(RichText::new(self.t("Thoát Read Mode (Esc)", "Exit Read Mode (Esc)")).strong().color(ORANGE_DARK))
                                        .fill(Color32::WHITE),
                                )
                                .clicked()
                            {
                                self.toggle_read_mode();
                            }
                            ui.add_space(6.0);
                        }
                        if let Some(ref info) = self.pdf_info {
                            let name = info.path.file_name().and_then(|s| s.to_str()).unwrap_or("");
                            let mb = info.file_size_bytes as f64 / (1024.0 * 1024.0);
                            ui.label(
                                RichText::new(format!(
                                    "{} • {} {} ({:.2} MB)",
                                    name,
                                    info.page_count,
                                    self.t("trang", "pages"),
                                    mb
                                ))
                                .color(Color32::from_rgb(255, 237, 213))
                                .small(),
                            );
                        } else if let Some(ref eb) = self.ebook_doc {
                            let mb = eb.file_size_bytes as f64 / (1024.0 * 1024.0);
                            ui.label(
                                RichText::new(format!(
                                    "[{}] {} • {} {} • {:.0}px ({:.2} MB)",
                                    eb.format.label(),
                                    eb.title,
                                    self.ebook_pages.len(),
                                    self.t("trang", "pages"),
                                    self.ebook_font_size,
                                    mb
                                ))
                                .color(Color32::from_rgb(255, 237, 213))
                                .small(),
                            );
                        }
                    });
                });
            });
    }

    fn ui_ribbon(&mut self, ctx: &egui::Context, busy: bool) {
        if self.read_mode || self.show_library {
            return;
        }
        let has_pdf = self.pdf_info.is_some();

        let frame = egui::Frame::none()
            .fill(Color32::from_rgb(255, 252, 249))
            .stroke(Stroke::new(1.0_f32, Color32::from_rgb(236, 224, 214)))
            .inner_margin(egui::Margin::symmetric(10.0, 4.0));

        egui::TopBottomPanel::top("foxit_ribbon")
            .exact_height(44.0)
            .frame(frame)
            .show(ctx, |ui| {
                egui::ScrollArea::horizontal()
                    .auto_shrink([false, true])
                    .show(ui, |ui| match self.active_tab {
                        RibbonTab::Home => self.ui_ribbon_home_tab(ui, busy, has_pdf),
                        RibbonTab::View => self.ui_ribbon_view_tab(ui, ctx, busy, has_pdf),
                        RibbonTab::Tools => self.ui_ribbon_tools_tab(ui, busy, has_pdf),
                    });
            });
    }

    /// Home Tab (icon-only, hover tooltips) — includes Fit One Full Page, Fit Two Full Pages, Print, Export Word & Option!
    fn ui_ribbon_home_tab(&mut self, ui: &mut egui::Ui, busy: bool, has_pdf: bool) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 3.0;

            if ribbon_icon_only_button(ui, ToolIcon::OpenFolder, self.t("Mở PDF / EPUB / MOBI / DOCX (Ctrl+O)", "Open PDF / EPUB / MOBI / DOCX (Ctrl+O)"), false, false, !busy).clicked() {
                self.pick_and_load_pdf();
            }
            if ribbon_icon_only_button(ui, ToolIcon::Print, self.t("In tài liệu (Ctrl+P)", "Print Document (Ctrl+P)"), false, false, !busy && has_pdf).clicked() {
                self.open_print_preview();
            }
            if ribbon_icon_only_button(ui, ToolIcon::PrintPreview, self.t("Xem trước khi in (Ctrl+Shift+P)", "Print Preview (Ctrl+Shift+P)"), false, self.print_modal.open, !busy && has_pdf).clicked() {
                self.open_print_preview();
            }

            ribbon_sep(ui);

            // Hand / Select / Crop Formula
            if ribbon_icon_only_button(ui, ToolIcon::HandPan, self.t("Kéo trang (Hand Pan)", "Hand Pan Tool"), false, self.tool_mode == CanvasTool::HandPan, true).clicked() {
                self.tool_mode = CanvasTool::HandPan;
                self.display_mode = ContentDisplayMode::PdfCanvas;
            }
            if ribbon_icon_only_button(ui, ToolIcon::SelectText, self.t("Chọn & sao chép chữ (Select Text)", "Select & Copy Text"), false, self.tool_mode == CanvasTool::SelectText, true).clicked() {
                self.tool_mode = CanvasTool::SelectText;
                self.display_mode = ContentDisplayMode::PdfCanvas;
            }
            if ribbon_icon_only_button(ui, ToolIcon::CropFormula, self.t("Khoanh công thức → MS Equation (OMML)", "Crop Formula to Word Equation (OMML)"), false, self.tool_mode == CanvasTool::CropFormula, true).clicked() {
                self.tool_mode = CanvasTool::CropFormula;
                self.display_mode = ContentDisplayMode::PdfCanvas;
                self.show_right_tools = true;
            }

            ribbon_sep(ui);

            // Zoom + Font Size (EPUB/MOBI/DOCX) + Fit Width + Fit One Full Page + Fit Two Full Pages!
            let has_doc = self.has_any_doc();
            if ribbon_icon_only_button(
                ui,
                ToolIcon::ZoomOut,
                if self.ebook_doc.is_some() {
                    self.t("Giảm cỡ chữ (Ctrl+-)", "Decrease Font Size (Ctrl+-)")
                } else {
                    self.t("Thu nhỏ (Ctrl+-)", "Zoom Out (Ctrl+-)")
                },
                false,
                false,
                has_doc,
            )
            .clicked()
            {
                if self.ebook_doc.is_some() {
                    self.set_ebook_font_size(self.ebook_font_size - 2.0);
                } else {
                    self.set_zoom(self.zoom - 0.15);
                }
            }
            if ribbon_icon_only_button(
                ui,
                ToolIcon::ZoomIn,
                if self.ebook_doc.is_some() {
                    self.t("Tăng cỡ chữ (Ctrl++)", "Increase Font Size (Ctrl++)")
                } else {
                    self.t("Phóng to (Ctrl++)", "Zoom In (Ctrl++)")
                },
                false,
                false,
                has_doc,
            )
            .clicked()
            {
                if self.ebook_doc.is_some() {
                    self.set_ebook_font_size(self.ebook_font_size + 2.0);
                } else {
                    self.set_zoom(self.zoom + 0.15);
                }
            }
            if ribbon_icon_only_button(ui, ToolIcon::FitWidth, self.t("Vừa chiều rộng (Fit Width)", "Fit Width"), false, false, has_pdf).clicked() {
                self.fit_width();
            }
            if ribbon_icon_only_button(
                ui,
                ToolIcon::FitOnePage,
                self.t("Xem toàn bộ 1 trang (Fit One Full Page)", "Fit One Full Page"),
                false,
                self.layout_mode == PageLayoutMode::SinglePage && self.display_mode == ContentDisplayMode::PdfCanvas,
                has_pdf,
            )
            .clicked()
            {
                self.fit_one_full_page();
            }
            if ribbon_icon_only_button(
                ui,
                ToolIcon::FitTwoPages,
                self.t("Xem toàn bộ 2 trang (Fit Two Full Pages)", "Fit Two Full Pages"),
                false,
                self.layout_mode == PageLayoutMode::Facing && self.display_mode == ContentDisplayMode::PdfCanvas,
                has_pdf,
            )
            .clicked()
            {
                self.fit_two_full_pages();
            }

            ribbon_sep(ui);

            // Quick PDF & Word actions + Option
            if ribbon_icon_only_button(ui, ToolIcon::SplitPages, self.t("Tách trang PDF", "Split PDF Pages"), false, false, !busy && has_pdf).clicked() {
                self.start_split();
            }
            if ribbon_icon_only_button(ui, ToolIcon::MergePdf, self.t("Ghép nhiều PDF", "Merge PDFs"), false, false, !busy).clicked() {
                self.start_merge();
            }
            if ribbon_icon_only_button(ui, ToolIcon::RotateCw, self.t("Xoay & lưu PDF", "Rotate & Save PDF"), false, false, !busy && has_pdf).clicked() {
                self.start_rotate(self.rotate_angle);
            }
            if ribbon_icon_only_button(ui, ToolIcon::ExportWord, self.t("Xuất Word (.docx)", "Export to Word (.docx)"), false, false, !busy && has_pdf).clicked() {
                self.start_export_word();
            }

            ribbon_sep(ui);

            if ribbon_icon_only_button(ui, ToolIcon::ViewSetting, self.t("Option — Tùy chọn ngôn ngữ & thư mục lưu", "Options — Language & Default Save Folder"), false, self.show_option_modal, true).clicked() {
                self.show_option_modal = true;
            }
            if ribbon_icon_only_button(ui, ToolIcon::SidebarLeft, self.t("Ẩn/hiện cột trang thu nhỏ", "Toggle Thumbnails Sidebar"), false, self.show_left_thumbs, true).clicked() {
                self.show_left_thumbs = !self.show_left_thumbs;
            }
            if ribbon_icon_only_button(ui, ToolIcon::ToolsRight, self.t("Ẩn/hiện cột công cụ bên phải", "Toggle Right Tools Panel"), false, self.show_right_tools, true).clicked() {
                self.show_right_tools = !self.show_right_tools;
            }
        });
    }

    /// View Tab (single-row icon-only toolbar with hover tooltips).
    fn ui_ribbon_view_tab(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, busy: bool, has_pdf: bool) {
        let lang = self.lang;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 3.0;

            if ribbon_icon_only_button(
                ui,
                ToolIcon::HandPan,
                self.t("Kéo trang (Hand)", "Hand Pan Tool"),
                false,
                self.tool_mode == CanvasTool::HandPan && self.display_mode == ContentDisplayMode::PdfCanvas,
                true,
            )
            .clicked()
            {
                self.tool_mode = CanvasTool::HandPan;
                self.display_mode = ContentDisplayMode::PdfCanvas;
            }

            let sel_id = Id::new("popup_select_tool");
            let sel_active = matches!(self.tool_mode, CanvasTool::SelectText | CanvasTool::CropFormula);
            let sel_resp = ribbon_icon_only_button(
                ui,
                ToolIcon::SelectText,
                self.t("Chọn chữ hoặc Khoanh công thức (Select)", "Select Text or Crop Formula"),
                true,
                sel_active,
                true,
            );
            if sel_resp.clicked() {
                ui.memory_mut(|m| m.toggle_popup(sel_id));
            }
            egui::popup_below_widget(ui, sel_id, &sel_resp, egui::PopupCloseBehavior::CloseOnClick, |ui| {
                ui.set_min_width(220.0);
                if ui.selectable_label(self.tool_mode == CanvasTool::SelectText, self.t("Chọn & sao chép chữ", "Select & Copy Text")).clicked() {
                    self.tool_mode = CanvasTool::SelectText;
                    self.display_mode = ContentDisplayMode::PdfCanvas;
                }
                if ui.selectable_label(self.tool_mode == CanvasTool::CropFormula, self.t("Khoanh công thức → Word OMML", "Crop Formula → Word OMML")).clicked() {
                    self.tool_mode = CanvasTool::CropFormula;
                    self.display_mode = ContentDisplayMode::PdfCanvas;
                    self.show_right_tools = true;
                }
            });

            ribbon_sep(ui);

            if ribbon_icon_only_button(ui, ToolIcon::ReadMode, self.t("Chế độ đọc tập trung (Read Mode)", "Read Mode (Esc to exit)"), false, self.read_mode, true).clicked() {
                self.toggle_read_mode();
            }

            let is_reflow = self.display_mode == ContentDisplayMode::Reflow;
            if ribbon_icon_only_button(ui, ToolIcon::Reflow, self.t("Tràn chữ đọc dễ (Reflow)", "Text Reflow"), false, is_reflow, has_pdf).clicked() {
                if is_reflow {
                    self.display_mode = ContentDisplayMode::PdfCanvas;
                } else {
                    self.ensure_text_pages_loaded();
                    self.display_mode = ContentDisplayMode::Reflow;
                }
            }

            if ribbon_icon_only_button(ui, ToolIcon::ReverseView, self.t("Đảo thứ tự trang (Reverse View)", "Reverse Page Order"), false, self.reverse_view, has_pdf).clicked() {
                self.reverse_view = !self.reverse_view;
            }

            let vis_id = Id::new("popup_visual_mode");
            let vis_resp = ribbon_icon_only_button(ui, ToolIcon::VisualMode, self.t("Chế độ màu bảo vệ mắt (Visual Mode)", "Visual Color Mode"), true, self.visual_mode != VisualMode::Normal, true);
            if vis_resp.clicked() {
                ui.memory_mut(|m| m.toggle_popup(vis_id));
            }
            egui::popup_below_widget(ui, vis_id, &vis_resp, egui::PopupCloseBehavior::CloseOnClick, |ui| {
                ui.set_min_width(210.0);
                for vm in VisualMode::all() {
                    if ui.selectable_label(self.visual_mode == vm, self.visual_mode_label(vm)).clicked() {
                        self.visual_mode = vm;
                    }
                }
            });

            let is_txt = self.display_mode == ContentDisplayMode::TextViewer;
            if ribbon_icon_only_button(ui, ToolIcon::TextViewer, self.t("Xem văn bản thuần (Text Viewer)", "Plain Text Viewer"), false, is_txt, has_pdf).clicked() {
                if is_txt {
                    self.display_mode = ContentDisplayMode::PdfCanvas;
                } else {
                    self.ensure_text_pages_loaded();
                    self.display_mode = ContentDisplayMode::TextViewer;
                }
            }

            let rot_id = Id::new("popup_rotate_view");
            let rot_resp = ribbon_icon_only_button(ui, ToolIcon::RotateView, self.t("Xoay góc nhìn tạm thời (Rotate View)", "Rotate View (Non-destructive)"), true, self.view_rotation_deg != 0, has_pdf);
            if rot_resp.clicked() {
                ui.memory_mut(|m| m.toggle_popup(rot_id));
            }
            egui::popup_below_widget(ui, rot_id, &rot_resp, egui::PopupCloseBehavior::CloseOnClick, |ui| {
                ui.set_min_width(185.0);
                if ui.button(self.t("Xoay phải +90°", "Rotate CW +90°")).clicked() {
                    self.view_rotation_deg = (self.view_rotation_deg + 90).rem_euclid(360);
                }
                if ui.button(self.t("Xoay trái −90°", "Rotate CCW −90°")).clicked() {
                    self.view_rotation_deg = (self.view_rotation_deg - 90).rem_euclid(360);
                }
                if ui.button(self.t("Xoay 180°", "Rotate 180°")).clicked() {
                    self.view_rotation_deg = (self.view_rotation_deg + 180).rem_euclid(360);
                }
                ui.separator();
                if ui.button(self.t("Đặt lại 0°", "Reset 0°")).clicked() {
                    self.view_rotation_deg = 0;
                }
            });

            ribbon_sep(ui);

            // Layout modes
            if ribbon_compact_button(ui, ToolIcon::FitOnePage, self.t("Xem toàn bộ 1 trang", "Fit One Full Page"), false, (has_pdf && self.layout_mode == PageLayoutMode::SinglePage) || (self.ebook_doc.is_some() && !self.ebook_continuous_scroll), self.has_any_doc()).clicked() {
                if self.ebook_doc.is_some() {
                    self.ebook_continuous_scroll = false;
                } else {
                    self.fit_one_full_page();
                }
            }
            if ribbon_compact_button(ui, ToolIcon::FitTwoPages, self.t("Xem toàn bộ 2 trang", "Fit Two Full Pages"), false, self.layout_mode == PageLayoutMode::Facing, has_pdf).clicked() {
                self.fit_two_full_pages();
            }
            if ribbon_compact_button(ui, ToolIcon::LayoutContinuous, self.t("Cuộn liên tục (Continuous)", "Continuous Scroll"), false, (has_pdf && self.layout_mode == PageLayoutMode::Continuous) || (self.ebook_doc.is_some() && self.ebook_continuous_scroll), true).clicked() {
                self.layout_mode = PageLayoutMode::Continuous;
                self.display_mode = ContentDisplayMode::PdfCanvas;
                self.ebook_continuous_scroll = true;
                self.ebook_pending_scroll_to_page = Some(self.ebook_page_idx);
            }
            if ribbon_compact_button(ui, ToolIcon::LayoutContinuousFacing, self.t("Hai trang cuộn liên tục", "Continuous Facing"), false, self.layout_mode == PageLayoutMode::ContinuousFacing, true).clicked() {
                self.layout_mode = PageLayoutMode::ContinuousFacing;
                self.display_mode = ContentDisplayMode::PdfCanvas;
            }
            if ribbon_compact_button(ui, ToolIcon::LayoutCover, self.t("Tách trang bìa riêng", "Separate Cover Page"), false, self.separate_cover_page, true).clicked() {
                self.separate_cover_page = !self.separate_cover_page;
                if matches!(self.layout_mode, PageLayoutMode::SinglePage | PageLayoutMode::Continuous) {
                    self.layout_mode = PageLayoutMode::ContinuousFacing;
                }
            }
            let sp_id = Id::new("popup_split_view");
            let sp_resp = ribbon_compact_button(ui, ToolIcon::LayoutSplit, self.t("Chia đôi màn hình (Split View)", "Split View"), true, self.split_mode != SplitViewMode::None, has_pdf);
            if sp_resp.clicked() {
                ui.memory_mut(|m| m.toggle_popup(sp_id));
            }
            egui::popup_below_widget(ui, sp_id, &sp_resp, egui::PopupCloseBehavior::CloseOnClick, |ui| {
                ui.set_min_width(195.0);
                for sm in [SplitViewMode::None, SplitViewMode::Horizontal, SplitViewMode::Vertical] {
                    if ui.selectable_label(self.split_mode == sm, self.split_mode_label(sm)).clicked() {
                        self.split_mode = sm;
                        self.display_mode = ContentDisplayMode::PdfCanvas;
                    }
                }
            });

            ribbon_sep(ui);

            if ribbon_icon_only_button(ui, ToolIcon::AutoScroll, self.t("Tự động cuộn trang (AutoScroll)", "AutoScroll (Space to pause)"), false, self.auto_scroll, self.has_any_doc()).clicked() {
                self.auto_scroll = !self.auto_scroll;
                self.display_mode = ContentDisplayMode::PdfCanvas;
                self.ebook_continuous_scroll = true;
                if matches!(self.layout_mode, PageLayoutMode::SinglePage | PageLayoutMode::Facing) {
                    self.layout_mode = PageLayoutMode::Continuous;
                }
            }

            let ast_id = Id::new("popup_assistant");
            let ast_active = self.loupe_enabled || self.reading_guide_enabled;
            let ast_resp = ribbon_icon_only_button(ui, ToolIcon::AssistantLoupe, self.t("Kính lúp 2.5x & Thước kẻ dòng đọc", "Magnifier Loupe & Reading Guide"), true, ast_active, has_pdf);
            if ast_resp.clicked() {
                ui.memory_mut(|m| m.toggle_popup(ast_id));
            }
            egui::popup_below_widget(ui, ast_id, &ast_resp, egui::PopupCloseBehavior::CloseOnClickOutside, |ui| {
                ui.set_min_width(220.0);
                ui.checkbox(&mut self.loupe_enabled, tr(lang, "Kính lúp phóng đại 2.5x", "2.5x Magnifier Loupe"));
                ui.checkbox(&mut self.reading_guide_enabled, tr(lang, "Thước kẻ dòng đọc màu Cam", "Orange Reading Guide"));
            });

            // Read Aloud (Vietnamese & English ONLY!)
            let has_any = self.has_any_doc();
            let tts_id = Id::new("popup_read_aloud");
            let speaking = self.tts.is_speaking();
            let tts_resp = ribbon_icon_only_button(
                ui,
                ToolIcon::ReadAloud,
                self.t("Đọc to văn bản (Tiếng Việt / Tiếng Anh)", "Read Aloud (Vietnamese / English)"),
                true,
                speaking,
                has_any,
            );
            if tts_resp.clicked() {
                ui.memory_mut(|m| m.toggle_popup(tts_id));
            }
            egui::popup_below_widget(ui, tts_id, &tts_resp, egui::PopupCloseBehavior::CloseOnClickOutside, |ui| {
                ui.set_min_width(355.0);
                render_neural_tts_panel(ui, &self.tts, lang);
                ui.add_space(6.0);
                ui.label(RichText::new(tr(lang, "Giọng đọc (Nam / Nữ • Miền Bắc / Miền Nam):", "Voice Profile (Male / Female • North / South):")).strong().color(ORANGE_DARK));
                let mut voice_changed = false;
                for vp in TtsVoiceProfile::all() {
                    if ui.radio_value(&mut self.tts.voice_profile, vp, voice_profile_label(lang, vp)).changed() {
                        voice_changed = true;
                    }
                }
                if voice_changed {
                    self.save_current_settings();
                    self.restart_tts_if_speaking();
                }
                if ui.checkbox(
                    &mut self.tts.use_neural_online,
                    tr(lang, "Dùng Microsoft Azure Neural nếu có Key (mặc định: Giọng Studio Offline)", "Use Microsoft Azure Neural when Key set (default: Offline Studio Voice)"),
                ).changed() {
                    self.save_current_settings();
                    self.restart_tts_if_speaking();
                }
                ui.separator();
                ui.label(RichText::new(tr(lang, "Ngôn ngữ phát âm:", "Speech Language:")).strong().color(ORANGE_DARK));
                let mut lang_changed = false;
                ui.horizontal(|ui| {
                    for l in TtsLanguage::all() {
                        if ui.radio_value(&mut self.tts.language, l, tts_label_for(lang, l)).changed() {
                            lang_changed = true;
                        }
                    }
                });
                if lang_changed {
                    self.save_current_settings();
                    self.restart_tts_if_speaking();
                }
                ui.separator();
                ui.horizontal(|ui| {
                    ui.label(tr(lang, "Tốc độ:", "Speed:"));
                    let sr = ui.add(egui::Slider::new(&mut self.tts.speed, 0.6..=1.8).suffix("x"));
                    if sr.drag_stopped() {
                        self.restart_tts_if_speaking();
                    }
                });
                ui.separator();
                ui.horizontal(|ui| {
                    if ui.button(tr(lang, "🔊 Nghe thử giọng", "🔊 Preview Voice")).clicked() {
                        self.preview_current_voice();
                    }
                    if ui.add_enabled(speaking, egui::Button::new(tr(lang, "⏹ Dừng đọc", "⏹ Stop"))).clicked() {
                        self.tts.stop();
                        ui.close_menu();
                    }
                });
                let is_cont = self.is_continuous_scroll_active();
                if is_cont {
                    if ui.button(tr(lang, "▶ Đọc liên tục đến hết (Cuộn liên tục)", "▶ Read Continuously to End")).clicked() {
                        self.speak_current_page(true);
                        ui.close_menu();
                    }
                } else {
                    if ui.button(tr(lang, "▶ Đọc trang hiện tại", "▶ Read Current Page")).clicked() {
                        self.speak_current_page(false);
                        ui.close_menu();
                    }
                    if ui.button(tr(lang, "▶ Đọc từ trang này đến hết", "▶ Read to End of Document")).clicked() {
                        self.speak_current_page(true);
                        ui.close_menu();
                    }
                }
            });

            if ribbon_icon_only_button(ui, ToolIcon::WordCount, tr(lang, "Đếm số từ & ký tự (Word Count)", "Word Count & Statistics"), false, self.show_word_count_modal, has_any).clicked() {
                self.open_word_count();
            }

            let vs_id = Id::new("popup_view_setting");
            let vs_resp = ribbon_icon_only_button(ui, ToolIcon::ViewSetting, tr(lang, "Cài đặt hiển thị (View Setting)", "View Settings"), true, false, true);
            if vs_resp.clicked() {
                ui.memory_mut(|m| m.toggle_popup(vs_id));
            }
            egui::popup_below_widget(ui, vs_id, &vs_resp, egui::PopupCloseBehavior::CloseOnClickOutside, |ui| {
                ui.set_min_width(230.0);
                ui.checkbox(&mut self.show_left_thumbs, tr(lang, "Cột trang thu nhỏ", "Thumbnails Sidebar"));
                ui.checkbox(&mut self.show_right_tools, tr(lang, "Cột công cụ bên phải", "Right Tools Panel"));
                ui.checkbox(&mut self.show_status_bar, tr(lang, "Thanh trạng thái", "Status Bar"));
                ui.checkbox(&mut self.show_rulers, tr(lang, "Thước kẻ lề trang", "Page Rulers"));
                ui.separator();
                if ui.checkbox(&mut self.is_fullscreen, tr(lang, "Toàn màn hình (F11)", "Full Screen (F11)")).changed() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(self.is_fullscreen));
                }
            });

            let _ = busy;
        });
    }

    fn ui_ribbon_tools_tab(&mut self, ui: &mut egui::Ui, busy: bool, has_pdf: bool) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            if ribbon_icon_only_button(ui, ToolIcon::SplitPages, self.t("Tách trang PDF", "Split PDF"), false, false, !busy && has_pdf).clicked() {
                self.start_split();
            }
            if ribbon_icon_only_button(ui, ToolIcon::MergePdf, self.t("Ghép PDF", "Merge PDFs"), false, false, !busy).clicked() {
                self.start_merge();
            }
            if ribbon_icon_only_button(ui, ToolIcon::RotateCw, self.t("Xoay & lưu PDF", "Rotate & Save PDF"), false, false, !busy && has_pdf).clicked() {
                self.start_rotate(self.rotate_angle);
            }
            ribbon_sep(ui);
            if ribbon_icon_only_button(ui, ToolIcon::ExportWord, self.t("Xuất Word giữ nguyên trang (Offline)", "Export Exact-Layout Word (Offline)"), false, self.word_mode == WordMode::Exact, !busy && has_pdf).clicked() {
                self.word_mode = WordMode::Exact;
                self.start_export_word();
            }
            if ribbon_icon_only_button(ui, ToolIcon::CropFormula, self.t("Xuất Word chỉnh sửa OMML + OCR", "Export Editable Word (OMML + OCR)"), false, self.word_mode == WordMode::Editable, !busy && has_pdf).clicked() {
                self.word_mode = WordMode::Editable;
                self.start_export_word();
            }
            ribbon_sep(ui);
            if ribbon_icon_only_button(ui, ToolIcon::ViewSetting, self.t("Option (Tùy chọn)", "Options"), false, self.show_option_modal, true).clicked() {
                self.show_option_modal = true;
            }
        });
    }

    // ---------------- Left Thumbnails & Narrow Half-Width Right Tools Panel ----------------

    fn ui_left_thumbnails(&mut self, ctx: &egui::Context) {
        if !self.show_left_thumbs || self.show_library {
            return;
        }
        let ordered = self.ordered_pages();

        egui::SidePanel::left("thumbs_panel")
            .resizable(true)
            .default_width(134.0)
            .min_width(105.0)
            .max_width(210.0)
            .frame(
                egui::Frame::none()
                    .fill(Color32::from_rgb(252, 249, 246))
                    .stroke(Stroke::new(1.0_f32, Color32::from_rgb(236, 224, 214)))
                    .inner_margin(egui::Margin::symmetric(6.0, 8.0)),
            )
            .show(ctx, |ui| {
                boost_panel_fonts(ui, 2.0);
                ui.label(RichText::new(self.t("TRANG", "PAGES")).strong().size(13.0).color(ORANGE_DARK));
                ui.add_space(6.0);
                if self.ebook_doc.is_some() {
                    let total = self.ebook_pages.len();
                    let mut clicked_eb: Option<usize> = None;
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        for idx in 0..total {
                            let is_curr = idx == self.ebook_page_idx;
                            let ch = &self.ebook_pages[idx].chapter_title;
                            let short: String = ch.chars().take(18).collect();
                            let lbl = format!("{}. {}", idx + 1, short);
                            if ui.selectable_label(is_curr, RichText::new(lbl).small()).clicked() {
                                clicked_eb = Some(idx);
                            }
                        }
                    });
                    if let Some(idx) = clicked_eb {
                        self.jump_to_page(idx);
                    }
                    return;
                }
                if ordered.is_empty() {
                    ui.label(RichText::new(self.t("Chưa mở tệp", "No document")).small().color(INK_MUTED));
                    return;
                }

                egui::ScrollArea::vertical().show(ui, |ui| {
                    let mut clicked_page: Option<usize> = None;
                    for page_idx in ordered {
                        let is_curr = page_idx == self.current_page;
                        let (w_pt, h_pt) = self
                            .pdf_info
                            .as_ref()
                            .and_then(|i| i.page_sizes_pt.get(page_idx).copied())
                            .unwrap_or((595.0, 842.0));
                        let thumb_w = (ui.available_width() - 14.0).clamp(66.0, 114.0);
                        let thumb_h = (thumb_w * (h_pt / w_pt.max(1.0)) as f32).clamp(52.0, 155.0);

                        egui::Frame::none()
                            .fill(if is_curr { ORANGE_TINT } else { Color32::TRANSPARENT })
                            .stroke(if is_curr { Stroke::new(1.5_f32, ORANGE_PRIMARY) } else { Stroke::NONE })
                            .rounding(Rounding::same(5.0))
                            .inner_margin(egui::Margin::same(4.0))
                            .show(ui, |ui| {
                                ui.vertical_centered(|ui| {
                                    let (rect, resp) = ui.allocate_exact_size(Vec2::new(thumb_w, thumb_h), Sense::click());
                                    if ui.is_rect_visible(rect) {
                                        ui.painter().rect_filled(rect, Rounding::same(2.0), Color32::WHITE);
                                        if let Some(tex) = self.ensure_thumb_texture(ctx, page_idx) {
                                            ui.painter().image(
                                                tex.id(),
                                                rect,
                                                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                                                Color32::WHITE,
                                            );
                                        }
                                        ui.painter().rect_stroke(rect, Rounding::same(2.0), Stroke::new(1.0_f32, Color32::from_rgb(208, 204, 200)));
                                    }
                                    if resp.clicked() {
                                        clicked_page = Some(page_idx);
                                    }
                                    ui.label(
                                        RichText::new(format!("{}", page_idx + 1))
                                            .small()
                                            .color(if is_curr { ORANGE_DARK } else { INK_MUTED })
                                            .strong(),
                                    );
                                });
                            });
                        ui.add_space(3.0);
                    }
                    if let Some(p) = clicked_page {
                        self.jump_to_page(p);
                    }
                });
            });
    }

    /// Compact half-width right tools panel (default 195px wide!).
    fn ui_right_tools(&mut self, ctx: &egui::Context, busy: bool) {
        if !self.show_right_tools || self.show_library {
            return;
        }
        let has_pdf = self.pdf_info.is_some();
        let lang = self.lang;

        egui::SidePanel::right("tools_panel")
            .resizable(true)
            .default_width(195.0)
            .min_width(175.0)
            .max_width(320.0)
            .frame(
                egui::Frame::none()
                    .fill(Color32::from_rgb(252, 249, 246))
                    .stroke(Stroke::new(1.0_f32, Color32::from_rgb(236, 224, 214)))
                    .inner_margin(egui::Margin::same(6.0)),
            )
            .show(ctx, |ui| {
                boost_panel_fonts(ui, 2.0);
                egui::ScrollArea::vertical().show(ui, |ui| {
                    if let Some(ref err) = self.last_error {
                        egui::Frame::none()
                            .fill(Color32::from_rgb(254, 242, 242))
                            .stroke(Stroke::new(1.0_f32, Color32::from_rgb(252, 165, 165)))
                            .rounding(Rounding::same(5.0))
                            .inner_margin(egui::Margin::same(5.0))
                            .show(ui, |ui| {
                                ui.label(RichText::new(err).small().color(Color32::from_rgb(185, 28, 28)));
                            });
                        ui.add_space(5.0);
                    }
                    if let Some(ref info) = self.last_info {
                        egui::Frame::none()
                            .fill(Color32::from_rgb(240, 253, 244))
                            .stroke(Stroke::new(1.0_f32, Color32::from_rgb(134, 239, 172)))
                            .rounding(Rounding::same(5.0))
                            .inner_margin(egui::Margin::same(5.0))
                            .show(ui, |ui| {
                                ui.label(RichText::new(info).small().color(Color32::from_rgb(21, 128, 61)));
                            });
                        ui.add_space(5.0);
                    }

                    if let Some(ref picked) = self.selected_text_preview.clone() {
                        compact_card(ui, self.t("Chữ đã chọn", "Selected Text"), |ui| {
                            let mut pv = picked.clone();
                            ui.add(egui::TextEdit::multiline(&mut pv).desired_rows(2).desired_width(f32::INFINITY));
                            ui.horizontal(|ui| {
                                if ui.small_button(self.t("Chép", "Copy")).clicked() {
                                    ctx.copy_text(picked.clone());
                                }
                                if ui.small_button(self.t("Ẩn", "Hide")).clicked() {
                                    self.selected_text_preview = None;
                                }
                            });
                        });
                        ui.add_space(6.0);
                    }

                    // 1. Page Range & Save Folder (Desktop default)
                    compact_card(ui, tr(lang, "1. Trang & Nơi lưu", "1. Pages & Folder"), |ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut self.page_range)
                                .desired_width(f32::INFINITY)
                                .hint_text(tr(lang, "VD: 1-3, 7", "e.g. 1-3, 7")),
                        );
                        if let Some(ref info) = self.pdf_info {
                            match parse_page_range(&self.page_range, info.page_count) {
                                Ok(v) => {
                                    ui.label(
                                        RichText::new(format!("{}/{} {}", v.len(), info.page_count, tr(lang, "trang", "pgs")))
                                            .small()
                                            .color(Color32::from_rgb(22, 130, 62)),
                                    );
                                }
                                Err(e) => {
                                    ui.label(RichText::new(e).small().color(Color32::from_rgb(185, 28, 28)));
                                }
                            }
                        }
                        ui.horizontal(|ui| {
                            if ui.small_button(tr(lang, "Tất cả", "All")).clicked() {
                                self.page_range.clear();
                            }
                            if ui.add_enabled(has_pdf, egui::Button::new(RichText::new(tr(lang, "Trang này", "Current")).small())).clicked() {
                                self.page_range = (self.current_page + 1).to_string();
                            }
                        });
                        ui.add_space(3.0);
                        ui.label(RichText::new(tr(lang, "Lưu tại:", "Save to:")).small().color(INK_MUTED));
                        ui.add(egui::TextEdit::singleline(&mut self.output_dir).desired_width(f32::INFINITY));
                        if ui.small_button(tr(lang, "Đổi thư mục...", "Change...")).clicked() {
                            if let Some(d) = rfd::FileDialog::new().pick_folder() {
                                self.output_dir = d.to_string_lossy().to_string();
                                self.save_current_settings();
                            }
                        }
                    });

                    ui.add_space(6.0);

                    // 2. Word Export
                    compact_card(ui, tr(lang, "2. Xuất Word", "2. Export Word"), |ui| {
                        ui.radio_value(&mut self.word_mode, WordMode::Exact, RichText::new(tr(lang, "Giữ trang (Ảnh)", "Exact Layout")).small().strong());
                        if self.word_mode == WordMode::Exact {
                            ui.radio_value(&mut self.quality, ImageQualityPreset::Light, RichText::new(tr(lang, "Nhẹ (150 DPI)", "Light (150 DPI)")).small());
                            ui.radio_value(&mut self.quality, ImageQualityPreset::Print, RichText::new(tr(lang, "Rõ in (300 DPI)", "Print (300 DPI)")).small());
                        }
                        ui.separator();
                        ui.radio_value(&mut self.word_mode, WordMode::Editable, RichText::new(tr(lang, "Sửa OMML+OCR", "Editable OMML")).small().strong());
                        if self.word_mode == WordMode::Editable {
                            ui.radio_value(&mut self.editable_engine, EditableEngine::Offline, RichText::new("Offline").small());
                            ui.radio_value(&mut self.editable_engine, EditableEngine::Gemini, RichText::new("Gemini AI").small());
                            ui.checkbox(&mut self.include_figures, RichText::new(tr(lang, "Kèm hình vẽ", "Keep figures")).small());
                            if self.editable_engine == EditableEngine::Gemini {
                                ui.label(
                                    RichText::new(tr(lang, "Gemini API Key (nhiều key cách dòng/phẩy):", "Gemini API Key(s) (newline/comma):"))
                                        .small()
                                        .color(INK_MUTED),
                                );
                                if ui
                                    .add(
                                        egui::TextEdit::multiline(&mut self.gemini_api_keys)
                                            .desired_rows(2)
                                            .desired_width(f32::INFINITY)
                                            .hint_text("AIzaSy..."),
                                    )
                                    .changed()
                                {
                                    self.save_current_settings();
                                }
                                let pool = GeminiKeyPool::from_input_with_env(&self.gemini_api_keys);
                                if let Some((idx, masked)) = pool.active_key_summary() {
                                    ui.label(
                                        RichText::new(format!(
                                            "{} #{}/{}: {}",
                                            tr(lang, "Tự chọn Key", "Auto Key"),
                                            idx,
                                            pool.keys.len(),
                                            masked
                                        ))
                                        .small()
                                        .color(Color32::from_rgb(5, 150, 105)),
                                    );
                                } else {
                                    ui.label(
                                        RichText::new(tr(lang, "Chưa nhập key (hoặc GEMINI_API_KEY)", "No key yet (or set GEMINI_API_KEY)"))
                                            .small()
                                            .color(Color32::from_rgb(180, 83, 9)),
                                    );
                                }
                                if ui
                                    .add_enabled(
                                        !busy && !pool.keys.is_empty(),
                                        egui::Button::new(RichText::new(tr(lang, "Tự chọn & Kiểm tra Key", "Auto-Select & Test Key")).small()),
                                    )
                                    .clicked()
                                {
                                    self.start_auto_select_gemini_key();
                                }
                            }
                        }
                        ui.add_space(4.0);
                        if primary_orange_button(
                            ui,
                            ToolIcon::ExportWord,
                            tr(lang, "Xuất Word", "Export Word"),
                            ui.available_width(),
                            !busy && has_pdf,
                        )
                        .clicked()
                        {
                            self.start_export_word();
                        }
                    });

                    ui.add_space(6.0);

                    // 3. Cropped Formula -> OMML
                    compact_card(ui, self.t("3. Công thức OMML", "3. Formula OMML"), |ui| {
                        let active = self.tool_mode == CanvasTool::CropFormula;
                        if ui.selectable_label(active, RichText::new(self.t("Khoanh công thức", "Crop Formula")).small().strong()).clicked() {
                            self.tool_mode = if active { CanvasTool::HandPan } else { CanvasTool::CropFormula };
                            self.display_mode = ContentDisplayMode::PdfCanvas;
                        }
                        if ui.add_enabled(!busy && has_pdf, egui::Button::new(RichText::new(self.t("Nhận dạng vùng chọn", "Recognize Crop")).small())).clicked() {
                            self.start_recognize_crop();
                        }
                        ui.add(
                            egui::TextEdit::multiline(&mut self.latex_text)
                                .font(egui::TextStyle::Monospace)
                                .desired_rows(2)
                                .desired_width(f32::INFINITY),
                        );
                        if ui.add_enabled(!busy, egui::Button::new(RichText::new(self.t("Xuất công thức .docx", "Export .docx")).small())).clicked() {
                            self.export_single_formula();
                        }
                    });

                    ui.add_space(6.0);

                    // 4. Quick PDF ops
                    compact_card(ui, self.t("4. Xử lý PDF", "4. PDF Tools"), |ui| {
                        ui.horizontal_wrapped(|ui| {
                            if ui.add_enabled(!busy && has_pdf, egui::Button::new(RichText::new(self.t("Tách", "Split")).small())).clicked() {
                                self.start_split();
                            }
                            if ui.add_enabled(!busy, egui::Button::new(RichText::new(self.t("Ghép", "Merge")).small())).clicked() {
                                self.start_merge();
                            }
                            egui::ComboBox::from_id_salt("rot_ang_side")
                                .selected_text(format!("{}°", self.rotate_angle))
                                .width(46.0)
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(&mut self.rotate_angle, 90, "90°");
                                    ui.selectable_value(&mut self.rotate_angle, 180, "180°");
                                    ui.selectable_value(&mut self.rotate_angle, 270, "270°");
                                });
                            if ui.add_enabled(!busy && has_pdf, egui::Button::new(RichText::new(self.t("Xoay", "Rotate")).small())).clicked() {
                                self.start_rotate(self.rotate_angle);
                            }
                        });
                    });
                });
            });
    }

    // ---------------- Central Area ----------------

    fn ui_central_content(&mut self, ctx: &egui::Context) {
        let desk_bg = match self.visual_mode {
            VisualMode::DarkNight | VisualMode::HighContrast => Color32::from_rgb(30, 32, 36),
            VisualMode::Sepia => Color32::from_rgb(82, 74, 66),
            VisualMode::EyeCareGreen => Color32::from_rgb(60, 72, 64),
            VisualMode::Normal => Color32::from_rgb(68, 71, 77),
        };

        egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(desk_bg))
            .show(ctx, |ui| {
                self.last_canvas_width = ui.available_width();
                self.last_canvas_height = ui.available_height();

                if self.show_library || !self.has_any_doc() {
                    self.ui_library_view(ui);
                    return;
                }
                if self.ebook_doc.is_some() {
                    self.ui_ebook_view(ui, ctx);
                    return;
                }

                match self.display_mode {
                    ContentDisplayMode::Reflow => self.ui_reflow_view(ui),
                    ContentDisplayMode::TextViewer => self.ui_text_viewer(ui, ctx),
                    ContentDisplayMode::PdfCanvas => {
                        if self.show_rulers {
                            self.ui_top_ruler(ui);
                        }
                        match self.split_mode {
                            SplitViewMode::None => {
                                let mut offset = self.scroll_offset;
                                self.render_pdf_viewport(ui, ctx, "primary_pdf_scroll", &mut offset, true);
                                self.scroll_offset = offset;
                            }
                            SplitViewMode::Horizontal => {
                                let top_h = (ui.available_height() * 0.5 - 3.0).max(120.0);
                                ui.allocate_ui(Vec2::new(ui.available_width(), top_h), |ui| {
                                    let mut o1 = self.scroll_offset;
                                    self.render_pdf_viewport(ui, ctx, "split_top_scroll", &mut o1, true);
                                    self.scroll_offset = o1;
                                });
                                ui.painter().hline(
                                    ui.available_rect_before_wrap().x_range(),
                                    ui.cursor().top(),
                                    Stroke::new(2.0_f32, ORANGE_PRIMARY),
                                );
                                ui.add_space(4.0);
                                let mut o2 = self.scroll_offset_split;
                                self.render_pdf_viewport(ui, ctx, "split_bot_scroll", &mut o2, false);
                                self.scroll_offset_split = o2;
                            }
                            SplitViewMode::Vertical => {
                                ui.columns(2, |cols| {
                                    let mut o1 = self.scroll_offset;
                                    self.render_pdf_viewport(&mut cols[0], ctx, "split_left_scroll", &mut o1, true);
                                    self.scroll_offset = o1;

                                    let mut o2 = self.scroll_offset_split;
                                    self.render_pdf_viewport(&mut cols[1], ctx, "split_right_scroll", &mut o2, false);
                                    self.scroll_offset_split = o2;
                                });
                            }
                        }
                    }
                }
            });
    }

    fn ensure_dir_ebooks_loaded(&mut self) {
        let key = (self.library_current_dir.clone(), self.library_include_subfolders);
        if self.dir_ebooks_cache_key.as_ref() == Some(&key) {
            return;
        }
        self.dir_ebooks_cache = list_ebooks_in_dir(&self.library_current_dir, self.library_include_subfolders);
        self.dir_ebooks_cache_key = Some(key);
    }

    fn select_library_dir(&mut self, dir: PathBuf) {
        if !dir.is_dir() {
            return;
        }
        self.library_current_dir = dir.clone();
        self.dir_ebooks_cache_key = None;
        // Expand ancestor chain so selected folder is visible in tree
        let mut cur = dir;
        self.expanded_dirs.insert(cur.clone());
        while let Some(parent) = cur.parent() {
            if parent.as_os_str().is_empty() {
                break;
            }
            self.expanded_dirs.insert(parent.to_path_buf());
            cur = parent.to_path_buf();
        }
        self.save_current_settings();
    }

    fn ui_library_view(&mut self, ui: &mut egui::Ui) {
        let lang = self.lang;
        self.ensure_dir_ebooks_loaded();

        let mut open_path: Option<PathBuf> = None;
        let mut remove_recent_path: Option<String> = None;
        let mut select_dir_req: Option<PathBuf> = None;
        let mut toggle_expand_req: Option<PathBuf> = None;
        let mut refresh_tree_req = false;

        // Warm off-white gallery background
        egui::Frame::none()
            .fill(Color32::from_rgb(253, 249, 245))
            .inner_margin(egui::Margin::symmetric(14.0, 12.0))
            .show(ui, |ui| {
                ui.set_min_size(ui.available_size());

                // Slim Top Library Header Bar
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(tr(lang, "Thư viện PDF Studio", "PDF Studio Library"))
                            .size(20.0)
                            .strong()
                            .color(ORANGE_DARK),
                    );
                    if self.gpu_acceleration {
                        egui::Frame::none()
                            .fill(Color32::from_rgb(236, 253, 245))
                            .stroke(Stroke::new(1.0_f32, Color32::from_rgb(52, 211, 153)))
                            .rounding(Rounding::same(10.0))
                            .inner_margin(egui::Margin::symmetric(8.0, 2.0))
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new(tr(lang, "GPU Tăng tốc", "GPU Accelerated"))
                                        .small()
                                        .strong()
                                        .color(Color32::from_rgb(5, 150, 105)),
                                );
                            });
                    }
                    ui.add_space(8.0);

                    if primary_orange_button(
                        ui,
                        ToolIcon::OpenFolder,
                        tr(lang, "Mở tệp...", "Open File..."),
                        108.0,
                        true,
                    )
                    .clicked()
                    {
                        if let Some(f) = rfd::FileDialog::new()
                            .set_title(tr(lang, "Chọn tệp PDF / EPUB / MOBI / DOCX", "Select PDF / EPUB / MOBI / DOCX"))
                            .add_filter("PDF / EPUB / MOBI / DOCX", &["pdf", "epub", "mobi", "prc", "azw", "docx"])
                            .pick_file()
                        {
                            open_path = Some(f);
                        }
                    }

                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new(tr(lang, "Chọn thư mục...", "Pick Folder..."))
                                    .strong()
                                    .color(ORANGE_DARK),
                            )
                            .fill(Color32::WHITE)
                            .stroke(Stroke::new(1.1_f32, ORANGE_BORDER))
                            .min_size(Vec2::new(124.0, 30.0)),
                        )
                        .clicked()
                    {
                        if let Some(folder) = rfd::FileDialog::new()
                            .set_title(tr(lang, "Chọn thư mục chứa ebook", "Select Ebook Folder"))
                            .pick_folder()
                        {
                            self.library.add_watched_folder(&folder, None, false);
                            self.library.save();
                            select_dir_req = Some(folder);
                        }
                    }

                    if ui
                        .add(
                            egui::Button::new(RichText::new(tr(lang, "↻ Làm mới", "↻ Refresh")).color(ORANGE_DARK))
                                .fill(ORANGE_SOFT)
                                .stroke(Stroke::new(1.0_f32, ORANGE_BORDER))
                                .min_size(Vec2::new(86.0, 30.0)),
                        )
                        .clicked()
                    {
                        refresh_tree_req = true;
                    }

                    if self.has_any_doc() {
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new(tr(lang, "Quay lại tài liệu đang đọc →", "Resume Reading →"))
                                        .strong()
                                        .color(Color32::WHITE),
                                )
                                .fill(Color32::from_rgb(37, 99, 235))
                                .min_size(Vec2::new(168.0, 30.0)),
                            )
                            .clicked()
                        {
                            self.show_library = false;
                        }
                    }
                });

                ui.add_space(10.0);

                // ================= EXACT 3-COLUMN PC LIBRARY LAYOUT =================
                // Left 1/5 (20%)  : Top 5 Recently Opened Books (vertical list with vertical scroll)
                // Middle 3/10 (30%): Expandable Directory Tree (both X & Y scroll!)
                // Right 5/10 (50%) : Ebooks inside the Currently Selected Folder (vertical list)
                let avail = ui.available_size();
                let total_h = (avail.y - 4.0).max(260.0);
                let total_w = avail.x.max(540.0);
                let (grid_rect, _) = ui.allocate_exact_size(Vec2::new(total_w, total_h), Sense::hover());

                let gap = 10.0_f32;
                let usable_w = (grid_rect.width() - gap * 2.0).max(480.0);
                let col1_w = (usable_w * 0.20).floor(); // exact 1/5 = 20%
                let col2_w = (usable_w * 0.30).floor(); // exact 3/10 = 30%
                let col3_w = (usable_w - col1_w - col2_w).max(200.0); // remaining 5/10 = 50%

                let col1_rect = Rect::from_min_size(grid_rect.min, Vec2::new(col1_w, grid_rect.height()));
                let col2_rect = Rect::from_min_size(
                    Pos2::new(col1_rect.max.x + gap, grid_rect.min.y),
                    Vec2::new(col2_w, grid_rect.height()),
                );
                let col3_rect = Rect::from_min_size(
                    Pos2::new(col2_rect.max.x + gap, grid_rect.min.y),
                    Vec2::new(col3_w, grid_rect.height()),
                );

                // Strictly take at most 5 most recently opened books for Column 1
                let recents: Vec<LibraryItem> = self.library.recent_items().into_iter().take(5).collect();
                let current_dir_clone = self.library_current_dir.clone();
                let pinned_folders: Vec<PathBuf> = self
                    .library
                    .watched_folders
                    .iter()
                    .map(|wf| PathBuf::from(&wf.folder_path))
                    .filter(|p| p.is_dir())
                    .collect();

                let card_stroke = Stroke::new(1.0_f32, Color32::from_rgb(238, 224, 210));
                for r in [col1_rect, col2_rect, col3_rect] {
                    ui.painter().rect_filled(r, Rounding::same(10.0), Color32::WHITE);
                    ui.painter().rect_stroke(r, Rounding::same(10.0), card_stroke);
                }

                // ---------- COLUMN 1 (1/5 = 20%): TOP 5 RECENTLY OPENED BOOKS ----------
                let inner1 = col1_rect.shrink(10.0);
                ui.allocate_new_ui(
                    egui::UiBuilder::new()
                        .max_rect(inner1)
                        .layout(egui::Layout::top_down(egui::Align::LEFT)),
                    |ui| {
                        ui.set_clip_rect(inner1);
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(tr(lang, "Mở gần nhất", "Recently Opened"))
                                    .size(14.5)
                                    .strong()
                                    .color(ORANGE_DARK),
                            );
                            ui.label(RichText::new(format!("({}/5)", recents.len())).small().color(INK_MUTED));
                        });
                        ui.separator();

                        egui::ScrollArea::vertical()
                            .id_salt("lib_col1_recent_scroll")
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                if recents.is_empty() {
                                    ui.add_space(12.0);
                                    ui.label(
                                        RichText::new(tr(
                                            lang,
                                            "Chưa có sách mở gần đây.",
                                            "No recently opened books yet.",
                                        ))
                                        .small()
                                        .color(INK_MUTED),
                                    );
                                } else {
                                    let row_w = (ui.available_width() - 6.0).max(110.0);
                                    for item in &recents {
                                        let key = item.path.to_ascii_lowercase();
                                        let cover_tex = self.cover_textures.get(&key);
                                        if cover_tex.is_none() {
                                            self.cover_pool.request(Path::new(&item.path), item.kind);
                                        }
                                        let (clicked, removed) =
                                            draw_recent_book_row(ui, item, cover_tex, lang, row_w);
                                        if clicked {
                                            open_path = Some(PathBuf::from(&item.path));
                                        }
                                        if removed {
                                            remove_recent_path = Some(item.path.clone());
                                        }
                                        ui.add_space(6.0);
                                    }
                                }
                            });
                    },
                );

                // ---------- COLUMN 2 (3/10 = 30%): SCROLLABLE DIRECTORY TREE ----------
                let inner2 = col2_rect.shrink(10.0);
                ui.allocate_new_ui(
                    egui::UiBuilder::new()
                        .max_rect(inner2)
                        .layout(egui::Layout::top_down(egui::Align::LEFT)),
                    |ui| {
                        ui.set_clip_rect(inner2);
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(tr(lang, "Cây thư mục", "Directory Tree"))
                                    .size(14.5)
                                    .strong()
                                    .color(ORANGE_DARK),
                            );
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if let Some(parent) = current_dir_clone.parent() {
                                    if !parent.as_os_str().is_empty()
                                        && ui
                                            .small_button("⬆")
                                            .on_hover_text(tr(lang, "Lên thư mục cha", "Go to parent folder"))
                                            .clicked()
                                    {
                                        select_dir_req = Some(parent.to_path_buf());
                                    }
                                }
                            });
                        });
                        ui.separator();

                        // Scroll BOTH vertically and horizontally when directory tree doesn't fit!
                        egui::ScrollArea::both()
                            .id_salt("lib_col2_tree_scroll")
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new(tr(lang, "TRUY CẬP NHANH", "QUICK ACCESS"))
                                        .size(10.5)
                                        .strong()
                                        .color(INK_MUTED),
                                );
                                ui.add_space(2.0);
                                for (lbl, qpath) in list_quick_folders(lang) {
                                    render_dir_tree_node(
                                        ui,
                                        &qpath,
                                        Some(&lbl),
                                        0,
                                        &current_dir_clone,
                                        &self.expanded_dirs,
                                        &mut self.dir_tree_cache,
                                        &mut select_dir_req,
                                        &mut toggle_expand_req,
                                    );
                                }
                                for pdir in &pinned_folders {
                                    let lbl = pdir
                                        .file_name()
                                        .and_then(|n| n.to_str())
                                        .unwrap_or("Folder")
                                        .to_string();
                                    render_dir_tree_node(
                                        ui,
                                        pdir,
                                        Some(&format!("★ {}", lbl)),
                                        0,
                                        &current_dir_clone,
                                        &self.expanded_dirs,
                                        &mut self.dir_tree_cache,
                                        &mut select_dir_req,
                                        &mut toggle_expand_req,
                                    );
                                }

                                ui.add_space(8.0);
                                ui.label(
                                    RichText::new(tr(lang, "Ổ ĐĨA TRÊN MÁY", "THIS PC / DRIVES"))
                                        .size(10.5)
                                        .strong()
                                        .color(INK_MUTED),
                                );
                                ui.add_space(2.0);
                                for drive in list_windows_drives() {
                                    let drv_lbl = drive.to_string_lossy().to_string();
                                    render_dir_tree_node(
                                        ui,
                                        &drive,
                                        Some(&drv_lbl),
                                        0,
                                        &current_dir_clone,
                                        &self.expanded_dirs,
                                        &mut self.dir_tree_cache,
                                        &mut select_dir_req,
                                        &mut toggle_expand_req,
                                    );
                                }
                            });
                    },
                );

                // ---------- COLUMN 3 (REMAINING 5/10 = 50%): EBOOKS IN CURRENT FOLDER ----------
                let inner3 = col3_rect.shrink(12.0);
                ui.allocate_new_ui(
                    egui::UiBuilder::new()
                        .max_rect(inner3)
                        .layout(egui::Layout::top_down(egui::Align::LEFT)),
                    |ui| {
                        ui.set_clip_rect(inner3);
                        let needle = self.library_search.trim().to_lowercase();
                        let filtered: Vec<DirEbookEntry> = self
                            .dir_ebooks_cache
                            .iter()
                            .filter(|e| {
                                needle.is_empty() || e.file_name.to_lowercase().contains(&needle)
                            })
                            .cloned()
                            .collect();

                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(format!(
                                    "{} ({})",
                                    tr(lang, "Ebook trong thư mục hiện hành", "Ebooks in Current Folder"),
                                    filtered.len()
                                ))
                                .size(14.5)
                                .strong()
                                .color(ORANGE_DARK),
                            );
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                ui.add(
                                    egui::TextEdit::singleline(&mut self.library_search)
                                        .desired_width(160.0)
                                        .hint_text(tr(lang, "Tìm tên ebook...", "Filter ebooks...")),
                                );
                                if ui
                                    .checkbox(
                                        &mut self.library_include_subfolders,
                                        RichText::new(tr(lang, "Gồm thư mục con", "Include subfolders")).small(),
                                    )
                                    .changed()
                                {
                                    self.dir_ebooks_cache_key = None;
                                }
                            });
                        });

                        ui.add(
                            egui::Label::new(
                                RichText::new(format!("📂 {}", current_dir_clone.display()))
                                    .small()
                                    .color(INK_MUTED),
                            )
                            .truncate(),
                        );
                        ui.separator();

                        egui::ScrollArea::vertical()
                            .id_salt("lib_col3_ebooks_scroll")
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                if filtered.is_empty() {
                                    ui.add_space(28.0);
                                    ui.vertical_centered(|ui| {
                                        ui.label(
                                            RichText::new(tr(
                                                lang,
                                                "Không có tệp ebook (.pdf, .epub, .mobi, .docx) nào trong thư mục này.",
                                                "No ebooks (.pdf, .epub, .mobi, .docx) found in this folder.",
                                            ))
                                            .size(14.0)
                                            .strong()
                                            .color(ORANGE_DARK),
                                        );
                                        ui.add_space(6.0);
                                        ui.label(
                                            RichText::new(tr(
                                                lang,
                                                "Chọn thư mục khác ở Cây thư mục bên trái hoặc tích 'Gồm thư mục con'.",
                                                "Select another folder in the Directory Tree or enable 'Include subfolders'.",
                                            ))
                                            .small()
                                            .color(INK_MUTED),
                                        );
                                    });
                                } else {
                                    let row_w = (ui.available_width() - 6.0).max(160.0);
                                    for entry in &filtered {
                                        let key = entry.path.to_string_lossy().to_ascii_lowercase();
                                        let cover_tex = self.cover_textures.get(&key);
                                        if cover_tex.is_none() {
                                            self.cover_pool.request(&entry.path, entry.kind);
                                        }
                                        if draw_folder_ebook_row(ui, entry, cover_tex, row_w) {
                                            open_path = Some(entry.path.clone());
                                        }
                                        ui.add_space(5.0);
                                    }
                                }
                            });
                    },
                );
            });

        // Apply deferred actions cleanly
        if refresh_tree_req {
            self.dir_tree_cache.clear();
            self.dir_ebooks_cache_key = None;
        }
        if let Some(dir) = toggle_expand_req {
            if !self.expanded_dirs.remove(&dir) {
                self.expanded_dirs.insert(dir);
            }
        }
        if let Some(dir) = select_dir_req {
            self.select_library_dir(dir);
        }
        if let Some(p) = open_path {
            if p.exists() {
                if let Some(parent) = p.parent() {
                    if parent.is_dir() {
                        self.select_library_dir(parent.to_path_buf());
                    }
                }
                self.load_document(p);
            } else {
                self.last_error = Some(
                    self.t(
                        "Không tìm thấy tệp trên ổ đĩa (có thể đã bị di chuyển hoặc xóa).",
                        "File not found on disk.",
                    )
                    .into(),
                );
            }
        }
        if let Some(rem) = remove_recent_path {
            self.library.remove_item(&rem);
            self.library.save();
        }
    }

    fn ui_ebook_view(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let (paper_bg, text_fg, heading_fg) = match self.visual_mode {
            VisualMode::DarkNight => (
                Color32::from_rgb(26, 28, 32),
                Color32::from_rgb(230, 232, 236),
                Color32::from_rgb(251, 146, 60),
            ),
            VisualMode::Sepia => (
                Color32::from_rgb(250, 240, 218),
                Color32::from_rgb(66, 48, 28),
                Color32::from_rgb(194, 65, 12),
            ),
            VisualMode::EyeCareGreen => (
                Color32::from_rgb(206, 234, 212),
                Color32::from_rgb(28, 50, 34),
                Color32::from_rgb(21, 128, 61),
            ),
            VisualMode::HighContrast => (
                Color32::from_rgb(14, 14, 16),
                Color32::from_rgb(255, 224, 102),
                Color32::from_rgb(255, 160, 40),
            ),
            VisualMode::Normal => (Color32::WHITE, INK_DARK, ORANGE_DARK),
        };

        let lang = self.lang;
        let fmt_label = self
            .ebook_doc
            .as_ref()
            .map(|d| d.format.label())
            .unwrap_or("DOC");
        let doc_title = self
            .ebook_doc
            .as_ref()
            .map(|d| d.title.clone())
            .unwrap_or_default();
        let total_pages = self.ebook_pages.len().max(1);
        let cur_idx = self.ebook_page_idx.min(total_pages - 1);

        let mut font_delta: f32 = 0.0;
        let mut slider_val = self.ebook_font_size;
        let mut go_prev = false;
        let mut go_next = false;
        let mut toggle_scroll_mode = false;
        let mut toggle_tts = false;
        let mut ebook_voice_changed = false;
        let is_speaking_now = self.tts.is_speaking();

        // Clean orange reader control strip for EPUB / MOBI / DOCX
        egui::Frame::none()
            .fill(Color32::from_rgb(255, 247, 237))
            .stroke(Stroke::new(1.0_f32, ORANGE_BORDER))
            .inner_margin(egui::Margin::symmetric(14.0, 6.0))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    egui::Frame::none()
                        .fill(ORANGE_PRIMARY)
                        .rounding(Rounding::same(4.0))
                        .inner_margin(egui::Margin::symmetric(6.0, 2.0))
                        .show(ui, |ui| {
                            ui.label(RichText::new(fmt_label).small().strong().color(Color32::WHITE));
                        });
                    ui.label(RichText::new(&doc_title).strong().color(ORANGE_DARK));
                    ui.separator();

                    // Font size controls: A- / live px / A+ / slider
                    ui.label(RichText::new(tr(lang, "Cỡ chữ:", "Font size:")).small());
                    if ui
                        .add(
                            egui::Button::new(RichText::new("A−").strong().color(ORANGE_DARK))
                                .fill(Color32::WHITE)
                                .stroke(Stroke::new(1.0_f32, ORANGE_BORDER)),
                        )
                        .on_hover_text(tr(lang, "Giảm cỡ chữ (Ctrl+-)", "Decrease font size (Ctrl+-)"))
                        .clicked()
                    {
                        font_delta = -2.0;
                    }
                    ui.label(RichText::new(format!("{:.0} px", self.ebook_font_size)).strong().color(ORANGE_PRIMARY));
                    if ui
                        .add(
                            egui::Button::new(RichText::new("A+").strong().color(ORANGE_DARK))
                                .fill(Color32::WHITE)
                                .stroke(Stroke::new(1.0_f32, ORANGE_BORDER)),
                        )
                        .on_hover_text(tr(lang, "Tăng cỡ chữ (Ctrl++)", "Increase font size (Ctrl++)"))
                        .clicked()
                    {
                        font_delta = 2.0;
                    }
                    ui.add(egui::Slider::new(&mut slider_val, 12.0..=36.0).show_value(false));

                    ui.separator();

                    // Continuous Scroll vs Single Page toggle
                    let mode_label = if self.ebook_continuous_scroll {
                        tr(lang, "Cuộn liên tục", "Continuous Scroll")
                    } else {
                        tr(lang, "Từng trang", "Single Page")
                    };
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new(mode_label)
                                    .small()
                                    .strong()
                                    .color(if self.ebook_continuous_scroll { Color32::WHITE } else { ORANGE_DARK }),
                            )
                            .fill(if self.ebook_continuous_scroll { ORANGE_PRIMARY } else { Color32::WHITE })
                            .stroke(Stroke::new(1.0_f32, ORANGE_BORDER)),
                        )
                        .on_hover_text(tr(
                            lang,
                            "Chuyển giữa Cuộn trang liên tục và Xem từng trang",
                            "Toggle between Continuous Scroll and Single Page",
                        ))
                        .clicked()
                    {
                        toggle_scroll_mode = true;
                    }

                    // Compact Voice Selector right on E-Book control bar
                    let cur_vp = self.tts.voice_profile;
                    let vp_short = match (lang, cur_vp) {
                        (UiLang::Vi, TtsVoiceProfile::MaleNorth) => "Nam Bắc",
                        (UiLang::Vi, TtsVoiceProfile::MaleSouth) => "Nam Nam",
                        (UiLang::Vi, TtsVoiceProfile::FemaleNorth) => "Nữ Bắc",
                        (UiLang::Vi, TtsVoiceProfile::FemaleSouth) => "Nữ Nam",
                        (UiLang::En, TtsVoiceProfile::MaleNorth) => "Male N",
                        (UiLang::En, TtsVoiceProfile::MaleSouth) => "Male S",
                        (UiLang::En, TtsVoiceProfile::FemaleNorth) => "Female N",
                        (UiLang::En, TtsVoiceProfile::FemaleSouth) => "Female S",
                    };
                    egui::ComboBox::from_id_salt("ebook_voice_combo")
                        .selected_text(vp_short)
                        .width(84.0)
                        .show_ui(ui, |ui| {
                            for vp in TtsVoiceProfile::all() {
                                if ui.selectable_value(&mut self.tts.voice_profile, vp, voice_profile_label(lang, vp)).changed() {
                                    ebook_voice_changed = true;
                                }
                            }
                        });

                    // 1-click Read Aloud button (reads continuously to end in Continuous Scroll mode!)
                    let tts_btn_lbl = if is_speaking_now {
                        tr(lang, "Dừng đọc", "Stop")
                    } else if self.ebook_continuous_scroll {
                        tr(lang, "Đọc liên tục", "Read All")
                    } else {
                        tr(lang, "Đọc trang", "Read Page")
                    };
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new(tts_btn_lbl)
                                    .small()
                                    .strong()
                                    .color(if is_speaking_now { Color32::WHITE } else { ORANGE_DARK }),
                            )
                            .fill(if is_speaking_now { Color32::from_rgb(220, 38, 38) } else { Color32::WHITE })
                            .stroke(Stroke::new(1.0_f32, ORANGE_BORDER)),
                        )
                        .on_hover_text(tr(
                            lang,
                            "Ở chế độ cuộn liên tục sẽ tự động đọc liên tục đến hết tài liệu",
                            "In Continuous Scroll mode, reads continuously all the way to the end",
                        ))
                        .clicked()
                    {
                        toggle_tts = true;
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add_enabled(
                                cur_idx + 1 < total_pages,
                                egui::Button::new(tr(lang, "Trang sau →", "Next →")),
                            )
                            .clicked()
                        {
                            go_next = true;
                        }
                        ui.label(
                            RichText::new(format!(
                                "{} {} / {}",
                                tr(lang, "Trang", "Page"),
                                cur_idx + 1,
                                total_pages
                            ))
                            .strong()
                            .color(INK_DARK),
                        );
                        if ui
                            .add_enabled(cur_idx > 0, egui::Button::new(tr(lang, "← Trang trước", "← Prev")))
                            .clicked()
                        {
                            go_prev = true;
                        }
                    });
                });
            });

        if toggle_scroll_mode {
            self.ebook_continuous_scroll = !self.ebook_continuous_scroll;
            self.ebook_pending_scroll_to_page = Some(self.ebook_page_idx);
        }
        if ebook_voice_changed {
            self.save_current_settings();
            self.restart_tts_if_speaking();
        }
        if toggle_tts {
            if is_speaking_now {
                self.tts.stop();
                self.status_text = self.t("Đã dừng đọc to.", "Stopped reading aloud.").into();
            } else {
                self.speak_current_page(self.ebook_continuous_scroll);
            }
        }
        if font_delta.abs() > 0.1 {
            self.set_ebook_font_size(self.ebook_font_size + font_delta);
        } else if (slider_val - self.ebook_font_size).abs() >= 0.8 {
            self.set_ebook_font_size(slider_val);
        }
        if go_prev && cur_idx > 0 {
            self.jump_to_page(cur_idx - 1);
        }
        if go_next && cur_idx + 1 < total_pages {
            self.jump_to_page(cur_idx + 1);
        }

        let font_sz = self.ebook_font_size;
        let total = self.ebook_pages.len();
        let active_idx = self.ebook_page_idx.min(total.saturating_sub(1));
        let continuous = self.ebook_continuous_scroll;

        // AutoScroll support in Continuous Ebook mode
        if continuous && self.auto_scroll {
            let dt = ctx.input(|i| i.stable_dt).min(0.05);
            let dir = if self.auto_scroll_up { -1.0 } else { 1.0 };
            self.ebook_scroll_offset.y = (self.ebook_scroll_offset.y + dir * self.auto_scroll_speed * dt).max(0.0);
            ctx.request_repaint();
        }

        // Hand-Pan drag scrolling (left drag in HandPan mode or middle mouse drag anywhere)
        let pointer_in_area = ui.rect_contains_pointer(ui.available_rect_before_wrap());
        let is_drag_pan = pointer_in_area
            && ((self.tool_mode == CanvasTool::HandPan && ctx.input(|i| i.pointer.primary_down()))
                || ctx.input(|i| i.pointer.middle_down()));
        if is_drag_pan {
            let delta = ctx.input(|i| i.pointer.delta());
            if delta.y.abs() > 0.01 {
                self.ebook_scroll_offset.y = (self.ebook_scroll_offset.y - delta.y).max(0.0);
                ctx.set_cursor_icon(CursorIcon::Grabbing);
            }
        }

        let pending_jump = self.ebook_pending_scroll_to_page.take();
        if self.ebook_page_heights.len() != total {
            self.ebook_page_heights = Self::estimate_ebook_heights(&self.ebook_pages, font_sz);
        }

        // Pre-compute cumulative Y offsets for instant virtualized scrolling of even 500+ pages!
        let mut page_y_offsets: Vec<f32> = Vec::with_capacity(total);
        let mut y_acc = 16.0_f32;
        for h in &self.ebook_page_heights {
            page_y_offsets.push(y_acc);
            y_acc += *h + 18.0;
        }
        if continuous {
            if let Some(target_idx) = pending_jump {
                if let Some(&ty) = page_y_offsets.get(target_idx) {
                    self.ebook_scroll_offset.y = (ty - 12.0).max(0.0);
                }
            }
        }

        let mut scroll_area = egui::ScrollArea::vertical()
            .id_salt(if continuous { "ebook_continuous_scroll" } else { "ebook_single_scroll" })
            .auto_shrink([false, false]);
        if continuous {
            scroll_area = scroll_area.scroll_offset(self.ebook_scroll_offset);
        }
        // Disable vertical wheel scrolling while Ctrl is held so Ctrl+Wheel smoothly resizes font
        if ctx.input(|i| i.modifiers.ctrl) {
            scroll_area = scroll_area.enable_scrolling(false);
        }

        let mut best_visible_page: Option<(usize, f32)> = None;
        let mut updated_heights: Vec<(usize, f32)> = Vec::new();

        let scroll_out = scroll_area.show_viewport(ui, |ui, viewport| {
            let vp_center_y = viewport.center().y;
            if !continuous {
                ui.add_space(16.0);
                if let Some(page) = self.ebook_pages.get(active_idx) {
                    ui.vertical_centered(|ui| {
                        egui::Frame::none()
                            .fill(paper_bg)
                            .stroke(Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(0, 0, 0, 40)))
                            .rounding(Rounding::same(8.0))
                            .inner_margin(egui::Margin::symmetric(38.0, 28.0))
                            .show(ui, |ui| {
                                ui.set_max_width(780.0);
                                ui.set_min_height(560.0);
                                ui.with_layout(egui::Layout::top_down(egui::Align::LEFT), |ui| {
                                    if !page.chapter_title.trim().is_empty() {
                                        ui.label(
                                            RichText::new(&page.chapter_title)
                                                .size((font_sz + 4.0).min(40.0))
                                                .strong()
                                                .color(heading_fg),
                                        );
                                        ui.add_space(8.0);
                                        ui.separator();
                                        ui.add_space(10.0);
                                    }
                                    for para in &page.paragraphs {
                                        ui.label(RichText::new(para).size(font_sz).color(text_fg));
                                        ui.add_space((font_sz * 0.55).clamp(8.0, 20.0));
                                    }
                                });
                            });
                    });
                }
                ui.add_space(24.0);
                return;
            }

            // Virtualized Continuous Scroll: ONLY render pages inside [viewport.min.y - 800, viewport.max.y + 800]
            let vis_top = viewport.min.y - 800.0;
            let vis_bot = viewport.max.y + 800.0;

            let mut first_vis = 0usize;
            while first_vis < total && page_y_offsets[first_vis] + self.ebook_page_heights[first_vis] < vis_top {
                first_vis += 1;
            }
            let mut last_vis = first_vis;
            while last_vis < total && page_y_offsets[last_vis] <= vis_bot {
                last_vis += 1;
            }

            // Top spacer for skipped above-viewport pages
            let top_space = if first_vis < total { page_y_offsets[first_vis] } else { y_acc };
            ui.add_space(top_space);

            for p_idx in first_vis..last_vis {
                let page = &self.ebook_pages[p_idx];
                let prev_title = if p_idx > 0 {
                    self.ebook_pages[p_idx - 1].chapter_title.as_str()
                } else {
                    ""
                };
                let show_chapter_header = !page.chapter_title.trim().is_empty() && page.chapter_title != prev_title;
                let is_curr = p_idx == active_idx;
                let border_stroke = if is_curr {
                    Stroke::new(1.5_f32, ORANGE_PRIMARY)
                } else {
                    Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(0, 0, 0, 40))
                };

                let sheet_resp = ui.vertical_centered(|ui| {
                    egui::Frame::none()
                        .fill(paper_bg)
                        .stroke(border_stroke)
                        .rounding(Rounding::same(8.0))
                        .inner_margin(egui::Margin::symmetric(38.0, 28.0))
                        .show(ui, |ui| {
                            ui.set_max_width(780.0);
                            ui.with_layout(egui::Layout::top_down(egui::Align::LEFT), |ui| {
                                if show_chapter_header {
                                    ui.label(
                                        RichText::new(&page.chapter_title)
                                            .size((font_sz + 4.0).min(40.0))
                                            .strong()
                                            .color(heading_fg),
                                    );
                                    ui.add_space(8.0);
                                    ui.separator();
                                    ui.add_space(10.0);
                                }
                                for para in &page.paragraphs {
                                    ui.label(RichText::new(para).size(font_sz).color(text_fg));
                                    ui.add_space((font_sz * 0.55).clamp(8.0, 20.0));
                                }
                                ui.add_space(6.0);
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    ui.label(
                                        RichText::new(format!(
                                            "— {} {} / {} —",
                                            tr(lang, "Trang", "Page"),
                                            p_idx + 1,
                                            total
                                        ))
                                        .small()
                                        .color(INK_MUTED),
                                    );
                                });
                            });
                        })
                        .response
                });

                let actual_h = sheet_resp.inner.rect.height();
                if (actual_h - self.ebook_page_heights[p_idx]).abs() > 4.0 {
                    updated_heights.push((p_idx, actual_h));
                }

                let page_mid_y = page_y_offsets[p_idx] + actual_h * 0.5;
                let dist = (page_mid_y - vp_center_y).abs();
                if best_visible_page.map(|(_, d)| dist < d).unwrap_or(true) {
                    best_visible_page = Some((p_idx, dist));
                }

                ui.add_space(18.0);
            }

            // Bottom spacer for skipped below-viewport pages
            if last_vis < total {
                let rendered_end = page_y_offsets[last_vis];
                let bottom_space = (y_acc - rendered_end).max(0.0);
                ui.add_space(bottom_space);
            }
            ui.add_space(24.0);
        });

        for (idx, h) in updated_heights {
            if let Some(slot) = self.ebook_page_heights.get_mut(idx) {
                *slot = h;
            }
        }

        if continuous {
            if !self.auto_scroll && !is_drag_pan {
                self.ebook_scroll_offset = scroll_out.state.offset;
            }
            if pending_jump.is_none() {
                if let Some((vis_idx, _)) = best_visible_page {
                    if vis_idx != self.ebook_page_idx {
                        self.ebook_page_idx = vis_idx;
                        self.current_page = vis_idx;
                        self.page_jump_text = (vis_idx + 1).to_string();
                        if let Some(ref doc) = self.ebook_doc {
                            self.library.update_progress(&doc.path, vis_idx, total);
                        }
                    }
                }
            }
        }
    }

    fn ui_top_ruler(&self, ui: &mut egui::Ui) {
        let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 20.0), Sense::hover());
        ui.painter().rect_filled(rect, Rounding::ZERO, Color32::from_rgb(245, 240, 235));
        let step_px = (BASE_DPI * self.zoom) / 2.54;
        let mut x = rect.min.x + 20.0;
        let mut cm = 0;
        while x < rect.max.x && step_px > 6.0 {
            ui.painter().line_segment([Pos2::new(x, rect.max.y - 10.0), Pos2::new(x, rect.max.y)], Stroke::new(1.0_f32, INK_MUTED));
            ui.painter().text(Pos2::new(x + 2.0, rect.min.y + 2.0), egui::Align2::LEFT_TOP, format!("{}", cm), egui::FontId::proportional(9.5), INK_MUTED);
            x += step_px;
            cm += 1;
        }
    }

    fn ui_reflow_view(&mut self, ui: &mut egui::Ui) {
        let (paper_bg, text_fg) = match self.visual_mode {
            VisualMode::DarkNight => (Color32::from_rgb(28, 30, 34), Color32::from_rgb(230, 232, 236)),
            VisualMode::Sepia => (Color32::from_rgb(250, 240, 218), Color32::from_rgb(66, 48, 28)),
            VisualMode::EyeCareGreen => (Color32::from_rgb(206, 234, 212), Color32::from_rgb(30, 52, 36)),
            VisualMode::HighContrast => (Color32::from_rgb(16, 16, 18), Color32::from_rgb(255, 214, 102)),
            VisualMode::Normal => (Color32::WHITE, INK_DARK),
        };

        egui::Frame::none()
            .fill(Color32::from_rgb(255, 247, 237))
            .inner_margin(egui::Margin::symmetric(14.0, 6.0))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(self.t("Chế độ Reflow", "Reflow Mode")).strong().color(ORANGE_DARK));
                    ui.separator();
                    ui.label(self.t("Cỡ chữ:", "Font size:"));
                    ui.add(egui::Slider::new(&mut self.reflow_font_size, 12.0..=28.0).suffix(" px"));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button(self.t("Quay lại PDF", "Back to PDF")).clicked() {
                            self.display_mode = ContentDisplayMode::PdfCanvas;
                        }
                    });
                });
            });

        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.vertical_centered(|ui| {
                egui::Frame::none()
                    .fill(paper_bg)
                    .rounding(Rounding::same(6.0))
                    .inner_margin(egui::Margin::same(26.0))
                    .show(ui, |ui| {
                        ui.set_max_width(760.0);
                        let ordered = self.ordered_pages();
                        let pg_lbl = self.t("Trang", "Page");
                        if let Some(ref pages) = self.cached_text_pages {
                            for p_idx in ordered {
                                ui.label(RichText::new(format!("— {} {} —", pg_lbl, p_idx + 1)).small().strong().color(ORANGE_PRIMARY));
                                ui.add_space(4.0);
                                let body = pages.get(p_idx).map(|s| s.as_str()).unwrap_or("");
                                if !body.trim().is_empty() {
                                    ui.label(RichText::new(body).size(self.reflow_font_size).color(text_fg));
                                }
                                ui.add_space(16.0);
                            }
                        }
                    });
            });
        });
    }

    fn ui_text_viewer(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let lang = self.lang;
        egui::Frame::none()
            .fill(Color32::from_rgb(255, 247, 237))
            .inner_margin(egui::Margin::symmetric(14.0, 6.0))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Text Viewer").strong().color(ORANGE_DARK));
                    ui.separator();
                    ui.checkbox(&mut self.text_viewer_all_pages, tr(lang, "Toàn bộ tệp", "All Pages"));
                    ui.label(tr(lang, "Tìm:", "Find:"));
                    ui.add(egui::TextEdit::singleline(&mut self.text_viewer_search).desired_width(160.0));
                    if ui.button(self.t("Sao chép", "Copy All")).clicked() {
                        if let Some(ref pages) = self.cached_text_pages {
                            let content = if self.text_viewer_all_pages {
                                pages.join("\n\n")
                            } else {
                                pages.get(self.current_page).cloned().unwrap_or_default()
                            };
                            ctx.copy_text(content);
                            self.status_text = self.t("Đã sao chép văn bản.", "Copied text to clipboard.").into();
                        }
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button(self.t("Quay lại PDF", "Back to PDF")).clicked() {
                            self.display_mode = ContentDisplayMode::PdfCanvas;
                        }
                    });
                });
            });

        let mut display_txt = String::new();
        if let Some(ref pages) = self.cached_text_pages {
            if self.text_viewer_all_pages {
                for (i, t) in pages.iter().enumerate() {
                    display_txt.push_str(&format!("=== PAGE {} ===\n{}\n\n", i + 1, t));
                }
            } else {
                display_txt = pages.get(self.current_page).cloned().unwrap_or_default();
            }
        }
        if !self.text_viewer_search.trim().is_empty() {
            let needle = self.text_viewer_search.to_lowercase();
            let filtered: Vec<&str> = display_txt.lines().filter(|l| l.to_lowercase().contains(&needle)).collect();
            display_txt = filtered.join("\n");
        }

        egui::Frame::none()
            .fill(Color32::WHITE)
            .inner_margin(egui::Margin::same(14.0))
            .show(ui, |ui| {
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    ui.add(egui::TextEdit::multiline(&mut display_txt).font(egui::TextStyle::Monospace).desired_width(f32::INFINITY).desired_rows(32));
                });
            });
    }

    fn render_pdf_viewport(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        scroll_id: &str,
        scroll_offset: &mut Vec2,
        is_primary: bool,
    ) {
        let rows = self.build_layout_rows();
        if rows.is_empty() {
            return;
        }

        let mut row_heights: Vec<f32> = Vec::with_capacity(rows.len());
        let mut row_widths: Vec<f32> = Vec::with_capacity(rows.len());
        let mut row_y_offsets: Vec<f32> = Vec::with_capacity(rows.len());
        let mut y_acc = PAGE_GAP_PX;

        for row in &rows {
            let mut rw = 0.0_f32;
            let mut rh = 0.0_f32;
            for (k, &p_idx) in row.iter().enumerate() {
                let sz = self.page_display_size(p_idx);
                if k > 0 { rw += PAGE_GAP_PX; }
                rw += sz.x;
                rh = rh.max(sz.y);
            }
            row_y_offsets.push(y_acc);
            row_widths.push(rw);
            row_heights.push(rh);
            y_acc += rh + PAGE_GAP_PX;
        }
        let total_content_h = y_acc;

        if is_primary && self.auto_scroll {
            let dt = ctx.input(|i| i.stable_dt).min(0.05);
            let dir = if self.auto_scroll_up { -1.0 } else { 1.0 };
            scroll_offset.y = (scroll_offset.y + dir * self.auto_scroll_speed * dt)
                .clamp(0.0, (total_content_h - 100.0).max(0.0));
            ctx.request_repaint();
        }

        if is_primary {
            if let Some(target_idx) = self.pending_scroll_to_page.take() {
                if let Some((r_idx, _)) = rows.iter().enumerate().find(|(_, r)| r.contains(&target_idx)) {
                    scroll_offset.y = (row_y_offsets[r_idx] - PAGE_GAP_PX).max(0.0);
                }
            }
        }

        let mut scroll_area = egui::ScrollArea::both()
            .id_salt(scroll_id)
            .auto_shrink([false, false])
            .scroll_offset(*scroll_offset);
        if ctx.input(|i| i.modifiers.ctrl) {
            scroll_area = scroll_area.enable_scrolling(false);
        }

        let mut loupe_target: Option<(Pos2, TextureHandle, Rect)> = None;
        let mut guide_y_opt: Option<(f32, Rect)> = None;

        let output = scroll_area.show_viewport(ui, |ui, viewport| {
            let max_row_w = row_widths.iter().copied().fold(0.0_f32, f32::max);
            let content_w = (max_row_w + 40.0).max(viewport.width());

            let (canvas_rect, canvas_resp) = ui.allocate_exact_size(
                Vec2::new(content_w, total_content_h.max(viewport.height())),
                Sense::click_and_drag(),
            );

            let is_middle_drag = ui.input(|i| i.pointer.middle_down());
            let allow_pan = self.tool_mode == CanvasTool::HandPan || is_middle_drag;
            if allow_pan {
                if canvas_resp.dragged() {
                    ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
                    let delta = canvas_resp.drag_delta();
                    scroll_offset.x = (scroll_offset.x - delta.x).max(0.0);
                    scroll_offset.y = (scroll_offset.y - delta.y).max(0.0);
                } else if canvas_resp.hovered() {
                    ui.ctx().set_cursor_icon(CursorIcon::Grab);
                }
            } else if canvas_resp.hovered() {
                ui.ctx().set_cursor_icon(match self.tool_mode {
                    CanvasTool::SelectText => CursorIcon::Text,
                    CanvasTool::CropFormula => CursorIcon::Crosshair,
                    CanvasTool::HandPan => CursorIcon::Grab,
                });
            }

            let pointer_pos = ui.input(|i| i.pointer.hover_pos());
            if self.reading_guide_enabled {
                if let Some(ppos) = pointer_pos {
                    if canvas_rect.contains(ppos) {
                        guide_y_opt = Some((ppos.y, canvas_rect));
                    }
                }
            }

            let view_center_y = viewport.center().y;
            let mut best_page = self.current_page;
            let mut best_dist = f32::INFINITY;

            // In SinglePage / Facing (single-row fit), center vertically if shorter than viewport
            let extra_top_pad = if rows.len() == 1 && total_content_h < viewport.height() {
                (viewport.height() - total_content_h) * 0.5
            } else {
                0.0
            };

            for (r_idx, row) in rows.iter().enumerate() {
                let ry = row_y_offsets[r_idx] + extra_top_pad;
                let rh = row_heights[r_idx];
                let rw = row_widths[r_idx];

                let dist = (ry + rh * 0.5 - view_center_y).abs();
                if dist < best_dist {
                    best_dist = dist;
                    best_page = row[0];
                }

                let visible_with_margin = ry + rh >= viewport.min.y - 600.0 && ry <= viewport.max.y + 600.0;
                if !visible_with_margin {
                    continue;
                }

                let mut x_cursor = ((content_w - rw) * 0.5).max(18.0);
                for &page_idx in row {
                    let sz = self.page_display_size(page_idx);
                    let page_rect = Rect::from_min_size(
                        Pos2::new(canvas_rect.min.x + x_cursor, canvas_rect.min.y + ry + (rh - sz.y) * 0.5),
                        sz,
                    );
                    x_cursor += sz.x + PAGE_GAP_PX;

                    ui.painter().rect_filled(page_rect.translate(Vec2::new(3.0, 4.0)), Rounding::same(3.0), Color32::from_rgba_unmultiplied(0, 0, 0, 72));
                    ui.painter().rect_filled(page_rect, Rounding::same(2.0), Color32::WHITE);

                    if let Some(tex) = self.ensure_page_texture(ctx, page_idx) {
                        ui.painter().image(tex.id(), page_rect, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
                        if self.loupe_enabled {
                            if let Some(ppos) = pointer_pos {
                                if page_rect.contains(ppos) {
                                    loupe_target = Some((ppos, tex, page_rect));
                                }
                            }
                        }
                    } else {
                        let loading_txt = match self.lang {
                            UiLang::Vi => format!("Đang tải trang {}...", page_idx + 1),
                            UiLang::En => format!("Loading page {}...", page_idx + 1),
                        };
                        ui.painter().text(
                            page_rect.center(),
                            egui::Align2::CENTER_CENTER,
                            loading_txt,
                            egui::FontId::proportional(15.0),
                            Color32::from_rgb(148, 138, 130),
                        );
                        ctx.request_repaint_after(std::time::Duration::from_millis(24));
                    }

                    let border = if page_idx == self.current_page {
                        Stroke::new(2.0_f32, ORANGE_PRIMARY)
                    } else {
                        Stroke::new(1.0_f32, Color32::from_rgb(178, 180, 186))
                    };
                    ui.painter().rect_stroke(page_rect, Rounding::same(2.0), border);

                    if is_primary && matches!(self.tool_mode, CanvasTool::CropFormula | CanvasTool::SelectText) && !is_middle_drag {
                        if canvas_resp.drag_started() {
                            if let Some(pos) = canvas_resp.interact_pointer_pos() {
                                if page_rect.contains(pos) {
                                    let nx = ((pos.x - page_rect.min.x) / page_rect.width()).clamp(0.0, 1.0);
                                    let ny = ((pos.y - page_rect.min.y) / page_rect.height()).clamp(0.0, 1.0);
                                    self.drag_region_page = Some(page_idx);
                                    self.drag_region_start = Some(Pos2::new(nx, ny));
                                    self.selected_crop = Some((page_idx, (nx, ny, nx, ny)));
                                }
                            }
                        }
                        if canvas_resp.dragged() && self.drag_region_page == Some(page_idx) {
                            if let (Some(start), Some(pos)) = (self.drag_region_start, canvas_resp.interact_pointer_pos()) {
                                let nx = ((pos.x - page_rect.min.x) / page_rect.width()).clamp(0.0, 1.0);
                                let ny = ((pos.y - page_rect.min.y) / page_rect.height()).clamp(0.0, 1.0);
                                self.selected_crop = Some((
                                    page_idx,
                                    (start.x.min(nx), start.y.min(ny), start.x.max(nx), start.y.max(ny)),
                                ));
                            }
                        }
                        if canvas_resp.drag_stopped() && self.drag_region_page == Some(page_idx) {
                            self.drag_region_page = None;
                            self.drag_region_start = None;
                            if let Some((cp, box_norm)) = self.selected_crop {
                                if (box_norm.2 - box_norm.0) < 0.008 || (box_norm.3 - box_norm.1) < 0.008 {
                                    self.selected_crop = None;
                                } else if self.tool_mode == CanvasTool::SelectText {
                                    if let Some(ref info) = self.pdf_info {
                                        match extract_region_text(&info.path, cp, box_norm) {
                                            Ok(txt) if !txt.is_empty() => {
                                                ctx.copy_text(txt.clone());
                                                self.selected_text_preview = Some(txt);
                                                self.show_right_tools = true;
                                                self.status_text = self.t("Đã sao chép chữ vùng chọn!", "Copied selected text!").into();
                                            }
                                            Ok(_) => {}
                                            Err(e) => self.last_error = Some(e),
                                        }
                                    }
                                }
                            }
                        }
                    }

                    if let Some((cp, (x0, y0, x1, y1))) = self.selected_crop {
                        if cp == page_idx {
                            let crop_rect = Rect::from_min_max(
                                Pos2::new(page_rect.min.x + x0 * page_rect.width(), page_rect.min.y + y0 * page_rect.height()),
                                Pos2::new(page_rect.min.x + x1 * page_rect.width(), page_rect.min.y + y1 * page_rect.height()),
                            );
                            ui.painter().rect_filled(crop_rect, Rounding::same(2.0), Color32::from_rgba_unmultiplied(234, 88, 12, 42));
                            ui.painter().rect_stroke(crop_rect, Rounding::same(2.0), Stroke::new(1.8_f32, ORANGE_PRIMARY));
                        }
                    }
                }
            }

            if is_primary
                && matches!(self.layout_mode, PageLayoutMode::Continuous | PageLayoutMode::ContinuousFacing)
                && best_page != self.current_page
            {
                self.current_page = best_page;
                self.page_jump_text = (best_page + 1).to_string();
            }
        });

        if let Some((gy, crect)) = guide_y_opt {
            let fg_painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, Id::new("reading_guide")));
            let band = Rect::from_min_max(Pos2::new(crect.min.x, gy - 11.0), Pos2::new(crect.max.x, gy + 11.0));
            fg_painter.rect_filled(band, Rounding::ZERO, Color32::from_rgba_unmultiplied(234, 88, 12, 26));
            fg_painter.hline(crect.x_range(), gy + 11.0, Stroke::new(1.5_f32, ORANGE_PRIMARY));
        }

        if let Some((ppos, tex, prect)) = loupe_target {
            let fg_painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, Id::new("loupe_lens")));
            let lens_sz = Vec2::new(220.0, 130.0);
            let lens_pos = Pos2::new(ppos.x + 22.0, (ppos.y - lens_sz.y - 14.0).max(80.0));
            let lens_rect = Rect::from_min_size(lens_pos, lens_sz);
            let u = ((ppos.x - prect.min.x) / prect.width()).clamp(0.0, 1.0);
            let v = ((ppos.y - prect.min.y) / prect.height()).clamp(0.0, 1.0);
            let half_u = (lens_sz.x / (prect.width() * 2.5)) * 0.5;
            let half_v = (lens_sz.y / (prect.height() * 2.5)) * 0.5;
            let uv = Rect::from_min_max(
                Pos2::new((u - half_u).clamp(0.0, 1.0), (v - half_v).clamp(0.0, 1.0)),
                Pos2::new((u + half_u).clamp(0.0, 1.0), (v + half_v).clamp(0.0, 1.0)),
            );
            fg_painter.rect_filled(lens_rect.expand(3.0), Rounding::same(8.0), Color32::from_rgba_unmultiplied(0, 0, 0, 90));
            fg_painter.rect_filled(lens_rect, Rounding::same(6.0), Color32::WHITE);
            fg_painter.image(tex.id(), lens_rect, uv, Color32::WHITE);
            fg_painter.rect_stroke(lens_rect, Rounding::same(6.0), Stroke::new(2.2_f32, ORANGE_PRIMARY));
        }

        if !self.auto_scroll
            && !ctx.input(|i| i.pointer.primary_down() && self.tool_mode == CanvasTool::HandPan)
            && !ctx.input(|i| i.pointer.middle_down())
        {
            *scroll_offset = output.state.offset;
        }
    }

    // ---------------- Modals: Option, Word Count, Print Preview, About ----------------

    fn ui_option_modal(&mut self, ctx: &egui::Context) {
        if !self.show_option_modal {
            return;
        }
        let lang = self.lang;
        let mut open = self.show_option_modal;
        let mut close_clicked = false;
        let title = tr(lang, "Option — Tùy chọn ngôn ngữ & cài đặt", "Options — Language & Preferences");

        egui::Window::new(title)
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.set_min_width(430.0);

                // 1. UI & Working Language (VI / EN)
                compact_card(ui, tr(lang, "1. Ngôn ngữ giao diện & làm việc", "1. UI & Working Language"), |ui| {
                    ui.horizontal(|ui| {
                        if ui.radio_value(&mut self.lang, UiLang::Vi, "Tiếng Việt (Vietnamese)").changed() {
                            self.save_current_settings();
                        }
                        if ui.radio_value(&mut self.lang, UiLang::En, "English (Tiếng Anh)").changed() {
                            self.save_current_settings();
                        }
                    });
                });

                ui.add_space(8.0);

                // 2. Default Output Folder (Desktop)
                compact_card(ui, tr(lang, "2. Thư mục lưu tệp mặc định (Desktop)", "2. Default Save Folder (Desktop)"), |ui| {
                    ui.add(egui::TextEdit::singleline(&mut self.output_dir).desired_width(f32::INFINITY));
                    ui.horizontal(|ui| {
                        if ui.button(tr(lang, "Chọn thư mục...", "Browse...")).clicked() {
                            if let Some(d) = rfd::FileDialog::new().pick_folder() {
                                self.output_dir = d.to_string_lossy().to_string();
                                self.save_current_settings();
                            }
                        }
                        if ui.button(tr(lang, "Đặt mặc định Desktop", "Reset to Desktop")).clicked() {
                            self.output_dir = default_desktop_dir();
                            self.save_current_settings();
                        }
                    });
                });

                ui.add_space(8.0);

                // 3. Default Read Aloud Voice & Language (Offline AI Neural + Optional Azure Neural)
                compact_card(ui, tr(lang, "3. Giọng đọc to (AI Neural Offline + Tùy chọn Microsoft Azure Neural)", "3. Read Aloud Voice (Offline AI Neural + Optional Microsoft Azure Neural)"), |ui| {
                    render_neural_tts_panel(ui, &self.tts, lang);
                    ui.add_space(6.0);
                    let mut opt_voice_changed = false;
                    for vp in TtsVoiceProfile::all() {
                        if ui.radio_value(&mut self.tts.voice_profile, vp, voice_profile_label(lang, vp)).changed() {
                            opt_voice_changed = true;
                        }
                    }
                    if opt_voice_changed {
                        self.save_current_settings();
                        self.restart_tts_if_speaking();
                    }
                    ui.horizontal(|ui| {
                        if ui.button(tr(lang, "🔊 Nghe thử giọng đang chọn", "🔊 Preview Selected Voice")).clicked() {
                            self.preview_current_voice();
                        }
                        if self.tts.is_speaking() && ui.button(tr(lang, "⏹ Dừng", "⏹ Stop")).clicked() {
                            self.tts.stop();
                        }
                    });
                    ui.separator();
                    if ui.checkbox(
                        &mut self.tts.use_neural_online,
                        tr(lang, "Dùng Microsoft Azure Neural (NamMinhNeural / HoaiMyNeural) khi có API Key", "Use Microsoft Azure Neural (NamMinhNeural / HoaiMyNeural) when Key provided"),
                    ).changed() {
                        self.save_current_settings();
                        self.restart_tts_if_speaking();
                    }
                    ui.horizontal(|ui| {
                        ui.label(tr(lang, "Azure Key (tùy chọn):", "Azure Key (optional):"));
                        if ui.add(egui::TextEdit::singleline(&mut self.tts.azure_speech_key).password(true).hint_text(tr(lang, "Để trống = tự dùng Giọng Studio Offline", "Empty = built-in Offline Studio Voice"))).changed() {
                            self.save_current_settings();
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label(tr(lang, "Azure Region:", "Azure Region:"));
                        if ui.add(egui::TextEdit::singleline(&mut self.tts.azure_speech_region).desired_width(150.0)).changed() {
                            self.save_current_settings();
                        }
                    });
                    ui.separator();
                    ui.horizontal(|ui| {
                        for l in TtsLanguage::all() {
                            if ui.radio_value(&mut self.tts.language, l, tts_label_for(lang, l)).changed() {
                                self.save_current_settings();
                                self.restart_tts_if_speaking();
                            }
                        }
                    });
                });

                ui.add_space(8.0);

                // 4. Gemini AI API Key (Auto-Select & Multi-Key Failover for Math OCR -> Word OMML)
                compact_card(ui, tr(lang, "4. Gemini API Key (Nhận dạng Toán & OCR tiếng Việt thay Mathpix)", "4. Gemini API Key (Math & Vietnamese OCR)"), |ui| {
                    ui.label(
                        RichText::new(tr(
                            lang,
                            "Nhập 1 hoặc nhiều Gemini API key (mỗi dòng 1 key hoặc ngăn cách dấu phẩy). Ứng dụng sẽ tự động chọn key hoạt động tốt và tự chuyển key dự phòng khi hết hạn mức:",
                            "Enter one or more Gemini API keys (one per line or comma-separated). PDF Studio auto-selects a working key and fails over automatically:",
                        ))
                        .small()
                        .color(INK_MUTED),
                    );
                    if ui
                        .add(
                            egui::TextEdit::multiline(&mut self.gemini_api_keys)
                                .desired_rows(3)
                                .desired_width(f32::INFINITY)
                                .hint_text("AIzaSy..."),
                        )
                        .changed()
                    {
                        self.save_current_settings();
                    }
                    let pool = GeminiKeyPool::from_input_with_env(&self.gemini_api_keys);
                    ui.horizontal(|ui| {
                        if let Some((idx, masked)) = pool.active_key_summary() {
                            ui.label(
                                RichText::new(format!(
                                    "✓ {} #{}/{}: {}",
                                    tr(lang, "Đang tự chọn Key", "Active Auto Key"),
                                    idx,
                                    pool.keys.len(),
                                    masked
                                ))
                                .small()
                                .strong()
                                .color(Color32::from_rgb(5, 150, 105)),
                            );
                        } else {
                            ui.label(
                                RichText::new(tr(lang, "Chưa có Gemini API key.", "No Gemini API key configured."))
                                    .small()
                                    .color(INK_MUTED),
                            );
                        }
                        if ui
                            .add_enabled(
                                !self.worker.running && !pool.keys.is_empty(),
                                egui::Button::new(tr(lang, "Tự chọn & Kiểm tra Key", "Auto-Select & Test Key")),
                            )
                            .clicked()
                        {
                            self.start_auto_select_gemini_key();
                        }
                    });
                });

                ui.add_space(8.0);

                // 5. Default panels & GPU Performance
                compact_card(ui, tr(lang, "5. Giao diện, Thư viện & Tăng tốc GPU", "5. Layout, Library & GPU Acceleration"), |ui| {
                    ui.checkbox(&mut self.gpu_acceleration, tr(lang, "Sử dụng GPU tăng tốc đồ họa & cuộn trang mượt (áp dụng khi khởi động lại)", "Enable Hardware GPU Acceleration (applies on restart)"));
                    ui.checkbox(&mut self.open_library_on_start, tr(lang, "Tự động mở Thư viện khi khởi động PDF Studio", "Automatically open Library on startup"));
                    ui.separator();
                    ui.checkbox(&mut self.show_left_thumbs, tr(lang, "Hiện cột trang thu nhỏ bên trái", "Show left thumbnails sidebar"));
                    ui.checkbox(&mut self.show_right_tools, tr(lang, "Hiện cột công cụ bên phải", "Show right tools panel"));
                    ui.checkbox(&mut self.show_status_bar, tr(lang, "Hiện thanh trạng thái dưới cùng", "Show bottom status bar"));
                    ui.checkbox(&mut self.show_rulers, tr(lang, "Hiện thước kẻ lề trang", "Show page rulers"));
                });

                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if primary_orange_button(ui, ToolIcon::ViewSetting, tr(lang, "Lưu & Đóng", "Save & Close"), 135.0, true).clicked() {
                        self.save_current_settings();
                        close_clicked = true;
                    }
                });
            });

        self.show_option_modal = open && !close_clicked;
    }

    fn ui_word_count_modal(&mut self, ctx: &egui::Context) {
        if !self.show_word_count_modal {
            return;
        }
        let mut open = self.show_word_count_modal;
        let mut close_clicked = false;
        egui::Window::new(self.t("Thống kê số từ (Word Count)", "Word Count Statistics"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.set_min_width(330.0);
                if let Some(ref st) = self.word_stats {
                    compact_card(ui, self.t("Kết quả thống kê", "Document Summary"), |ui| {
                        egui::Grid::new("wc_grid").num_columns(2).spacing([20.0, 6.0]).show(ui, |ui| {
                            ui.label(self.t("Tổng số trang:", "Total pages:"));
                            ui.label(RichText::new(format!("{}", st.page_count)).strong().color(ORANGE_DARK));
                            ui.end_row();
                            ui.label(self.t("Tổng số từ:", "Total words:"));
                            ui.label(RichText::new(format!("{}", st.total_words)).strong().color(ORANGE_DARK));
                            ui.end_row();
                            ui.label(self.t("Số từ trang hiện tại:", "Current page words:"));
                            ui.label(RichText::new(format!("{}", st.current_page_words)).strong());
                            ui.end_row();
                            ui.label(self.t("Ký tự (không khoảng trắng):", "Chars (no spaces):"));
                            ui.label(RichText::new(format!("{}", st.total_chars_no_spaces)).strong());
                            ui.end_row();
                            ui.label(self.t("Ký tự (có khoảng trắng):", "Chars (with spaces):"));
                            ui.label(RichText::new(format!("{}", st.total_chars_with_spaces)).strong());
                            ui.end_row();
                            ui.label(self.t("Số dòng có chữ:", "Non-empty lines:"));
                            ui.label(RichText::new(format!("{}", st.total_lines)).strong());
                            ui.end_row();
                        });
                    });
                }
                ui.add_space(8.0);
                if ui.button(self.t("Đóng", "Close")).clicked() {
                    close_clicked = true;
                }
            });
        self.show_word_count_modal = open && !close_clicked;
    }

    fn ui_print_preview_modal(&mut self, ctx: &egui::Context) {
        if !self.print_modal.open {
            return;
        }
        let Some(ref info) = self.pdf_info.clone() else {
            self.print_modal.open = false;
            return;
        };

        let mut keep_open = self.print_modal.open;
        let mut close_clicked = false;
        let mut trigger_print = false;

        egui::Window::new(self.t("Xem trước khi in & In (Print Preview)", "Print & Print Preview"))
            .open(&mut keep_open)
            .collapsible(false)
            .resizable(true)
            .default_size([880.0, 620.0])
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                let selected_pages = parse_page_range(&self.print_modal.settings.page_spec, info.page_count);
                let valid_pages = selected_pages.as_ref().ok().cloned().unwrap_or_default();

                ui.columns(2, |cols| {
                    cols[0].vertical(|ui| {
                        compact_card(ui, self.t("Thiết lập máy in", "Printer Settings"), |ui| {
                            ui.label(RichText::new(self.t("Máy in:", "Printer:")).strong());
                            egui::ComboBox::from_id_salt("printer_picker")
                                .selected_text(&self.print_modal.settings.printer_name)
                                .width(ui.available_width() - 8.0)
                                .show_ui(ui, |ui| {
                                    for p in &self.print_modal.printers {
                                        ui.selectable_value(&mut self.print_modal.settings.printer_name, p.clone(), p);
                                    }
                                });

                            ui.add_space(6.0);
                            ui.label(RichText::new(self.t("Phạm vi trang:", "Page range:")).strong());
                            ui.add(egui::TextEdit::singleline(&mut self.print_modal.settings.page_spec).desired_width(f32::INFINITY).hint_text("1-3, 7"));
                            ui.horizontal(|ui| {
                                if ui.button(self.t("Tất cả", "All")).clicked() {
                                    self.print_modal.settings.page_spec.clear();
                                    self.print_modal.preview_idx_in_selection = 0;
                                }
                                if ui.button(self.t("Trang đang xem", "Current Page")).clicked() {
                                    self.print_modal.settings.page_spec = (self.current_page + 1).to_string();
                                    self.print_modal.preview_idx_in_selection = 0;
                                }
                            });

                            ui.add_space(6.0);
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(self.t("Số bản in:", "Copies:")).strong());
                                ui.add(egui::DragValue::new(&mut self.print_modal.settings.copies).range(1..=99));
                            });

                            ui.add_space(6.0);
                            ui.label(RichText::new(self.t("Hướng giấy:", "Orientation:")).strong());
                            for ori in [PrintOrientation::Auto, PrintOrientation::Portrait, PrintOrientation::Landscape] {
                                let lbl = match (self.lang, ori) {
                                    (UiLang::Vi, _) => ori.label(),
                                    (UiLang::En, PrintOrientation::Auto) => "Auto (Match PDF)",
                                    (UiLang::En, PrintOrientation::Portrait) => "Portrait",
                                    (UiLang::En, PrintOrientation::Landscape) => "Landscape",
                                };
                                ui.radio_value(&mut self.print_modal.settings.orientation, ori, lbl);
                            }

                            ui.add_space(6.0);
                            let plang = self.lang;
                            ui.checkbox(&mut self.print_modal.settings.grayscale, tr(plang, "In trắng đen (Grayscale)", "Grayscale (Black & White)"));
                            ui.checkbox(&mut self.print_modal.settings.fit_to_page, tr(plang, "Vừa khít khổ giấy", "Fit to Page"));
                        });

                        ui.add_space(10.0);
                        ui.horizontal(|ui| {
                            if primary_orange_button(ui, ToolIcon::Print, self.t("In ngay", "Print Now"), 145.0, !valid_pages.is_empty()).clicked() {
                                trigger_print = true;
                            }
                            if ui.add_sized([95.0, 32.0], egui::Button::new(self.t("Đóng", "Close"))).clicked() {
                                close_clicked = true;
                            }
                        });
                    });

                    cols[1].vertical_centered(|ui| {
                        let total_sel = valid_pages.len();
                        if total_sel == 0 {
                            ui.label(self.t("Không có trang hợp lệ.", "No valid pages."));
                            return;
                        }
                        if self.print_modal.preview_idx_in_selection >= total_sel {
                            self.print_modal.preview_idx_in_selection = 0;
                        }
                        let actual_page = valid_pages[self.print_modal.preview_idx_in_selection];

                        ui.horizontal(|ui| {
                            if toolbar_icon_button(ui, ToolIcon::PrevPage, None, "Prev", false, self.print_modal.preview_idx_in_selection > 0).clicked() {
                                self.print_modal.preview_idx_in_selection -= 1;
                            }
                            ui.label(RichText::new(format!("{} {} ({}/{})", self.t("Trang", "Page"), actual_page + 1, self.print_modal.preview_idx_in_selection + 1, total_sel)).strong());
                            if toolbar_icon_button(ui, ToolIcon::NextPage, None, "Next", false, self.print_modal.preview_idx_in_selection + 1 < total_sel).clicked() {
                                self.print_modal.preview_idx_in_selection += 1;
                            }
                        });

                        let key = (actual_page, self.print_modal.settings.grayscale);
                        if self.print_modal.preview_tex_key != Some(key) {
                            if let Ok((rgba, w_pt, h_pt)) = render_print_preview_page(&info.path, actual_page, self.print_modal.settings.grayscale, 110.0) {
                                let (w, h) = rgba.dimensions();
                                let ci = ColorImage::from_rgba_unmultiplied([w as usize, h as usize], rgba.as_raw());
                                self.print_modal.preview_texture = Some(ctx.load_texture("print_preview_sheet", ci, TextureOptions::LINEAR));
                                self.print_modal.preview_size = Vec2::new(w_pt as f32, h_pt as f32);
                                self.print_modal.preview_tex_key = Some(key);
                            }
                        }

                        egui::Frame::none()
                            .fill(Color32::from_rgb(78, 82, 88))
                            .rounding(Rounding::same(8.0))
                            .inner_margin(egui::Margin::same(14.0))
                            .show(ui, |ui| {
                                let avail = Vec2::new(ui.available_width().max(260.0), 460.0);
                                let (desk, _) = ui.allocate_exact_size(avail, Sense::hover());
                                let is_land = match self.print_modal.settings.orientation {
                                    PrintOrientation::Auto => self.print_modal.preview_size.x > self.print_modal.preview_size.y,
                                    PrintOrientation::Portrait => false,
                                    PrintOrientation::Landscape => true,
                                };
                                let paper_aspect = if is_land { 297.0 / 210.0 } else { 210.0 / 297.0 };
                                let mut paper_h = avail.y - 12.0;
                                let mut paper_w = paper_h * paper_aspect;
                                if paper_w > avail.x - 12.0 {
                                    paper_w = avail.x - 12.0;
                                    paper_h = paper_w / paper_aspect;
                                }
                                let paper_rect = Rect::from_center_size(desk.center(), Vec2::new(paper_w, paper_h));
                                ui.painter().rect_filled(paper_rect.translate(Vec2::new(3.0, 4.0)), Rounding::same(2.0), Color32::from_rgba_unmultiplied(0, 0, 0, 80));
                                ui.painter().rect_filled(paper_rect, Rounding::same(2.0), Color32::WHITE);

                                if let Some(ref tex) = self.print_modal.preview_texture {
                                    let margin = if self.print_modal.settings.fit_to_page { 10.0 } else { 4.0 };
                                    let inner = paper_rect.shrink(margin);
                                    let img_aspect = self.print_modal.preview_size.x / self.print_modal.preview_size.y.max(1.0);
                                    let mut draw_w = inner.width();
                                    let mut draw_h = draw_w / img_aspect;
                                    if draw_h > inner.height() {
                                        draw_h = inner.height();
                                        draw_w = draw_h * img_aspect;
                                    }
                                    let img_rect = Rect::from_center_size(inner.center(), Vec2::new(draw_w, draw_h));
                                    ui.painter().image(tex.id(), img_rect, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
                                }
                            });
                    });
                });
            });

        self.print_modal.open = keep_open && !close_clicked;
        if trigger_print {
            self.start_print_now();
        }
    }

    fn ui_about_modal(&mut self, ctx: &egui::Context) {
        if !self.show_about_modal {
            return;
        }
        let mut open = self.show_about_modal;
        let mut close_clicked = false;
        egui::Window::new(self.t("Giới thiệu PDF Studio", "About PDF Studio"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.set_max_width(430.0);
                ui.label(RichText::new("PDF Studio v3.0 — Pure Rust Orange Edition").size(16.0).strong().color(ORANGE_PRIMARY));
                ui.add_space(6.0);
                ui.label(self.t("• Viết 100% bằng Rust, giấy phép MIT + PDFium Apache-2.0 (miễn phí cho, tặng bạn bè).", "• 100% Pure Rust, MIT License + PDFium Apache-2.0 (free to share & gift)."));
                ui.label(self.t("• Hỗ trợ đọc PDF, EPUB, MOBI, DOCX (tăng/giảm cỡ chữ mượt mà) & xuất Word OMML.", "• Reads PDF, EPUB, MOBI, DOCX (smooth font resizing) & exports editable Word OMML."));
                ui.label(self.t("• Giao diện song ngữ Việt – Anh, phát âm offline VI/EN, mặc định lưu tệp tại Desktop.", "• Bilingual VI/EN UI, offline VI/EN Read Aloud, default save folder: Desktop."));
                ui.add_space(10.0);
                if ui.button(self.t("Đóng", "Close")).clicked() {
                    close_clicked = true;
                }
            });
        self.show_about_modal = open && !close_clicked;
    }

    fn ui_bottom_status(&mut self, ctx: &egui::Context, busy: bool) {
        if !self.show_status_bar {
            return;
        }
        let has_pdf = self.pdf_info.is_some();
        let has_doc = self.has_any_doc();
        let is_ebook = self.ebook_doc.is_some();
        let page_count = self.total_doc_pages();

        let frame = egui::Frame::none()
            .fill(Color32::from_rgb(255, 251, 247))
            .stroke(Stroke::new(1.0_f32, Color32::from_rgb(238, 224, 212)))
            .inner_margin(egui::Margin::symmetric(10.0, 4.0));

        egui::TopBottomPanel::bottom("status_bar")
            .frame(frame)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if busy {
                        ui.add(egui::ProgressBar::new(self.progress).desired_width(160.0).fill(ORANGE_PRIMARY).show_percentage());
                        if toolbar_icon_button(ui, ToolIcon::CancelStop, Some(self.t("Hủy", "Cancel")), "Cancel", false, true).clicked() {
                            self.worker.cancel();
                        }
                        ui.separator();
                    }

                    if self.auto_scroll {
                        ui.colored_label(ORANGE_DARK, "AutoScroll:");
                        ui.add(egui::Slider::new(&mut self.auto_scroll_speed, 15.0..=220.0).show_value(false));
                        if ui.button(if self.auto_scroll_up { self.t("Lên", "Up") } else { self.t("Xuống", "Down") }).clicked() {
                            self.auto_scroll_up = !self.auto_scroll_up;
                        }
                        if ui.button(self.t("Dừng", "Stop")).clicked() {
                            self.auto_scroll = false;
                        }
                        ui.separator();
                    }

                    ui.label(RichText::new(&self.status_text).small().color(INK_DARK));

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if toolbar_icon_button(ui, ToolIcon::FitWidth, None, self.t("Vừa chiều rộng", "Fit Width"), false, has_pdf).clicked() {
                            self.fit_width();
                        }
                        if toolbar_icon_button(ui, ToolIcon::ZoomIn, None, if is_ebook { self.t("Tăng cỡ chữ", "Increase Font Size") } else { self.t("Phóng to", "Zoom In") }, false, has_doc).clicked() {
                            if is_ebook {
                                self.set_ebook_font_size(self.ebook_font_size + 2.0);
                            } else {
                                self.set_zoom(self.zoom + 0.15);
                            }
                        }
                        let zoom_lbl = if is_ebook {
                            format!("{:.0}px", self.ebook_font_size)
                        } else {
                            format!("{:.0}%", self.zoom * 100.0)
                        };
                        if ui
                            .add_enabled(
                                has_doc,
                                egui::Button::new(RichText::new(zoom_lbl).small().strong())
                                    .fill(ORANGE_SOFT)
                                    .stroke(Stroke::new(1.0_f32, ORANGE_BORDER)),
                            )
                            .clicked()
                        {
                            if is_ebook {
                                self.set_ebook_font_size(18.0);
                            } else {
                                self.set_zoom(1.0);
                            }
                        }
                        if toolbar_icon_button(ui, ToolIcon::ZoomOut, None, if is_ebook { self.t("Giảm cỡ chữ", "Decrease Font Size") } else { self.t("Thu nhỏ", "Zoom Out") }, false, has_doc).clicked() {
                            if is_ebook {
                                self.set_ebook_font_size(self.ebook_font_size - 2.0);
                            } else {
                                self.set_zoom(self.zoom - 0.15);
                            }
                        }

                        ui.separator();

                        if toolbar_icon_button(ui, ToolIcon::NextPage, None, self.t("Trang sau", "Next Page"), false, has_doc && self.current_page + 1 < page_count).clicked() {
                            self.jump_to_page(self.current_page + 1);
                        }
                        ui.label(RichText::new(format!("/ {}", page_count)).small().color(INK_MUTED));
                        let resp = ui.add_enabled(
                            has_doc,
                            egui::TextEdit::singleline(&mut self.page_jump_text)
                                .desired_width(34.0)
                                .horizontal_align(egui::Align::Center),
                        );
                        if resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                            if let Ok(p) = self.page_jump_text.trim().parse::<usize>() {
                                if p >= 1 && p <= page_count {
                                    self.jump_to_page(p - 1);
                                } else {
                                    self.page_jump_text = (self.current_page + 1).to_string();
                                }
                            }
                        }
                        if toolbar_icon_button(ui, ToolIcon::PrevPage, None, self.t("Trang trước", "Prev Page"), false, has_doc && self.current_page > 0).clicked() {
                            self.jump_to_page(self.current_page.saturating_sub(1));
                        }
                    });
                });
            });
    }
}

impl eframe::App for PdfMathStudioUi {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_worker();
        self.poll_prefetched_pages(ctx);
        for cov in self.cover_pool.poll() {
            let img = ColorImage::from_rgba_unmultiplied([cov.width, cov.height], &cov.rgba);
            let tex = ctx.load_texture(format!("lib_cov_{}", cov.path_key), img, TextureOptions::LINEAR);
            self.cover_textures.insert(cov.path_key, tex);
            ctx.request_repaint();
        }
        if self.pdf_info.is_some() && !self.show_library {
            self.schedule_pdf_prefetch();
        }
        // Auto-follow the active page when Read Aloud is reading continuously through pages
        if self.tts.is_speaking() {
            if let Some(spoken_pg) = self.tts.current_spoken_page() {
                let total = self.total_doc_pages();
                if spoken_pg < total && spoken_pg != self.current_page {
                    self.jump_to_page(spoken_pg);
                }
            }
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
        }
        if self.worker.running {
            ctx.request_repaint_after(std::time::Duration::from_millis(60));
        }

        self.handle_shortcuts(ctx);
        let busy = self.worker.running;

        self.ui_top_menu_and_tabs(ctx, busy);
        self.ui_ribbon(ctx, busy);
        self.ui_bottom_status(ctx, busy);
        self.ui_left_thumbnails(ctx);
        self.ui_right_tools(ctx, busy);
        self.ui_central_content(ctx);
        self.ui_option_modal(ctx);
        self.ui_print_preview_modal(ctx);
        self.ui_word_count_modal(ctx);
        self.ui_about_modal(ctx);
    }
}

fn kind_badge_colors(kind: LibraryDocKind) -> (Color32, Color32) {
    match kind {
        LibraryDocKind::Pdf => (Color32::from_rgb(234, 88, 12), Color32::from_rgb(255, 237, 213)),
        LibraryDocKind::Epub => (Color32::from_rgb(5, 150, 105), Color32::from_rgb(209, 250, 229)),
        LibraryDocKind::Mobi => (Color32::from_rgb(217, 119, 6), Color32::from_rgb(254, 243, 199)),
        LibraryDocKind::Docx => (Color32::from_rgb(37, 99, 235), Color32::from_rgb(219, 234, 254)),
    }
}

fn format_file_size(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    } else {
        format!("{} KB", (bytes / 1024).max(1))
    }
}

fn list_quick_folders(lang: UiLang) -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    if let Ok(home) = std::env::var("USERPROFILE") {
        let base = PathBuf::from(home);
        for (vi, en, sub) in [
            ("Desktop", "Desktop", "Desktop"),
            ("Tài liệu (Documents)", "Documents", "Documents"),
            ("Tải xuống (Downloads)", "Downloads", "Downloads"),
        ] {
            let p = base.join(sub);
            if p.is_dir() {
                out.push((tr(lang, vi, en).to_string(), p));
            }
        }
    }
    out
}

fn list_windows_drives() -> Vec<PathBuf> {
    let mut drives = Vec::new();
    for ch in b'A'..=b'Z' {
        let p = PathBuf::from(format!("{}:\\", ch as char));
        if p.exists() {
            drives.push(p);
        }
    }
    drives
}

fn list_subdirectories(dir: &Path) -> Vec<PathBuf> {
    let mut subs = Vec::new();
    let Ok(rd) = std::fs::read_dir(dir) else {
        return subs;
    };
    for entry in rd.flatten() {
        let p = entry.path();
        if !p.is_dir() {
            continue;
        }
        let name = entry.file_name();
        let name_s = name.to_string_lossy();
        let lower = name_s.to_ascii_lowercase();
        if lower.starts_with('$')
            || lower.starts_with('.')
            || lower == "system volume information"
            || lower == "recovery"
            || lower == "config.msi"
        {
            continue;
        }
        subs.push(p);
    }
    subs.sort_by(|a, b| {
        a.file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_lowercase()
            .cmp(&b.file_name().unwrap_or_default().to_string_lossy().to_lowercase())
    });
    subs
}

fn collect_ebooks_recursive(
    base: &Path,
    cur: &Path,
    depth: usize,
    max_depth: usize,
    out: &mut Vec<DirEbookEntry>,
) {
    if out.len() >= 1500 {
        return;
    }
    let Ok(rd) = std::fs::read_dir(cur) else {
        return;
    };
    for entry in rd.flatten() {
        let p = entry.path();
        if p.is_dir() {
            if depth < max_depth {
                let name_l = entry.file_name().to_string_lossy().to_ascii_lowercase();
                if !name_l.starts_with('$') && !name_l.starts_with('.') {
                    collect_ebooks_recursive(base, &p, depth + 1, max_depth, out);
                }
            }
        } else if let Some(kind) = LibraryDocKind::from_path(&p) {
            let file_name = p
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("Untitled")
                .to_string();
            let rel_dir = p
                .parent()
                .and_then(|par| par.strip_prefix(base).ok())
                .map(|r| r.to_string_lossy().to_string())
                .unwrap_or_default();
            let size_bytes = entry.metadata().map(|m| m.len()).unwrap_or(0);
            out.push(DirEbookEntry {
                path: p,
                file_name,
                rel_dir,
                kind,
                size_bytes,
            });
        }
    }
}

fn list_ebooks_in_dir(dir: &Path, recursive: bool) -> Vec<DirEbookEntry> {
    let mut out = Vec::new();
    if !dir.is_dir() {
        return out;
    }
    collect_ebooks_recursive(dir, dir, 0, if recursive { 4 } else { 0 }, &mut out);
    out.sort_by(|a, b| a.file_name.to_lowercase().cmp(&b.file_name.to_lowercase()));
    out
}

#[allow(clippy::too_many_arguments)]
fn render_dir_tree_node(
    ui: &mut egui::Ui,
    path: &Path,
    override_label: Option<&str>,
    depth: usize,
    selected_dir: &Path,
    expanded_dirs: &HashSet<PathBuf>,
    cache: &mut HashMap<PathBuf, Vec<PathBuf>>,
    select_req: &mut Option<PathBuf>,
    toggle_req: &mut Option<PathBuf>,
) {
    if depth > 12 {
        return;
    }
    let is_expanded = expanded_dirs.contains(path);
    let is_selected = path.to_string_lossy().eq_ignore_ascii_case(&selected_dir.to_string_lossy());
    let label = override_label.map(|s| s.to_string()).unwrap_or_else(|| {
        path.file_name()
            .and_then(|n| n.to_str())
            .map(|s| s.to_string())
            .unwrap_or_else(|| path.to_string_lossy().to_string())
    });

    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 3.0;
        if depth > 0 {
            ui.add_space((depth as f32) * 14.0);
        }
        let arrow = if is_expanded { "▼" } else { "▶" };
        if ui
            .add(
                egui::Button::new(RichText::new(arrow).size(10.0).color(INK_MUTED))
                    .frame(false)
                    .min_size(Vec2::new(16.0, 18.0)),
            )
            .clicked()
        {
            *toggle_req = Some(path.to_path_buf());
        }

        let icon = if is_expanded { "📂" } else { "📁" };
        let txt = RichText::new(format!("{} {}", icon, label))
            .size(12.5)
            .color(if is_selected { Color32::WHITE } else { INK_DARK });
        let txt = if is_selected { txt.strong() } else { txt };

        let btn = egui::Button::new(txt)
            .fill(if is_selected { ORANGE_PRIMARY } else { Color32::TRANSPARENT })
            .rounding(Rounding::same(5.0))
            .wrap_mode(egui::TextWrapMode::Extend)
            .frame(is_selected);
        let resp = ui.add(btn);
        if resp.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        if resp.clicked() {
            *select_req = Some(path.to_path_buf());
        }
        if resp.double_clicked() {
            *toggle_req = Some(path.to_path_buf());
        }
    });

    if is_expanded {
        let children = cache
            .entry(path.to_path_buf())
            .or_insert_with(|| list_subdirectories(path))
            .clone();
        for child in &children {
            render_dir_tree_node(
                ui,
                child,
                None,
                depth + 1,
                selected_dir,
                expanded_dirs,
                cache,
                select_req,
                toggle_req,
            );
        }
    }
}

fn draw_mini_cover(ui: &mut egui::Ui, kind: LibraryDocKind, cover_tex: Option<&TextureHandle>, w: f32, h: f32) {
    let (fg, bg) = kind_badge_colors(kind);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(w, h), Sense::hover());
    let p = ui.painter();
    if let Some(tex) = cover_tex {
        p.rect_filled(rect, Rounding::same(4.0), Color32::WHITE);
        p.image(
            tex.id(),
            rect.shrink(0.5),
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            Color32::WHITE,
        );
        p.rect_stroke(
            rect,
            Rounding::same(4.0),
            Stroke::new(0.8_f32, Color32::from_rgba_unmultiplied(0, 0, 0, 35)),
        );
    } else {
        p.rect_filled(rect, Rounding::same(4.0), bg);
        p.rect_stroke(rect, Rounding::same(4.0), Stroke::new(1.0_f32, fg));
        p.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            kind.label(),
            egui::FontId::proportional(9.5),
            fg,
        );
    }
}

fn draw_recent_book_row(
    ui: &mut egui::Ui,
    item: &LibraryItem,
    cover_tex: Option<&TextureHandle>,
    lang: UiLang,
    row_w: f32,
) -> (bool, bool) {
    let mut clicked = false;
    let mut removed = false;

    let frame = egui::Frame::none()
        .fill(Color32::from_rgb(253, 250, 247))
        .stroke(Stroke::new(1.0_f32, Color32::from_rgb(242, 230, 218)))
        .rounding(Rounding::same(7.0))
        .inner_margin(egui::Margin::symmetric(8.0, 6.0));

    let inner_w = (row_w - 18.0).max(96.0);
    let text_w = (inner_w - 44.0).max(60.0);

    let resp = frame
        .show(ui, |ui| {
            ui.set_min_width(inner_w);
            ui.set_max_width(inner_w);
            ui.horizontal_top(|ui| {
                draw_mini_cover(ui, item.kind, cover_tex, 34.0, 46.0);
                ui.add_space(4.0);
                ui.vertical(|ui| {
                    ui.set_min_width(text_w);
                    ui.set_max_width(text_w);
                    let lbl = ui.add(
                        egui::Label::new(RichText::new(&item.title).size(12.0).strong().color(INK_DARK))
                            .wrap_mode(egui::TextWrapMode::Wrap)
                            .sense(Sense::click()),
                    );
                    if lbl.clicked() {
                        clicked = true;
                    }
                    ui.add_space(2.0);
                    let meta = if item.total_pages > 0 {
                        format!(
                            "{} • {} {}/{}",
                            item.kind.label(),
                            tr(lang, "Tr.", "Pg."),
                            item.last_page + 1,
                            item.total_pages
                        )
                    } else {
                        format!("{} • {}", item.kind.label(), format_file_size(item.file_size_bytes))
                    };
                    ui.label(RichText::new(meta).size(10.5).color(INK_MUTED));
                });
            });
        })
        .response;

    let hit = resp.interact(Sense::click());
    if hit.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        ui.painter().rect_stroke(
            resp.rect,
            Rounding::same(7.0),
            Stroke::new(1.5_f32, ORANGE_PRIMARY),
        );
    }
    if hit.clicked() {
        clicked = true;
    }
    hit.on_hover_text(&item.path);
    resp.context_menu(|ui| {
        if ui.button(tr(lang, "Mở sách", "Open Book")).clicked() {
            clicked = true;
            ui.close_menu();
        }
        if ui.button(tr(lang, "Xóa khỏi danh sách gần đây", "Remove from Recent")).clicked() {
            removed = true;
            ui.close_menu();
        }
    });

    (clicked, removed)
}

fn draw_folder_ebook_row(
    ui: &mut egui::Ui,
    entry: &DirEbookEntry,
    cover_tex: Option<&TextureHandle>,
    row_w: f32,
) -> bool {
    let mut clicked = false;
    let (fg, bg) = kind_badge_colors(entry.kind);

    let frame = egui::Frame::none()
        .fill(Color32::from_rgb(254, 252, 250))
        .stroke(Stroke::new(1.0_f32, Color32::from_rgb(242, 232, 222)))
        .rounding(Rounding::same(7.0))
        .inner_margin(egui::Margin::symmetric(8.0, 6.0));

    let inner_w = (row_w - 18.0).max(140.0);
    let text_w = (inner_w - 48.0).max(90.0);

    let resp = frame
        .show(ui, |ui| {
            ui.set_min_width(inner_w);
            ui.set_max_width(inner_w);
            ui.horizontal_top(|ui| {
                draw_mini_cover(ui, entry.kind, cover_tex, 34.0, 44.0);
                ui.add_space(6.0);
                ui.vertical(|ui| {
                    ui.set_min_width(text_w);
                    ui.set_max_width(text_w);
                    let title_lbl = ui.add(
                        egui::Label::new(RichText::new(&entry.file_name).size(13.5).strong().color(INK_DARK))
                            .wrap_mode(egui::TextWrapMode::Wrap)
                            .sense(Sense::click()),
                    );
                    if title_lbl.clicked() {
                        clicked = true;
                    }
                    ui.add_space(2.0);
                    ui.horizontal(|ui| {
                        egui::Frame::none()
                            .fill(bg)
                            .rounding(Rounding::same(4.0))
                            .inner_margin(egui::Margin::symmetric(5.0, 1.0))
                            .show(ui, |ui| {
                                ui.label(RichText::new(entry.kind.label()).size(10.0).strong().color(fg));
                            });
                        ui.label(
                            RichText::new(format_file_size(entry.size_bytes))
                                .size(11.0)
                                .color(INK_MUTED),
                        );
                        if !entry.rel_dir.is_empty() {
                            ui.label(
                                RichText::new(format!("• {}", entry.rel_dir))
                                    .size(10.5)
                                    .color(INK_MUTED),
                            );
                        }
                    });
                });
            });
        })
        .response;

    let hit = resp.interact(Sense::click());
    if hit.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        ui.painter().rect_stroke(
            resp.rect,
            Rounding::same(7.0),
            Stroke::new(1.6_f32, ORANGE_PRIMARY),
        );
    }
    if hit.clicked() {
        clicked = true;
    }
    hit.on_hover_text(entry.path.to_string_lossy());
    clicked
}

fn boost_panel_fonts(ui: &mut egui::Ui, delta_pt: f32) {
    for font_id in ui.style_mut().text_styles.values_mut() {
        font_id.size += delta_pt;
    }
}

fn ribbon_sep(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(8.0, 28.0), Sense::hover());
    ui.painter().vline(
        rect.center().x,
        (rect.min.y + 3.0)..=(rect.max.y - 3.0),
        Stroke::new(1.0_f32, Color32::from_rgb(228, 218, 210)),
    );
}

fn compact_card(ui: &mut egui::Ui, title: &str, add_contents: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::none()
        .fill(Color32::WHITE)
        .stroke(Stroke::new(1.0_f32, Color32::from_rgb(238, 226, 216)))
        .rounding(Rounding::same(7.0))
        .inner_margin(egui::Margin::same(7.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(title).small().strong().color(ORANGE_DARK));
            ui.add_space(3.0);
            add_contents(ui);
        });
}

fn apply_orange_theme(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::light();
    visuals.selection.bg_fill = ORANGE_PRIMARY;
    visuals.selection.stroke = Stroke::new(1.0_f32, ORANGE_DARK);
    visuals.hyperlink_color = ORANGE_PRIMARY;
    visuals.widgets.active.bg_fill = ORANGE_TINT;
    visuals.widgets.active.bg_stroke = Stroke::new(1.2_f32, ORANGE_PRIMARY);
    visuals.widgets.hovered.bg_fill = ORANGE_SOFT;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, ORANGE_BORDER);
    visuals.widgets.inactive.bg_fill = Color32::from_rgb(248, 244, 240);
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(225, 215, 206));
    visuals.widgets.inactive.rounding = Rounding::same(6.0);
    visuals.widgets.hovered.rounding = Rounding::same(6.0);
    visuals.widgets.active.rounding = Rounding::same(6.0);
    visuals.window_rounding = Rounding::same(10.0);
    visuals.window_stroke = Stroke::new(1.0_f32, ORANGE_BORDER);
    ctx.set_visuals(visuals);

    let mut style = (*ctx.style()).clone();
    style.spacing.item_spacing = Vec2::new(6.0, 5.0);
    style.spacing.button_padding = Vec2::new(7.0, 4.0);
    ctx.set_style(style);
}

fn configure_vietnamese_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    for candidate in [
        r"C:\Windows\Fonts\segoeui.ttf",
        r"C:\Windows\Fonts\arial.ttf",
        r"C:\Windows\Fonts\tahoma.ttf",
    ] {
        if let Ok(bytes) = std::fs::read(Path::new(candidate)) {
            fonts.font_data.insert("vn_ui".into(), FontData::from_owned(bytes));
            fonts.families.entry(FontFamily::Proportional).or_default().insert(0, "vn_ui".into());
            break;
        }
    }
    if let Ok(bytes) = std::fs::read(Path::new(r"C:\Windows\Fonts\consola.ttf")) {
        fonts.font_data.insert("vn_mono".into(), FontData::from_owned(bytes));
        fonts.families.entry(FontFamily::Monospace).or_default().insert(0, "vn_mono".into());
    }
    ctx.set_fonts(fonts);
}

fn load_window_icon() -> Option<egui::IconData> {
    let png_bytes = include_bytes!("../assets/app_icon.png");
    let img = image::load_from_memory(png_bytes).ok()?.to_rgba8();
    let (w, h) = img.dimensions();
    Some(egui::IconData { rgba: img.into_raw(), width: w, height: h })
}

pub fn run_gui(initial_doc: Option<PathBuf>) -> Result<(), String> {
    let saved = AppSettings::load();
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("PDF Studio — PDF, EPUB, MOBI, DOCX Reader & Word OMML")
        .with_inner_size([1360.0, 860.0])
        .with_min_inner_size([960.0, 640.0]);
    if let Some(icon) = load_window_icon() {
        viewport = viewport.with_icon(icon);
    }

    let options = eframe::NativeOptions {
        viewport,
        hardware_acceleration: if saved.gpu_acceleration {
            eframe::HardwareAcceleration::Preferred
        } else {
            eframe::HardwareAcceleration::Off
        },
        multisampling: if saved.gpu_acceleration { 4 } else { 0 },
        vsync: true,
        ..Default::default()
    };
    eframe::run_native(
        "PDF Studio",
        options,
        Box::new(move |cc| {
            let mut app = PdfMathStudioUi::new(cc);
            if let Some(p) = initial_doc {
                if p.exists() {
                    app.load_document(p);
                }
            }
            Ok(Box::new(app))
        }),
    )
    .map_err(|e| format!("GUI startup error: {}", e))
}
