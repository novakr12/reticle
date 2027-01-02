use super::*;

impl App {
    pub(super) fn on_set_crop(&mut self, crop: Option<Rect>) -> Task<Message> {
        self.bars_hidden = false;
        let crop = crop.map(Rect::to_whole_pixels);
        let first_crop = self.doc.crop.is_none() && crop.is_some();
        self.doc.crop = crop;
        if crop.is_some() {
            self.hover_box_target = None;
            self.hover_box_anim = None;
        } else {
            self.toolbar_slide = 0.0;
        }
        if first_crop && self.active_tool == ToolKind::Select {
            self.active_tool = remembered_tool(&self.config);
            (self.tool_pill_x, self.tool_pill_w) = tool_slot_geometry(self.active_tool);
        }
        Task::none()
    }

    pub(super) fn on_add_annotation(&mut self, kind: AnnotationKind) -> Task<Message> {
        self.bars_hidden = false;
        let is_privacy = kind.hides_pixels();
        self.doc
            .push_annotation(self.active_color, self.stroke_width, kind);
        if is_privacy {
            self.rebuild_display_handle();
        }
        self.selected_annotation = None;
        Task::none()
    }

    pub(super) fn on_translate_annotation(&mut self, id: u64, dx: f32, dy: f32) -> Task<Message> {
        self.bars_hidden = false;
        let is_privacy = self
            .doc
            .annotations
            .iter()
            .any(|a| a.id == id && a.kind.hides_pixels());
        self.doc.snapshot();
        self.doc.translate(id, dx, dy);
        if is_privacy {
            self.rebuild_display_handle();
        }
        Task::none()
    }

    pub(super) fn on_delete_selected(&mut self) -> Task<Message> {
        if let Some(id) = self.selected_annotation.take() {
            let is_privacy = self
                .doc
                .annotations
                .iter()
                .any(|a| a.id == id && a.kind.hides_pixels());
            self.doc.remove(id);
            if is_privacy {
                self.rebuild_display_handle();
            }
        }
        Task::none()
    }

    pub(super) fn on_commit_text_input(&mut self) -> Task<Message> {
        if let Some((pos, content)) = self.pending_text.take()
            && !content.trim().is_empty()
        {
            let font_size = (self.stroke_width * 3.5 + 8.0).clamp(14.0, 42.0);
            self.doc.push_annotation(
                self.active_color,
                self.stroke_width,
                AnnotationKind::Text {
                    pos,
                    content: content.trim().to_string(),
                    font_size,
                },
            );
        }
        Task::none()
    }

    pub(super) fn on_hover_box_changed(&mut self, next: Option<Rect>) -> Task<Message> {
        self.hover_box_target = next;
        match next {
            None => {
                self.hover_box_anim = None;
            }
            Some(_) if self.hover_box_anim.is_none() => {
                self.hover_box_anim = next;
            }
            Some(_) => {}
        }
        Task::none()
    }

    pub(super) fn on_animation_frame(&mut self, now: Instant) -> Task<Message> {
        let dt = self
            .last_frame
            .map(|prev| (now - prev).as_secs_f32())
            .unwrap_or(1.0 / 120.0)
            .clamp(0.001, 0.05);
        self.last_frame = Some(now);
        let t_ui = 1.0 - (-dt * 26.0_f32).exp();
        let t_box = 1.0 - (-dt * 24.0_f32).exp();

        let (target_tx, target_tw) = tool_slot_geometry(self.active_tool);
        self.tool_pill_x = damp_towards(self.tool_pill_x, target_tx, t_ui, 0.25);
        self.tool_pill_w = damp_towards(self.tool_pill_w, target_tw, t_ui, 0.25);

        let target_sx = stroke_slot_x(self.stroke_width);
        self.stroke_pill_x = damp_towards(self.stroke_pill_x, target_sx, t_ui, 0.25);

        let target_tb = if self.doc.crop.is_some() { 1.0 } else { 0.0 };
        self.toolbar_slide = damp_towards(self.toolbar_slide, target_tb, t_ui, 0.005);

        if let (Some(cur), Some(tgt)) = (self.hover_box_anim, self.hover_box_target) {
            self.hover_box_anim = Some(damp_rect(cur, tgt, t_box, 0.35));
        }

        if !self.is_animating() {
            self.last_frame = None;
        }
        Task::none()
    }

    fn remember_region(&mut self, crop: Rect) {
        if !self.remember_region {
            return;
        }
        let region = [crop.x, crop.y, crop.w, crop.h];
        self.config.last_region = Some(region);
        self.save_pref(ConfigPatch {
            last_region: Some(region),
            ..ConfigPatch::default()
        });
    }

    pub(super) fn on_ocr_region(&mut self) -> Task<Message> {
        if self.busy_ocr || self.ocr_box.is_some() {
            return Task::none();
        }
        self.busy_ocr = true;
        let _ = self.on_commit_text_input();
        self.ocr_area = self.effective_crop();
        let picture = self.ocr_picture();
        let lang = self.config.sanitized_ocr_lang();
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || ocr_box::read(&picture(), &lang))
                    .await
                    .map_err(|e| e.to_string())?
            },
            Message::OcrFinished,
        )
    }

    pub(super) fn ocr_picture(&self) -> impl FnOnce() -> RgbaFrame + Send + use<> {
        let base = Arc::clone(&self.base_frame);
        let crop = self.effective_crop();
        let hidden: Vec<_> = self
            .doc
            .annotations
            .iter()
            .filter(|ann| ann.kind.hides_pixels())
            .cloned()
            .collect();
        move || render::render_export(&base, crop, &hidden, ExportStyle::default())
    }

    pub(super) fn on_pin_image(&mut self) -> Task<Message> {
        if self.busy_export {
            return Task::none();
        }
        self.busy_export = true;
        let _ = self.on_commit_text_input();
        let base = Arc::clone(&self.base_frame);
        let crop = self.effective_crop();
        self.remember_region(crop);
        let anns = self.doc.annotations.clone();
        let style = self.export_style();
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || spawn_pinned_preview(&base, crop, &anns, style))
                    .await
                    .map_err(|e| e.to_string())?
            },
            Message::PinFinished,
        )
    }

    pub(super) fn on_copy_and_exit(&mut self) -> Task<Message> {
        if self.busy_export {
            return Task::none();
        }
        self.busy_export = true;
        let _ = self.on_commit_text_input();
        let base = Arc::clone(&self.base_frame);
        let crop = self.effective_crop();
        self.remember_region(crop);
        let anns = self.doc.annotations.clone();
        self.exporting.clone_from(&anns);
        self.asked_to_discard.clear();
        let style = self.export_style();
        let exit_after = self.config.copy_exits;
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || {
                    let rendered = render::render_export(&base, crop, &anns, style);
                    let png = output::encode_png(&rendered)?;
                    output::copy_png_to_clipboard(&png, &rendered)?;
                    Ok::<ExportSuccess, std::io::Error>(ExportSuccess {
                        message: "Copied to clipboard".to_string(),
                        warning: None,
                    })
                })
                .await
                .map_err(|e| e.to_string())?
                .map_err(|e| e.to_string())
            },
            move |result| Message::ExportFinished { result, exit_after },
        )
    }

    pub(super) fn on_save_image(&mut self) -> Task<Message> {
        if self.busy_export {
            return Task::none();
        }
        self.busy_export = true;
        let _ = self.on_commit_text_input();
        let base = Arc::clone(&self.base_frame);
        let crop = self.effective_crop();
        self.remember_region(crop);
        let anns = self.doc.annotations.clone();
        self.exporting.clone_from(&anns);
        self.asked_to_discard.clear();
        self.asked_to_record = None;
        let style = self.export_style();
        let dir = self.config.effective_save_dir();
        let explicit = self.save_path.clone();
        let exit_after = self.config.save_exits;
        let after_save = self.config.after_save.clone();
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || {
                    let rendered = render::render_export(&base, crop, &anns, style);
                    let png = output::encode_png(&rendered)?;
                    let saved = output::save_png(&png, &dir, explicit.as_deref())?;
                    let warning = output::run_after_save(&after_save, &saved)
                        .err()
                        .map(|e| e.to_string());
                    Ok::<ExportSuccess, std::io::Error>(ExportSuccess {
                        message: format!("Saved {}", saved.display()),
                        warning,
                    })
                })
                .await
                .map_err(|e| e.to_string())?
                .map_err(|e| e.to_string())
            },
            move |result| Message::ExportFinished { result, exit_after },
        )
    }

    pub(super) fn on_export_finished(
        &mut self,
        result: Result<ExportSuccess, String>,
        exit_after: bool,
    ) -> Task<Message> {
        self.busy_export = false;
        match result {
            Ok(done) => {
                self.exported = std::mem::take(&mut self.exporting);
                if let Some(warn) = done.warning {
                    // `notify` shows nothing on Windows, so the editor stays open to show it there.
                    if exit_after && !cfg!(windows) {
                        eprintln!("{warn}");
                        crate::notify("Reticle", &warn);
                        return iced::exit();
                    }
                    self.set_toast(warn, true);
                } else if exit_after {
                    return iced::exit();
                } else {
                    self.set_toast(done.message, false);
                }
            }
            Err(err) => {
                self.set_toast(err, true);
            }
        }
        Task::none()
    }

    pub(super) fn on_record(&mut self, format: Format) -> Task<Message> {
        let _ = self.on_commit_text_input();
        let confirmed =
            self.toast.as_ref().is_some_and(|t| {
                t.text == RECORD_DISCARD_QUESTION && Instant::now() < t.expires_at
            }) && self.asked_to_record == Some(format)
                && self.doc.annotations == self.asked_to_discard;
        let has_unsaved = !self.doc.annotations.is_empty() && self.doc.annotations != self.exported;
        if has_unsaved && !confirmed {
            self.asked_to_discard.clone_from(&self.doc.annotations);
            self.asked_to_record = Some(format);
            self.bars_hidden = false;
            self.set_toast(RECORD_DISCARD_QUESTION, true);
            return Task::none();
        }
        self.asked_to_record = None;
        match spawn_recorder(
            self.effective_crop(),
            self.desktop,
            &self.base_frame,
            format,
        ) {
            Ok(()) => iced::exit(),
            Err(err) => {
                self.set_toast(err, true);
                Task::none()
            }
        }
    }

    pub(super) fn on_cancel(&mut self) -> Task<Message> {
        let _ = self.on_commit_text_input();
        let confirmed = self
            .toast
            .as_ref()
            .is_some_and(|t| t.text == DISCARD_QUESTION && Instant::now() < t.expires_at);
        let annotations = &self.doc.annotations;
        let confirmed = confirmed && *annotations == self.asked_to_discard;
        if confirmed || annotations.is_empty() || *annotations == self.exported {
            return iced::exit();
        }
        self.asked_to_discard.clone_from(annotations);
        self.asked_to_record = None;
        self.bars_hidden = false;
        self.set_toast(DISCARD_QUESTION, true);
        Task::none()
    }
}
