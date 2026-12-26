use super::*;
use reticle_core::annotations::Annotation;
use reticle_core::shapes::{Outline, Shape};

const LOUPE_GRID: i32 = 9;
const LOUPE_CELL: f32 = 11.0;

pub(super) fn fill_dim_around(frame: &mut Frame, full_img: Rectangle, sr: Rectangle, dim: Color) {
    let top_h = (sr.y - full_img.y).max(0.0);
    let bot_y = sr.y + sr.height;
    let bot_h = (full_img.y + full_img.height - bot_y).max(0.0);
    let left_w = (sr.x - full_img.x).max(0.0);
    let right_x = sr.x + sr.width;
    let right_w = (full_img.x + full_img.width - right_x).max(0.0);

    if top_h > 0.0 {
        frame.fill_rectangle(
            IcedPoint::new(full_img.x, full_img.y),
            Size::new(full_img.width, top_h),
            dim,
        );
    }
    if bot_h > 0.0 {
        frame.fill_rectangle(
            IcedPoint::new(full_img.x, bot_y),
            Size::new(full_img.width, bot_h),
            dim,
        );
    }
    if left_w > 0.0 {
        frame.fill_rectangle(
            IcedPoint::new(full_img.x, sr.y),
            Size::new(left_w, sr.height),
            dim,
        );
    }
    if right_w > 0.0 {
        frame.fill_rectangle(
            IcedPoint::new(right_x, sr.y),
            Size::new(right_w, sr.height),
            dim,
        );
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_crop_chrome(
    frame: &mut Frame,
    bounds: Size,
    tf: ViewportTransform,
    crop: Rect,
    show_handles: bool,
    is_dragging_crop: bool,
    beautify: bool,
    frame_radius: f32,
    (top_clearance, bottom_clearance): (f32, f32),
) {
    let sr = tf.to_screen_rect(crop);

    // Subtle rule-of-thirds guides while dragging or resizing the region.
    if is_dragging_crop && sr.width >= 36.0 && sr.height >= 36.0 {
        let guide = Stroke::default()
            .with_color(Color::from_rgba8(255, 255, 255, 0.14))
            .with_width(0.75);
        for i in 1..=2 {
            let t = i as f32 / 3.0;
            let gx = sr.x + sr.width * t;
            let gy = sr.y + sr.height * t;
            frame.stroke(
                &Path::line(
                    IcedPoint::new(gx, sr.y),
                    IcedPoint::new(gx, sr.y + sr.height),
                ),
                guide,
            );
            frame.stroke(
                &Path::line(
                    IcedPoint::new(sr.x, gy),
                    IcedPoint::new(sr.x + sr.width, gy),
                ),
                guide,
            );
        }
    }

    // Subtle rounded-corner preview when Frame export styling is enabled.
    if beautify && sr.width >= 28.0 && sr.height >= 28.0 {
        let r = (frame_radius * tf.scale)
            .min(sr.width * 0.4)
            .min(sr.height * 0.4);
        let preview = Path::rounded_rectangle(
            IcedPoint::new(sr.x, sr.y),
            Size::new(sr.width, sr.height),
            r.into(),
        );
        frame.stroke(
            &preview,
            Stroke::default()
                .with_color(Color::from_rgba8(0xE4, 0xE4, 0xE7, 0.32))
                .with_width(1.0),
        );
    }

    // Dual-contrast crop outline (readable over both dark and light surfaces).
    frame.stroke_rectangle(
        IcedPoint::new(sr.x, sr.y),
        Size::new(sr.width, sr.height),
        Stroke::default()
            .with_color(Color::from_rgba8(0, 0, 0, 0.48))
            .with_width(2.5),
    );
    frame.stroke_rectangle(
        IcedPoint::new(sr.x, sr.y),
        Size::new(sr.width, sr.height),
        Stroke::default()
            .with_color(Color::from_rgba8(0xF3, 0xF4, 0xF6, 0.90))
            .with_width(1.0),
    );

    let blen = 16.0_f32.min(sr.width * 0.32).min(sr.height * 0.32).max(4.0);
    let bracket_shadow = Stroke::default()
        .with_color(Color::from_rgba8(0, 0, 0, 0.50))
        .with_width(4.5)
        .with_line_cap(canvas::LineCap::Round)
        .with_line_join(canvas::LineJoin::Round);
    let bracket_stroke = Stroke::default()
        .with_color(theme::TEXT)
        .with_width(2.5)
        .with_line_cap(canvas::LineCap::Round)
        .with_line_join(canvas::LineJoin::Round);
    let corners = [
        (
            IcedPoint::new(sr.x, sr.y + blen),
            IcedPoint::new(sr.x, sr.y),
            IcedPoint::new(sr.x + blen, sr.y),
        ),
        (
            IcedPoint::new(sr.x + sr.width - blen, sr.y),
            IcedPoint::new(sr.x + sr.width, sr.y),
            IcedPoint::new(sr.x + sr.width, sr.y + blen),
        ),
        (
            IcedPoint::new(sr.x + sr.width, sr.y + sr.height - blen),
            IcedPoint::new(sr.x + sr.width, sr.y + sr.height),
            IcedPoint::new(sr.x + sr.width - blen, sr.y + sr.height),
        ),
        (
            IcedPoint::new(sr.x + blen, sr.y + sr.height),
            IcedPoint::new(sr.x, sr.y + sr.height),
            IcedPoint::new(sr.x, sr.y + sr.height - blen),
        ),
    ];
    for (a, b, c) in corners {
        let p = Path::new(|pb| {
            pb.move_to(a);
            pb.line_to(b);
            pb.line_to(c);
        });
        frame.stroke(&p, bracket_shadow);
        frame.stroke(&p, bracket_stroke);
    }

    if show_handles && sr.width >= 24.0 && sr.height >= 24.0 {
        for h in ResizeHandle::ALL {
            let hp = tf.to_screen(h.position(crop));
            let dot = Path::circle(hp, 4.2);
            frame.fill(&dot, theme::TEXT);
            frame.stroke(
                &dot,
                Stroke::default()
                    .with_color(Color::from_rgb8(0x12, 0x12, 0x15))
                    .with_width(1.5),
            );
        }
    }

    let label = if beautify {
        format!("{} × {} · Frame", crop.w as u32, crop.h as u32)
    } else {
        format!("{} × {}", crop.w as u32, crop.h as u32)
    };
    let pill_w = (label.chars().count() as f32 * 6.8 + 16.0).max(62.0);
    let pill_h = 22.0;
    let bottom_limit = bounds.height - bottom_clearance;
    let pill_y = if sr.y - pill_h - 8.0 >= top_clearance {
        sr.y - pill_h - 8.0
    } else if sr.y + sr.height + 8.0 + pill_h <= bottom_limit {
        sr.y + sr.height + 8.0
    } else {
        (sr.y + 8.0).max(top_clearance)
    };
    let max_x = (bounds.width - pill_w - 8.0).max(8.0);
    let pill_x = sr.x.clamp(8.0, max_x);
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
}

pub(super) fn draw_canvas_annotation(
    frame: &mut Frame,
    tf: ViewportTransform,
    ann: &Annotation,
    dx: f32,
    dy: f32,
    selected: bool,
) {
    match &ann.kind {
        AnnotationKind::Pixelate { rect, .. }
        | AnnotationKind::Blur { rect, .. }
        | AnnotationKind::Censor { rect } => {
            // Actual pixels are baked into the underlying `display_handle`.
            // Show a subtle dashed/tinted outline when selected or while moving.
            if selected || dx.abs() > 0.5 || dy.abs() > 0.5 {
                let sr = tf.to_screen_rect(rect.translate(dx, dy));
                frame.fill_rectangle(
                    IcedPoint::new(sr.x, sr.y),
                    Size::new(sr.width, sr.height),
                    Color::from_rgba8(255, 255, 255, 0.12),
                );
                frame.stroke_rectangle(
                    IcedPoint::new(sr.x, sr.y),
                    Size::new(sr.width, sr.height),
                    Stroke::default()
                        .with_color(Color::from_rgba8(0, 0, 0, 0.50))
                        .with_width(2.5),
                );
                frame.stroke_rectangle(
                    IcedPoint::new(sr.x, sr.y),
                    Size::new(sr.width, sr.height),
                    Stroke::default().with_color(theme::ACCENT).with_width(1.2),
                );
            }
        }
        _ => draw_shapes(
            frame,
            tf,
            &annotation_shapes(&ann.kind, ann.color, ann.stroke),
            dx,
            dy,
        ),
    }

    if selected && !ann.kind.hides_pixels() {
        let sb = tf.to_screen_rect(ann.bounds().translate(dx, dy));
        frame.stroke_rectangle(
            IcedPoint::new(sb.x, sb.y),
            Size::new(sb.width, sb.height),
            Stroke::default()
                .with_color(Color::from_rgba8(0, 0, 0, 0.50))
                .with_width(2.5),
        );
        frame.stroke_rectangle(
            IcedPoint::new(sb.x, sb.y),
            Size::new(sb.width, sb.height),
            Stroke::default().with_color(theme::ACCENT).with_width(1.2),
        );
    }
}

pub(super) fn draw_privacy_preview(
    frame: &mut Frame,
    tf: ViewportTransform,
    rect: Rect,
    tool: ToolKind,
) {
    let sr = tf.to_screen_rect(rect);
    let fill = if tool == ToolKind::Censor {
        Color::BLACK
    } else {
        Color::from_rgba8(255, 255, 255, 0.16)
    };
    frame.fill_rectangle(sr.position(), sr.size(), fill);
    frame.stroke_rectangle(
        sr.position(),
        sr.size(),
        Stroke::default()
            .with_color(Color::from_rgba8(255, 255, 255, 0.85))
            .with_width(1.2),
    );
}

pub(super) fn draw_shapes(
    frame: &mut Frame,
    tf: ViewportTransform,
    shapes: &[Shape],
    dx: f32,
    dy: f32,
) {
    let place = |p: Point| tf.to_screen(Point::new(p.x + dx, p.y + dy));
    let trace = |outline: &Outline| match outline {
        Outline::Line(points) | Outline::Polygon(points) => Path::new(|pb| {
            for (i, point) in points.iter().enumerate() {
                if i == 0 {
                    pb.move_to(place(*point));
                } else {
                    pb.line_to(place(*point));
                }
            }
            if matches!(outline, Outline::Polygon(_)) {
                pb.close();
            }
        }),
        Outline::RoundedRect(rect, radius) => {
            let sr = tf.to_screen_rect(rect.translate(dx, dy));
            Path::rounded_rectangle(sr.position(), sr.size(), (radius * tf.scale).into())
        }
        Outline::Circle(center, radius) => Path::circle(place(*center), radius * tf.scale),
    };
    for shape in shapes {
        match shape {
            Shape::Fill { outline, color } => {
                frame.fill(&trace(outline), theme::to_iced_color(*color));
            }
            Shape::Stroke {
                outline,
                color,
                width,
            } => frame.stroke(
                &trace(outline),
                Stroke::default()
                    .with_color(theme::to_iced_color(*color))
                    .with_width((width * tf.scale).max(1.0))
                    .with_line_cap(canvas::LineCap::Round)
                    .with_line_join(canvas::LineJoin::Round),
            ),
            Shape::Label {
                text,
                at,
                size,
                centered,
            } => {
                let mut label = Text {
                    content: text.clone(),
                    position: place(*at),
                    color: Color::WHITE,
                    size: (size * tf.scale).into(),
                    font: Font {
                        weight: iced::font::Weight::Bold,
                        ..Font::DEFAULT
                    },
                    ..Text::default()
                };
                if *centered {
                    label.align_x = iced::alignment::Horizontal::Center.into();
                    label.align_y = iced::alignment::Vertical::Center;
                }
                frame.fill_text(label);
            }
        }
    }
}

pub(super) fn draw_loupe(
    frame: &mut Frame,
    bounds: Size,
    tf: ViewportTransform,
    base: &RgbaFrame,
    img_pt: Point,
) {
    let sp = tf.to_screen(img_pt);
    let pad = 6.0;
    let grid_px = LOUPE_GRID as f32 * LOUPE_CELL;
    let footer_h = 34.0;
    let card_w = grid_px + pad * 2.0;
    let card_h = grid_px + pad * 2.0 + footer_h;

    let mut card_x = sp.x + 22.0;
    let mut card_y = sp.y + 22.0;
    if card_x + card_w + 8.0 > bounds.width {
        card_x = sp.x - card_w - 22.0;
    }
    if card_y + card_h + 8.0 > bounds.height {
        card_y = sp.y - card_h - 22.0;
    }
    card_x = card_x.clamp(8.0, (bounds.width - card_w - 8.0).max(8.0));
    card_y = card_y.clamp(8.0, (bounds.height - card_h - 8.0).max(8.0));

    let lx = card_x + pad;
    let ly = card_y + pad;

    let card = Path::rounded_rectangle(
        IcedPoint::new(card_x, card_y),
        Size::new(card_w, card_h),
        9.0.into(),
    );
    frame.fill(&card, theme::SURFACE);
    frame.stroke(
        &card,
        Stroke::default()
            .with_color(Color::from_rgba8(255, 255, 255, 0.14))
            .with_width(1.0),
    );

    let cx = img_pt.x.floor() as i32;
    let cy = img_pt.y.floor() as i32;
    let half = LOUPE_GRID / 2;
    for dy in -half..=half {
        for dx in -half..=half {
            let px = (cx + dx).clamp(0, base.width.saturating_sub(1) as i32) as u32;
            let py = (cy + dy).clamp(0, base.height.saturating_sub(1) as i32) as u32;
            if let Some(rgba) = base.pixel_at(px, py) {
                let x = lx + (dx + half) as f32 * LOUPE_CELL;
                let y = ly + (dy + half) as f32 * LOUPE_CELL;
                frame.fill_rectangle(
                    IcedPoint::new(x, y),
                    Size::new(LOUPE_CELL, LOUPE_CELL),
                    Color::from_rgba8(rgba[0], rgba[1], rgba[2], 1.0),
                );
            }
        }
    }

    // Subtle hairline pixel grid lines so individual pixels remain legible.
    let grid_line = Stroke::default()
        .with_color(Color::from_rgba8(255, 255, 255, 0.08))
        .with_width(0.5);
    for i in 1..LOUPE_GRID {
        let offset = i as f32 * LOUPE_CELL;
        frame.stroke(
            &Path::line(
                IcedPoint::new(lx + offset, ly),
                IcedPoint::new(lx + offset, ly + grid_px),
            ),
            grid_line,
        );
        frame.stroke(
            &Path::line(
                IcedPoint::new(lx, ly + offset),
                IcedPoint::new(lx + grid_px, ly + offset),
            ),
            grid_line,
        );
    }

    // Crisp outer border around the pixel viewport.
    frame.stroke_rectangle(
        IcedPoint::new(lx, ly),
        Size::new(grid_px, grid_px),
        Stroke::default()
            .with_color(Color::from_rgba8(255, 255, 255, 0.14))
            .with_width(1.0),
    );

    // Dual-contrast center pixel reticle.
    let center_x = lx + half as f32 * LOUPE_CELL;
    let center_y = ly + half as f32 * LOUPE_CELL;
    frame.stroke_rectangle(
        IcedPoint::new(center_x, center_y),
        Size::new(LOUPE_CELL, LOUPE_CELL),
        Stroke::default()
            .with_color(Color::from_rgba8(0, 0, 0, 0.72))
            .with_width(2.4),
    );
    frame.stroke_rectangle(
        IcedPoint::new(center_x, center_y),
        Size::new(LOUPE_CELL, LOUPE_CELL),
        Stroke::default().with_color(Color::WHITE).with_width(1.2),
    );

    let center_rgba = base
        .pixel_at(
            cx.clamp(0, base.width.saturating_sub(1) as i32) as u32,
            cy.clamp(0, base.height.saturating_sub(1) as i32) as u32,
        )
        .unwrap_or([0, 0, 0, 255]);
    let hex = ColorRgba::rgb(center_rgba[0], center_rgba[1], center_rgba[2]).to_hex();

    // Footer row 1: color swatch + hex value.
    let footer_y = ly + grid_px + 7.0;
    let swatch = Path::rounded_rectangle(
        IcedPoint::new(lx + 1.0, footer_y + 1.0),
        Size::new(10.0, 10.0),
        3.0.into(),
    );
    frame.fill(
        &swatch,
        Color::from_rgba8(center_rgba[0], center_rgba[1], center_rgba[2], 1.0),
    );
    frame.stroke(
        &swatch,
        Stroke::default()
            .with_color(Color::from_rgba8(255, 255, 255, 0.28))
            .with_width(1.0),
    );
    frame.fill_text(Text {
        content: hex,
        position: IcedPoint::new(lx + 16.0, footer_y),
        color: theme::TEXT,
        size: 10.5.into(),
        font: Font::MONOSPACE,
        ..Text::default()
    });

    // Footer row 2: pixel coordinates in muted mono.
    frame.fill_text(Text {
        content: format!("{cx}, {cy}"),
        position: IcedPoint::new(lx + 1.0, footer_y + 15.0),
        color: theme::MUTED,
        size: 9.5.into(),
        font: Font::MONOSPACE,
        ..Text::default()
    });
}
