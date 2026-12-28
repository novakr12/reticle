use crate::app::{kbd, kbd_on_accent};
use crate::theme;
use iced::widget::{Id, button, column, container, operation, row, space, text, text_editor};
use iced::{Alignment, Element, Fill, Task};
use reticle_core::RgbaFrame;
use reticle_core::ocr;
use reticle_core::output;

pub const SIZE: iced::Size = iced::Size::new(480.0, 240.0);

pub struct OcrBox {
    content: text_editor::Content,
    id: Id,
}

pub fn read(frame: &RgbaFrame, lang: &str) -> Result<String, String> {
    let text = ocr::recognize_text_with_lang(frame, lang)?;
    if text.trim().is_empty() {
        return Err("No text detected".to_string());
    }
    Ok(text)
}

impl OcrBox {
    pub fn open<M: Send + 'static>(text: &str) -> (Self, Task<M>) {
        let id = Id::new("reticle-ocr-text");
        (
            Self {
                content: text_editor::Content::with_text(text),
                id: id.clone(),
            },
            operation::focus(id),
        )
    }

    pub fn edit(&mut self, action: text_editor::Action) {
        self.content.perform(action);
    }

    fn selected(&self) -> Option<String> {
        self.content.selection().filter(|part| !part.is_empty())
    }

    fn copies_all(&self) -> bool {
        self.selected().is_none()
    }

    fn text_to_copy(&self) -> String {
        self.selected().unwrap_or_else(|| self.content.text())
    }

    pub fn copy(&self) -> Result<String, String> {
        let text = self.text_to_copy();
        if text.trim().is_empty() {
            return Err("Nothing to copy".to_string());
        }
        output::copy_text_to_clipboard(&text).map_err(|e| format!("Copy failed: {e}"))?;
        let lines = text.lines().count();
        if lines > 1 {
            Ok(format!("Copied {lines} lines"))
        } else {
            Ok(format!("Copied {} chars", text.chars().count()))
        }
    }

    pub fn view<'a, M: Clone + 'a>(
        &'a self,
        notice: Option<(&'a str, bool)>,
        on_edit: fn(text_editor::Action) -> M,
        copy: M,
        close: M,
    ) -> Element<'a, M> {
        let for_keys = copy.clone();
        let has_selection = !self.copies_all();
        let editor = text_editor(&self.content)
            .id(self.id.clone())
            .on_action(on_edit)
            .key_binding(move |press| {
                let focused = matches!(&press.status, text_editor::Status::Focused { .. });
                let copy = text_editor::Binding::Custom(for_keys.clone());
                match press.key.to_latin(press.physical_key) {
                    Some('c') if focused && press.modifiers.command() => Some(copy),
                    Some('x') if focused && press.modifiers.command() && has_selection => {
                        Some(text_editor::Binding::Sequence(vec![
                            copy,
                            text_editor::Binding::Delete,
                        ]))
                    }
                    _ => text_editor::Binding::from_key_press(press),
                }
            })
            .size(13)
            .padding(10)
            .height(Fill)
            .style(theme::text_box());

        let hint: Element<'a, M> = match notice {
            Some((message, true)) => text(message).size(12).color(theme::DANGER).into(),
            Some((message, false)) => text(message).size(12).color(theme::SUCCESS).into(),
            None => text("Fix mistakes before copying")
                .size(11)
                .color(theme::MUTED)
                .into(),
        };

        let label = if self.copies_all() {
            "Copy all"
        } else {
            "Copy selected"
        };
        let copy_button = button(
            row![text(label).size(11.5), kbd_on_accent("Ctrl+C")]
                .spacing(6)
                .align_y(Alignment::Center),
        )
        .padding([5, 11])
        .style(theme::primary_button())
        .on_press(copy);
        let close_button = button(
            row![text("Close").size(11.5), kbd("Esc")]
                .spacing(6)
                .align_y(Alignment::Center),
        )
        .padding([5, 9])
        .style(theme::subtle_button())
        .on_press(close);

        container(
            column![
                editor,
                row![hint, space().width(Fill), copy_button, close_button]
                    .spacing(6)
                    .align_y(Alignment::Center),
            ]
            .spacing(8),
        )
        .padding(10)
        .width(Fill)
        .height(Fill)
        .style(theme::toolbar_pill())
        .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::widget::text_editor::{Action, Edit, Motion};

    fn opened(text: &str) -> OcrBox {
        OcrBox::open::<()>(text).0
    }

    #[test]
    fn opens_with_the_recognised_text_and_copies_all_of_it() {
        let text_box = opened("helo\nworld");
        assert_eq!(text_box.text_to_copy(), "helo\nworld");
        assert!(text_box.copies_all());
    }

    #[test]
    fn edits_are_kept() {
        let mut text_box = opened("helo\nworld");
        text_box.edit(Action::Move(Motion::End));
        text_box.edit(Action::Edit(Edit::Insert('!')));
        assert_eq!(text_box.content.text(), "helo!\nworld");
    }

    #[test]
    fn a_selection_is_copied_instead_of_everything() {
        let mut text_box = opened("helo\nworld");
        text_box.edit(Action::Move(Motion::End));
        text_box.edit(Action::Edit(Edit::Insert('!')));
        text_box.edit(Action::Select(Motion::Home));
        assert!(!text_box.copies_all());
        assert_eq!(text_box.text_to_copy(), "helo!");
    }

    #[test]
    fn blank_text_has_nothing_to_copy() {
        let text_box = opened("  ");
        assert_eq!(text_box.copy(), Err("Nothing to copy".to_string()));
    }
}
