use crate::annotations::{Annotation, AnnotationKind};
use crate::{ColorRgba, Point, Rect, RgbaFrame};
use ab_glyph::{Font, FontArc, PxScale, ScaleFont};
use std::sync::OnceLock;
use tiny_skia::{
    Color, FillRule, LineCap, LineJoin, Paint, PathBuilder, Pixmap, PixmapMut, PixmapPaint, Stroke,
    Transform,
};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ExportStyle {
    pub beautify: bool,
    pub padding: u32,
    pub corner_radius: f32,
}

impl Default for ExportStyle {
    fn default() -> Self {
        Self {
            beautify: false,
            padding: 32,
            corner_radius: 12.0,
        }
    }
}

/// Average pixels inside `block_size × block_size` tiles across `rect`.
pub fn pixelate_region(
    frame: &RgbaFrame,
    rect: Rect,
    block_size: u32,
) -> Option<(Rect, RgbaFrame)> {
    let (x0, y0, w, h) = rect.to_pixel_bounds(frame.width, frame.height)?;
    let bs = block_size.max(4);
    let mut out = frame.crop(Rect::new(x0 as f32, y0 as f32, w as f32, h as f32));

    let mut by = 0u32;
    while by < h {
        let y_end = (by + bs).min(h);
        let mut bx = 0u32;
        while bx < w {
            let x_end = (bx + bs).min(w);
            let mut sr = 0u64;
            let mut sg = 0u64;
            let mut sb = 0u64;
            let mut sa = 0u64;
            let mut count = 0u64;

            for y in by..y_end {
                let row = (y as usize) * (w as usize) * 4;
                for x in bx..x_end {
                    let idx = row + (x as usize) * 4;
                    sr += u64::from(out.pixels[idx]);
                    sg += u64::from(out.pixels[idx + 1]);
                    sb += u64::from(out.pixels[idx + 2]);
                    sa += u64::from(out.pixels[idx + 3]);
                    count += 1;
                }
            }

            if let (Some(r), Some(g), Some(b), Some(a)) = (
                sr.checked_div(count),
                sg.checked_div(count),
                sb.checked_div(count),
                sa.checked_div(count),
            ) {
                let px = [r as u8, g as u8, b as u8, a as u8];
                for y in by..y_end {
                    let row = (y as usize) * (w as usize) * 4;
                    for x in bx..x_end {
                        let idx = row + (x as usize) * 4;
                        out.pixels[idx..idx + 4].copy_from_slice(&px);
                    }
                }
            }
            bx += bs;
        }
        by += bs;
    }

    Some((Rect::new(x0 as f32, y0 as f32, w as f32, h as f32), out))
}

/// Apply a fast 3-pass separable box blur approximating a Gaussian blur.
pub fn blur_region(frame: &RgbaFrame, rect: Rect, radius: u32) -> Option<(Rect, RgbaFrame)> {
    let (x0, y0, w, h) = rect.to_pixel_bounds(frame.width, frame.height)?;
    let r = radius.clamp(1, 32) as usize;
    let mut current = frame.crop(Rect::new(x0 as f32, y0 as f32, w as f32, h as f32));
    let mut tmp = vec![0u8; current.pixels.len()];

    for _ in 0..3 {
        box_blur_horizontal(&current.pixels, &mut tmp, w as usize, h as usize, r);
        box_blur_vertical(&tmp, &mut current.pixels, w as usize, h as usize, r);
    }

    Some((Rect::new(x0 as f32, y0 as f32, w as f32, h as f32), current))
}

fn box_blur_horizontal(src: &[u8], dst: &mut [u8], w: usize, h: usize, r: usize) {
    if w == 0 || h == 0 {
        return;
    }
    for y in 0..h {
        let row = y * w * 4;
        for x in 0..w {
            let x0 = x.saturating_sub(r);
            let x1 = (x + r).min(w - 1);
            let count = (x1 - x0 + 1) as u32;
            let (mut sr, mut sg, mut sb, mut sa) = (0u32, 0u32, 0u32, 0u32);
            for sx in x0..=x1 {
                let idx = row + sx * 4;
                sr += u32::from(src[idx]);
                sg += u32::from(src[idx + 1]);
                sb += u32::from(src[idx + 2]);
                sa += u32::from(src[idx + 3]);
            }
            let out_idx = row + x * 4;
            dst[out_idx] = (sr / count) as u8;
            dst[out_idx + 1] = (sg / count) as u8;
            dst[out_idx + 2] = (sb / count) as u8;
            dst[out_idx + 3] = (sa / count) as u8;
        }
    }
}

fn box_blur_vertical(src: &[u8], dst: &mut [u8], w: usize, h: usize, r: usize) {
    if w == 0 || h == 0 {
        return;
    }
    let stride = w * 4;
    for y in 0..h {
        let y0 = y.saturating_sub(r);
        let y1 = (y + r).min(h - 1);
        let count = (y1 - y0 + 1) as u32;
        for x in 0..w {
            let col = x * 4;
            let (mut sr, mut sg, mut sb, mut sa) = (0u32, 0u32, 0u32, 0u32);
            for sy in y0..=y1 {
                let idx = sy * stride + col;
                sr += u32::from(src[idx]);
                sg += u32::from(src[idx + 1]);
                sb += u32::from(src[idx + 2]);
                sa += u32::from(src[idx + 3]);
            }
            let out_idx = y * stride + col;
            dst[out_idx] = (sr / count) as u8;
            dst[out_idx + 1] = (sg / count) as u8;
            dst[out_idx + 2] = (sb / count) as u8;
            dst[out_idx + 3] = (sa / count) as u8;
        }
    }
}

fn blit_patch(dst: &mut RgbaFrame, patch: &RgbaFrame, dst_x: u32, dst_y: u32) {
    let copy_w = patch.width.min(dst.width.saturating_sub(dst_x));
    let copy_h = patch.height.min(dst.height.saturating_sub(dst_y));
    let src_stride = (patch.width as usize) * 4;
    let dst_stride = (dst.width as usize) * 4;
    let row_bytes = (copy_w as usize) * 4;
    for row in 0..copy_h as usize {
        let src_start = row * src_stride;
        let dst_start = ((dst_y as usize) + row) * dst_stride + (dst_x as usize) * 4;
        dst.pixels[dst_start..dst_start + row_bytes]
            .copy_from_slice(&patch.pixels[src_start..src_start + row_bytes]);
    }
}

pub fn hide_pixels(frame: &mut RgbaFrame, annotations: &[Annotation], ox: f32, oy: f32) {
    for ann in annotations {
        if let AnnotationKind::Censor { rect } = &ann.kind
            && let Some((x, y, w, h)) = rect
                .translate(-ox, -oy)
                .to_pixel_bounds(frame.width, frame.height)
        {
            let bar = RgbaFrame::new_filled(w, h, ColorRgba::rgb(0, 0, 0));
            blit_patch(frame, &bar, x, y);
        }
    }
    for ann in annotations {
        let patch = match &ann.kind {
            AnnotationKind::Pixelate { rect, block_size } => {
                pixelate_region(frame, rect.translate(-ox, -oy), *block_size)
            }
            AnnotationKind::Blur { rect, radius } => {
                blur_region(frame, rect.translate(-ox, -oy), *radius)
            }
            _ => None,
        };
        if let Some((actual, patch)) = patch {
            blit_patch(frame, &patch, actual.x as u32, actual.y as u32);
        }
    }
}

/// Composite the cropped base image, annotations, and optional beautified frame.
pub fn render_export(
    base: &RgbaFrame,
    crop: Rect,
    annotations: &[Annotation],
    style: ExportStyle,
) -> RgbaFrame {
    let Some((crop_x, crop_y, crop_w, crop_h)) = crop.to_pixel_bounds(base.width, base.height)
    else {
        return RgbaFrame::new_filled(1, 1, ColorRgba::BLACK);
    };

    let mut cropped = base.crop(Rect::new(
        crop_x as f32,
        crop_y as f32,
        crop_w as f32,
        crop_h as f32,
    ));

    // Step 1: Apply destructive privacy filters in crop space first.
    hide_pixels(&mut cropped, annotations, crop_x as f32, crop_y as f32);

    // Step 2: Paint vector annotations with tiny-skia.
    let mut pixmap = rgba_to_pixmap(&cropped);
    let ox = crop_x as f32;
    let oy = crop_y as f32;
    for ann in annotations {
        draw_annotation(&mut pixmap, ann, ox, oy);
    }

    // Step 3: Optionally wrap in a padded rounded frame with soft drop shadow.
    if style.beautify {
        pixmap = apply_beautify_frame(&pixmap, style.padding, style.corner_radius);
    }

    pixmap_to_rgba(&pixmap)
}

fn rgba_to_pixmap(frame: &RgbaFrame) -> Pixmap {
    let mut pixmap = Pixmap::new(frame.width.max(1), frame.height.max(1))
        .unwrap_or_else(|| Pixmap::new(1, 1).expect("1x1 pixmap"));
    let data = pixmap.data_mut();
    let (src_px, _) = frame.pixels.as_chunks::<4>();
    let (dst_px, _) = data.as_chunks_mut::<4>();
    for (src, dst) in src_px.iter().zip(dst_px.iter_mut()) {
        let a = src[3];
        if a == 255 {
            dst.copy_from_slice(src);
        } else {
            let af = f32::from(a) / 255.0;
            dst[0] = (f32::from(src[0]) * af).round() as u8;
            dst[1] = (f32::from(src[1]) * af).round() as u8;
            dst[2] = (f32::from(src[2]) * af).round() as u8;
            dst[3] = a;
        }
    }
    pixmap
}

fn pixmap_to_rgba(pixmap: &Pixmap) -> RgbaFrame {
    let mut pixels = vec![0u8; pixmap.data().len()];
    let (src_px, _) = pixmap.data().as_chunks::<4>();
    let (dst_px, _) = pixels.as_chunks_mut::<4>();
    for (src, dst) in src_px.iter().zip(dst_px.iter_mut()) {
        let a = src[3];
        if a == 255 || a == 0 {
            dst.copy_from_slice(src);
        } else {
            let inv = 255.0 / f32::from(a);
            dst[0] = (f32::from(src[0]) * inv).round().min(255.0) as u8;
            dst[1] = (f32::from(src[1]) * inv).round().min(255.0) as u8;
            dst[2] = (f32::from(src[2]) * inv).round().min(255.0) as u8;
            dst[3] = a;
        }
    }
    RgbaFrame {
        width: pixmap.width(),
        height: pixmap.height(),
        pixels,
    }
}

fn skia_paint(color: ColorRgba) -> Paint<'static> {
    let mut paint = Paint::default();
    paint.set_color(Color::from_rgba8(color.r, color.g, color.b, color.a));
    paint.anti_alias = true;
    paint
}

fn draw_annotation(pixmap: &mut Pixmap, ann: &Annotation, ox: f32, oy: f32) {
    let shift = |p: Point| (p.x - ox, p.y - oy);
    match &ann.kind {
        AnnotationKind::Arrow { start, end } => {
            let (x0, y0) = shift(*start);
            let (x1, y1) = shift(*end);
            let dx = x1 - x0;
            let dy = y1 - y0;
            let len = (dx * dx + dy * dy).sqrt();
            if len < 1.0 {
                return;
            }
            let ux = dx / len;
            let uy = dy / len;
            let head_len = (ann.stroke * 4.0 + 10.0).min(len * 0.65);
            let head_w = head_len * 0.62;
            let shaft_end_x = x1 - ux * head_len * 0.72;
            let shaft_end_y = y1 - uy * head_len * 0.72;

            let paint = skia_paint(ann.color);
            let mut pb = PathBuilder::new();
            pb.move_to(x0, y0);
            pb.line_to(shaft_end_x, shaft_end_y);
            if let Some(path) = pb.finish() {
                let stroke = Stroke {
                    width: ann.stroke,
                    line_cap: LineCap::Round,
                    line_join: LineJoin::Round,
                    ..Stroke::default()
                };
                pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }

            let left_x = x1 - ux * head_len - uy * head_w * 0.5;
            let left_y = y1 - uy * head_len + ux * head_w * 0.5;
            let right_x = x1 - ux * head_len + uy * head_w * 0.5;
            let right_y = y1 - uy * head_len - ux * head_w * 0.5;
            let mut head = PathBuilder::new();
            head.move_to(x1, y1);
            head.line_to(left_x, left_y);
            head.line_to(right_x, right_y);
            head.close();
            if let Some(path) = head.finish() {
                pixmap.fill_path(
                    &path,
                    &paint,
                    FillRule::Winding,
                    Transform::identity(),
                    None,
                );
            }
        }
        AnnotationKind::Rect { rect } => {
            let r = rect.normalized().translate(-ox, -oy);
            if let Some(path) = rounded_rect_path(r.x, r.y, r.w, r.h, 4.0) {
                let paint = skia_paint(ann.color);
                let stroke = Stroke {
                    width: ann.stroke,
                    line_join: LineJoin::Round,
                    line_cap: LineCap::Round,
                    ..Stroke::default()
                };
                pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
        }
        AnnotationKind::Highlight { start, end } => {
            let (x0, y0) = shift(*start);
            let (x1, y1) = shift(*end);
            let mut pb = PathBuilder::new();
            pb.move_to(x0, y0);
            pb.line_to(x1, y1);
            if let Some(path) = pb.finish() {
                let paint = skia_paint(ann.color.with_alpha(96));
                let stroke = Stroke {
                    width: (ann.stroke * 4.2).max(16.0),
                    line_cap: LineCap::Round,
                    line_join: LineJoin::Round,
                    ..Stroke::default()
                };
                pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
        }
        AnnotationKind::Freehand { points } => {
            if points.is_empty() {
                return;
            }
            let paint = skia_paint(ann.color);
            if points.len() == 1 {
                let (x, y) = shift(points[0]);
                if let Some(circle) = PathBuilder::from_circle(x, y, (ann.stroke * 0.5).max(1.5)) {
                    pixmap.fill_path(
                        &circle,
                        &paint,
                        FillRule::Winding,
                        Transform::identity(),
                        None,
                    );
                }
                return;
            }
            let mut pb = PathBuilder::new();
            let (sx, sy) = shift(points[0]);
            pb.move_to(sx, sy);
            for pt in points.iter().skip(1) {
                let (px, py) = shift(*pt);
                pb.line_to(px, py);
            }
            if let Some(path) = pb.finish() {
                let stroke = Stroke {
                    width: ann.stroke,
                    line_cap: LineCap::Round,
                    line_join: LineJoin::Round,
                    ..Stroke::default()
                };
                pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
        }
        AnnotationKind::Callout { center, number } => {
            let (cx, cy) = shift(*center);
            let radius = (ann.stroke * 2.4 + 10.0).max(15.0);
            if let Some(circle) = PathBuilder::from_circle(cx, cy, radius) {
                pixmap.fill_path(
                    &circle,
                    &skia_paint(ann.color),
                    FillRule::Winding,
                    Transform::identity(),
                    None,
                );
                let ring = Stroke {
                    width: 2.0,
                    ..Stroke::default()
                };
                pixmap.stroke_path(
                    &circle,
                    &skia_paint(ColorRgba::WHITE),
                    &ring,
                    Transform::identity(),
                    None,
                );
            }
            let label = number.to_string();
            let font_size = radius * 1.1;
            let text_w = measure_text_width(&label, font_size);
            let text_x = cx - text_w * 0.5;
            let text_y = cy - font_size * 0.5;
            draw_text_on_pixmap(
                &mut pixmap.as_mut(),
                &label,
                text_x,
                text_y,
                font_size,
                ColorRgba::WHITE,
            );
        }
        AnnotationKind::Text {
            pos,
            content,
            font_size,
        } => {
            if content.trim().is_empty() {
                return;
            }
            let (tx, ty) = shift(*pos);
            let pad_x = 9.0_f32;
            let pad_y = 6.0_f32;
            let text_w = measure_text_width(content, *font_size);
            let pill_w = text_w + pad_x * 2.0;
            let pill_h = *font_size * 1.25 + pad_y * 2.0;

            if let Some(pill) = rounded_rect_path(tx, ty, pill_w, pill_h, 7.0) {
                pixmap.fill_path(
                    &pill,
                    &skia_paint(ColorRgba::rgba(0x0F, 0x10, 0x14, 224)),
                    FillRule::Winding,
                    Transform::identity(),
                    None,
                );
                let border = Stroke {
                    width: 1.5,
                    ..Stroke::default()
                };
                pixmap.stroke_path(
                    &pill,
                    &skia_paint(ann.color),
                    &border,
                    Transform::identity(),
                    None,
                );
            }
            draw_text_on_pixmap(
                &mut pixmap.as_mut(),
                content,
                tx + pad_x,
                ty + pad_y,
                *font_size,
                ColorRgba::WHITE,
            );
        }
        AnnotationKind::Pixelate { .. }
        | AnnotationKind::Blur { .. }
        | AnnotationKind::Censor { .. } => {}
    }
}

fn apply_beautify_frame(inner: &Pixmap, padding: u32, corner_radius: f32) -> Pixmap {
    let pad = padding.max(4);
    let out_w = inner.width().saturating_add(pad * 2);
    let out_h = inner.height().saturating_add(pad * 2);
    let mut canvas = Pixmap::new(out_w, out_h).unwrap_or_else(|| inner.clone());

    // Subtle dark slate backdrop gradient.
    let w_f = out_w as f32;
    let h_f = out_h as f32;
    let data = canvas.data_mut();
    for y in 0..out_h {
        let ty = y as f32 / h_f.max(1.0);
        for x in 0..out_w {
            let tx = x as f32 / w_f.max(1.0);
            let t = (tx * 0.45 + ty * 0.55).clamp(0.0, 1.0);
            let r = (0x20 as f32 * (1.0 - t) + 0x11 as f32 * t).round() as u8;
            let g = (0x22 as f32 * (1.0 - t) + 0x12 as f32 * t).round() as u8;
            let b = (0x30 as f32 * (1.0 - t) + 0x1A as f32 * t).round() as u8;
            let idx = ((y as usize) * (out_w as usize) + (x as usize)) * 4;
            data[idx] = r;
            data[idx + 1] = g;
            data[idx + 2] = b;
            data[idx + 3] = 255;
        }
    }

    // Layered soft drop shadow.
    let fx = pad as f32;
    let fy = pad as f32;
    let fw = inner.width() as f32;
    let fh = inner.height() as f32;
    let r = corner_radius.min(fw * 0.5).min(fh * 0.5).max(0.0);
    for (spread, dy, alpha) in [(16.0_f32, 10.0_f32, 22u8), (10.0, 6.0, 32), (5.0, 3.0, 44)] {
        if let Some(shadow_path) = rounded_rect_path(
            fx - spread * 0.5,
            fy - spread * 0.35 + dy,
            fw + spread,
            fh + spread * 0.85,
            r + spread * 0.35,
        ) {
            canvas.fill_path(
                &shadow_path,
                &skia_paint(ColorRgba::rgba(0, 0, 0, alpha)),
                FillRule::Winding,
                Transform::identity(),
                None,
            );
        }
    }

    // Clip inner screenshot to rounded corners.
    if let Some(clip_path) = rounded_rect_path(fx, fy, fw, fh, r)
        && let Some(mut mask) = tiny_skia::Mask::new(out_w, out_h)
    {
        mask.fill_path(&clip_path, FillRule::Winding, true, Transform::identity());
        canvas.draw_pixmap(
            pad as i32,
            pad as i32,
            inner.as_ref(),
            &PixmapPaint::default(),
            Transform::identity(),
            Some(&mask),
        );
    } else {
        canvas.draw_pixmap(
            pad as i32,
            pad as i32,
            inner.as_ref(),
            &PixmapPaint::default(),
            Transform::identity(),
            None,
        );
    }

    canvas
}

fn rounded_rect_path(x: f32, y: f32, w: f32, h: f32, radius: f32) -> Option<tiny_skia::Path> {
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    let r = radius.min(w * 0.5).min(h * 0.5).max(0.0);
    if r <= 0.01 {
        return tiny_skia::Rect::from_xywh(x, y, w, h).map(PathBuilder::from_rect);
    }
    let k = 0.552_284_8 * r;
    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.cubic_to(x + w - r + k, y, x + w, y + r - k, x + w, y + r);
    pb.line_to(x + w, y + h - r);
    pb.cubic_to(x + w, y + h - r + k, x + w - r + k, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.cubic_to(x + r - k, y + h, x, y + h - r + k, x, y + h - r);
    pb.line_to(x, y + r);
    pb.cubic_to(x, y + r - k, x + r - k, y, x + r, y);
    pb.close();
    pb.finish()
}

fn load_system_font() -> Option<&'static FontArc> {
    static FONT: OnceLock<Option<FontArc>> = OnceLock::new();
    FONT.get_or_init(|| {
        let candidates: &[&str] = &[
            "/usr/share/fonts/google-noto/NotoSans-Bold.ttf",
            "/usr/share/fonts/google-noto/NotoSans-Regular.ttf",
            "/usr/share/fonts/dejavu-sans-fonts/DejaVuSans-Bold.ttf",
            "/usr/share/fonts/dejavu-sans-fonts/DejaVuSans.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
            "/usr/share/fonts/liberation-sans/LiberationSans-Bold.ttf",
            "C:\\Windows\\Fonts\\segoeuib.ttf",
            "C:\\Windows\\Fonts\\segoeui.ttf",
            "C:\\Windows\\Fonts\\arial.ttf",
        ];
        for path in candidates {
            if let Ok(bytes) = std::fs::read(path)
                && let Ok(font) = FontArc::try_from_vec(bytes)
            {
                return Some(font);
            }
        }
        None
    })
    .as_ref()
}

fn measure_text_width(text: &str, font_size: f32) -> f32 {
    if let Some(font) = load_system_font() {
        let scale = PxScale::from(font_size);
        let scaled = font.as_scaled(scale);
        let mut width = 0.0_f32;
        let mut prev = None;
        for ch in text.chars() {
            let gid = scaled.glyph_id(ch);
            if let Some(p) = prev {
                width += scaled.kern(p, gid);
            }
            width += scaled.h_advance(gid);
            prev = Some(gid);
        }
        width
    } else {
        text.chars().count() as f32 * font_size * 0.62
    }
}

fn draw_text_on_pixmap(
    pixmap: &mut PixmapMut<'_>,
    text: &str,
    x: f32,
    y: f32,
    font_size: f32,
    color: ColorRgba,
) {
    let pw = pixmap.width() as i32;
    let ph = pixmap.height() as i32;
    let data = pixmap.data_mut();

    let Some(font) = load_system_font() else {
        // Minimal fallback block marker when no system TTF is installed.
        let bx = x.round() as i32;
        let by = (y + font_size * 0.25).round() as i32;
        let bw = (measure_text_width(text, font_size)).round() as i32;
        let bh = (font_size * 0.5).max(3.0).round() as i32;
        for py in by.max(0)..(by + bh).min(ph) {
            for px in bx.max(0)..(bx + bw).min(pw) {
                blend_pixel(data, pw as usize, px as usize, py as usize, color, 0.9);
            }
        }
        return;
    };

    let scale = PxScale::from(font_size);
    let scaled = font.as_scaled(scale);
    let ascent = scaled.ascent();
    let mut pen_x = x;
    let baseline_y = y + ascent;
    let mut prev = None;

    for ch in text.chars() {
        let gid = scaled.glyph_id(ch);
        if let Some(p) = prev {
            pen_x += scaled.kern(p, gid);
        }
        let glyph = gid.with_scale_and_position(scale, ab_glyph::point(pen_x, baseline_y));
        if let Some(outlined) = font.outline_glyph(glyph) {
            let bounds = outlined.px_bounds();
            outlined.draw(|gx, gy, cov| {
                let px = bounds.min.x as i32 + gx as i32;
                let py = bounds.min.y as i32 + gy as i32;
                if px >= 0 && px < pw && py >= 0 && py < ph && cov > 0.005 {
                    blend_pixel(data, pw as usize, px as usize, py as usize, color, cov);
                }
            });
        }
        pen_x += scaled.h_advance(gid);
        prev = Some(gid);
    }
}

fn blend_pixel(data: &mut [u8], width: usize, x: usize, y: usize, color: ColorRgba, coverage: f32) {
    let idx = (y * width + x) * 4;
    let src_a = (f32::from(color.a) / 255.0 * coverage).clamp(0.0, 1.0);
    let inv = 1.0 - src_a;
    // tiny-skia buffers store premultiplied RGBA.
    data[idx] = (f32::from(color.r) * src_a + f32::from(data[idx]) * inv)
        .round()
        .min(255.0) as u8;
    data[idx + 1] = (f32::from(color.g) * src_a + f32::from(data[idx + 1]) * inv)
        .round()
        .min(255.0) as u8;
    data[idx + 2] = (f32::from(color.b) * src_a + f32::from(data[idx + 2]) * inv)
        .round()
        .min(255.0) as u8;
    data[idx + 3] = (src_a * 255.0 + f32::from(data[idx + 3]) * inv)
        .round()
        .min(255.0) as u8;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pixelate_averages_block_and_blur_smooths_edge() {
        let mut frame = RgbaFrame::new_filled(16, 16, ColorRgba::BLACK);
        // Set left half of 8x8 tile white, right half black.
        for y in 0..8 {
            for x in 0..4 {
                let idx = (y * 16 + x) * 4;
                frame.pixels[idx..idx + 4].copy_from_slice(&[255, 255, 255, 255]);
            }
        }
        let (_, pix) = pixelate_region(&frame, Rect::new(0.0, 0.0, 8.0, 8.0), 8).expect("pixelate");
        let p0 = pix.pixel_at(0, 0).expect("px");
        let p7 = pix.pixel_at(7, 7).expect("px");
        assert_eq!(p0, p7);
        assert!((130..=145).contains(&p0[0]), "avg was {}", p0[0]);

        let (_, blurred) = blur_region(&frame, Rect::new(0.0, 0.0, 16.0, 16.0), 2).expect("blur");
        let edge_left = blurred.pixel_at(3, 4).expect("left");
        let edge_right = blurred.pixel_at(4, 4).expect("right");
        assert!(edge_left[0] > edge_right[0]);
        assert!(edge_right[0] > 20, "edge should bleed right");
    }

    #[test]
    fn censored_pixels_never_reach_the_export() {
        let secret = |red: u8| {
            let mut base = RgbaFrame::new_filled(60, 40, ColorRgba::rgb(20, 24, 32));
            for y in 10..20 {
                for x in 10..30 {
                    let idx = (y * 60 + x) * 4;
                    base.pixels[idx] = red;
                }
            }
            let ann = |id, kind| Annotation {
                id,
                color: ColorRgba::RED,
                stroke: 4.0,
                kind,
            };
            let anns = [
                ann(
                    1,
                    AnnotationKind::Blur {
                        rect: Rect::new(5.0, 5.0, 40.0, 30.0),
                        radius: 6,
                    },
                ),
                ann(
                    2,
                    AnnotationKind::Censor {
                        rect: Rect::new(10.4, 10.4, 19.2, 9.2),
                    },
                ),
            ];
            let crop = Rect::new(4.0, 4.0, 50.0, 34.0);
            let only_bar = render_export(&base, crop, &anns[1..], ExportStyle::default());
            assert_eq!(only_bar.pixel_at(6, 6), Some([0, 0, 0, 255]));
            assert_eq!(only_bar.pixel_at(25, 15), Some([0, 0, 0, 255]));
            assert_eq!(only_bar.pixel_at(26, 15), Some([20, 24, 32, 255]));
            render_export(&base, crop, &anns, ExportStyle::default()).pixels
        };
        assert_eq!(secret(255), secret(0));
    }

    #[test]
    fn render_export_paints_annotations_and_beautify_padding() {
        let base = RgbaFrame::new_filled(120, 80, ColorRgba::rgb(20, 24, 32));
        let anns = vec![
            Annotation {
                id: 1,
                color: ColorRgba::RED,
                stroke: 4.0,
                kind: AnnotationKind::Arrow {
                    start: Point::new(15.0, 40.0),
                    end: Point::new(95.0, 40.0),
                },
            },
            Annotation {
                id: 2,
                color: ColorRgba::GREEN,
                stroke: 4.0,
                kind: AnnotationKind::Callout {
                    center: Point::new(30.0, 20.0),
                    number: 1,
                },
            },
            Annotation {
                id: 3,
                color: ColorRgba::AMBER,
                stroke: 3.0,
                kind: AnnotationKind::Text {
                    pos: Point::new(40.0, 50.0),
                    content: "Hello".to_string(),
                    font_size: 16.0,
                },
            },
        ];

        let plain = render_export(
            &base,
            Rect::new(10.0, 5.0, 100.0, 70.0),
            &anns,
            ExportStyle::default(),
        );
        assert_eq!((plain.width, plain.height), (100, 70));
        assert_ne!(
            plain.pixels,
            base.crop(Rect::new(10.0, 5.0, 100.0, 70.0)).pixels
        );

        let framed = render_export(
            &base,
            Rect::new(10.0, 5.0, 100.0, 70.0),
            &anns,
            ExportStyle {
                beautify: true,
                padding: 20,
                corner_radius: 10.0,
            },
        );
        assert_eq!((framed.width, framed.height), (140, 110));
    }
}
