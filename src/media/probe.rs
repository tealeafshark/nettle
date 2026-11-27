// SPDX-License-Identifier: GPL-3.0-only

//! Media probing (`ffprobe`), audio waveform + 48 kHz PCM extraction (`ffmpeg`),
//! and fast single-frame RGBA decoding for scrubbing & timeline preview.

use crate::editor::playback::{PLAYBACK_CHANNELS, PLAYBACK_SAMPLE_RATE};
use crate::editor::timeline::{AudioStreamInfo, MediaSource};
use serde_json::Value;
use std::collections::HashMap;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Arc;

/// Waveform peak summary (`0.0..=1.0`) for rendering crisp audio strips on the timeline.
#[derive(Debug, Clone)]
pub struct WaveformData {
    pub peaks: Vec<f32>,
    pub duration_ms: u64,
}

/// Complete loaded media bundle ready for Edit Mode.
#[derive(Debug, Clone)]
pub struct LoadedMediaBundle {
    pub source: MediaSource,
    /// Peak waveform per audio `stream_index`.
    pub waveforms: HashMap<usize, WaveformData>,
    /// Decoded 48 kHz stereo `f32` PCM per audio `stream_index` for real-time timeline playback.
    pub pcm_streams: HashMap<usize, Arc<Vec<f32>>>,
    /// Initial decoded preview frame `(width, height, rgba_bytes)`.
    pub initial_frame: Option<(u32, u32, Vec<u8>)>,
}

/// Inspects a video file via `ffprobe` and extracts dimensions, FPS, duration, and audio tracks.
pub fn probe_media(path: &Path) -> Result<MediaSource, String> {
    let out = Command::new("ffprobe")
        .args([
            "-v",
            "quiet",
            "-print_format",
            "json",
            "-show_format",
            "-show_streams",
        ])
        .arg(path)
        .output()
        .map_err(|e| format!("Failed to run ffprobe: {e}"))?;

    if !out.status.success() {
        return Err("ffprobe could not read this media file".into());
    }

    let json: Value =
        serde_json::from_slice(&out.stdout).map_err(|e| format!("Invalid ffprobe JSON: {e}"))?;

    let mut duration_ms: u64 = json
        .pointer("/format/duration")
        .and_then(|v| v.as_str())
        .and_then(|s| s.parse::<f64>().ok())
        .map(|s| (s * 1000.0).round() as u64)
        .unwrap_or(0);

    let mut width = 1280u32;
    let mut height = 720u32;
    let mut fps = 30.0_f32;
    let mut audio_streams = Vec::new();
    let mut audio_idx = 0usize;

    if let Some(streams) = json.get("streams").and_then(|s| s.as_array()) {
        for st in streams {
            let codec_type = st.get("codec_type").and_then(|v| v.as_str()).unwrap_or("");
            if duration_ms == 0
                && let Some(d) = st
                    .get("duration")
                    .and_then(|v| v.as_str())
                    .and_then(|s| s.parse::<f64>().ok())
            {
                duration_ms = (d * 1000.0).round() as u64;
            }
            match codec_type {
                "video" => {
                    if let Some(w) = st.get("width").and_then(|v| v.as_u64()) {
                        width = (w as u32).max(16);
                    }
                    if let Some(h) = st.get("height").and_then(|v| v.as_u64()) {
                        height = (h as u32).max(16);
                    }
                    if let Some(rate_str) = st.get("avg_frame_rate").and_then(|v| v.as_str())
                        && let Some(parsed_fps) = parse_rational(rate_str)
                        && parsed_fps > 1.0
                    {
                        fps = parsed_fps;
                    }
                }
                "audio" => {
                    let sr = st
                        .get("sample_rate")
                        .and_then(|v| v.as_str())
                        .and_then(|s| s.parse::<u32>().ok())
                        .unwrap_or(48_000);
                    let ch = st
                        .get("channels")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(2) as u16;
                    let title = st
                        .pointer("/tags/title")
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(ToString::to_string)
                        .unwrap_or_else(|| match audio_idx {
                            0 => "System / Main Audio".to_string(),
                            1 => "Microphone".to_string(),
                            n => format!("Audio {}", n + 1),
                        });
                    audio_streams.push(AudioStreamInfo {
                        stream_index: audio_idx,
                        label: title,
                        sample_rate: sr,
                        channels: ch.max(1),
                    });
                    audio_idx += 1;
                }
                _ => {}
            }
        }
    }

    // Fallback duration estimate if Matroska lacked duration tag
    if duration_ms == 0 {
        duration_ms = probe_duration_fallback(path).unwrap_or(1_000);
    }

    Ok(MediaSource {
        id: 0,
        path: path.to_path_buf(),
        duration_ms: duration_ms.max(200),
        width,
        height,
        fps,
        audio_streams,
    })
}

/// Loads metadata, audio waveforms + 48 kHz PCM streams, and the initial preview frame.
pub fn load_media_bundle(path: &Path) -> Result<LoadedMediaBundle, String> {
    let source = probe_media(path)?;
    let mut waveforms = HashMap::new();
    let mut pcm_streams = HashMap::new();

    for a in source.audio_streams.iter().take(2) {
        if let Some(pcm) = decode_audio_stream_pcm(path, a.stream_index) {
            let peaks = compute_waveform_peaks(&pcm, 1600);
            waveforms.insert(
                a.stream_index,
                WaveformData {
                    peaks,
                    duration_ms: source.duration_ms,
                },
            );
            pcm_streams.insert(a.stream_index, Arc::new(pcm));
        }
    }

    let initial_frame = decode_frame_at(path, 0, source.width, source.height, 960);

    Ok(LoadedMediaBundle {
        source,
        waveforms,
        pcm_streams,
        initial_frame,
    })
}

/// Decodes a single RGBA preview frame at `time_ms` scaled to fit within `max_w`.
pub fn decode_frame_at(
    path: &Path,
    time_ms: u64,
    src_w: u32,
    src_h: u32,
    max_w: u32,
) -> Option<(u32, u32, Vec<u8>)> {
    let scale = (max_w as f32 / src_w.max(16) as f32).min(1.0);
    let out_w = (((src_w as f32 * scale) as u32) & !1).max(32);
    let out_h = (((src_h as f32 * scale) as u32) & !1).max(32);
    let expected_len = (out_w as usize) * (out_h as usize) * 4;
    let ss = format!("{:.3}", time_ms as f64 / 1000.0);

    let out = Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-ss",
            &ss,
            "-i",
        ])
        .arg(path)
        .args([
            "-frames:v",
            "1",
            "-vf",
            &format!("scale={out_w}:{out_h}"),
            "-f",
            "rawvideo",
            "-pix_fmt",
            "rgba",
            "pipe:1",
        ])
        .stdin(Stdio::null())
        .output()
        .ok()?;

    if out.stdout.len() >= expected_len {
        Some((out_w, out_h, out.stdout[..expected_len].to_vec()))
    } else {
        None
    }
}

fn decode_audio_stream_pcm(path: &Path, audio_stream_idx: usize) -> Option<Vec<f32>> {
    let out = Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(path)
        .args([
            "-map",
            &format!("0:a:{audio_stream_idx}"),
            "-ac",
            &PLAYBACK_CHANNELS.to_string(),
            "-ar",
            &PLAYBACK_SAMPLE_RATE.to_string(),
            "-f",
            "f32le",
            "pipe:1",
        ])
        .stdin(Stdio::null())
        .output()
        .ok()?;

    if !out.status.success() || out.stdout.len() < 8 {
        return None;
    }

    let sample_count = out.stdout.len() / 4;
    let mut pcm = Vec::with_capacity(sample_count);
    for chunk in out.stdout.chunks_exact(4) {
        pcm.push(f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
    }
    Some(pcm)
}

fn compute_waveform_peaks(stereo_pcm: &[f32], target_buckets: usize) -> Vec<f32> {
    let frames = stereo_pcm.len() / 2;
    if frames == 0 || target_buckets == 0 {
        return Vec::new();
    }
    let buckets = target_buckets.min(frames);
    let mut peaks = Vec::with_capacity(buckets);
    for b in 0..buckets {
        let f_start = (b * frames) / buckets;
        let f_end = (((b + 1) * frames) / buckets).max(f_start + 1).min(frames);
        let mut max_abs = 0.0_f32;
        for f in f_start..f_end {
            let l = stereo_pcm[f * 2].abs();
            let r = stereo_pcm[f * 2 + 1].abs();
            let v = l.max(r);
            if v > max_abs {
                max_abs = v;
            }
        }
        peaks.push(max_abs.clamp(0.0, 1.0));
    }
    peaks
}

fn parse_rational(s: &str) -> Option<f32> {
    if let Some((num, den)) = s.split_once('/') {
        let n: f32 = num.parse().ok()?;
        let d: f32 = den.parse().ok()?;
        if d > 0.0 {
            return Some(n / d);
        }
    }
    s.parse().ok()
}

fn probe_duration_fallback(path: &Path) -> Option<u64> {
    let out = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "packet=pts_time",
            "-of",
            "csv=p=0",
        ])
        .arg(path)
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    text.lines()
        .rev()
        .find_map(|l| l.trim().parse::<f64>().ok())
        .map(|s| (s * 1000.0).round() as u64)
}
