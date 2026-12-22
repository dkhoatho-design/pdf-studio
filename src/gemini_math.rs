//! Opt-in online Google Gemini Multimodal API client (pure Rust via `ureq`, MIT License).
//!
//! Replaces Mathpix completely for:
//! - High-accuracy Vietnamese OCR + Mathematical LaTeX recognition on full PDF pages (-> Word OMML)
//! - Cropped formula image recognition (-> clean LaTeX -> editable MS Equation OMML)
//!
//! Supports entering one OR multiple Gemini API keys (separated by newline, comma, or semicolon)
//! plus automatic detection of `GEMINI_API_KEY` / `GOOGLE_API_KEY` environment variables, with
//! automatic key & model selection and failover when a key hits rate limits (HTTP 429) or errors.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use base64::Engine as _;
use serde_json::json;

/// Preferred Gemini multimodal models in priority order (automatic fallback if a key lacks one).
pub const GEMINI_PREFERRED_MODELS: &[&str] = &[
    "gemini-2.5-flash",
    "gemini-2.0-flash",
    "gemini-1.5-flash",
];

static LAST_WORKING_KEY_IDX: AtomicUsize = AtomicUsize::new(0);

#[derive(Debug, Clone)]
pub struct GeminiKeyPool {
    /// Cleaned, deduplicated list of candidate API keys (user-entered first, then env fallback).
    pub keys: Vec<String>,
    /// Optional preferred model override; empty = auto-select from `GEMINI_PREFERRED_MODELS`.
    pub preferred_model: String,
}

impl GeminiKeyPool {
    /// Builds a key pool from user-entered raw text (supports newline, comma, or semicolon separated keys)
    /// and automatically appends environment keys (`GEMINI_API_KEY`, `GOOGLE_API_KEY`) as fallback.
    pub fn from_input_with_env(raw_input: &str) -> Self {
        let mut keys = parse_gemini_keys(raw_input);
        for env_name in ["GEMINI_API_KEY", "GOOGLE_API_KEY"] {
            if let Ok(val) = std::env::var(env_name) {
                for k in parse_gemini_keys(&val) {
                    if !keys.iter().any(|existing| existing == &k) {
                        keys.push(k);
                    }
                }
            }
        }
        // Sort so standard Google AI Studio keys (`AIza...`) are prioritized first while preserving relative order
        keys.sort_by_key(|k| if k.starts_with("AIza") { 0u8 } else { 1u8 });
        Self {
            keys,
            preferred_model: String::new(),
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.keys.is_empty() {
            return Err(
                "Chưa có Gemini API key. Vui lòng nhập ít nhất 1 Gemini API key (hoặc đặt biến môi trường GEMINI_API_KEY)."
                    .into(),
            );
        }
        Ok(())
    }

    /// Returns the currently auto-selected primary key (masked for safe UI display) and 1-based index.
    pub fn active_key_summary(&self) -> Option<(usize, String)> {
        if self.keys.is_empty() {
            return None;
        }
        let idx = LAST_WORKING_KEY_IDX.load(Ordering::Relaxed) % self.keys.len();
        Some((idx + 1, mask_api_key(&self.keys[idx])))
    }

    /// Returns keys ordered starting from the last known working key for automatic round-robin failover.
    pub fn ordered_keys(&self) -> Vec<(usize, &str)> {
        if self.keys.is_empty() {
            return Vec::new();
        }
        let n = self.keys.len();
        let start = LAST_WORKING_KEY_IDX.load(Ordering::Relaxed) % n;
        (0..n)
            .map(|offset| {
                let idx = (start + offset) % n;
                (idx, self.keys[idx].as_str())
            })
            .collect()
    }

    fn candidate_models(&self) -> Vec<&str> {
        let mut out = Vec::new();
        let pref = self.preferred_model.trim();
        if !pref.is_empty() {
            out.push(pref);
        }
        for &m in GEMINI_PREFERRED_MODELS {
            if !out.contains(&m) {
                out.push(m);
            }
        }
        out
    }

    /// Probes all candidate keys against Gemini's lightweight `models` endpoint and automatically
    /// selects the first working key + best available flash model!
    pub fn auto_select_working_key(&self) -> Result<(usize, String, String), String> {
        self.validate()?;
        let mut last_err = String::from("Không kết nối được máy chủ Gemini.");

        for (idx, key) in self.ordered_keys() {
            let url = format!(
                "https://generativelanguage.googleapis.com/v1beta/models?key={}",
                key
            );
            match ureq::get(&url).timeout(Duration::from_secs(12)).call() {
                Ok(resp) => {
                    let json_val: serde_json::Value = resp.into_json().unwrap_or_default();
                    let available_names: Vec<String> = json_val
                        .get("models")
                        .and_then(|v| v.as_array())
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|m| m.get("name").and_then(|n| n.as_str()))
                                .map(|s| s.trim_start_matches("models/").to_string())
                                .collect()
                        })
                        .unwrap_or_default();

                    let picked_model = GEMINI_PREFERRED_MODELS
                        .iter()
                        .find(|&&pref| available_names.iter().any(|a| a == pref))
                        .copied()
                        .or_else(|| {
                            available_names
                                .iter()
                                .find(|n| n.contains("flash"))
                                .map(|s| s.as_str())
                        })
                        .unwrap_or(GEMINI_PREFERRED_MODELS[0])
                        .to_string();

                    LAST_WORKING_KEY_IDX.store(idx, Ordering::Relaxed);
                    return Ok((idx + 1, mask_api_key(key), picked_model));
                }
                Err(ureq::Error::Status(code, resp)) => {
                    let body = resp.into_string().unwrap_or_default();
                    last_err = format!(
                        "Key #{} ({}) trả mã {}: {}",
                        idx + 1,
                        mask_api_key(key),
                        code,
                        extract_gemini_error(&body)
                    );
                }
                Err(e) => {
                    last_err = format!("Lỗi mạng với Key #{}: {}", idx + 1, e);
                }
            }
        }
        Err(last_err)
    }
}

/// Parses one or multiple Gemini API keys from newline/comma/semicolon/whitespace-separated text.
pub fn parse_gemini_keys(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    for token in raw.split(|c: char| c == '\n' || c == '\r' || c == ',' || c == ';' || c.is_whitespace()) {
        let cleaned = token.trim().trim_matches('"').trim_matches('\'');
        if cleaned.len() >= 10 && !out.iter().any(|k: &String| k == cleaned) {
            out.push(cleaned.to_string());
        }
    }
    out
}

/// Masks an API key safely for UI display (`AIzaSy...9xQ2`).
pub fn mask_api_key(key: &str) -> String {
    let chars: Vec<char> = key.chars().collect();
    if chars.len() <= 10 {
        return "****".into();
    }
    let head: String = chars[..6].iter().collect();
    let tail: String = chars[chars.len() - 4..].iter().collect();
    format!("{}...{}", head, tail)
}

#[derive(Debug, Clone)]
pub struct GeminiFormulaResult {
    pub latex: String,
    pub text: String,
    pub model: String,
    pub key_hint: String,
}

fn extract_gemini_error(raw_body: &str) -> String {
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(raw_body) {
        if let Some(msg) = v
            .get("error")
            .and_then(|e| e.get("message"))
            .and_then(|m| m.as_str())
        {
            return msg.chars().take(180).collect();
        }
    }
    raw_body.chars().take(160).collect()
}

fn call_gemini_vision(
    png_bytes: &[u8],
    prompt: &str,
    pool: &GeminiKeyPool,
) -> Result<(String, String, String), String> {
    pool.validate()?;
    let b64 = base64::engine::general_purpose::STANDARD.encode(png_bytes);
    let body = json!({
        "contents": [{
            "parts": [
                { "text": prompt },
                {
                    "inline_data": {
                        "mime_type": "image/png",
                        "data": b64
                    }
                }
            ]
        }],
        "generationConfig": {
            "temperature": 0.05,
            "maxOutputTokens": 4096
        }
    });

    let models = pool.candidate_models();
    let mut last_err = String::from("Không thể gọi Gemini API.");

    for (key_idx, key) in pool.ordered_keys() {
        let mut key_auth_or_quota_failed = false;

        for &model in &models {
            let url = format!(
                "https://generativelanguage.googleapis.com/v1beta/models/{}:generateContent?key={}",
                model, key
            );

            match ureq::post(&url)
                .timeout(Duration::from_secs(45))
                .send_json(body.clone())
            {
                Ok(resp) => {
                    let data: serde_json::Value = resp
                        .into_json()
                        .map_err(|e| format!("Lỗi đọc JSON từ Gemini: {}", e))?;

                    let text = data
                        .get("candidates")
                        .and_then(|c| c.get(0))
                        .and_then(|c| c.get("content"))
                        .and_then(|c| c.get("parts"))
                        .and_then(|p| p.as_array())
                        .map(|parts| {
                            parts
                                .iter()
                                .filter_map(|p| p.get("text").and_then(|t| t.as_str()))
                                .collect::<Vec<_>>()
                                .join("")
                        })
                        .unwrap_or_default()
                        .trim()
                        .to_string();

                    if !text.is_empty() {
                        LAST_WORKING_KEY_IDX.store(key_idx, Ordering::Relaxed);
                        return Ok((text, model.to_string(), format!("Key #{} ({})", key_idx + 1, mask_api_key(key))));
                    }
                    last_err = format!("Gemini ({}) trả về kết quả rỗng.", model);
                }
                Err(ureq::Error::Status(code, resp)) => {
                    let err_body = resp.into_string().unwrap_or_default();
                    let detail = extract_gemini_error(&err_body);
                    last_err = format!("Gemini {} (Key #{}) lỗi {}: {}", model, key_idx + 1, code, detail);
                    // 401/403 (bad key) or 429 (quota exceeded) -> immediately switch to next API key!
                    if code == 401 || code == 403 || code == 429 {
                        key_auth_or_quota_failed = true;
                        break;
                    }
                    // 404 (model unavailable on this key) -> try next model with same key
                }
                Err(e) => {
                    last_err = format!("Lỗi kết nối Gemini: {}", e);
                    break;
                }
            }
        }

        if !key_auth_or_quota_failed && pool.keys.len() == 1 {
            break;
        }
    }

    Err(last_err)
}

/// Cleans Markdown code fences and outer `$` / `$$` wrappers from Gemini formula responses.
pub fn clean_gemini_latex(raw: &str) -> String {
    let mut s = raw.trim().to_string();
    if s.starts_with("```") {
        if let Some(nl) = s.find('\n') {
            s = s[nl + 1..].to_string();
        }
        if let Some(end) = s.rfind("```") {
            s = s[..end].to_string();
        }
        s = s.trim().to_string();
    }
    if s.starts_with("$$") && s.ends_with("$$") && s.len() > 4 {
        s = s[2..s.len() - 2].trim().to_string();
    } else if s.starts_with('$') && s.ends_with('$') && s.len() > 2 && !s[1..s.len() - 1].contains('$') {
        s = s[1..s.len() - 1].trim().to_string();
    } else if s.starts_with(r"\[") && s.ends_with(r"\]") && s.len() > 4 {
        s = s[2..s.len() - 2].trim().to_string();
    }
    s
}

/// Recognizes a cropped formula PNG image using Gemini Vision and returns clean LaTeX for OMML export.
pub fn recognize_formula_image_gemini(
    png_bytes: &[u8],
    pool: &GeminiKeyPool,
) -> Result<GeminiFormulaResult, String> {
    let prompt = "You are a precise mathematical OCR engine. Transcribe the exact mathematical formula in this image into clean LaTeX ONLY. \
Rules:\n\
- Output ONLY the raw LaTeX expression (no explanations, no markdown fences, no surrounding $ or $$).\n\
- Pay extreme attention to minus signs (-), exponents (^{}), subscripts (_{}), fractions (\\frac{num}{den}), roots (\\sqrt{}), integrals, limits, systems of equations (\\begin{cases}...\\end{cases}), and matrices (\\begin{pmatrix}...\\end{pmatrix}).\n\
- If Vietnamese words appear inside the expression, preserve all Vietnamese diacritics accurately inside \\text{...}.";

    let (raw, model, key_hint) = call_gemini_vision(png_bytes, prompt, pool)?;
    let latex = clean_gemini_latex(&raw);
    Ok(GeminiFormulaResult {
        latex,
        text: raw,
        model,
        key_hint,
    })
}

/// Transcribes a full Vietnamese + Math PDF page PNG into clean lines with LaTeX formulas
/// ready to be converted into native editable Word paragraphs + MS Equation OMML objects!
pub fn recognize_page_lines_gemini(
    png_bytes: &[u8],
    pool: &GeminiKeyPool,
) -> Result<(Vec<String>, String), String> {
    let prompt = "You are an expert Vietnamese document & mathematics OCR transcriber converting a PDF page to editable Word text + LaTeX math.\n\
Transcribe ALL text and mathematical formulas on this page faithfully in reading order:\n\
- Preserve Vietnamese text with 100% accurate diacritics, headings, numbering (Câu 1, Bài 1, a), b)...).\n\
- Wrap inline math in $...$ and standalone/display equations in $$...$$ on their own line.\n\
- Use standard LaTeX for fractions (\\frac{a}{b}), exponents (x^{2}), subscripts (x_{1}), roots (\\sqrt{...}), minus signs (-), systems (\\begin{cases}...\\end{cases}), and matrices (\\begin{pmatrix}...\\end{pmatrix}).\n\
- Output ONLY the transcribed content with clean line breaks (no commentary, no markdown code blocks).";

    let (raw, model, key_hint) = call_gemini_vision(png_bytes, prompt, pool)?;
    let mut cleaned = raw.trim().to_string();
    if cleaned.starts_with("```") {
        if let Some(nl) = cleaned.find('\n') {
            cleaned = cleaned[nl + 1..].to_string();
        }
        if let Some(end) = cleaned.rfind("```") {
            cleaned = cleaned[..end].to_string();
        }
    }

    let lines: Vec<String> = cleaned
        .lines()
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
        .collect();

    Ok((lines, format!("Gemini {} ({})", model, key_hint)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_gemini_key_pool_parsing_priority_and_masking() {
        let raw = "  custom_key_123456 , AIzaSyTestKeyOne1234567890\nAIzaSyTestKeyTwo0987654321; AIzaSyTestKeyOne1234567890 ";
        let keys = parse_gemini_keys(raw);
        assert_eq!(keys.len(), 3); // deduplicated

        let mut pool = GeminiKeyPool {
            keys,
            preferred_model: String::new(),
        };
        pool.keys.sort_by_key(|k| if k.starts_with("AIza") { 0u8 } else { 1u8 });
        assert!(pool.keys[0].starts_with("AIza"));
        assert_eq!(mask_api_key("AIzaSyTestKeyOne1234567890"), "AIzaSy...7890");
    }

    #[test]
    fn test_clean_gemini_latex_strips_fences_and_dollars() {
        assert_eq!(
            clean_gemini_latex("```latex\n$$\\frac{-b \\pm \\sqrt{\\Delta}}{2a}$$\n```"),
            r"\frac{-b \pm \sqrt{\Delta}}{2a}"
        );
        assert_eq!(clean_gemini_latex("$x^{2} - 3x + 2 = 0$"), "x^{2} - 3x + 2 = 0");
    }
}
