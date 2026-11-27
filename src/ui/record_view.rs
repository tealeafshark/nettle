// SPDX-License-Identifier: GPL-3.0-only

//! Frosted COSMIC Record Mode UI:
//! - Capture Target selector (Full Screen / Single App / Cropped Area)
//! - Live frosted preview stage with interactive crop box for Cropped Area
//! - Audio toggles (System Audio + Mic + Separate Track) + Countdown + FPS + Big Record/Stop bar

use crate::app::Message;
use crate::capture::portal::PortalSession;
use crate::editor::timeline::CropRect;
use crate::settings::{CaptureTarget, NettleSettings};
use crate::ui::preview_stage;
use cosmic::iced::alignment::Horizontal;
use cosmic::iced::{Alignment, Color, Length};
use cosmic::prelude::*;
use cosmic::widget;

#[allow(clippy::too_many_arguments)]
pub fn view<'a>(
    target: CaptureTarget,
    session: Option<&'a PortalSession>,
    preview_handle: Option<&'a widget::image::Handle>,
    record_crop: CropRect,
    is_recording: bool,
    countdown_remaining: Option<u32>,
    elapsed_secs: f64,
    status_error: Option<&'a str>,
    settings: &'a NettleSettings,
) -> Element<'a, Message> {
    let (src_w, src_h) = session.map(|s| (s.width, s.height)).unwrap_or((1920, 1080));
    let show_crop =
        target == CaptureTarget::CroppedArea && session.is_some() && !is_recording;

    let empty_title = match target {
        CaptureTarget::FullScreen => "Full Screen Capture",
        CaptureTarget::SingleApp => "Single App Window Capture",
        CaptureTarget::CroppedArea => "Cropped Area Capture",
    };
    let empty_sub = match target {
        CaptureTarget::FullScreen => {
            "Click “Choose Source…” to pick a display via the COSMIC portal, or drop a video to edit."
        }
        CaptureTarget::SingleApp => {
            "Click “Choose Source…” to pick a single application window via the COSMIC portal."
        }
        CaptureTarget::CroppedArea => {
            "Click “Choose Source…” to pick a monitor, then drag the frosted crop box to frame your area."
        }
    };

    let stage = preview_stage::video_stage(
        preview_handle,
        src_w,
        src_h,
        show_crop,
        if target == CaptureTarget::CroppedArea {
            record_crop
        } else {
            CropRect::default()
        },
        true,
        empty_title,
        empty_sub,
        settings.stage_opacity,
    );

    // Top-of-stage target selector + source picker strip
    let mut target_pills = widget::row::with_capacity(3)
        .spacing(6)
        .align_y(Alignment::Center);
    for t in CaptureTarget::ALL {
        let active = t == target;
        let pill_content = widget::row::with_capacity(2)
            .push(widget::icon::from_name(t.icon_name()).size(16))
            .push(widget::text::caption_heading(t.label()).size(12.5))
            .spacing(6)
            .align_y(Alignment::Center);

        let mut btn = widget::button::custom(pill_content)
            .padding([8, 12])
            .class(target_pill_style(active));
        if !is_recording {
            btn = btn.on_press(Message::RecordSelectTarget(t));
        }
        target_pills = target_pills.push(btn);
    }

    let source_label = if let Some(s) = session {
        format!("Source Ready ({}×{})", s.width, s.height)
    } else {
        "Choose Source…".to_string()
    };

    let pick_btn = widget::button::standard(source_label)
        .on_press_maybe((!is_recording).then_some(Message::RecordPickSource));

    let open_video_btn = widget::button::standard("Open Video…")
        .on_press_maybe((!is_recording).then_some(Message::OpenVideoDialog));

    let mut top_bar = widget::row::with_capacity(6)
        .push(target_pills)
        .push(widget::space::horizontal())
        .push(pick_btn)
        .push(open_video_btn)
        .spacing(10)
        .padding([10, 18])
        .align_y(Alignment::Center)
        .width(Length::Fill);

    if show_crop {
        top_bar = top_bar.push(
            widget::button::standard("Reset Crop")
                .on_press(Message::RecordSetCrop(CropRect::default())),
        );
    }

    // Bottom frosted control dock
    let sys_toggle = widget::toggler(settings.record_system_audio)
        .label("System".to_string())
        .on_toggle(Message::SettingsSetRecordSystemAudio)
        .size(18.0);

    let mic_toggle = widget::toggler(settings.record_mic_audio)
        .label("Mic".to_string())
        .on_toggle(Message::SettingsSetRecordMicAudio)
        .size(18.0);

    let fps_btn = widget::button::standard(format!("{} fps", settings.capture_fps))
        .on_press_maybe((!is_recording).then_some(Message::RecordCycleFps))
        .tooltip("Toggle 30 / 60 FPS");

    let countdown_label = if settings.countdown_secs == 0 {
        "No Timer".to_string()
    } else {
        format!("{}s Timer", settings.countdown_secs)
    };
    let countdown_btn = widget::button::standard(countdown_label)
        .on_press_maybe((!is_recording).then_some(Message::RecordCycleCountdown))
        .tooltip("Cycle countdown delay (Off / 3s / 5s)");

    // Hero Record / Countdown / Stop button
    let record_btn: Element<'a, Message> = if let Some(secs) = countdown_remaining {
        widget::button::custom(
            widget::row::with_capacity(2)
                .push(widget::text::title4(format!("Starting in {secs}…")))
                .push(widget::text::caption("(Cancel)"))
                .spacing(8)
                .align_y(Alignment::Center),
        )
        .padding([12, 26])
        .class(record_hero_style(true))
        .on_press(Message::RecordCancelCountdown)
        .into()
    } else if is_recording {
        let mins = (elapsed_secs as u64) / 60;
        let secs = (elapsed_secs as u64) % 60;
        widget::button::custom(
            widget::row::with_capacity(2)
                .push(widget::icon::from_name("media-playback-stop-symbolic").size(20))
                .push(widget::text::title4(format!("Stop  {mins:02}:{secs:02}")))
                .spacing(10)
                .align_y(Alignment::Center),
        )
        .padding([12, 28])
        .class(record_hero_style(true))
        .on_press(Message::RecordStop)
        .into()
    } else if target == CaptureTarget::CroppedArea && session.is_none() {
        widget::button::custom(
            widget::row::with_capacity(2)
                .push(widget::icon::from_name("edit-select-all-symbolic").size(18))
                .push(widget::text::title4("Select Area…"))
                .spacing(10)
                .align_y(Alignment::Center),
        )
        .padding([12, 28])
        .class(record_hero_style(false))
        .on_press(Message::RecordStartPressed)
        .into()
    } else {
        let label = if target == CaptureTarget::CroppedArea {
            "Record Area"
        } else {
            "Record"
        };
        widget::button::custom(
            widget::row::with_capacity(2)
                .push(widget::icon::from_name("media-record-symbolic").size(20))
                .push(widget::text::title4(label))
                .spacing(10)
                .align_y(Alignment::Center),
        )
        .padding([12, 32])
        .class(record_hero_style(false))
        .on_press(Message::RecordStartPressed)
        .into()
    };

    let left_audio = widget::row::with_capacity(2)
        .push(sys_toggle)
        .push(mic_toggle)
        .spacing(14)
        .align_y(Alignment::Center)
        .width(Length::FillPortion(1));

    let right_opts = widget::row::with_capacity(3)
        .push(widget::space::horizontal())
        .push(fps_btn)
        .push(countdown_btn)
        .spacing(8)
        .align_y(Alignment::Center)
        .width(Length::FillPortion(1));

    let mut dock_col = widget::column::with_capacity(2)
        .push(
            widget::row::with_capacity(3)
                .push(left_audio)
                .push(record_btn)
                .push(right_opts)
                .spacing(16)
                .align_y(Alignment::Center)
                .width(Length::Fill),
        )
        .spacing(8)
        .width(Length::Fill);

    if let Some(err) = status_error {
        dock_col = dock_col.push(
            widget::text::caption(format!("! {err}"))
                .size(12.0)
                .width(Length::Fill)
                .align_x(Horizontal::Center),
        );
    }

    let panel_alpha = settings.panel_opacity;
    let bottom_dock = widget::container(dock_col)
        .padding([14, 22, 16, 22])
        .width(Length::Fill)
        .class(cosmic::theme::Container::custom(move |theme| {
            let bg: Color = theme.cosmic().primary_container_color().into();
            widget::container::Style {
                background: Some(Color { a: panel_alpha, ..bg }.into()),
                ..Default::default()
            }
        }));

    let top_container = widget::container(top_bar)
        .width(Length::Fill)
        .class(cosmic::theme::Container::custom(move |theme| {
            let bg: Color = theme.cosmic().primary_container_color().into();
            widget::container::Style {
                background: Some(Color { a: (panel_alpha * 0.88).min(1.0), ..bg }.into()),
                ..Default::default()
            }
        }));

    widget::column::with_capacity(5)
        .push(top_container)
        .push(widget::divider::horizontal::light())
        .push(stage)
        .push(widget::divider::horizontal::light())
        .push(bottom_dock)
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

fn target_pill_style(active: bool) -> cosmic::theme::Button {
    cosmic::theme::Button::Custom {
        active: Box::new(move |_, theme| {
            let cosmic = theme.cosmic();
            let accent: Color = cosmic.accent_color().into();
            let on_bg: Color = cosmic.on_bg_color().into();
            widget::button::Style {
                background: Some(
                    if active {
                        Color { a: 0.26, ..accent }
                    } else {
                        Color { a: 0.06, ..on_bg }
                    }
                    .into(),
                ),
                border_radius: 10.0.into(),
                border_width: 1.0,
                border_color: if active {
                    Color { a: 0.78, ..accent }
                } else {
                    Color { a: 0.14, ..on_bg }
                },
                text_color: Some(on_bg),
                icon_color: Some(if active { accent } else { on_bg }),
                ..Default::default()
            }
        }),
        disabled: Box::new(|_| widget::button::Style::default()),
        hovered: Box::new(move |_, theme| {
            let cosmic = theme.cosmic();
            let accent: Color = cosmic.accent_color().into();
            let on_bg: Color = cosmic.on_bg_color().into();
            widget::button::Style {
                background: Some(Color { a: 0.18, ..accent }.into()),
                border_radius: 10.0.into(),
                border_width: 1.0,
                border_color: accent,
                text_color: Some(on_bg),
                icon_color: Some(accent),
                ..Default::default()
            }
        }),
        pressed: Box::new(|_, theme| {
            let cosmic = theme.cosmic();
            let accent: Color = cosmic.accent_color().into();
            widget::button::Style {
                background: Some(Color { a: 0.34, ..accent }.into()),
                border_radius: 10.0.into(),
                border_width: 1.0,
                border_color: accent,
                text_color: Some(cosmic.on_bg_color().into()),
                icon_color: Some(accent),
                ..Default::default()
            }
        }),
    }
}

fn record_hero_style(is_active: bool) -> cosmic::theme::Button {
    let crimson = Color {
        r: 0.90,
        g: 0.18,
        b: 0.28,
        a: 1.0,
    };
    let crimson_hi = Color {
        r: 0.96,
        g: 0.26,
        b: 0.36,
        a: 1.0,
    };
    cosmic::theme::Button::Custom {
        active: Box::new(move |_, _| widget::button::Style {
            background: Some(if is_active { crimson_hi } else { crimson }.into()),
            border_radius: 24.0.into(),
            border_width: 1.5,
            border_color: Color {
                r: 1.0,
                g: 0.65,
                b: 0.70,
                a: 0.55,
            },
            text_color: Some(Color::WHITE),
            icon_color: Some(Color::WHITE),
            ..Default::default()
        }),
        disabled: Box::new(|_| widget::button::Style::default()),
        hovered: Box::new(move |_, _| widget::button::Style {
            background: Some(crimson_hi.into()),
            border_radius: 24.0.into(),
            border_width: 1.5,
            border_color: Color::WHITE,
            text_color: Some(Color::WHITE),
            icon_color: Some(Color::WHITE),
            ..Default::default()
        }),
        pressed: Box::new(move |_, _| widget::button::Style {
            background: Some(Color { a: 0.85, ..crimson }.into()),
            border_radius: 24.0.into(),
            text_color: Some(Color::WHITE),
            icon_color: Some(Color::WHITE),
            ..Default::default()
        }),
    }
}
