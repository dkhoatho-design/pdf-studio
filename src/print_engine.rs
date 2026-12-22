//! Windows native Printing & Print Preview engine (100% permissive, built on Windows GDI/.NET).
//! Enumerates real installed Windows printers, renders accurate color/grayscale/orientation
//! preview sheets, and prints directly to any selected printer without requiring Adobe Reader.

use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};

use image::{DynamicImage, ImageFormat, RgbaImage};

use crate::page_range::parse_page_range;
use crate::pdf_engine::{get_pdf_info, render_page_rgba};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrintOrientation {
    Auto,
    Portrait,
    Landscape,
}

impl PrintOrientation {
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Tự động theo trang PDF",
            Self::Portrait => "Dọc (Portrait)",
            Self::Landscape => "Ngang (Landscape)",
        }
    }
}

#[derive(Debug, Clone)]
pub struct PrintSettings {
    pub printer_name: String,
    pub page_spec: String,
    pub copies: u16,
    pub orientation: PrintOrientation,
    pub grayscale: bool,
    pub fit_to_page: bool,
}

impl Default for PrintSettings {
    fn default() -> Self {
        Self {
            printer_name: String::new(),
            page_spec: String::new(),
            copies: 1,
            orientation: PrintOrientation::Auto,
            grayscale: false,
            fit_to_page: true,
        }
    }
}

#[derive(Debug, Clone)]
pub struct PrinterList {
    pub default_printer: String,
    pub printers: Vec<String>,
}

/// Enumerate installed Windows printers with the default printer first.
pub fn list_installed_printers() -> PrinterList {
    let script = r#"
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
Add-Type -AssemblyName System.Drawing
$ps = New-Object System.Drawing.Printing.PrinterSettings
Write-Output ("__DEFAULT__:" + $ps.PrinterName)
foreach ($p in [System.Drawing.Printing.PrinterSettings]::InstalledPrinters) {
    Write-Output $p
}
"#;
    let mut cmd = Command::new("powershell.exe");
    cmd.args(["-NoProfile", "-NonInteractive", "-Command", script]);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);

    if let Ok(out) = cmd.output() {
        if out.status.success() {
            let stdout = String::from_utf8_lossy(&out.stdout);
            let mut default_printer = String::new();
            let mut printers = Vec::new();
            for line in stdout.lines() {
                let t = line.trim();
                if let Some(def) = t.strip_prefix("__DEFAULT__:") {
                    default_printer = def.trim().to_string();
                } else if !t.is_empty() {
                    printers.push(t.to_string());
                }
            }
            if default_printer.is_empty() {
                if let Some(first) = printers.first() {
                    default_printer = first.clone();
                }
            }
            return PrinterList {
                default_printer,
                printers,
            };
        }
    }

    PrinterList {
        default_printer: "Microsoft Print to PDF".into(),
        printers: vec!["Microsoft Print to PDF".into()],
    }
}

/// Render a single page preview reflecting color/grayscale and orientation settings.
pub fn render_print_preview_page(
    pdf_path: &Path,
    page_index: usize,
    grayscale: bool,
    dpi: f32,
) -> Result<(RgbaImage, f64, f64), String> {
    let (rgba, w_pt, h_pt) = render_page_rgba(pdf_path, page_index, dpi)?;
    if grayscale {
        let gray = DynamicImage::ImageRgba8(rgba).grayscale().to_rgba8();
        Ok((gray, w_pt, h_pt))
    } else {
        Ok((rgba, w_pt, h_pt))
    }
}

/// Print selected PDF pages directly to the chosen Windows printer at 300 DPI.
pub fn print_pdf_pages<F>(
    pdf_path: &Path,
    settings: &PrintSettings,
    cancel_flag: &AtomicBool,
    mut on_progress: F,
) -> Result<usize, String>
where
    F: FnMut(usize, usize, String),
{
    if settings.printer_name.trim().is_empty() {
        return Err("Chưa chọn máy in.".into());
    }
    let info = get_pdf_info(pdf_path)?;
    let indices = parse_page_range(&settings.page_spec, info.page_count)?;
    let total = indices.len();

    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp_dir = std::env::temp_dir().join(format!("pdf_math_print_{}_{}", std::process::id(), stamp));
    std::fs::create_dir_all(&tmp_dir).map_err(|e| format!("Không tạo được thư mục in tạm: {}", e))?;

    let mut page_files: Vec<(PathBuf, bool)> = Vec::with_capacity(total);

    for (step, &page_idx) in indices.iter().enumerate() {
        if cancel_flag.load(Ordering::Relaxed) {
            let _ = std::fs::remove_dir_all(&tmp_dir);
            return Err("CANCELLED".into());
        }
        on_progress(
            step + 1,
            total + 1,
            format!("Đang chuẩn bị trang in {} ({}/{})...", page_idx + 1, step + 1, total),
        );

        let (rgba, w_pt, h_pt) = render_print_preview_page(pdf_path, page_idx, settings.grayscale, 300.0)?;
        let is_landscape = match settings.orientation {
            PrintOrientation::Auto => w_pt > h_pt,
            PrintOrientation::Portrait => false,
            PrintOrientation::Landscape => true,
        };

        let file_path = tmp_dir.join(format!("page_{:04}.png", step + 1));
        let mut buf = Vec::new();
        DynamicImage::ImageRgba8(rgba)
            .write_to(&mut Cursor::new(&mut buf), ImageFormat::Png)
            .map_err(|e| format!("Lỗi tạo ảnh trang in: {}", e))?;
        std::fs::write(&file_path, buf).map_err(|e| e.to_string())?;
        page_files.push((file_path, is_landscape));
    }

    if cancel_flag.load(Ordering::Relaxed) {
        let _ = std::fs::remove_dir_all(&tmp_dir);
        return Err("CANCELLED".into());
    }

    on_progress(
        total + 1,
        total + 1,
        format!("Đang gửi {} trang tới máy in '{}'...", total, settings.printer_name),
    );

    // Build PowerShell manifest for System.Drawing.Printing.PrintDocument
    let manifest_path = tmp_dir.join("manifest.txt");
    let mut manifest = String::new();
    for (p, land) in &page_files {
        manifest.push_str(&format!("{}|{}\n", p.to_string_lossy(), if *land { "1" } else { "0" }));
    }
    std::fs::write(&manifest_path, manifest).map_err(|e| e.to_string())?;

    let printer_esc = settings.printer_name.replace('\'', "''");
    let manifest_esc = manifest_path.to_string_lossy().replace('\'', "''");
    let copies = settings.copies.clamp(1, 99);
    let fit_flag = if settings.fit_to_page { "$true" } else { "$false" };

    let ps_script = format!(
        r#"
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
$entries = Get-Content -Path '{manifest_esc}' -Encoding UTF8 | Where-Object {{ $_.Trim() -ne '' }}
$items = @()
foreach ($line in $entries) {{
    $parts = $line -split '\|'
    $items += [PSCustomObject]@{{ Path = $parts[0]; Landscape = ($parts[1] -eq '1') }}
}}
$script:idx = 0
$pd = New-Object System.Drawing.Printing.PrintDocument
$pd.DocumentName = 'PDF Math Studio'
$pd.PrinterSettings.PrinterName = '{printer_esc}'
if (-not $pd.PrinterSettings.IsValid) {{
    throw "May in '{printer_esc}' khong hop le hoac khong san sang."
}}
$pd.PrinterSettings.Copies = [int16]{copies}
$pd.PrintController = New-Object System.Drawing.Printing.StandardPrintController

$pd.add_QueryPageSettings({{
    param($sender, $e)
    if ($script:idx -lt $items.Count) {{
        $e.PageSettings.Landscape = $items[$script:idx].Landscape
    }}
}})

$pd.add_PrintPage({{
    param($sender, $e)
    $item = $items[$script:idx]
    $img = [System.Drawing.Image]::FromFile($item.Path)
    try {{
        $bounds = $e.PageBounds
        if ({fit_flag}) {{
            $ratioX = $bounds.Width / $img.Width
            $ratioY = $bounds.Height / $img.Height
            $ratio = [Math]::Min($ratioX, $ratioY)
            $w = [int]($img.Width * $ratio)
            $h = [int]($img.Height * $ratio)
            $x = $bounds.X + [int](($bounds.Width - $w) / 2)
            $y = $bounds.Y + [int](($bounds.Height - $h) / 2)
            $e.Graphics.DrawImage($img, $x, $y, $w, $h)
        }} else {{
            $w = [int]($img.Width * 100.0 / 300.0)
            $h = [int]($img.Height * 100.0 / 300.0)
            $e.Graphics.DrawImage($img, $bounds.X, $bounds.Y, $w, $h)
        }}
    }} finally {{
        $img.Dispose()
    }}
    $script:idx++
    $e.HasMorePages = ($script:idx -lt $items.Count)
}})

$pd.Print()
$pd.Dispose()
"#
    );

    let mut cmd = Command::new("powershell.exe");
    cmd.args(["-NoProfile", "-NonInteractive", "-Command", &ps_script]);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);

    let output = cmd
        .output()
        .map_err(|e| format!("Không khởi chạy được lệnh in Windows: {}", e))?;

    let _ = std::fs::remove_dir_all(&tmp_dir);

    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        return Err(format!("In thất bại: {}", err.trim()));
    }

    Ok(total)
}
