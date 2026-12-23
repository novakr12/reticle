use crate::annotations::AnnotationKind;
use crate::{ColorRgba, Point, Rect};

const PILL: ColorRgba = ColorRgba::rgba(0x0F, 0x10, 0x14, 224);

#[derive(Debug, Clone, PartialEq)]
pub enum Outline {
    Line(Vec<Point>),
    Polygon(Vec<Point>),
    RoundedRect(Rect, f32),
    Circle(Point, f32),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Shape {
    Fill {
        outline: Outline,
        color: ColorRgba,
    },
    Stroke {
        outline: Outline,
        color: ColorRgba,
        width: f32,
    },
    Label {
        text: String,
        at: Point,
        size: f32,
        centered: bool,
    },
}

pub type TextWidth = fn(&str, f32) -> f32;

pub fn annotation_shapes(
    kind: &AnnotationKind,
    color: ColorRgba,
    stroke: f32,
    text_width: TextWidth,
) -> Vec<Shape> {
    match kind {
        AnnotationKind::Arrow { start, end } => arrow(*start, *end, color, stroke),
        AnnotationKind::Rect { rect } => vec![Shape::Stroke {
            outline: Outline::RoundedRect(rect.normalized(), 4.0),
            color,
            width: stroke,
        }],
        AnnotationKind::Highlight { start, end } => vec![Shape::Stroke {
            outline: Outline::Line(vec![*start, *end]),
            color: color.with_alpha(96),
            width: (stroke * 4.2).max(16.0),
        }],
        AnnotationKind::Freehand { points } => freehand(points, color, stroke),
        AnnotationKind::Callout { center, number } => {
            callout(*center, &number.to_string(), color, stroke)
        }
        AnnotationKind::Text {
            pos,
            content,
            font_size,
        } => text_pill(
            *pos,
            content,
            *font_size,
            text_width(content, *font_size),
            color,
        ),
        AnnotationKind::Pixelate { .. }
        | AnnotationKind::Blur { .. }
        | AnnotationKind::Censor { .. } => Vec::new(),
    }
}

fn arrow(start: Point, end: Point, color: ColorRgba, stroke: f32) -> Vec<Shape> {
    let dx = end.x - start.x;
    let dy = end.y - start.y;
    let len = (dx * dx + dy * dy).sqrt();
    if len < 1.0 {
        return Vec::new();
    }
    let ux = dx / len;
    let uy = dy / len;
    let head_len = (stroke * 4.0 + 10.0).min(len * 0.65);
    let head_w = head_len * 0.62;
    let shaft_end = Point::new(end.x - ux * head_len * 0.72, end.y - uy * head_len * 0.72);
    let left = Point::new(
        end.x - ux * head_len - uy * head_w * 0.5,
        end.y - uy * head_len + ux * head_w * 0.5,
    );
    let right = Point::new(
        end.x - ux * head_len + uy * head_w * 0.5,
        end.y - uy * head_len - ux * head_w * 0.5,
    );
    vec![
        Shape::Stroke {
            outline: Outline::Line(vec![start, shaft_end]),
            color,
            width: stroke,
        },
        Shape::Fill {
            outline: Outline::Polygon(vec![end, left, right]),
            color,
        },
    ]
}

fn freehand(points: &[Point], color: ColorRgba, stroke: f32) -> Vec<Shape> {
    match points {
        [] => Vec::new(),
        [dot] => vec![Shape::Fill {
            outline: Outline::Circle(*dot, (stroke * 0.5).max(1.5)),
            color,
        }],
        _ => vec![Shape::Stroke {
            outline: Outline::Line(points.to_vec()),
            color,
            width: stroke,
        }],
    }
}

fn callout(center: Point, label: &str, color: ColorRgba, stroke: f32) -> Vec<Shape> {
    let radius = (stroke * 2.4 + 10.0).max(15.0);
    vec![
        Shape::Fill {
            outline: Outline::Circle(center, radius),
            color,
        },
        Shape::Stroke {
            outline: Outline::Circle(center, radius),
            color: ColorRgba::WHITE,
            width: 2.0,
        },
        Shape::Label {
            text: label.to_string(),
            at: center,
            size: radius * 1.1,
            centered: true,
        },
    ]
}

fn text_pill(
    pos: Point,
    content: &str,
    font_size: f32,
    text_width: f32,
    color: ColorRgba,
) -> Vec<Shape> {
    if content.trim().is_empty() {
        return Vec::new();
    }
    let pad = Point::new(9.0, 6.0);
    let pill = Rect::new(
        pos.x,
        pos.y,
        text_width + pad.x * 2.0,
        font_size * 1.25 + pad.y * 2.0,
    );
    vec![
        Shape::Fill {
            outline: Outline::RoundedRect(pill, 7.0),
            color: PILL,
        },
        Shape::Stroke {
            outline: Outline::RoundedRect(pill, 7.0),
            color,
            width: 1.5,
        },
        Shape::Label {
            text: content.to_string(),
            at: Point::new(pos.x + pad.x, pos.y + pad.y),
            size: font_size,
            centered: false,
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::measure_text_width;

    #[test]
    fn every_drawn_tool_has_shapes_and_filters_have_none() {
        let rect = Rect::new(10.0, 10.0, 30.0, 20.0);
        let start = Point::new(20.0, 30.0);
        let mid = Point::new(30.0, 35.0);
        let end = Point::new(40.0, 30.0);

        let drawn = [
            AnnotationKind::Arrow { start, end },
            AnnotationKind::Rect { rect },
            AnnotationKind::Highlight { start, end },
            AnnotationKind::Freehand {
                points: vec![start, mid, end],
            },
            AnnotationKind::Callout {
                center: start,
                number: 3,
            },
            AnnotationKind::Text {
                pos: start,
                content: "hi".to_string(),
                font_size: 16.0,
            },
        ];
        for kind in &drawn {
            assert!(
                !annotation_shapes(kind, ColorRgba::RED, 4.0, measure_text_width).is_empty(),
                "{kind:?}"
            );
        }

        let hidden = [
            AnnotationKind::Pixelate {
                rect,
                block_size: 8,
            },
            AnnotationKind::Blur { rect, radius: 5 },
            AnnotationKind::Censor { rect },
        ];
        for kind in &hidden {
            assert!(
                annotation_shapes(kind, ColorRgba::RED, 4.0, measure_text_width).is_empty(),
                "{kind:?}"
            );
        }

        let blank = [
            AnnotationKind::Arrow { start, end: start },
            AnnotationKind::Freehand { points: Vec::new() },
            AnnotationKind::Text {
                pos: start,
                content: "   ".to_string(),
                font_size: 14.0,
            },
        ];
        for kind in &blank {
            assert!(
                annotation_shapes(kind, ColorRgba::RED, 4.0, measure_text_width).is_empty(),
                "{kind:?}"
            );
        }
    }

    #[test]
    fn arrow_ends_where_the_pointer_is() {
        let kind = AnnotationKind::Arrow {
            start: Point::new(10.0, 10.0),
            end: Point::new(110.0, 10.0),
        };
        let shapes = annotation_shapes(&kind, ColorRgba::RED, 4.0, measure_text_width);
        assert_eq!(shapes.len(), 2);

        match &shapes[0] {
            Shape::Stroke {
                outline: Outline::Line(shaft),
                ..
            } => {
                assert_eq!(shaft.first(), Some(&Point::new(10.0, 10.0)));
                assert!(shaft.last().is_some_and(|tip| tip.x < 110.0));
            }
            other => panic!("expected a stroked arrow shaft, got {other:?}"),
        }
        match &shapes[1] {
            Shape::Fill {
                outline: Outline::Polygon(head),
                ..
            } => {
                assert_eq!(head.first(), Some(&Point::new(110.0, 10.0)));
            }
            other => panic!("expected a filled arrow head, got {other:?}"),
        }
    }
}
