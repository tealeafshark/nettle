// SPDX-License-Identifier: GPL-3.0-only

//! PipeWire + GStreamer live preview and multi-track screen recorder.
//! Passes the Wayland ScreenCast portal PipeWire FD cleanly to `gst-launch-1.0 -e`
//! for zero-dependency capture with H.264 video + independent System/Mic Opus audio tracks.

use crate::capture::portal::PortalSession;
use crate::editor::timeline::CropRect;
use std::io::Read;
use std::os::fd::RawFd;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// Decoded RGBA preview frame shared from the background capture reader to the UI.
#[derive(Clone)]
pub struct PreviewFrame {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub seq: u64,
}

pub struct RecordingConfig {
    pub output_path: PathBuf,
    pub fps: u32,
    pub crop: Option<CropRect>,
    pub record_system_audio: bool,
    pub record_mic_audio: bool,
    pub separate_mic_track: bool,
}

/// Active preview or recording process handle.
pub struct CaptureWorker {
    child: Arc<Mutex<Option<Child>>>,
    preview_frame: Arc<Mutex<Option<PreviewFrame>>>,
    running: Arc<AtomicBool>,
    last_error: Arc<Mutex<Option<String>>>,
    started_at: Instant,
    output_path: Option<PathBuf>,
}

impl CaptureWorker {
    /// Starts a lightweight live preview stream (no disk recording) for the selected portal target.
    pub fn start_preview(session: &PortalSession, pw_fd: RawFd) -> Result<Self, String> {
        let (pw, ph) = preview_dimensions(session.width, session.height, 768);
        let dup_fd = dup_inheritable(pw_fd)?;

        // Never constrain framerate upstream on `pipewiresrc` — COSMIC's PipeWire screencast
        // rejects modified framerate caps with `-22 (EINVAL)` or `no more output formats`.
        // Instead let `pipewiresrc` negotiate its native format & rate freely, and throttle
        // preview UI updates in our Rust reader thread.
        let args = vec![
            "-q".to_string(),
            "pipewiresrc".to_string(),
            format!("fd={dup_fd}"),
            format!("path={}", session.node_id),
            "do-timestamp=true".to_string(),
            "keepalive-time=1000".to_string(),
            "min-buffers=1".to_string(),
            "max-buffers=2".to_string(),
            "!".to_string(),
            "videoconvert".to_string(),
            "!".to_string(),
            "videoscale".to_string(),
            "!".to_string(),
            format!("video/x-raw,format=RGBA,width={pw},height={ph}"),
            "!".to_string(),
            "fdsink".to_string(),
            "fd=1".to_string(),
        ];

        Self::spawn_gst(args, dup_fd, pw, ph, None)
    }

    /// Starts full recording to `.mkv` (with optional crop, System Audio A1, and Mic Audio A2)
    /// while simultaneously teeing scaled live RGBA preview frames to stdout.
    pub fn start_recording(
        session: &PortalSession,
        pw_fd: RawFd,
        cfg: &RecordingConfig,
    ) -> Result<Self, String> {
        if let Some(parent) = cfg.output_path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("Cannot create recordings folder: {e}"))?;
        }

        let (pw, ph) = preview_dimensions(session.width, session.height, 640);
        let dup_fd = dup_inheritable(pw_fd)?;

        let mut args: Vec<String> = vec![
            "-q".into(),
            "-e".into(),
            "matroskamux".into(),
            "name=mux".into(),
            "!".into(),
            "filesink".into(),
            format!("location={}", cfg.output_path.display()),
            // Video capture from Wayland ScreenCast PipeWire node:
            // - Keep `pipewiresrc` free of upstream framerate caps & heavy pre-tee conversion.
            // - Use unbounded encode queues so x264enc/matroskamux never backpressure PipeWire.
            "pipewiresrc".into(),
            format!("fd={dup_fd}"),
            format!("path={}", session.node_id),
            "do-timestamp=true".into(),
            "keepalive-time=1000".into(),
            "min-buffers=1".into(),
            "max-buffers=4".into(),
            "!".into(),
            "tee".into(),
            "name=vtee".into(),
            // Branch 1: Encoded recording stream (native VFR in Matroska -> low CPU, zero stalls)
            "vtee.".into(),
            "!".into(),
            "queue".into(),
            "max-size-buffers=0".into(),
            "max-size-bytes=0".into(),
            "max-size-time=0".into(),
            "!".into(),
            "videoconvert".into(),
        ];

        // Ensure even output dimensions for I420 / x264enc even on odd-sized app windows!
        if let Some(crop) = cfg.crop {
            let (cx, cy, cw, ch) = crop.to_even_pixels(session.width, session.height);
            let left = cx;
            let top = cy;
            let right = session.width.saturating_sub(cx + cw);
            let bottom = session.height.saturating_sub(cy + ch);
            args.extend([
                "!".into(),
                "videocrop".into(),
                format!("left={left}"),
                format!("right={right}"),
                format!("top={top}"),
                format!("bottom={bottom}"),
            ]);
        } else if session.width % 2 != 0 || session.height % 2 != 0 {
            let even_w = (session.width & !1).max(64);
            let even_h = (session.height & !1).max(64);
            args.extend([
                "!".into(),
                "videoscale".into(),
                "!".into(),
                format!("video/x-raw,width={even_w},height={even_h}"),
            ]);
        }

        let _ = cfg.fps;
        args.extend([
            "!".into(),
            "video/x-raw,format=I420".into(),
            "!".into(),
            "x264enc".into(),
            "tune=zerolatency".into(),
            "speed-preset=ultrafast".into(),
            "bitrate=10000".into(),
            "key-int-max=60".into(),
            "!".into(),
            "h264parse".into(),
            "!".into(),
            "queue".into(),
            "max-size-buffers=0".into(),
            "max-size-bytes=0".into(),
            "max-size-time=0".into(),
            "!".into(),
            "mux.".into(),
            // Branch 2: Lightweight leaky live RGBA preview frames piped to stdout
            "vtee.".into(),
            "!".into(),
            "queue".into(),
            "leaky=downstream".into(),
            "max-size-buffers=1".into(),
            "!".into(),
            "videoconvert".into(),
            "!".into(),
            "videoscale".into(),
            "!".into(),
            format!("video/x-raw,format=RGBA,width={pw},height={ph}"),
            "!".into(),
            "fdsink".into(),
            "fd=1".into(),
        ]);

        // Audio streams (A1 System Audio, A2 Microphone)
        let sys_dev = if cfg.record_system_audio {
            detect_default_monitor_device()
        } else {
            None
        };
        let mic_dev = if cfg.record_mic_audio {
            Some("@DEFAULT_SOURCE@".to_string())
        } else {
            None
        };

        match (sys_dev, mic_dev, cfg.separate_mic_track) {
            (Some(sys), Some(mic), false) => {
                // Mix system + mic into a single Opus stream
                args.extend([
                    "audiomixer".into(),
                    "name=amix".into(),
                    "!".into(),
                    "audio/x-raw,rate=48000,channels=2".into(),
                    "!".into(),
                    "opusenc".into(),
                    "bitrate=160000".into(),
                    "!".into(),
                    "queue".into(),
                    "!".into(),
                    "mux.".into(),
                    "pulsesrc".into(),
                    format!("device={sys}"),
                    "do-timestamp=true".into(),
                    "!".into(),
                    "audio/x-raw,rate=48000,channels=2".into(),
                    "!".into(),
                    "queue".into(),
                    "!".into(),
                    "amix.".into(),
                    "pulsesrc".into(),
                    format!("device={mic}"),
                    "do-timestamp=true".into(),
                    "!".into(),
                    "audio/x-raw,rate=48000,channels=2".into(),
                    "!".into(),
                    "queue".into(),
                    "!".into(),
                    "amix.".into(),
                ]);
            }
            (sys, mic, _) => {
                // Separate independent tracks (A1 System, A2 Mic) in MKV!
                if let Some(sys_d) = sys {
                    args.extend([
                        "pulsesrc".into(),
                        format!("device={sys_d}"),
                        "do-timestamp=true".into(),
                        "!".into(),
                        "audioconvert".into(),
                        "!".into(),
                        "audioresample".into(),
                        "!".into(),
                        "audio/x-raw,rate=48000,channels=2".into(),
                        "!".into(),
                        "queue".into(),
                        "max-size-buffers=0".into(),
                        "max-size-bytes=0".into(),
                        "max-size-time=0".into(),
                        "!".into(),
                        "opusenc".into(),
                        "bitrate=160000".into(),
                        "!".into(),
                        "queue".into(),
                        "max-size-buffers=0".into(),
                        "max-size-bytes=0".into(),
                        "max-size-time=0".into(),
                        "!".into(),
                        "mux.".into(),
                    ]);
                }
                if let Some(mic_d) = mic {
                    args.extend([
                        "pulsesrc".into(),
                        format!("device={mic_d}"),
                        "do-timestamp=true".into(),
                        "!".into(),
                        "audioconvert".into(),
                        "!".into(),
                        "audioresample".into(),
                        "!".into(),
                        "audio/x-raw,rate=48000,channels=2".into(),
                        "!".into(),
                        "queue".into(),
                        "max-size-buffers=0".into(),
                        "max-size-bytes=0".into(),
                        "max-size-time=0".into(),
                        "!".into(),
                        "opusenc".into(),
                        "bitrate=128000".into(),
                        "!".into(),
                        "queue".into(),
                        "max-size-buffers=0".into(),
                        "max-size-bytes=0".into(),
                        "max-size-time=0".into(),
                        "!".into(),
                        "mux.".into(),
                    ]);
                }
            }
        }

        Self::spawn_gst(args, dup_fd, pw, ph, Some(cfg.output_path.clone()))
    }

    fn spawn_gst(
        args: Vec<String>,
        dup_fd: RawFd,
        pw: u32,
        ph: u32,
        output_path: Option<PathBuf>,
    ) -> Result<Self, String> {
        eprintln!("[nettle] spawning gst-launch-1.0 {}", args.join(" "));
        let mut cmd = Command::new("gst-launch-1.0");
        cmd.args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        // SAFETY: clearing FD_CLOEXEC on our duplicated PipeWire FD in pre_exec is async-signal-safe.
        unsafe {
            cmd.pre_exec(move || {
                let flags = libc::fcntl(dup_fd, libc::F_GETFD);
                if flags >= 0 {
                    libc::fcntl(dup_fd, libc::F_SETFD, flags & !libc::FD_CLOEXEC);
                }
                Ok(())
            });
        }

        let mut child = cmd
            .spawn()
            .map_err(|e| format!("Failed to start gst-launch-1.0: {e}"))?;

        // Close our parent copy of the duplicated FD now that the child inherited it.
        unsafe {
            libc::close(dup_fd);
        }

        let stdout = child.stdout.take();
        let stderr = child.stderr.take();

        let preview_frame = Arc::new(Mutex::new(None));
        let running = Arc::new(AtomicBool::new(true));
        let last_error = Arc::new(Mutex::new(None));

        if let Some(mut reader) = stdout {
            let pf = Arc::clone(&preview_frame);
            let run = Arc::clone(&running);
            let frame_bytes = (pw as usize) * (ph as usize) * 4;
            thread::Builder::new()
                .name("nettle-preview-rx".into())
                .spawn(move || {
                    let mut buf = vec![0u8; frame_bytes];
                    let mut seq = 1u64;
                    let mut last_publish = Instant::now() - Duration::from_secs(1);
                    while run.load(Ordering::Relaxed) {
                        if reader.read_exact(&mut buf).is_err() {
                            break;
                        }
                        if last_publish.elapsed() >= Duration::from_millis(65) {
                            last_publish = Instant::now();
                            if let Ok(mut guard) = pf.lock() {
                                *guard = Some(PreviewFrame {
                                    width: pw,
                                    height: ph,
                                    rgba: buf.clone(),
                                    seq,
                                });
                            }
                            seq += 1;
                        }
                    }
                    run.store(false, Ordering::Relaxed);
                })
                .ok();
        }

        if let Some(mut err_rx) = stderr {
            let err_slot = Arc::clone(&last_error);
            thread::Builder::new()
                .name("nettle-gst-stderr".into())
                .spawn(move || {
                    let mut text = String::new();
                    let _ = err_rx.read_to_string(&mut text);
                    let trimmed = text.trim();
                    if !trimmed.is_empty() {
                        eprintln!("[nettle] gst-launch stderr:\n{trimmed}");
                        if trimmed.contains("ERROR")
                            && let Ok(mut guard) = err_slot.lock()
                        {
                            *guard = Some(trimmed.lines().next().unwrap_or(trimmed).to_string());
                        }
                    }
                })
                .ok();
        }

        Ok(Self {
            child: Arc::new(Mutex::new(Some(child))),
            preview_frame,
            running,
            last_error,
            started_at: Instant::now(),
            output_path,
        })
    }

    pub fn latest_frame(&self) -> Option<PreviewFrame> {
        self.preview_frame.lock().ok().and_then(|g| g.clone())
    }

    pub fn elapsed_secs(&self) -> f64 {
        self.started_at.elapsed().as_secs_f64()
    }

    pub fn last_error(&self) -> Option<String> {
        self.last_error.lock().ok().and_then(|g| g.clone())
    }

    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::Relaxed)
    }

    pub fn output_path(&self) -> Option<PathBuf> {
        self.output_path.clone()
    }

    /// Gracefully stops GStreamer via SIGINT (`-e` flushes EOS cleanly so MKV/MP4 is valid)
    /// and returns the recorded file path if this was a recording worker.
    pub fn stop_gracefully(&self) -> Option<PathBuf> {
        self.running.store(false, Ordering::Relaxed);
        if let Ok(mut guard) = self.child.lock()
            && let Some(mut child) = guard.take()
        {
            let pid = child.id() as libc::pid_t;
            unsafe {
                libc::kill(pid, libc::SIGINT);
            }
            let deadline = Instant::now() + Duration::from_secs(6);
            loop {
                match child.try_wait() {
                    Ok(Some(_)) => break,
                    Ok(None) if Instant::now() < deadline => {
                        thread::sleep(Duration::from_millis(40));
                    }
                    _ => {
                        let _ = child.kill();
                        let _ = child.wait();
                        break;
                    }
                }
            }
        }
        self.output_path.clone()
    }
}

impl Drop for CaptureWorker {
    fn drop(&mut self) {
        let _ = self.stop_gracefully();
    }
}

fn dup_inheritable(fd: RawFd) -> Result<RawFd, String> {
    let duped = unsafe { libc::dup(fd) };
    if duped < 0 {
        return Err("Failed to duplicate PipeWire file descriptor".into());
    }
    Ok(duped)
}

fn preview_dimensions(src_w: u32, src_h: u32, max_w: u32) -> (u32, u32) {
    let w = src_w.max(64);
    let h = src_h.max(64);
    let scale = (max_w as f32 / w as f32).min(1.0);
    let pw = (((w as f32 * scale) as u32) & !1).max(64);
    let ph = (((h as f32 * scale) as u32) & !1).max(64);
    (pw, ph)
}

fn detect_default_monitor_device() -> Option<String> {
    if let Ok(out) = Command::new("pactl").arg("get-default-sink").output()
        && out.status.success()
    {
        let sink = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if !sink.is_empty() {
            return Some(format!("{sink}.monitor"));
        }
    }
    Some("@DEFAULT_MONITOR@".to_string())
}

/// Generates a clean timestamped recording path like `~/Videos/Nettle/nettle-20261127-043512.mkv`.
pub fn next_recording_path(save_dir: &std::path::Path) -> PathBuf {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    save_dir.join(format!("nettle-{secs}.mkv"))
}
