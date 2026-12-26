use super::*;
use crate::ColorRgba;

#[cfg(target_os = "linux")]
use super::os::{FrameMap, hyprland_boxes};

fn draw_bordered_rect(
    frame: &mut RgbaFrame,
    x: u32,
    y: u32,
    w: u32,
    h: u32,
    fill: ColorRgba,
    border: ColorRgba,
) {
    for py in y..y + h {
        for px in x..x + w {
            let on_edge = px == x || px == x + w - 1 || py == y || py == y + h - 1;
            let c = if on_edge { border } else { fill };
            let idx = ((py * frame.width + px) * 4) as usize;
            frame.pixels[idx..idx + 4].copy_from_slice(&[c.r, c.g, c.b, c.a]);
        }
    }
}

fn draw_hline(frame: &mut RgbaFrame, y: u32, x0: u32, x1: u32, c: ColorRgba) {
    for x in x0..x1 {
        let idx = ((y * frame.width + x) * 4) as usize;
        frame.pixels[idx..idx + 4].copy_from_slice(&[c.r, c.g, c.b, c.a]);
    }
}

fn draw_vline(frame: &mut RgbaFrame, x: u32, y0: u32, y1: u32, c: ColorRgba) {
    for y in y0..y1 {
        let idx = ((y * frame.width + x) * 4) as usize;
        frame.pixels[idx..idx + 4].copy_from_slice(&[c.r, c.g, c.b, c.a]);
    }
}

fn fill_round_rect(frame: &mut RgbaFrame, r: Rect, radius: f32, c: ColorRgba) {
    let x0 = r.x as i32;
    let y0 = r.y as i32;
    let x1 = (r.x + r.w) as i32;
    let y1 = (r.y + r.h) as i32;
    let inner_x0 = r.x + radius;
    let inner_x1 = r.x + r.w - radius;
    let inner_y0 = r.y + radius;
    let inner_y1 = r.y + r.h - radius;
    for py in y0..y1 {
        for px in x0..x1 {
            let cx = px as f32 + 0.5;
            let cy = py as f32 + 0.5;
            let qx = cx.clamp(inner_x0, inner_x1);
            let qy = cy.clamp(inner_y0, inner_y1);
            if (cx - qx) * (cx - qx) + (cy - qy) * (cy - qy) <= radius * radius {
                let idx = ((py as u32 * frame.width + px as u32) * 4) as usize;
                frame.pixels[idx..idx + 4].copy_from_slice(&[c.r, c.g, c.b, c.a]);
            }
        }
    }
}

fn approx_box(b: &DetectedBox, x: f32, y: f32, w: f32, h: f32, tol: f32) -> bool {
    (b.rect.x - x).abs() <= tol
        && (b.rect.y - y).abs() <= tol
        && (b.rect.w - w).abs() <= tol
        && (b.rect.h - h).abs() <= tol
}

fn window(rect: Rect) -> DetectedBox {
    DetectedBox {
        rect,
        label: None,
        source: BoxSource::Window,
        fitted: false,
    }
}

fn snap_map(frame: &RgbaFrame, windows: Vec<DetectedBox>) -> SnapMap {
    let grid = EdgeGrid::from_frame(frame);
    let (visual, gv, gh) = grid.as_ref().unwrap().detect_global_boxes_and_edges(frame);
    let mut combined = windows;
    combined.extend(visual);
    build_snap_map(combined, gv, gh, grid, frame)
}

fn fitted_boxes_at(map: &SnapMap, frame: &RgbaFrame, p: Point) -> Vec<DetectedBox> {
    let mut boxes = map.boxes_at(p);
    for found in &mut boxes {
        found.fit_to(frame);
    }
    boxes
}

#[test]
fn visual_detector_finds_nested_boxes() {
    let mut frame = RgbaFrame::new_filled(400, 300, ColorRgba::rgb(16, 16, 20));
    draw_bordered_rect(
        &mut frame,
        40,
        30,
        320,
        220,
        ColorRgba::rgb(28, 28, 34),
        ColorRgba::rgb(110, 110, 128),
    );
    draw_bordered_rect(
        &mut frame,
        80,
        70,
        140,
        100,
        ColorRgba::rgb(46, 46, 56),
        ColorRgba::rgb(180, 180, 200),
    );

    let boxes = detect_visual_boxes(&frame);
    let grid = EdgeGrid::from_frame(&frame);
    let map = build_snap_map(boxes, Vec::new(), Vec::new(), grid, &frame);
    let under = fitted_boxes_at(&map, &frame, Point::new(120.0, 110.0));
    assert!(
        under
            .iter()
            .any(|b| approx_box(b, 40.0, 30.0, 320.0, 220.0, 0.0)),
        "outer box not found in {under:?}"
    );
    assert!(
        under
            .iter()
            .any(|b| approx_box(b, 80.0, 70.0, 140.0, 100.0, 0.0)),
        "inner box not found in {under:?}"
    );
    assert!(under.len() >= 2);
    assert!(under[0].rect.w * under[0].rect.h < under[1].rect.w * under[1].rect.h);
}

#[test]
fn detects_1px_dark_mode_settings_box_at_odd_coords_on_2560x1440_scale() {
    let mut frame = RgbaFrame::new_filled(1600, 900, ColorRgba::rgb(0x12, 0x12, 0x15));
    // Subtle 1px bordered settings panel at odd coordinates (forces scale=2 pooling test).
    draw_bordered_rect(
        &mut frame,
        201,
        151,
        520,
        340,
        ColorRgba::rgb(0x19, 0x19, 0x1D),
        ColorRgba::rgb(0x2B, 0x2B, 0x32),
    );
    // Inner card inside the settings panel.
    draw_bordered_rect(
        &mut frame,
        241,
        211,
        440,
        120,
        ColorRgba::rgb(0x1C, 0x1C, 0x21),
        ColorRgba::rgb(0x30, 0x30, 0x38),
    );

    let grid = EdgeGrid::from_frame(&frame);
    let (visual, gv, gh) = grid.as_ref().unwrap().detect_global_boxes_and_edges(&frame);
    let map = build_snap_map(visual, gv, gh, grid, &frame);
    let under = fitted_boxes_at(&map, &frame, Point::new(350.0, 260.0));

    assert!(
        under
            .iter()
            .any(|b| approx_box(b, 241.0, 211.0, 440.0, 120.0, 0.0)),
        "inner dark-mode card not found in {under:?}"
    );
    assert!(
        under
            .iter()
            .any(|b| approx_box(b, 201.0, 151.0, 520.0, 340.0, 0.0)),
        "settings panel not found in {under:?}"
    );
    assert!(under[0].rect.w * under[0].rect.h < under[1].rect.w * under[1].rect.h);
}

#[test]
fn detects_split_pane_t_junction_box() {
    let mut frame = RgbaFrame::new_filled(800, 600, ColorRgba::rgb(0x12, 0x12, 0x15));
    let border = ColorRgba::rgb(0x3A, 0x3A, 0x44);
    // Outer window border
    draw_hline(&mut frame, 20, 20, 780, border);
    draw_hline(&mut frame, 580, 20, 780, border);
    draw_vline(&mut frame, 20, 20, 581, border);
    draw_vline(&mut frame, 780, 20, 581, border);
    // Full-span top toolbar divider & vertical sidebar divider (T-junctions)
    draw_hline(&mut frame, 70, 20, 780, border);
    draw_vline(&mut frame, 220, 70, 581, border);

    let grid = EdgeGrid::from_frame(&frame);
    let map = build_snap_map(Vec::new(), Vec::new(), Vec::new(), grid, &frame);

    let sidebar = fitted_boxes_at(&map, &frame, Point::new(100.0, 250.0));
    assert!(
        sidebar
            .iter()
            .any(|b| approx_box(b, 20.0, 70.0, 201.0, 511.0, 0.0)),
        "sidebar split pane not found in {sidebar:?}"
    );

    let main_pane = fitted_boxes_at(&map, &frame, Point::new(500.0, 300.0));
    assert!(
        main_pane
            .iter()
            .any(|b| approx_box(b, 220.0, 70.0, 561.0, 511.0, 0.0)),
        "main split pane not found in {main_pane:?}"
    );
}

#[test]
fn snap_x_and_snap_y_respect_threshold() {
    let map = SnapMap {
        boxes: Vec::new(),
        v_edges: vec![0.0, 100.0, 250.0, 500.0],
        h_edges: vec![0.0, 50.0, 300.0],
        grid: None,
    };
    assert_eq!(map.snap_x(104.0, 8.0), Some(100.0));
    assert_eq!(map.snap_x(115.0, 8.0), None);
    assert_eq!(map.snap_y(46.0, 6.0), Some(50.0));
    assert_eq!(map.snap_y(180.0, 6.0), None);
}

#[cfg(target_os = "linux")]
#[test]
fn maps_logical_windows_to_scaled_frame_pixels() {
    let map = FrameMap::new(Some(Rect::new(-100.0, 0.0, 500.0, 200.0)), 1000, 400);
    assert_eq!(
        map.clip(0.0, 50.0, 100.0, 100.0),
        Some(Rect::new(200.0, 100.0, 200.0, 200.0))
    );
    let same = FrameMap::new(None, 1000, 400);
    assert_eq!(
        same.clip(10.0, 20.0, 100.0, 100.0),
        Some(Rect::new(10.0, 20.0, 100.0, 100.0))
    );
}

#[test]
fn snapped_boxes_have_the_exact_drawn_size() {
    let mut frame = RgbaFrame::new_filled(2560, 1440, ColorRgba::rgb(18, 18, 21));
    let panels = [
        (101u32, 100u32, 400u32, 300u32),
        (560, 121, 333, 251),
        (1000, 150, 601, 402),
        (1700, 139, 500, 347),
        (200, 700, 777, 505),
    ];
    for (x, y, w, h) in panels {
        draw_bordered_rect(
            &mut frame,
            x,
            y,
            w,
            h,
            ColorRgba::rgb(28, 28, 34),
            ColorRgba::rgb(80, 80, 92),
        );
    }

    let map = snap_map(&frame, Vec::new());
    for (x, y, w, h) in panels {
        let center = Point::new(x as f32 + w as f32 / 2.0, y as f32 + h as f32 / 2.0);
        let inside = fitted_boxes_at(&map, &frame, center);
        assert!(
            inside
                .iter()
                .any(|b| approx_box(b, x as f32, y as f32, w as f32, h as f32, 0.0)),
            "panel {x},{y},{w},{h} not found in {inside:?}"
        );
        assert_eq!(map.snap_x(x as f32 - 3.0, 8.0), Some(x as f32));
        assert_eq!(map.snap_x((x + w) as f32 + 3.0, 8.0), Some((x + w) as f32));
        assert_eq!(map.snap_y(y as f32 - 3.0, 8.0), Some(y as f32));
        assert_eq!(map.snap_y((y + h) as f32 + 3.0, 8.0), Some((y + h) as f32));
    }
}

#[test]
fn boxes_that_touch_the_screen_edge_keep_their_border() {
    let mut frame = RgbaFrame::new_filled(2560, 1440, ColorRgba::rgb(18, 18, 21));
    let panels = [(1280u32, 0u32, 1280u32, 1440u32), (0, 100, 500, 400)];
    for (x, y, w, h) in panels {
        draw_bordered_rect(
            &mut frame,
            x,
            y,
            w,
            h,
            ColorRgba::rgb(28, 28, 34),
            ColorRgba::rgb(80, 80, 92),
        );
    }

    let map = snap_map(&frame, Vec::new());
    for (x, y, w, h) in panels {
        let center = Point::new(x as f32 + w as f32 / 2.0, y as f32 + h as f32 / 2.0);
        let inside = fitted_boxes_at(&map, &frame, center);
        assert!(
            inside
                .iter()
                .any(|b| approx_box(b, x as f32, y as f32, w as f32, h as f32, 0.0)),
            "panel {x},{y},{w},{h} not found in {inside:?}"
        );
    }
}

#[test]
fn gaps_between_cards_stay_outside_the_box() {
    let mut frame = RgbaFrame::new_filled(1600, 900, ColorRgba::rgb(18, 18, 21));
    draw_bordered_rect(
        &mut frame,
        100,
        100,
        300,
        200,
        ColorRgba::rgb(28, 28, 34),
        ColorRgba::rgb(80, 80, 92),
    );
    draw_bordered_rect(
        &mut frame,
        404,
        100,
        300,
        200,
        ColorRgba::rgb(28, 28, 34),
        ColorRgba::rgb(80, 80, 92),
    );

    let map = snap_map(&frame, Vec::new());
    let left = fitted_boxes_at(&map, &frame, Point::new(250.0, 200.0));
    assert!(
        left.iter()
            .any(|b| approx_box(b, 100.0, 100.0, 300.0, 200.0, 0.0)),
        "left card not found in {left:?}"
    );
    let right = fitted_boxes_at(&map, &frame, Point::new(550.0, 200.0));
    assert!(
        right
            .iter()
            .any(|b| approx_box(b, 404.0, 100.0, 300.0, 200.0, 0.0)),
        "right card not found in {right:?}"
    );
}

#[test]
fn window_and_screen_edges_win_over_detected_ones() {
    assert_eq!(
        merge_edges(
            vec![0.0, 2560.0, 1203.0],
            [1201.0, 2557.0, 700.0].into_iter(),
            4.0
        ),
        vec![0.0, 700.0, 1203.0, 2560.0]
    );
}

#[test]
fn busy_pages_keep_the_window_box() {
    let mut frame = RgbaFrame::new_filled(1400, 1000, ColorRgba::rgb(18, 18, 21));
    draw_bordered_rect(
        &mut frame,
        20,
        20,
        1360,
        960,
        ColorRgba::rgb(28, 28, 34),
        ColorRgba::rgb(110, 110, 128),
    );
    for row in 0..12 {
        for col in 0..14 {
            draw_bordered_rect(
                &mut frame,
                40 + col * 94,
                40 + row * 76,
                80,
                60,
                ColorRgba::rgb(46, 46, 56),
                ColorRgba::rgb(180, 180, 200),
            );
        }
    }

    for windows in [
        vec![window(Rect::new(20.0, 20.0, 1360.0, 960.0))],
        Vec::new(),
    ] {
        let map = snap_map(&frame, windows);
        assert!(
            map.boxes
                .iter()
                .any(|b| approx_box(b, 20.0, 20.0, 1360.0, 960.0, 0.0)),
            "window box missing from {:?}",
            map.boxes
        );
        let inside = fitted_boxes_at(&map, &frame, Point::new(80.0, 70.0));
        assert!(
            inside
                .iter()
                .any(|b| approx_box(b, 20.0, 20.0, 1360.0, 960.0, 0.0)),
            "window box missing from {inside:?}"
        );
    }
}

#[cfg(target_os = "linux")]
#[test]
fn hyprland_boxes_skip_windows_on_hidden_workspaces() {
    let monitors = vec![
        serde_json::json!({"activeWorkspace": {"id": 1}, "specialWorkspace": {"id": 0}}),
        serde_json::json!({"activeWorkspace": {"id": 2}, "specialWorkspace": {"id": -98}}),
    ];
    let client = |title: &str, workspace: i64, x: i32, pinned: bool, fullscreen: i32| {
        serde_json::json!({
            "title": title,
            "mapped": true,
            "hidden": false,
            "at": [x, 0],
            "size": [100, 100],
            "workspace": {"id": workspace},
            "pinned": pinned,
            "fullscreen": fullscreen,
        })
    };
    let names = |clients: &[serde_json::Value]| -> Vec<String> {
        hyprland_boxes(clients, &monitors, &FrameMap::new(None, 1000, 400))
            .into_iter()
            .map(|b| b.label.unwrap())
            .collect()
    };

    let first = names(&[
        client("shown", 1, 0, false, 0),
        client("other", 3, 100, false, 0),
        client("under special", 2, 200, false, 0),
        client("special", -98, 300, false, 0),
        client("pinned", 3, 400, true, 0),
    ]);
    assert_eq!(first, vec!["shown", "special", "pinned"]);

    let second = names(&[
        client("behind", 1, 0, false, 0),
        client("movie", 1, 0, false, 2),
        client("maximized", -98, 0, false, 1),
        client("beside", -98, 100, false, 0),
    ]);
    assert_eq!(second, vec!["movie", "maximized", "beside"]);
}

#[test]
fn finds_a_rounded_button_from_every_spot_even_over_its_icon() {
    let mut frame = RgbaFrame::new_filled(1600, 900, ColorRgba::rgb(0, 0, 0));
    fill_round_rect(
        &mut frame,
        Rect::new(300.0, 400.0, 232.0, 40.0),
        8.0,
        ColorRgba::rgb(39, 39, 42),
    );
    fill_round_rect(
        &mut frame,
        Rect::new(301.0, 401.0, 230.0, 38.0),
        7.0,
        ColorRgba::rgb(18, 18, 19),
    );
    fill_round_rect(
        &mut frame,
        Rect::new(349.0, 409.0, 20.0, 22.0),
        3.0,
        ColorRgba::rgb(230, 230, 230),
    );
    for i in 0..6 {
        fill_round_rect(
            &mut frame,
            Rect::new(380.0 + i as f32 * 11.0, 414.0, 7.0, 12.0),
            0.0,
            ColorRgba::rgb(230, 230, 230),
        );
    }

    let map = snap_map(&frame, Vec::new());
    for x in (304..530).step_by(9) {
        for y in (404..438).step_by(4) {
            let found = fitted_boxes_at(&map, &frame, Point::new(x as f32, y as f32));
            let first = found
                .first()
                .unwrap_or_else(|| panic!("no box found at {x},{y}"));
            assert!(
                approx_box(first, 300.0, 400.0, 232.0, 40.0, 1.0),
                "button not found at {x},{y}: found {:?}",
                first.rect
            );
        }
    }
}

#[test]
fn finds_pill_shaped_and_round_boxes() {
    let mut frame = RgbaFrame::new_filled(1600, 900, ColorRgba::rgb(24, 24, 27));
    let boxes = [
        (200.0f32, 200.0f32, 180.0f32, 36.0f32, 18.0f32),
        (500.0, 200.0, 44.0, 44.0, 22.0),
        (700.0, 200.0, 64.0, 24.0, 12.0),
        (200.0, 400.0, 420.0, 140.0, 24.0),
    ];
    for (x, y, w, h, radius) in boxes {
        fill_round_rect(
            &mut frame,
            Rect::new(x, y, w, h),
            radius,
            ColorRgba::rgb(39, 39, 42),
        );
    }

    let map = snap_map(&frame, Vec::new());
    for (x, y, w, h, _radius) in boxes {
        let cy = y + h / 2.0;
        for spot in [Point::new(x + w / 2.0, cy), Point::new(x + 4.0, cy)] {
            let found = fitted_boxes_at(&map, &frame, spot);
            let first = found
                .first()
                .unwrap_or_else(|| panic!("no box found at {spot:?}"));
            assert!(
                approx_box(first, x, y, w, h, 1.0),
                "box {x},{y},{w},{h} not found at {spot:?}: found {:?}",
                first.rect
            );
        }
    }
}

#[test]
fn faint_boxes_are_found() {
    let mut frame = RgbaFrame::new_filled(1600, 900, ColorRgba::rgb(24, 24, 24));
    fill_round_rect(
        &mut frame,
        Rect::new(300.0, 300.0, 200.0, 60.0),
        10.0,
        ColorRgba::rgb(30, 30, 30),
    );

    let map = snap_map(&frame, Vec::new());
    let found = fitted_boxes_at(&map, &frame, Point::new(400.0, 330.0));
    let first = found
        .first()
        .unwrap_or_else(|| panic!("no box found at 400,330"));
    assert!(
        approx_box(first, 300.0, 300.0, 200.0, 60.0, 1.0),
        "faint box not found: {:?}",
        first.rect
    );
}
