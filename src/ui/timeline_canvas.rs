// SPDX-License-Identifier: GPL-3.0-only

//! Interactive GPU-accelerated visual multi-track Timeline (`iced::widget::canvas`).
//! Supports:
//! - Scrubbable time ruler & crimson playhead needle
//! - Video track (`V1`) with clip cards, trim handles, link & crop badges
//! - Audio tracks (`A1` System/Main, `A2` Microphone) with live peak waveform bars
//! - Direct pointer dragging to move clips, trim left/right edges, and snap to guides

use crate::app::Message;
use crate::editor::timeline::{ClipRef, Timeline, format_timecode};
use crate::media::probe::WaveformData;
use cosmic::iced::{Color, Event, Length, Point, Rectangle, Renderer, Size, mouse};
use cosmic::prelude::*;
use cosmic::widget::canvas::{self, Action, Frame, Geometry, Path, Stroke};
use cosmic::widget::canvas as canvas_widget;
use std::collections::HashMap;

const RULER_H: f32 = 28.0;
const TRACK_GAP: f32 = 8.0;
const VIDEO_TRACK_H: f32 = 72.0;
const AUDIO_TRACK_H: f32 = 58.0;
const EDGE_GRAB_PX: f32 = 9.0;

#[allow(clippy::too_many_arguments)]
pub fn view<'a>(
    timeline: &'a Timeline,
    waveforms: &'a HashMap<usize, WaveformData>,
    playhead_ms: u64,
    selected_clip: Option<ClipRef>,
    snap_guide_ms: Option<u64>,
    zoom_px_per_sec: f32,
    scroll_ms: u64,
) -> Element<'a, Message> {
    let has_a2 = timeline.has_second_audio_track();
    let total_h = RULER_H
        + TRACK_GAP
        + VIDEO_TRACK_H
        + TRACK_GAP
        + AUDIO_TRACK_H
        + if has_a2 { TRACK_GAP + AUDIO_TRACK_H } else { 0.0 }
        + 14.0;

    canvas_widget(TimelineProgram {
        timeline,
        waveforms,
        playhead_ms,
        selected_clip,
        snap_guide_ms,
        zoom_px_per_sec: zoom_px_per_sec.clamp(12.0, 260.0),
        scroll_ms,
        has_a2,
    })
    .width(Length::Fill)
    .height(Length::Fixed(total_h))
    .into()
}

#[derive(Debug, Clone, Copy)]
enum DragMode {
    Scrub,
    Move { target: ClipRef, offset_ms: i64 },
    TrimLeft { target: ClipRef },
    TrimRight { target: ClipRef },
}

#[derive(Debug, Clone, Copy)]
enum HoverTarget {
    Ruler,
    ClipBody,
    ClipEdge,
}

#[derive(Default)]
struct TimelineCanvasState {
    drag: Option<DragMode>,
    hover: Option<HoverTarget>,
}

struct TimelineProgram<'a> {
    timeline: &'a Timeline,
    waveforms: &'a HashMap<usize, WaveformData>,
    playhead_ms: u64,
    selected_clip: Option<ClipRef>,
    snap_guide_ms: Option<u64>,
    zoom_px_per_sec: f32,
    scroll_ms: u64,
    has_a2: bool,
}

impl<'a> TimelineProgram<'a> {
    fn ms_to_x(&self, ms: u64) -> f32 {
        let rel_ms = ms as f64 - self.scroll_ms as f64;
        ((rel_ms / 1000.0) * self.zoom_px_per_sec as f64) as f32
    }

    fn x_to_ms(&self, x: f32) -> u64 {
        let rel_ms = ((x as f64 / self.zoom_px_per_sec as f64) * 1000.0).round() as i64;
        (self.scroll_ms as i64 + rel_ms).max(0) as u64
    }

    fn v1_y(&self) -> f32 {
        RULER_H + TRACK_GAP
    }

    fn a1_y(&self) -> f32 {
        self.v1_y() + VIDEO_TRACK_H + TRACK_GAP
    }

    fn a2_y(&self) -> f32 {
        self.a1_y() + AUDIO_TRACK_H + TRACK_GAP
    }

    fn hit_test_clip(&self, pt: Point) -> Option<(ClipRef, HoverTarget, i64)> {
        let v1_y = self.v1_y();
        if pt.y >= v1_y && pt.y <= v1_y + VIDEO_TRACK_H {
            for c in &self.timeline.video_clips {
                let x0 = self.ms_to_x(c.timeline_start_ms);
                let x1 = self.ms_to_x(c.timeline_end_ms());
                if pt.x >= x0 - 4.0 && pt.x <= x1 + 4.0 {
                    let kind = if (pt.x - x0).abs() <= EDGE_GRAB_PX && (x1 - x0) > 24.0 {
                        HoverTarget::ClipEdge
                    } else if (pt.x - x1).abs() <= EDGE_GRAB_PX && (x1 - x0) > 24.0 {
                        HoverTarget::ClipEdge
                    } else {
                        HoverTarget::ClipBody
                    };
                    let grab_offset = self.x_to_ms(pt.x) as i64 - c.timeline_start_ms as i64;
                    return Some((ClipRef::Video(c.id), kind, grab_offset));
                }
            }
        }

        let a1_y = self.a1_y();
        let a2_y = self.a2_y();
        for c in &self.timeline.audio_clips {
            let y0 = if c.track_idx == 0 { a1_y } else { a2_y };
            if pt.y >= y0 && pt.y <= y0 + AUDIO_TRACK_H {
                let x0 = self.ms_to_x(c.timeline_start_ms);
                let x1 = self.ms_to_x(c.timeline_end_ms());
                if pt.x >= x0 - 4.0 && pt.x <= x1 + 4.0 {
                    let kind = if ((pt.x - x0).abs() <= EDGE_GRAB_PX
                        || (pt.x - x1).abs() <= EDGE_GRAB_PX)
                        && (x1 - x0) > 24.0
                    {
                        HoverTarget::ClipEdge
                    } else {
                        HoverTarget::ClipBody
                    };
                    let grab_offset = self.x_to_ms(pt.x) as i64 - c.timeline_start_ms as i64;
                    return Some((ClipRef::Audio(c.id), kind, grab_offset));
                }
            }
        }

        None
    }

    fn hit_test_drag(&self, pt: Point) -> Option<DragMode> {
        let v1_y = self.v1_y();
        if pt.y >= v1_y && pt.y <= v1_y + VIDEO_TRACK_H {
            for c in &self.timeline.video_clips {
                let x0 = self.ms_to_x(c.timeline_start_ms);
                let x1 = self.ms_to_x(c.timeline_end_ms());
                if pt.x >= x0 - 4.0 && pt.x <= x1 + 4.0 {
                    let target = ClipRef::Video(c.id);
                    if (pt.x - x0).abs() <= EDGE_GRAB_PX && (x1 - x0) > 24.0 {
                        return Some(DragMode::TrimLeft { target });
                    } else if (pt.x - x1).abs() <= EDGE_GRAB_PX && (x1 - x0) > 24.0 {
                        return Some(DragMode::TrimRight { target });
                    } else {
                        let offset = self.x_to_ms(pt.x) as i64 - c.timeline_start_ms as i64;
                        return Some(DragMode::Move {
                            target,
                            offset_ms: offset,
                        });
                    }
                }
            }
        }

        let a1_y = self.a1_y();
        let a2_y = self.a2_y();
        for c in &self.timeline.audio_clips {
            let y0 = if c.track_idx == 0 { a1_y } else { a2_y };
            if pt.y >= y0 && pt.y <= y0 + AUDIO_TRACK_H {
                let x0 = self.ms_to_x(c.timeline_start_ms);
                let x1 = self.ms_to_x(c.timeline_end_ms());
                if pt.x >= x0 - 4.0 && pt.x <= x1 + 4.0 {
                    let target = ClipRef::Audio(c.id);
                    if (pt.x - x0).abs() <= EDGE_GRAB_PX && (x1 - x0) > 24.0 {
                        return Some(DragMode::TrimLeft { target });
                    } else if (pt.x - x1).abs() <= EDGE_GRAB_PX && (x1 - x0) > 24.0 {
                        return Some(DragMode::TrimRight { target });
                    } else {
                        let offset = self.x_to_ms(pt.x) as i64 - c.timeline_start_ms as i64;
                        return Some(DragMode::Move {
                            target,
                            offset_ms: offset,
                        });
                    }
                }
            }
        }

        None
    }
}

impl<'a> canvas::Program<Message, cosmic::Theme, Renderer> for TimelineProgram<'a> {
    type State = TimelineCanvasState;

    fn update(
        &self,
        state: &mut Self::State,
        event: &Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<Action<Message>> {
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                if let Some(pos) = cursor.position_in(bounds) {
                    if pos.y <= RULER_H {
                        state.drag = Some(DragMode::Scrub);
                        let ms = self.x_to_ms(pos.x);
                        return Some(Action::publish(Message::TimelineScrub(ms)).and_capture());
                    }
                    if let Some(mode) = self.hit_test_drag(pos) {
                        state.drag = Some(mode);
                        let target = match mode {
                            DragMode::Move { target, .. }
                            | DragMode::TrimLeft { target }
                            | DragMode::TrimRight { target } => target,
                            DragMode::Scrub => unreachable!(),
                        };
                        return Some(
                            Action::publish(Message::TimelineBeginClipDrag(target)).and_capture(),
                        );
                    }
                    // Clicked empty space: move playhead and deselect
                    state.drag = Some(DragMode::Scrub);
                    let ms = self.x_to_ms(pos.x);
                    return Some(Action::publish(Message::TimelineClickEmpty(ms)).and_capture());
                }
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                if let Some(prev) = state.drag.take() {
                    if !matches!(prev, DragMode::Scrub) {
                        return Some(Action::publish(Message::TimelineEndClipDrag).and_capture());
                    }
                    return Some(Action::capture());
                }
            }
            Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                if let Some(pos) = cursor.position_in(bounds) {
                    if let Some(mode) = state.drag {
                        let cursor_ms = self.x_to_ms(pos.x);
                        let msg = match mode {
                            DragMode::Scrub => Message::TimelineScrub(cursor_ms),
                            DragMode::Move { target, offset_ms } => {
                                let desired = (cursor_ms as i64 - offset_ms).max(0) as u64;
                                Message::TimelineMoveClip {
                                    target,
                                    start_ms: desired,
                                }
                            }
                            DragMode::TrimLeft { target } => Message::TimelineTrimLeft {
                                target,
                                start_ms: cursor_ms,
                            },
                            DragMode::TrimRight { target } => Message::TimelineTrimRight {
                                target,
                                end_ms: cursor_ms,
                            },
                        };
                        return Some(Action::publish(msg).and_capture());
                    } else if pos.y <= RULER_H {
                        state.hover = Some(HoverTarget::Ruler);
                    } else if let Some((_, kind, _)) = self.hit_test_clip(pos) {
                        state.hover = Some(kind);
                    } else {
                        state.hover = None;
                    }
                }
            }
            Event::Mouse(mouse::Event::WheelScrolled { delta }) => {
                if cursor.position_in(bounds).is_some() {
                    let dy = match delta {
                        mouse::ScrollDelta::Lines { y, .. } => *y,
                        mouse::ScrollDelta::Pixels { y, .. } => *y / 30.0,
                    };
                    if dy.abs() > 0.01 {
                        return Some(
                            Action::publish(Message::TimelineWheelScroll(dy)).and_capture(),
                        );
                    }
                }
            }
            _ => {}
        }
        None
    }

    fn mouse_interaction(
        &self,
        state: &Self::State,
        _bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        match state.drag {
            Some(DragMode::Move { .. }) => return mouse::Interaction::Grabbing,
            Some(DragMode::TrimLeft { .. } | DragMode::TrimRight { .. }) => {
                return mouse::Interaction::ResizingHorizontally;
            }
            Some(DragMode::Scrub) => return mouse::Interaction::ResizingHorizontally,
            None => {}
        }
        match state.hover {
            Some(HoverTarget::ClipEdge) => mouse::Interaction::ResizingHorizontally,
            Some(HoverTarget::ClipBody) => mouse::Interaction::Grab,
            Some(HoverTarget::Ruler) => mouse::Interaction::Pointer,
            None => mouse::Interaction::Idle,
        }
    }

    fn draw(
        &self,
        _state: &Self::State,
        renderer: &Renderer,
        theme: &cosmic::Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry<Renderer>> {
        let mut frame = Frame::new(renderer, bounds.size());
        let w = bounds.width;
        let h = bounds.height;
        let cosmic = theme.cosmic();
        let accent: Color = cosmic.accent_color().into();
        let on_bg: Color = cosmic.on_bg_color().into();
        let bg: Color = cosmic.bg_color().into();

        // 1. Track lane backgrounds
        let lane_bg = Color { a: 0.05, ..on_bg };
        frame.fill_rectangle(
            Point::new(0.0, 0.0),
            Size::new(w, RULER_H),
            Color { a: 0.42, ..bg },
        );
        frame.fill_rectangle(
            Point::new(0.0, self.v1_y()),
            Size::new(w, VIDEO_TRACK_H),
            lane_bg,
        );
        frame.fill_rectangle(
            Point::new(0.0, self.a1_y()),
            Size::new(w, AUDIO_TRACK_H),
            lane_bg,
        );
        if self.has_a2 {
            frame.fill_rectangle(
                Point::new(0.0, self.a2_y()),
                Size::new(w, AUDIO_TRACK_H),
                lane_bg,
            );
        }

        // 2. Adaptive time ruler ticks & subtle vertical grid lines
        let step_secs: f64 = if self.zoom_px_per_sec >= 110.0 {
            1.0
        } else if self.zoom_px_per_sec >= 55.0 {
            2.0
        } else if self.zoom_px_per_sec >= 25.0 {
            5.0
        } else {
            10.0
        };
        let start_sec = ((self.scroll_ms as f64 / 1000.0) / step_secs).floor() * step_secs;
        let end_sec = start_sec + (w as f64 / self.zoom_px_per_sec as f64) + step_secs;
        let mut t_sec = start_sec.max(0.0);
        while t_sec <= end_sec {
            let x = self.ms_to_x((t_sec * 1000.0).round() as u64);
            if x >= -20.0 && x <= w + 20.0 {
                frame.stroke(
                    &Path::line(Point::new(x, RULER_H - 9.0), Point::new(x, RULER_H)),
                    Stroke::default()
                        .with_color(Color { a: 0.45, ..on_bg })
                        .with_width(1.0),
                );
                frame.stroke(
                    &Path::line(Point::new(x, RULER_H), Point::new(x, h)),
                    Stroke::default()
                        .with_color(Color { a: 0.06, ..on_bg })
                        .with_width(1.0),
                );
                let mins = (t_sec as u64) / 60;
                let secs = (t_sec as u64) % 60;
                frame.fill_text(canvas::Text {
                    content: format!("{mins:02}:{secs:02}"),
                    position: Point::new(x + 4.0, 6.0),
                    color: Color { a: 0.72, ..on_bg },
                    size: 11.0.into(),
                    ..Default::default()
                });
            }
            t_sec += step_secs;
        }

        // Ruler bottom divider
        frame.stroke(
            &Path::line(Point::new(0.0, RULER_H), Point::new(w, RULER_H)),
            Stroke::default()
                .with_color(Color { a: 0.18, ..on_bg })
                .with_width(1.0),
        );

        // 3. Video clips (Track V1)
        let v_y = self.v1_y();
        let video_base = Color {
            r: 0.16,
            g: 0.48,
            b: 0.36,
            a: 0.78,
        };
        for clip in &self.timeline.video_clips {
            let x0 = self.ms_to_x(clip.timeline_start_ms);
            let x1 = self.ms_to_x(clip.timeline_end_ms());
            let cw = (x1 - x0).max(4.0);
            if x1 < 0.0 || x0 > w {
                continue;
            }
            let is_sel = self.selected_clip == Some(ClipRef::Video(clip.id));
            let is_linked = self.timeline.is_linked(ClipRef::Video(clip.id));
            let is_partner_sel = self
                .selected_clip
                .and_then(|s| self.timeline.link_group_of(s))
                .is_some_and(|lg| clip.link_group == Some(lg));

            let fill = if is_sel {
                Color { a: 0.92, ..accent }
            } else if is_partner_sel {
                Color { a: 0.62, ..accent }
            } else {
                video_base
            };

            let rect_path = Path::rectangle(Point::new(x0, v_y + 2.0), Size::new(cw, VIDEO_TRACK_H - 4.0));
            frame.fill(&rect_path, fill);

            // Subtle filmstrip frame ticks along bottom of video clip
            let strip_h = 18.0;
            frame.fill_rectangle(
                Point::new(x0, v_y + VIDEO_TRACK_H - strip_h - 2.0),
                Size::new(cw, strip_h),
                Color {
                    r: 0.0,
                    g: 0.0,
                    b: 0.0,
                    a: 0.22,
                },
            );
            let mut fx = x0 + 28.0;
            while fx < x1 - 6.0 {
                frame.stroke(
                    &Path::line(
                        Point::new(fx, v_y + VIDEO_TRACK_H - strip_h - 2.0),
                        Point::new(fx, v_y + VIDEO_TRACK_H - 2.0),
                    ),
                    Stroke::default()
                        .with_color(Color {
                            r: 1.0,
                            g: 1.0,
                            b: 1.0,
                            a: 0.16,
                        })
                        .with_width(1.0),
                );
                fx += 28.0;
            }

            // Left & right trim handle grips
            if cw > 24.0 {
                let handle_col = Color {
                    r: 1.0,
                    g: 1.0,
                    b: 1.0,
                    a: if is_sel { 0.88 } else { 0.42 },
                };
                frame.fill_rectangle(
                    Point::new(x0 + 2.0, v_y + 14.0),
                    Size::new(3.0, VIDEO_TRACK_H - 28.0),
                    handle_col,
                );
                frame.fill_rectangle(
                    Point::new(x1 - 5.0, v_y + 14.0),
                    Size::new(3.0, VIDEO_TRACK_H - 28.0),
                    handle_col,
                );
            }

            // Border
            frame.stroke(
                &rect_path,
                Stroke::default()
                    .with_color(if is_sel {
                        Color::WHITE
                    } else {
                        Color {
                            r: 1.0,
                            g: 1.0,
                            b: 1.0,
                            a: 0.28,
                        }
                    })
                    .with_width(if is_sel { 2.0 } else { 1.0 }),
            );

            // Clip label + Link / Unlinked + duration badge
            if cw > 52.0 {
                let link_tag = if is_linked { "LINK" } else { "FREE" };
                let crop_tag = if clip.crop.is_some_and(|c| !c.is_full_frame()) {
                    " • CROP"
                } else {
                    ""
                };
                let title = format!(
                    "{}  [{link_tag}{crop_tag}]",
                    clip.label
                );
                frame.fill_text(canvas::Text {
                    content: title,
                    position: Point::new(x0 + 10.0, v_y + 8.0),
                    color: Color::WHITE,
                    size: 12.0.into(),
                    ..Default::default()
                });
                frame.fill_text(canvas::Text {
                    content: format_timecode(clip.duration_ms()),
                    position: Point::new(x0 + 10.0, v_y + 26.0),
                    color: Color {
                        r: 1.0,
                        g: 1.0,
                        b: 1.0,
                        a: 0.78,
                    },
                    size: 10.5.into(),
                    ..Default::default()
                });
            }
        }

        // 4. Audio clips (Tracks A1 & A2) with real peak waveforms
        for clip in &self.timeline.audio_clips {
            let y0 = if clip.track_idx == 0 {
                self.a1_y()
            } else {
                self.a2_y()
            };
            let x0 = self.ms_to_x(clip.timeline_start_ms);
            let x1 = self.ms_to_x(clip.timeline_end_ms());
            let cw = (x1 - x0).max(4.0);
            if x1 < 0.0 || x0 > w {
                continue;
            }

            let is_sel = self.selected_clip == Some(ClipRef::Audio(clip.id));
            let is_linked = self.timeline.is_linked(ClipRef::Audio(clip.id));
            let is_partner_sel = self
                .selected_clip
                .and_then(|s| self.timeline.link_group_of(s))
                .is_some_and(|lg| clip.link_group == Some(lg));
            let is_muted = clip.muted
                || self
                    .timeline
                    .track_muted
                    .get(clip.track_idx)
                    .copied()
                    .unwrap_or(false);

            let base_col = if clip.track_idx == 0 {
                Color {
                    r: 0.08,
                    g: 0.42,
                    b: 0.56,
                    a: if is_muted { 0.30 } else { 0.74 },
                }
            } else {
                Color {
                    r: 0.52,
                    g: 0.32,
                    b: 0.62,
                    a: if is_muted { 0.30 } else { 0.74 },
                }
            };

            let fill = if is_sel {
                Color {
                    a: if is_muted { 0.45 } else { 0.88 },
                    ..accent
                }
            } else if is_partner_sel {
                Color {
                    a: if is_muted { 0.38 } else { 0.58 },
                    ..accent
                }
            } else {
                base_col
            };

            let rect_path =
                Path::rectangle(Point::new(x0, y0 + 2.0), Size::new(cw, AUDIO_TRACK_H - 4.0));
            frame.fill(&rect_path, fill);

            // Render actual audio peak waveform bars inside the clip!
            if let Some(wf) = self.waveforms.get(&clip.stream_index)
                && !wf.peaks.is_empty()
                && wf.duration_ms > 0
            {
                let vis_x0 = x0.max(0.0);
                let vis_x1 = x1.min(w);
                let bar_step = 3.0_f32;
                let mid_y = y0 + AUDIO_TRACK_H * 0.56;
                let max_half_h = (AUDIO_TRACK_H * 0.36).max(6.0);
                let wave_col = Color {
                    r: 1.0,
                    g: 1.0,
                    b: 1.0,
                    a: if is_muted { 0.28 } else { 0.76 },
                };

                let mut bx = vis_x0 + 2.0;
                while bx < vis_x1 - 2.0 {
                    let frac = ((bx - x0) / cw.max(1.0)).clamp(0.0, 1.0);
                    let src_ms = clip.source_in_ms as f64 + frac as f64 * clip.duration_ms() as f64;
                    let idx = ((src_ms / wf.duration_ms as f64) * wf.peaks.len() as f64) as usize;
                    let amp = wf.peaks.get(idx.min(wf.peaks.len() - 1)).copied().unwrap_or(0.0);
                    let half = (amp.sqrt() * max_half_h).max(1.5);
                    frame.fill_rectangle(
                        Point::new(bx, mid_y - half),
                        Size::new(2.0, half * 2.0),
                        wave_col,
                    );
                    bx += bar_step;
                }
            }

            // Left & right trim grips
            if cw > 24.0 {
                let handle_col = Color {
                    r: 1.0,
                    g: 1.0,
                    b: 1.0,
                    a: if is_sel { 0.88 } else { 0.42 },
                };
                frame.fill_rectangle(
                    Point::new(x0 + 2.0, y0 + 12.0),
                    Size::new(3.0, AUDIO_TRACK_H - 24.0),
                    handle_col,
                );
                frame.fill_rectangle(
                    Point::new(x1 - 5.0, y0 + 12.0),
                    Size::new(3.0, AUDIO_TRACK_H - 24.0),
                    handle_col,
                );
            }

            frame.stroke(
                &rect_path,
                Stroke::default()
                    .with_color(if is_sel {
                        Color::WHITE
                    } else {
                        Color {
                            r: 1.0,
                            g: 1.0,
                            b: 1.0,
                            a: 0.26,
                        }
                    })
                    .with_width(if is_sel { 2.0 } else { 1.0 }),
            );

            if cw > 48.0 {
                let link_tag = if is_linked { "LINK" } else { "FREE" };
                let mute_tag = if is_muted { " • MUTED" } else { "" };
                frame.fill_text(canvas::Text {
                    content: format!("{} [{link_tag}{mute_tag}]", clip.label),
                    position: Point::new(x0 + 10.0, y0 + 5.0),
                    color: Color::WHITE,
                    size: 11.0.into(),
                    ..Default::default()
                });
            }
        }

        // 5. Magnetic Snap Guide Line
        if let Some(snap_ms) = self.snap_guide_ms {
            let sx = self.ms_to_x(snap_ms);
            if sx >= 0.0 && sx <= w {
                frame.stroke(
                    &Path::line(Point::new(sx, RULER_H), Point::new(sx, h)),
                    Stroke::default()
                        .with_color(Color {
                            r: 1.0,
                            g: 0.82,
                            b: 0.25,
                            a: 0.92,
                        })
                        .with_width(1.6),
                );
            }
        }

        // 6. Crimson Playhead Needle + Top Marker
        let px = self.ms_to_x(self.playhead_ms);
        if px >= -6.0 && px <= w + 6.0 {
            let needle_col = Color {
                r: 0.96,
                g: 0.25,
                b: 0.37,
                a: 1.0,
            };
            let head = Path::new(|b| {
                b.move_to(Point::new(px - 6.5, 2.0));
                b.line_to(Point::new(px + 6.5, 2.0));
                b.line_to(Point::new(px + 6.5, 13.0));
                b.line_to(Point::new(px, 21.0));
                b.line_to(Point::new(px - 6.5, 13.0));
                b.close();
            });
            frame.fill(&head, needle_col);
            frame.stroke(
                &Path::line(Point::new(px, 20.0), Point::new(px, h)),
                Stroke::default().with_color(needle_col).with_width(2.0),
            );
        }

        vec![frame.into_geometry()]
    }
}
