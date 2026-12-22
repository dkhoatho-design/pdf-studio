//! Microsoft Word / Office 365 Fluent-style layered vector icons harmonized with Warm Orange.
//!
//! Visual hallmarks of Office / Word Fluent icons:
//! - Layered filled shapes (crisp white paper sheets with folded corners, subtle depth back-sheets)
//! - Clean rounded contours (`Rounding`) with refined slate borders (`#475569`)
//! - Harmonious semantic fills: Warm Orange (`#EA580C` / `#F97316`), Classic Word Blue (`#185ABD`),
//!   Soft Sky Tint (`#DBEAFE`), Warm Folder Gold (`#F59E0B`), and Emerald Accent (`#10B981`).

use eframe::egui::{self, Color32, Pos2, Rect, Response, Rounding, Sense, Stroke, Ui, Vec2};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolIcon {
    OpenFolder,
    Print,
    PrintPreview,
    PrevPage,
    NextPage,
    ZoomOut,
    ZoomIn,
    FitWidth,
    FitOnePage,
    FitTwoPages,
    HandPan,
    SelectText,
    CropFormula,
    ReadMode,
    Reflow,
    ReverseView,
    VisualMode,
    TextViewer,
    RotateView,
    LayoutSingle,
    LayoutContinuous,
    LayoutFacing,
    LayoutContinuousFacing,
    LayoutCover,
    LayoutSplit,
    AutoScroll,
    AssistantLoupe,
    ReadAloud,
    WordCount,
    ViewSetting,
    SplitPages,
    MergePdf,
    RotateCw,
    ExportWord,
    SidebarLeft,
    ToolsRight,
    CancelStop,
}

// App Warm Orange Theme Palette
pub const ORANGE_PRIMARY: Color32 = Color32::from_rgb(234, 88, 12);   // #EA580C
pub const ORANGE_DARK: Color32 = Color32::from_rgb(194, 65, 12);      // #C2410C
pub const ORANGE_LIGHT: Color32 = Color32::from_rgb(251, 146, 60);    // #FB923C
pub const ORANGE_SOFT: Color32 = Color32::from_rgb(255, 247, 237);    // #FFF7ED
pub const ORANGE_TINT: Color32 = Color32::from_rgb(255, 237, 213);    // #FFEDD5
pub const ORANGE_BORDER: Color32 = Color32::from_rgb(253, 186, 116);  // #FDBA74
pub const INK_DARK: Color32 = Color32::from_rgb(38, 42, 50);
pub const INK_MUTED: Color32 = Color32::from_rgb(108, 114, 126);

// Microsoft Word / Fluent Semantic Icon Palette
const WORD_BLUE: Color32 = Color32::from_rgb(24, 90, 189);            // #185ABD (MS Word Blue)
const WORD_BLUE_LIGHT: Color32 = Color32::from_rgb(65, 165, 238);     // #41A5EE (Fluent Sky)
const WORD_BLUE_TINT: Color32 = Color32::from_rgb(219, 234, 254);     // #DBEAFE
const FLUENT_SLATE: Color32 = Color32::from_rgb(71, 85, 105);         // #475569
const FLUENT_PAPER: Color32 = Color32::from_rgb(255, 255, 255);
const FLUENT_PAPER_BACK: Color32 = Color32::from_rgb(241, 245, 249);  // #F1F5F9
const FLUENT_LINE_MUTED: Color32 = Color32::from_rgb(148, 163, 184);  // #94A3B8
const FLUENT_GOLD: Color32 = Color32::from_rgb(245, 158, 11);         // #F59E0B
const FLUENT_GOLD_LIGHT: Color32 = Color32::from_rgb(254, 243, 199);  // #FEF3C7
const FLUENT_GREEN: Color32 = Color32::from_rgb(16, 185, 129);        // #10B981
const FLUENT_GREEN_TINT: Color32 = Color32::from_rgb(209, 250, 229);  // #D1FAE5

struct FluentPalette {
    outline: Color32,
    paper: Color32,
    paper_back: Color32,
    line_muted: Color32,
    orange: Color32,
    orange_light: Color32,
    orange_tint: Color32,
    blue: Color32,
    blue_light: Color32,
    blue_tint: Color32,
    gold: Color32,
    gold_light: Color32,
    green: Color32,
    green_tint: Color32,
}

impl FluentPalette {
    fn active() -> Self {
        Self {
            outline: FLUENT_SLATE,
            paper: FLUENT_PAPER,
            paper_back: FLUENT_PAPER_BACK,
            line_muted: FLUENT_LINE_MUTED,
            orange: ORANGE_PRIMARY,
            orange_light: ORANGE_LIGHT,
            orange_tint: ORANGE_TINT,
            blue: WORD_BLUE,
            blue_light: WORD_BLUE_LIGHT,
            blue_tint: WORD_BLUE_TINT,
            gold: FLUENT_GOLD,
            gold_light: FLUENT_GOLD_LIGHT,
            green: FLUENT_GREEN,
            green_tint: FLUENT_GREEN_TINT,
        }
    }

    fn disabled() -> Self {
        let g1 = Color32::from_rgb(190, 194, 200);
        let g2 = Color32::from_rgb(228, 230, 234);
        let g3 = Color32::from_rgb(243, 244, 246);
        Self {
            outline: g1,
            paper: g3,
            paper_back: g2,
            line_muted: g2,
            orange: g1,
            orange_light: g2,
            orange_tint: g3,
            blue: g1,
            blue_light: g2,
            blue_tint: g3,
            gold: g1,
            gold_light: g3,
            green: g1,
            green_tint: g3,
        }
    }

    fn white_on_orange() -> Self {
        let w = Color32::WHITE;
        let w_soft = Color32::from_rgba_unmultiplied(255, 255, 255, 210);
        let w_tint = Color32::from_rgba_unmultiplied(255, 255, 255, 65);
        Self {
            outline: w,
            paper: w_tint,
            paper_back: w_tint,
            line_muted: w_soft,
            orange: w,
            orange_light: w_soft,
            orange_tint: w_tint,
            blue: w,
            blue_light: w_soft,
            blue_tint: w_tint,
            gold: w,
            gold_light: w_tint,
            green: w,
            green_tint: w_tint,
        }
    }
}

/// Draw a crisp small downward triangle chevron (no missing Unicode '▾' glyph squares!).
fn draw_dropdown_chevron(p: &egui::Painter, center: Pos2, color: Color32) {
    let pts = vec![
        Pos2::new(center.x - 3.2, center.y - 1.5),
        Pos2::new(center.x + 3.2, center.y - 1.5),
        Pos2::new(center.x, center.y + 2.3),
    ];
    p.add(egui::Shape::convex_polygon(pts, color, Stroke::NONE));
}

/// Compact Word Fluent icon-only toolbar button (no text underneath; shows name on mouse hover!).
pub fn ribbon_icon_only_button(
    ui: &mut Ui,
    icon: ToolIcon,
    tooltip: &str,
    has_dropdown: bool,
    active: bool,
    enabled: bool,
) -> Response {
    let width = if has_dropdown { 42.0 } else { 34.0 };
    let desired = Vec2::new(width, 34.0);
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, response) = ui.allocate_exact_size(desired, sense);

    if ui.is_rect_visible(rect) {
        let bg = if !enabled {
            Color32::TRANSPARENT
        } else if active || response.is_pointer_button_down_on() {
            ORANGE_TINT
        } else if response.hovered() {
            ORANGE_SOFT
        } else {
            Color32::TRANSPARENT
        };
        let border = if active && enabled {
            Stroke::new(1.2_f32, ORANGE_PRIMARY)
        } else if response.hovered() && enabled {
            Stroke::new(1.0_f32, ORANGE_BORDER)
        } else {
            Stroke::NONE
        };
        ui.painter().rect(rect, Rounding::same(6.0), bg, border);

        let pal = if enabled { FluentPalette::active() } else { FluentPalette::disabled() };
        let icon_cx = if has_dropdown { rect.min.x + 15.5 } else { rect.center().x };
        let icon_rect = Rect::from_center_size(Pos2::new(icon_cx, rect.center().y), Vec2::splat(22.0));
        paint_fluent_icon(ui.painter(), icon_rect, icon, &pal);

        if has_dropdown {
            let chev_col = if !enabled {
                Color32::from_rgb(185, 188, 194)
            } else if active || response.hovered() {
                ORANGE_DARK
            } else {
                INK_MUTED
            };
            draw_dropdown_chevron(ui.painter(), Pos2::new(rect.max.x - 7.5, rect.center().y + 1.0), chev_col);
        }
    }

    response.on_hover_text(tooltip)
}

/// Compact 28x28 Word-style layout button (used inline in toolbar).
pub fn ribbon_compact_button(
    ui: &mut Ui,
    icon: ToolIcon,
    tooltip: &str,
    has_dropdown: bool,
    active: bool,
    enabled: bool,
) -> Response {
    ribbon_icon_only_button(ui, icon, tooltip, has_dropdown, active, enabled)
}

/// Horizontal Fluent icon button for Status Bar / Print Preview / Quick actions.
pub fn toolbar_icon_button(
    ui: &mut Ui,
    icon: ToolIcon,
    label: Option<&str>,
    tooltip: &str,
    active: bool,
    enabled: bool,
) -> Response {
    let icon_sz = 18.0_f32;
    let text_w = label
        .map(|t| {
            ui.fonts(|f| {
                f.layout_no_wrap(t.to_string(), egui::FontId::proportional(12.0), INK_DARK)
                    .size()
                    .x
            }) + 6.0
        })
        .unwrap_or(0.0);

    let desired = Vec2::new(icon_sz + 14.0 + text_w, 28.0);
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, response) = ui.allocate_exact_size(desired, sense);

    if ui.is_rect_visible(rect) {
        let bg = if !enabled {
            Color32::TRANSPARENT
        } else if active {
            ORANGE_TINT
        } else if response.hovered() {
            ORANGE_SOFT
        } else {
            Color32::TRANSPARENT
        };
        let border = if active && enabled {
            Stroke::new(1.1_f32, ORANGE_PRIMARY)
        } else if response.hovered() && enabled {
            Stroke::new(1.0_f32, ORANGE_BORDER)
        } else {
            Stroke::NONE
        };
        ui.painter().rect(rect, Rounding::same(6.0), bg, border);

        let pal = if enabled { FluentPalette::active() } else { FluentPalette::disabled() };
        let icon_rect = Rect::from_center_size(
            Pos2::new(rect.min.x + 7.0 + icon_sz * 0.5, rect.center().y),
            Vec2::splat(icon_sz),
        );
        paint_fluent_icon(ui.painter(), icon_rect, icon, &pal);

        if let Some(txt) = label {
            let fg = if !enabled {
                Color32::from_rgb(180, 182, 188)
            } else if active || response.hovered() {
                ORANGE_DARK
            } else {
                INK_DARK
            };
            ui.painter().text(
                Pos2::new(icon_rect.max.x + 6.0, rect.center().y),
                egui::Align2::LEFT_CENTER,
                txt,
                egui::FontId::proportional(12.0),
                fg,
            );
        }
    }

    response.on_hover_text(tooltip)
}

/// Primary vibrant Orange CTA button with crisp white Fluent icon.
pub fn primary_orange_button(
    ui: &mut Ui,
    icon: ToolIcon,
    label: &str,
    width: f32,
    enabled: bool,
) -> Response {
    let desired = Vec2::new(width, 33.0);
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, response) = ui.allocate_exact_size(desired, sense);

    if ui.is_rect_visible(rect) {
        let bg = if !enabled {
            Color32::from_rgb(228, 204, 188)
        } else if response.is_pointer_button_down_on() {
            Color32::from_rgb(154, 52, 18)
        } else if response.hovered() {
            ORANGE_DARK
        } else {
            ORANGE_PRIMARY
        };
        ui.painter().rect(rect, Rounding::same(7.0), bg, Stroke::NONE);

        let galley = ui.fonts(|f| {
            f.layout_no_wrap(label.to_string(), egui::FontId::proportional(13.0), Color32::WHITE)
        });
        let total_w = 18.0 + 7.0 + galley.size().x;
        let start_x = rect.center().x - total_w * 0.5;
        let icon_rect = Rect::from_center_size(
            Pos2::new(start_x + 9.0, rect.center().y),
            Vec2::splat(17.0),
        );
        paint_fluent_icon(ui.painter(), icon_rect, icon, &FluentPalette::white_on_orange());
        ui.painter().galley(
            Pos2::new(start_x + 25.0, rect.center().y - galley.size().y * 0.5),
            galley,
            Color32::WHITE,
        );
    }
    response
}

/// Draw a classic Microsoft Word Fluent filled paper sheet with folded dog-ear top-right corner.
fn draw_fluent_sheet(p: &egui::Painter, rect: Rect, pal: &FluentPalette, corner_fill: Color32) {
    let w = rect.width();
    let h = rect.height();
    let fold = (w * 0.28).min(h * 0.25);
    let pts = vec![
        rect.min,
        Pos2::new(rect.max.x - fold, rect.min.y),
        Pos2::new(rect.max.x, rect.min.y + fold),
        rect.max,
        Pos2::new(rect.min.x, rect.max.y),
    ];
    // Soft paper drop shadow
    p.rect_filled(
        rect.translate(Vec2::new(0.8, 1.0)),
        Rounding::same(2.0),
        Color32::from_rgba_unmultiplied(15, 23, 42, 22),
    );
    p.add(egui::Shape::convex_polygon(pts.clone(), pal.paper, Stroke::new(1.25_f32, pal.outline)));
    // Folded corner triangle
    let ear = vec![
        Pos2::new(rect.max.x - fold, rect.min.y),
        Pos2::new(rect.max.x, rect.min.y + fold),
        Pos2::new(rect.max.x - fold, rect.min.y + fold),
    ];
    p.add(egui::Shape::convex_polygon(ear, corner_fill, Stroke::new(1.0_f32, pal.outline)));
}

fn paint_fluent_icon(p: &egui::Painter, r: Rect, icon: ToolIcon, pal: &FluentPalette) {
    let w = r.width();
    let h = r.height();
    let pt = |u: f32, v: f32| Pos2::new(r.min.x + u * w, r.min.y + v * h);
    let outline = Stroke::new(1.3_f32, pal.outline);
    let thin = Stroke::new(1.1_f32, pal.line_muted);
    let blue_s = Stroke::new(1.5_f32, pal.blue);
    let orange_s = Stroke::new(1.6_f32, pal.orange);

    match icon {
        ToolIcon::OpenFolder => {
            // Classic Office Fluent golden-amber filled folder with lighter front flap
            let back = vec![
                pt(0.08, 0.20), pt(0.42, 0.20), pt(0.52, 0.32),
                pt(0.92, 0.32), pt(0.92, 0.84), pt(0.08, 0.84),
            ];
            p.add(egui::Shape::convex_polygon(back, pal.gold, Stroke::new(1.2_f32, ORANGE_DARK)));
            let front = Rect::from_min_max(pt(0.08, 0.38), pt(0.92, 0.85));
            p.rect(front, Rounding::same(2.5), pal.gold_light, Stroke::new(1.2_f32, pal.orange));
            p.line_segment([pt(0.20, 0.54), pt(0.80, 0.54)], Stroke::new(1.2_f32, pal.orange_light));
        }

        ToolIcon::Print => {
            // Fluent Printer: filled slate/blue body, white top & bottom printed sheet with blue lines & green LED
            let top_paper = Rect::from_min_max(pt(0.24, 0.08), pt(0.76, 0.38));
            p.rect(top_paper, Rounding::same(1.5), pal.paper, outline);
            let body = Rect::from_min_max(pt(0.08, 0.34), pt(0.92, 0.72));
            p.rect(body, Rounding::same(3.5), pal.blue, Stroke::new(1.1_f32, pal.outline));
            p.circle_filled(pt(0.79, 0.47), w * 0.06, pal.green);
            let out_paper = Rect::from_min_max(pt(0.24, 0.56), pt(0.76, 0.92));
            p.rect(out_paper, Rounding::same(1.5), pal.paper, outline);
            p.line_segment([pt(0.34, 0.69), pt(0.66, 0.69)], Stroke::new(1.2_f32, pal.blue_light));
            p.line_segment([pt(0.34, 0.80), pt(0.58, 0.80)], thin);
        }

        ToolIcon::PrintPreview => {
            // Fluent sheet + soft sky-blue magnifying glass lens with orange handle
            draw_fluent_sheet(p, Rect::from_min_max(pt(0.12, 0.08), pt(0.72, 0.86)), pal, pal.blue_tint);
            p.line_segment([pt(0.22, 0.32), pt(0.56, 0.32)], Stroke::new(1.3_f32, pal.blue_light));
            p.line_segment([pt(0.22, 0.47), pt(0.50, 0.47)], thin);
            p.line_segment([pt(0.22, 0.62), pt(0.42, 0.62)], thin);
            p.circle_filled(pt(0.66, 0.64), w * 0.21, pal.blue_tint);
            p.circle_stroke(pt(0.66, 0.64), w * 0.21, Stroke::new(1.6_f32, pal.orange));
            p.line_segment([pt(0.81, 0.79), pt(0.94, 0.92)], Stroke::new(2.3_f32, pal.orange));
        }

        ToolIcon::PrevPage => {
            p.add(egui::Shape::line(vec![pt(0.64, 0.18), pt(0.30, 0.50), pt(0.64, 0.82)], Stroke::new(2.0_f32, pal.outline)));
        }

        ToolIcon::NextPage => {
            p.add(egui::Shape::line(vec![pt(0.36, 0.18), pt(0.70, 0.50), pt(0.36, 0.82)], Stroke::new(2.0_f32, pal.outline)));
        }

        ToolIcon::ZoomOut => {
            p.circle_filled(pt(0.44, 0.44), w * 0.30, pal.blue_tint);
            p.circle_stroke(pt(0.44, 0.44), w * 0.30, blue_s);
            p.line_segment([pt(0.28, 0.44), pt(0.60, 0.44)], orange_s);
            p.line_segment([pt(0.66, 0.66), pt(0.90, 0.90)], Stroke::new(2.3_f32, pal.outline));
        }

        ToolIcon::ZoomIn => {
            p.circle_filled(pt(0.44, 0.44), w * 0.30, pal.blue_tint);
            p.circle_stroke(pt(0.44, 0.44), w * 0.30, blue_s);
            p.line_segment([pt(0.28, 0.44), pt(0.60, 0.44)], orange_s);
            p.line_segment([pt(0.44, 0.28), pt(0.44, 0.60)], orange_s);
            p.line_segment([pt(0.66, 0.66), pt(0.90, 0.90)], Stroke::new(2.3_f32, pal.outline));
        }

        ToolIcon::FitWidth => {
            p.rect(Rect::from_min_max(pt(0.14, 0.16), pt(0.86, 0.84)), Rounding::same(2.5), pal.paper, outline);
            p.line_segment([pt(0.24, 0.50), pt(0.76, 0.50)], orange_s);
            p.add(egui::Shape::line(vec![pt(0.36, 0.36), pt(0.22, 0.50), pt(0.36, 0.64)], orange_s));
            p.add(egui::Shape::line(vec![pt(0.64, 0.36), pt(0.78, 0.50), pt(0.64, 0.64)], orange_s));
        }

        ToolIcon::FitOnePage => {
            // Classic Word Fluent "One Page" fit icon: single full sheet with orange vertical+horizontal fit frame
            draw_fluent_sheet(p, Rect::from_min_max(pt(0.18, 0.08), pt(0.82, 0.92)), pal, pal.orange_tint);
            p.line_segment([pt(0.30, 0.36), pt(0.70, 0.36)], Stroke::new(1.3_f32, pal.blue));
            p.line_segment([pt(0.30, 0.52), pt(0.66, 0.52)], thin);
            p.line_segment([pt(0.30, 0.68), pt(0.60, 0.68)], thin);
            // Corner fit brackets in Orange
            p.add(egui::Shape::line(vec![pt(0.10, 0.24), pt(0.10, 0.06), pt(0.26, 0.06)], orange_s));
            p.add(egui::Shape::line(vec![pt(0.90, 0.76), pt(0.90, 0.94), pt(0.74, 0.94)], orange_s));
        }

        ToolIcon::FitTwoPages => {
            // Classic Word Fluent "Multiple / Two Full Pages" icon: two full sheets side by side with fit brackets
            p.rect(Rect::from_min_max(pt(0.08, 0.14), pt(0.47, 0.86)), Rounding::same(2.0), pal.paper, outline);
            p.rect(Rect::from_min_max(pt(0.53, 0.14), pt(0.92, 0.86)), Rounding::same(2.0), pal.paper, outline);
            p.line_segment([pt(0.15, 0.34), pt(0.40, 0.34)], Stroke::new(1.3_f32, pal.blue));
            p.line_segment([pt(0.60, 0.34), pt(0.85, 0.34)], Stroke::new(1.3_f32, pal.blue));
            p.line_segment([pt(0.15, 0.52), pt(0.38, 0.52)], thin);
            p.line_segment([pt(0.60, 0.52), pt(0.83, 0.52)], thin);
            p.line_segment([pt(0.15, 0.70), pt(0.34, 0.70)], thin);
            p.line_segment([pt(0.60, 0.70), pt(0.79, 0.70)], thin);
            // Orange top-left & bottom-right fit brackets
            p.add(egui::Shape::line(vec![pt(0.04, 0.28), pt(0.04, 0.08), pt(0.20, 0.08)], orange_s));
            p.add(egui::Shape::line(vec![pt(0.96, 0.72), pt(0.96, 0.92), pt(0.80, 0.92)], orange_s));
        }

        ToolIcon::HandPan => {
            // Soft warm filled Fluent hand palm + rounded fingers
            let palm = Rect::from_min_max(pt(0.26, 0.44), pt(0.78, 0.88));
            p.rect(palm, Rounding::same(5.5), pal.orange_tint, outline);
            for (fx, top_y) in [(0.34, 0.18), (0.47, 0.12), (0.60, 0.16), (0.72, 0.25)] {
                let finger = Rect::from_min_max(pt(fx - 0.05, top_y), pt(fx + 0.05, 0.48));
                p.rect(finger, Rounding::same(2.5), pal.orange_tint, outline);
            }
            p.line_segment([pt(0.26, 0.66), pt(0.14, 0.50)], Stroke::new(2.0_f32, pal.outline));
        }

        ToolIcon::SelectText => {
            // Fluent Word I-beam / T in Word Blue + filled Orange selection pointer
            p.rect_filled(Rect::from_min_max(pt(0.12, 0.24), pt(0.62, 0.46)), Rounding::same(2.0), pal.blue_tint);
            p.line_segment([pt(0.18, 0.16), pt(0.60, 0.16)], Stroke::new(1.8_f32, pal.blue));
            p.line_segment([pt(0.39, 0.16), pt(0.39, 0.82)], Stroke::new(1.8_f32, pal.blue));
            p.line_segment([pt(0.28, 0.82), pt(0.50, 0.82)], Stroke::new(1.5_f32, pal.blue));
            let arrow = vec![pt(0.60, 0.44), pt(0.60, 0.88), pt(0.73, 0.75), pt(0.90, 0.75)];
            p.add(egui::Shape::convex_polygon(arrow, pal.orange, Stroke::new(1.0_f32, ORANGE_DARK)));
        }

        ToolIcon::CropFormula => {
            // Fluent Math Equation tile: soft orange frame + crisp blue Sigma
            p.rect(Rect::from_min_max(pt(0.14, 0.14), pt(0.86, 0.86)), Rounding::same(4.0), pal.orange_tint, Stroke::new(1.4_f32, pal.orange));
            p.add(egui::Shape::line(
                vec![pt(0.68, 0.30), pt(0.32, 0.30), pt(0.52, 0.50), pt(0.32, 0.70), pt(0.68, 0.70)],
                Stroke::new(2.0_f32, pal.blue),
            ));
        }

        ToolIcon::ReadMode => {
            // Classic Microsoft Word "Read Mode" open book: cream/white pages, blue spine & header lines
            let left_pg = Rect::from_min_max(pt(0.08, 0.16), pt(0.50, 0.84));
            let right_pg = Rect::from_min_max(pt(0.50, 0.16), pt(0.92, 0.84));
            p.rect(left_pg, Rounding { nw: 3.0, sw: 3.0, ne: 0.0, se: 0.0 }, pal.paper, outline);
            p.rect(right_pg, Rounding { ne: 3.0, se: 3.0, nw: 0.0, sw: 0.0 }, pal.paper_back, outline);
            p.line_segment([pt(0.50, 0.16), pt(0.50, 0.84)], Stroke::new(1.8_f32, pal.blue));
            for (y, is_hdr) in [(0.32, true), (0.48, false), (0.64, false)] {
                let st = if is_hdr { Stroke::new(1.5_f32, pal.orange) } else { Stroke::new(1.2_f32, pal.blue_light) };
                p.line_segment([pt(0.17, y), pt(0.41, y)], st);
                p.line_segment([pt(0.59, y), pt(0.83, y)], st);
            }
        }

        ToolIcon::Reflow => {
            // Fluent document sheet with bold Orange/Blue 'A/T' reflow badge
            draw_fluent_sheet(p, Rect::from_min_max(pt(0.16, 0.08), pt(0.84, 0.90)), pal, pal.orange_tint);
            p.rect_filled(Rect::from_min_max(pt(0.28, 0.34), pt(0.72, 0.78)), Rounding::same(3.0), pal.orange_tint);
            p.line_segment([pt(0.35, 0.44), pt(0.65, 0.44)], Stroke::new(2.0_f32, pal.orange));
            p.line_segment([pt(0.50, 0.44), pt(0.50, 0.74)], Stroke::new(2.0_f32, pal.orange));
        }

        ToolIcon::ReverseView => {
            // Two filled mini sheets top & bottom + bold Orange upward arrow
            p.rect(Rect::from_min_max(pt(0.16, 0.10), pt(0.84, 0.42)), Rounding::same(2.0), pal.paper_back, outline);
            p.rect(Rect::from_min_max(pt(0.16, 0.58), pt(0.84, 0.90)), Rounding::same(2.0), pal.paper, outline);
            p.line_segment([pt(0.50, 0.82), pt(0.50, 0.20)], Stroke::new(2.1_f32, pal.orange));
            p.add(egui::Shape::line(vec![pt(0.34, 0.36), pt(0.50, 0.18), pt(0.66, 0.36)], Stroke::new(2.0_f32, pal.orange)));
        }

        ToolIcon::VisualMode => {
            // Fluent Word "Page Color" sheet with colorful Orange/Blue paint bucket & droplet
            draw_fluent_sheet(p, Rect::from_min_max(pt(0.14, 0.08), pt(0.76, 0.86)), pal, pal.gold_light);
            let bucket = vec![pt(0.56, 0.38), pt(0.78, 0.60), pt(0.56, 0.82), pt(0.34, 0.60)];
            p.add(egui::Shape::convex_polygon(bucket, pal.orange_light, Stroke::new(1.3_f32, pal.orange)));
            p.circle_filled(pt(0.84, 0.76), w * 0.11, pal.blue_light);
            p.circle_stroke(pt(0.84, 0.76), w * 0.11, Stroke::new(1.0_f32, pal.blue));
        }

        ToolIcon::TextViewer => {
            // Fluent document with blue text lines + crisp green/orange eye badge at bottom-right
            draw_fluent_sheet(p, Rect::from_min_max(pt(0.12, 0.08), pt(0.74, 0.86)), pal, pal.blue_tint);
            p.line_segment([pt(0.22, 0.32), pt(0.58, 0.32)], Stroke::new(1.4_f32, pal.blue));
            p.line_segment([pt(0.22, 0.48), pt(0.54, 0.48)], thin);
            p.line_segment([pt(0.22, 0.64), pt(0.42, 0.64)], thin);
            let eye = vec![pt(0.42, 0.72), pt(0.68, 0.56), pt(0.94, 0.72), pt(0.68, 0.88)];
            p.add(egui::Shape::convex_polygon(eye, pal.orange_tint, Stroke::new(1.4_f32, pal.orange)));
            p.circle_filled(pt(0.68, 0.72), w * 0.09, pal.orange);
        }

        ToolIcon::RotateView => {
            // Fluent Word "Orientation" icon: portrait back sheet + landscape front sheet + curved Orange arrow
            p.rect(Rect::from_min_max(pt(0.12, 0.10), pt(0.52, 0.68)), Rounding::same(2.0), pal.paper_back, outline);
            p.rect(Rect::from_min_max(pt(0.32, 0.46), pt(0.90, 0.88)), Rounding::same(2.0), pal.paper, Stroke::new(1.3_f32, pal.blue));
            p.line_segment([pt(0.42, 0.60), pt(0.78, 0.60)], Stroke::new(1.2_f32, pal.blue_light));
            p.line_segment([pt(0.42, 0.73), pt(0.70, 0.73)], thin);
            p.add(egui::Shape::line(vec![pt(0.58, 0.16), pt(0.78, 0.22), pt(0.76, 0.40)], Stroke::new(1.8_f32, pal.orange)));
            p.add(egui::Shape::line(vec![pt(0.67, 0.33), pt(0.76, 0.41), pt(0.85, 0.32)], Stroke::new(1.5_f32, pal.orange)));
        }

        ToolIcon::LayoutSingle => {
            p.rect(Rect::from_min_max(pt(0.20, 0.08), pt(0.80, 0.92)), Rounding::same(2.0), pal.paper, outline);
            p.line_segment([pt(0.32, 0.30), pt(0.68, 0.30)], Stroke::new(1.4_f32, pal.blue));
            p.line_segment([pt(0.32, 0.50), pt(0.68, 0.50)], thin);
            p.line_segment([pt(0.32, 0.70), pt(0.58, 0.70)], thin);
        }

        ToolIcon::LayoutContinuous => {
            p.rect(Rect::from_min_max(pt(0.20, 0.06), pt(0.80, 0.60)), Rounding::same(2.0), pal.paper, outline);
            p.line_segment([pt(0.32, 0.26), pt(0.68, 0.26)], Stroke::new(1.4_f32, pal.orange));
            p.line_segment([pt(0.32, 0.42), pt(0.64, 0.42)], thin);
            p.rect(Rect::from_min_max(pt(0.20, 0.70), pt(0.80, 0.94)), Rounding::same(1.5), pal.paper_back, outline);
        }

        ToolIcon::LayoutFacing => {
            p.rect(Rect::from_min_max(pt(0.08, 0.14), pt(0.47, 0.86)), Rounding::same(2.0), pal.paper, outline);
            p.rect(Rect::from_min_max(pt(0.53, 0.14), pt(0.92, 0.86)), Rounding::same(2.0), pal.paper, outline);
            p.line_segment([pt(0.16, 0.36), pt(0.39, 0.36)], Stroke::new(1.3_f32, pal.blue_light));
            p.line_segment([pt(0.61, 0.36), pt(0.84, 0.36)], Stroke::new(1.3_f32, pal.blue_light));
            p.line_segment([pt(0.16, 0.56), pt(0.37, 0.56)], thin);
            p.line_segment([pt(0.61, 0.56), pt(0.82, 0.56)], thin);
        }

        ToolIcon::LayoutContinuousFacing => {
            for rbox in [
                Rect::from_min_max(pt(0.10, 0.08), pt(0.46, 0.52)),
                Rect::from_min_max(pt(0.54, 0.08), pt(0.90, 0.52)),
                Rect::from_min_max(pt(0.10, 0.60), pt(0.46, 0.92)),
                Rect::from_min_max(pt(0.54, 0.60), pt(0.90, 0.92)),
            ] {
                p.rect(rbox, Rounding::same(1.5), pal.paper, outline);
            }
            p.line_segment([pt(0.16, 0.24), pt(0.40, 0.24)], Stroke::new(1.2_f32, pal.blue_light));
            p.line_segment([pt(0.60, 0.24), pt(0.84, 0.24)], Stroke::new(1.2_f32, pal.blue_light));
        }

        ToolIcon::LayoutCover => {
            p.rect(Rect::from_min_max(pt(0.12, 0.08), pt(0.48, 0.48)), Rounding::same(1.5), pal.orange_tint, Stroke::new(1.2_f32, pal.orange));
            p.rect(Rect::from_min_max(pt(0.12, 0.56), pt(0.48, 0.92)), Rounding::same(1.5), pal.paper, outline);
            p.rect(Rect::from_min_max(pt(0.54, 0.56), pt(0.90, 0.92)), Rounding::same(1.5), pal.paper, outline);
        }

        ToolIcon::LayoutSplit => {
            // Classic Word "Split Window" icon
            p.rect(Rect::from_min_max(pt(0.10, 0.12), pt(0.90, 0.88)), Rounding::same(2.0), pal.paper, outline);
            p.rect_filled(Rect::from_min_max(pt(0.12, 0.14), pt(0.88, 0.46)), Rounding::same(1.0), pal.blue_tint);
            p.line_segment([pt(0.06, 0.50), pt(0.94, 0.50)], Stroke::new(2.0_f32, pal.orange));
            p.line_segment([pt(0.50, 0.08), pt(0.50, 0.92)], Stroke::new(1.2_f32, pal.outline));
        }

        ToolIcon::AutoScroll => {
            draw_fluent_sheet(p, Rect::from_min_max(pt(0.16, 0.08), pt(0.84, 0.90)), pal, pal.blue_tint);
            p.add(egui::Shape::line(vec![pt(0.36, 0.46), pt(0.50, 0.32), pt(0.64, 0.46)], Stroke::new(1.9_f32, pal.orange)));
            p.add(egui::Shape::line(vec![pt(0.36, 0.62), pt(0.50, 0.76), pt(0.64, 0.62)], Stroke::new(1.9_f32, pal.blue)));
        }

        ToolIcon::AssistantLoupe => {
            // Fluent Loupe: soft orange selection box + sky-blue filled glass magnifier
            p.rect(Rect::from_min_max(pt(0.10, 0.10), pt(0.54, 0.54)), Rounding::same(2.0), pal.orange_tint, Stroke::new(1.3_f32, pal.orange));
            p.circle_filled(pt(0.58, 0.56), w * 0.25, pal.blue_tint);
            p.circle_stroke(pt(0.58, 0.56), w * 0.25, Stroke::new(1.6_f32, pal.blue));
            p.line_segment([pt(0.76, 0.74), pt(0.92, 0.90)], Stroke::new(2.4_f32, pal.outline));
        }

        ToolIcon::ReadAloud => {
            // Fluent Microsoft Word "Read Aloud" icon: filled orange speaker + blue sound waves
            let body = vec![
                pt(0.12, 0.36), pt(0.36, 0.36), pt(0.64, 0.14),
                pt(0.64, 0.86), pt(0.36, 0.64), pt(0.12, 0.64),
            ];
            p.add(egui::Shape::convex_polygon(body, pal.orange_light, Stroke::new(1.3_f32, pal.orange)));
            p.add(egui::Shape::line(vec![pt(0.74, 0.36), pt(0.82, 0.50), pt(0.74, 0.64)], Stroke::new(1.6_f32, pal.blue)));
            p.add(egui::Shape::line(vec![pt(0.84, 0.24), pt(0.94, 0.50), pt(0.84, 0.76)], Stroke::new(1.5_f32, pal.blue_light)));
        }

        ToolIcon::WordCount => {
            // Classic Microsoft Word "Word Count" icon: white page with blue '123/AB' + orange mini counter tile
            p.rect(Rect::from_min_max(pt(0.08, 0.12), pt(0.74, 0.68)), Rounding::same(2.5), pal.paper, outline);
            p.text(pt(0.40, 0.38), egui::Align2::CENTER_CENTER, "AB", egui::FontId::proportional(h * 0.34), pal.blue);
            p.rect(Rect::from_min_max(pt(0.46, 0.46), pt(0.92, 0.92)), Rounding::same(3.0), pal.orange, Stroke::new(1.1_f32, ORANGE_DARK));
            p.text(pt(0.69, 0.69), egui::Align2::CENTER_CENTER, "12", egui::FontId::proportional(h * 0.28), Color32::WHITE);
        }

        ToolIcon::ViewSetting => {
            // Fluent document + crisp filled Orange gear badge
            draw_fluent_sheet(p, Rect::from_min_max(pt(0.12, 0.08), pt(0.72, 0.86)), pal, pal.blue_tint);
            p.line_segment([pt(0.22, 0.32), pt(0.56, 0.32)], Stroke::new(1.3_f32, pal.blue_light));
            p.line_segment([pt(0.22, 0.48), pt(0.50, 0.48)], thin);
            let gc = pt(0.74, 0.72);
            p.circle_filled(gc, w * 0.22, pal.orange);
            p.circle_stroke(gc, w * 0.22, Stroke::new(1.0_f32, ORANGE_DARK));
            p.circle_filled(gc, w * 0.08, Color32::WHITE);
        }

        ToolIcon::SplitPages => {
            p.rect(Rect::from_min_max(pt(0.08, 0.14), pt(0.44, 0.86)), Rounding::same(2.0), pal.paper, outline);
            p.rect(Rect::from_min_max(pt(0.56, 0.14), pt(0.92, 0.86)), Rounding::same(2.0), pal.paper, outline);
            p.line_segment([pt(0.50, 0.08), pt(0.50, 0.92)], Stroke::new(2.0_f32, pal.orange));
        }

        ToolIcon::MergePdf => {
            p.rect(Rect::from_min_max(pt(0.10, 0.12), pt(0.64, 0.70)), Rounding::same(2.0), pal.paper_back, outline);
            p.rect(Rect::from_min_max(pt(0.34, 0.28), pt(0.90, 0.88)), Rounding::same(2.0), pal.paper, Stroke::new(1.3_f32, pal.blue));
            p.circle_filled(pt(0.62, 0.58), w * 0.16, pal.green_tint);
            p.line_segment([pt(0.62, 0.48), pt(0.62, 0.68)], Stroke::new(1.7_f32, pal.green));
            p.line_segment([pt(0.52, 0.58), pt(0.72, 0.58)], Stroke::new(1.7_f32, pal.green));
        }

        ToolIcon::RotateCw => {
            let center = pt(0.50, 0.52);
            let rad = w * 0.34;
            let mut pts = Vec::new();
            for i in 0..=16 {
                let ang = -std::f32::consts::FRAC_PI_2 + (i as f32 / 16.0) * (std::f32::consts::PI * 1.55);
                pts.push(Pos2::new(center.x + rad * ang.cos(), center.y + rad * ang.sin()));
            }
            p.add(egui::Shape::line(pts, Stroke::new(2.0_f32, pal.orange)));
            p.add(egui::Shape::line(vec![pt(0.52, 0.06), pt(0.70, 0.20), pt(0.50, 0.32)], Stroke::new(1.7_f32, pal.orange)));
        }

        ToolIcon::ExportWord => {
            // Unmistakable Classic Microsoft Word Fluent App Icon!
            // Layered blue document strips on right + vibrant Royal Word Blue 'W' square tile on left
            let doc_bg = Rect::from_min_max(pt(0.32, 0.10), pt(0.92, 0.90));
            p.rect(doc_bg, Rounding::same(3.0), pal.blue_tint, Stroke::new(1.1_f32, pal.blue));
            p.rect_filled(Rect::from_min_max(pt(0.34, 0.12), pt(0.90, 0.32)), Rounding::same(1.5), pal.blue_light);
            p.line_segment([pt(0.54, 0.46), pt(0.84, 0.46)], Stroke::new(1.4_f32, pal.blue));
            p.line_segment([pt(0.54, 0.62), pt(0.84, 0.62)], Stroke::new(1.4_f32, pal.blue));
            p.line_segment([pt(0.54, 0.78), pt(0.76, 0.78)], Stroke::new(1.4_f32, pal.blue_light));

            let tile = Rect::from_min_max(pt(0.06, 0.24), pt(0.58, 0.76));
            p.rect_filled(tile, Rounding::same(3.0), pal.blue);
            p.text(tile.center(), egui::Align2::CENTER_CENTER, "W", egui::FontId::proportional(h * 0.38), Color32::WHITE);
        }

        ToolIcon::SidebarLeft => {
            p.rect(Rect::from_min_max(pt(0.10, 0.14), pt(0.90, 0.86)), Rounding::same(2.5), pal.paper, outline);
            p.rect_filled(Rect::from_min_max(pt(0.12, 0.16), pt(0.38, 0.84)), Rounding::same(1.5), pal.orange_tint);
            p.line_segment([pt(0.38, 0.14), pt(0.38, 0.86)], Stroke::new(1.4_f32, pal.orange));
        }

        ToolIcon::ToolsRight => {
            p.rect(Rect::from_min_max(pt(0.10, 0.14), pt(0.90, 0.86)), Rounding::same(2.5), pal.paper, outline);
            p.rect_filled(Rect::from_min_max(pt(0.62, 0.16), pt(0.88, 0.84)), Rounding::same(1.5), pal.orange_tint);
            p.line_segment([pt(0.62, 0.14), pt(0.62, 0.86)], Stroke::new(1.4_f32, pal.orange));
        }

        ToolIcon::CancelStop => {
            p.rect_filled(Rect::from_min_max(pt(0.20, 0.20), pt(0.80, 0.80)), Rounding::same(2.5), pal.orange);
        }
    }
}
