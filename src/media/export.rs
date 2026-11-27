// SPDX-License-Identifier: GPL-3.0-only

//! Compiles a non-destructive Nettle `Timeline` (with sliced clips, gaps, reordered sections,
//! spatial video crop, and unlinked multi-track audio offsets/mutes/gains) into an `ffmpeg`
//! `filter_complex` render with live progress reporting.

use crate::editor::timeline::Timeline;
use crate::settings::{ExportFormat, ExportQuality};
use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

pub struct ExportProgress {
    /// Progress `0..=1000` (representing `0.0%..=100.0%`).
    pub permille: AtomicU32,
    pub cancelled: AtomicBool,
}

impl Default for ExportProgress {
    fn default() -> Self {
        Self {
            permille: AtomicU32::new(0),
            cancelled: AtomicBool::new(false),
        }
    }
}

/// Builds the complete `ffmpeg` argument list for rendering `timeline` to `output_path`.
pub fn build_ffmpeg_args(
    timeline: &Timeline,
    output_path: &Path,
    format: ExportFormat,
    quality: ExportQuality,
) -> Result<Vec<String>, String> {
    let total_ms = timeline.total_duration_ms();
    if total_ms == 0 || timeline.sources.is_empty() {
        return Err("Timeline is empty — nothing to export".into());
    }

    let primary = timeline
        .primary_source()
        .ok_or_else(|| "No source media loaded".to_string())?;

    // Output resolution follows the global crop (or primary clip crop) if set
    let global_crop = timeline.effective_crop(timeline.video_clips.first());
    let (_, _, out_w, out_h) = global_crop.to_even_pixels(primary.width, primary.height);
    let out_fps = primary.fps.clamp(15.0, 60.0);

    // Deduplicate input media sources -> ffmpeg `-i` indices
    let mut input_indices: HashMap<u64, usize> = HashMap::new();
    let mut args: Vec<String> = vec![
        "-y".into(),
        "-v".into(),
        "error".into(),
        "-progress".into(),
        "pipe:1".into(),
    ];

    for (idx, src) in timeline.sources.iter().enumerate() {
        input_indices.insert(src.id, idx);
        args.push("-i".into());
        args.push(src.path.to_string_lossy().into_owned());
    }

    let mut filters: Vec<String> = Vec::new();

    // --- Video Graph: build chronological segments (with black gaps where timeline is empty) ---
    let mut v_clips = timeline.video_clips.clone();
    v_clips.sort_by_key(|c| c.timeline_start_ms);

    let mut v_seg_labels: Vec<String> = Vec::new();
    let mut cursor_ms = 0u64;
    let mut seg_idx = 0usize;

    for clip in &v_clips {
        let Some(&in_idx) = input_indices.get(&clip.source_id) else {
            continue;
        };
        let Some(src) = timeline.source_by_id(clip.source_id) else {
            continue;
        };

        if clip.timeline_start_ms > cursor_ms {
            let gap_s = (clip.timeline_start_ms - cursor_ms) as f64 / 1000.0;
            let lbl = format!("vseg{seg_idx}");
            seg_idx += 1;
            filters.push(format!(
                "color=c=black:s={out_w}x{out_h}:r={out_fps:.2}:d={gap_s:.4},format=yuv420p[{lbl}]"
            ));
            v_seg_labels.push(format!("[{lbl}]"));
        }

        let start_s = clip.source_in_ms as f64 / 1000.0;
        let end_s = clip.source_out_ms as f64 / 1000.0;
        let crop = timeline.effective_crop(Some(clip));
        let (cx, cy, cw, ch) = crop.to_even_pixels(src.width, src.height);
        let lbl = format!("vseg{seg_idx}");
        seg_idx += 1;

        let crop_part = if !crop.is_full_frame() {
            format!("crop={cw}:{ch}:{cx}:{cy},")
        } else {
            String::new()
        };

        filters.push(format!(
            "[{in_idx}:v:0]trim=start={start_s:.4}:end={end_s:.4},setpts=PTS-STARTPTS,{crop_part}scale={out_w}:{out_h}:force_original_aspect_ratio=decrease,pad={out_w}:{out_h}:(ow-iw)/2:(oh-ih)/2:black,fps={out_fps:.2},format=yuv420p[{lbl}]"
        ));
        v_seg_labels.push(format!("[{lbl}]"));
        cursor_ms = clip.timeline_end_ms().max(cursor_ms);
    }

    if cursor_ms < total_ms {
        let tail_s = (total_ms - cursor_ms) as f64 / 1000.0;
        let lbl = format!("vseg{seg_idx}");
        filters.push(format!(
            "color=c=black:s={out_w}x{out_h}:r={out_fps:.2}:d={tail_s:.4},format=yuv420p[{lbl}]"
        ));
        v_seg_labels.push(format!("[{lbl}]"));
    }

    if v_seg_labels.is_empty() {
        let dur_s = total_ms as f64 / 1000.0;
        filters.push(format!(
            "color=c=black:s={out_w}x{out_h}:r={out_fps:.2}:d={dur_s:.4},format=yuv420p[vout]"
        ));
    } else if v_seg_labels.len() == 1 {
        let single = v_seg_labels[0].trim_matches(&['[', ']'][..]);
        filters.push(format!("[{single}]null[vout]"));
    } else {
        filters.push(format!(
            "{}concat=n={}:v=1:a=0[vout]",
            v_seg_labels.join(""),
            v_seg_labels.len()
        ));
    }

    // --- Audio Graph: trim, gain, adelay each active audio clip across A1 & A2, then amix ---
    let mut a_labels: Vec<String> = Vec::new();
    if format != ExportFormat::Gif {
        for (a_i, clip) in timeline.audio_clips.iter().enumerate() {
            if clip.muted
                || timeline
                    .track_muted
                    .get(clip.track_idx)
                    .copied()
                    .unwrap_or(false)
            {
                continue;
            }
            let Some(&in_idx) = input_indices.get(&clip.source_id) else {
                continue;
            };
            let start_s = clip.source_in_ms as f64 / 1000.0;
            let end_s = clip.source_out_ms as f64 / 1000.0;
            let delay_ms = clip.timeline_start_ms;
            let gain = clip.linear_gain();
            let lbl = format!("aseg{a_i}");

            filters.push(format!(
                "[{in_idx}:a:{}]atrim=start={start_s:.4}:end={end_s:.4},asetpts=PTS-STARTPTS,volume={gain:.4},aformat=sample_rates=48000:channel_layouts=stereo,adelay={delay_ms}|{delay_ms}[{lbl}]",
                clip.stream_index
            ));
            a_labels.push(format!("[{lbl}]"));
        }

        if a_labels.len() == 1 {
            let single = a_labels[0].trim_matches(&['[', ']'][..]);
            filters.push(format!("[{single}]anull[aout]"));
        } else if a_labels.len() > 1 {
            filters.push(format!(
                "{}amix=inputs={}:duration=longest:dropout_transition=0:normalize=0[aout]",
                a_labels.join(""),
                a_labels.len()
            ));
        }
    }

    // GIF uses crisp two-stage palettegen/paletteuse inside filter_complex
    if format == ExportFormat::Gif {
        let gif_w = out_w.min(960);
        let gif_fps = match quality {
            ExportQuality::Compact => 12,
            ExportQuality::High => 15,
            ExportQuality::Studio => 20,
        };
        filters.push(format!(
            "[vout]fps={gif_fps},scale={gif_w}:-1:flags=lanczos,split[gs0][gs1];[gs0]palettegen=stats_mode=diff[gp];[gs1][gp]paletteuse=dither=bayer:bayer_scale=3[gifout]"
        ));
    }

    args.push("-filter_complex".into());
    args.push(filters.join(";"));

    match format {
        ExportFormat::Gif => {
            args.extend(["-map".into(), "[gifout]".into()]);
        }
        ExportFormat::Mp4 => {
            args.extend(["-map".into(), "[vout]".into()]);
            if !a_labels.is_empty() {
                args.extend(["-map".into(), "[aout]".into()]);
            }
            args.extend([
                "-c:v".into(),
                "libx264".into(),
                "-preset".into(),
                "medium".into(),
                "-crf".into(),
                quality.x264_crf().to_string(),
                "-pix_fmt".into(),
                "yuv420p".into(),
                "-movflags".into(),
                "+faststart".into(),
            ]);
            if !a_labels.is_empty() {
                args.extend(["-c:a".into(), "aac".into(), "-b:a".into(), "192k".into()]);
            }
        }
        ExportFormat::Webm => {
            args.extend(["-map".into(), "[vout]".into()]);
            if !a_labels.is_empty() {
                args.extend(["-map".into(), "[aout]".into()]);
            }
            args.extend([
                "-c:v".into(),
                "libvpx-vp9".into(),
                "-crf".into(),
                quality.vp9_crf().to_string(),
                "-b:v".into(),
                "0".into(),
                "-deadline".into(),
                "good".into(),
                "-cpu-used".into(),
                "2".into(),
            ]);
            if !a_labels.is_empty() {
                args.extend(["-c:a".into(), "libopus".into(), "-b:a".into(), "160k".into()]);
            }
        }
        ExportFormat::Mkv => {
            args.extend(["-map".into(), "[vout]".into()]);
            if !a_labels.is_empty() {
                args.extend(["-map".into(), "[aout]".into()]);
            }
            args.extend([
                "-c:v".into(),
                "libx264".into(),
                "-preset".into(),
                "medium".into(),
                "-crf".into(),
                quality.x264_crf().to_string(),
                "-pix_fmt".into(),
                "yuv420p".into(),
            ]);
            if !a_labels.is_empty() {
                args.extend(["-c:a".into(), "libopus".into(), "-b:a".into(), "192k".into()]);
            }
        }
    }

    args.push(output_path.to_string_lossy().into_owned());
    Ok(args)
}

/// Runs `ffmpeg` synchronously on a worker thread, updating `progress.permille` (`0..=1000`).
pub fn run_export(
    timeline: &Timeline,
    output_path: PathBuf,
    format: ExportFormat,
    quality: ExportQuality,
    progress: Arc<ExportProgress>,
) -> Result<PathBuf, String> {
    let total_us = timeline.total_duration_ms().max(1) * 1000;
    let args = build_ffmpeg_args(timeline, &output_path, format, quality)?;

    if let Some(parent) = output_path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("Cannot create export directory: {e}"))?;
    }

    let mut child = Command::new("ffmpeg")
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Failed to start ffmpeg: {e}"))?;

    if let Some(stdout) = child.stdout.take() {
        let reader = BufReader::new(stdout);
        for line in reader.lines().map_while(Result::ok) {
            if progress.cancelled.load(Ordering::Relaxed) {
                let _ = child.kill();
                let _ = child.wait();
                return Err("Export cancelled".into());
            }
            if let Some(val) = line.strip_prefix("out_time_us=")
                && let Ok(us) = val.trim().parse::<u64>()
            {
                let permille = ((us.saturating_mul(1000)) / total_us).min(999) as u32;
                progress.permille.store(permille, Ordering::Relaxed);
            }
        }
    }

    let out = child
        .wait_with_output()
        .map_err(|e| format!("Export process error: {e}"))?;

    if out.status.success() {
        progress.permille.store(1000, Ordering::Relaxed);
        Ok(output_path)
    } else {
        let err_msg = String::from_utf8_lossy(&out.stderr);
        Err(format!(
            "FFmpeg export failed: {}",
            err_msg.lines().last().unwrap_or("unknown error")
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::timeline::{AudioStreamInfo, ClipRef, MediaSource};

    #[test]
    fn builds_valid_filter_complex_for_sliced_unlinked_timeline() {
        let mut tl = Timeline::from_source(MediaSource {
            id: 0,
            path: PathBuf::from("/tmp/in.mkv"),
            duration_ms: 8_000,
            width: 1920,
            height: 1080,
            fps: 60.0,
            audio_streams: vec![AudioStreamInfo {
                stream_index: 0,
                label: "System Audio".into(),
                sample_rate: 48_000,
                channels: 2,
            }],
        });

        let vid_id = tl.video_clips[0].id;
        assert!(tl.slice_at(4_000, Some(ClipRef::Video(vid_id))));
        assert!(tl.toggle_link(ClipRef::Video(tl.video_clips[1].id)));
        tl.snap_enabled = false;
        tl.move_clip(ClipRef::Audio(tl.audio_clips[1].id), 5_500, 0);

        let args = build_ffmpeg_args(
            &tl,
            Path::new("/tmp/out.mp4"),
            ExportFormat::Mp4,
            ExportQuality::High,
        )
        .expect("should build args");

        let fc_idx = args
            .iter()
            .position(|a| a == "-filter_complex")
            .expect("has filter_complex");
        let fc = &args[fc_idx + 1];
        assert!(fc.contains("concat=n="));
        assert!(fc.contains("adelay=5500|5500"));
        assert!(fc.contains("amix=inputs=2"));
    }
}
