use super::*;
use crate::Point;

fn pattern_bytes(len: usize) -> Vec<u8> {
    (0..len)
        .map(|i| (i.wrapping_mul(2654435761usize) >> 7) as u8)
        .collect()
}

fn slow_box_blur(src: &[u8], w: usize, h: usize, r: usize, horizontal: bool) -> Vec<u8> {
    let mut out = vec![0u8; src.len()];
    let line_len = if horizontal { w } else { h };
    for y in 0..h {
        for x in 0..w {
            let at = if horizontal { x } else { y };
            let lo = at.saturating_sub(r);
            let hi = (at + r).min(line_len - 1);
            let count = (hi - lo + 1) as u32;
            let pixel = |k: usize| {
                let (px, py) = if horizontal { (k, y) } else { (x, k) };
                (py * w + px) * 4
            };
            for c in 0..4 {
                let mut sum = 0u32;
                for k in lo..=hi {
                    sum += u32::from(src[pixel(k) + c]);
                }
                out[pixel(at) + c] = (sum / count) as u8;
            }
        }
    }
    out
}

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

#[test]
fn blur_equals_a_plain_average_of_the_window() {
    for (w, h) in [(1usize, 1usize), (1, 9), (9, 1), (7, 5), (40, 23)] {
        let src = pattern_bytes(w * h * 4);
        for r in [1usize, 3, 12, 32] {
            let mut horizontal = vec![0u8; src.len()];
            box_blur_horizontal(&src, &mut horizontal, w, h, r);
            assert_eq!(
                horizontal,
                slow_box_blur(&src, w, h, r, true),
                "h {w}x{h} r={r}"
            );
            let mut vertical = vec![0u8; src.len()];
            box_blur_vertical(&src, &mut vertical, w, h, r);
            assert_eq!(
                vertical,
                slow_box_blur(&src, w, h, r, false),
                "v {w}x{h} r={r}"
            );
        }
    }
}

fn stripes(width: u32, height: u32, stripe: u32) -> RgbaFrame {
    let mut frame = RgbaFrame::new_filled(width, height, ColorRgba::rgb(0, 0, 0));
    for (i, px) in frame.pixels.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        if (i as u32 % width / stripe).is_multiple_of(2) {
            px[..3].fill(255);
        }
    }
    frame
}

#[test]
fn large_letters_do_not_survive_the_thinnest_pen() {
    let base = stripes(1200, 400, 80);
    let area = Rect::new(0.0, 0.0, 1200.0, 400.0);
    let strength = crate::annotations::hiding_strength(area, 2.5);
    let (_, blurred) = blur_region(&base, area, strength).expect("blur");
    let middle: Vec<u8> = (400..800)
        .filter_map(|x| blurred.pixel_at(x, 200))
        .map(|px| px[0])
        .collect();
    let contrast = middle.iter().max().unwrap() - middle.iter().min().unwrap();
    assert!(contrast < 8, "contrast was {contrast}");
}

#[test]
fn saved_picture_matches_the_preview_when_the_selection_cuts_a_filter() {
    let base = RgbaFrame {
        width: 80,
        height: 60,
        pixels: pattern_bytes(80 * 60 * 4),
    };
    let rect = Rect::new(5.0, 5.0, 50.0, 40.0);
    let crop = Rect::new(21.0, 13.0, 40.0, 30.0);
    for kind in [
        AnnotationKind::Blur { rect, radius: 9 },
        AnnotationKind::Pixelate {
            rect,
            block_size: 7,
        },
        AnnotationKind::Censor { rect },
    ] {
        let anns = [Annotation {
            id: 1,
            color: ColorRgba::RED,
            stroke: 4.0,
            kind,
        }];
        let mut preview = base.clone();
        for px in preview.pixels.as_chunks_mut::<4>().0 {
            px[3] = 255;
        }
        let opaque = preview.clone();
        hide_pixels(&mut preview, &anns, &mut PatchCache::default());
        let saved = render_export(&opaque, crop, &anns, ExportStyle::default());
        assert_eq!(saved.pixels, preview.crop(crop).pixels);
    }
}

fn has_label_fonts() -> bool {
    !LABEL_FONTS.lock().unwrap().0.db().is_empty()
}

#[test]
fn label_ink_has_the_size_the_editor_shows() {
    if !has_label_fonts() {
        return;
    }
    let double = measure_text_width("Click here", 44.0);
    assert!((double - measure_text_width("Click here", 22.0) * 2.0).abs() < 0.1);

    let mut frame = Pixmap::new(200, 60).unwrap();
    draw_text_on_pixmap(
        &mut frame.as_mut(),
        "Hg",
        10.0,
        10.0,
        40.0,
        ColorRgba::WHITE,
    );
    let inked: Vec<u32> = (0..60)
        .filter(|&y| (0..200).any(|x| frame.pixel(x, y).unwrap().alpha() > 0))
        .collect();
    let height = inked.last().unwrap() - inked.first().unwrap();
    assert!((34..=44).contains(&height), "ink height was {height}");
}

#[test]
fn characters_missing_from_the_label_font_use_another_font() {
    if !has_label_fonts() {
        return;
    }
    let mut labels = LABEL_FONTS.lock().unwrap();
    let fonts = &mut labels.0;
    for ch in ['→', '✓', '中', '😀'] {
        let ids: Vec<_> = fonts.db().faces().map(|face| face.id).collect();
        let installed = ids.into_iter().any(|id| {
            let font = fonts.get_font(id, Weight::BOLD);
            font.is_some_and(|font| font.as_swash().charmap().map(ch) != 0)
        });
        let label = lay_out_label(fonts, &ch.to_string(), 30.0);
        let drawn = label.layout_runs().any(|run| run.glyphs[0].glyph_id != 0);
        assert_eq!(drawn, installed, "{ch} is drawn as an empty box");
    }
}

#[test]
fn hebrew_and_arabic_labels_read_from_right_to_left() {
    if !has_label_fonts() {
        return;
    }
    let mut labels = LABEL_FONTS.lock().unwrap();
    for text in ["שלום עולם", "مرحبا بالعالم"] {
        let label = lay_out_label(&mut labels.0, text, 30.0);
        let run = label.layout_runs().next().unwrap();
        let mut typed: Vec<_> = run.glyphs.iter().map(|g| (g.start, g.x)).collect();
        typed.sort_by_key(|(start, _)| *start);
        assert!(
            typed.is_sorted_by(|(_, first), (_, next)| first >= next),
            "{typed:?}"
        );
        assert!(typed.last().unwrap().1.abs() < 1.0);
    }
}

#[test]
fn a_full_width_space_leaves_no_ink() {
    let mut frame = Pixmap::new(60, 60).unwrap();
    let space = "\u{3000}";
    draw_text_on_pixmap(
        &mut frame.as_mut(),
        space,
        10.0,
        10.0,
        30.0,
        ColorRgba::WHITE,
    );
    assert!(frame.data().iter().all(|byte| *byte == 0));
}

#[test]
fn remembered_patches_match_a_fresh_render() {
    let base = RgbaFrame {
        width: 80,
        height: 60,
        pixels: pattern_bytes(80 * 60 * 4),
    };
    let filters = [
        Annotation {
            id: 1,
            color: ColorRgba::RED,
            stroke: 4.0,
            kind: AnnotationKind::Blur {
                rect: Rect::new(5.0, 5.0, 40.0, 30.0),
                radius: 6,
            },
        },
        Annotation {
            id: 2,
            color: ColorRgba::RED,
            stroke: 4.0,
            kind: AnnotationKind::Pixelate {
                rect: Rect::new(30.0, 20.0, 30.0, 25.0),
                block_size: 7,
            },
        },
        Annotation {
            id: 3,
            color: ColorRgba::RED,
            stroke: 4.0,
            kind: AnnotationKind::Censor {
                rect: Rect::new(20.0, 10.0, 15.0, 20.0),
            },
        },
        Annotation {
            id: 4,
            color: ColorRgba::RED,
            stroke: 4.0,
            kind: AnnotationKind::Blur {
                rect: Rect::new(25.0, 25.0, 40.0, 30.0),
                radius: 9,
            },
        },
    ];
    let orders: [&[usize]; 7] = [
        &[0, 1, 2, 3],
        &[0, 1, 3],
        &[1, 0, 2, 3],
        &[0, 1, 2, 3],
        &[3],
        &[],
        &[2, 3, 1, 0],
    ];
    let mut shared_cache = PatchCache::default();
    for order in orders {
        let annotations: Vec<Annotation> = order.iter().map(|&i| filters[i].clone()).collect();
        let mut frame_a = base.clone();
        let mut frame_b = base.clone();
        hide_pixels(&mut frame_a, &annotations, &mut shared_cache);
        hide_pixels(&mut frame_b, &annotations, &mut PatchCache::default());
        assert_eq!(frame_a.pixels, frame_b.pixels, "order {order:?}");
    }
}
