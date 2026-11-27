// SPDX-License-Identifier: GPL-3.0-only

//! Frosted pop-out Export Video dialog (MP4, WebM, MKV, Animated GIF + live progress).

use crate::app::Message;
use crate::editor::timeline::format_timecode;
use crate::settings::{ExportFormat, ExportQuality};
use cosmic::iced::{Alignment, Border, Color, Length, window};
use cosmic::prelude::*;
use cosmic::widget;
use std::path::PathBuf;

pub struct ExportWindowState {
    pub window_id: window::Id,
    pub format: ExportFormat,
    pub quality: ExportQuality,
    pub file_name: String,
    pub output_dir: PathBuf,
    pub is_exporting: bool,
    pub progress_permille: u32,
    pub result: Option<Result<PathBuf, String>>,
}

pub fn view<'a>(state: &'a ExportWindowState, total_duration_ms: u64) -> Element<'a, Message> {
    let header = widget::header_bar()
        .title("Export Video — Nettle")
        .on_drag(Message::DragSubWindow(state.window_id))
        .on_close(Message::CloseExportWindow);

    let mut format_row = widget::row::with_capacity(4).spacing(6);
    for fmt in ExportFormat::ALL {
        let active = fmt == state.format;
        let btn = widget::button::custom(widget::text::caption_heading(fmt.label()).size(12.0))
            .padding([7, 11])
            .class(if active {
                cosmic::theme::Button::Suggested
            } else {
                cosmic::theme::Button::Standard
            })
            .on_press_maybe((!state.is_exporting).then_some(Message::ExportSetFormat(fmt)));
        format_row = format_row.push(btn);
    }

    let mut quality_row = widget::row::with_capacity(3).spacing(6);
    for q in ExportQuality::ALL {
        let active = q == state.quality;
        let btn = widget::button::custom(widget::text::caption_heading(q.label()).size(12.0))
            .padding([7, 12])
            .class(if active {
                cosmic::theme::Button::Suggested
            } else {
                cosmic::theme::Button::Standard
            })
            .on_press_maybe((!state.is_exporting).then_some(Message::ExportSetQuality(q)));
        quality_row = quality_row.push(btn);
    }

    let full_preview = state
        .output_dir
        .join(format!("{}.{}", state.file_name, state.format.extension()));

    let name_row = widget::row::with_capacity(2)
        .push(
            widget::text_input("File name", &state.file_name)
                .on_input(Message::ExportSetFileName)
                .width(Length::Fill),
        )
        .push(
            widget::button::standard("Choose Folder…")
                .on_press_maybe((!state.is_exporting).then_some(Message::ExportPickFolder)),
        )
        .spacing(8)
        .align_y(Alignment::Center);

    let mut body = widget::column::with_capacity(9)
        .push(widget::text::caption_heading("Output Format").size(12.5))
        .push(format_row)
        .push(widget::text::caption_heading("Encoding Quality").size(12.5))
        .push(quality_row)
        .push(widget::text::caption_heading("Destination").size(12.5))
        .push(name_row)
        .push(
            widget::text::caption(format!(
                "Output: {}  •  Duration: {}",
                full_preview.display(),
                format_timecode(total_duration_ms)
            ))
            .size(11.5),
        )
        .spacing(10)
        .padding([16, 20])
        .width(Length::Fill);

    if state.is_exporting {
        let pct = state.progress_permille as f32 / 10.0;
        body = body.push(
            widget::column::with_capacity(2)
                .push(widget::text::caption_heading(format!("Rendering… {pct:.1}%")).size(12.5))
                .push(cosmic::iced::widget::progress_bar(
                    0.0..=1000.0,
                    state.progress_permille as f32,
                ))
                .spacing(6),
        );
    } else if let Some(ref res) = state.result {
        match res {
            Ok(saved) => {
                body = body.push(
                    widget::row::with_capacity(3)
                        .push(
                            widget::text::body(format!("Exported to {}", saved.display()))
                                .size(12.5)
                                .width(Length::Fill),
                        )
                        .push(
                            widget::button::standard("Reveal Folder")
                                .on_press(Message::ExportRevealOutput(saved.clone())),
                        )
                        .spacing(8)
                        .align_y(Alignment::Center),
                );
            }
            Err(err) => {
                body = body.push(widget::text::caption(format!("! {err}")).size(12.0));
            }
        }
    }

    let footer = widget::row::with_capacity(3)
        .push(widget::space::horizontal())
        .push(if state.is_exporting {
            widget::button::destructive("Cancel").on_press(Message::ExportCancel)
        } else {
            widget::button::standard("Close").on_press(Message::CloseExportWindow)
        })
        .push(
            widget::button::suggested(if state.is_exporting {
                "Exporting…"
            } else {
                "Start Export"
            })
            .on_press_maybe((!state.is_exporting).then_some(Message::ExportStart)),
        )
        .spacing(8)
        .padding([10, 20, 16, 20])
        .align_y(Alignment::Center)
        .width(Length::Fill);

    let full = widget::column::with_capacity(4)
        .push(header)
        .push(widget::divider::horizontal::light())
        .push(body)
        .push(widget::space::vertical())
        .push(widget::divider::horizontal::light())
        .push(footer)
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
