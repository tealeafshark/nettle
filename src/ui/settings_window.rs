// SPDX-License-Identifier: GPL-3.0-only

//! Frosted pop-out Settings window (`Ctrl+,`) for Nettle.

use crate::app::Message;
use crate::settings::{ExportFormat, ExportQuality, NettleSettings};
use cosmic::iced::alignment::Horizontal;
use cosmic::iced::{Alignment, Border, Color, Length, window};
use cosmic::prelude::*;
use cosmic::widget;

pub fn view<'a>(win_id: window::Id, s: &'a NettleSettings) -> Element<'a, Message> {
    let header = widget::header_bar()
        .title("Settings — Nettle")
        .on_drag(Message::DragSubWindow(win_id))
        .on_close(Message::CloseSettingsWindow);

    let save_dir_row = setting_row(
        "Recordings Folder",
        "Where raw captures and default exports are saved",
        widget::row::with_capacity(2)
            .push(
                widget::text::caption(s.save_dir.display().to_string())
                    .size(11.5)
                    .width(Length::Fixed(180.0)),
            )
            .push(
                widget::button::standard("Change…").on_press(Message::SettingsPickSaveDir),
            )
            .spacing(8)
            .align_y(Alignment::Center)
            .into(),
    );

    let cursor_row = setting_row(
        "Capture Mouse Cursor",
        "Include the pointer in screen and window recordings",
        widget::toggler(s.show_cursor)
            .on_toggle(Message::SettingsSetShowCursor)
            .size(20.0)
            .into(),
    );

    let sep_mic_row = setting_row(
        "Record Microphone on Separate Track (A2)",
        "Keeps System Audio (A1) and Microphone (A2) independent on the Edit Mode timeline",
        widget::toggler(s.separate_mic_track)
            .on_toggle(Message::SettingsSetSeparateMicTrack)
            .size(20.0)
            .into(),
    );

    let auto_edit_row = setting_row(
        "Open Edit Mode After Recording",
        "Automatically jump into the visual timeline editor when you press Stop",
        widget::toggler(s.auto_open_editor)
            .on_toggle(Message::SettingsSetAutoOpenEditor)
            .size(20.0)
            .into(),
    );

    let stage_pct = (s.stage_opacity * 100.0).round() as u32;
    let stage_row = setting_row(
        "Frosted Stage Opacity",
        "Adjust translucency behind the live capture and video preview stage",
        widget::row::with_capacity(2)
            .push(
                widget::text::caption_heading(format!("{stage_pct}%"))
                    .size(12.0)
                    .width(Length::Fixed(42.0))
                    .align_x(Horizontal::Right),
            )
            .push(
                widget::slider(0.15..=1.0, s.stage_opacity, Message::SettingsSetStageOpacity)
                    .step(0.02_f32)
                    .width(Length::Fixed(150.0)),
            )
            .spacing(8)
            .align_y(Alignment::Center)
            .into(),
    );

    let panel_pct = (s.panel_opacity * 100.0).round() as u32;
    let panel_row = setting_row(
        "Controls & Timeline Opacity",
        "Adjust translucency of the frosted controls and timeline panels",
        widget::row::with_capacity(2)
            .push(
                widget::text::caption_heading(format!("{panel_pct}%"))
                    .size(12.0)
                    .width(Length::Fixed(42.0))
                    .align_x(Horizontal::Right),
            )
            .push(
                widget::slider(0.50..=1.0, s.panel_opacity, Message::SettingsSetPanelOpacity)
                    .step(0.02_f32)
                    .width(Length::Fixed(150.0)),
            )
            .spacing(8)
            .align_y(Alignment::Center)
            .into(),
    );

    let mut fmt_btns = widget::row::with_capacity(4).spacing(4);
    for fmt in ExportFormat::ALL {
        fmt_btns = fmt_btns.push(
            widget::button::custom(widget::text::caption_heading(fmt.extension().to_uppercase()).size(11.5))
                .padding([5, 9])
                .class(if fmt == s.default_export_format {
                    cosmic::theme::Button::Suggested
                } else {
                    cosmic::theme::Button::Standard
                })
                .on_press(Message::SettingsSetDefaultExportFormat(fmt)),
        );
    }
    let fmt_row = setting_row(
        "Default Export Format",
        "Pre-selected format when opening the Export window",
        fmt_btns.into(),
    );

    let mut qual_btns = widget::row::with_capacity(3).spacing(4);
    for q in ExportQuality::ALL {
        qual_btns = qual_btns.push(
            widget::button::custom(widget::text::caption_heading(q.label()).size(11.5))
                .padding([5, 9])
                .class(if q == s.default_export_quality {
                    cosmic::theme::Button::Suggested
                } else {
                    cosmic::theme::Button::Standard
                })
                .on_press(Message::SettingsSetDefaultExportQuality(q)),
        );
    }
    let qual_row = setting_row(
        "Default Export Quality",
        "Balance file size vs. visual sharpness",
        qual_btns.into(),
    );

    let shortcuts = [
        ("Space", "Play / Pause preview in Edit Mode"),
        ("S", "Slice clip(s) at playhead"),
        ("U", "Unlink / Link selected video & audio"),
        ("C", "Toggle Spatial Video Crop overlay"),
        ("Delete / Shift+Delete", "Delete / Ripple Delete selected clip"),
        (", / .", "Step playhead backward / forward"),
        ("Ctrl + Z / Ctrl + Shift + Z", "Undo / Redo timeline edit"),
        ("Ctrl + O", "Open existing video into Edit Mode"),
        ("Ctrl + E", "Export edited video"),
        ("Ctrl + ,", "Open Settings window"),
    ];
    let mut sc_col = widget::column::with_capacity(shortcuts.len()).spacing(5);
    for (k, d) in shortcuts {
        sc_col = sc_col.push(
            widget::row::with_capacity(3)
                .push(widget::text::body(d).size(12.5))
                .push(widget::space::horizontal())
                .push(widget::text::caption_heading(k).size(11.5))
                .align_y(Alignment::Center)
                .width(Length::Fill),
        );
    }

    let content = widget::column::with_capacity(4)
        .push(section_card(
            "Capture & Audio",
            vec![save_dir_row, cursor_row, sep_mic_row, auto_edit_row],
        ))
        .push(section_card(
            "Frosted Appearance & Export",
            vec![stage_row, panel_row, fmt_row, qual_row],
        ))
        .push(section_card("Keyboard Shortcuts", vec![sc_col.into()]))
        .push(
            widget::row::with_capacity(2)
                .push(widget::space::horizontal())
                .push(widget::button::standard("Reset Defaults").on_press(Message::SettingsReset))
                .width(Length::Fill),
        )
        .spacing(14)
        .padding([16, 20, 22, 20])
        .width(Length::Fill);

    let full = widget::column::with_capacity(3)
        .push(header)
        .push(widget::divider::horizontal::light())
        .push(
            widget::scrollable(content)
                .width(Length::Fill)
                .height(Length::Fill),
        )
        .width(Length::Fill)
        .height(Length::Fill);

    widget::container(full)
        .width(Length::Fill)
        .height(Length::Fill)
        .class(cosmic::theme::Container::custom(|theme| {
            let cosmic = theme.cosmic();
            let bg: Color = cosmic.bg_color().into();
            let divider: Color = cosmic.bg_divider().into();
            widget::container::Style {
                background: Some(Color { a: 0.88, ..bg }.into()),
                border: Border {
                    color: divider,
                    width: 1.0,
                    radius: 12.0.into(),
                },
                ..Default::default()
            }
        }))
        .into()
}

fn section_card<'a>(title: &'static str, items: Vec<Element<'a, Message>>) -> Element<'a, Message> {
    let mut inner = widget::column::with_capacity(items.len() * 2).spacing(10);
    for (idx, item) in items.into_iter().enumerate() {
        if idx > 0 {
            inner = inner.push(widget::divider::horizontal::light());
        }
        inner = inner.push(item);
    }
    let card = widget::container(inner)
        .padding([12, 16])
        .width(Length::Fill)
        .class(cosmic::theme::Container::Card);

    widget::column::with_capacity(2)
        .push(widget::text::caption_heading(title).size(12.5))
        .push(card)
        .spacing(6)
        .width(Length::Fill)
        .into()
}

fn setting_row<'a>(
    title: &'static str,
    subtitle: &'static str,
    control: Element<'a, Message>,
) -> Element<'a, Message> {
    widget::row::with_capacity(2)
        .push(
            widget::column::with_capacity(2)
                .push(widget::text::body(title).size(13.0))
                .push(widget::text::caption(subtitle).size(11.5))
                .spacing(2)
                .width(Length::Fill),
        )
        .push(control)
        .spacing(16)
        .align_y(Alignment::Center)
        .width(Length::Fill)
        .into()
}
