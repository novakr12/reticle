use super::*;
use iced::keyboard::{self, Key};

impl ReticleCanvas<'_> {
    pub(super) fn track_modifiers(
        &self,
        state: &mut CanvasState,
        event: &Event,
    ) -> Option<canvas::Action<Message>> {
        // Keep Shift / Alt modifier states synced for constraints and snap bypass.
        match event {
            Event::Keyboard(keyboard::Event::ModifiersChanged(mods)) => {
                let next_shift = mods.shift();
                let next_alt = mods.alt();
                if state.shift_down != next_shift || state.alt_down != next_alt {
                    state.shift_down = next_shift;
                    state.alt_down = next_alt;
                    if state.drag.is_some() || self.doc.crop.is_none() {
                        if self.doc.crop.is_none()
                            && let Some(hover) = state.last_hover_img
                        {
                            self.refresh_hover_cache(state, hover);
                            if let Some(action) = self.sync_hover_report(state) {
                                return Some(action);
                            }
                        }
                        return Some(canvas::Action::request_redraw());
                    }
                }
            }
            Event::Keyboard(
                keyboard::Event::KeyPressed { modifiers, .. }
                | keyboard::Event::KeyReleased { modifiers, .. },
            ) => {
                state.shift_down = modifiers.shift();
                state.alt_down = modifiers.alt();
            }
            _ => {}
        }
        None
    }

    pub(super) fn copy_hovered_color(
        &self,
        state: &CanvasState,
        event: &Event,
    ) -> Option<canvas::Action<Message>> {
        // Copy hovered pixel hex directly from local canvas state on `X`.
        if let Event::Keyboard(keyboard::Event::KeyPressed {
            key: Key::Character(c),
            modifiers,
            ..
        }) = event
            && self.pending_text_pos.is_none()
            && modifiers.is_empty()
            && c.eq_ignore_ascii_case("x")
            && let Some(hover) = state.last_hover_img
        {
            let px = (hover.x.floor() as u32).min(self.base_frame.width.saturating_sub(1));
            let py = (hover.y.floor() as u32).min(self.base_frame.height.saturating_sub(1));
            if let Some(rgba) = self.base_frame.pixel_at(px, py) {
                let hex = ColorRgba::rgb(rgba[0], rgba[1], rgba[2]).to_hex();
                return Some(canvas::Action::publish(Message::CopyHexValue(hex)).and_capture());
            }
        }
        None
    }

    pub(super) fn on_wheel(
        &self,
        state: &mut CanvasState,
        delta: &mouse::ScrollDelta,
        img_pt: Point,
    ) -> Option<canvas::Action<Message>> {
        let snap_active = self.snap_enabled && !state.alt_down;
        if self.doc.crop.is_none() && state.drag.is_none() && snap_active {
            self.refresh_hover_cache(state, img_pt);
            let len = state.cached_hover_boxes.len();
            if len > 1 {
                let y = match delta {
                    mouse::ScrollDelta::Lines { y, .. } => *y,
                    mouse::ScrollDelta::Pixels { y, .. } => *y / 24.0,
                };
                if y > 0.0 {
                    state.hover_depth = (state.hover_depth + 1).min(len - 1);
                    self.pick_hover_box(state);
                    return Some(
                        self.sync_hover_report(state)
                            .unwrap_or_else(canvas::Action::request_redraw)
                            .and_capture(),
                    );
                } else if y < 0.0 {
                    state.hover_depth = state.hover_depth.saturating_sub(1);
                    self.pick_hover_box(state);
                    return Some(
                        self.sync_hover_report(state)
                            .unwrap_or_else(canvas::Action::request_redraw)
                            .and_capture(),
                    );
                }
            }
        }
        None
    }

    pub(super) fn on_cursor_moved(
        &self,
        state: &mut CanvasState,
        img_pt: Point,
        snap_thresh: f32,
    ) -> Option<canvas::Action<Message>> {
        state.last_hover_img = Some(img_pt);

        if let Some(action) = self.continue_drag(state, img_pt, snap_thresh) {
            return Some(action);
        }

        // Only redraw on hover when the loupe / box preview is visible.
        if self.doc.crop.is_none() {
            self.refresh_hover_cache(state, img_pt);
            return Some(
                self.sync_hover_report(state)
                    .unwrap_or_else(canvas::Action::request_redraw),
            );
        }
        None
    }

    fn continue_drag(
        &self,
        state: &mut CanvasState,
        img_pt: Point,
        snap_thresh: f32,
    ) -> Option<canvas::Action<Message>> {
        let area = self.doc.crop.unwrap_or_else(|| self.base_frame.full_rect());
        let snap_active = self.snap_enabled && !state.alt_down;
        if let Some(drag) = state.drag.as_mut() {
            match drag {
                DragState::SelectingCrop {
                    start,
                    current,
                    snap_guides,
                    ..
                } => {
                    if state.shift_down {
                        *current = clamp_point(
                            constrain_square(*start, img_pt),
                            self.base_frame.width,
                            self.base_frame.height,
                        );
                        *snap_guides = (None, None);
                    } else if snap_active && start.distance_to(img_pt) >= 5.0 {
                        let sx = self.snap_map.snap_x(img_pt.x, snap_thresh);
                        let sy = self.snap_map.snap_y(img_pt.y, snap_thresh);
                        *current = Point::new(sx.unwrap_or(img_pt.x), sy.unwrap_or(img_pt.y));
                        *snap_guides = (sx, sy);
                    } else {
                        *current = img_pt;
                        *snap_guides = (None, None);
                    }
                }
                DragState::DrawingShape { start, current } => {
                    let raw = if state.shift_down {
                        match self.active_tool {
                            ToolKind::Rect => constrain_square(*start, img_pt),
                            ToolKind::Arrow | ToolKind::Highlight => {
                                constrain_angle_45(*start, img_pt)
                            }
                            _ => img_pt,
                        }
                    } else {
                        img_pt
                    };
                    *current = clamp_into(raw, area);
                }
                DragState::ResizingCrop {
                    handle,
                    orig,
                    current,
                    snap_guides,
                } => {
                    let (pt, guides) = self.snap_resize(*handle, img_pt, snap_active, snap_thresh);
                    *current =
                        handle.apply_drag(*orig, pt, self.base_frame.width, self.base_frame.height);
                    *snap_guides = guides;
                }
                DragState::MovingCrop {
                    start,
                    orig,
                    current,
                } => {
                    let dx = img_pt.x - start.x;
                    let dy = img_pt.y - start.y;
                    let max_x = (self.base_frame.width as f32 - orig.w).max(0.0);
                    let max_y = (self.base_frame.height as f32 - orig.h).max(0.0);
                    *current = Rect::new(
                        (orig.x + dx).clamp(0.0, max_x),
                        (orig.y + dy).clamp(0.0, max_y),
                        orig.w,
                        orig.h,
                    );
                }
                DragState::MovingAnnotation {
                    id,
                    start,
                    current_dx,
                    current_dy,
                } => {
                    if let Some(ann) = self.doc.annotations.iter().find(|a| a.id == *id) {
                        let b = ann.bounds();
                        *current_dx = (img_pt.x - start.x)
                            .clamp((area.x - b.x).min(0.0), (area.right() - b.right()).max(0.0));
                        *current_dy = (img_pt.y - start.y).clamp(
                            (area.y - b.y).min(0.0),
                            (area.bottom() - b.bottom()).max(0.0),
                        );
                    } else {
                        *current_dx = img_pt.x - start.x;
                        *current_dy = img_pt.y - start.y;
                    }
                }
                DragState::DrawingFreehand { points } => {
                    if points.last().is_none_or(|p| p.distance_to(img_pt) >= 2.0) {
                        points.push(img_pt);
                    }
                }
            }
            return Some(canvas::Action::request_redraw().and_capture());
        }
        None
    }

    fn snap_resize(
        &self,
        handle: ResizeHandle,
        img_pt: Point,
        snap_active: bool,
        snap_thresh: f32,
    ) -> (Point, (Option<f32>, Option<f32>)) {
        if snap_active {
            let snap_x_edge = matches!(
                handle,
                ResizeHandle::Left
                    | ResizeHandle::TopLeft
                    | ResizeHandle::BottomLeft
                    | ResizeHandle::Right
                    | ResizeHandle::TopRight
                    | ResizeHandle::BottomRight
            );
            let snap_y_edge = matches!(
                handle,
                ResizeHandle::Top
                    | ResizeHandle::TopLeft
                    | ResizeHandle::TopRight
                    | ResizeHandle::Bottom
                    | ResizeHandle::BottomLeft
                    | ResizeHandle::BottomRight
            );
            let sx = snap_x_edge
                .then(|| self.snap_map.snap_x(img_pt.x, snap_thresh))
                .flatten();
            let sy = snap_y_edge
                .then(|| self.snap_map.snap_y(img_pt.y, snap_thresh))
                .flatten();
            (
                Point::new(sx.unwrap_or(img_pt.x), sy.unwrap_or(img_pt.y)),
                (sx, sy),
            )
        } else {
            (img_pt, (None, None))
        }
    }

    pub(super) fn on_right_press(
        &self,
        state: &mut CanvasState,
    ) -> Option<canvas::Action<Message>> {
        if state.drag.take().is_some() {
            return Some(canvas::Action::publish(Message::ShowBars).and_capture());
        }
        if self.selected_annotation.is_some() {
            return Some(canvas::Action::publish(Message::SelectAnnotation(None)).and_capture());
        }
        if self.doc.crop.is_some() {
            if self.active_tool != ToolKind::Select {
                return Some(
                    canvas::Action::publish(Message::SelectTool(ToolKind::Select)).and_capture(),
                );
            }
            return Some(canvas::Action::publish(Message::SetCrop(None)).and_capture());
        }
        None
    }

    pub(super) fn on_left_press(
        &self,
        state: &mut CanvasState,
        tf: ViewportTransform,
        cursor_pos: IcedPoint,
        img_pt: Point,
    ) -> Option<canvas::Action<Message>> {
        if self.pending_text_pos.is_some() {
            return None;
        }
        if self.color_mode {
            let px = (img_pt.x.floor() as u32).min(self.base_frame.width.saturating_sub(1));
            let py = (img_pt.y.floor() as u32).min(self.base_frame.height.saturating_sub(1));
            if let Some(rgba) = self.base_frame.pixel_at(px, py) {
                let hex = ColorRgba::rgb(rgba[0], rgba[1], rgba[2]).to_hex();
                return Some(canvas::Action::publish(Message::CopyHexValue(hex)).and_capture());
            }
            return None;
        }
        let Some(crop) = self.doc.crop else {
            self.refresh_hover_cache(state, img_pt);
            let snap_candidate = self
                .hovered_box_from_slice(state, &state.cached_hover_boxes)
                .map(|(_, _, b)| b.rect);
            state.drag = Some(DragState::SelectingCrop {
                start: img_pt,
                current: img_pt,
                snap_candidate,
                snap_guides: (None, None),
            });
            return Some(canvas::Action::request_redraw().and_capture());
        };

        if let Some(handle) = hit_test_handle(tf, crop, cursor_pos)
            && self.active_tool == ToolKind::Select
        {
            state.drag = Some(DragState::ResizingCrop {
                handle,
                orig: crop,
                current: crop,
                snap_guides: (None, None),
            });
            return Some(canvas::Action::request_redraw().and_capture());
        }

        match self.active_tool {
            ToolKind::Callout | ToolKind::Text | ToolKind::Freehand if !crop.contains(img_pt) => {
                None
            }
            ToolKind::Select => {
                if let Some(id) = self.doc.hit_test_topmost(img_pt, 6.0 / tf.scale) {
                    state.drag = Some(DragState::MovingAnnotation {
                        id,
                        start: img_pt,
                        current_dx: 0.0,
                        current_dy: 0.0,
                    });
                    return Some(
                        canvas::Action::publish(Message::SelectAnnotation(Some(id))).and_capture(),
                    );
                }
                if crop.contains(img_pt) {
                    state.drag = Some(DragState::MovingCrop {
                        start: img_pt,
                        orig: crop,
                        current: crop,
                    });
                    return Some(
                        canvas::Action::publish(Message::SelectAnnotation(None)).and_capture(),
                    );
                }
                state.drag = Some(DragState::SelectingCrop {
                    start: img_pt,
                    current: img_pt,
                    snap_candidate: None,
                    snap_guides: (None, None),
                });
                Some(canvas::Action::publish(Message::SelectAnnotation(None)).and_capture())
            }
            ToolKind::Callout => {
                let number = self.doc.next_callout_number();
                let kind = AnnotationKind::Callout {
                    center: img_pt,
                    number,
                };
                Some(canvas::Action::publish(Message::AddAnnotation(kind)).and_capture())
            }
            ToolKind::Text => {
                Some(canvas::Action::publish(Message::BeginTextInput(img_pt)).and_capture())
            }
            ToolKind::Freehand => {
                state.drag = Some(DragState::DrawingFreehand {
                    points: vec![img_pt],
                });
                Some(canvas::Action::request_redraw().and_capture())
            }
            ToolKind::Arrow
            | ToolKind::Rect
            | ToolKind::Highlight
            | ToolKind::Pixelate
            | ToolKind::Blur
            | ToolKind::Censor => {
                if !crop.expand(EDGE_REACH / tf.scale).contains(img_pt) {
                    return None;
                }
                let start = clamp_into(img_pt, crop);
                state.drag = Some(DragState::DrawingShape {
                    start,
                    current: start,
                });
                Some(canvas::Action::request_redraw().and_capture())
            }
        }
    }

    pub(super) fn on_left_release(
        &self,
        state: &mut CanvasState,
    ) -> Option<canvas::Action<Message>> {
        let drag = state.drag.take()?;
        match drag {
            DragState::SelectingCrop {
                start,
                current,
                snap_candidate,
                ..
            } => {
                if start.distance_to(current) < 5.0
                    && let Some(box_rect) = snap_candidate
                {
                    return Some(
                        canvas::Action::publish(Message::SetCrop(Some(box_rect))).and_capture(),
                    );
                }
                let rect = Rect::from_points(start, current)
                    .clamp_to(self.base_frame.width, self.base_frame.height);
                if rect.w >= 4.0 && rect.h >= 4.0 {
                    return Some(
                        canvas::Action::publish(Message::SetCrop(Some(rect))).and_capture(),
                    );
                }
                return Some(canvas::Action::publish(Message::ShowBars).and_capture());
            }
            DragState::ResizingCrop { current, .. } | DragState::MovingCrop { current, .. } => {
                if current.w < 4.0 || current.h < 4.0 {
                    return Some(canvas::Action::publish(Message::ShowBars).and_capture());
                }
                return Some(
                    canvas::Action::publish(Message::SetCrop(Some(current))).and_capture(),
                );
            }
            DragState::MovingAnnotation {
                id,
                current_dx,
                current_dy,
                ..
            } => {
                if current_dx.abs() > 0.5 || current_dy.abs() > 0.5 {
                    return Some(
                        canvas::Action::publish(Message::TranslateAnnotation {
                            id,
                            dx: current_dx,
                            dy: current_dy,
                        })
                        .and_capture(),
                    );
                }
                return Some(canvas::Action::publish(Message::ShowBars).and_capture());
            }
            DragState::DrawingShape { start, current } => {
                if start.distance_to(current) < 4.0 {
                    return Some(canvas::Action::publish(Message::ShowBars).and_capture());
                }
                let Some(kind) = self.dragged_shape(start, current) else {
                    return Some(canvas::Action::publish(Message::ShowBars).and_capture());
                };
                return Some(canvas::Action::publish(Message::AddAnnotation(kind)).and_capture());
            }
            DragState::DrawingFreehand { points } => {
                if !points.is_empty() {
                    return Some(
                        canvas::Action::publish(Message::AddAnnotation(AnnotationKind::Freehand {
                            points,
                        }))
                        .and_capture(),
                    );
                }
            }
        }
        Some(canvas::Action::publish(Message::ShowBars).and_capture())
    }

    pub(super) fn drag_needs_room(&self, drag: Option<&DragState>, size: Size) -> bool {
        match drag {
            None => false,
            Some(
                DragState::SelectingCrop { .. }
                | DragState::ResizingCrop { .. }
                | DragState::MovingCrop { .. },
            ) => true,
            Some(_) => self.doc.crop.is_some_and(|crop| {
                bars::place(size, on_screen(size, self.base_frame, crop)).covers()
            }),
        }
    }
}
