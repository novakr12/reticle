use crate::shapes::text_pill_rect;
use crate::{ColorRgba, Point, Rect};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolKind {
    Select,
    Arrow,
    Rect,
    Highlight,
    Pixelate,
    Blur,
    Callout,
    Freehand,
    Text,
    Censor,
}

impl ToolKind {
    pub const ALL: [Self; 10] = [
        Self::Select,
        Self::Arrow,
        Self::Rect,
        Self::Highlight,
        Self::Pixelate,
        Self::Blur,
        Self::Callout,
        Self::Freehand,
        Self::Text,
        Self::Censor,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Select => "Select",
            Self::Arrow => "Arrow",
            Self::Rect => "Rect",
            Self::Highlight => "Highlight",
            Self::Pixelate => "Pixelate",
            Self::Blur => "Blur",
            Self::Callout => "Step",
            Self::Freehand => "Pen",
            Self::Text => "Text",
            Self::Censor => "Censor",
        }
    }

    pub fn shortcut_hint(self) -> &'static str {
        match self {
            Self::Select => "V",
            Self::Arrow => "A",
            Self::Rect => "R",
            Self::Highlight => "H",
            Self::Pixelate => "P",
            Self::Blur => "B",
            Self::Callout => "N",
            Self::Freehand => "F",
            Self::Text => "T",
            Self::Censor => "C",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum AnnotationKind {
    Arrow {
        start: Point,
        end: Point,
    },
    Rect {
        rect: Rect,
    },
    Highlight {
        start: Point,
        end: Point,
    },
    Pixelate {
        rect: Rect,
        block_size: u32,
    },
    Blur {
        rect: Rect,
        radius: u32,
    },
    Callout {
        center: Point,
        number: u32,
    },
    Freehand {
        points: Vec<Point>,
    },
    Text {
        pos: Point,
        content: String,
        font_size: f32,
    },
    Censor {
        rect: Rect,
    },
}

impl AnnotationKind {
    // True for redaction tools that obscure underlying pixels before vector shapes are drawn on top.
    pub fn hides_pixels(&self) -> bool {
        matches!(
            self,
            Self::Pixelate { .. } | Self::Blur { .. } | Self::Censor { .. }
        )
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Annotation {
    pub id: u64,
    pub color: ColorRgba,
    pub stroke: f32,
    pub kind: AnnotationKind,
}

impl Annotation {
    pub fn bounds(&self) -> Rect {
        let pad = self.stroke.max(4.0);
        match &self.kind {
            AnnotationKind::Arrow { start, end } => {
                Rect::from_points(*start, *end).expand(pad + 8.0)
            }
            AnnotationKind::Rect { rect } => rect.normalized().expand(pad),
            AnnotationKind::Highlight { start, end } => {
                Rect::from_points(*start, *end).expand((self.stroke * 2.5).max(10.0))
            }
            AnnotationKind::Pixelate { rect, .. }
            | AnnotationKind::Blur { rect, .. }
            | AnnotationKind::Censor { rect } => rect.normalized(),
            AnnotationKind::Callout { center, .. } => {
                let r = (self.stroke * 2.4 + 10.0).max(15.0);
                Rect::new(center.x - r, center.y - r, r * 2.0, r * 2.0)
            }
            AnnotationKind::Freehand { points } => {
                let Some(first) = points.first() else {
                    return Rect::default();
                };
                let (mut min_x, mut min_y) = (first.x, first.y);
                let (mut max_x, mut max_y) = (first.x, first.y);
                for p in points.iter().skip(1) {
                    min_x = min_x.min(p.x);
                    min_y = min_y.min(p.y);
                    max_x = max_x.max(p.x);
                    max_y = max_y.max(p.y);
                }
                Rect::new(min_x, min_y, max_x - min_x, max_y - min_y).expand(pad)
            }
            AnnotationKind::Text {
                pos,
                content,
                font_size,
            } => text_pill_rect(*pos, content, *font_size),
        }
    }

    pub fn hit_test(&self, p: Point, tolerance: f32) -> bool {
        let tol = tolerance.max(self.stroke * 0.75);
        match &self.kind {
            AnnotationKind::Arrow { start, end } => {
                point_to_segment_dist(p, *start, *end) <= tol + 6.0
            }
            AnnotationKind::Highlight { start, end } => {
                point_to_segment_dist(p, *start, *end) <= (self.stroke * 2.2).max(10.0)
            }
            AnnotationKind::Rect { rect } => {
                let r = rect.normalized();
                let outer = r.expand(tol + 2.0);
                let inner = Rect::new(
                    r.x + tol + 2.0,
                    r.y + tol + 2.0,
                    (r.w - (tol + 2.0) * 2.0).max(0.0),
                    (r.h - (tol + 2.0) * 2.0).max(0.0),
                );
                outer.contains(p) && !inner.contains(p)
            }
            AnnotationKind::Pixelate { rect, .. }
            | AnnotationKind::Blur { rect, .. }
            | AnnotationKind::Censor { rect } => rect.normalized().expand(2.0).contains(p),
            AnnotationKind::Callout { center, .. } => {
                let r = (self.stroke * 2.4 + 10.0).max(15.0) + 4.0;
                p.distance_to(*center) <= r
            }
            AnnotationKind::Freehand { points } => {
                if points.len() == 1 {
                    return p.distance_to(points[0]) <= tol + 4.0;
                }
                points
                    .windows(2)
                    .any(|seg| point_to_segment_dist(p, seg[0], seg[1]) <= tol + 4.0)
            }
            AnnotationKind::Text { .. } => self.bounds().expand(4.0).contains(p),
        }
    }

    pub fn translate(&mut self, dx: f32, dy: f32) {
        match &mut self.kind {
            AnnotationKind::Arrow { start, end } | AnnotationKind::Highlight { start, end } => {
                start.x += dx;
                start.y += dy;
                end.x += dx;
                end.y += dy;
            }
            AnnotationKind::Rect { rect }
            | AnnotationKind::Pixelate { rect, .. }
            | AnnotationKind::Blur { rect, .. }
            | AnnotationKind::Censor { rect } => {
                *rect = rect.translate(dx, dy);
            }
            AnnotationKind::Callout { center, .. } => {
                center.x += dx;
                center.y += dy;
            }
            AnnotationKind::Freehand { points } => {
                for pt in points {
                    pt.x += dx;
                    pt.y += dy;
                }
            }
            AnnotationKind::Text { pos, .. } => {
                pos.x += dx;
                pos.y += dy;
            }
        }
    }
}

pub fn hiding_strength(area: Rect, stroke: f32) -> u32 {
    ((area.h * 0.4).max(15.0) + stroke * 2.0).round() as u32
}

pub fn point_to_segment_dist(p: Point, a: Point, b: Point) -> f32 {
    let abx = b.x - a.x;
    let aby = b.y - a.y;
    let len_sq = abx * abx + aby * aby;
    if len_sq <= f32::EPSILON {
        return p.distance_to(a);
    }
    let t = (((p.x - a.x) * abx + (p.y - a.y) * aby) / len_sq).clamp(0.0, 1.0);
    let proj = Point::new(a.x + t * abx, a.y + t * aby);
    p.distance_to(proj)
}

#[derive(Debug, Clone, Default)]
pub struct Document {
    pub crop: Option<Rect>,
    pub annotations: Vec<Annotation>,
    undo_stack: Vec<Vec<Annotation>>,
    redo_stack: Vec<Vec<Annotation>>,
    next_id: u64,
}

impl Document {
    pub fn new(crop: Option<Rect>) -> Self {
        Self {
            crop,
            annotations: Vec::new(),
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            next_id: 1,
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    pub fn next_callout_number(&self) -> u32 {
        self.annotations
            .iter()
            .filter_map(|ann| match ann.kind {
                AnnotationKind::Callout { number, .. } => Some(number),
                _ => None,
            })
            .max()
            .unwrap_or(0)
            + 1
    }

    pub fn push_annotation(&mut self, color: ColorRgba, stroke: f32, kind: AnnotationKind) -> u64 {
        self.snapshot();
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        self.annotations.push(Annotation {
            id,
            color,
            stroke,
            kind,
        });
        id
    }

    pub fn snapshot(&mut self) {
        self.undo_stack.push(self.annotations.clone());
        if self.undo_stack.len() > 64 {
            self.undo_stack.remove(0);
        }
        self.redo_stack.clear();
    }

    pub fn remove(&mut self, id: u64) -> bool {
        if let Some(pos) = self.annotations.iter().position(|a| a.id == id) {
            self.snapshot();
            self.annotations.remove(pos);
            true
        } else {
            false
        }
    }

    pub fn translate(&mut self, id: u64, dx: f32, dy: f32) -> bool {
        if let Some(ann) = self.annotations.iter_mut().find(|a| a.id == id) {
            ann.translate(dx, dy);
            true
        } else {
            false
        }
    }

    pub fn hit_test_topmost(&self, p: Point, tolerance: f32) -> Option<u64> {
        // Shapes are painted above every privacy filter, whatever the creation order.
        self.annotations
            .iter()
            .rev()
            .filter(|a| !a.kind.hides_pixels())
            .chain(
                self.annotations
                    .iter()
                    .rev()
                    .filter(|a| a.kind.hides_pixels()),
            )
            .find(|a| a.hit_test(p, tolerance))
            .map(|a| a.id)
    }

    pub fn undo(&mut self) -> bool {
        let Some(prev) = self.undo_stack.pop() else {
            return false;
        };
        let current = std::mem::replace(&mut self.annotations, prev);
        self.redo_stack.push(current);
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(next) = self.redo_stack.pop() else {
            return false;
        };
        let current = std::mem::replace(&mut self.annotations, next);
        self.undo_stack.push(current);
        true
    }

    pub fn clear(&mut self) {
        if self.annotations.is_empty() {
            return;
        }
        self.snapshot();
        self.annotations.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shapes::{Outline, Shape, annotation_shapes};

    #[test]
    fn hiding_strength_grows_with_the_area_and_the_pen() {
        let line = Rect::new(0.0, 0.0, 300.0, 20.0);
        let heading = Rect::new(0.0, 0.0, 300.0, 90.0);
        assert!(hiding_strength(line, 2.5) >= 18);
        assert!(hiding_strength(line, 7.0) > hiding_strength(line, 2.5));
        assert!(hiding_strength(heading, 2.5) > hiding_strength(line, 2.5));
        assert!(hiding_strength(heading, 7.0) > hiding_strength(heading, 2.5));
    }

    #[test]
    fn text_bounds_match_the_drawn_label_box() {
        let widths = ["iiiiiiii", "WWWWWWWW"].map(|content| {
            let ann = Annotation {
                id: 1,
                color: ColorRgba::RED,
                stroke: 4.0,
                kind: AnnotationKind::Text {
                    pos: Point::new(10.0, 20.0),
                    content: content.to_string(),
                    font_size: 22.0,
                },
            };
            let shapes = annotation_shapes(&ann.kind, ann.color, ann.stroke);
            let Shape::Fill {
                outline: Outline::RoundedRect(drawn, _),
                ..
            } = shapes[0]
            else {
                panic!("expected a label box, got {:?}", shapes[0]);
            };
            assert_eq!(ann.bounds(), drawn);
            drawn.w
        });
        assert!(widths[1] >= widths[0]);
    }

    #[test]
    fn document_undo_redo_and_callout_numbering() {
        let mut doc = Document::new(None);
        assert_eq!(doc.next_callout_number(), 1);

        let id1 = doc.push_annotation(
            ColorRgba::RED,
            4.0,
            AnnotationKind::Callout {
                center: Point::new(50.0, 50.0),
                number: doc.next_callout_number(),
            },
        );
        assert_eq!(doc.next_callout_number(), 2);

        let id2 = doc.push_annotation(
            ColorRgba::BLUE,
            4.0,
            AnnotationKind::Arrow {
                start: Point::new(10.0, 10.0),
                end: Point::new(100.0, 10.0),
            },
        );
        assert_eq!(doc.annotations.len(), 2);
        assert_eq!(doc.hit_test_topmost(Point::new(50.0, 10.0), 4.0), Some(id2));
        assert_eq!(doc.hit_test_topmost(Point::new(50.0, 50.0), 4.0), Some(id1));

        assert!(doc.translate(id2, 0.0, 40.0));
        assert!(doc.annotations[1].hit_test(Point::new(50.0, 50.0), 4.0));

        assert!(doc.undo());
        assert_eq!(doc.annotations.len(), 1);
        assert!(doc.redo());
        assert_eq!(doc.annotations.len(), 2);
        assert!(doc.remove(id1));
        assert_eq!(doc.annotations.len(), 1);
        assert!(doc.undo());
        assert_eq!(doc.annotations.len(), 2);
        doc.clear();
        assert!(doc.annotations.is_empty());
        assert!(doc.undo());
        assert_eq!(doc.annotations.len(), 2);
    }

    #[test]
    fn shapes_are_hit_before_the_filters_painted_under_them() {
        let mut doc = Document::new(None);
        let center = Point::new(50.0, 50.0);
        let callout = AnnotationKind::Callout { center, number: 1 };
        let rect = Rect::new(0.0, 0.0, 200.0, 100.0);
        let callout = doc.push_annotation(ColorRgba::RED, 4.0, callout);
        let censor = doc.push_annotation(ColorRgba::RED, 4.0, AnnotationKind::Censor { rect });
        assert_eq!(doc.hit_test_topmost(center, 4.0), Some(callout));
        assert_eq!(
            doc.hit_test_topmost(Point::new(150.0, 50.0), 4.0),
            Some(censor)
        );
    }

    #[test]
    fn rect_hit_test_edges_only() {
        let ann = Annotation {
            id: 1,
            color: ColorRgba::RED,
            stroke: 4.0,
            kind: AnnotationKind::Rect {
                rect: Rect::new(100.0, 100.0, 100.0, 80.0),
            },
        };
        assert!(ann.hit_test(Point::new(100.0, 140.0), 4.0));
        assert!(ann.hit_test(Point::new(150.0, 180.0), 4.0));
        assert!(!ann.hit_test(Point::new(150.0, 140.0), 4.0));
    }
}
