//! Offline OCR engine for scanned PDFs and cropped formulas (100% permissive / free to distribute):
//! 1. Tesseract CLI (Apache-2.0) with `vie+eng` if installed on the user's machine.
//! 2. Windows 10/11 built-in WinRT OCR (`Windows.Media.Ocr.OcrEngine`), available on every Windows PC
//!    with zero extra dependencies (automatically picks `vi-VN` if installed, else user profile language).

use std::path::{Path, PathBuf};
use std::process::Command;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone)]
pub struct OcrResult {
    pub lines: Vec<String>,
    pub backend: String,
}

fn find_tesseract() -> Option<PathBuf> {
    if let Ok(out) = Command::new("where.exe").arg("tesseract").output() {
        if out.status.success() {
            if let Some(first) = String::from_utf8_lossy(&out.stdout).lines().next() {
                let p = PathBuf::from(first.trim());
                if p.exists() {
                    return Some(p);
                }
            }
        }
    }
    let default_win = PathBuf::from(r"C:\Program Files\Tesseract-OCR\tesseract.exe");
    if default_win.exists() {
        return Some(default_win);
    }
    None
}

pub fn recognize_png_bytes_offline(png_bytes: &[u8]) -> Result<OcrResult, String> {
    let tmp_dir = std::env::temp_dir();
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp_path = tmp_dir.join(format!("pdf_math_ocr_{}_{}.png", std::process::id(), stamp));
    std::fs::write(&tmp_path, png_bytes).map_err(|e| format!("Không ghi được ảnh tạm cho OCR: {}", e))?;

    let result = if let Some(tess) = find_tesseract() {
        run_tesseract(&tess, &tmp_path)
    } else {
        run_windows_winrt_ocr(&tmp_path)
    };

    let _ = std::fs::remove_file(&tmp_path);
    result
}

fn run_tesseract(tess: &Path, img_path: &Path) -> Result<OcrResult, String> {
    for (lang, label) in [("vie+eng", "Tesseract OCR (vie+eng)"), ("eng", "Tesseract OCR (eng)")] {
        let mut cmd = Command::new(tess);
        cmd.args([
            img_path.to_string_lossy().as_ref(),
            "stdout",
            "-l",
            lang,
            "--psm",
            "6",
        ]);
        #[cfg(windows)]
        cmd.creation_flags(CREATE_NO_WINDOW);

        if let Ok(out) = cmd.output() {
            if out.status.success() {
                let text = String::from_utf8_lossy(&out.stdout);
                let lines: Vec<String> = text
                    .lines()
                    .map(|l| l.trim().to_string())
                    .filter(|l| !l.is_empty())
                    .collect();
                return Ok(OcrResult {
                    lines,
                    backend: label.to_string(),
                });
            }
        }
    }
    run_windows_winrt_ocr(img_path)
}

fn run_windows_winrt_ocr(img_path: &Path) -> Result<OcrResult, String> {
    let escaped_path = img_path.to_string_lossy().replace('\'', "''");
    let script = format!(
        r#"
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
Add-Type -AssemblyName System.Runtime.WindowsRuntime
$asTaskGeneric = ([System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object {{ $_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 -and $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1' }})[0]
function Await($WinRtTask, $ResultType) {{
    $asTask = $asTaskGeneric.MakeGenericMethod($ResultType)
    $netTask = $asTask.Invoke($null, @($WinRtTask))
    $netTask.GetAwaiter().GetResult()
}}
[Windows.Storage.Streams.IRandomAccessStream, Windows.Storage.Streams, ContentType=WindowsRuntime] | Out-Null
[Windows.Graphics.Imaging.BitmapDecoder, Windows.Graphics.Imaging, ContentType=WindowsRuntime] | Out-Null
[Windows.Graphics.Imaging.SoftwareBitmap, Windows.Graphics.Imaging, ContentType=WindowsRuntime] | Out-Null
[Windows.Media.Ocr.OcrEngine, Windows.Foundation, ContentType=WindowsRuntime] | Out-Null
[Windows.Media.Ocr.OcrResult, Windows.Foundation, ContentType=WindowsRuntime] | Out-Null
[Windows.Globalization.Language, Windows.Globalization, ContentType=WindowsRuntime] | Out-Null

$fs = [System.IO.File]::OpenRead('{escaped_path}')
try {{
    $stream = [System.IO.WindowsRuntimeStreamExtensions]::AsRandomAccessStream($fs)
    $decoder = Await ([Windows.Graphics.Imaging.BitmapDecoder]::CreateAsync($stream)) ([Windows.Graphics.Imaging.BitmapDecoder])
    $bitmap = Await ($decoder.GetSoftwareBitmapAsync()) ([Windows.Graphics.Imaging.SoftwareBitmap])

    $engine = $null
    $langTag = 'profile'
    $viLang = [Windows.Globalization.Language]::new('vi-VN')
    if ([Windows.Media.Ocr.OcrEngine]::IsLanguageSupported($viLang)) {{
        $engine = [Windows.Media.Ocr.OcrEngine]::TryCreateFromLanguage($viLang)
        $langTag = 'vi-VN'
    }}
    if ($null -eq $engine) {{
        $engine = [Windows.Media.Ocr.OcrEngine]::TryCreateFromUserProfileLanguages()
        if ($null -ne $engine) {{ $langTag = $engine.RecognizerLanguage.LanguageTag }}
    }}
    if ($null -eq $engine) {{
        throw 'May chua co goi ngon ngu Windows OCR.'
    }}
    $res = Await ($engine.RecognizeAsync($bitmap)) ([Windows.Media.Ocr.OcrResult])
    Write-Output ("__BACKEND__:Windows OCR (" + $langTag + ")")
    foreach ($line in $res.Lines) {{
        Write-Output $line.Text
    }}
}} finally {{
    $fs.Dispose()
}}
"#
    );

    let mut cmd = Command::new("powershell.exe");
    cmd.args(["-NoProfile", "-NonInteractive", "-Command", &script]);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);

    let output = cmd
        .output()
        .map_err(|e| format!("Không gọi được Windows OCR: {}", e))?;

    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        return Err(format!("Windows OCR gặp lỗi: {}", err.trim()));
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut backend = "Windows Built-in OCR".to_string();
    let mut lines = Vec::new();
    for raw in stdout.lines() {
        let t = raw.trim();
        if let Some(tag) = t.strip_prefix("__BACKEND__:") {
            backend = tag.to_string();
        } else if !t.is_empty() {
            lines.push(t.to_string());
        }
    }

    Ok(OcrResult { lines, backend })
}
