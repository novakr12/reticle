use super::*;
use reticle_core::detect::BoxSource;

fn send(
    tool: ToolKind,
    crop: Rect,
    state: &mut CanvasState,
    event: mouse::Event,
    cursor: mouse::Cursor,
) -> Option<Message> {
    let frame = Arc::new(RgbaFrame::new_filled(400, 300, ColorRgba::BLACK));
    let doc = Document::new(Some(crop));
    send_over(
        &frame,
        &SnapMap::default(),
        &doc,
        tool,
        state,
        event,
        cursor,
    )
}

fn send_over(
    base_frame: &Arc<RgbaFrame>,
    snap_map: &SnapMap,
    doc: &Document,
    tool: ToolKind,
    state: &mut CanvasState,
    event: mouse::Event,
    cursor: mouse::Cursor,
) -> Option<Message> {
    let program = ReticleCanvas {
        base_frame,
        snap_map,
        snap_enabled: true,
        color_mode: false,
        doc,
        active_tool: tool,
        active_color: ColorRgba::RED,
        stroke_width: 4.0,
        selected_annotation: None,
        pending_text_pos: None,
        beautify: false,
        frame_radius: 12.0,
        hover_box_anim: None,
        bars_hidden: false,
    };
    let bounds = Rectangle::with_size(Size::new(400.0, 300.0));
    canvas::Program::update(&program, state, &Event::Mouse(event), bounds, cursor)
        .and_then(|action| action.into_inner().0)
}

#[test]
fn releasing_over_a_button_or_outside_ends_the_drag() {
    for cursor in [
        mouse::Cursor::Unavailable,
        mouse::Cursor::Available(IcedPoint::new(900.0, 100.0)),
    ] {
        let mut state = CanvasState {
            drag: Some(DragState::DrawingShape {
                start: Point::new(10.0, 10.0),
                current: Point::new(80.0, 60.0),
            }),
            ..CanvasState::default()
        };
        let message = send(
            ToolKind::Censor,
            Rect::new(0.0, 0.0, 400.0, 300.0),
            &mut state,
            mouse::Event::ButtonReleased(mouse::Button::Left),
            cursor,
        );
        assert!(matches!(
            message,
            Some(Message::AddAnnotation(AnnotationKind::Censor { rect }))
                if rect == Rect::new(10.0, 10.0, 70.0, 50.0)
        ));
        assert!(state.drag.is_none());
    }
}

#[test]
fn drag_follows_the_pointer_over_a_bar_and_past_the_edge() {
    for (cursor, end) in [
        (
            mouse::Cursor::Levitating(IcedPoint::new(200.0, 290.0)),
            Point::new(200.0, 290.0),
        ),
        (
            mouse::Cursor::Available(IcedPoint::new(900.0, 100.0)),
            Point::new(400.0, 100.0),
        ),
    ] {
        let start = Point::new(10.0, 10.0);
        let mut state = CanvasState {
            drag: Some(DragState::DrawingShape {
                start,
                current: Point::new(80.0, 60.0),
            }),
            ..CanvasState::default()
        };
        let mut send_censor = |event| {
            send(
                ToolKind::Censor,
                Rect::new(0.0, 0.0, 400.0, 300.0),
                &mut state,
                event,
                cursor,
            )
        };
        let position = cursor.land().position().unwrap();
        send_censor(mouse::Event::CursorMoved { position });
        let message = send_censor(mouse::Event::ButtonReleased(mouse::Button::Left));
        assert!(matches!(
            message,
            Some(Message::AddAnnotation(AnnotationKind::Censor { rect }))
                if rect == Rect::from_points(start, end)
        ));
    }
}

#[test]
fn the_hovered_box_is_fitted_to_the_picture() {
    let mut frame = RgbaFrame::new_filled(400, 300, ColorRgba::BLACK);
    let cards = [
        Rect::new(51.0, 41.0, 300.0, 220.0),
        Rect::new(101.0, 91.0, 120.0, 80.0),
    ];
    for (card, shade) in cards.iter().zip([90, 180]) {
        for y in card.y as usize..card.bottom() as usize {
            for x in card.x as usize..card.right() as usize {
                let at = (y * 400 + x) * 4;
                frame.pixels[at..at + 3].fill(shade);
            }
        }
    }
    let mut snap_map = SnapMap::default();
    snap_map.boxes = [cards[1], cards[0]]
        .map(|card| DetectedBox {
            rect: card.translate(2.0, 2.0),
            label: None,
            source: BoxSource::UiElement,
            fitted: false,
        })
        .into();

    let frame = Arc::new(frame);
    let doc = Document::new(None);
    let position = IcedPoint::new(150.0, 120.0);
    let mut state = CanvasState::default();
    let mut hovered_after = |event| {
        send_over(
            &frame,
            &snap_map,
            &doc,
            ToolKind::Select,
            &mut state,
            event,
            mouse::Cursor::Available(position),
        );
        state.last_reported_hover_box
    };
    let wheel_up = mouse::Event::WheelScrolled {
        delta: mouse::ScrollDelta::Lines { x: 0.0, y: 1.0 },
    };
    assert_eq!(
        hovered_after(mouse::Event::CursorMoved { position }),
        Some(cards[1])
    );
    assert_eq!(hovered_after(wheel_up), Some(cards[0]));
}

#[test]
fn clicks_outside_the_selection_add_nothing() {
    for tool in ToolKind::ALL.into_iter().filter(|t| *t != ToolKind::Select) {
        let reacts_at = |x, y| {
            let mut state = CanvasState::default();
            let message = send(
                tool,
                Rect::new(100.0, 100.0, 100.0, 100.0),
                &mut state,
                mouse::Event::ButtonPressed(mouse::Button::Left),
                mouse::Cursor::Available(IcedPoint::new(x, y)),
            );
            message.is_some() || state.drag.is_some()
        };
        assert!(!reacts_at(20.0, 20.0), "{tool:?}");
        assert!(reacts_at(150.0, 150.0), "{tool:?}");
    }
}

#[test]
fn shapes_stay_inside_the_selection() {
    let mut state = CanvasState::default();
    let mut press_and_drag = |event, at| {
        send(
            ToolKind::Censor,
            Rect::new(100.0, 100.0, 100.0, 100.0),
            &mut state,
            event,
            mouse::Cursor::Available(at),
        )
    };
    press_and_drag(
        mouse::Event::ButtonPressed(mouse::Button::Left),
        IcedPoint::new(95.0, 95.0),
    );
    press_and_drag(
        mouse::Event::CursorMoved {
            position: IcedPoint::new(300.0, 250.0),
        },
        IcedPoint::new(300.0, 250.0),
    );
    let message = press_and_drag(
        mouse::Event::ButtonReleased(mouse::Button::Left),
        IcedPoint::new(300.0, 250.0),
    );
    assert!(matches!(
        message,
        Some(Message::AddAnnotation(AnnotationKind::Censor { rect }))
            if rect == Rect::new(100.0, 100.0, 100.0, 100.0)
    ));
}

#[test]
fn dragging_along_the_outside_edge_adds_nothing() {
    let mut state = CanvasState::default();
    let mut drag_at = |event, y| {
        send(
            ToolKind::Censor,
            Rect::new(100.0, 100.0, 100.0, 100.0),
            &mut state,
            event,
            mouse::Cursor::Available(IcedPoint::new(95.0, y)),
        )
    };
    drag_at(mouse::Event::ButtonPressed(mouse::Button::Left), 120.0);
    let position = IcedPoint::new(95.0, 180.0);
    drag_at(mouse::Event::CursorMoved { position }, 180.0);
    let message = drag_at(mouse::Event::ButtonReleased(mouse::Button::Left), 180.0);
    assert!(matches!(message, Some(Message::ShowBars)));
}

#[test]
fn a_moved_edit_stays_inside_the_selection() {
    let frame = Arc::new(RgbaFrame::new_filled(400, 300, ColorRgba::BLACK));
    let snap_map = SnapMap::default();
    let mut doc = Document::new(Some(Rect::new(100.0, 100.0, 100.0, 100.0)));
    doc.push_annotation(
        ColorRgba::RED,
        4.0,
        AnnotationKind::Censor {
            rect: Rect::new(120.0, 120.0, 30.0, 30.0),
        },
    );
    let mut state = CanvasState::default();
    let mut drive = |event, at| {
        send_over(
            &frame,
            &snap_map,
            &doc,
            ToolKind::Select,
            &mut state,
            event,
            mouse::Cursor::Available(at),
        )
    };
    drive(
        mouse::Event::ButtonPressed(mouse::Button::Left),
        IcedPoint::new(130.0, 130.0),
    );
    drive(
        mouse::Event::CursorMoved {
            position: IcedPoint::new(390.0, 20.0),
        },
        IcedPoint::new(390.0, 20.0),
    );
    let message = drive(
        mouse::Event::ButtonReleased(mouse::Button::Left),
        IcedPoint::new(390.0, 20.0),
    );
    assert!(matches!(
        message,
        Some(Message::TranslateAnnotation { dx, dy, .. })
            if dx == 50.0 && dy == -20.0
    ));
}

#[test]
fn a_resize_below_the_smallest_size_keeps_the_selection() {
    let crop = Rect::new(100.0, 100.0, 100.0, 100.0);
    for handle in ResizeHandle::ALL {
        let released_near_the_far_side = |gap: f32| {
            let mut state = CanvasState::default();
            let from = handle.position(crop);
            let far = Point::new(300.0 - from.x, 300.0 - from.y);
            let to = Point::new(
                far.x + gap * (from.x - far.x).signum(),
                far.y + gap * (from.y - far.y).signum(),
            );
            let mut at = |event, p: Point| {
                let cursor = mouse::Cursor::Available(IcedPoint::new(p.x, p.y));
                send(ToolKind::Select, crop, &mut state, event, cursor)
            };
            at(mouse::Event::ButtonPressed(mouse::Button::Left), from);
            let position = IcedPoint::new(to.x, to.y);
            at(mouse::Event::CursorMoved { position }, to);
            at(mouse::Event::ButtonReleased(mouse::Button::Left), to)
        };
        assert!(
            matches!(released_near_the_far_side(3.0), Some(Message::ShowBars)),
            "{handle:?}"
        );
        assert!(
            matches!(
                released_near_the_far_side(10.0),
                Some(Message::SetCrop(Some(r))) if r.w.min(r.h) == 10.0
            ),
            "{handle:?}"
        );
    }
}

#[test]
fn a_tiny_drag_selects_nothing() {
    let frame = Arc::new(RgbaFrame::new_filled(400, 300, ColorRgba::BLACK));
    let doc = Document::new(None);
    let released_at = |x, y| {
        let mut state = CanvasState::default();
        let mut at = |event, position| {
            send_over(
                &frame,
                &SnapMap::default(),
                &doc,
                ToolKind::Select,
                &mut state,
                event,
                mouse::Cursor::Available(position),
            )
        };
        at(
            mouse::Event::ButtonPressed(mouse::Button::Left),
            IcedPoint::new(50.0, 50.0),
        );
        let position = IcedPoint::new(x, y);
        at(mouse::Event::CursorMoved { position }, position);
        at(mouse::Event::ButtonReleased(mouse::Button::Left), position)
    };
    assert!(matches!(released_at(52.0, 53.0), Some(Message::ShowBars)));
    assert!(matches!(released_at(150.0, 53.0), Some(Message::ShowBars)));
    assert!(matches!(
        released_at(150.0, 90.0),
        Some(Message::SetCrop(Some(r))) if r == Rect::new(50.0, 50.0, 100.0, 40.0)
    ));
}

#[test]
fn a_right_click_during_a_drag_only_ends_the_drag() {
    let crop = Rect::new(100.0, 100.0, 100.0, 100.0);
    let mut state = CanvasState {
        drag: Some(DragState::MovingCrop {
            start: Point::new(150.0, 150.0),
            orig: crop,
            current: crop.translate(20.0, 0.0),
        }),
        ..CanvasState::default()
    };
    let cursor = mouse::Cursor::Available(IcedPoint::new(170.0, 150.0));
    let pressed = send(
        ToolKind::Select,
        crop,
        &mut state,
        mouse::Event::ButtonPressed(mouse::Button::Right),
        cursor,
    );
    assert!(matches!(pressed, Some(Message::ShowBars)));
    assert!(state.drag.is_none());
    let released = send(
        ToolKind::Select,
        crop,
        &mut state,
        mouse::Event::ButtonReleased(mouse::Button::Left),
        cursor,
    );
    assert!(released.is_none());
}

#[test]
fn constrain_square_matches_max_axis() {
    let start = Point::new(10.0, 20.0);
    let p = constrain_square(start, Point::new(60.0, 40.0));
    assert!((p.x - 60.0).abs() < 1e-3);
    assert!((p.y - 70.0).abs() < 1e-3);

    let neg = constrain_square(start, Point::new(0.0, -30.0));
    assert!((neg.x - (-40.0)).abs() < 1e-3);
    assert!((neg.y - (-30.0)).abs() < 1e-3);
}

#[test]
fn constrain_angle_45_snaps_near_cardinal_and_diagonal() {
    let start = Point::new(0.0, 0.0);
    let horiz = constrain_angle_45(start, Point::new(100.0, 5.0));
    assert!(horiz.y.abs() < 1e-2);
    assert!(horiz.x > 99.0);

    let diag = constrain_angle_45(start, Point::new(50.0, 46.0));
    assert!((diag.x - diag.y).abs() < 1e-2);
}

#[test]
fn shift_drag_near_edge_keeps_square_and_45_degree_angle() {
    let frame = Rect::new(0.0, 0.0, 1920.0, 1080.0);
    let start = Point::new(100.0, 800.0);

    let sq = constrain_square_in(start, Point::new(600.0, 900.0), frame);
    assert!((sq.x - 380.0).abs() < 1e-3);
    assert!((sq.y - 1080.0).abs() < 1e-3);
    assert!(((sq.x - start.x).abs() - (sq.y - start.y).abs()).abs() < 1e-3);

    let diag = constrain_angle_45_in(start, Point::new(600.0, 1280.0), frame);
    assert!((diag.x - 380.0).abs() < 1e-2);
    assert!((diag.y - 1080.0).abs() < 1e-2);
    assert!(((diag.x - start.x).abs() - (diag.y - start.y).abs()).abs() < 1e-2);
}

#[test]
fn x_key_copies_hovered_color_on_non_latin_layout() {
    let frame = Arc::new(RgbaFrame::new_filled(
        100,
        100,
        ColorRgba::rgb(0x12, 0x34, 0x56),
    ));
    let doc = Document::new(None);
    let snap_map = SnapMap::default();
    let program = ReticleCanvas {
        base_frame: &frame,
        snap_map: &snap_map,
        snap_enabled: true,
        color_mode: true,
        doc: &doc,
        active_tool: ToolKind::Select,
        active_color: ColorRgba::RED,
        stroke_width: 4.0,
        selected_annotation: None,
        pending_text_pos: None,
        beautify: false,
        frame_radius: 12.0,
        hover_box_anim: None,
        bars_hidden: false,
    };
    assert!(program.bar_obstacles(Size::new(100.0, 100.0)).is_empty());

    let mut state = CanvasState {
        last_hover_img: Some(Point::new(10.0, 10.0)),
        ..CanvasState::default()
    };
    let event = Event::Keyboard(iced::keyboard::Event::KeyPressed {
        key: iced::keyboard::Key::Character("џ".into()),
        modified_key: iced::keyboard::Key::Character("џ".into()),
        physical_key: iced::keyboard::key::Physical::Code(iced::keyboard::key::Code::KeyX),
        location: iced::keyboard::Location::Standard,
        modifiers: iced::keyboard::Modifiers::empty(),
        text: None,
        repeat: false,
    });
    let bounds = Rectangle::with_size(Size::new(100.0, 100.0));
    let msg = canvas::Program::update(
        &program,
        &mut state,
        &event,
        bounds,
        mouse::Cursor::Unavailable,
    )
    .and_then(|action| action.into_inner().0);
    assert!(matches!(msg, Some(Message::CopyHexValue(ref hex)) if hex == "#123456"));
}
