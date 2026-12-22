//! Pure-Rust Studio Voice DSP (DC-Blocked ZNCC WSOLA Time-Scale + Cubic Resampling + Broadcast EQ).
//!
//! Carefully tuned to preserve natural human vocal formants and Vietnamese tonal clarity
//! without metallic buzzing or helium/chipmunk artifacts.

use std::fs;
use std::path::Path;

#[derive(Debug, Clone, Copy)]
pub struct VoiceShapeParams {
    /// Pitch & vocal-tract formant multiplier (kept in natural range, e.g. 0.85..1.15).
    pub pitch_ratio: f32,
    /// Warmth EQ: positive adds warm low-mid body & softens sibilance; negative adds crisp broadcast clarity.
    pub warmth: f32,
}

/// Reads a standard PCM WAV file, applies clean WSOLA pitch shaping and tone polish,
/// and writes a valid 16-bit PCM WAV file to `out_path`. Returns the output WAV duration in ms.
pub fn shape_wav_file(in_path: &Path, out_path: &Path, params: VoiceShapeParams) -> Result<u64, String> {
    let raw = fs::read(in_path).map_err(|e| format!("Đọc WAV lỗi: {}", e))?;
    let (sample_rate, channels, samples_mono) = decode_wav_to_mono_f32(&raw)?;
    if samples_mono.is_empty() {
        fs::write(out_path, &raw).map_err(|e| e.to_string())?;
        return Ok(0);
    }

    let shaped = shape_pcm_mono(&samples_mono, sample_rate, params);
    let dur_ms = ((shaped.len() as u64) * 1000) / (sample_rate.max(8000) as u64);
    let wav_bytes = encode_mono_f32_to_wav(&shaped, sample_rate, channels);
    fs::write(out_path, wav_bytes).map_err(|e| format!("Ghi WAV lỗi: {}", e))?;
    Ok(dur_ms)
}

/// Computes the duration in milliseconds of a standard PCM WAV file.
pub fn wav_duration_ms(path: &Path) -> u64 {
    let Ok(raw) = fs::read(path) else { return 0 };
    let Ok((sr, _, mono)) = decode_wav_to_mono_f32(&raw) else { return 0 };
    ((mono.len() as u64) * 1000) / (sr.max(8000) as u64)
}

/// Estimates the median voiced fundamental frequency (F0 in Hz) of a WAV file via autocorrelation.
/// Useful for distinguishing Male (~85–155 Hz) vs Female (~175–280 Hz) neural speakers automatically.
pub fn estimate_wav_pitch_hz(path: &Path) -> Option<f32> {
    let raw = fs::read(path).ok()?;
    let (sr, _, mono) = decode_wav_to_mono_f32(&raw).ok()?;
    estimate_pitch_hz(&mono, sr)
}

pub fn estimate_pitch_hz(samples: &[f32], sample_rate: u32) -> Option<f32> {
    if sample_rate < 8000 || samples.len() < (sample_rate as usize / 10) {
        return None;
    }
    let min_lag = (sample_rate / 320).max(16) as usize; // <= 320 Hz
    let max_lag = (sample_rate / 75).min(samples.len() as u32 / 2) as usize; // >= 75 Hz
    let frame_len = (sample_rate as usize * 35) / 1000; // 35 ms
    let hop = frame_len;
    if frame_len <= max_lag + 4 {
        return None;
    }

    let mut f0s = Vec::new();
    let mut pos = 0usize;
    while pos + frame_len + max_lag < samples.len() {
        let slice = &samples[pos..pos + frame_len];
        let energy: f32 = slice.iter().map(|&x| x * x).sum::<f32>() / (frame_len as f32);
        if energy > 0.0008 {
            let mut best_lag = 0usize;
            let mut best_r = 0.0_f32;
            for lag in min_lag..=max_lag {
                let mut dot = 0.0_f32;
                let mut e1 = 1e-7_f32;
                let mut e2 = 1e-7_f32;
                for i in 0..frame_len {
                    let a = samples[pos + i];
                    let b = samples[pos + i + lag];
                    dot += a * b;
                    e1 += a * a;
                    e2 += b * b;
                }
                let r = dot / (e1 * e2).sqrt();
                if r > best_r {
                    best_r = r;
                    best_lag = lag;
                }
            }
            if best_r > 0.55 && best_lag > 0 {
                f0s.push(sample_rate as f32 / best_lag as f32);
            }
        }
        pos += hop;
    }

    if f0s.is_empty() {
        return None;
    }
    f0s.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    Some(f0s[f0s.len() / 2])
}

/// Core pure-Rust DSP pipeline:
/// 1. High-pass DC blocker (60 Hz) to remove rumble/clicks before overlap-add.
/// 2. Zero-mean Normalized Cross-Correlation (ZNCC) WSOLA time-scale by `pitch_ratio`.
/// 3. Catmull-Rom cubic resampling by `pitch_ratio` (preserving speaking duration).
/// 4. Subtle broadcast warmth/clarity tilt EQ + smooth soft-knee peak normalization.
pub fn shape_pcm_mono(input: &[f32], sample_rate: u32, params: VoiceShapeParams) -> Vec<f32> {
    let pitch = params.pitch_ratio.clamp(0.76, 1.24);
    let needs_pitch = (pitch - 1.0).abs() >= 0.012;
    let needs_eq = params.warmth.abs() >= 0.02;

    if !needs_pitch && !needs_eq {
        let mut clean = input.to_vec();
        apply_dc_blocker(&mut clean, sample_rate);
        normalize_soft(&mut clean);
        return clean;
    }

    let mut work = input.to_vec();
    apply_dc_blocker(&mut work, sample_rate);

    // Step 1 & 2: Only run WSOLA + cubic resampling if pitch actually shifts
    let mut pitched = if needs_pitch {
        let stretched = wsola_time_stretch(&work, sample_rate, pitch);
        resample_cubic(&stretched, pitch)
    } else {
        work
    };

    // Step 3: Gentle tone/warmth shaping (preserves crisp Vietnamese tones & consonants)
    if needs_eq {
        apply_warmth_eq(&mut pitched, sample_rate, params.warmth);
    }

    // Step 4: Smooth peak normalization & short fade-in/out to prevent speaker clicks
    normalize_soft(&mut pitched);
    apply_edge_fades(&mut pitched, sample_rate);
    pitched
}

/// 1st-order 60 Hz high-pass filter to eliminate DC offset and low-frequency thumps.
fn apply_dc_blocker(samples: &mut [f32], sample_rate: u32) {
    let sr = sample_rate.max(8000) as f32;
    let rc = 1.0 / (2.0 * std::f32::consts::PI * 60.0);
    let dt = 1.0 / sr;
    let alpha = rc / (rc + dt);
    let mut prev_x = 0.0_f32;
    let mut prev_y = 0.0_f32;
    for s in samples.iter_mut() {
        let x = *s;
        let y = alpha * (prev_y + x - prev_x);
        prev_x = x;
        prev_y = y;
        *s = y;
    }
}

/// Soft peak normalization so output is comfortable, lively, and clip-free.
fn normalize_soft(samples: &mut [f32]) {
    let peak = samples.iter().fold(0.0_f32, |m, &s| m.max(s.abs()));
    if peak > 0.92 {
        let g = 0.90 / peak;
        for s in samples.iter_mut() {
            *s *= g;
        }
    }
}

/// 4 ms linear fade-in & fade-out to avoid playback clicks between streamed chunks.
fn apply_edge_fades(samples: &mut [f32], sample_rate: u32) {
    let fade = ((sample_rate as usize * 4) / 1000).min(samples.len() / 4);
    if fade < 2 {
        return;
    }
    for i in 0..fade {
        let g = (i as f32) / (fade as f32);
        samples[i] *= g;
        let tail = samples.len() - 1 - i;
        samples[tail] *= g;
    }
}

/// Zero-mean Normalized Cross-Correlation (ZNCC) WSOLA time-stretching.
/// Uses exact 50% COLA Hann windowing and full-resolution phase alignment for artifact-free speech.
fn wsola_time_stretch(input: &[f32], sample_rate: u32, stretch_factor: f32) -> Vec<f32> {
    // 26 ms window is ideal for human speech pitch periods (both male 85-150Hz & female 170-260Hz)
    let raw_win = ((sample_rate as f32 * 0.026) as usize).clamp(256, 2048);
    let win_len = raw_win & !1; // even for exact 50% Hann COLA
    let syn_hop = (win_len / 2).max(64);
    let ana_hop_f = (syn_hop as f32) / stretch_factor.clamp(0.65, 1.55);
    let search_rad = (win_len / 3).max(32);

    if input.len() <= win_len + search_rad * 2 {
        return input.to_vec();
    }

    // Periodic Hann window satisfies exact Constant Overlap-Add at 50% hop
    let mut hann = vec![0.0_f32; win_len];
    for (i, w) in hann.iter_mut().enumerate() {
        let phase = std::f32::consts::PI * 2.0 * (i as f32) / (win_len as f32);
        *w = 0.5 * (1.0 - phase.cos());
    }

    let out_est = ((input.len() as f32) * stretch_factor).ceil() as usize + win_len;
    let mut out = vec![0.0_f32; out_est];
    let mut norm = vec![0.0_f32; out_est];

    for i in 0..win_len {
        out[i] += input[i] * hann[i];
        norm[i] += hann[i];
    }

    let mut out_pos = syn_hop;
    let mut ana_pos_f = ana_hop_f;
    let mut last_picked_ana = 0usize;

    while (ana_pos_f as usize) + win_len < input.len() && out_pos + win_len < out.len() {
        let target_ana = ana_pos_f.round() as usize;
        let ref_pos = (last_picked_ana + syn_hop).min(input.len() - win_len);

        let lo = target_ana.saturating_sub(search_rad);
        let hi = (target_ana + search_rad).min(input.len() - win_len);

        // Compute reference segment energy once
        let cmp_len = syn_hop.min(win_len);
        let mut ref_energy = 1e-7_f32;
        for k in 0..cmp_len {
            let a = input[ref_pos + k];
            ref_energy += a * a;
        }
        let ref_norm = ref_energy.sqrt();

        // Full-resolution normalized cross-correlation (stride 1 for crisp vocal phase lock)
        let mut best_pos = target_ana.clamp(lo, hi);
        let mut best_corr = f32::NEG_INFINITY;

        for cand in lo..=hi {
            let mut dot = 0.0_f32;
            let mut e_cand = 1e-7_f32;
            for k in 0..cmp_len {
                let a = input[ref_pos + k];
                let b = input[cand + k];
                dot += a * b;
                e_cand += b * b;
            }
            let score = dot / (ref_norm * e_cand.sqrt());
            if score > best_corr {
                best_corr = score;
                best_pos = cand;
            }
        }

        for i in 0..win_len {
            let w = hann[i];
            out[out_pos + i] += input[best_pos + i] * w;
            norm[out_pos + i] += w;
        }

        last_picked_ana = best_pos;
        out_pos += syn_hop;
        ana_pos_f += ana_hop_f;
    }

    let final_len = out_pos.min(out.len());
    out.truncate(final_len);
    for i in 0..final_len {
        if norm[i] > 1e-4 {
            out[i] /= norm[i];
        }
    }
    out
}

/// Catmull-Rom cubic interpolation resampler (`step = pitch_ratio`).
fn resample_cubic(input: &[f32], step: f32) -> Vec<f32> {
    if input.len() < 4 {
        return input.to_vec();
    }
    let out_len = (((input.len() - 2) as f32) / step).floor().max(1.0) as usize;
    let mut out = Vec::with_capacity(out_len);
    let max_idx = (input.len() - 1) as isize;

    for n in 0..out_len {
        let pos = (n as f32) * step;
        let i1 = pos.floor() as isize;
        let t = pos - (i1 as f32);

        let p0 = input[(i1 - 1).clamp(0, max_idx) as usize];
        let p1 = input[i1.clamp(0, max_idx) as usize];
        let p2 = input[(i1 + 1).clamp(0, max_idx) as usize];
        let p3 = input[(i1 + 2).clamp(0, max_idx) as usize];

        let t2 = t * t;
        let t3 = t2 * t;
        let val = 0.5
            * ((2.0 * p1)
                + (-p0 + p2) * t
                + (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3) * t2
                + (-p0 + 3.0 * p1 - 3.0 * p2 + p3) * t3);
        out.push(val.clamp(-1.0, 1.0));
    }
    out
}

/// Subtle broadcast tilt EQ centered at 850 Hz: preserves Vietnamese consonant clarity
/// while gently adding warm chest resonance (`warmth > 0`) or crisp presence (`warmth < 0`).
fn apply_warmth_eq(samples: &mut [f32], sample_rate: u32, warmth: f32) {
    if warmth.abs() < 0.02 {
        return;
    }
    let fc = 850.0_f32;
    let dt = 1.0 / (sample_rate.max(8000) as f32);
    let rc = 1.0 / (2.0 * std::f32::consts::PI * fc);
    let alpha = dt / (rc + dt);

    let mut lp = 0.0_f32;
    let w = warmth.clamp(-0.30, 0.35);
    for s in samples.iter_mut() {
        let x = *s;
        lp += alpha * (x - lp);
        let hp = x - lp;
        let shaped = if w > 0.0 {
            lp * (1.0 + w * 0.40) + hp * (1.0 - w * 0.14)
        } else {
            let b = -w;
            lp * (1.0 - b * 0.10) + hp * (1.0 + b * 0.32)
        };
        *s = shaped.clamp(-0.98, 0.98);
    }
}

fn decode_wav_to_mono_f32(raw: &[u8]) -> Result<(u32, u16, Vec<f32>), String> {
    if raw.len() < 44 || &raw[0..4] != b"RIFF" || &raw[8..12] != b"WAVE" {
        return Err("Không phải tệp WAV PCM hợp lệ.".into());
    }
    let mut pos = 12usize;
    let mut sample_rate = 16000u32;
    let mut channels = 1u16;
    let mut bits_per_sample = 16u16;
    let mut data_slice: Option<&[u8]> = None;

    while pos + 8 <= raw.len() {
        let chunk_id = &raw[pos..pos + 4];
        let chunk_size = u32::from_le_bytes([raw[pos + 4], raw[pos + 5], raw[pos + 6], raw[pos + 7]]) as usize;
        let body_start = pos + 8;
        let body_end = (body_start + chunk_size).min(raw.len());

        if chunk_id == b"fmt " && body_end - body_start >= 16 {
            channels = u16::from_le_bytes([raw[body_start + 2], raw[body_start + 3]]).max(1);
            sample_rate = u32::from_le_bytes([
                raw[body_start + 4],
                raw[body_start + 5],
                raw[body_start + 6],
                raw[body_start + 7],
            ]);
            bits_per_sample = u16::from_le_bytes([raw[body_start + 14], raw[body_start + 15]]);
        } else if chunk_id == b"data" {
            data_slice = Some(&raw[body_start..body_end]);
            break;
        }
        pos = body_start + chunk_size + (chunk_size & 1);
    }

    let data = data_slice.ok_or_else(|| "Thiếu khối dữ liệu PCM trong WAV.".to_string())?;
    if bits_per_sample != 16 {
        return Err(format!("Chỉ hỗ trợ PCM 16-bit (gặp {}-bit).", bits_per_sample));
    }

    let ch = channels as usize;
    let frame_bytes = ch * 2;
    let num_frames = data.len() / frame_bytes;
    let mut mono = Vec::with_capacity(num_frames);
    for f in 0..num_frames {
        let mut acc = 0.0_f32;
        for c in 0..ch {
            let off = f * frame_bytes + c * 2;
            let s = i16::from_le_bytes([data[off], data[off + 1]]) as f32 / 32768.0;
            acc += s;
        }
        mono.push(acc / (ch as f32));
    }
    Ok((sample_rate, channels, mono))
}

fn encode_mono_f32_to_wav(mono: &[f32], sample_rate: u32, _orig_channels: u16) -> Vec<u8> {
    let channels: u16 = 1;
    let bits: u16 = 16;
    let byte_rate = sample_rate * (channels as u32) * (bits as u32 / 8);
    let block_align = channels * (bits / 8);
    let data_bytes = (mono.len() * 2) as u32;
    let riff_size = 36 + data_bytes;

    let mut out = Vec::with_capacity(44 + data_bytes as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_size.to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&block_align.to_le_bytes());
    out.extend_from_slice(&bits.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_bytes.to_le_bytes());
    for &s in mono {
        let v = (s.clamp(-1.0, 1.0) * 32767.0).round() as i16;
        out.extend_from_slice(&v.to_le_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_wsola_voice_shaper_preserves_duration_and_shifts_pitch() {
        let sr = 16000u32;
        let len = (sr / 2) as usize;
        let tone: Vec<f32> = (0..len)
            .map(|i| (2.0 * std::f32::consts::PI * 220.0 * (i as f32) / (sr as f32)).sin() * 0.6)
            .collect();

        let deep_male = shape_pcm_mono(&tone, sr, VoiceShapeParams { pitch_ratio: 0.85, warmth: 0.20 });
        let bright_female = shape_pcm_mono(&tone, sr, VoiceShapeParams { pitch_ratio: 1.14, warmth: -0.06 });

        assert!(deep_male.len() > len * 7 / 10 && deep_male.len() < len * 13 / 10);
        assert!(bright_female.len() > len * 7 / 10 && bright_female.len() < len * 13 / 10);

        let zc = |v: &[f32]| v.windows(2).filter(|w| w[0] <= 0.0 && w[1] > 0.0).count();
        let zc_orig = zc(&tone);
        let zc_male = zc(&deep_male);
        let zc_female = zc(&bright_female);
        assert!(
            zc_male < (zc_orig as f32 * 0.92) as usize,
            "Expected deeper male pitch ({}) < original ({})",
            zc_male,
            zc_orig
        );
        assert!(
            zc_female > zc_male + 20,
            "Expected female pitch ({}) clearly higher than male ({})",
            zc_female,
            zc_male
        );
    }

    #[test]
    fn test_pitch_estimator_detects_male_vs_female_f0() {
        let sr = 16000u32;
        let len = (sr / 2) as usize;
        let male_tone: Vec<f32> = (0..len)
            .map(|i| (2.0 * std::f32::consts::PI * 115.0 * (i as f32) / (sr as f32)).sin() * 0.5)
            .collect();
        let female_tone: Vec<f32> = (0..len)
            .map(|i| (2.0 * std::f32::consts::PI * 225.0 * (i as f32) / (sr as f32)).sin() * 0.5)
            .collect();

        let f0_m = estimate_pitch_hz(&male_tone, sr).expect("male f0");
        let f0_f = estimate_pitch_hz(&female_tone, sr).expect("female f0");
        assert!((f0_m - 115.0).abs() < 6.0, "got {}", f0_m);
        assert!((f0_f - 225.0).abs() < 8.0, "got {}", f0_f);
    }
}
