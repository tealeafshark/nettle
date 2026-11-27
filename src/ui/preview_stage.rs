// SPDX-License-Identifier: GPL-3.0-only

//! Frosted COSMIC Video Preview Stage + interactive 8-handle spatial crop overlay.
//! Shared between Edit Mode (spatial video crop) and Record Mode (Cropped Area selection).

use crate::app::Message;
use crate::editor::timeline::CropRect;
use cosmic::iced::alignment::{Horizontal, Vertical};
use cosmic::iced::widget::Stack;
use cosmic::iced::{
    Alignment, Border, Color, Event, Length, Point, Rectangle, Renderer, Size, Vector, mouse,
};
use cosmic::prelude::*;
use cosmic::widget::canvas::{self, Action, Frame, Geometry, Path, Stroke};
use cosmic::widget::{self, canvas as canvas_widget};

/// Displays a live or scrubbed RGBA video frame with optional interactive spatial crop overlay.
#[allow(clippy::too_many_arguments)]
pub fn video_stage<'a>(
    frame_handle: Option<&'a widget::image::Handle>,
    src_width: u32,
    src_height: u32,
    crop_active: bool,
    crop_rect: CropRect,
    is_record_crop: bool,
    empty_title: &'a str,
    empty_subtitle: &'a str,
    stage_opacity: f32,
) -> Element<'a, Message> {
    let stage_content: Element<'a, Message> = if let Some(handle) = frame_handle {
        let img = widget::container(
            widget::image(handle.clone())
                .width(Length::Fill)
                .height(Length::Fill),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(Horizontal::Center)
        .align_y(Vertical::Center);

        if crop_active {
            let crop_canvas: Element<'a, Message> = canvas_widget(CropOverlayProgram {
                crop: crop_rect,
                src_w: src_width.max(16),
                src_h: src_height.max(16),
                is_record_crop,
            })
            .width(Length::Fill)
            .height(Length::Fill)
            .into();

            Stack::new()
                .push(img)
                .push(crop_canvas)
                .width(Length::Fill)
                .height(Length::Fill)
                .into()
        } else if !crop_rect.is_full_frame() {
            // Subtle preview frame indicator when crop is applied but Crop Mode is off
            let badge = widget::container(
                widget::text::caption_heading({
                    let (_, _, w, h) = crop_rect.to_even_pixels(src_width, src_height);
                    format!("Cropped {w}×{h}")
                })
                .size(11.5),
            )
            .padding([4, 10])
            .class(cosmic::theme::Container::custom(|theme| {
                let accent: Color = theme.cosmic().accent_color().into();
                widget::container::Style {
                    background: Some(Color { a: 0.25, ..accent }.into()),
                    border: Border {
                        color: accent,
                        width: 1.0,
                        radius: 8.0.into(),
                    },
                    ..Default::default()
                }
            }));

            let mask_canvas: Element<'a, Message> = canvas_widget(CropPreviewMaskProgram {
                crop: crop_rect,
                src_w: src_width.max(16),
                src_h: src_height.max(16),
            })
            .width(Length::Fill)
            .height(Length::Fill)
            .into();

            Stack::new()
                .push(img)
                .push(mask_canvas)
                .push(
                    widget::container(badge)
                        .padding(12)
                        .width(Length::Fill)
                        .align_x(Horizontal::Right),
                )
                .width(Length::Fill)
                .height(Length::Fill)
                .into()
        } else {
            img.into()
        }
    } else {
        widget::container(
            widget::column::with_capacity(3)
                .push(widget::icon::from_name("video-display-symbolic").size(52))
                .push(widget::text::title4(empty_title))
                .push(
                    widget::text::caption(empty_subtitle)
                        .size(13.0)
                        .align_x(Horizontal::Center),
                )
                .spacing(10)
                .align_x(Alignment::Center)
                .max_width(420.0),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(Horizontal::Center)
        .align_y(Vertical::Center)
        .into()
    };

    widget::container(stage_content)
        .padding(14)
        .width(Length::Fill)
        .height(Length::Fill)
        .class(cosmic::theme::Container::custom(move |theme| {
            let bg: Color = theme.cosmic().bg_color().into();
            widget::container::Style {
                background: Some(Color { a: stage_opacity, ..bg }.into()),
                ..Default::default()
            }
        }))
        .into()
}

/// Computes the letterboxed fitted image rectangle inside `bounds` matching `src_w x src_h`.
fn fitted_rect(bounds: Size, src_w: u32, src_h: u32) -> Rectangle {
    let bw = bounds.width.max(1.0);
    let bh = bounds.height.max(1.0);
    let aspect = (src_w.max(1) as f32) / (src_h.max(1) as f32);
    let box_aspect = bw / bh;
    if box_aspect > aspect {
        let h = bh;
        let w = h * aspect;
        Rectangle {
            x: (bw - w) * 0.5,
            y: 0.0,
            width: w,
            height: h,
        }
    } else {
        let w = bw;
        let h = w / aspect;
        Rectangle {
            x: 0.0,
            y: (bh - h) * 0.5,
            width: w,
            height: h,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CropHandle {
    Move,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
    Left,
    Right,
    Top,
    Bottom,
}

#[derive(Default)]
struct CropOverlayState {
    dragging: Option<(CropHandle, Point, CropRect)>,
    hovered: Option<CropHandle>,
}

struct CropOverlayProgram {
    crop: CropRect,
    src_w: u32,
    src_h: u32,
    is_record_crop: bool,
}

impl CropOverlayProgram {
    fn hit_test(&self, fit: Rectangle, pos: Point) -> Option<CropHandle> {
        let rx = fit.x + self.crop.x * fit.width;
        let ry = fit.y + self.crop.y * fit.height;
        let rw = self.crop.w * fit.width;
        let rh = self.crop.h * fit.height;
        let tol = 12.0;

        let near_l = (pos.x - rx).abs() <= tol;
        let near_r = (pos.x - (rx + rw)).abs() <= tol;
        let near_t = (pos.y - ry).abs() <= tol;
        let near_b = (pos.y - (ry + rh)).abs() <= tol;
        let in_x = pos.x >= rx - tol && pos.x <= rx + rw + tol;
        let in_y = pos.y >= ry - tol && pos.y <= ry + rh + tol;

        if near_l && near_t {
            Some(CropHandle::TopLeft)
        } else if near_r && near_t {
            Some(CropHandle::TopRight)
        } else if near_l && near_b {
            Some(CropHandle::BottomLeft)
        } else if near_r && near_b {
            Some(CropHandle::BottomRight)
        } else if near_l && in_y {
            Some(CropHandle::Left)
        } else if near_r && in_y {
            Some(CropHandle::Right)
        } else if near_t && in_x {
            Some(CropHandle::Top)
        } else if near_b && in_x {
            Some(CropHandle::Bottom)
        } else if pos.x >= rx && pos.x <= rx + rw && pos.y >= ry && pos.y <= ry + rh {
            Some(CropHandle::Move)
        } else {
            None
        }
    }
}

impl canvas::Program<Message, cosmic::Theme, Renderer> for CropOverlayProgram {
    type State = CropOverlayState;

    fn update(
        &self,
        state: &mut Self::State,
        event: &Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<Action<Message>> {
        let fit = fitted_rect(bounds.size(), self.src_w, self.src_h);
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                if let Some(pos) = cursor.position_in(bounds)
                    && let Some(handle) = self.hit_test(fit, pos)
                {
                    state.dragging = Some((handle, pos, self.crop));
                    return Some(if self.is_record_crop {
                        Action::capture()
                    } else {
                        Action::publish(Message::EditBeginCropDrag).and_capture()
                    });
                }
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                if state.dragging.take().is_some() {
                    return Some(Action::capture());
                }
            }
            Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                if let Some(pos) = cursor.position_in(bounds) {
                    if let Some((handle, start_pt, orig)) = state.dragging {
                        let dx = (pos.x - start_pt.x) / fit.width.max(1.0);
                        let dy = (pos.y - start_pt.y) / fit.height.max(1.0);
                        let min_s = 0.08_f32;
                        let mut next = orig;
                        match handle {
                            CropHandle::Move => {
                                next.x = (orig.x + dx).clamp(0.0, 1.0 - orig.w);
                                next.y = (orig.y + dy).clamp(0.0, 1.0 - orig.h);
                            }
                            CropHandle::Left => {
                                let nx = (orig.x + dx).clamp(0.0, orig.x + orig.w - min_s);
                                next.w = orig.x + orig.w - nx;
                                next.x = nx;
                            }
                            CropHandle::Right => {
                                next.w = (orig.w + dx).clamp(min_s, 1.0 - orig.x);
                            }
                            CropHandle::Top => {
                                let ny = (orig.y + dy).clamp(0.0, orig.y + orig.h - min_s);
                                next.h = orig.y + orig.h - ny;
                                next.y = ny;
                            }
                            CropHandle::Bottom => {
                                next.h = (orig.h + dy).clamp(min_s, 1.0 - orig.y);
                            }
                            CropHandle::TopLeft => {
                                let nx = (orig.x + dx).clamp(0.0, orig.x + orig.w - min_s);
                                let ny = (orig.y + dy).clamp(0.0, orig.y + orig.h - min_s);
                                next.w = orig.x + orig.w - nx;
                                next.h = orig.y + orig.h - ny;
                                next.x = nx;
                                next.y = ny;
                            }
                            CropHandle::TopRight => {
                                let ny = (orig.y + dy).clamp(0.0, orig.y + orig.h - min_s);
                                next.w = (orig.w + dx).clamp(min_s, 1.0 - orig.x);
                                next.h = orig.y + orig.h - ny;
                                next.y = ny;
                            }
                            CropHandle::BottomLeft => {
                                let nx = (orig.x + dx).clamp(0.0, orig.x + orig.w - min_s);
                                next.w = orig.x + orig.w - nx;
                                next.x = nx;
                                next.h = (orig.h + dy).clamp(min_s, 1.0 - orig.y);
                            }
                            CropHandle::BottomRight => {
                                next.w = (orig.w + dx).clamp(min_s, 1.0 - orig.x);
                                next.h = (orig.h + dy).clamp(min_s, 1.0 - orig.y);
                            }
                        }
                        let msg = if self.is_record_crop {
                            Message::RecordSetCrop(next.clamped())
                        } else {
                            Message::EditSetCrop(next.clamped())
                        };
                        return Some(Action::publish(msg).and_capture());
                    } else {
                        state.hovered = self.hit_test(fit, pos);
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
        let active = state.dragging.map(|(h, _, _)| h).or(state.hovered);
        match active {
            Some(CropHandle::Move) => mouse::Interaction::Grab,
            Some(CropHandle::Left | CropHandle::Right) => mouse::Interaction::ResizingHorizontally,
            Some(CropHandle::Top | CropHandle::Bottom) => mouse::Interaction::ResizingVertically,
            Some(CropHandle::TopLeft | CropHandle::BottomRight) => {
                mouse::Interaction::ResizingDiagonallyDown
            }
            Some(CropHandle::TopRight | CropHandle::BottomLeft) => {
                mouse::Interaction::ResizingDiagonallyUp
            }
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
        let fit = fitted_rect(bounds.size(), self.src_w, self.src_h);
        let accent: Color = theme.cosmic().accent_color().into();

        let rx = fit.x + self.crop.x * fit.width;
        let ry = fit.y + self.crop.y * fit.height;
        let rw = self.crop.w * fit.width;
        let rh = self.crop.h * fit.height;

        // Darken cropped-out regions around the active rectangle
        let matte = Color {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 0.56,
        };
        if ry > fit.y {
            frame.fill_rectangle(
                Point::new(fit.x, fit.y),
                Size::new(fit.width, ry - fit.y),
                matte,
            );
        }
        if ry + rh < fit.y + fit.height {
            frame.fill_rectangle(
                Point::new(fit.x, ry + rh),
                Size::new(fit.width, (fit.y + fit.height) - (ry + rh)),
                matte,
            );
        }
        if rx > fit.x {
            frame.fill_rectangle(Point::new(fit.x, ry), Size::new(rx - fit.x, rh), matte);
        }
        if rx + rw < fit.x + fit.width {
            frame.fill_rectangle(
                Point::new(rx + rw, ry),
                Size::new((fit.x + fit.width) - (rx + rw), rh),
                matte,
            );
        }

        // Rule-of-thirds internal guide lines
        let grid_color = Color {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 0.24,
        };
        for frac in [1.0 / 3.0, 2.0 / 3.0] {
            frame.stroke(
                &Path::line(
                    Point::new(rx + rw * frac, ry),
                    Point::new(rx + rw * frac, ry + rh),
                ),
                Stroke::default().with_color(grid_color).with_width(1.0),
            );
            frame.stroke(
                &Path::line(
                    Point::new(rx, ry + rh * frac),
                    Point::new(rx + rw, ry + rh * frac),
                ),
                Stroke::default().with_color(grid_color).with_width(1.0),
            );
        }

        // Crisp COSMIC accent crop border
        let border_path = Path::rectangle(Point::new(rx, ry), Size::new(rw, rh));
        frame.stroke(
            &border_path,
            Stroke::default().with_color(accent).with_width(2.2),
        );

        // 8 glowing grab handles
        let handles = [
            Point::new(rx, ry),
            Point::new(rx + rw * 0.5, ry),
            Point::new(rx + rw, ry),
            Point::new(rx, ry + rh * 0.5),
            Point::new(rx + rw, ry + rh * 0.5),
            Point::new(rx, ry + rh),
            Point::new(rx + rw * 0.5, ry + rh),
            Point::new(rx + rw, ry + rh),
        ];
        for pt in handles {
            let r = 5.5;
            frame.fill_rectangle(
                Point::new(pt.x - r, pt.y - r),
                Size::new(r * 2.0, r * 2.0),
                Color::WHITE,
            );
            frame.stroke(
                &Path::rectangle(Point::new(pt.x - r, pt.y - r), Size::new(r * 2.0, r * 2.0)),
                Stroke::default().with_color(accent).with_width(1.8),
            );
        }

        // Pixel readout pill inside top-left of crop box
        let (_, _, px_w, px_h) = self.crop.to_even_pixels(self.src_w, self.src_h);
        let label = format!("{px_w} × {px_h}");
        frame.fill_rectangle(
            Point::new(rx + 8.0, ry + 8.0),
            Size::new(92.0, 22.0),
            Color {
                r: 0.05,
                g: 0.07,
                b: 0.10,
                a: 0.78,
            },
        );
        frame.fill_text(canvas::Text {
            content: label,
            position: Point::new(rx + 15.0, ry + 13.0),
            color: Color::WHITE,
            size: 12.0.into(),
            ..Default::default()
        });

        vec![frame.into_geometry()]
    }
}

/// Lightweight non-interactive crop mask shown when a crop is applied outside Crop Mode.
struct CropPreviewMaskProgram {
    crop: CropRect,
    src_w: u32,
    src_h: u32,
}

impl canvas::Program<Message, cosmic::Theme, Renderer> for CropPreviewMaskProgram {
    type State = ();

    fn draw(
        &self,
        _state: &Self::State,
        renderer: &Renderer,
        theme: &cosmic::Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry<Renderer>> {
        let mut frame = Frame::new(renderer, bounds.size());
        let fit = fitted_rect(bounds.size(), self.src_w, self.src_h);
        let accent: Color = theme.cosmic().accent_color().into();

        let rx = fit.x + self.crop.x * fit.width;
        let ry = fit.y + self.crop.y * fit.height;
        let rw = self.crop.w * fit.width;
        let rh = self.crop.h * fit.height;

        let matte = Color {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 0.65,
        };
        if ry > fit.y {
            frame.fill_rectangle(
                Point::new(fit.x, fit.y),
                Size::new(fit.width, ry - fit.y),
                matte,
            );
        }
        if ry + rh < fit.y + fit.height {
            frame.fill_rectangle(
                Point::new(fit.x, ry + rh),
                Size::new(fit.width, (fit.y + fit.height) - (ry + rh)),
                matte,
            );
        }
        if rx > fit.x {
            frame.fill_rectangle(Point::new(fit.x, ry), Size::new(rx - fit.x, rh), matte);
        }
        if rx + rw < fit.x + fit.width {
            frame.fill_rectangle(
                Point::new(rx + rw, ry),
                Size::new((fit.x + fit.width) - (rx + rw), rh),
                matte,
            );
        }
        frame.stroke(
            &Path::rectangle(Point::new(rx, ry), Size::new(rw, rh)),
            Stroke::default()
                .with_color(Color { a: 0.65, ..accent })
                .with_width(1.4),
        );

        let _ = Vector::new(0.0, 0.0);
        vec![frame.into_geometry()]
    }
}
