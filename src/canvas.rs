use crate::app::Message;
use crate::bars;
use crate::theme;
use draw::{
    draw_canvas_annotation, draw_crop_chrome, draw_loupe, draw_privacy_preview, draw_shapes,
    fill_dim_around,
};
use iced::font::Font;
use iced::keyboard::{self, Key};
use iced::mouse;
use iced::widget::canvas::{self, Event, Frame, Geometry, Path, Stroke, Text};
use iced::{Color, Point as IcedPoint, Rectangle, Renderer, Size, Theme};
use reticle_core::annotations::{AnnotationKind, Document, ToolKind, hiding_strength};
use reticle_core::detect::{DetectedBox, SnapMap};
use reticle_core::shapes::annotation_shapes;
use reticle_core::{ColorRgba, Point, Rect, RgbaFrame};
use std::sync::Arc;

mod draw;
#[cfg(test)]
mod tests;

const HANDLE_HIT_PX: f32 = 10.0;
const EDGE_REACH: f32 = 12.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResizeHandle {
    TopLeft,
    Top,
    TopRight,
    Right,
    BottomRight,
    Bottom,
    BottomLeft,
    Left,
}

impl ResizeHandle {
    const ALL: [Self; 8] = [
        Self::TopLeft,
        Self::Top,
        Self::TopRight,
        Self::Right,
        Self::BottomRight,
        Self::Bottom,
        Self::BottomLeft,
        Self::Left,
    ];

    fn position(self, r: Rect) -> Point {
        let cx = r.x + r.w * 0.5;
        let cy = r.y + r.h * 0.5;
        match self {
            Self::TopLeft => Point::new(r.x, r.y),
            Self::Top => Point::new(cx, r.y),
            Self::TopRight => Point::new(r.right(), r.y),
            Self::Right => Point::new(r.right(), cy),
            Self::BottomRight => Point::new(r.right(), r.bottom()),
            Self::Bottom => Point::new(cx, r.bottom()),
            Self::BottomLeft => Point::new(r.x, r.bottom()),
            Self::Left => Point::new(r.x, cy),
        }
    }

    fn apply_drag(self, orig: Rect, p: Point, max_w: u32, max_h: u32) -> Rect {
        let x0 = orig.x;
        let y0 = orig.y;
        let x1 = orig.right();
        let y1 = orig.bottom();
        let (nx0, ny0, nx1, ny1) = match self {
            Self::TopLeft => (p.x, p.y, x1, y1),
            Self::Top => (x0, p.y, x1, y1),
            Self::TopRight => (x0, p.y, p.x, y1),
            Self::Right => (x0, y0, p.x, y1),
            Self::BottomRight => (x0, y0, p.x, p.y),
            Self::Bottom => (x0, y0, x1, p.y),
            Self::BottomLeft => (p.x, y0, x1, p.y),
            Self::Left => (p.x, y0, x1, y1),
        };
        Rect::from_points(Point::new(nx0, ny0), Point::new(nx1, ny1)).clamp_to(max_w, max_h)
    }

    fn cursor_icon(self) -> mouse::Interaction {
        match self {
            Self::TopLeft | Self::BottomRight => mouse::Interaction::ResizingDiagonallyDown,
            Self::TopRight | Self::BottomLeft => mouse::Interaction::ResizingDiagonallyUp,
            Self::Top | Self::Bottom => mouse::Interaction::ResizingVertically,
            Self::Left | Self::Right => mouse::Interaction::ResizingHorizontally,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct ViewportTransform {
    offset_x: f32,
    offset_y: f32,
    scale: f32,
    img_w: f32,
    img_h: f32,
}

impl ViewportTransform {
    fn fit(bounds: Size, img_w: u32, img_h: u32) -> Self {
        let iw = img_w.max(1) as f32;
        let ih = img_h.max(1) as f32;
        let sx = bounds.width / iw;
        let sy = bounds.height / ih;
        let scale = sx.min(sy).max(0.0001);
        let draw_w = iw * scale;
        let draw_h = ih * scale;
        Self {
            offset_x: (bounds.width - draw_w) * 0.5,
            offset_y: (bounds.height - draw_h) * 0.5,
            scale,
            img_w: iw,
            img_h: ih,
        }
    }

    fn img_rect_on_screen(self) -> Rectangle {
        Rectangle {
            x: self.offset_x,
            y: self.offset_y,
            width: self.img_w * self.scale,
            height: self.img_h * self.scale,
        }
    }

    fn to_screen(self, p: Point) -> IcedPoint {
        IcedPoint::new(
            self.offset_x + p.x * self.scale,
            self.offset_y + p.y * self.scale,
        )
    }

    fn to_screen_rect(self, r: Rect) -> Rectangle {
        let rn = r.normalized();
        Rectangle {
            x: self.offset_x + rn.x * self.scale,
            y: self.offset_y + rn.y * self.scale,
            width: rn.w * self.scale,
            height: rn.h * self.scale,
        }
    }

    fn to_image(self, p: IcedPoint) -> Point {
        Point::new(
            ((p.x - self.offset_x) / self.scale).clamp(0.0, self.img_w),
            ((p.y - self.offset_y) / self.scale).clamp(0.0, self.img_h),
        )
    }
}

pub fn on_screen(size: Size, frame: &RgbaFrame, crop: Rect) -> Rectangle {
    ViewportTransform::fit(size, frame.width, frame.height).to_screen_rect(crop)
}

#[derive(Debug, Clone)]
pub enum DragState {
    SelectingCrop {
        start: Point,
        current: Point,
        snap_candidate: Option<Rect>,
        snap_guides: (Option<f32>, Option<f32>),
    },
    ResizingCrop {
        handle: ResizeHandle,
        orig: Rect,
        current: Rect,
        snap_guides: (Option<f32>, Option<f32>),
    },
    MovingCrop {
        start: Point,
        orig: Rect,
        current: Rect,
    },
    MovingAnnotation {
        id: u64,
        start: Point,
        current_dx: f32,
        current_dy: f32,
    },
    DrawingShape {
        start: Point,
        current: Point,
    },
    DrawingFreehand {
        points: Vec<Point>,
    },
}

#[derive(Default)]
pub struct CanvasState {
    drag: Option<DragState>,
    last_hover_img: Option<Point>,
    shift_down: bool,
    alt_down: bool,
    hover_depth: usize,
    last_hover_box: Option<Rect>,
    cached_hover_cell: Option<(i32, i32)>,
    cached_snap_ready: bool,
    cached_hover_boxes: Vec<DetectedBox>,
    last_reported_hover_box: Option<Rect>,
}

pub struct ReticleCanvas<'a> {
    pub base_frame: &'a Arc<RgbaFrame>,
    pub snap_map: &'a SnapMap,
    pub snap_enabled: bool,
    pub doc: &'a Document,
    pub active_tool: ToolKind,
    pub active_color: ColorRgba,
    pub stroke_width: f32,
    pub selected_annotation: Option<u64>,
    pub pending_text_pos: Option<Point>,
    pub beautify: bool,
    pub frame_radius: f32,
    pub hover_box_anim: Option<Rect>,
    pub bars_hidden: bool,
}

impl ReticleCanvas<'_> {
    fn dragged_shape(&self, start: Point, current: Point) -> Option<AnnotationKind> {
        let area = Rect::from_points(start, current)
            .clamp_to(self.base_frame.width, self.base_frame.height);
        let is_line = matches!(self.active_tool, ToolKind::Arrow | ToolKind::Highlight);
        if !is_line && (area.w < 1.0 || area.h < 1.0) {
            return None;
        }
        Some(match self.active_tool {
            ToolKind::Arrow => AnnotationKind::Arrow {
                start,
                end: current,
            },
            ToolKind::Rect => AnnotationKind::Rect {
                rect: Rect::from_points(start, current),
            },
            ToolKind::Highlight => AnnotationKind::Highlight {
                start,
                end: current,
            },
            ToolKind::Pixelate => AnnotationKind::Pixelate {
                rect: area,
                block_size: hiding_strength(area, self.stroke_width),
            },
            ToolKind::Blur => AnnotationKind::Blur {
                rect: area,
                radius: hiding_strength(area, self.stroke_width),
            },
            ToolKind::Censor => AnnotationKind::Censor { rect: area },
            _ => return None,
        })
    }

    fn draw_active_preview(
        &self,
        frame: &mut Frame,
        tf: ViewportTransform,
        drag: Option<&DragState>,
    ) {
        let kind = match drag {
            Some(DragState::DrawingShape { start, current }) => {
                self.dragged_shape(*start, *current)
            }
            Some(DragState::DrawingFreehand { points }) if points.len() >= 2 => {
                Some(AnnotationKind::Freehand {
                    points: points.clone(),
                })
            }
            _ => None,
        };
        match kind {
            Some(
                AnnotationKind::Pixelate { rect, .. }
                | AnnotationKind::Blur { rect, .. }
                | AnnotationKind::Censor { rect },
            ) => draw_privacy_preview(frame, tf, rect, self.active_tool),
            Some(kind) => draw_shapes(
                frame,
                tf,
                &annotation_shapes(&kind, self.active_color, self.stroke_width),
                0.0,
                0.0,
            ),
            None => {}
        }
    }

    fn refresh_hover_cache(&self, state: &mut CanvasState, img_pt: Point) {
        if !self.snap_enabled || state.alt_down {
            state.cached_hover_boxes.clear();
            state.cached_hover_cell = None;
            state.last_hover_box = None;
            return;
        }
        let cell = ((img_pt.x as i32) / 2, (img_pt.y as i32) / 2);
        let ready = self.snap_map.has_data();
        if state.cached_hover_cell != Some(cell) || state.cached_snap_ready != ready {
            state.cached_hover_boxes = self.snap_map.boxes_at(img_pt);
            state.cached_hover_cell = Some(cell);
            state.cached_snap_ready = ready;
        }
        if let Some(prev) = state.last_hover_box
            && !prev.contains(img_pt)
        {
            state.hover_depth = 0;
        }
        self.pick_hover_box(state);
    }

    fn pick_hover_box(&self, state: &mut CanvasState) {
        let last = state.cached_hover_boxes.len().saturating_sub(1);
        let picked = state
            .cached_hover_boxes
            .get_mut(state.hover_depth.min(last));
        state.last_hover_box = picked.map(|found| {
            found.fit_to(self.base_frame);
            found.rect
        });
    }

    fn hovered_box_from_slice<'b>(
        &self,
        state: &CanvasState,
        boxes: &'b [DetectedBox],
    ) -> Option<(usize, usize, &'b DetectedBox)> {
        if !self.snap_enabled || state.alt_down || boxes.is_empty() {
            return None;
        }
        let idx = state.hover_depth.min(boxes.len() - 1);
        Some((idx, boxes.len(), &boxes[idx]))
    }

    fn sync_hover_report(&self, state: &mut CanvasState) -> Option<canvas::Action<Message>> {
        let current = self
            .hovered_box_from_slice(state, &state.cached_hover_boxes)
            .map(|(_, _, b)| b.rect);
        if current != state.last_reported_hover_box {
            state.last_reported_hover_box = current;
            Some(canvas::Action::publish(Message::HoverBoxChanged(current)))
        } else {
            None
        }
    }

    fn track_modifiers(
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

    fn copy_hovered_color(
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

    fn on_wheel(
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

    fn on_cursor_moved(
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

    fn on_right_press(&self, state: &mut CanvasState) -> Option<canvas::Action<Message>> {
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

    fn on_left_press(
        &self,
        state: &mut CanvasState,
        tf: ViewportTransform,
        cursor_pos: IcedPoint,
        img_pt: Point,
    ) -> Option<canvas::Action<Message>> {
        if self.pending_text_pos.is_some() {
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

    fn on_left_release(&self, state: &mut CanvasState) -> Option<canvas::Action<Message>> {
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

    fn drag_needs_room(&self, drag: Option<&DragState>, size: Size) -> bool {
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

impl canvas::Program<Message> for ReticleCanvas<'_> {
    type State = CanvasState;

    fn update(
        &self,
        state: &mut Self::State,
        event: &Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<canvas::Action<Message>> {
        if let Some(action) = self
            .track_modifiers(state, event)
            .or_else(|| self.copy_hovered_color(state, event))
        {
            return Some(action);
        }
        if let Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) = event {
            return self.on_left_release(state);
        }

        let tf =
            ViewportTransform::fit(bounds.size(), self.base_frame.width, self.base_frame.height);
        let dragging =
            state.drag.is_some() && matches!(event, Event::Mouse(mouse::Event::CursorMoved { .. }));
        let cursor_pos = if dragging {
            cursor.land().position_from(bounds.position())?
        } else {
            cursor.position_in(bounds)?
        };
        let img_pt = tf.to_image(cursor_pos);
        let Event::Mouse(event) = event else {
            return None;
        };
        match event {
            mouse::Event::WheelScrolled { delta } => self.on_wheel(state, delta, img_pt),
            mouse::Event::CursorMoved { .. } => {
                let action = self.on_cursor_moved(state, img_pt, 8.0 / tf.scale);
                if !self.bars_hidden && self.drag_needs_room(state.drag.as_ref(), bounds.size()) {
                    return Some(canvas::Action::publish(Message::HideBars).and_capture());
                }
                action
            }
            mouse::Event::ButtonPressed(mouse::Button::Right) => self.on_right_press(state),
            mouse::Event::ButtonPressed(mouse::Button::Left) => {
                self.on_left_press(state, tf, cursor_pos, img_pt)
            }
            _ => None,
        }
    }

    fn draw(
        &self,
        state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        // Pure vector + text overlay: screenshot image sits in a separate layer underneath
        // because Iced renders `layer.images` on top of `layer.primitives` within one layer.
        let mut frame = Frame::new(renderer, bounds.size());
        let tf =
            ViewportTransform::fit(bounds.size(), self.base_frame.width, self.base_frame.height);
        let full_img = tf.img_rect_on_screen();

        let preview_crop = match &state.drag {
            Some(DragState::SelectingCrop { start, current, .. }) => Some(
                Rect::from_points(*start, *current)
                    .clamp_to(self.base_frame.width, self.base_frame.height),
            ),
            Some(DragState::ResizingCrop { current, .. })
            | Some(DragState::MovingCrop { current, .. }) => Some(*current),
            _ => self.doc.crop,
        }
        .map(Rect::to_whole_pixels);

        let dim = Color::from_rgba8(0, 0, 0, 0.56);
        if let Some(crop) = preview_crop {
            let sr = tf.to_screen_rect(crop);
            fill_dim_around(&mut frame, full_img, sr, dim);

            let drag_offset = match &state.drag {
                Some(DragState::MovingAnnotation {
                    id,
                    current_dx,
                    current_dy,
                    ..
                }) => Some((*id, *current_dx, *current_dy)),
                _ => None,
            };

            frame.with_clip(sr, |f| {
                for ann in &self.doc.annotations {
                    let (dx, dy) = match drag_offset {
                        Some((id, dx, dy)) if id == ann.id => (dx, dy),
                        _ => (0.0, 0.0),
                    };
                    draw_canvas_annotation(
                        f,
                        tf,
                        ann,
                        dx,
                        dy,
                        self.selected_annotation == Some(ann.id),
                    );
                }
                self.draw_active_preview(f, tf, state.drag.as_ref());
            });

            let is_dragging_crop = matches!(
                state.drag,
                Some(
                    DragState::SelectingCrop { .. }
                        | DragState::ResizingCrop { .. }
                        | DragState::MovingCrop { .. }
                )
            );
            let (top_clearance, bottom_clearance) = if self.bars_hidden {
                (bars::MARGIN, bars::MARGIN)
            } else if let Some(crop) = self.doc.crop {
                bars::place(
                    bounds.size(),
                    on_screen(bounds.size(), self.base_frame, crop),
                )
                .edge_heights()
            } else {
                (bars::MARGIN, bars::edge_height(1))
            };
            draw_crop_chrome(
                &mut frame,
                bounds.size(),
                tf,
                crop,
                self.active_tool == ToolKind::Select,
                is_dragging_crop,
                self.beautify,
                self.frame_radius,
                (top_clearance, bottom_clearance),
            );

            // Magnetic snap guide hairlines when an edge is snapped during drag/resize.
            let active_guides = match &state.drag {
                Some(
                    DragState::SelectingCrop { snap_guides, .. }
                    | DragState::ResizingCrop { snap_guides, .. },
                ) => Some(*snap_guides),
                _ => None,
            };
            if let Some((gx, gy)) = active_guides {
                let guide_stroke = Stroke::default()
                    .with_color(Color::from_rgba8(0xE4, 0xE4, 0xE7, 0.45))
                    .with_width(1.0);
                if let Some(x) = gx {
                    let sx = tf.to_screen(Point::new(x, 0.0)).x;
                    frame.stroke(
                        &Path::line(
                            IcedPoint::new(sx, full_img.y),
                            IcedPoint::new(sx, full_img.y + full_img.height),
                        ),
                        guide_stroke,
                    );
                }
                if let Some(y) = gy {
                    let sy = tf.to_screen(Point::new(0.0, y)).y;
                    frame.stroke(
                        &Path::line(
                            IcedPoint::new(full_img.x, sy),
                            IcedPoint::new(full_img.x + full_img.width, sy),
                        ),
                        guide_stroke,
                    );
                }
            }
        } else if let Some(hover) = state.last_hover_img
            && self.snap_enabled
            && !state.alt_down
            && let Some((idx, total, mut cand)) = {
                if state.cached_snap_ready == self.snap_map.has_data() {
                    self.hovered_box_from_slice(state, &state.cached_hover_boxes)
                        .map(|(i, t, b)| (i, t, b.clone()))
                } else {
                    let fresh = self.snap_map.boxes_at(hover);
                    self.hovered_box_from_slice(state, &fresh)
                        .map(|(i, t, b)| (i, t, b.clone()))
                }
            }
        {
            cand.fit_to(self.base_frame);
            let draw_rect = self.hover_box_anim.unwrap_or(cand.rect);
            let sr = tf.to_screen_rect(draw_rect);
            fill_dim_around(&mut frame, full_img, sr, Color::from_rgba8(0, 0, 0, 0.44));
            frame.stroke_rectangle(
                IcedPoint::new(sr.x, sr.y),
                Size::new(sr.width, sr.height),
                Stroke::default()
                    .with_color(Color::from_rgba8(0, 0, 0, 0.55))
                    .with_width(3.0),
            );
            frame.stroke_rectangle(
                IcedPoint::new(sr.x, sr.y),
                Size::new(sr.width, sr.height),
                Stroke::default()
                    .with_color(Color::from_rgba8(0xE4, 0xE4, 0xE7, 0.92))
                    .with_width(1.4),
            );

            let target = cand.rect.to_whole_pixels();
            let dims = format!("{} × {}", target.w as u32, target.h as u32);
            let label = match (&cand.label, total > 1) {
                (Some(name), true) => format!("{dims} · {name} · {}/{total}", idx + 1),
                (Some(name), false) => format!("{dims} · {name}"),
                (None, true) => format!("{dims} · {}/{total}", idx + 1),
                (None, false) => dims,
            };
            let pill_w = (label.chars().count() as f32 * 6.8 + 16.0).max(62.0);
            let pill_h = 22.0;
            let pill_x = sr.x.clamp(8.0, (bounds.width - pill_w - 8.0).max(8.0));
            let pill_y = if sr.y >= 34.0 {
                sr.y - pill_h - 8.0
            } else {
                sr.y + 8.0
            };
            let pill = Path::rounded_rectangle(
                IcedPoint::new(pill_x, pill_y),
                Size::new(pill_w, pill_h),
                6.0.into(),
            );
            frame.fill(&pill, Color::from_rgba8(0x12, 0x12, 0x15, 0.94));
            frame.stroke(
                &pill,
                Stroke::default().with_color(theme::BORDER).with_width(1.0),
            );
            frame.fill_text(Text {
                content: label,
                position: IcedPoint::new(pill_x + 8.0, pill_y + 5.0),
                color: theme::TEXT,
                size: 11.0.into(),
                font: Font::MONOSPACE,
                ..Text::default()
            });
        } else {
            frame.fill_rectangle(
                IcedPoint::new(full_img.x, full_img.y),
                Size::new(full_img.width, full_img.height),
                Color::from_rgba8(0, 0, 0, 0.34),
            );
        }

        let show_loupe = preview_crop.is_none()
            || matches!(
                state.drag,
                Some(DragState::SelectingCrop { .. } | DragState::ResizingCrop { .. })
            );
        if show_loupe && let Some(hover) = state.last_hover_img {
            draw_loupe(&mut frame, bounds.size(), tf, self.base_frame, hover);
        }

        if let Some(pos) = self.pending_text_pos {
            let sp = tf.to_screen(pos);
            let dot = Path::circle(sp, 5.0);
            frame.fill(&dot, theme::to_iced_color(self.active_color));
            frame.stroke(
                &dot,
                Stroke::default().with_color(Color::WHITE).with_width(1.5),
            );
        }

        vec![frame.into_geometry()]
    }

    fn mouse_interaction(
        &self,
        state: &Self::State,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        if let Some(drag) = &state.drag {
            return match drag {
                DragState::ResizingCrop { handle, .. } => handle.cursor_icon(),
                DragState::MovingCrop { .. } | DragState::MovingAnnotation { .. } => {
                    mouse::Interaction::Grabbing
                }
                _ => mouse::Interaction::Crosshair,
            };
        }
        let Some(cursor_pos) = cursor.position_in(bounds) else {
            return mouse::Interaction::default();
        };
        let tf =
            ViewportTransform::fit(bounds.size(), self.base_frame.width, self.base_frame.height);
        if let Some(crop) = self.doc.crop
            && self.active_tool == ToolKind::Select
        {
            if let Some(handle) = hit_test_handle(tf, crop, cursor_pos) {
                return handle.cursor_icon();
            }
            let img_pt = tf.to_image(cursor_pos);
            if self.doc.hit_test_topmost(img_pt, 6.0 / tf.scale).is_some() || crop.contains(img_pt)
            {
                return mouse::Interaction::Grab;
            }
        }
        if let Some(crop) = self.doc.crop
            && self.active_tool != ToolKind::Select
            && !crop
                .expand(EDGE_REACH / tf.scale)
                .contains(tf.to_image(cursor_pos))
        {
            return mouse::Interaction::default();
        }
        match self.active_tool {
            ToolKind::Text => mouse::Interaction::Text,
            _ => mouse::Interaction::Crosshair,
        }
    }
}

fn hit_test_handle(tf: ViewportTransform, crop: Rect, cursor: IcedPoint) -> Option<ResizeHandle> {
    for handle in ResizeHandle::ALL {
        let hp = tf.to_screen(handle.position(crop));
        let dx = cursor.x - hp.x;
        let dy = cursor.y - hp.y;
        if (dx * dx + dy * dy).sqrt() <= HANDLE_HIT_PX {
            return Some(handle);
        }
    }
    None
}

fn clamp_point(p: Point, max_w: u32, max_h: u32) -> Point {
    Point::new(p.x.clamp(0.0, max_w as f32), p.y.clamp(0.0, max_h as f32))
}

fn clamp_into(p: Point, area: Rect) -> Point {
    Point::new(
        p.x.clamp(area.x, area.right()),
        p.y.clamp(area.y, area.bottom()),
    )
}

fn constrain_square(start: Point, current: Point) -> Point {
    let dx = current.x - start.x;
    let dy = current.y - start.y;
    let side = dx.abs().max(dy.abs());
    let sx = if dx < 0.0 { -1.0 } else { 1.0 };
    let sy = if dy < 0.0 { -1.0 } else { 1.0 };
    Point::new(start.x + side * sx, start.y + side * sy)
}

fn constrain_angle_45(start: Point, current: Point) -> Point {
    let dx = current.x - start.x;
    let dy = current.y - start.y;
    let len = (dx * dx + dy * dy).sqrt();
    if len < 1e-4 {
        return current;
    }
    let step = std::f32::consts::FRAC_PI_4;
    let snapped = (dy.atan2(dx) / step).round() * step;
    Point::new(start.x + len * snapped.cos(), start.y + len * snapped.sin())
}
