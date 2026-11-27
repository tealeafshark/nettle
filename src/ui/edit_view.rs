// SPDX-License-Identifier: GPL-3.0-only

//! Edit Mode layout:
//! - Top half: Frosted Video Preview Stage + interactive spatial crop overlay + crop presets bar
//! - Middle: Sleek Edit Toolbar (Play/Pause, Frame step, Slice, Unlink/Link, Crop, Delete, Ripple, Snap, Undo/Redo, Zoom, Export)
//! - Bottom half: Track Headers (V1, A1, A2 with Mute) + Interactive Visual Timeline Canvas

use crate::app::Message;
use crate::editor::timeline::{ClipRef, CropRect, Timeline, format_timecode};
use crate::media::probe::WaveformData;
use crate::settings::NettleSettings;
use crate::ui::{preview_stage, timeline_canvas};
use cosmic::iced::alignment::Horizontal;
use cosmic::iced::{Alignment, Color, Length};
use cosmic::prelude::*;
use cosmic::widget;
use std::collections::HashMap;

#[allow(clippy::too_many_arguments)]
pub fn view<'a>(
    timeline: &'a Timeline,
    waveforms: &'a HashMap<usize, WaveformData>,
    preview_handle: Option<&'a widget::image::Handle>,
    playhead_ms: u64,
    is_playing: bool,
    selected_clip: Option<ClipRef>,
    snap_guide_ms: Option<u64>,
    crop_mode: bool,
    zoom_px_per_sec: f32,
    scroll_ms: u64,
    is_loading_media: bool,
    status_error: Option<&'a str>,
    settings: &'a NettleSettings,
) -> Element<'a, Message> {
    let (src_w, src_h) = timeline
        .primary_source()
        .map(|s| (s.width, s.height))
        .unwrap_or((1920, 1080));

    let active_video_clip = match selected_clip {
        Some(ClipRef::Video(id)) => timeline.video_clips.iter().find(|c| c.id == id),
        _ => timeline.video_at(playhead_ms).map(|(c, _)| c),
    };
    let effective_crop = timeline.effective_crop(active_video_clip);

    let stage = preview_stage::video_stage(
        preview_handle,
        src_w,
        src_h,
        crop_mode,
        effective_crop,
        false,
        if is_loading_media {
            "Loading Video & Waveforms…"
        } else {
            "No Frame At Playhead"
        },
        if is_loading_media {
            "Extracting audio waveforms and timeline preview…"
        } else {
            "Scrub the playhead over a video clip, or drop a video file to edit."
        },
        settings.stage_opacity,
    );

    // Optional spatial crop presets bar shown right beneath the preview when Crop Mode is active
    let crop_bar: Option<Element<'a, Message>> = if crop_mode {
        let (_, _, px_w, px_h) = effective_crop.to_even_pixels(src_w, src_h);
        let row = widget::row::with_capacity(9)
            .push(widget::text::caption_heading(format!("Crop ({px_w}×{px_h})")).size(11.5))
            .push(compact_pill("Free", false, Some(Message::EditCropAspect(None))))
            .push(compact_pill(
                "16:9",
                false,
                Some(Message::EditCropAspect(Some(16.0 / 9.0))),
            ))
            .push(compact_pill(
                "4:3",
                false,
                Some(Message::EditCropAspect(Some(4.0 / 3.0))),
            ))
            .push(compact_pill(
                "1:1",
                false,
                Some(Message::EditCropAspect(Some(1.0))),
            ))
            .push(compact_pill(
                "9:16",
                false,
                Some(Message::EditCropAspect(Some(9.0 / 16.0))),
            ))
            .push(widget::space::horizontal())
            .push(compact_pill(
                "Reset",
                false,
                Some(Message::EditSetCrop(CropRect::default())),
            ))
            .push(compact_pill(
                "Done",
                true,
                Some(Message::EditToggleCropMode),
            ))
            .spacing(5)
            .padding([5, 14])
            .align_y(Alignment::Center)
            .width(Length::Fill);
        Some(row.into())
    } else {
        None
    };

    // Compact, uniform icon-first Edit Mode toolbar (~38 px tall)
    let total_ms = timeline.total_duration_ms();
    let play_icon = if is_playing {
        "media-playback-pause-symbolic"
    } else {
        "media-playback-start-symbolic"
    };

    let selected_linked = selected_clip.is_some_and(|c| timeline.is_linked(c));
    let link_tooltip = if selected_linked {
        "Unlink audio & video (U)"
    } else {
        "Link overlapping audio & video (U)"
    };

    let export_btn = widget::tooltip(
        widget::button::custom(
            widget::row::with_capacity(2)
                .push(widget::icon::from_name("document-save-symbolic").size(14))
                .push(widget::text::caption_heading("Export").size(12.0))
                .spacing(5)
                .align_y(Alignment::Center),
        )
        .padding([5, 11])
        .class(cosmic::theme::Button::Suggested)
        .on_press(Message::OpenExportWindow),
        widget::text::caption("Export edited video (Ctrl+E)"),
        widget::tooltip::Position::Top,
    );

    let toolbar = widget::row::with_capacity(20)
        // Transport
        .push(
            widget::button::icon(widget::icon::from_name("media-skip-backward-symbolic"))
                .icon_size(14)
                .padding(6)
                .on_press(Message::EditStepFrame(-1))
                .tooltip("Step back (,)"),
        )
        .push(
            widget::button::icon(widget::icon::from_name(play_icon))
                .icon_size(15)
                .padding(6)
                .class(cosmic::theme::Button::Suggested)
                .on_press(Message::EditPlayPause)
                .tooltip(if is_playing { "Pause (Space)" } else { "Play (Space)" }),
        )
        .push(
            widget::button::icon(widget::icon::from_name("media-skip-forward-symbolic"))
                .icon_size(14)
                .padding(6)
                .on_press(Message::EditStepFrame(1))
                .tooltip("Step forward (.)"),
        )
        .push(
            widget::text::caption_heading(format!(
                "{} / {}",
                format_timecode(playhead_ms),
                format_timecode(total_ms)
            ))
            .size(11.5),
        )
        .push(v_sep())
        // Core timeline tools (uniform 27×27 icon buttons)
        .push(
            widget::button::icon(widget::icon::from_name("edit-cut-symbolic"))
                .icon_size(15)
                .padding(6)
                .on_press(Message::EditSliceAtPlayhead)
                .tooltip("Slice clip(s) at playhead (S)"),
        )
        .push(
            widget::button::icon(widget::icon::from_name("insert-link-symbolic"))
                .icon_size(15)
                .padding(6)
                .class(if selected_linked {
                    cosmic::theme::Button::Suggested
                } else {
                    cosmic::theme::Button::Icon
                })
                .on_press_maybe(selected_clip.map(|_| Message::EditToggleLink))
                .tooltip(link_tooltip),
        )
        .push(
            widget::button::icon(widget::icon::from_name("edit-select-all-symbolic"))
                .icon_size(15)
                .padding(6)
                .class(if crop_mode {
                    cosmic::theme::Button::Suggested
                } else {
                    cosmic::theme::Button::Icon
                })
                .on_press(Message::EditToggleCropMode)
                .tooltip("Spatial video crop (C)"),
        )
        .push(
            widget::button::icon(widget::icon::from_name("user-trash-symbolic"))
                .icon_size(15)
                .padding(6)
                .class(cosmic::theme::Button::Icon)
                .on_press_maybe(selected_clip.map(|_| Message::EditDeleteSelected(false)))
                .tooltip("Delete clip leaving gap (Del)"),
        )
        .push(
            widget::button::icon(widget::icon::from_name("edit-delete-symbolic"))
                .icon_size(15)
                .padding(6)
                .class(cosmic::theme::Button::Icon)
                .on_press_maybe(selected_clip.map(|_| Message::EditDeleteSelected(true)))
                .tooltip("Ripple delete & close gap (Shift+Del)"),
        )
        .push(v_sep())
        // History & Snap
        .push(
            widget::button::icon(widget::icon::from_name("edit-undo-symbolic"))
                .icon_size(15)
                .padding(6)
                .on_press_maybe(timeline.can_undo().then_some(Message::EditUndo))
                .tooltip("Undo (Ctrl+Z)"),
        )
        .push(
            widget::button::icon(widget::icon::from_name("edit-redo-symbolic"))
                .icon_size(15)
                .padding(6)
                .on_press_maybe(timeline.can_redo().then_some(Message::EditRedo))
                .tooltip("Redo (Ctrl+Shift+Z)"),
        )
        .push(
            widget::button::icon(widget::icon::from_name("view-grid-symbolic"))
                .icon_size(15)
                .padding(6)
                .class(if timeline.snap_enabled {
                    cosmic::theme::Button::Suggested
                } else {
                    cosmic::theme::Button::Icon
                })
                .on_press(Message::EditToggleSnap)
                .tooltip(if timeline.snap_enabled {
                    "Magnetic snapping: On"
                } else {
                    "Magnetic snapping: Off"
                }),
        )
        .push(widget::space::horizontal())
        // Compact Zoom + Export
        .push(
            widget::button::icon(widget::icon::from_name("zoom-out-symbolic"))
                .icon_size(14)
                .padding(5)
                .on_press(Message::EditSetZoom((zoom_px_per_sec * 0.80).max(16.0)))
                .tooltip("Zoom out"),
        )
        .push(
            widget::slider(16.0..=220.0, zoom_px_per_sec, Message::EditSetZoom)
                .step(2.0_f32)
                .width(Length::Fixed(88.0)),
        )
        .push(
            widget::button::icon(widget::icon::from_name("zoom-in-symbolic"))
                .icon_size(14)
                .padding(5)
                .on_press(Message::EditSetZoom((zoom_px_per_sec * 1.25).min(220.0)))
                .tooltip("Zoom in"),
        )
        .push(v_sep())
        .push(export_btn)
        .spacing(4)
        .padding([5, 12])
        .align_y(Alignment::Center)
        .width(Length::Fill);

    // Optional selected-audio-clip inspector strip (mute + volume gain)
    let audio_inspector: Option<Element<'a, Message>> = match selected_clip {
        Some(ClipRef::Audio(aid)) => timeline.audio_clips.iter().find(|c| c.id == aid).map(|c| {
            let db_str = if c.gain_db >= 0.05 {
                format!("+{:.1} dB", c.gain_db)
            } else {
                format!("{:.1} dB", c.gain_db)
            };
            widget::row::with_capacity(6)
                .push(widget::text::caption_heading(format!("Selected Audio: {}", c.label)).size(12.0))
                .push(
                    widget::toggler(c.muted)
                        .label("Mute Clip".to_string())
                        .on_toggle(move |_| Message::EditToggleSelectedAudioMute)
                        .size(16.0),
                )
                .push(widget::text::caption("Gain").size(11.5))
                .push(
                    widget::slider(-24.0..=12.0, c.gain_db, Message::EditSetSelectedAudioGain)
                        .step(0.5_f32)
                        .width(Length::Fixed(130.0)),
                )
                .push(
                    widget::text::caption_heading(db_str)
                        .size(11.5)
                        .width(Length::Fixed(52.0))
                        .align_x(Horizontal::Right),
                )
                .push(widget::space::horizontal())
                .spacing(10)
                .padding([4, 16])
                .align_y(Alignment::Center)
                .width(Length::Fill)
                .into()
        }),
        _ => None,
    };

    // Left Track Header column aligned with TimelineCanvas tracks
    let has_a2 = timeline.has_second_audio_track();
    let mut track_headers = widget::column::with_capacity(4)
        .push(
            widget::container(widget::text::caption("TRACKS").size(10.5))
                .height(Length::Fixed(28.0))
                .padding([6, 10])
                .width(Length::Fill),
        )
        .push(track_header_box("V1", "Video", 72.0, None))
        .push(track_header_box(
            "A1",
            "System / Main",
            58.0,
            Some((0, timeline.track_muted[0])),
        ))
        .spacing(8)
        .width(Length::Fixed(134.0));

    if has_a2 {
        track_headers = track_headers.push(track_header_box(
            "A2",
            "Microphone",
            58.0,
            Some((1, timeline.track_muted[1])),
        ));
    }

    let canvas_el = timeline_canvas::view(
        timeline,
        waveforms,
        playhead_ms,
        selected_clip,
        snap_guide_ms,
        zoom_px_per_sec,
        scroll_ms,
    );

    let timeline_row = widget::row::with_capacity(3)
        .push(track_headers)
        .push(
            widget::container(widget::divider::vertical::light())
                .height(Length::Fixed(if has_a2 { 236.0 } else { 170.0 })),
        )
        .push(canvas_el)
        .width(Length::Fill);

    // Timeline horizontal scroll bar when zoomed in
    let max_scroll = total_ms.saturating_sub(2000);
    let scroll_bar = widget::row::with_capacity(3)
        .push(widget::text::caption("Pan").size(11.0))
        .push(
            widget::slider(
                0.0..=(max_scroll.max(1) as f64),
                scroll_ms.min(max_scroll) as f64,
                |v| Message::EditSetScrollMs(v as u64),
            )
            .step(100.0)
            .width(Length::Fill),
        )
        .push(
            widget::text::caption(if let Some(err) = status_error {
                format!("! {err}")
            } else {
                "Tip: Click ruler to scrub • Drag clip edges to trim • S to Slice • U to Unlink"
                    .to_string()
            })
            .size(11.0),
        )
        .spacing(12)
        .padding([4, 14, 8, 14])
        .align_y(Alignment::Center)
        .width(Length::Fill);

    let panel_alpha = settings.panel_opacity;
    let mut lower_col = widget::column::with_capacity(5)
        .push(toolbar)
        .push(widget::divider::horizontal::light());
    if let Some(insp) = audio_inspector {
        lower_col = lower_col
            .push(insp)
            .push(widget::divider::horizontal::light());
    }
    lower_col = lower_col.push(timeline_row).push(scroll_bar);

    let lower_panel = widget::container(lower_col)
        .width(Length::Fill)
        .class(cosmic::theme::Container::custom(move |theme| {
            let bg: Color = theme.cosmic().primary_container_color().into();
            widget::container::Style {
                background: Some(Color { a: panel_alpha, ..bg }.into()),
                ..Default::default()
            }
        }));

    let mut page = widget::column::with_capacity(4)
        .push(stage)
        .width(Length::Fill)
        .height(Length::Fill);

    if let Some(cb) = crop_bar {
        page = page
            .push(widget::divider::horizontal::light())
            .push(
                widget::container(cb)
                    .width(Length::Fill)
                    .class(cosmic::theme::Container::custom(move |theme| {
                        let bg: Color = theme.cosmic().primary_container_color().into();
                        widget::container::Style {
                            background: Some(Color { a: panel_alpha, ..bg }.into()),
                            ..Default::default()
                        }
                    })),
            );
    }

    page = page
        .push(widget::divider::horizontal::light())
        .push(lower_panel);

    page.into()
}

fn track_header_box<'a>(
    code: &'static str,
    subtitle: &'static str,
    height: f32,
    mute_opt: Option<(usize, bool)>,
) -> Element<'a, Message> {
    let labels = widget::column::with_capacity(2)
        .push(widget::text::caption_heading(code).size(12.5))
        .push(widget::text::caption(subtitle).size(10.5))
        .spacing(1)
        .width(Length::Fill);

    let mut row = widget::row::with_capacity(2)
        .push(labels)
        .spacing(4)
        .align_y(Alignment::Center)
        .width(Length::Fill);

    if let Some((track_idx, is_muted)) = mute_opt {
        let icon_name = if is_muted {
            "audio-volume-muted-symbolic"
        } else {
            "audio-volume-high-symbolic"
        };
        row = row.push(
            widget::button::icon(widget::icon::from_name(icon_name))
                .icon_size(14)
                .padding(5)
                .class(if is_muted {
                    cosmic::theme::Button::Destructive
                } else {
                    cosmic::theme::Button::Icon
                })
                .on_press(Message::EditToggleTrackMute(track_idx))
                .tooltip(if is_muted { "Unmute Track" } else { "Mute Track" }),
        );
    }

    widget::container(row)
        .height(Length::Fixed(height))
        .padding([6, 10])
        .width(Length::Fill)
        .align_y(cosmic::iced::alignment::Vertical::Center)
        .into()
}

fn v_sep<'a>() -> Element<'a, Message> {
    widget::container(widget::divider::vertical::light())
        .height(Length::Fixed(18.0))
        .padding([0, 4])
        .into()
}

fn compact_pill<'a>(
    label: &'static str,
    suggested: bool,
    on_press: Option<Message>,
) -> Element<'a, Message> {
    widget::button::custom(widget::text::caption_heading(label).size(11.5))
        .padding([4, 9])
        .class(if suggested {
            cosmic::theme::Button::Suggested
        } else {
            cosmic::theme::Button::Standard
        })
        .on_press_maybe(on_press)
        .into()
}
