//! 100% Free, Open-Source Offline Neural AI TTS Engine (Piper VITS — MIT License).
//!
//! Brings Android-grade (and higher!) natural Vietnamese Neural TTS to Windows PC completely offline
//! without requiring any paid API key:
//! - Female North / South: `vi_VN-vais1000-medium` (22.05 kHz high-clarity VITS neural Vietnamese voice)
//! - Male North / South: `vi_VN-vivos-x_low` (65-speaker VITS neural Vietnamese model with auto-F0 calibrated male voices)
//! - English (optional): auto-uses any `en_US-*.onnx` voice placed in `neural_tts/models/`

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::audio_dsp::{estimate_wav_pitch_hz, shape_wav_file, wav_duration_ms, VoiceShapeParams};
use crate::view_features::{TtsLanguage, TtsVoiceProfile};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const PIPER_WIN_ZIP_URL: &str =
    "https://github.com/rhasspy/piper/releases/download/2023.11.14-2/piper_windows_amd64.zip";

const VAIS_ONNX_URL: &str =
    "https://huggingface.co/rhasspy/piper-voices/resolve/main/vi/vi_VN/vais1000/medium/vi_VN-vais1000-medium.onnx";
const VAIS_JSON_URL: &str =
    "https://huggingface.co/rhasspy/piper-voices/resolve/main/vi/vi_VN/vais1000/medium/vi_VN-vais1000-medium.onnx.json";

const VIVOS_ONNX_URL: &str =
    "https://huggingface.co/rhasspy/piper-voices/resolve/main/vi/vi_VN/vivos/x_low/vi_VN-vivos-x_low.onnx";
const VIVOS_JSON_URL: &str =
    "https://huggingface.co/rhasspy/piper-voices/resolve/main/vi/vi_VN/vivos/x_low/vi_VN-vivos-x_low.onnx.json";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CalibratedSpeakers {
    pub male_north_id: u32,
    pub male_south_id: u32,
}

impl Default for CalibratedSpeakers {
    fn default() -> Self {
        Self {
            male_north_id: 2,
            male_south_id: 5,
        }
    }
}

/// Resolves the storage directory for local Neural TTS binaries & ONNX voice models.
/// Prefers `<exe_dir>/neural_tts` when portable binaries already exist there; otherwise
/// stores under `%LOCALAPPDATA%\PDFStudio\neural_tts`.
pub fn neural_tts_root_dir() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let portable = dir.join("neural_tts");
            if portable.join("piper").join("piper.exe").exists() {
                return portable;
            }
        }
    }
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("APPDATA").map(PathBuf::from))
        .unwrap_or_else(std::env::temp_dir);
    base.join("PDFStudio").join("neural_tts")
}

pub fn piper_exe_path() -> PathBuf {
    neural_tts_root_dir().join("piper").join("piper.exe")
}

pub fn models_dir() -> PathBuf {
    neural_tts_root_dir().join("models")
}

pub fn vais_model_path() -> PathBuf {
    models_dir().join("vi_VN-vais1000-medium.onnx")
}

pub fn vivos_model_path() -> PathBuf {
    models_dir().join("vi_VN-vivos-x_low.onnx")
}

pub fn speaker_map_path() -> PathBuf {
    neural_tts_root_dir().join("speaker_map.json")
}

/// Returns true when the offline Piper Neural engine and Vietnamese VITS model are ready to speak.
pub fn is_neural_vi_installed() -> bool {
    let exe = piper_exe_path();
    let vais = vais_model_path();
    let vais_json = vais.with_extension("onnx.json");
    exe.exists() && vais.exists() && vais_json.exists()
}

/// Finds an optional English `.onnx` Piper model if installed inside `neural_tts/models/`.
pub fn find_english_model_path() -> Option<PathBuf> {
    let dir = models_dir();
    let entries = fs::read_dir(&dir).ok()?;
    for entry in entries.flatten() {
        let p = entry.path();
        if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
            let lower = name.to_lowercase();
            if lower.starts_with("en_") && lower.ends_with(".onnx") {
                let json = PathBuf::from(format!("{}.json", p.display()));
                if json.exists() {
                    return Some(p);
                }
            }
        }
    }
    None
}

pub fn load_calibrated_speakers() -> CalibratedSpeakers {
    let path = speaker_map_path();
    if let Ok(txt) = fs::read_to_string(&path) {
        if let Ok(parsed) = serde_json::from_str::<CalibratedSpeakers>(&txt) {
            return parsed;
        }
    }
    CalibratedSpeakers::default()
}

/// Synthesizes a chunk of text into `out_wav` using the local Piper Neural VITS engine.
/// Returns `Ok(duration_ms)` on success, or `Err(reason)` if neural voice is unavailable for this language.
pub fn synthesize_neural_chunk(
    text: &str,
    lang: TtsLanguage,
    profile: TtsVoiceProfile,
    effective_rate: f32,
    raw_wav: &Path,
    out_wav: &Path,
) -> Result<u64, String> {
    let exe = piper_exe_path();
    if !exe.exists() {
        return Err("Chưa cài bộ giọng AI Neural Offline (Piper).".into());
    }

    let (model_path, speaker_id, polish) = match lang {
        TtsLanguage::English => {
            let Some(en_model) = find_english_model_path() else {
                return Err("Chưa có model Neural tiếng Anh.".into());
            };
            let shape = match profile {
                TtsVoiceProfile::MaleNorth => VoiceShapeParams { pitch_ratio: 0.88, warmth: 0.16 },
                TtsVoiceProfile::MaleSouth => VoiceShapeParams { pitch_ratio: 0.93, warmth: 0.10 },
                TtsVoiceProfile::FemaleNorth => VoiceShapeParams { pitch_ratio: 1.00, warmth: -0.04 },
                TtsVoiceProfile::FemaleSouth => VoiceShapeParams { pitch_ratio: 0.96, warmth: 0.12 },
            };
            (en_model, None, shape)
        }
        _ => {
            // Vietnamese:
            // - Female profiles use studio-grade 22.05 kHz `vi_VN-vais1000-medium.onnx` directly!
            // - Male profiles use genuine native Vietnamese male speakers in `vi_VN-vivos-x_low.onnx`
            //   when present (calibrated via F0 pitch detection), or fallback smoothly to vais1000!
            let vais = vais_model_path();
            let vivos = vivos_model_path();
            let vivos_ok = vivos.exists() && vivos.with_extension("onnx.json").exists();
            let vais_ok = vais.exists() && vais.with_extension("onnx.json").exists();

            if !vais_ok && !vivos_ok {
                return Err("Chưa có gói giọng AI Neural tiếng Việt.".into());
            }

            if profile.is_male() && vivos_ok {
                let cal = load_calibrated_speakers();
                let spk = if profile == TtsVoiceProfile::MaleNorth {
                    cal.male_north_id
                } else {
                    cal.male_south_id
                };
                // Real native Vietnamese male neural voice — NO pitch distortion needed, just clean warm EQ!
                let eq = if profile == TtsVoiceProfile::MaleNorth {
                    VoiceShapeParams { pitch_ratio: 1.00, warmth: 0.16 }
                } else {
                    VoiceShapeParams { pitch_ratio: 1.00, warmth: 0.06 }
                };
                (vivos, Some(spk), eq)
            } else if vais_ok {
                let shape = match profile {
                    TtsVoiceProfile::FemaleNorth => VoiceShapeParams { pitch_ratio: 1.00, warmth: -0.04 },
                    TtsVoiceProfile::FemaleSouth => VoiceShapeParams { pitch_ratio: 0.96, warmth: 0.14 },
                    TtsVoiceProfile::MaleNorth => VoiceShapeParams { pitch_ratio: 0.85, warmth: 0.20 },
                    TtsVoiceProfile::MaleSouth => VoiceShapeParams { pitch_ratio: 0.89, warmth: 0.12 },
                };
                (vais, None, shape)
            } else {
                (vivos, Some(0), VoiceShapeParams { pitch_ratio: 1.0, warmth: 0.0 })
            }
        }
    };

    // Piper's `--length_scale` is inverse of speed (1.0 = normal, 1.1 = slower, 0.9 = faster)
    let length_scale = (1.0 / effective_rate.clamp(0.55, 1.85)).clamp(0.55, 1.85);
    run_piper_once(&exe, &model_path, speaker_id, length_scale, text, raw_wav)?;

    // Apply clean DC-blocker + gentle broadcast polish (zero WSOLA when pitch_ratio == 1.0!)
    match shape_wav_file(raw_wav, out_wav, polish) {
        Ok(dur) if dur > 0 => Ok(dur),
        _ => {
            fs::copy(raw_wav, out_wav).map_err(|e| e.to_string())?;
            Ok(wav_duration_ms(out_wav))
        }
    }
}

fn run_piper_once(
    exe: &Path,
    model: &Path,
    speaker_id: Option<u32>,
    length_scale: f32,
    text: &str,
    out_wav: &Path,
) -> Result<(), String> {
    let mut cmd = Command::new(exe);
    cmd.arg("--model")
        .arg(model)
        .arg("--output_file")
        .arg(out_wav)
        .arg("--length_scale")
        .arg(format!("{:.3}", length_scale))
        .arg("--sentence_silence")
        .arg("0.22");
    if let Some(spk) = speaker_id {
        cmd.arg("--speaker").arg(spk.to_string());
    }
    if let Some(parent) = exe.parent() {
        cmd.current_dir(parent);
    }
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Không chạy được Piper Neural TTS: {}", e))?;

    if let Some(mut stdin) = child.stdin.take() {
        // Normalize newlines to spaces so Piper synthesizes a single clean WAV output
        let normalized = text.replace('\r', " ").replace('\n', " ");
        let _ = stdin.write_all(normalized.as_bytes());
        let _ = stdin.write_all(b"\n");
        let _ = stdin.flush();
    }

    let status = child
        .wait()
        .map_err(|e| format!("Lỗi chờ Piper Neural TTS: {}", e))?;
    if !status.success() || !out_wav.exists() {
        return Err("Piper Neural TTS không tạo được tệp âm thanh.".into());
    }
    Ok(())
}

/// Auto-calibrates `vi_VN-vivos-x_low.onnx` by measuring median F0 pitch of candidate speakers,
/// selecting two genuine deep/warm Vietnamese Male speakers (F0 ~95–150 Hz) automatically.
pub fn calibrate_vivos_male_speakers() -> Result<CalibratedSpeakers, String> {
    let exe = piper_exe_path();
    let vivos = vivos_model_path();
    if !exe.exists() || !vivos.exists() {
        return Err("Thiếu Piper hoặc model VIVOS.".into());
    }

    let probe_wav = std::env::temp_dir().join("pdfstudio_vivos_probe.wav");
    let mut males: Vec<(u32, f32)> = Vec::new();
    // Probe 16 speakers across VIVOS (takes ~1.5s total) to find the clearest male voices
    let candidates: [u32; 16] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 22, 23, 24, 25];
    for spk in candidates {
        if run_piper_once(
            &exe,
            &vivos,
            Some(spk),
            1.0,
            "Xin chào bạn, chúc bạn đọc sách thật vui vẻ.",
            &probe_wav,
        )
        .is_ok()
        {
            if let Some(f0) = estimate_wav_pitch_hz(&probe_wav) {
                if (85.0..=158.0).contains(&f0) {
                    males.push((spk, f0));
                }
            }
        }
    }
    let _ = fs::remove_file(&probe_wav);

    let result = if males.len() >= 2 {
        // Sort by F0 ascending: deeper baritone -> MaleNorth, warmer mid-male -> MaleSouth
        males.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));
        let deep_idx = (males.len() / 4).min(males.len() - 1);
        let warm_idx = ((males.len() * 3) / 4).min(males.len() - 1).max(deep_idx + 1).min(males.len() - 1);
        CalibratedSpeakers {
            male_north_id: males[deep_idx].0,
            male_south_id: males[warm_idx].0,
        }
    } else if let Some(&(only_id, _)) = males.first() {
        CalibratedSpeakers {
            male_north_id: only_id,
            male_south_id: only_id,
        }
    } else {
        CalibratedSpeakers::default()
    };

    if let Ok(json) = serde_json::to_string_pretty(&result) {
        let _ = fs::write(speaker_map_path(), json);
    }
    Ok(result)
}

/// Non-blocking background downloader/installer for the free MIT Piper Neural Vietnamese Voice Pack.
pub struct NeuralVoiceInstaller {
    running: Arc<AtomicBool>,
    progress_pct: Arc<AtomicU8>,
    status_vi: Arc<Mutex<String>>,
    status_en: Arc<Mutex<String>>,
    last_error: Arc<Mutex<Option<String>>>,
}

impl NeuralVoiceInstaller {
    pub fn new() -> Self {
        Self {
            running: Arc::new(AtomicBool::new(false)),
            progress_pct: Arc::new(AtomicU8::new(0)),
            status_vi: Arc::new(Mutex::new(String::new())),
            status_en: Arc::new(Mutex::new(String::new())),
            last_error: Arc::new(Mutex::new(None)),
        }
    }

    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::Relaxed)
    }

    pub fn progress_pct(&self) -> u8 {
        self.progress_pct.load(Ordering::Relaxed)
    }

    pub fn status_text(&self, is_en: bool) -> String {
        let guard = if is_en {
            self.status_en.lock()
        } else {
            self.status_vi.lock()
        };
        guard.map(|s| s.clone()).unwrap_or_default()
    }

    pub fn last_error(&self) -> Option<String> {
        self.last_error.lock().ok().and_then(|e| e.clone())
    }

    /// Starts downloading and installing Piper + Vietnamese Neural VITS voices on a background thread.
    pub fn start_install(&self) {
        if self.running.swap(true, Ordering::SeqCst) {
            return;
        }
        self.progress_pct.store(2, Ordering::SeqCst);
        if let Ok(mut e) = self.last_error.lock() {
            *e = None;
        }

        let running = Arc::clone(&self.running);
        let pct = Arc::clone(&self.progress_pct);
        let st_vi = Arc::clone(&self.status_vi);
        let st_en = Arc::clone(&self.status_en);
        let err_arc = Arc::clone(&self.last_error);

        let set_msg = |vi: &str, en: &str, p: u8, st_vi: &Arc<Mutex<String>>, st_en: &Arc<Mutex<String>>, pct: &Arc<AtomicU8>| {
            pct.store(p, Ordering::SeqCst);
            if let Ok(mut g) = st_vi.lock() {
                *g = vi.to_string();
            }
            if let Ok(mut g) = st_en.lock() {
                *g = en.to_string();
            }
        };

        set_msg(
            "Đang chuẩn bị thư mục giọng AI Neural...",
            "Preparing local Neural TTS folder...",
            4,
            &st_vi,
            &st_en,
            &pct,
        );

        thread::spawn(move || {
            let outcome: Result<(), String> = (|| {
                let root = neural_tts_root_dir();
                let piper_dir = root.join("piper");
                let mod_dir = root.join("models");
                fs::create_dir_all(&piper_dir).map_err(|e| format!("Không tạo được thư mục piper: {}", e))?;
                fs::create_dir_all(&mod_dir).map_err(|e| format!("Không tạo được thư mục models: {}", e))?;

                // 1) Piper Windows Engine (~20 MB)
                if !piper_exe_path().exists() {
                    set_msg(
                        "Bước 1/4: Đang tải bộ máy Piper Neural (MIT, ~20 MB)...",
                        "Step 1/4: Downloading Piper Neural Engine (MIT, ~20 MB)...",
                        10,
                        &st_vi,
                        &st_en,
                        &pct,
                    );
                    let zip_tmp = root.join("piper_windows_amd64.zip.part");
                    download_file(PIPER_WIN_ZIP_URL, &zip_tmp)?;
                    set_msg(
                        "Bước 1/4: Đang giải nén Piper Neural...",
                        "Step 1/4: Extracting Piper Neural Engine...",
                        28,
                        &st_vi,
                        &st_en,
                        &pct,
                    );
                    extract_piper_zip(&zip_tmp, &piper_dir)?;
                    let _ = fs::remove_file(&zip_tmp);
                }

                // 2) Vietnamese High-Quality Female Neural Model (vais1000-medium, ~63 MB)
                let vais = vais_model_path();
                let vais_json = vais.with_extension("onnx.json");
                if !vais.exists() {
                    set_msg(
                        "Bước 2/4: Đang tải giọng AI Nữ tiếng Việt HD (vais1000-medium, ~63 MB)...",
                        "Step 2/4: Downloading HD Vietnamese Female Neural voice (~63 MB)...",
                        35,
                        &st_vi,
                        &st_en,
                        &pct,
                    );
                    download_file(VAIS_ONNX_URL, &vais)?;
                }
                if !vais_json.exists() {
                    download_file(VAIS_JSON_URL, &vais_json)?;
                }

                // 3) Vietnamese Multi-Speaker Neural Model (vivos-x_low, ~18 MB — genuine Male voices!)
                let vivos = vivos_model_path();
                let vivos_json = vivos.with_extension("onnx.json");
                if !vivos.exists() {
                    set_msg(
                        "Bước 3/4: Đang tải giọng AI Nam tiếng Việt (vivos, ~18 MB)...",
                        "Step 3/4: Downloading Vietnamese Male Neural voice (~18 MB)...",
                        72,
                        &st_vi,
                        &st_en,
                        &pct,
                    );
                    download_file(VIVOS_ONNX_URL, &vivos)?;
                }
                if !vivos_json.exists() {
                    download_file(VIVOS_JSON_URL, &vivos_json)?;
                }

                // 4) Auto-calibrate VIVOS male speaker IDs via F0 pitch detection
                set_msg(
                    "Bước 4/4: Đang hiệu chỉnh giọng Nam Bắc / Nam Nam tự nhiên...",
                    "Step 4/4: Calibrating natural Male Vietnamese speakers...",
                    90,
                    &st_vi,
                    &st_en,
                    &pct,
                );
                let _ = calibrate_vivos_male_speakers();

                set_msg(
                    "Hoàn tất! Giọng AI Neural tiếng Việt Offline đã sẵn sàng.",
                    "Done! Offline Vietnamese Neural AI voices are ready.",
                    100,
                    &st_vi,
                    &st_en,
                    &pct,
                );
                Ok(())
            })();

            if let Err(err) = outcome {
                if let Ok(mut g) = err_arc.lock() {
                    *g = Some(err.clone());
                }
                if let Ok(mut g) = st_vi.lock() {
                    *g = format!("Lỗi cài giọng AI: {}", err);
                }
                if let Ok(mut g) = st_en.lock() {
                    *g = format!("Neural voice install error: {}", err);
                }
            }
            running.store(false, Ordering::SeqCst);
        });
    }
}

fn download_file(url: &str, dest: &Path) -> Result<(), String> {
    let tmp = dest.with_extension("download_part");
    let resp = ureq::get(url)
        .timeout(Duration::from_secs(180))
        .set("User-Agent", "PDFStudio/3.0")
        .call()
        .map_err(|e| format!("Không tải được {}: {}", url, e))?;

    let mut reader = resp.into_reader();
    let mut out = File::create(&tmp).map_err(|e| format!("Không tạo được tệp tạm: {}", e))?;
    io::copy(&mut reader, &mut out).map_err(|e| format!("Lỗi lưu tệp tải xuống: {}", e))?;
    out.flush().map_err(|e| e.to_string())?;
    drop(out);

    let meta = fs::metadata(&tmp).map_err(|e| e.to_string())?;
    if meta.len() < 128 {
        let _ = fs::remove_file(&tmp);
        return Err("Tệp tải về bị rỗng hoặc lỗi mạng.".into());
    }
    if dest.exists() {
        let _ = fs::remove_file(dest);
    }
    fs::rename(&tmp, dest).map_err(|e| format!("Không lưu được tệp {}: {}", dest.display(), e))?;
    Ok(())
}

fn extract_piper_zip(zip_path: &Path, dest_dir: &Path) -> Result<(), String> {
    let file = File::open(zip_path).map_err(|e| format!("Không mở được zip Piper: {}", e))?;
    let mut archive = zip::ZipArchive::new(file).map_err(|e| format!("Zip Piper lỗi: {}", e))?;

    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(|e| e.to_string())?;
        let raw_name = entry.name().replace('\\', "/");
        // Strip leading `piper/` directory inside the release archive so `piper.exe` lands at `dest_dir/piper.exe`
        let rel = raw_name.strip_prefix("piper/").unwrap_or(&raw_name);
        if rel.is_empty() || rel.contains("..") {
            continue;
        }
        let target = dest_dir.join(rel);
        if entry.is_dir() {
            fs::create_dir_all(&target).map_err(|e| e.to_string())?;
        } else {
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            let mut out = File::create(&target).map_err(|e| e.to_string())?;
            let mut buf = [0u8; 32768];
            loop {
                let n = entry.read(&mut buf).map_err(|e| e.to_string())?;
                if n == 0 {
                    break;
                }
                out.write_all(&buf[..n]).map_err(|e| e.to_string())?;
            }
        }
    }
    if !dest_dir.join("piper.exe").exists() {
        return Err("Không tìm thấy piper.exe sau khi giải nén.".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_neural_paths_and_default_calibration() {
        let root = neural_tts_root_dir();
        assert!(root.to_string_lossy().contains("neural_tts"));
        let cal = CalibratedSpeakers::default();
        assert_ne!(cal.male_north_id, cal.male_south_id);
    }
}
