// SPDX-License-Identifier: GPL-3.0-only

//! Pure-Rust non-destructive multi-track Timeline data model with slicing, trimming,
//! spatial cropping, audio/video unlinking & relinking, magnetic snapping, ripple delete,
//! and full Undo/Redo history.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub const MIN_CLIP_MS: u64 = 120;
const SNAP_THRESHOLD_MS: u64 = 220;

/// Normalized spatial crop rectangle (`0.0..=1.0` relative to source frame dimensions).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CropRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Default for CropRect {
    fn default() -> Self {
        Self {
            x: 0.0,
            y: 0.0,
            w: 1.0,
            h: 1.0,
        }
    }
}

impl CropRect {
    pub fn is_full_frame(self) -> bool {
        self.x <= 0.002 && self.y <= 0.002 && self.w >= 0.996 && self.h >= 0.996
    }

    pub fn clamped(mut self) -> Self {
        self.w = self.w.clamp(0.08, 1.0);
        self.h = self.h.clamp(0.08, 1.0);
        self.x = self.x.clamp(0.0, 1.0 - self.w);
        self.y = self.y.clamp(0.0, 1.0 - self.h);
        self
    }

    /// Converts normalized crop to even pixel coordinates `(x, y, width, height)` for H.264/VP9.
    pub fn to_even_pixels(self, src_w: u32, src_h: u32) -> (u32, u32, u32, u32) {
        let c = self.clamped();
        let x = ((c.x * src_w as f32).round() as u32) & !1;
        let y = ((c.y * src_h as f32).round() as u32) & !1;
        let max_w = src_w.saturating_sub(x).max(2);
        let max_h = src_h.saturating_sub(y).max(2);
        let w = (((c.w * src_w as f32).round() as u32) & !1).clamp(16.min(max_w), max_w);
        let h = (((c.h * src_h as f32).round() as u32) & !1).clamp(16.min(max_h), max_h);
        (x, y, w.max(2), h.max(2))
    }

    /// Computes a centered crop matching a target `aspect_w / aspect_h` inside a source frame.
    pub fn centered_aspect(src_w: u32, src_h: u32, target_ratio: f32) -> Self {
        let src_ratio = (src_w.max(1) as f32) / (src_h.max(1) as f32);
        if target_ratio > src_ratio {
            let h = (src_ratio / target_ratio).clamp(0.1, 1.0);
            Self {
                x: 0.0,
                y: (1.0 - h) * 0.5,
                w: 1.0,
                h,
            }
        } else {
            let w = (target_ratio / src_ratio).clamp(0.1, 1.0);
            Self {
                x: (1.0 - w) * 0.5,
                y: 0.0,
                w,
                h: 1.0,
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioStreamInfo {
    pub stream_index: usize,
    pub label: String,
    pub sample_rate: u32,
    pub channels: u16,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MediaSource {
    pub id: u64,
    pub path: PathBuf,
    pub duration_ms: u64,
    pub width: u32,
    pub height: u32,
    pub fps: f32,
    pub audio_streams: Vec<AudioStreamInfo>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ClipRef {
    Video(u64),
    Audio(u64),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VideoClip {
    pub id: u64,
    pub source_id: u64,
    pub label: String,
    pub timeline_start_ms: u64,
    pub source_in_ms: u64,
    pub source_out_ms: u64,
    pub crop: Option<CropRect>,
    pub link_group: Option<u64>,
}

impl VideoClip {
    pub fn duration_ms(&self) -> u64 {
        self.source_out_ms.saturating_sub(self.source_in_ms)
    }

    pub fn timeline_end_ms(&self) -> u64 {
        self.timeline_start_ms.saturating_add(self.duration_ms())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AudioClip {
    pub id: u64,
    /// `0` = A1 (System / Main Audio), `1` = A2 (Microphone / Extra Audio)
    pub track_idx: usize,
    pub source_id: u64,
    pub stream_index: usize,
    pub label: String,
    pub timeline_start_ms: u64,
    pub source_in_ms: u64,
    pub source_out_ms: u64,
    pub gain_db: f32,
    pub muted: bool,
    pub link_group: Option<u64>,
}

impl AudioClip {
    pub fn duration_ms(&self) -> u64 {
        self.source_out_ms.saturating_sub(self.source_in_ms)
    }

    pub fn timeline_end_ms(&self) -> u64 {
        self.timeline_start_ms.saturating_add(self.duration_ms())
    }

    pub fn linear_gain(&self) -> f32 {
        if self.muted {
            0.0
        } else {
            10.0_f32.powf(self.gain_db.clamp(-36.0, 18.0) / 20.0)
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
struct TimelineSnapshot {
    video_clips: Vec<VideoClip>,
    audio_clips: Vec<AudioClip>,
    global_crop: Option<CropRect>,
    track_muted: [bool; 2],
    next_id: u64,
}

#[derive(Debug, Clone)]
pub struct Timeline {
    pub sources: Vec<MediaSource>,
    pub video_clips: Vec<VideoClip>,
    pub audio_clips: Vec<AudioClip>,
    pub global_crop: Option<CropRect>,
    pub track_muted: [bool; 2],
    pub snap_enabled: bool,
    next_id: u64,
    undo_stack: Vec<TimelineSnapshot>,
    redo_stack: Vec<TimelineSnapshot>,
}

impl Default for Timeline {
    fn default() -> Self {
        Self {
            sources: Vec::new(),
            video_clips: Vec::new(),
            audio_clips: Vec::new(),
            global_crop: None,
            track_muted: [false, false],
            snap_enabled: true,
            next_id: 1,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
        }
    }
}

impl Timeline {
    /// Initializes a brand-new timeline from a single probed video source, automatically
    /// linking Video (V1) with Audio track A1 (and A2 if a second mic track is present).
    pub fn from_source(mut source: MediaSource) -> Self {
        let mut tl = Self::default();
        source.id = tl.alloc_id();
        let src_id = source.id;
        let dur = source.duration_ms.max(MIN_CLIP_MS);
        let file_label = source
            .path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Clip")
            .to_string();

        let link_group = if source.audio_streams.is_empty() {
            None
        } else {
            Some(tl.alloc_id())
        };

        let vid_id = tl.alloc_id();
        tl.video_clips.push(VideoClip {
            id: vid_id,
            source_id: src_id,
            label: file_label,
            timeline_start_ms: 0,
            source_in_ms: 0,
            source_out_ms: dur,
            crop: None,
            link_group,
        });

        for (i, a_stream) in source.audio_streams.iter().take(2).enumerate() {
            let aid = tl.alloc_id();
            tl.audio_clips.push(AudioClip {
                id: aid,
                track_idx: i,
                source_id: src_id,
                stream_index: a_stream.stream_index,
                label: a_stream.label.clone(),
                timeline_start_ms: 0,
                source_in_ms: 0,
                source_out_ms: dur,
                gain_db: 0.0,
                muted: false,
                link_group,
            });
        }

        tl.sources.push(source);
        tl
    }

    fn alloc_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    pub fn is_empty(&self) -> bool {
        self.sources.is_empty()
    }

    pub fn primary_source(&self) -> Option<&MediaSource> {
        self.sources.first()
    }

    pub fn source_by_id(&self, id: u64) -> Option<&MediaSource> {
        self.sources.iter().find(|s| s.id == id)
    }

    pub fn has_second_audio_track(&self) -> bool {
        self.audio_clips.iter().any(|c| c.track_idx == 1)
            || self
                .sources
                .iter()
                .any(|s| s.audio_streams.len() >= 2)
    }

    /// Total duration of the edited timeline in milliseconds.
    pub fn total_duration_ms(&self) -> u64 {
        let v_end = self
            .video_clips
            .iter()
            .map(VideoClip::timeline_end_ms)
            .max()
            .unwrap_or(0);
        let a_end = self
            .audio_clips
            .iter()
            .map(AudioClip::timeline_end_ms)
            .max()
            .unwrap_or(0);
        v_end.max(a_end)
    }

    /// Finds the active video clip at `playhead_ms` and returns `(clip, source_time_ms)`.
    pub fn video_at(&self, playhead_ms: u64) -> Option<(&VideoClip, u64)> {
        self.video_clips
            .iter()
            .find(|c| playhead_ms >= c.timeline_start_ms && playhead_ms < c.timeline_end_ms())
            .map(|c| (c, c.source_in_ms + (playhead_ms - c.timeline_start_ms)))
    }

    /// Returns the effective crop rect (per-clip crop overrides global crop).
    pub fn effective_crop(&self, clip: Option<&VideoClip>) -> CropRect {
        clip.and_then(|c| c.crop)
            .or(self.global_crop)
            .unwrap_or_default()
    }

    pub fn link_group_of(&self, target: ClipRef) -> Option<u64> {
        match target {
            ClipRef::Video(id) => self.video_clips.iter().find(|c| c.id == id)?.link_group,
            ClipRef::Audio(id) => self.audio_clips.iter().find(|c| c.id == id)?.link_group,
        }
    }

    pub fn is_linked(&self, target: ClipRef) -> bool {
        let Some(lg) = self.link_group_of(target) else {
            return false;
        };
        let count = self
            .video_clips
            .iter()
            .filter(|c| c.link_group == Some(lg))
            .count()
            + self
                .audio_clips
                .iter()
                .filter(|c| c.link_group == Some(lg))
                .count();
        count > 1
    }

    pub fn push_undo(&mut self) {
        let snap = TimelineSnapshot {
            video_clips: self.video_clips.clone(),
            audio_clips: self.audio_clips.clone(),
            global_crop: self.global_crop,
            track_muted: self.track_muted,
            next_id: self.next_id,
        };
        self.undo_stack.push(snap);
        if self.undo_stack.len() > 80 {
            self.undo_stack.remove(0);
        }
        self.redo_stack.clear();
    }

    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    pub fn undo(&mut self) -> bool {
        let Some(prev) = self.undo_stack.pop() else {
            return false;
        };
        let cur = TimelineSnapshot {
            video_clips: self.video_clips.clone(),
            audio_clips: self.audio_clips.clone(),
            global_crop: self.global_crop,
            track_muted: self.track_muted,
            next_id: self.next_id,
        };
        self.redo_stack.push(cur);
        self.video_clips = prev.video_clips;
        self.audio_clips = prev.audio_clips;
        self.global_crop = prev.global_crop;
        self.track_muted = prev.track_muted;
        self.next_id = prev.next_id;
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(next) = self.redo_stack.pop() else {
            return false;
        };
        let cur = TimelineSnapshot {
            video_clips: self.video_clips.clone(),
            audio_clips: self.audio_clips.clone(),
            global_crop: self.global_crop,
            track_muted: self.track_muted,
            next_id: self.next_id,
        };
        self.undo_stack.push(cur);
        self.video_clips = next.video_clips;
        self.audio_clips = next.audio_clips;
        self.global_crop = next.global_crop;
        self.track_muted = next.track_muted;
        self.next_id = next.next_id;
        true
    }

    /// Slices clips at `playhead_ms`:
    /// - If `selected` is an **unlinked** clip overlapping the playhead, slices only that clip.
    /// - If `selected` is **linked**, slices the clip and all linked partners at the playhead,
    ///   giving the right-hand pieces a fresh shared `link_group`.
    /// - If `selected` is `None` (or doesn't cover the playhead), slices all tracks at the playhead.
    pub fn slice_at(&mut self, playhead_ms: u64, selected: Option<ClipRef>) -> bool {
        let mut target_videos: Vec<u64> = Vec::new();
        let mut target_audios: Vec<u64> = Vec::new();

        let covers_playhead_v = |c: &VideoClip| {
            playhead_ms >= c.timeline_start_ms + MIN_CLIP_MS
                && playhead_ms + MIN_CLIP_MS <= c.timeline_end_ms()
        };
        let covers_playhead_a = |c: &AudioClip| {
            playhead_ms >= c.timeline_start_ms + MIN_CLIP_MS
                && playhead_ms + MIN_CLIP_MS <= c.timeline_end_ms()
        };

        if let Some(sel) = selected {
            let sel_covers = match sel {
                ClipRef::Video(id) => self
                    .video_clips
                    .iter()
                    .find(|c| c.id == id)
                    .is_some_and(covers_playhead_v),
                ClipRef::Audio(id) => self
                    .audio_clips
                    .iter()
                    .find(|c| c.id == id)
                    .is_some_and(covers_playhead_a),
            };

            if sel_covers {
                if let Some(lg) = self.link_group_of(sel) {
                    for c in &self.video_clips {
                        if c.link_group == Some(lg) && covers_playhead_v(c) {
                            target_videos.push(c.id);
                        }
                    }
                    for c in &self.audio_clips {
                        if c.link_group == Some(lg) && covers_playhead_a(c) {
                            target_audios.push(c.id);
                        }
                    }
                } else {
                    match sel {
                        ClipRef::Video(id) => target_videos.push(id),
                        ClipRef::Audio(id) => target_audios.push(id),
                    }
                }
            }
        }

        if target_videos.is_empty() && target_audios.is_empty() {
            for c in &self.video_clips {
                if covers_playhead_v(c) {
                    target_videos.push(c.id);
                }
            }
            for c in &self.audio_clips {
                if covers_playhead_a(c) {
                    target_audios.push(c.id);
                }
            }
        }

        if target_videos.is_empty() && target_audios.is_empty() {
            return false;
        }

        self.push_undo();

        // Map old link_group -> new right-hand link_group so right-side pieces remain linked together
        let mut right_groups: std::collections::HashMap<u64, u64> =
            std::collections::HashMap::new();

        let mut new_videos = Vec::new();
        for id in target_videos {
            if let Some(clip) = self.video_clips.iter_mut().find(|c| c.id == id) {
                let offset = playhead_ms - clip.timeline_start_ms;
                let split_src = clip.source_in_ms + offset;
                let right_lg = clip.link_group.map(|old_lg| {
                    *right_groups
                        .entry(old_lg)
                        .or_insert_with(|| {
                            let nid = self.next_id;
                            self.next_id += 1;
                            nid
                        })
                });
                let right_id = self.next_id;
                self.next_id += 1;
                let right = VideoClip {
                    id: right_id,
                    source_id: clip.source_id,
                    label: clip.label.clone(),
                    timeline_start_ms: playhead_ms,
                    source_in_ms: split_src,
                    source_out_ms: clip.source_out_ms,
                    crop: clip.crop,
                    link_group: right_lg,
                };
                clip.source_out_ms = split_src;
                new_videos.push(right);
            }
        }
        self.video_clips.extend(new_videos);
        self.video_clips.sort_by_key(|c| c.timeline_start_ms);

        let mut new_audios = Vec::new();
        for id in target_audios {
            if let Some(clip) = self.audio_clips.iter_mut().find(|c| c.id == id) {
                let offset = playhead_ms - clip.timeline_start_ms;
                let split_src = clip.source_in_ms + offset;
                let right_lg = clip.link_group.map(|old_lg| {
                    *right_groups
                        .entry(old_lg)
                        .or_insert_with(|| {
                            let nid = self.next_id;
                            self.next_id += 1;
                            nid
                        })
                });
                let right_id = self.next_id;
                self.next_id += 1;
                let right = AudioClip {
                    id: right_id,
                    track_idx: clip.track_idx,
                    source_id: clip.source_id,
                    stream_index: clip.stream_index,
                    label: clip.label.clone(),
                    timeline_start_ms: playhead_ms,
                    source_in_ms: split_src,
                    source_out_ms: clip.source_out_ms,
                    gain_db: clip.gain_db,
                    muted: clip.muted,
                    link_group: right_lg,
                };
                clip.source_out_ms = split_src;
                new_audios.push(right);
            }
        }
        self.audio_clips.extend(new_audios);
        self.audio_clips
            .sort_by_key(|c| (c.track_idx, c.timeline_start_ms));

        true
    }

    /// Toggles link status for `target`:
    /// - If linked: unlinks the entire link group so video and audio move/trim independently.
    /// - If unlinked: links with any overlapping unlinked clip on the opposite track(s).
    pub fn toggle_link(&mut self, target: ClipRef) -> bool {
        if let Some(lg) = self.link_group_of(target)
            && self.is_linked(target)
        {
            self.push_undo();
            for c in &mut self.video_clips {
                if c.link_group == Some(lg) {
                    c.link_group = None;
                }
            }
            for c in &mut self.audio_clips {
                if c.link_group == Some(lg) {
                    c.link_group = None;
                }
            }
            return true;
        }

        // Try to link with overlapping unlinked clips on complementary tracks
        let (start, end) = match target {
            ClipRef::Video(id) => match self.video_clips.iter().find(|c| c.id == id) {
                Some(c) => (c.timeline_start_ms, c.timeline_end_ms()),
                None => return false,
            },
            ClipRef::Audio(id) => match self.audio_clips.iter().find(|c| c.id == id) {
                Some(c) => (c.timeline_start_ms, c.timeline_end_ms()),
                None => return false,
            },
        };

        let overlaps = |s: u64, e: u64| s < end && e > start;
        let matching_v: Vec<u64> = self
            .video_clips
            .iter()
            .filter(|c| c.link_group.is_none() && overlaps(c.timeline_start_ms, c.timeline_end_ms()))
            .map(|c| c.id)
            .collect();
        let matching_a: Vec<u64> = self
            .audio_clips
            .iter()
            .filter(|c| c.link_group.is_none() && overlaps(c.timeline_start_ms, c.timeline_end_ms()))
            .map(|c| c.id)
            .collect();

        if matching_v.len() + matching_a.len() <= 1 {
            return false;
        }

        self.push_undo();
        let new_lg = self.alloc_id();
        for c in &mut self.video_clips {
            if matching_v.contains(&c.id) {
                c.link_group = Some(new_lg);
            }
        }
        for c in &mut self.audio_clips {
            if matching_a.contains(&c.id) {
                c.link_group = Some(new_lg);
            }
        }
        true
    }

    /// Moves a clip (and any linked partners) to `desired_start_ms` with optional magnetic snap.
    /// Returns `(applied_start_ms, snapped_guide_ms)`.
    pub fn move_clip(
        &mut self,
        target: ClipRef,
        desired_start_ms: u64,
        playhead_ms: u64,
    ) -> (u64, Option<u64>) {
        let (old_start, dur, lg) = match target {
            ClipRef::Video(id) => match self.video_clips.iter().find(|c| c.id == id) {
                Some(c) => (c.timeline_start_ms, c.duration_ms(), c.link_group),
                None => return (desired_start_ms, None),
            },
            ClipRef::Audio(id) => match self.audio_clips.iter().find(|c| c.id == id) {
                Some(c) => (c.timeline_start_ms, c.duration_ms(), c.link_group),
                None => return (desired_start_ms, None),
            },
        };

        let mut new_start = desired_start_ms;
        let mut snap_guide = None;

        if self.snap_enabled {
            let mut candidates = vec![0u64, playhead_ms];
            for c in &self.video_clips {
                let is_self = target == ClipRef::Video(c.id)
                    || (lg.is_some() && c.link_group == lg);
                if !is_self {
                    candidates.push(c.timeline_start_ms);
                    candidates.push(c.timeline_end_ms());
                }
            }
            for c in &self.audio_clips {
                let is_self = target == ClipRef::Audio(c.id)
                    || (lg.is_some() && c.link_group == lg);
                if !is_self {
                    candidates.push(c.timeline_start_ms);
                    candidates.push(c.timeline_end_ms());
                }
            }

            let mut best_dist = SNAP_THRESHOLD_MS + 1;
            for cand in candidates {
                let d_start = desired_start_ms.abs_diff(cand);
                if d_start < best_dist {
                    best_dist = d_start;
                    new_start = cand;
                    snap_guide = Some(cand);
                }
                let desired_end = desired_start_ms.saturating_add(dur);
                let d_end = desired_end.abs_diff(cand);
                if d_end < best_dist && cand >= dur {
                    best_dist = d_end;
                    new_start = cand - dur;
                    snap_guide = Some(cand);
                }
            }
        }

        let delta = new_start as i64 - old_start as i64;
        if delta == 0 {
            return (new_start, snap_guide);
        }

        // Prevent any linked partner from moving below 0 ms
        let mut clamped_delta = delta;
        if let Some(group) = lg {
            for c in &self.video_clips {
                if c.link_group == Some(group) && (c.timeline_start_ms as i64 + clamped_delta) < 0 {
                    clamped_delta = -(c.timeline_start_ms as i64);
                }
            }
            for c in &self.audio_clips {
                if c.link_group == Some(group) && (c.timeline_start_ms as i64 + clamped_delta) < 0 {
                    clamped_delta = -(c.timeline_start_ms as i64);
                }
            }
        }

        if let Some(group) = lg {
            for c in &mut self.video_clips {
                if c.link_group == Some(group) {
                    c.timeline_start_ms = (c.timeline_start_ms as i64 + clamped_delta).max(0) as u64;
                }
            }
            for c in &mut self.audio_clips {
                if c.link_group == Some(group) {
                    c.timeline_start_ms = (c.timeline_start_ms as i64 + clamped_delta).max(0) as u64;
                }
            }
        } else {
            match target {
                ClipRef::Video(id) => {
                    if let Some(c) = self.video_clips.iter_mut().find(|c| c.id == id) {
                        c.timeline_start_ms =
                            (c.timeline_start_ms as i64 + clamped_delta).max(0) as u64;
                    }
                }
                ClipRef::Audio(id) => {
                    if let Some(c) = self.audio_clips.iter_mut().find(|c| c.id == id) {
                        c.timeline_start_ms =
                            (c.timeline_start_ms as i64 + clamped_delta).max(0) as u64;
                    }
                }
            }
        }

        self.video_clips.sort_by_key(|c| c.timeline_start_ms);
        self.audio_clips
            .sort_by_key(|c| (c.track_idx, c.timeline_start_ms));

        ((old_start as i64 + clamped_delta).max(0) as u64, snap_guide)
    }

    /// Trims the left edge (start time & `source_in_ms`) of a clip (and linked partners).
    pub fn trim_clip_left(&mut self, target: ClipRef, desired_start_ms: u64) {
        let (old_start, lg) = match target {
            ClipRef::Video(id) => match self.video_clips.iter().find(|c| c.id == id) {
                Some(c) => (c.timeline_start_ms, c.link_group),
                None => return,
            },
            ClipRef::Audio(id) => match self.audio_clips.iter().find(|c| c.id == id) {
                Some(c) => (c.timeline_start_ms, c.link_group),
                None => return,
            },
        };

        let delta = desired_start_ms as i64 - old_start as i64;
        if delta == 0 {
            return;
        }

        let apply_v = |c: &mut VideoClip, d: i64| {
            let min_d = -(c.source_in_ms.min(c.timeline_start_ms) as i64);
            let max_d = c.duration_ms().saturating_sub(MIN_CLIP_MS) as i64;
            let cd = d.clamp(min_d, max_d);
            c.timeline_start_ms = (c.timeline_start_ms as i64 + cd) as u64;
            c.source_in_ms = (c.source_in_ms as i64 + cd) as u64;
        };
        let apply_a = |c: &mut AudioClip, d: i64| {
            let min_d = -(c.source_in_ms.min(c.timeline_start_ms) as i64);
            let max_d = c.duration_ms().saturating_sub(MIN_CLIP_MS) as i64;
            let cd = d.clamp(min_d, max_d);
            c.timeline_start_ms = (c.timeline_start_ms as i64 + cd) as u64;
            c.source_in_ms = (c.source_in_ms as i64 + cd) as u64;
        };

        if let Some(group) = lg {
            for c in &mut self.video_clips {
                if c.link_group == Some(group) {
                    apply_v(c, delta);
                }
            }
            for c in &mut self.audio_clips {
                if c.link_group == Some(group) {
                    apply_a(c, delta);
                }
            }
        } else {
            match target {
                ClipRef::Video(id) => {
                    if let Some(c) = self.video_clips.iter_mut().find(|c| c.id == id) {
                        apply_v(c, delta);
                    }
                }
                ClipRef::Audio(id) => {
                    if let Some(c) = self.audio_clips.iter_mut().find(|c| c.id == id) {
                        apply_a(c, delta);
                    }
                }
            }
        }
    }

    /// Trims the right edge (`source_out_ms`) of a clip (and linked partners).
    pub fn trim_clip_right(&mut self, target: ClipRef, desired_end_ms: u64) {
        let (old_end, lg) = match target {
            ClipRef::Video(id) => match self.video_clips.iter().find(|c| c.id == id) {
                Some(c) => (c.timeline_end_ms(), c.link_group),
                None => return,
            },
            ClipRef::Audio(id) => match self.audio_clips.iter().find(|c| c.id == id) {
                Some(c) => (c.timeline_end_ms(), c.link_group),
                None => return,
            },
        };

        let delta = desired_end_ms as i64 - old_end as i64;
        if delta == 0 {
            return;
        }

        let max_src_dur = |sources: &[MediaSource], src_id: u64| {
            sources
                .iter()
                .find(|s| s.id == src_id)
                .map(|s| s.duration_ms)
                .unwrap_or(u64::MAX / 2)
        };

        if let Some(group) = lg {
            for c in &mut self.video_clips {
                if c.link_group == Some(group) {
                    let src_max = max_src_dur(&self.sources, c.source_id);
                    let new_out = (c.source_out_ms as i64 + delta)
                        .clamp((c.source_in_ms + MIN_CLIP_MS) as i64, src_max as i64)
                        as u64;
                    c.source_out_ms = new_out;
                }
            }
            for c in &mut self.audio_clips {
                if c.link_group == Some(group) {
                    let src_max = max_src_dur(&self.sources, c.source_id);
                    let new_out = (c.source_out_ms as i64 + delta)
                        .clamp((c.source_in_ms + MIN_CLIP_MS) as i64, src_max as i64)
                        as u64;
                    c.source_out_ms = new_out;
                }
            }
        } else {
            match target {
                ClipRef::Video(id) => {
                    if let Some(c) = self.video_clips.iter_mut().find(|c| c.id == id) {
                        let src_max = max_src_dur(&self.sources, c.source_id);
                        let new_out = (c.source_out_ms as i64 + delta)
                            .clamp((c.source_in_ms + MIN_CLIP_MS) as i64, src_max as i64)
                            as u64;
                        c.source_out_ms = new_out;
                    }
                }
                ClipRef::Audio(id) => {
                    if let Some(c) = self.audio_clips.iter_mut().find(|c| c.id == id) {
                        let src_max = max_src_dur(&self.sources, c.source_id);
                        let new_out = (c.source_out_ms as i64 + delta)
                            .clamp((c.source_in_ms + MIN_CLIP_MS) as i64, src_max as i64)
                            as u64;
                        c.source_out_ms = new_out;
                    }
                }
            }
        }
    }

    /// Deletes a clip (and linked partners). When `ripple` is true, pulls later clips earlier
    /// to automatically close the deleted gap.
    pub fn delete_clip(&mut self, target: ClipRef, ripple: bool) -> bool {
        let (removed_start, removed_dur, lg) = match target {
            ClipRef::Video(id) => match self.video_clips.iter().find(|c| c.id == id) {
                Some(c) => (c.timeline_start_ms, c.duration_ms(), c.link_group),
                None => return false,
            },
            ClipRef::Audio(id) => match self.audio_clips.iter().find(|c| c.id == id) {
                Some(c) => (c.timeline_start_ms, c.duration_ms(), c.link_group),
                None => return false,
            },
        };

        self.push_undo();

        if let Some(group) = lg {
            self.video_clips.retain(|c| c.link_group != Some(group));
            self.audio_clips.retain(|c| c.link_group != Some(group));
        } else {
            match target {
                ClipRef::Video(id) => self.video_clips.retain(|c| c.id != id),
                ClipRef::Audio(id) => self.audio_clips.retain(|c| c.id != id),
            }
        }

        if ripple && removed_dur > 0 {
            let removed_end = removed_start + removed_dur;
            if lg.is_some() || matches!(target, ClipRef::Video(_)) {
                for c in &mut self.video_clips {
                    if c.timeline_start_ms >= removed_end {
                        c.timeline_start_ms = c.timeline_start_ms.saturating_sub(removed_dur);
                    }
                }
            }
            if lg.is_some() || matches!(target, ClipRef::Audio(_)) {
                for c in &mut self.audio_clips {
                    if c.timeline_start_ms >= removed_end {
                        c.timeline_start_ms = c.timeline_start_ms.saturating_sub(removed_dur);
                    }
                }
            }
        }

        true
    }
}

pub fn format_timecode(ms: u64) -> String {
    let total_secs = ms / 1000;
    let mins = total_secs / 60;
    let secs = total_secs % 60;
    let centis = (ms % 1000) / 10;
    format!("{mins:02}:{secs:02}.{centis:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_timeline() -> Timeline {
        let src = MediaSource {
            id: 0,
            path: PathBuf::from("/tmp/demo.mkv"),
            duration_ms: 10_000,
            width: 1920,
            height: 1080,
            fps: 60.0,
            audio_streams: vec![
                AudioStreamInfo {
                    stream_index: 0,
                    label: "System Audio".into(),
                    sample_rate: 48_000,
                    channels: 2,
                },
                AudioStreamInfo {
                    stream_index: 1,
                    label: "Microphone".into(),
                    sample_rate: 48_000,
                    channels: 2,
                },
            ],
        };
        Timeline::from_source(src)
    }

    #[test]
    fn slice_splits_linked_video_and_both_audio_tracks() {
        let mut tl = sample_timeline();
        assert_eq!(tl.video_clips.len(), 1);
        assert_eq!(tl.audio_clips.len(), 2);

        let vid_id = tl.video_clips[0].id;
        assert!(tl.slice_at(4_000, Some(ClipRef::Video(vid_id))));
        assert_eq!(tl.video_clips.len(), 2);
        assert_eq!(tl.audio_clips.len(), 4);
        assert_eq!(tl.video_clips[0].duration_ms(), 4_000);
        assert_eq!(tl.video_clips[1].timeline_start_ms, 4_000);
        assert_eq!(tl.video_clips[1].source_in_ms, 4_000);
        assert_eq!(tl.video_clips[1].duration_ms(), 6_000);
        // Right half has a distinct link group from left half
        assert_ne!(tl.video_clips[0].link_group, tl.video_clips[1].link_group);
        assert!(tl.is_linked(ClipRef::Video(tl.video_clips[1].id)));
    }

    #[test]
    fn unlink_allows_independent_audio_movement_and_undo() {
        let mut tl = sample_timeline();
        let vid_id = tl.video_clips[0].id;
        let aud_id = tl.audio_clips[0].id;
        assert!(tl.is_linked(ClipRef::Video(vid_id)));

        assert!(tl.toggle_link(ClipRef::Video(vid_id)));
        assert!(!tl.is_linked(ClipRef::Video(vid_id)));
        assert!(!tl.is_linked(ClipRef::Audio(aud_id)));

        tl.snap_enabled = false;
        tl.move_clip(ClipRef::Audio(aud_id), 2_500, 0);
        assert_eq!(tl.video_clips[0].timeline_start_ms, 0);
        assert_eq!(tl.audio_clips[0].timeline_start_ms, 2_500);
        assert_eq!(tl.total_duration_ms(), 12_500);

        // Undo restores linked state
        assert!(tl.undo());
        assert!(tl.is_linked(ClipRef::Video(vid_id)));
        assert_eq!(tl.audio_clips[0].timeline_start_ms, 0);
    }

    #[test]
    fn ripple_delete_closes_gap_after_slicing() {
        let mut tl = sample_timeline();
        assert!(tl.slice_at(3_000, None));
        assert!(tl.slice_at(6_000, None));
        assert_eq!(tl.video_clips.len(), 3);

        let middle_vid = tl.video_clips[1].id;
        assert!(tl.delete_clip(ClipRef::Video(middle_vid), true));
        assert_eq!(tl.video_clips.len(), 2);
        assert_eq!(tl.video_clips[1].timeline_start_ms, 3_000);
        assert_eq!(tl.total_duration_ms(), 7_000);
    }
}
