use super::*;

use crate::bars::{self, Spot};
use crate::canvas::{ReticleCanvas, on_screen};
use iced::alignment::Horizontal;
use iced::font::{self, Font};
use iced::widget::{
    button, canvas, column, container, image, mouse_area, opaque, responsive, row, space, stack,
    text, text_input,
};
use iced::{Alignment, ContentFit, Element, Fill, Padding};

impl App {
    pub fn view(&self) -> Element<'_, Message> {
        let iw = self.base_frame.width.max(1) as f32;
        let ih = self.base_frame.height.max(1) as f32;
        let tiles_grid = responsive(move |bounds| {
            let scale = (bounds.width / iw).min(bounds.height / ih).max(0.0001);
            let mut col = column![].spacing(0);
            for tile_row in &self.display_tiles {
                let mut r = row![].spacing(0);
                for tile in tile_row {
                    r = r.push(
                        image(tile.handle.clone())
                            .width(tile.w as f32 * scale)
                            .height(tile.h as f32 * scale)
                            .content_fit(ContentFit::Fill),
                    );
                }
                col = col.push(r);
            }
            container(col)
                .width(Fill)
                .height(Fill)
                .center_x(Fill)
                .center_y(Fill)
                .into()
        });
        let base_layer = if self.is_overlay {
            container(tiles_grid)
                .width(Fill)
                .height(Fill)
                .style(theme::transparent_backdrop())
        } else {
            container(tiles_grid)
                .width(Fill)
                .height(Fill)
                .style(theme::dark_backdrop())
        };

        let canvas_layer = canvas(ReticleCanvas {
            base_frame: &self.base_frame,
            snap_map: &self.snap_map,
            snap_enabled: self.snap_enabled,
            color_mode: self.color_mode,
            doc: &self.doc,
            active_tool: self.active_tool,
            active_color: self.active_color,
            stroke_width: self.stroke_width,
            selected_annotation: self.selected_annotation,
            pending_text_pos: self.pending_text.as_ref().map(|(p, _)| *p),
            beautify: self.beautify,
            frame_radius: self.config.frame_radius,
            hover_box_anim: self.hover_box_anim,
            bars_hidden: self.bars_hidden,
        })
        .width(Fill)
        .height(Fill);

        stack![
            base_layer,
            canvas_layer,
            responsive(move |size| self.view_bars(size))
        ]
        .width(Fill)
        .height(Fill)
        .into()
    }

    fn view_bars(&self, size: iced::Size) -> Element<'_, Message> {
        if let Some(ocr_box) = &self.ocr_box {
            return self.view_ocr_box(ocr_box, size);
        }
        if self.color_mode {
            if let Some(toast) = &self.toast {
                let color = if toast.is_error {
                    theme::DANGER
                } else {
                    theme::SUCCESS
                };
                let pill = container(text(&toast.text).size(12).color(color))
                    .padding([6, 10])
                    .style(theme::toolbar_pill());
                return column![
                    bar_row(
                        pill.into(),
                        Horizontal::Center,
                        Padding {
                            top: bars::MARGIN,
                            right: bars::MARGIN,
                            bottom: 0.0,
                            left: bars::MARGIN,
                        },
                    ),
                    space().height(Fill),
                ]
                .width(Fill)
                .height(Fill)
                .into();
            }
            return space().width(Fill).height(Fill).into();
        }
        let wrap = bars::tools_wrap(size);
        let spots = self
            .doc
            .crop
            .map(|crop| bars::place(size, on_screen(size, &self.base_frame, crop)));
        let tools = spots.filter(|_| !self.bars_hidden).map(|bars| bars.tools);
        let actions = (!self.bars_hidden).then(|| {
            spots.map_or(
                Spot {
                    top: false,
                    side: Horizontal::Center,
                    covers: false,
                },
                |bars| bars.actions,
            )
        });

        let mut col = column![].width(Fill).height(Fill);

        if let Some(spot) = tools.filter(|spot| spot.top) {
            col = col.push(bar_row(
                self.view_top_toolbar(wrap),
                spot.side,
                Padding {
                    top: 2.0 + 12.0 * self.toolbar_slide,
                    right: bars::MARGIN,
                    bottom: 0.0,
                    left: bars::MARGIN,
                },
            ));
        }

        if let Some(spot) = actions.filter(|spot| spot.top) {
            col = col.push(bar_row(
                self.view_bottom_bar(),
                spot.side,
                Padding {
                    top: bars::GAP,
                    right: bars::MARGIN,
                    bottom: 0.0,
                    left: bars::MARGIN,
                },
            ));
        }

        col = col.push(space().height(Fill));

        if let Some((_, ref draft)) = self.pending_text {
            let prompt = container(
                row![
                    text_input("Type label and press Enter…", draft)
                        .id(self.text_input_id.clone())
                        .on_input(Message::TextInputChanged)
                        .on_submit(Message::CommitTextInput)
                        .size(13)
                        .padding([6, 10])
                        .style(theme::form_input())
                        .width(260),
                    button(text("Add").size(12).font(medium_font()))
                        .padding([6, 12])
                        .style(theme::primary_button())
                        .on_press(Message::CommitTextInput),
                    button(
                        row![text("Cancel").size(12), kbd("Esc")]
                            .spacing(6)
                            .align_y(Alignment::Center),
                    )
                    .padding([5, 9])
                    .style(theme::subtle_button())
                    .on_press(Message::CancelTextInput),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            )
            .padding(8)
            .style(theme::toolbar_pill());

            col = col
                .push(container(solid(prompt)).width(Fill).center_x(Fill))
                .push(space().height(10));
        }

        if let Some(spot) = tools.filter(|spot| !spot.top) {
            col = col.push(bar_row(
                self.view_top_toolbar(wrap),
                spot.side,
                Padding {
                    top: 0.0,
                    right: bars::MARGIN,
                    bottom: bars::GAP,
                    left: bars::MARGIN,
                },
            ));
        }

        if let Some(spot) = actions.filter(|spot| !spot.top) {
            col = col.push(bar_row(
                self.view_bottom_bar(),
                spot.side,
                Padding {
                    top: 0.0,
                    right: bars::MARGIN,
                    bottom: bars::MARGIN,
                    left: bars::MARGIN,
                },
            ));
        }

        col.into()
    }

    fn view_ocr_box<'a>(&'a self, ocr_box: &'a OcrBox, size: iced::Size) -> Element<'a, Message> {
        let panel = iced::Size::new(
            ocr_box::SIZE.width.min(size.width),
            ocr_box::SIZE.height.min(size.height),
        );
        let crop = on_screen(size, &self.base_frame, self.ocr_area);
        let spot = bars::beside(size, crop, panel);
        let notice = self.toast.as_ref().map(|t| (t.text.as_str(), t.is_error));
        let content = ocr_box.view(
            notice,
            Message::OcrEdited,
            Message::OcrCopy,
            Message::OcrClose,
        );
        solid(
            container(container(content).width(panel.width).height(panel.height))
                .width(Fill)
                .height(Fill)
                .padding(Padding {
                    top: spot.y,
                    left: spot.x,
                    ..Padding::ZERO
                }),
        )
    }

    fn view_top_toolbar(&self, wrap: bool) -> Element<'_, Message> {
        let mut tools_row = row![].spacing(TOOL_SPACING).align_y(Alignment::Center);
        for (idx, tool) in ToolKind::ALL.into_iter().enumerate() {
            let active = self.active_tool == tool;
            let weight = if active {
                font::Weight::Medium
            } else {
                font::Weight::Normal
            };
            let w = TOOL_SLOT_WIDTHS[idx];
            tools_row = tools_row.push(
                button(
                    container(text(tool.label()).size(11.5).font(Font {
                        weight,
                        ..Font::DEFAULT
                    }))
                    .width(Fill)
                    .height(Fill)
                    .center_x(Fill)
                    .center_y(Fill),
                )
                .width(w)
                .height(SLOT_HEIGHT)
                .padding(0)
                .style(theme::slot_button(active))
                .on_press(Message::SelectTool(tool)),
            );
        }
        let tool_pill_layer = row![
            space().width(self.tool_pill_x.max(0.0)),
            container(space().width(self.tool_pill_w.max(1.0)).height(SLOT_HEIGHT))
                .style(theme::sliding_pill()),
        ]
        .align_y(Alignment::Center);
        let tools = stack![tools_row].push_under(tool_pill_layer);

        let mut swatches = row![].spacing(3).align_y(Alignment::Center);
        for color in theme::SWATCH_COLORS {
            let selected = self.active_color == color;
            swatches = swatches.push(
                container(
                    button(space().width(14).height(14))
                        .padding(0)
                        .width(14)
                        .height(14)
                        .style(theme::swatch_dot(color))
                        .on_press(Message::SelectColor(color)),
                )
                .padding(2)
                .style(theme::swatch_ring(selected)),
            );
        }

        let mut strokes_row = row![].spacing(STROKE_SPACING).align_y(Alignment::Center);
        for (label, width) in [("S", 2.5_f32), ("M", 4.0), ("L", 7.0)] {
            let active = (self.stroke_width - width).abs() < 0.25;
            strokes_row = strokes_row.push(
                button(
                    container(text(label).size(11).font(if active {
                        medium_font()
                    } else {
                        Font::DEFAULT
                    }))
                    .width(Fill)
                    .height(Fill)
                    .center_x(Fill)
                    .center_y(Fill),
                )
                .width(STROKE_SLOT_WIDTH)
                .height(SLOT_HEIGHT)
                .padding(0)
                .style(theme::slot_button(active))
                .on_press(Message::SelectStroke(width)),
            );
        }
        let stroke_pill_layer = row![
            space().width(self.stroke_pill_x.max(0.0)),
            container(space().width(STROKE_SLOT_WIDTH).height(SLOT_HEIGHT))
                .style(theme::sliding_pill()),
        ]
        .align_y(Alignment::Center);
        let strokes = stack![strokes_row].push_under(stroke_pill_layer);

        let undo_enabled = self.doc.can_undo();
        let undo_btn = button(text("Undo").size(11.5))
            .padding([5, 8])
            .style(theme::ghost_button(undo_enabled));
        let undo_btn = if undo_enabled {
            undo_btn.on_press(Message::Undo)
        } else {
            undo_btn
        };

        let redo_enabled = self.doc.can_redo();
        let redo_btn = button(text("Redo").size(11.5))
            .padding([5, 8])
            .style(theme::ghost_button(redo_enabled));
        let redo_btn = if redo_enabled {
            redo_btn.on_press(Message::Redo)
        } else {
            redo_btn
        };

        let clear_enabled = !self.doc.annotations.is_empty();
        let clear_btn = button(text("Clear").size(11.5))
            .padding([5, 8])
            .style(theme::ghost_button(clear_enabled));
        let clear_btn = if clear_enabled {
            clear_btn.on_press(Message::ClearAnnotations)
        } else {
            clear_btn
        };

        let actions = row![
            button(text("Frame").size(11.5).font(if self.beautify {
                medium_font()
            } else {
                Font::DEFAULT
            }))
            .padding([5, 9])
            .style(theme::pill_button(self.beautify))
            .on_press(Message::ToggleBeautify),
            undo_btn,
            redo_btn,
            clear_btn,
        ]
        .spacing(2)
        .align_y(Alignment::Center);

        let bar: Element<'_, Message> = if wrap {
            row![tools, swatches, strokes, actions]
                .spacing(10)
                .align_y(Alignment::Center)
                .wrap()
                .vertical_spacing(6)
                .align_x(Horizontal::Center)
                .into()
        } else {
            row![
                tools,
                v_divider(),
                swatches,
                v_divider(),
                strokes,
                v_divider(),
                actions,
            ]
            .spacing(8)
            .align_y(Alignment::Center)
            .into()
        };

        container(bar)
            .padding([6, 10])
            .style(theme::toolbar_pill())
            .into()
    }

    fn record_options(&self, format: Format) -> Element<'_, Message> {
        let quality = button(text(self.config.record_quality.label()).size(11.5))
            .padding([5, 9])
            .style(theme::subtle_button())
            .on_press(Message::CycleRecordQuality);
        let fps = (format == Format::Mp4).then(|| {
            button(text(format!("{} fps", self.config.record_fps)).size(11.5))
                .padding([5, 9])
                .style(theme::subtle_button())
                .on_press(Message::CycleRecordFps)
        });
        row![quality, fps].spacing(6).into()
    }

    fn update_button(&self) -> Element<'_, Message> {
        let (label, color) = match &self.update_check {
            UpdateCheck::Idle => (
                concat!("v", env!("CARGO_PKG_VERSION")).to_string(),
                theme::MUTED,
            ),
            UpdateCheck::Checking => ("Checking…".to_string(), theme::MUTED),
            UpdateCheck::UpToDate => (
                format!("v{} · up to date", env!("CARGO_PKG_VERSION")),
                theme::MUTED,
            ),
            UpdateCheck::Available(version) => (format!("{version} is out"), theme::SUCCESS),
            UpdateCheck::Failed(err) => (err.clone(), theme::DANGER),
        };
        let press = match &self.update_check {
            UpdateCheck::Checking => None,
            UpdateCheck::Available(_) => Some(Message::OpenDownloads),
            _ => Some(Message::CheckForUpdates),
        };
        button(text(label).size(11).color(color))
            .padding([5, 7])
            .style(theme::subtle_button())
            .on_press_maybe(press)
            .into()
    }

    fn view_bottom_bar(&self) -> Element<'_, Message> {
        let left: Element<'_, Message> = if let Some(toast) = &self.toast {
            let color = if toast.is_error {
                theme::DANGER
            } else {
                theme::SUCCESS
            };
            text(&toast.text).size(12).color(color).into()
        } else if let Some(crop) = self.doc.crop {
            let mut info = row![
                container(
                    text(format!("{} × {}", crop.w as u32, crop.h as u32))
                        .size(11.5)
                        .font(Font::MONOSPACE)
                        .color(theme::TEXT),
                )
                .padding([3, 7])
                .style(theme::badge_chip()),
            ]
            .spacing(8)
            .align_y(Alignment::Center);

            if self.beautify {
                info = info.push(
                    container(text("Frame").size(10.5).color(theme::MUTED))
                        .padding([3, 6])
                        .style(theme::badge_chip()),
                );
            }

            let count = self.doc.annotations.len();
            if matches!(self.active_tool, ToolKind::Blur | ToolKind::Pixelate) {
                info = info.push(text("Use Censor for secrets").size(11).color(theme::MUTED));
            } else if count > 0 {
                let noun = if count == 1 { "edit" } else { "edits" };
                info = info.push(text(format!("{count} {noun}")).size(11).color(theme::MUTED));
            }

            if self.selected_annotation.is_some() {
                info = info.push(key_hint("Del", "Delete"));
            }

            info.into()
        } else {
            let mut hints = row![].spacing(12).align_y(Alignment::Center);
            if self.snap_enabled && self.snap_map.has_data() {
                hints = hints
                    .push(key_hint("Click", "Snap box"))
                    .push(key_hint("Drag", "Select"))
                    .push(key_hint("Scroll", "Cycle"))
                    .push(key_hint("X", "Hex"));
            } else {
                hints = hints
                    .push(key_hint("Drag", "Select"))
                    .push(key_hint("↵", "Full screen"))
                    .push(key_hint("X", "Copy hex"));
            }
            hints.into()
        };

        let (primary_label, primary_message) = self.primary_action();
        let mut right = row![].spacing(6).align_y(Alignment::Center);
        if self.can_record() && self.record.is_none() {
            let record_label = if self.doc.crop.is_some() {
                "Record"
            } else {
                "Record full"
            };
            right = right.push(self.record_options(Format::Mp4));
            for (label, key, format) in [
                (record_label, "Ctrl+R", Format::Mp4),
                ("GIF", "Ctrl+G", Format::Gif),
            ] {
                right = right.push(
                    button(
                        row![text(label).size(11.5), kbd(key)]
                            .spacing(6)
                            .align_y(Alignment::Center),
                    )
                    .padding([5, 9])
                    .style(theme::subtle_button())
                    .on_press(Message::Record(format)),
                );
            }
            right = right.push(v_divider());
        }
        if self.doc.crop.is_some() {
            right = right.push(
                button(
                    row![
                        text(if self.busy_ocr { "Reading…" } else { "OCR" }).size(11.5),
                        kbd("O"),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                )
                .padding([5, 9])
                .style(theme::subtle_button())
                .on_press(Message::OcrRegion),
            );
            right = right.push(
                button(
                    row![text("Pin").size(11.5), kbd("Ctrl+P")]
                        .spacing(6)
                        .align_y(Alignment::Center),
                )
                .padding([5, 9])
                .style(theme::subtle_button())
                .on_press(Message::PinImage),
            );
            right = right.push(
                button(
                    row![text("Full").size(11.5), kbd("Ctrl+A")]
                        .spacing(6)
                        .align_y(Alignment::Center),
                )
                .padding([5, 9])
                .style(theme::subtle_button())
                .on_press(Message::SelectFullScreen),
            );
            right = right.push(
                button(
                    row![
                        text(if self.busy_export {
                            "Saving…"
                        } else {
                            "Save"
                        })
                        .size(11.5),
                        kbd("Ctrl+S"),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                )
                .padding([5, 9])
                .style(theme::subtle_button())
                .on_press(Message::SaveImage),
            );
            right = right.push(
                button(
                    row![
                        text(primary_label).size(11.5).font(medium_font()),
                        kbd_on_accent("↵"),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                )
                .padding([5, 11])
                .style(theme::primary_button())
                .on_press(primary_message),
            );
        } else {
            right = right.push(
                button(
                    row![
                        text(primary_label).size(11.5).font(medium_font()),
                        kbd_on_accent("↵"),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                )
                .padding([5, 10])
                .style(theme::primary_button())
                .on_press(primary_message),
            );
        }

        if let Some(format) = self.record {
            right = right.push(self.record_options(format));
        }

        right = right.push(
            button(
                row![text("Cancel").size(11.5), kbd("Esc")]
                    .spacing(6)
                    .align_y(Alignment::Center),
            )
            .padding([5, 9])
            .style(theme::subtle_button())
            .on_press(Message::Cancel),
        );

        if self.doc.crop.is_none() {
            right = right.push(self.update_button());
        }

        let bar = row![left, v_divider(), right]
            .spacing(12)
            .align_y(Alignment::Center);

        container(bar)
            .padding([6, 10])
            .style(theme::toolbar_pill())
            .into()
    }
}

fn medium_font() -> Font {
    Font {
        weight: font::Weight::Medium,
        ..Font::DEFAULT
    }
}

pub fn kbd<'a, M: 'a>(key: &'a str) -> Element<'a, M> {
    container(text(key).size(10).font(medium_font()))
        .padding(Padding::from([2, 5]))
        .style(theme::kbd_chip())
        .into()
}

pub fn kbd_on_accent<'a, M: 'a>(key: &'a str) -> Element<'a, M> {
    container(
        text(key)
            .size(10)
            .font(medium_font())
            .color(theme::ON_ACCENT),
    )
    .padding(Padding::from([2, 5]))
    .style(theme::kbd_chip_on_accent())
    .into()
}

fn key_hint<'a>(key: &'a str, label: &'a str) -> Element<'a, Message> {
    row![kbd(key), text(label).size(11).color(theme::MUTED)]
        .spacing(5)
        .align_y(Alignment::Center)
        .into()
}

fn solid<'a>(content: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    opaque(mouse_area(content).interaction(PLAIN_ARROW))
}

fn bar_row<'a>(
    bar: Element<'a, Message>,
    side: Horizontal,
    padding: Padding,
) -> Element<'a, Message> {
    container(solid(bar))
        .width(Fill)
        .align_x(side)
        .padding(padding)
        .into()
}

fn v_divider<'a>() -> Element<'a, Message> {
    container(space().width(1).height(18))
        .style(theme::vertical_divider())
        .into()
}
