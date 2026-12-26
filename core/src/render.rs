use crate::annotations::{Annotation, AnnotationKind};
use crate::shapes::{Outline, Shape, annotation_shapes};
use crate::{ColorRgba, Rect, RgbaFrame};
use cosmic_text::{Attrs, Buffer, Family, FontSystem, Metrics, Shaping, SwashCache, Weight};
use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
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
    let r = radius.clamp(1, 1024) as usize;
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
    let stride = w * 4;
    for (src, dst) in src.chunks_exact(stride).zip(dst.chunks_exact_mut(stride)) {
        let mut sums = [0u32; 4];
        for x in 0..r.min(w) {
            add_pixel(&mut sums, &src[x * 4..]);
        }
        for x in 0..w {
            if x + r < w {
                add_pixel(&mut sums, &src[(x + r) * 4..]);
            }
            if x > r {
                remove_pixel(&mut sums, &src[(x - r - 1) * 4..]);
            }
            let scale = mean_scale(window_len(x, r, w));
            for (out, sum) in dst[x * 4..x * 4 + 4].iter_mut().zip(sums) {
                *out = ((sum * scale) >> MEAN_SHIFT) as u8;
            }
        }
    }
}

fn box_blur_vertical(src: &[u8], dst: &mut [u8], w: usize, h: usize, r: usize) {
    if w == 0 || h == 0 {
        return;
    }
    let stride = w * 4;
    let row = |y: usize| &src[y * stride..(y + 1) * stride];
    let mut sums = vec![0u32; stride];
    let add = |sums: &mut [u32], y: usize| {
        for (sum, px) in sums.iter_mut().zip(row(y)) {
            *sum += u32::from(*px);
        }
    };
    for y in 0..r.min(h) {
        add(&mut sums, y);
    }
    for (y, out) in dst.chunks_exact_mut(stride).enumerate() {
        if y + r < h {
            add(&mut sums, y + r);
        }
        if y > r {
            for (sum, px) in sums.iter_mut().zip(row(y - r - 1)) {
                *sum -= u32::from(*px);
            }
        }
        let scale = mean_scale(window_len(y, r, h));
        for (out, sum) in out.iter_mut().zip(&sums) {
            *out = ((sum * scale) >> MEAN_SHIFT) as u8;
        }
    }
}

const MEAN_SHIFT: u32 = 21;

fn mean_scale(count: usize) -> u32 {
    (1u32 << MEAN_SHIFT).div_ceil(count as u32)
}

fn window_len(at: usize, r: usize, len: usize) -> usize {
    (at + r).min(len - 1) - at.saturating_sub(r) + 1
}

fn add_pixel(sums: &mut [u32; 4], px: &[u8]) {
    for (sum, value) in sums.iter_mut().zip(px) {
        *sum += u32::from(*value);
    }
}

fn remove_pixel(sums: &mut [u32; 4], px: &[u8]) {
    for (sum, value) in sums.iter_mut().zip(px) {
        *sum -= u32::from(*value);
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

type PixelArea = (u32, u32, u32, u32);

struct HiddenPatch {
    made_from: Vec<AnnotationKind>,
    area: PixelArea,
    pixels: RgbaFrame,
}

#[derive(Default)]
pub struct PatchCache(Vec<HiddenPatch>);

pub fn hide_pixels(frame: &mut RgbaFrame, annotations: &[Annotation], cache: &mut PatchCache) {
    let mut bars = Vec::new();
    for ann in annotations {
        if let AnnotationKind::Censor { rect } = &ann.kind
            && let Some(area) = rect.to_pixel_bounds(frame.width, frame.height)
        {
            let bar = RgbaFrame::new_filled(area.2, area.3, ColorRgba::rgb(0, 0, 0));
            blit_patch(frame, &bar, area.0, area.1);
            bars.push((area, &ann.kind));
        }
    }
    let mut used: Vec<HiddenPatch> = Vec::new();
    for ann in annotations {
        let (AnnotationKind::Pixelate { rect, .. } | AnnotationKind::Blur { rect, .. }) = &ann.kind
        else {
            continue;
        };
        let Some(area) = rect.to_pixel_bounds(frame.width, frame.height) else {
            continue;
        };
        let mut made_from: Vec<AnnotationKind> = bars
            .iter()
            .filter(|(bar, _)| areas_overlap(*bar, area))
            .map(|(_, kind)| (*kind).clone())
            .collect();
        for earlier in used.iter().filter(|p| areas_overlap(p.area, area)) {
            made_from.extend_from_slice(&earlier.made_from);
        }
        made_from.push(ann.kind.clone());

        let patch = match cache.0.iter().position(|p| p.made_from == made_from) {
            Some(at) => cache.0.swap_remove(at),
            None => {
                let made = match &ann.kind {
                    AnnotationKind::Pixelate { block_size, .. } => {
                        pixelate_region(frame, *rect, *block_size)
                    }
                    AnnotationKind::Blur { radius, .. } => blur_region(frame, *rect, *radius),
                    _ => None,
                };
                let Some((_, pixels)) = made else {
                    continue;
                };
                HiddenPatch {
                    made_from,
                    area,
                    pixels,
                }
            }
        };
        blit_patch(frame, &patch.pixels, area.0, area.1);
        used.push(patch);
    }
    cache.0 = used;
}

fn areas_overlap(a: PixelArea, b: PixelArea) -> bool {
    a.0 < b.0 + b.2 && b.0 < a.0 + a.2 && a.1 < b.1 + b.3 && b.1 < a.1 + a.3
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

    // Step 1: Apply destructive privacy filters first.
    let mut hidden = Cow::Borrowed(base);
    if annotations.iter().any(|ann| ann.kind.hides_pixels()) {
        hide_pixels(hidden.to_mut(), annotations, &mut PatchCache::default());
    }
    let cropped = hidden.crop(Rect::new(
        crop_x as f32,
        crop_y as f32,
        crop_w as f32,
        crop_h as f32,
    ));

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
    let transform = Transform::from_translate(-ox, -oy);
    for shape in annotation_shapes(&ann.kind, ann.color, ann.stroke) {
        match shape {
            Shape::Fill { outline, color } => {
                if let Some(path) = outline_path(&outline) {
                    pixmap.fill_path(
                        &path,
                        &skia_paint(color),
                        FillRule::Winding,
                        transform,
                        None,
                    );
                }
            }
            Shape::Stroke {
                outline,
                color,
                width,
            } => {
                if let Some(path) = outline_path(&outline) {
                    let stroke = Stroke {
                        width,
                        line_cap: LineCap::Round,
                        line_join: LineJoin::Round,
                        ..Stroke::default()
                    };
                    pixmap.stroke_path(&path, &skia_paint(color), &stroke, transform, None);
                }
            }
            Shape::Label {
                text,
                at,
                size,
                centered,
            } => {
                let (dx, dy) = if centered {
                    (
                        measure_text_width(&text, size) * 0.5,
                        size * LINE_HEIGHT * 0.5,
                    )
                } else {
                    (0.0, 0.0)
                };
                draw_text_on_pixmap(
                    &mut pixmap.as_mut(),
                    &text,
                    at.x - ox - dx,
                    at.y - oy - dy,
                    size,
                    ColorRgba::WHITE,
                );
            }
        }
    }
}

fn outline_path(outline: &Outline) -> Option<tiny_skia::Path> {
    match outline {
        Outline::Line(points) | Outline::Polygon(points) => {
            let (first, rest) = points.split_first()?;
            let mut pb = PathBuilder::new();
            pb.move_to(first.x, first.y);
            for point in rest {
                pb.line_to(point.x, point.y);
            }
            if matches!(outline, Outline::Polygon(_)) {
                pb.close();
            }
            pb.finish()
        }
        Outline::RoundedRect(rect, radius) => {
            rounded_rect_path(rect.x, rect.y, rect.w, rect.h, *radius)
        }
        Outline::Circle(center, radius) => PathBuilder::from_circle(center.x, center.y, *radius),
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

const LINE_HEIGHT: f32 = 1.3;

static LABEL_FONTS: LazyLock<Mutex<(FontSystem, SwashCache)>> =
    LazyLock::new(|| Mutex::new((FontSystem::new(), SwashCache::new())));

fn lay_out_label(fonts: &mut FontSystem, text: &str, font_size: f32) -> Buffer {
    let mut buffer = Buffer::new_empty(Metrics::relative(font_size, LINE_HEIGHT));
    if !fonts.db().is_empty() {
        let shaping = if text.is_ascii() {
            Shaping::Basic
        } else {
            Shaping::Advanced
        };
        let bold = Attrs::new().family(Family::SansSerif).weight(Weight::BOLD);
        buffer.set_text(fonts, text, &bold, shaping, None);
    }
    buffer
}

pub fn measure_text_width(text: &str, font_size: f32) -> f32 {
    static WIDTHS: LazyLock<Mutex<HashMap<(String, u32), f32>>> = LazyLock::new(Mutex::default);

    let mut widths = WIDTHS.lock().unwrap_or_else(|e| e.into_inner());
    *widths
        .entry((text.to_string(), font_size.to_bits()))
        .or_insert_with(|| {
            let mut labels = LABEL_FONTS.lock().unwrap_or_else(|e| e.into_inner());
            lay_out_label(&mut labels.0, text, font_size)
                .layout_runs()
                .map(|run| run.line_w)
                .fold(0.0, f32::max)
        })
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

    let mut labels = LABEL_FONTS.lock().unwrap_or_else(|e| e.into_inner());
    let (fonts, images) = &mut *labels;
    let buffer = lay_out_label(fonts, text, font_size);
    let base = cosmic_text::Color::rgb(color.r, color.g, color.b);
    for run in buffer.layout_runs() {
        for glyph in run.glyphs {
            let placed = glyph.physical((x, y), 1.0);
            let baseline = placed.y + run.line_y.round() as i32;
            images.with_pixels(fonts, placed.cache_key, base, |gx, gy, ink| {
                let (px, py) = (placed.x + gx, baseline + gy);
                if px >= 0 && px < pw && py >= 0 && py < ph && ink.a() > 0 {
                    let ink = ColorRgba::rgba(ink.r(), ink.g(), ink.b(), ink.a());
                    blend_pixel(data, pw as usize, px as usize, py as usize, ink);
                }
            });
        }
    }
}

fn blend_pixel(data: &mut [u8], width: usize, x: usize, y: usize, color: ColorRgba) {
    let idx = (y * width + x) * 4;
    let src_a = f32::from(color.a) / 255.0;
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
mod tests;
