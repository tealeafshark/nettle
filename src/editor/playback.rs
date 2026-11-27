// SPDX-License-Identifier: GPL-3.0-only

//! Real-time non-destructive Timeline audio playback engine using `rodio`.
//! Mixes all active `AudioClip`s (including unlinked offsets, trims, mutes, and gains)
//! in real time and drives the master Edit Mode playhead clock.

use crate::editor::timeline::Timeline;
use rodio::{OutputStream, Sink, Source};
use std::collections::HashMap;
use std::io::Read;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::Duration;

pub const PLAYBACK_SAMPLE_RATE: u32 = 48_000;
pub const PLAYBACK_CHANNELS: u16 = 2;

/// Pre-decoded 48 kHz stereo PCM audio for each `(source_id, stream_index)` pair.
pub type PcmBank = Arc<HashMap<(u64, usize), Arc<Vec<f32>>>>;

#[derive(Debug, Clone)]
struct RenderedAudioClip {
    pcm: Arc<Vec<f32>>,
    timeline_start_frame: u64,
    timeline_end_frame: u64,
    source_in_frame: u64,
    gain: f32,
}

enum PlaybackCmd {
    Play {
        start_ms: u64,
        total_ms: u64,
        clips: Vec<RenderedAudioClip>,
    },
    Stop,
}

struct SharedClock {
    is_playing: AtomicBool,
    position_ms: AtomicU64,
}

pub struct TimelinePlayback {
    tx: mpsc::Sender<PlaybackCmd>,
    clock: Arc<SharedClock>,
}

impl TimelinePlayback {
    pub fn spawn() -> Self {
        let (tx, rx) = mpsc::channel::<PlaybackCmd>();
        let clock = Arc::new(SharedClock {
            is_playing: AtomicBool::new(false),
            position_ms: AtomicU64::new(0),
        });
        let clock_bg = Arc::clone(&clock);
        thread::Builder::new()
            .name("nettle-timeline-audio".into())
            .spawn(move || run_playback_thread(rx, clock_bg))
            .expect("failed to spawn timeline playback thread");

        Self { tx, clock }
    }

    pub fn play_from(&self, timeline: &Timeline, pcm_bank: &PcmBank, start_ms: u64) {
        let total_ms = timeline.total_duration_ms();
        if total_ms == 0 || start_ms >= total_ms {
            self.stop();
            return;
        }

        let mut clips = Vec::new();
        for c in &timeline.audio_clips {
            if c.muted || timeline.track_muted.get(c.track_idx).copied().unwrap_or(false) {
                continue;
            }
            if let Some(pcm) = pcm_bank.get(&(c.source_id, c.stream_index)) {
                clips.push(RenderedAudioClip {
                    pcm: Arc::clone(pcm),
                    timeline_start_frame: ms_to_frames(c.timeline_start_ms),
                    timeline_end_frame: ms_to_frames(c.timeline_end_ms()),
                    source_in_frame: ms_to_frames(c.source_in_ms),
                    gain: c.linear_gain(),
                });
            }
        }

        self.clock.position_ms.store(start_ms, Ordering::Relaxed);
        self.clock.is_playing.store(true, Ordering::Relaxed);
        let _ = self.tx.send(PlaybackCmd::Play {
            start_ms,
            total_ms,
            clips,
        });
    }

    pub fn stop(&self) {
        self.clock.is_playing.store(false, Ordering::Relaxed);
        let _ = self.tx.send(PlaybackCmd::Stop);
    }

    pub fn is_playing(&self) -> bool {
        self.clock.is_playing.load(Ordering::Relaxed)
    }

    pub fn position_ms(&self) -> u64 {
        self.clock.position_ms.load(Ordering::Relaxed)
    }
}

fn ms_to_frames(ms: u64) -> u64 {
    (ms.saturating_mul(PLAYBACK_SAMPLE_RATE as u64)) / 1000
}

fn run_playback_thread(rx: mpsc::Receiver<PlaybackCmd>, clock: Arc<SharedClock>) {
    let mut output = OutputStream::try_default().ok();
    let mut sink: Option<Sink> = None;

    loop {
        match rx.recv_timeout(Duration::from_millis(25)) {
            Ok(PlaybackCmd::Play {
                start_ms,
                total_ms,
                clips,
            }) => {
                if output.is_none() {
                    output = OutputStream::try_default().ok();
                }
                if let Some(old) = sink.take() {
                    old.stop();
                }
                if let Some((_, ref handle)) = output
                    && let Ok(new_sink) = Sink::try_new(handle)
                {
                    let src = TimelineAudioSource {
                        clips,
                        cur_frame: ms_to_frames(start_ms),
                        end_frame: ms_to_frames(total_ms),
                        ch_idx: 0,
                        frame_pair: [0.0, 0.0],
                        clock: Arc::clone(&clock),
                        frames_since_sync: 0,
                    };
                    new_sink.append(src);
                    new_sink.play();
                    sink = Some(new_sink);
                    clock.is_playing.store(true, Ordering::Relaxed);
                }
            }
            Ok(PlaybackCmd::Stop) => {
                if let Some(old) = sink.take() {
                    old.stop();
                }
                clock.is_playing.store(false, Ordering::Relaxed);
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }

        if let Some(ref s) = sink
            && s.empty()
        {
            clock.is_playing.store(false, Ordering::Relaxed);
            sink = None;
        }
    }
}

struct TimelineAudioSource {
    clips: Vec<RenderedAudioClip>,
    cur_frame: u64,
    end_frame: u64,
    ch_idx: usize,
    frame_pair: [f32; 2],
    clock: Arc<SharedClock>,
    frames_since_sync: u32,
}

impl Iterator for TimelineAudioSource {
    type Item = f32;

    #[inline]
    fn next(&mut self) -> Option<f32> {
        if self.ch_idx == 0 {
            if self.cur_frame >= self.end_frame {
                let end_ms = (self.end_frame * 1000) / PLAYBACK_SAMPLE_RATE as u64;
                self.clock.position_ms.store(end_ms, Ordering::Relaxed);
                return None;
            }

            let mut left = 0.0_f32;
            let mut right = 0.0_f32;
            let f = self.cur_frame;
            for clip in &self.clips {
                if f >= clip.timeline_start_frame && f < clip.timeline_end_frame {
                    let src_frame = clip.source_in_frame + (f - clip.timeline_start_frame);
                    let idx = (src_frame as usize) * 2;
                    if idx + 1 < clip.pcm.len() {
                        left += clip.pcm[idx] * clip.gain;
                        right += clip.pcm[idx + 1] * clip.gain;
                    }
                }
            }
            self.frame_pair = [left.clamp(-1.0, 1.0), right.clamp(-1.0, 1.0)];
            self.cur_frame += 1;
            self.frames_since_sync += 1;
            if self.frames_since_sync >= 480 {
                self.frames_since_sync = 0;
                let ms = (self.cur_frame * 1000) / PLAYBACK_SAMPLE_RATE as u64;
                self.clock.position_ms.store(ms, Ordering::Relaxed);
            }
            self.ch_idx = 1;
            Some(self.frame_pair[0])
        } else {
            self.ch_idx = 0;
            Some(self.frame_pair[1])
        }
    }
}

impl Source for TimelineAudioSource {
    fn current_frame_len(&self) -> Option<usize> {
        None
    }
    fn channels(&self) -> u16 {
        PLAYBACK_CHANNELS
    }
    fn sample_rate(&self) -> u32 {
        PLAYBACK_SAMPLE_RATE
    }
    fn total_duration(&self) -> Option<Duration> {
        None
    }
}

/// Decoded video frame delivered by `VideoPreviewStream` during Edit Mode playback.
#[derive(Clone)]
pub struct DecodedVideoFrame {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub seq: u64,
}

/// Streams smooth 20 fps RGBA video frames from a clip segment via a single continuous `ffmpeg`
/// process (avoiding per-frame process spawn overhead) synced to the timeline playhead.
pub struct VideoPreviewStream {
    pub clip_id: u64,
    child: Arc<Mutex<Option<Child>>>,
    latest: Arc<Mutex<Option<DecodedVideoFrame>>>,
    running: Arc<AtomicBool>,
}

impl VideoPreviewStream {
    pub fn start(
        clip_id: u64,
        path: PathBuf,
        start_src_ms: u64,
        src_w: u32,
        src_h: u32,
    ) -> Option<Self> {
        let scale = (768.0 / src_w.max(16) as f32).min(1.0);
        let out_w = (((src_w as f32 * scale) as u32) & !1).max(64);
        let out_h = (((src_h as f32 * scale) as u32) & !1).max(64);
        let ss = format!("{:.3}", start_src_ms as f64 / 1000.0);

        let mut child = Command::new("ffmpeg")
            .args(["-v", "error", "-re", "-ss", &ss, "-i"])
            .arg(&path)
            .args([
                "-an",
                "-vf",
                &format!("fps=20,scale={out_w}:{out_h}"),
                "-f",
                "rawvideo",
                "-pix_fmt",
                "rgba",
                "pipe:1",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;

        let stdout = child.stdout.take()?;
        let child_arc = Arc::new(Mutex::new(Some(child)));
        let latest = Arc::new(Mutex::new(None));
        let running = Arc::new(AtomicBool::new(true));

        let latest_bg = Arc::clone(&latest);
        let running_bg = Arc::clone(&running);
        let frame_bytes = (out_w as usize) * (out_h as usize) * 4;

        thread::Builder::new()
            .name("nettle-edit-video-rx".into())
            .spawn(move || {
                let mut reader = stdout;
                let mut buf = vec![0u8; frame_bytes];
                let mut seq = 1u64;
                while running_bg.load(Ordering::Relaxed) {
                    if reader.read_exact(&mut buf).is_err() {
                        break;
                    }
                    if let Ok(mut g) = latest_bg.lock() {
                        *g = Some(DecodedVideoFrame {
                            width: out_w,
                            height: out_h,
                            rgba: buf.clone(),
                            seq,
                        });
                    }
                    seq += 1;
                }
                running_bg.store(false, Ordering::Relaxed);
            })
            .ok();

        Some(Self {
            clip_id,
            child: child_arc,
            latest,
            running,
        })
    }

    pub fn latest_frame(&self) -> Option<DecodedVideoFrame> {
        self.latest.lock().ok().and_then(|g| g.clone())
    }

    pub fn stop(&self) {
        self.running.store(false, Ordering::Relaxed);
        if let Ok(mut g) = self.child.lock()
            && let Some(mut c) = g.take()
        {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

impl Drop for VideoPreviewStream {
    fn drop(&mut self) {
        self.stop();
    }
}
