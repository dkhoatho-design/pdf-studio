#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! Single-file Warm-Orange Auto-Installer (`PDFStudio_Setup.exe`).
//! Embeds the full compressed app payload (`assets/payload.zip`) and installs:
//! - PDFStudio.exe + pdfium.dll + licenses + icons
//! - Desktop & Start Menu shortcuts (.lnk) with custom Orange app icon
//! - Windows Add/Remove Programs uninstall registration + Uninstall.cmd
//! - Optional ".pdf / .epub / .mobi / .docx Open With" Windows Explorer integration
//! - Automatic check & optional installation of Vietnamese OCR (Tesseract / Windows OCR)

use std::fs::{self, File};
use std::io::{self, Cursor};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{self, Receiver};

use eframe::egui::{
    self, Color32, ColorImage, FontData, FontDefinitions, FontFamily, RichText, Rounding, Stroke,
    TextureHandle, TextureOptions, Vec2,
};
use zip::ZipArchive;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const PAYLOAD_ZIP: &[u8] = include_bytes!("../../assets/payload.zip");
const APP_ICON_PNG: &[u8] = include_bytes!("../../assets/app_icon.png");

const ORANGE_PRIMARY: Color32 = Color32::from_rgb(234, 88, 12);
const ORANGE_DARK: Color32 = Color32::from_rgb(194, 65, 12);
const ORANGE_SOFT: Color32 = Color32::from_rgb(255, 247, 237);
const ORANGE_BORDER: Color32 = Color32::from_rgb(253, 186, 116);

#[derive(Debug, Clone)]
struct InstallConfig {
    target_dir: PathBuf,
    create_desktop_shortcut: bool,
    create_start_menu: bool,
    register_open_with: bool,
    auto_setup_ocr: bool,
    register_windows_uninstall: bool,
}

enum InstallMsg {
    Progress(f32, String),
    Log(String),
    Done(PathBuf),
    Error(String),
}

fn default_install_dir() -> PathBuf {
    std::env::var("LOCALAPPDATA")
        .map(|base| PathBuf::from(base).join("Programs").join("PDFStudio"))
        .unwrap_or_else(|_| PathBuf::from(r"C:\PDFStudio"))
}

fn extract_payload(target_dir: &Path, log: &mut impl FnMut(String)) -> Result<usize, String> {
    fs::create_dir_all(target_dir).map_err(|e| format!("Không tạo được thư mục cài đặt: {}", e))?;
    let reader = Cursor::new(PAYLOAD_ZIP);
    let mut archive = ZipArchive::new(reader).map_err(|e| format!("Gói cài đặt bị lỗi: {}", e))?;
    let count = archive.len();

    for i in 0..count {
        let mut entry = archive.by_index(i).map_err(|e| e.to_string())?;
        let Some(rel_path) = entry.enclosed_name().map(|p| p.to_path_buf()) else {
            continue;
        };
        let out_path = target_dir.join(&rel_path);
        if entry.is_dir() {
            fs::create_dir_all(&out_path).map_err(|e| e.to_string())?;
        } else {
            if let Some(parent) = out_path.parent() {
                fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            let mut outfile = File::create(&out_path)
                .map_err(|e| format!("Không ghi được tệp {}: {}", out_path.display(), e))?;
            io::copy(&mut entry, &mut outfile).map_err(|e| e.to_string())?;
            log(format!("Đã giải nén: {}", rel_path.display()));
        }
    }
    Ok(count)
}

fn write_uninstaller(target_dir: &Path) -> Result<PathBuf, String> {
    let uninstall_ps1 = target_dir.join("Uninstall.ps1");
    let uninstall_cmd = target_dir.join("Uninstall.cmd");
    let dir_esc = target_dir.to_string_lossy().replace('\'', "''");

    let ps_body = format!(
        r#"
$ErrorActionPreference = 'SilentlyContinue'
$installDir = '{dir_esc}'
Write-Host 'Dang go cai dat PDF Studio...' -ForegroundColor Yellow
Stop-Process -Name 'PDFStudio' -Force -ErrorAction SilentlyContinue
Start-Sleep -Milliseconds 400
Remove-Item -Force "$env:USERPROFILE\Desktop\PDF Studio.lnk" -ErrorAction SilentlyContinue
Remove-Item -Recurse -Force "$env:APPDATA\Microsoft\Windows\Start Menu\Programs\PDF Studio" -ErrorAction SilentlyContinue
Remove-Item -Recurse -Force "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\PDFStudio" -ErrorAction SilentlyContinue
Remove-Item -Recurse -Force "HKCU:\Software\Classes\Applications\PDFStudio.exe" -ErrorAction SilentlyContinue
Start-Process cmd.exe -ArgumentList "/c ping 127.0.0.1 -n 2 >nul & rmdir /s /q `"$installDir`"" -WindowStyle Hidden
Write-Host 'Da go cai dat PDF Studio thanh cong!' -ForegroundColor Green
"#
    );
    fs::write(&uninstall_ps1, ps_body).map_err(|e| e.to_string())?;

    let cmd_body = "@echo off\r\npowershell.exe -NoProfile -ExecutionPolicy Bypass -File \"%~dp0Uninstall.ps1\"\r\n";
    fs::write(&uninstall_cmd, cmd_body).map_err(|e| e.to_string())?;
    Ok(uninstall_cmd)
}

fn run_ps_hidden(script: &str) -> Result<String, String> {
    let mut cmd = Command::new("powershell.exe");
    cmd.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", script]);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    let out = cmd.output().map_err(|e| format!("Không chạy được PowerShell: {}", e))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn setup_windows_integration(cfg: &InstallConfig, uninstall_cmd: &Path, log: &mut impl FnMut(String)) -> Result<(), String> {
    let exe_path = cfg.target_dir.join("PDFStudio.exe");
    let icon_path = cfg.target_dir.join("app_icon.ico");
    let exe_esc = exe_path.to_string_lossy().replace('\'', "''");
    let dir_esc = cfg.target_dir.to_string_lossy().replace('\'', "''");
    let icon_esc = icon_path.to_string_lossy().replace('\'', "''");
    let uninst_esc = uninstall_cmd.to_string_lossy().replace('\'', "''");

    let mut script = String::from("$ErrorActionPreference = 'Stop'\n$ws = New-Object -ComObject WScript.Shell\n");

    if cfg.create_desktop_shortcut {
        script.push_str(&format!(
            r#"
$desk = [Environment]::GetFolderPath('Desktop')
$sc = $ws.CreateShortcut((Join-Path $desk 'PDF Studio.lnk'))
$sc.TargetPath = '{exe_esc}'
$sc.WorkingDirectory = '{dir_esc}'
$sc.IconLocation = '{icon_esc},0'
$sc.Description = 'PDF Studio - Trinh doc PDF, EPUB, MOBI, DOCX & Xuat Word OMML'
$sc.Save()
"#
        ));
        log("Đã tạo biểu tượng ngoài Desktop.".into());
    }

    if cfg.create_start_menu {
        script.push_str(&format!(
            r#"
$smDir = Join-Path ([Environment]::GetFolderPath('Programs')) 'PDF Studio'
New-Item -ItemType Directory -Force -Path $smDir | Out-Null
$sc2 = $ws.CreateShortcut((Join-Path $smDir 'PDF Studio.lnk'))
$sc2.TargetPath = '{exe_esc}'
$sc2.WorkingDirectory = '{dir_esc}'
$sc2.IconLocation = '{icon_esc},0'
$sc2.Save()
$scU = $ws.CreateShortcut((Join-Path $smDir 'Go cai dat PDF Studio.lnk'))
$scU.TargetPath = '{uninst_esc}'
$scU.WorkingDirectory = '{dir_esc}'
$scU.Save()
"#
        ));
        log("Đã tạo lối tắt trong Start Menu.".into());
    }

    if cfg.register_windows_uninstall {
        script.push_str(&format!(
            r#"
$uKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\PDFStudio'
New-Item -Path $uKey -Force | Out-Null
Set-ItemProperty -Path $uKey -Name 'DisplayName' -Value 'PDF Studio (Pure Rust)'
Set-ItemProperty -Path $uKey -Name 'DisplayVersion' -Value '3.0.0'
Set-ItemProperty -Path $uKey -Name 'Publisher' -Value 'PDF Studio (MIT License)'
Set-ItemProperty -Path $uKey -Name 'DisplayIcon' -Value '{icon_esc}'
Set-ItemProperty -Path $uKey -Name 'InstallLocation' -Value '{dir_esc}'
Set-ItemProperty -Path $uKey -Name 'UninstallString' -Value '"{uninst_esc}"'
Set-ItemProperty -Path $uKey -Name 'EstimatedSize' -Value 14500 -Type DWord
Set-ItemProperty -Path $uKey -Name 'NoModify' -Value 1 -Type DWord
Set-ItemProperty -Path $uKey -Name 'NoRepair' -Value 1 -Type DWord
"#
        ));
        log("Đã đăng ký Gỡ cài đặt trong Windows Apps & Features.".into());
    }

    if cfg.register_open_with {
        script.push_str(&format!(
            r#"
$appKey = 'HKCU:\Software\Classes\Applications\PDFStudio.exe\shell\open\command'
New-Item -Path $appKey -Force | Out-Null
Set-ItemProperty -Path $appKey -Name '(Default)' -Value '"{exe_esc}" "%1"'
foreach ($ext in @('.pdf', '.epub', '.mobi', '.docx')) {{
    $owKey = "HKCU:\Software\Classes\$ext\OpenWithList\PDFStudio.exe"
    New-Item -Path $owKey -Force | Out-Null
}}
"#
        ));
        log("Đã thêm tùy chọn 'Open With → PDF Studio' cho tệp .pdf, .epub, .mobi, .docx.".into());
    }

    run_ps_hidden(&script)?;
    Ok(())
}

fn check_and_setup_ocr(log: &mut impl FnMut(String)) {
    log("Đang kiểm tra bộ nhận dạng OCR tiếng Việt trên máy...".into());
    let check_script = r#"
$hasTess = (Get-Command tesseract -ErrorAction SilentlyContinue) -or (Test-Path 'C:\Program Files\Tesseract-OCR\tesseract.exe')
[Windows.Media.Ocr.OcrEngine, Windows.Foundation, ContentType=WindowsRuntime] | Out-Null
$langs = ([Windows.Media.Ocr.OcrEngine]::AvailableRecognizerLanguages | ForEach-Object { $_.LanguageTag }) -join ','
Write-Output ("TESS=" + [int][bool]$hasTess + ";WINOCR=" + $langs)
"#;
    match run_ps_hidden(check_script) {
        Ok(status) => {
            log(format!("Trạng thái OCR hiện tại: {}", status));
            if status.contains("TESS=1") || status.contains("vi-VN") {
                log("Máy đã sẵn sàng OCR tiếng Việt offline!".into());
                return;
            }
            // Try gentle non-blocking winget check for Tesseract OCR (Apache-2.0) if online
            let has_winget = run_ps_hidden("if (Get-Command winget -ErrorAction SilentlyContinue) { 'YES' } else { 'NO' }")
                .map(|s| s.contains("YES"))
                .unwrap_or(false);
            if has_winget {
                log("Đang thử cài đặt Tesseract OCR (Apache-2.0) tự động qua winget...".into());
                let res = run_ps_hidden(
                    "winget install --id UB-Mannheim.TesseractOCR -e --silent --accept-package-agreements --accept-source-agreements",
                );
                match res {
                    Ok(_) => log("Đã cài đặt Tesseract OCR thành công!".into()),
                    Err(_) => log("Không cài tự động được (có thể máy đang offline). Ứng dụng vẫn tự dùng Windows OCR tích hợp sẵn.".into()),
                }
            } else {
                log("Ứng dụng sẽ dùng Windows OCR tích hợp sẵn (có thể thêm ngôn ngữ Tiếng Việt trong Windows Settings).".into());
            }
        }
        Err(_) => {
            log("Bỏ qua kiểm tra OCR; ứng dụng vẫn hoạt động đầy đủ với PDF & Word OMML.".into());
        }
    }
}

fn execute_install_pipeline(cfg: InstallConfig, mut emit: impl FnMut(InstallMsg)) {
    emit(InstallMsg::Progress(0.10, "Đang giải nén tệp ứng dụng & thư viện PDFium (Apache-2.0)...".into()));
    if let Err(e) = extract_payload(&cfg.target_dir, &mut |line| emit(InstallMsg::Log(line))) {
        emit(InstallMsg::Error(e));
        return;
    }

    emit(InstallMsg::Progress(0.45, "Đang tạo trình gỡ cài đặt (Uninstall)...".into()));
    let uninstall_cmd = match write_uninstaller(&cfg.target_dir) {
        Ok(p) => p,
        Err(e) => {
            emit(InstallMsg::Error(e));
            return;
        }
    };

    if cfg.create_desktop_shortcut || cfg.create_start_menu || cfg.register_windows_uninstall || cfg.register_open_with {
        emit(InstallMsg::Progress(0.68, "Đang tạo lối tắt Desktop, Start Menu & cấu hình Windows...".into()));
        if let Err(e) = setup_windows_integration(&cfg, &uninstall_cmd, &mut |line| emit(InstallMsg::Log(line))) {
            emit(InstallMsg::Log(format!("Cảnh báo cấu hình lối tắt: {}", e)));
        }
    }

    if cfg.auto_setup_ocr {
        emit(InstallMsg::Progress(0.85, "Đang kiểm tra & cài đặt thành phần OCR tiếng Việt...".into()));
        check_and_setup_ocr(&mut |line| emit(InstallMsg::Log(line)));
    }

    let exe_path = cfg.target_dir.join("PDFStudio.exe");
    emit(InstallMsg::Progress(1.0, "Cài đặt hoàn tất!".into()));
    emit(InstallMsg::Done(exe_path));
}

fn apply_default_file_associations(
    target_dir: &Path,
    assoc_pdf: bool,
    assoc_epub: bool,
    assoc_mobi: bool,
    assoc_docx: bool,
) -> Result<String, String> {
    let exe_path = target_dir.join("PDFStudio.exe");
    let icon_path = target_dir.join("app_icon.ico");
    let exe_esc = exe_path.to_string_lossy().replace('\'', "''");
    let icon_esc = icon_path.to_string_lossy().replace('\'', "''");

    let mut selected: Vec<(&str, &str, &str)> = Vec::new();
    if assoc_pdf {
        selected.push((".pdf", "PDFStudio.PDF", "PDF Document (PDF Studio)"));
    }
    if assoc_epub {
        selected.push((".epub", "PDFStudio.EPUB", "EPUB E-Book (PDF Studio)"));
    }
    if assoc_mobi {
        selected.push((".mobi", "PDFStudio.MOBI", "MOBI E-Book (PDF Studio)"));
        selected.push((".prc", "PDFStudio.MOBI", "MOBI/PRC E-Book (PDF Studio)"));
    }
    if assoc_docx {
        selected.push((".docx", "PDFStudio.DOCX", "Word Document (PDF Studio)"));
    }

    if selected.is_empty() {
        return Ok("Chưa chọn loại tệp nào làm mặc định.".into());
    }

    let mut script = format!(
        r#"
$ErrorActionPreference = 'SilentlyContinue'
$capKey = 'HKCU:\Software\PDFStudio\Capabilities'
$faKey = 'HKCU:\Software\PDFStudio\Capabilities\FileAssociations'
New-Item -Path $faKey -Force | Out-Null
Set-ItemProperty -Path $capKey -Name 'ApplicationName' -Value 'PDF Studio'
Set-ItemProperty -Path $capKey -Name 'ApplicationDescription' -Value 'PDF Studio - PDF, EPUB, MOBI, DOCX Reader & Word OMML'
$regApps = 'HKCU:\Software\RegisteredApplications'
New-Item -Path $regApps -Force | Out-Null
Set-ItemProperty -Path $regApps -Name 'PDF Studio' -Value 'Software\PDFStudio\Capabilities'
$appCmd = 'HKCU:\Software\Classes\Applications\PDFStudio.exe\shell\open\command'
New-Item -Path $appCmd -Force | Out-Null
Set-ItemProperty -Path $appCmd -Name '(Default)' -Value '"{exe_esc}" "%1"'
"#
    );

    let mut labels: Vec<&str> = Vec::new();
    for (ext, prog_id, desc) in &selected {
        labels.push(ext);
        script.push_str(&format!(
            r#"
$pidKey = 'HKCU:\Software\Classes\{prog_id}'
New-Item -Path "$pidKey\DefaultIcon" -Force | Out-Null
New-Item -Path "$pidKey\shell\open\command" -Force | Out-Null
Set-ItemProperty -Path $pidKey -Name '(Default)' -Value '{desc}'
Set-ItemProperty -Path "$pidKey\DefaultIcon" -Name '(Default)' -Value '"{icon_esc}",0'
Set-ItemProperty -Path "$pidKey\shell\open\command" -Name '(Default)' -Value '"{exe_esc}" "%1"'

$extKey = 'HKCU:\Software\Classes\{ext}'
New-Item -Path "$extKey\OpenWithProgids" -Force | Out-Null
New-Item -Path "$extKey\OpenWithList\PDFStudio.exe" -Force | Out-Null
Set-ItemProperty -Path $extKey -Name '(Default)' -Value '{prog_id}'
New-ItemProperty -Path "$extKey\OpenWithProgids" -Name '{prog_id}' -Value '' -PropertyType String -Force | Out-Null
Set-ItemProperty -Path $faKey -Name '{ext}' -Value '{prog_id}'
"#
        ));
    }

    // Notify Windows Explorer to refresh file icons & associations immediately
    script.push_str(
        r#"
Add-Type -Namespace Win32 -Name ShellNotify -MemberDefinition '[System.Runtime.InteropServices.DllImport("shell32.dll")] public static extern void SHChangeNotify(int eventId, int flags, System.IntPtr item1, System.IntPtr item2);'
[Win32.ShellNotify]::SHChangeNotify(0x08000000, 0, [System.IntPtr]::Zero, [System.IntPtr]::Zero)
"#,
    );

    run_ps_hidden(&script)?;
    Ok(format!("Đã đặt PDF Studio mở mặc định cho: {}", labels.join(", ")))
}

struct SetupWizardApp {
    target_dir: String,
    create_desktop: bool,
    create_start_menu: bool,
    register_open_with: bool,
    auto_setup_ocr: bool,
    launch_after: bool,
    accepted_license: bool,

    // Post-install default file-type association picker
    assoc_pdf: bool,
    assoc_epub: bool,
    assoc_mobi: bool,
    assoc_docx: bool,
    assoc_applied_msg: Option<String>,

    installing: bool,
    finished: bool,
    installed_exe: Option<PathBuf>,
    progress: f32,
    status_line: String,
    logs: Vec<String>,
    error: Option<String>,
    rx: Option<Receiver<InstallMsg>>,
    logo_tex: Option<TextureHandle>,
}

impl SetupWizardApp {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        configure_fonts(&cc.egui_ctx);
        apply_orange_setup_theme(&cc.egui_ctx);

        let logo_tex = image::load_from_memory(APP_ICON_PNG).ok().map(|im| {
            let rgba = im.to_rgba8();
            let (w, h) = rgba.dimensions();
            let ci = ColorImage::from_rgba_unmultiplied([w as usize, h as usize], rgba.as_raw());
            cc.egui_ctx.load_texture("setup_logo", ci, TextureOptions::LINEAR)
        });

        Self {
            target_dir: default_install_dir().to_string_lossy().to_string(),
            create_desktop: true,
            create_start_menu: true,
            register_open_with: true,
            auto_setup_ocr: true,
            launch_after: true,
            accepted_license: true,

            assoc_pdf: true,
            assoc_epub: true,
            assoc_mobi: true,
            assoc_docx: false,
            assoc_applied_msg: None,

            installing: false,
            finished: false,
            installed_exe: None,
            progress: 0.0,
            status_line: "Sẵn sàng cài đặt PDF Studio v3.0 (100% Rust — Giấy phép MIT miễn phí).".into(),
            logs: Vec::new(),
            error: None,
            rx: None,
            logo_tex,
        }
    }

    fn start_install(&mut self) {
        if self.installing {
            return;
        }
        let cfg = InstallConfig {
            target_dir: PathBuf::from(self.target_dir.trim()),
            create_desktop_shortcut: self.create_desktop,
            create_start_menu: self.create_start_menu,
            register_open_with: self.register_open_with,
            auto_setup_ocr: self.auto_setup_ocr,
            register_windows_uninstall: true,
        };
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        self.installing = true;
        self.finished = false;
        self.error = None;
        self.logs.clear();
        self.progress = 0.05;

        std::thread::spawn(move || {
            execute_install_pipeline(cfg, |msg| {
                let _ = tx.send(msg);
            });
        });
    }
}

impl eframe::App for SetupWizardApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if let Some(ref rx) = self.rx {
            while let Ok(msg) = rx.try_recv() {
                match msg {
                    InstallMsg::Progress(p, s) => {
                        self.progress = p;
                        self.status_line = s;
                    }
                    InstallMsg::Log(line) => self.logs.push(line),
                    InstallMsg::Done(exe) => {
                        self.installing = false;
                        self.finished = true;
                        self.installed_exe = Some(exe);
                    }
                    InstallMsg::Error(err) => {
                        self.installing = false;
                        self.error = Some(err);
                    }
                }
            }
        }
        if self.installing {
            ctx.request_repaint_after(std::time::Duration::from_millis(60));
        }

        // Top Orange Header Banner
        egui::TopBottomPanel::top("setup_header")
            .frame(
                egui::Frame::none()
                    .fill(ORANGE_PRIMARY)
                    .inner_margin(egui::Margin::symmetric(18.0, 14.0)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if let Some(ref tex) = self.logo_tex {
                        ui.image((tex.id(), Vec2::splat(48.0)));
                        ui.add_space(10.0);
                    }
                    ui.vertical(|ui| {
                        ui.label(RichText::new("Trình cài đặt PDF Studio v3.0").size(19.0).strong().color(Color32::WHITE));
                        ui.label(
                            RichText::new("Đọc PDF, EPUB, MOBI, DOCX • Xuất Word OMML • Giấy phép MIT miễn phí")
                                .color(Color32::from_rgb(255, 237, 213)),
                        );
                    });
                });
            });

        // Bottom action bar
        egui::TopBottomPanel::bottom("setup_footer")
            .frame(
                egui::Frame::none()
                    .fill(Color32::from_rgb(255, 251, 247))
                    .stroke(Stroke::new(1.0_f32, Color32::from_rgb(245, 224, 206)))
                    .inner_margin(egui::Margin::symmetric(18.0, 10.0)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&self.status_line).small());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if self.finished {
                            if ui
                                .add_sized(
                                    [195.0, 34.0],
                                    egui::Button::new(RichText::new("Áp dụng & Mở PDF Studio").strong().color(Color32::WHITE))
                                        .fill(ORANGE_PRIMARY),
                                )
                                .clicked()
                            {
                                let target_path = PathBuf::from(self.target_dir.trim());
                                let _ = apply_default_file_associations(
                                    &target_path,
                                    self.assoc_pdf,
                                    self.assoc_epub,
                                    self.assoc_mobi,
                                    self.assoc_docx,
                                );
                                if self.launch_after {
                                    if let Some(ref exe) = self.installed_exe {
                                        let _ = Command::new(exe).spawn();
                                    }
                                }
                                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                            }
                        } else {
                            if ui
                                .add_enabled(
                                    !self.installing && self.accepted_license,
                                    egui::Button::new(RichText::new("Cài đặt ngay").strong().color(Color32::WHITE))
                                        .fill(ORANGE_PRIMARY)
                                        .min_size(Vec2::new(130.0, 34.0)),
                                )
                                .clicked()
                            {
                                self.start_install();
                            }
                            if ui
                                .add_enabled(!self.installing, egui::Button::new("Hủy").min_size(Vec2::new(80.0, 34.0)))
                                .clicked()
                            {
                                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                            }
                        }
                    });
                });
            });

        egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(Color32::from_rgb(252, 249, 246)).inner_margin(egui::Margin::same(18.0)))
            .show(ctx, |ui| {
                if let Some(ref err) = self.error {
                    egui::Frame::none()
                        .fill(Color32::from_rgb(254, 242, 242))
                        .stroke(Stroke::new(1.0_f32, Color32::from_rgb(252, 165, 165)))
                        .rounding(Rounding::same(6.0))
                        .inner_margin(egui::Margin::same(8.0))
                        .show(ui, |ui| {
                            ui.colored_label(Color32::from_rgb(185, 28, 28), format!("Lỗi cài đặt: {}", err));
                        });
                    ui.add_space(8.0);
                }

                // Target folder card
                egui::Frame::none()
                    .fill(Color32::WHITE)
                    .stroke(Stroke::new(1.0_f32, Color32::from_rgb(238, 226, 216)))
                    .rounding(Rounding::same(8.0))
                    .inner_margin(egui::Margin::same(12.0))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(RichText::new("1. Thư mục cài đặt (không cần quyền Admin)").strong().color(ORANGE_DARK));
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.add_enabled(
                                !self.installing && !self.finished,
                                egui::TextEdit::singleline(&mut self.target_dir)
                                    .desired_width(ui.available_width() - 95.0),
                            );
                            if ui.add_enabled(!self.installing && !self.finished, egui::Button::new("Chọn...")).clicked() {
                                if let Some(d) = rfd::FileDialog::new().pick_folder() {
                                    self.target_dir = d.to_string_lossy().to_string();
                                }
                            }
                        });
                    });

                ui.add_space(10.0);

                // Options card
                egui::Frame::none()
                    .fill(Color32::WHITE)
                    .stroke(Stroke::new(1.0_f32, Color32::from_rgb(238, 226, 216)))
                    .rounding(Rounding::same(8.0))
                    .inner_margin(egui::Margin::same(12.0))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(RichText::new("2. Tùy chọn tự động cài đặt vào máy").strong().color(ORANGE_DARK));
                        ui.add_space(4.0);
                        ui.add_enabled_ui(!self.installing && !self.finished, |ui| {
                            ui.checkbox(&mut self.create_desktop, "Tạo biểu tượng PDF Studio ngoài màn hình Desktop");
                            ui.checkbox(&mut self.create_start_menu, "Tạo lối tắt trong Start Menu & mục Gỡ cài đặt trong Windows");
                            ui.checkbox(&mut self.register_open_with, "Thêm mục 'Mở bằng PDF Studio' cho tệp .pdf, .epub, .mobi, .docx");
                            ui.checkbox(&mut self.auto_setup_ocr, "Tự động kiểm tra & cài đặt thành phần OCR tiếng Việt (Tesseract / Windows OCR)");
                            ui.checkbox(&mut self.launch_after, "Mở PDF Studio ngay sau khi cài xong");
                        });
                        ui.separator();
                        ui.add_enabled(
                            !self.installing && !self.finished,
                            egui::Checkbox::new(
                                &mut self.accepted_license,
                                "Đồng ý điều khoản giấy phép miễn phí MIT + PDFium Apache-2.0 (tự do sử dụng, chia sẻ, tặng bạn bè)",
                            ),
                        );
                    });

                ui.add_space(10.0);

                // Post-install Default File Type Selector Card!
                if self.finished {
                    egui::Frame::none()
                        .fill(Color32::from_rgb(255, 247, 237))
                        .stroke(Stroke::new(1.5_f32, ORANGE_PRIMARY))
                        .rounding(Rounding::same(8.0))
                        .inner_margin(egui::Margin::same(12.0))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(
                                RichText::new("3. Cài đặt xong! Chọn loại tệp mở mặc định bằng PDF Studio:")
                                    .strong()
                                    .color(ORANGE_DARK),
                            );
                            ui.add_space(4.0);
                            ui.horizontal_wrapped(|ui| {
                                ui.checkbox(&mut self.assoc_pdf, ".pdf (PDF)");
                                ui.checkbox(&mut self.assoc_epub, ".epub (E-Book)");
                                ui.checkbox(&mut self.assoc_mobi, ".mobi / .prc");
                                ui.checkbox(&mut self.assoc_docx, ".docx (Word)");
                            });
                            ui.add_space(6.0);
                            ui.horizontal(|ui| {
                                if ui
                                    .add(
                                        egui::Button::new(RichText::new("Đặt làm mặc định ngay").strong().color(Color32::WHITE))
                                            .fill(ORANGE_PRIMARY),
                                    )
                                    .clicked()
                                {
                                    let target_path = PathBuf::from(self.target_dir.trim());
                                    match apply_default_file_associations(
                                        &target_path,
                                        self.assoc_pdf,
                                        self.assoc_epub,
                                        self.assoc_mobi,
                                        self.assoc_docx,
                                    ) {
                                        Ok(msg) => {
                                            self.assoc_applied_msg = Some(msg.clone());
                                            self.logs.push(msg);
                                        }
                                        Err(e) => {
                                            self.assoc_applied_msg = Some(format!("Cảnh báo: {}", e));
                                        }
                                    }
                                }
                                if ui.button("Mở Windows Default Apps...").clicked() {
                                    let _ = Command::new("cmd.exe")
                                        .args(["/C", "start", "ms-settings:defaultapps"])
                                        .creation_flags(CREATE_NO_WINDOW)
                                        .spawn();
                                }
                            });
                            if let Some(ref msg) = self.assoc_applied_msg {
                                ui.add_space(3.0);
                                ui.colored_label(Color32::from_rgb(21, 128, 61), msg);
                            }
                        });
                    ui.add_space(8.0);
                }

                // Progress & log
                if self.installing || self.finished || !self.logs.is_empty() {
                    ui.add(
                        egui::ProgressBar::new(self.progress)
                            .fill(ORANGE_PRIMARY)
                            .show_percentage(),
                    );
                    ui.add_space(6.0);
                    egui::Frame::none()
                        .fill(Color32::WHITE)
                        .stroke(Stroke::new(1.0_f32, Color32::from_rgb(238, 226, 216)))
                        .rounding(Rounding::same(6.0))
                        .inner_margin(egui::Margin::same(8.0))
                        .show(ui, |ui| {
                            egui::ScrollArea::vertical().max_height(if self.finished { 78.0 } else { 130.0 }).stick_to_bottom(true).show(ui, |ui| {
                                for l in &self.logs {
                                    ui.label(RichText::new(l).small());
                                }
                            });
                        });
                }
            });
    }
}

fn apply_orange_setup_theme(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::light();
    visuals.selection.bg_fill = ORANGE_PRIMARY;
    visuals.widgets.hovered.bg_fill = ORANGE_SOFT;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, ORANGE_BORDER);
    visuals.widgets.inactive.rounding = Rounding::same(6.0);
    visuals.widgets.hovered.rounding = Rounding::same(6.0);
    visuals.widgets.active.rounding = Rounding::same(6.0);
    ctx.set_visuals(visuals);
}

fn configure_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    for candidate in [r"C:\Windows\Fonts\segoeui.ttf", r"C:\Windows\Fonts\arial.ttf"] {
        if let Ok(bytes) = fs::read(Path::new(candidate)) {
            fonts.font_data.insert("vn_ui".into(), FontData::from_owned(bytes));
            fonts.families.entry(FontFamily::Proportional).or_default().insert(0, "vn_ui".into());
            break;
        }
    }
    ctx.set_fonts(fonts);
}

fn load_icon() -> Option<egui::IconData> {
    let img = image::load_from_memory(APP_ICON_PNG).ok()?.to_rgba8();
    let (w, h) = img.dimensions();
    Some(egui::IconData {
        rgba: img.into_raw(),
        width: w,
        height: h,
    })
}

fn main() {
    let args: Vec<String> = std::env::args().collect();

    // Automated verification / enterprise silent install support:
    // PDFMathStudio_Setup.exe --silent-install <target_dir>
    if let Some(pos) = args.iter().position(|a| a == "--silent-install") {
        let target = args
            .get(pos + 1)
            .map(PathBuf::from)
            .unwrap_or_else(default_install_dir);
        let cfg = InstallConfig {
            target_dir: target,
            create_desktop_shortcut: false,
            create_start_menu: false,
            register_open_with: false,
            auto_setup_ocr: false,
            register_windows_uninstall: false,
        };
        let mut failed = false;
        execute_install_pipeline(cfg, |msg| match msg {
            InstallMsg::Progress(p, s) => println!("[{:>3}%] {}", (p * 100.0) as u32, s),
            InstallMsg::Log(l) => println!("  {}", l),
            InstallMsg::Done(exe) => println!("INSTALL OK: {}", exe.display()),
            InstallMsg::Error(e) => {
                eprintln!("INSTALL ERROR: {}", e);
                failed = true;
            }
        });
        std::process::exit(if failed { 1 } else { 0 });
    }

    let mut viewport = egui::ViewportBuilder::default()
        .with_title("Cài đặt PDF Studio v3.2 (Miễn phí)")
        .with_inner_size([660.0, 620.0])
        .with_resizable(false);
    if let Some(ic) = load_icon() {
        viewport = viewport.with_icon(ic);
    }

    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    let _ = eframe::run_native(
        "PDF Studio Setup",
        options,
        Box::new(|cc| Ok(Box::new(SetupWizardApp::new(cc)))),
    );
}
