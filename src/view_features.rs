//! Advanced PDF View features (100% Pure Rust, permissive licenses):
//! - Visual Modes (Normal, Dark/Night Invert, Sepia Warm Paper, Eye-Care Green, High Contrast)
//! - Page Layout modes (Single, Continuous, Facing, Continuous Facing, Separate Cover, Split View)
//! - Document Word Count & Text Extraction (for Reflow & Text Viewer)
//! - Read Aloud (TTS) supporting Vietnamese (vi-VN), English (en-US), and Auto-Detect
//!   using Windows WinRT OneCore voices (`Windows.Media.SpeechSynthesis`) 100% offline.

use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use base64::Engine as _;
use image::RgbaImage;

use crate::audio_dsp::{shape_wav_file, wav_duration_ms, VoiceShapeParams};
use crate::math_detector::clean_pdf_text;
use crate::neural_tts::{is_neural_vi_installed, synthesize_neural_chunk, NeuralVoiceInstaller};
use crate::pdf_engine::{bind_pdfium, load_pdf_safe};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VisualMode {
    Normal,
    DarkNight,
    Sepia,
    EyeCareGreen,
    HighContrast,
}

impl VisualMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Normal => "Bình thường (Màu gốc)",
            Self::DarkNight => "Chế độ tối (Night Mode)",
            Self::Sepia => "Giấy vàng dịu mắt (Sepia)",
            Self::EyeCareGreen => "Nền xanh bảo vệ mắt (Eye Care)",
            Self::HighContrast => "Tương phản cao (High Contrast)",
        }
    }

    pub fn all() -> [Self; 5] {
        [
            Self::Normal,
            Self::DarkNight,
            Self::Sepia,
            Self::EyeCareGreen,
            Self::HighContrast,
        ]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageLayoutMode {
    SinglePage,
    Continuous,
    Facing,
    ContinuousFacing,
}

impl PageLayoutMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::SinglePage => "Một trang (Single Page)",
            Self::Continuous => "Cuộn liên tục (Continuous)",
            Self::Facing => "Hai trang song song (Facing)",
            Self::ContinuousFacing => "Hai trang cuộn liên tục",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SplitViewMode {
    None,
    Horizontal,
    Vertical,
}

impl SplitViewMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::None => "Không chia màn hình",
            Self::Horizontal => "Chia ngang (Trên / Dưới)",
            Self::Vertical => "Chia dọc (Trái / Phải)",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TtsLanguage {
    Auto,
    Vietnamese,
    English,
}

impl TtsLanguage {
    pub fn label_vi(self) -> &'static str {
        match self {
            Self::Auto => "Tự động (Việt / Anh)",
            Self::Vietnamese => "Tiếng Việt (vi-VN)",
            Self::English => "Tiếng Anh (en-US)",
        }
    }

    pub fn label_en(self) -> &'static str {
        match self {
            Self::Auto => "Auto (Vietnamese / English)",
            Self::Vietnamese => "Vietnamese (vi-VN)",
            Self::English => "English (en-US)",
        }
    }

    pub fn bcp47_prefix(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Vietnamese => "vi",
            Self::English => "en",
        }
    }

    pub fn all() -> [Self; 3] {
        [Self::Auto, Self::Vietnamese, Self::English]
    }
}

/// Curated Voice & Regional Cadence Profiles for Microsoft Neural TTS + Offline Fallback.
/// - Male profiles use `vi-VN-NamMinhNeural` (or `en-US-AndrewNeural` for English) with warm storytelling prosody.
/// - Female profiles use `vi-VN-HoaiMyNeural` (or `en-US-JennyNeural` for English) with expressive presenter prosody.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TtsVoiceProfile {
    MaleNorth,
    MaleSouth,
    FemaleNorth,
    FemaleSouth,
}

impl TtsVoiceProfile {
    pub fn all() -> [Self; 4] {
        [
            Self::MaleNorth,
            Self::MaleSouth,
            Self::FemaleNorth,
            Self::FemaleSouth,
        ]
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::MaleNorth => "male_north",
            Self::MaleSouth => "male_south",
            Self::FemaleNorth => "female_north",
            Self::FemaleSouth => "female_south",
        }
    }

    pub fn from_id(s: &str) -> Self {
        match s {
            "male_north" => Self::MaleNorth,
            "male_south" => Self::MaleSouth,
            "female_north" => Self::FemaleNorth,
            "female_south" => Self::FemaleSouth,
            _ => Self::MaleSouth,
        }
    }

    pub fn label_vi(self) -> &'static str {
        match self {
            Self::MaleNorth => "Nam Miền Bắc — Kể chuyện trầm ấm (NamMinh)",
            Self::MaleSouth => "Nam Miền Nam — Kể chuyện trầm ấm (NamMinh)",
            Self::FemaleNorth => "Nữ Miền Bắc — Phát thanh viên (HoaiMy)",
            Self::FemaleSouth => "Nữ Miền Nam — Phát thanh viên (HoaiMy)",
        }
    }

    pub fn label_en(self) -> &'static str {
        match self {
            Self::MaleNorth => "Male North — Warm Storyteller (NamMinh)",
            Self::MaleSouth => "Male South — Warm Storyteller (NamMinh)",
            Self::FemaleNorth => "Female North — News Presenter (HoaiMy)",
            Self::FemaleSouth => "Female South — Expressive Presenter (HoaiMy)",
        }
    }

    pub fn is_male(self) -> bool {
        matches!(self, Self::MaleNorth | Self::MaleSouth)
    }

    pub fn neural_voice_name(self, lang: TtsLanguage) -> &'static str {
        match (lang, self.is_male()) {
            (TtsLanguage::English, true) => "en-US-AndrewNeural",
            (TtsLanguage::English, false) => "en-US-JennyNeural",
            (_, true) => "vi-VN-NamMinhNeural",
            (_, false) => "vi-VN-HoaiMyNeural",
        }
    }

    /// SSML pitch adjustment for Neural TTS (subtle warm deep pitch for storytelling male, crisp/melodic for female).
    pub fn neural_pitch_hz(self) -> &'static str {
        match self {
            Self::MaleNorth => "-8Hz",
            Self::MaleSouth => "-5Hz",
            Self::FemaleNorth => "+2Hz",
            Self::FemaleSouth => "-2Hz",
        }
    }

    /// Base relative speed multiplier before user slider (storytelling is gently unhurried; presenter is crisp).
    pub fn base_rate_multiplier(self) -> f32 {
        match self {
            Self::MaleNorth => 0.91,
            Self::MaleSouth => 0.94,
            Self::FemaleNorth => 1.00,
            Self::FemaleSouth => 0.96,
        }
    }

    /// Offline WinRT SSML pitch percentage fallback.
    pub fn offline_pitch_pct(self) -> &'static str {
        match self {
            Self::MaleNorth => "-12%",
            Self::MaleSouth => "-8%",
            Self::FemaleNorth => "+4%",
            Self::FemaleSouth => "-2%",
        }
    }

    /// Pure-Rust ZNCC WSOLA pitch & broadcast EQ parameters for legacy Windows offline voices.
    /// Kept inside natural human vocal ranges to prevent chipmunk/robotic artifacts.
    pub fn dsp_shape_for_base_gender(self, base_is_male: bool) -> VoiceShapeParams {
        if base_is_male {
            // Base voice is Male (e.g., Windows `Microsoft An` for vi-VN or `Microsoft David` for en-US)
            match self {
                Self::MaleNorth => VoiceShapeParams { pitch_ratio: 0.94, warmth: 0.18 },
                Self::MaleSouth => VoiceShapeParams { pitch_ratio: 1.00, warmth: 0.08 },
                Self::FemaleNorth => VoiceShapeParams { pitch_ratio: 1.15, warmth: -0.06 },
                Self::FemaleSouth => VoiceShapeParams { pitch_ratio: 1.10, warmth: 0.08 },
            }
        } else {
            // Base voice is Female (e.g., Windows Natural `HoaiMy` or `Microsoft Zira`)
            match self {
                Self::MaleNorth => VoiceShapeParams { pitch_ratio: 0.86, warmth: 0.20 },
                Self::MaleSouth => VoiceShapeParams { pitch_ratio: 0.91, warmth: 0.12 },
                Self::FemaleNorth => VoiceShapeParams { pitch_ratio: 1.02, warmth: -0.04 },
                Self::FemaleSouth => VoiceShapeParams { pitch_ratio: 0.97, warmth: 0.10 },
            }
        }
    }
}

/// Detect whether a text snippet is Vietnamese or English.
pub fn detect_tts_language(text: &str) -> TtsLanguage {
    const VI_UNIQUE: &str = "àáảãạăằắẳẵặâầấẩẫậđèéẻẽẹêềếểễệìíỉĩịòóỏõọôồốổỗộơờớởỡợùúủũụưừứửữựỳýỷỹỵ\
                             ÀÁẢÃẠĂẰẮẲẴẶÂẦẤẨẪẬĐÈÉẺẼẸÊỀẾỂỄỆÌÍỈĨỊÒÓỎÕỌÔỒỐỔỖỘƠỜỚỞỠỢÙÚỦŨỤƯỪỨỬỮỰỲÝỶỸỴ";

    let vi_hits = text.chars().filter(|c| VI_UNIQUE.contains(*c)).count();
    if vi_hits >= 2 {
        TtsLanguage::Vietnamese
    } else {
        TtsLanguage::English
    }
}

/// Apply live eye-care / dark / sepia visual filter directly on rendered RGBA page pixels.
pub fn apply_visual_mode(img: &mut RgbaImage, mode: VisualMode) {
    match mode {
        VisualMode::Normal => {}
        VisualMode::DarkNight => {
            for p in img.pixels_mut() {
                p[0] = ((255 - p[0]) as f32 * 0.88 + 24.0).clamp(0.0, 255.0) as u8;
                p[1] = ((255 - p[1]) as f32 * 0.88 + 25.0).clamp(0.0, 255.0) as u8;
                p[2] = ((255 - p[2]) as f32 * 0.88 + 28.0).clamp(0.0, 255.0) as u8;
            }
        }
        VisualMode::Sepia => {
            for p in img.pixels_mut() {
                p[0] = (p[0] as f32 * 0.99).clamp(0.0, 255.0) as u8;
                p[1] = (p[1] as f32 * 0.94).clamp(0.0, 255.0) as u8;
                p[2] = (p[2] as f32 * 0.82).clamp(0.0, 255.0) as u8;
            }
        }
        VisualMode::EyeCareGreen => {
            for p in img.pixels_mut() {
                p[0] = (p[0] as f32 * 0.80).clamp(0.0, 255.0) as u8;
                p[1] = (p[1] as f32 * 0.92).clamp(0.0, 255.0) as u8;
                p[2] = (p[2] as f32 * 0.81).clamp(0.0, 255.0) as u8;
            }
        }
        VisualMode::HighContrast => {
            for p in img.pixels_mut() {
                let lum = 0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32;
                if lum > 170.0 {
                    p[0] = 18;
                    p[1] = 18;
                    p[2] = 20;
                } else {
                    p[0] = 255;
                    p[1] = 214;
                    p[2] = 102;
                }
            }
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct DocumentWordStats {
    pub page_count: usize,
    pub total_words: usize,
    pub total_chars_with_spaces: usize,
    pub total_chars_no_spaces: usize,
    pub total_lines: usize,
    pub current_page_index: usize,
    pub current_page_words: usize,
}

/// Extract text for every page using PDFium (clean Unicode Vietnamese / English / French).
pub fn extract_all_pages_text(pdf_path: &Path) -> Result<Vec<String>, String> {
    let pdfium = bind_pdfium()?;
    let doc = load_pdf_safe(&pdfium, pdf_path)?;
    let count = doc.pages().len() as usize;
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let txt = match doc.pages().get(i as u16) {
            Ok(p) => p.text().map(|t| clean_pdf_text(&t.all())).unwrap_or_default(),
            Err(_) => String::new(),
        };
        out.push(txt);
    }
    Ok(out)
}

/// Compute comprehensive Word Count statistics for the document and current page.
pub fn compute_word_count(pdf_path: &Path, current_page: usize) -> Result<DocumentWordStats, String> {
    let pages = extract_all_pages_text(pdf_path)?;
    let mut stats = DocumentWordStats {
        page_count: pages.len(),
        current_page_index: current_page,
        ..Default::default()
    };

    for (idx, txt) in pages.iter().enumerate() {
        let words = txt.split_whitespace().count();
        stats.total_words += words;
        stats.total_chars_with_spaces += txt.chars().count();
        stats.total_chars_no_spaces += txt.chars().filter(|c| !c.is_whitespace()).count();
        stats.total_lines += txt.lines().filter(|l| !l.trim().is_empty()).count();
        if idx == current_page {
            stats.current_page_words = words;
        }
    }
    Ok(stats)
}

/// List available Windows WinRT OneCore TTS voice language tags (e.g. ["en-US", "vi-VN", "fr-FR"]).
pub fn list_installed_tts_voices() -> Vec<String> {
    let script = r#"
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
[Windows.Media.SpeechSynthesis.SpeechSynthesizer, Windows.Media.SpeechSynthesis, ContentType=WindowsRuntime] | Out-Null
[Windows.Media.SpeechSynthesis.SpeechSynthesizer]::AllVoices | ForEach-Object { $_.Language + " - " + $_.DisplayName }
"#;
    let mut cmd = Command::new("powershell.exe");
    cmd.args(["-NoProfile", "-NonInteractive", "-Command", script]);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);

    if let Ok(out) = cmd.output() {
        if out.status.success() {
            return String::from_utf8_lossy(&out.stdout)
                .lines()
                .map(|l| l.trim().to_string())
                .filter(|l| !l.is_empty())
                .collect();
        }
    }
    vec![]
}

#[cfg(windows)]
#[link(name = "winmm")]
extern "system" {
    fn PlaySoundW(pszSound: *const u16, hmod: *mut core::ffi::c_void, fdwSound: u32) -> i32;
}

#[cfg(windows)]
const SND_ASYNC: u32 = 0x0001;
#[cfg(windows)]
const SND_NODEFAULT: u32 = 0x0002;
#[cfg(windows)]
const SND_FILENAME: u32 = 0x0002_0000;

fn play_wav_async_windows(path: &Path) {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        let wide: Vec<u16> = path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        unsafe {
            PlaySoundW(wide.as_ptr(), std::ptr::null_mut(), SND_FILENAME | SND_ASYNC | SND_NODEFAULT);
        }
    }
    #[cfg(not(windows))]
    let _ = path;
}

fn stop_wav_playback_windows() {
    #[cfg(windows)]
    unsafe {
        PlaySoundW(std::ptr::null(), std::ptr::null_mut(), 0);
    }
}

fn escape_xml_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 16);
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c if c.is_control() && c != '\n' && c != '\r' && c != '\t' => {}
            c => out.push(c),
        }
    }
    out
}

/// Splits long page text into natural Vietnamese/English sentence-boundary chunks so reading starts immediately.
pub fn split_tts_chunks(body: &str, max_chars: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut buf = String::new();

    for raw_line in body.lines() {
        let clean = raw_line.trim();
        if clean.is_empty() {
            continue;
        }
        if clean.chars().count() > max_chars {
            if !buf.is_empty() {
                out.push(std::mem::take(&mut buf));
            }
            let mut rem = clean.to_string();
            while rem.chars().count() > max_chars {
                let byte_limit = rem
                    .char_indices()
                    .nth(max_chars)
                    .map(|(idx, _)| idx)
                    .unwrap_or(rem.len());
                let slice = &rem[..byte_limit];
                let min_split = byte_limit * 2 / 5;
                let cut = slice
                    .rfind(|c| c == '.' || c == '!' || c == '?' || c == ';' || c == '\n')
                    .filter(|&pos| pos >= min_split)
                    .or_else(|| slice.rfind(' ').filter(|&pos| pos >= 40))
                    .map(|pos| pos + 1)
                    .unwrap_or(byte_limit);
                let head = rem[..cut].trim().to_string();
                if !head.is_empty() {
                    out.push(head);
                }
                rem = rem[cut..].trim().to_string();
            }
            if !rem.is_empty() {
                buf = rem;
            }
        } else if buf.chars().count() + clean.chars().count() + 2 > max_chars {
            if !buf.is_empty() {
                out.push(std::mem::take(&mut buf));
            }
            buf = clean.to_string();
        } else {
            if !buf.is_empty() {
                buf.push(' ');
            }
            buf.push_str(clean);
        }
    }
    if !buf.is_empty() {
        out.push(buf);
    }
    out
}

/// Official Microsoft Azure Speech Services REST API synthesis (`vi-VN-NamMinhNeural` / `vi-VN-HoaiMyNeural`).
/// Used only when the user configures their own Azure Speech Key in Options.
fn synthesize_azure_neural_wav(
    api_key: &str,
    region: &str,
    xml_lang: &str,
    voice_name: &str,
    pitch_hz: &str,
    rate_str: &str,
    text: &str,
    out_wav: &Path,
) -> Result<u64, String> {
    let key = api_key.trim();
    if key.is_empty() {
        return Err("Chưa có Azure Speech Key".into());
    }
    let reg = if region.trim().is_empty() { "southeastasia" } else { region.trim() };
    let url = format!("https://{}.tts.speech.microsoft.com/cognitiveservices/v1", reg);
    let ssml = format!(
        "<speak version='1.0' xml:lang='{}'><voice xml:lang='{}' name='{}'><prosody pitch='{}' rate='{}'>{}</prosody></voice></speak>",
        xml_lang,
        xml_lang,
        voice_name,
        pitch_hz,
        rate_str,
        escape_xml_text(text)
    );

    let resp = ureq::post(&url)
        .timeout(Duration::from_secs(12))
        .set("Ocp-Apim-Subscription-Key", key)
        .set("Content-Type", "application/ssml+xml")
        .set("X-Microsoft-OutputFormat", "riff-24khz-16bit-mono-pcm")
        .set("User-Agent", "PDFStudio/3.0")
        .send_string(&ssml)
        .map_err(|e| format!("Azure TTS lỗi: {}", e))?;

    let mut bytes = Vec::new();
    resp.into_reader()
        .take(12 * 1024 * 1024)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("Đọc âm thanh Azure lỗi: {}", e))?;

    if bytes.len() < 128 {
        return Err("Azure TTS trả về dữ liệu trống.".into());
    }
    std::fs::write(out_wav, &bytes).map_err(|e| e.to_string())?;
    Ok(wav_duration_ms(out_wav))
}

/// Persistent hidden Windows TTS helper process (auto-prefers Windows Natural/Neural SAPI5 voices
/// like HoaiMy/NamMinh when installed, falling back seamlessly to WinRT OneCore voices).
struct WinRtSynthProcess {
    child: Child,
    base_is_male: bool,
    is_natural_voice: bool,
}

impl WinRtSynthProcess {
    fn spawn(lang_prefix: &str, prefer_male: bool, speaking_rate: f32) -> Option<Self> {
        let prefer_male_i = if prefer_male { 1 } else { 0 };
        let sapi_rate = (((speaking_rate - 1.0) * 6.0).round() as i32).clamp(-6, 6);
        let script = format!(
            r#"
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
[Console]::InputEncoding = [System.Text.Encoding]::UTF8
$targetGender = if ({prefer_male_i} -eq 1) {{ 'Male' }} else {{ 'Female' }}

# 1) Prefer high-quality SAPI5 Natural/Neural voices (e.g. Windows 11 HoaiMy/NamMinh via SAPI5) if installed
$useSapi = $false
$sapiSynth = $null
$genderStr = 'Female'
$isNatural = '0'
try {{
    Add-Type -AssemblyName System.Speech
    $s = New-Object System.Speech.Synthesis.SpeechSynthesizer
    $sapiVoices = $s.GetInstalledVoices() | Where-Object {{ $_.Enabled -and $_.VoiceInfo.Culture.Name.ToLower().StartsWith('{lang_prefix}') }}
    $natVoices = $sapiVoices | Where-Object {{ $_.VoiceInfo.Name -match 'Natural|Neural|HoaiMy|NamMinh|Online' }}
    $picked = $natVoices | Where-Object {{ $_.VoiceInfo.Gender.ToString() -eq $targetGender }} | Select-Object -First 1
    if ($null -eq $picked) {{ $picked = $natVoices | Select-Object -First 1 }}
    if ($null -ne $picked) {{
        $s.SelectVoice($picked.VoiceInfo.Name)
        $s.Rate = {sapi_rate}
        $sapiSynth = $s
        $useSapi = $true
        $genderStr = $picked.VoiceInfo.Gender.ToString()
        $isNatural = '1'
    }} else {{
        $s.Dispose()
    }}
}} catch {{}}

$winrtSynth = $null
$asTask = $null
if (-not $useSapi) {{
    Add-Type -AssemblyName System.Runtime.WindowsRuntime
    $asTaskGeneric = ([System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object {{ $_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 -and $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1' }})[0]
    $asTask = $asTaskGeneric.MakeGenericMethod([Windows.Media.SpeechSynthesis.SpeechSynthesisStream])
    [Windows.Media.SpeechSynthesis.SpeechSynthesizer, Windows.Media.SpeechSynthesis, ContentType=WindowsRuntime] | Out-Null
    [Windows.Media.SpeechSynthesis.SpeechSynthesisStream, Windows.Media.SpeechSynthesis, ContentType=WindowsRuntime] | Out-Null
    $winrtSynth = New-Object Windows.Media.SpeechSynthesis.SpeechSynthesizer
    $matching = [Windows.Media.SpeechSynthesis.SpeechSynthesizer]::AllVoices | Where-Object {{ $_.Language.ToLower().StartsWith('{lang_prefix}') }}
    $natMatch = $matching | Where-Object {{ $_.DisplayName -match 'Natural|Neural|HoaiMy|NamMinh' }}
    $v = $natMatch | Where-Object {{ $_.Gender.ToString() -eq $targetGender }} | Select-Object -First 1
    if ($null -eq $v) {{ $v = $natMatch | Select-Object -First 1 }}
    if ($null -ne $v) {{ $isNatural = '1' }}
    if ($null -eq $v) {{ $v = $matching | Where-Object {{ $_.Gender.ToString() -eq $targetGender }} | Select-Object -First 1 }}
    if ($null -eq $v) {{ $v = $matching | Select-Object -First 1 }}
    if ($null -eq $v) {{ $v = [Windows.Media.SpeechSynthesis.SpeechSynthesizer]::DefaultVoice }}
    if ($null -ne $v) {{
        $winrtSynth.Voice = $v
        $genderStr = $v.Gender.ToString()
    }}
    try {{ $winrtSynth.Options.SpeakingRate = [double]{speaking_rate} }} catch {{}}
}}

[Console]::Out.WriteLine("READY|$genderStr|$isNatural")
[Console]::Out.Flush()
while ($true) {{
    $line = [Console]::In.ReadLine()
    if ($null -eq $line -or $line -eq 'QUIT') {{ break }}
    $parts = $line.Split('|', 2)
    if ($parts.Length -ne 2) {{ continue }}
    $outPath = $parts[0]
    $text = [System.Text.Encoding]::UTF8.GetString([Convert]::FromBase64String($parts[1]))
    try {{
        if ($useSapi) {{
            $sapiSynth.SetOutputToWaveFile($outPath)
            $sapiSynth.Speak($text)
            $sapiSynth.SetOutputToNull()
        }} else {{
            $op = $winrtSynth.SynthesizeTextToStreamAsync($text)
            $stream = $asTask.Invoke($null, @($op)).GetAwaiter().GetResult()
            $netStream = [System.IO.WindowsRuntimeStreamExtensions]::AsStreamForRead($stream)
            $fs = [System.IO.File]::Create($outPath)
            try {{ $netStream.CopyTo($fs) }} finally {{ $fs.Dispose(); $netStream.Dispose(); $stream.Dispose() }}
        }}
        [Console]::Out.WriteLine('OK')
    }} catch {{
        [Console]::Out.WriteLine('ERR')
    }}
    [Console]::Out.Flush()
}}
if ($null -ne $sapiSynth) {{ try {{ $sapiSynth.Dispose() }} catch {{}} }}
if ($null -ne $winrtSynth) {{ try {{ $winrtSynth.Dispose() }} catch {{}} }}
"#
        );

        let mut cmd = Command::new("powershell.exe");
        cmd.args(["-NoProfile", "-NonInteractive", "-Command", &script])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(windows)]
        cmd.creation_flags(CREATE_NO_WINDOW);

        let mut child = cmd.spawn().ok()?;
        let stdout = child.stdout.take()?;
        let mut reader = BufReader::new(stdout);
        let mut ready_line = String::new();
        if reader.read_line(&mut ready_line).ok()? == 0 || !ready_line.starts_with("READY|") {
            let _ = child.kill();
            return None;
        }
        let parts: Vec<&str> = ready_line.trim().split('|').collect();
        let base_is_male = parts.get(1).map(|g| *g == "Male").unwrap_or(false);
        let is_natural_voice = parts.get(2).map(|f| *f == "1").unwrap_or(false);
        child.stdout = Some(reader.into_inner());
        Some(Self {
            child,
            base_is_male,
            is_natural_voice,
        })
    }

    fn synthesize_to_wav(&mut self, text: &str, out_wav: &Path) -> bool {
        let Some(stdin) = self.child.stdin.as_mut() else { return false };
        let b64 = base64::engine::general_purpose::STANDARD.encode(text.as_bytes());
        if writeln!(stdin, "{}|{}", out_wav.to_string_lossy(), b64).is_err() {
            return false;
        }
        let _ = stdin.flush();

        let Some(stdout) = self.child.stdout.as_mut() else { return false };
        let mut line = String::new();
        let mut byte = [0u8; 1];
        while stdout.read_exact(&mut byte).is_ok() {
            if byte[0] == b'\n' {
                break;
            }
            if byte[0] != b'\r' {
                line.push(byte[0] as char);
            }
        }
        line.trim() == "OK" && out_wav.exists()
    }

    fn kill_now(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for WinRtSynthProcess {
    fn drop(&mut self) {
        self.kill_now();
    }
}

/// Non-blocking Multi-Language Read Aloud (TTS) controller supporting:
/// - 100% Offline Studio Voice Shaper: Windows WinRT OneCore + Pure-Rust WSOLA Pitch/Formant/Warmth DSP
///   making all 4 voice profiles (Nam Bắc, Nam Nam, Nữ Bắc, Nữ Nam) unmistakably distinct out of the box!
/// - Optional Official Microsoft Azure Speech REST API (`vi-VN-NamMinhNeural` & `vi-VN-HoaiMyNeural`)
///   when the user configures their own Azure Speech Key in Options.
/// - Zero-lag live voice switching & continuous end-to-end streaming across all pages.
pub struct ReadAloudController {
    generation: Arc<AtomicU64>,
    speaking: Arc<AtomicBool>,
    current_page: Arc<AtomicUsize>,
    active_helper_pid: Arc<Mutex<Option<u32>>>,
    pub neural_installer: NeuralVoiceInstaller,
    pub language: TtsLanguage,
    pub voice_profile: TtsVoiceProfile,
    pub use_neural_online: bool,
    pub azure_speech_key: String,
    pub azure_speech_region: String,
    pub speed: f32, // 0.6 .. 1.8 (1.0 = normal)
}

impl ReadAloudController {
    pub fn new() -> Self {
        Self {
            generation: Arc::new(AtomicU64::new(0)),
            speaking: Arc::new(AtomicBool::new(false)),
            current_page: Arc::new(AtomicUsize::new(usize::MAX)),
            active_helper_pid: Arc::new(Mutex::new(None)),
            neural_installer: NeuralVoiceInstaller::new(),
            language: TtsLanguage::Auto,
            voice_profile: TtsVoiceProfile::FemaleNorth,
            use_neural_online: true,
            azure_speech_key: String::new(),
            azure_speech_region: "southeastasia".to_string(),
            speed: 1.0,
        }
    }

    pub fn active_engine_summary(&self, is_en: bool) -> &'static str {
        if self.use_neural_online && !self.azure_speech_key.trim().is_empty() {
            if is_en { "Microsoft Azure Neural (Cloud)" } else { "Microsoft Azure Neural (Cloud)" }
        } else if is_neural_vi_installed() {
            if is_en { "Piper AI Neural VITS (Offline HD)" } else { "Giọng AI Neural Offline (Piper HD)" }
        } else {
            if is_en { "Windows Built-in Voice (Install AI Pack for natural voice)" } else { "Giọng Windows mặc định (Nên tải gói AI Neural bên dưới)" }
        }
    }

    pub fn is_speaking(&mut self) -> bool {
        self.speaking.load(Ordering::Relaxed)
    }

    /// Returns the 0-based page index currently being spoken (when reading continuously across pages).
    pub fn current_spoken_page(&self) -> Option<usize> {
        let v = self.current_page.load(Ordering::Relaxed);
        if v == usize::MAX { None } else { Some(v) }
    }

    pub fn stop(&mut self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        self.speaking.store(false, Ordering::SeqCst);
        self.current_page.store(usize::MAX, Ordering::SeqCst);
        stop_wav_playback_windows();

        if let Ok(mut pid_guard) = self.active_helper_pid.lock() {
            if let Some(pid) = pid_guard.take() {
                #[cfg(windows)]
                {
                    let mut cmd = Command::new("taskkill");
                    cmd.args(["/F", "/PID", &pid.to_string()]);
                    cmd.creation_flags(CREATE_NO_WINDOW);
                    let _ = cmd.spawn();
                }
            }
        }
    }

    pub fn speak_text(&mut self, text: &str) -> Result<TtsLanguage, String> {
        self.speak_pages(&[(0, text.to_string())])
    }

    /// Continuously reads an arbitrary sequence of `(page_idx, text)` pairs from start to the very end
    /// with NO character limit, streaming paragraph chunks sequentially and reporting the active `page_idx`.
    pub fn speak_pages(&mut self, pages: &[(usize, String)]) -> Result<TtsLanguage, String> {
        self.stop();

        let mut sample_for_lang = String::new();
        let mut items: Vec<(usize, String)> = Vec::new();
        for (p_idx, body) in pages {
            let trimmed = body.trim();
            if trimmed.is_empty() {
                continue;
            }
            if sample_for_lang.len() < 1200 {
                sample_for_lang.push_str(trimmed);
                sample_for_lang.push(' ');
            }
            items.push((*p_idx, trimmed.to_string()));
        }

        if items.is_empty() {
            return Err("Trang này không có lớp văn bản để đọc to (có thể là trang scan ảnh).".into());
        }

        let resolved_lang = match self.language {
            TtsLanguage::Auto => detect_tts_language(&sample_for_lang),
            explicit => explicit,
        };

        let my_gen = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        self.speaking.store(true, Ordering::SeqCst);
        if let Some((first_pg, _)) = items.first() {
            self.current_page.store(*first_pg, Ordering::SeqCst);
        }

        let gen_arc = Arc::clone(&self.generation);
        let speaking_arc = Arc::clone(&self.speaking);
        let page_arc = Arc::clone(&self.current_page);
        let pid_arc = Arc::clone(&self.active_helper_pid);

        let profile = self.voice_profile;
        let speed = self.speed;
        let use_azure = self.use_neural_online && !self.azure_speech_key.trim().is_empty();
        let azure_key = self.azure_speech_key.clone();
        let azure_region = self.azure_speech_region.clone();

        let lang_prefix = resolved_lang.bcp47_prefix().to_string();
        let xml_lang = if resolved_lang == TtsLanguage::English { "en-US" } else { "vi-VN" }.to_string();
        let neural_voice = profile.neural_voice_name(resolved_lang).to_string();
        let neural_pitch = profile.neural_pitch_hz().to_string();
        let effective_rate = (speed.clamp(0.6, 1.8) * profile.base_rate_multiplier()).clamp(0.55, 1.85);
        let rate_pct = ((effective_rate - 1.0) * 100.0).round() as i32;
        let neural_rate = if rate_pct >= 0 { format!("+{}%", rate_pct) } else { format!("{}%", rate_pct) };

        thread::spawn(move || {
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let raw_wav = std::env::temp_dir().join(format!("pdfstudio_raw_{}_{}.wav", my_gen, stamp));
            let play_wav = std::env::temp_dir().join(format!("pdfstudio_play_{}_{}.wav", my_gen, stamp));

            let mut azure_alive = use_azure;
            let mut winrt: Option<WinRtSynthProcess> = None;

            'outer: for (pg_idx, body) in items {
                if gen_arc.load(Ordering::SeqCst) != my_gen {
                    break;
                }
                page_arc.store(pg_idx, Ordering::SeqCst);
                let chunks = split_tts_chunks(&body, 650);

                for chunk in chunks {
                    if gen_arc.load(Ordering::SeqCst) != my_gen {
                        break 'outer;
                    }
                    if chunk.trim().is_empty() {
                        continue;
                    }

                    let mut ready_dur_ms: Option<u64> = None;

                    // 1) Official Azure Speech REST API if user configured an API key
                    if azure_alive {
                        match synthesize_azure_neural_wav(
                            &azure_key,
                            &azure_region,
                            &xml_lang,
                            &neural_voice,
                            &neural_pitch,
                            &neural_rate,
                            &chunk,
                            &play_wav,
                        ) {
                            Ok(dur_ms) if dur_ms > 0 => {
                                ready_dur_ms = Some(dur_ms);
                            }
                            _ => {
                                azure_alive = false;
                            }
                        }
                    }

                    // 2) Local 100% Free Offline Neural AI Voice (Piper VITS — natural Vietnamese/English!)
                    if ready_dur_ms.is_none() {
                        if let Ok(dur_ms) = synthesize_neural_chunk(
                            &chunk,
                            resolved_lang,
                            profile,
                            effective_rate,
                            &raw_wav,
                            &play_wav,
                        ) {
                            if dur_ms > 0 {
                                ready_dur_ms = Some(dur_ms);
                            }
                        }
                    }

                    // 3) Windows Natural SAPI5 / WinRT OneCore + Clean ZNCC WSOLA Fallback
                    if ready_dur_ms.is_none() {
                        if winrt.is_none() {
                            if let Some(proc) = WinRtSynthProcess::spawn(&lang_prefix, profile.is_male(), effective_rate) {
                                if let Ok(mut g) = pid_arc.lock() {
                                    *g = Some(proc.child.id());
                                }
                                winrt = Some(proc);
                            }
                        }
                        if let Some(ref mut proc) = winrt {
                            if gen_arc.load(Ordering::SeqCst) != my_gen {
                                break 'outer;
                            }
                            if proc.synthesize_to_wav(&chunk, &raw_wav) {
                                // If Windows already provided a native Natural voice matching requested gender, skip heavy pitch shift!
                                let shape = if proc.is_natural_voice && proc.base_is_male == profile.is_male() {
                                    VoiceShapeParams { pitch_ratio: 1.0, warmth: 0.04 }
                                } else {
                                    profile.dsp_shape_for_base_gender(proc.base_is_male)
                                };
                                match shape_wav_file(&raw_wav, &play_wav, shape) {
                                    Ok(dur_ms) => ready_dur_ms = Some(dur_ms),
                                    Err(_) => {
                                        let _ = std::fs::copy(&raw_wav, &play_wav);
                                        ready_dur_ms = Some(wav_duration_ms(&play_wav));
                                    }
                                }
                            }
                        }
                    }

                    if gen_arc.load(Ordering::SeqCst) != my_gen {
                        break 'outer;
                    }

                    if let Some(dur_ms) = ready_dur_ms {
                        play_wav_async_windows(&play_wav);
                        let target_wait = Duration::from_millis(dur_ms.saturating_add(90));
                        let started = Instant::now();
                        while started.elapsed() < target_wait {
                            if gen_arc.load(Ordering::SeqCst) != my_gen {
                                break 'outer;
                            }
                            thread::sleep(Duration::from_millis(35));
                        }
                    }
                }
            }

            if let Some(mut proc) = winrt {
                proc.kill_now();
            }
            let _ = std::fs::remove_file(&raw_wav);
            let _ = std::fs::remove_file(&play_wav);

            if gen_arc.load(Ordering::SeqCst) == my_gen {
                speaking_arc.store(false, Ordering::SeqCst);
                page_arc.store(usize::MAX, Ordering::SeqCst);
                if let Ok(mut g) = pid_arc.lock() {
                    *g = None;
                }
            }
        });

        Ok(resolved_lang)
    }
}

impl Drop for ReadAloudController {
    fn drop(&mut self) {
        self.stop();
    }
}
