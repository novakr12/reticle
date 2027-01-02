use super::platform::on_monitor;
use super::*;

fn test_app(config: Config) -> App {
    let frame = RgbaFrame::new_filled(400, 300, ColorRgba::BLACK);
    let ctx = LaunchContext {
        initial_crop: Some(frame.full_rect()),
        frame: Arc::new(frame),
        config,
        save_path: None,
        is_overlay: false,
        remember_region: false,
        monitor: None,
        record: None,
        color_picker: false,
    };
    App::new(ctx, None).0
}

fn test_overlay(config: Config) -> App {
    let frame = RgbaFrame::new_filled(400, 300, ColorRgba::BLACK);
    let ctx = LaunchContext {
        initial_crop: None,
        frame: Arc::new(frame),
        config,
        save_path: None,
        is_overlay: true,
        remember_region: true,
        monitor: None,
        record: None,
        color_picker: false,
    };
    App::new(ctx, None).0
}

fn unmapped_key() -> keyboard::key::Physical {
    keyboard::key::Physical::Unidentified(keyboard::key::NativeCode::Unidentified)
}

#[test]
fn the_window_opens_in_the_middle_of_the_captured_monitor() {
    let size = iced::Size::new(1000.0, 800.0);
    let window::Position::SpecificWith(place) =
        on_monitor(Rect::new(-1920.0, 100.0, 1920.0, 1080.0))
    else {
        panic!("no position");
    };
    let scale = reticle_core::capture::primary_scale();
    assert_eq!(
        place(size, iced::Size::new(2560.0, 1440.0)),
        iced::Point::new(-960.0 / scale - 500.0, 640.0 / scale - 400.0)
    );
}

fn app_with_typed_label() -> App {
    let mut app = test_app(Config::default());
    for message in [
        Message::SelectTool(ToolKind::Text),
        Message::BeginTextInput(Point::new(20.0, 30.0)),
        Message::TextInputChanged("hello".to_string()),
    ] {
        let _ = app.update(message);
    }
    app
}

#[test]
fn typed_label_is_kept_by_exports_and_tool_changes() {
    for message in [
        Message::CopyAndExit,
        Message::SaveImage,
        Message::PinImage,
        Message::SelectTool(ToolKind::Arrow),
    ] {
        let mut app = app_with_typed_label();
        let _ = app.update(message);
        assert!(app.pending_text.is_none());
        assert!(matches!(
            &app.doc.annotations[..],
            [ann] if matches!(&ann.kind, AnnotationKind::Text { content, .. } if content == "hello")
        ));
    }

    let mut app = app_with_typed_label();
    let _ = app.update(Message::CancelTextInput);
    assert!(app.pending_text.is_none() && app.doc.annotations.is_empty());
}

#[test]
fn selection_and_saved_picture_have_the_same_whole_size() {
    let mut app = test_app(Config::default());
    let dragged = Rect::from_points(Point::new(10.4, 10.4), Point::new(110.2, 60.3));
    let _ = app.update(Message::SetCrop(Some(dragged)));
    assert_eq!(app.doc.crop, Some(Rect::new(10.0, 10.0, 100.0, 50.0)));
    let saved = render::render_export(
        &app.base_frame,
        app.effective_crop(),
        &[],
        ExportStyle::default(),
    );
    assert_eq!((saved.width, saved.height), (100, 50));
}

#[test]
fn ocr_text_opens_a_box_that_escape_closes() {
    let mut app = test_app(Config::default());
    let _ = app.update(Message::OcrFinished(Ok("helo".to_string())));
    assert!(app.ocr_box.is_some());
    let _ = app.handle_key_pressed(
        Key::Named(Named::Escape),
        unmapped_key(),
        keyboard::Modifiers::empty(),
    );
    assert!(app.ocr_box.is_none());
}

#[test]
fn keys_typed_while_the_ocr_box_is_open_do_nothing_else() {
    let mut app = test_app(Config::default());
    let _ = app.update(Message::OcrFinished(Ok("helo".to_string())));
    let tool = app.active_tool;
    for pressed in [
        Key::Character("o".into()),
        Key::Named(Named::Delete),
        Key::Character("c".into()),
    ] {
        let _ = app.handle_key_pressed(pressed, unmapped_key(), keyboard::Modifiers::empty());
        assert!(!app.busy_ocr);
        assert!(app.ocr_box.is_some());
        assert!(app.doc.annotations.is_empty());
        assert_eq!(app.active_tool, tool);
    }
}

#[test]
fn a_label_is_finished_before_ocr_and_not_started_during_it() {
    let mut app = app_with_typed_label();
    let _ = app.update(Message::OcrRegion);
    assert!(app.busy_ocr && app.pending_text.is_none());
    assert_eq!(app.doc.annotations.len(), 1);
    let _ = app.update(Message::BeginTextInput(Point::new(20.0, 30.0)));
    assert!(app.pending_text.is_none());
}

#[test]
fn the_ocr_box_stays_next_to_the_area_that_was_read() {
    let mut app = test_app(Config::default());
    let read = Rect::new(10.0, 10.0, 50.0, 40.0);
    let _ = app.update(Message::SetCrop(Some(read)));
    let _ = app.update(Message::OcrRegion);
    let _ = app.update(Message::SetCrop(Some(Rect::new(200.0, 200.0, 50.0, 40.0))));
    assert_eq!(app.ocr_area, read);
}

#[test]
fn text_recognition_never_sees_what_is_hidden() {
    let hidden = Rect::new(100.0, 60.0, 80.0, 40.0);
    for tool in ["censor", "pixelate", "blur"] {
        let kind = match tool {
            "censor" => AnnotationKind::Censor { rect: hidden },
            "pixelate" => AnnotationKind::Pixelate {
                rect: hidden,
                block_size: 16,
            },
            _ => AnnotationKind::Blur {
                rect: hidden,
                radius: 16,
            },
        };
        let mut app = test_app(Config::default());
        let mut stripes = RgbaFrame::new_filled(400, 300, ColorRgba::BLACK);
        for (at, pixel) in stripes.pixels.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            pixel[..3].fill(if at % 4 < 2 { 0 } else { 255 });
        }
        app.base_frame = Arc::new(stripes);
        let _ = app.update(Message::SetCrop(Some(Rect::new(80.0, 40.0, 200.0, 100.0))));
        let _ = app.update(Message::AddAnnotation(kind));
        let _ = app.update(Message::AddAnnotation(AnnotationKind::Rect {
            rect: Rect::new(200.0, 60.0, 40.0, 40.0),
        }));

        let picture = app.ocr_picture()();
        assert_eq!((picture.width, picture.height), (200, 100));
        for y in 0..100 {
            for x in 0..200 {
                let seen = picture.pixel_at(x, y).unwrap();
                let original = app.base_frame.pixel_at(x + 80, y + 40).unwrap();
                let at = Point::new((x + 80) as f32 + 0.5, (y + 40) as f32 + 0.5);
                if hidden.contains(at) {
                    assert!(seen[0] < 192, "{tool} shows {x}, {y}");
                } else {
                    assert_eq!(seen, original, "{tool} changed {x}, {y}");
                }
            }
        }
    }
}

#[test]
fn ocr_failure_leaves_the_box_closed_with_an_error_toast() {
    let mut app = test_app(Config::default());
    let _ = app.update(Message::OcrFinished(Err("No text detected".to_string())));
    assert!(app.ocr_box.is_none());
    assert!(
        app.toast
            .as_ref()
            .is_some_and(|t| t.is_error && t.text == "No text detected")
    );
}

#[test]
fn keys_typed_into_a_label_do_nothing_else() {
    let mut app = app_with_typed_label();
    let _ = app.update(Message::AddAnnotation(AnnotationKind::Censor {
        rect: Rect::new(10.0, 10.0, 20.0, 20.0),
    }));
    app.selected_annotation = Some(app.doc.annotations[0].id);
    let tool = app.active_tool;
    for key in [
        Key::Character("c".into()),
        Key::Character("o".into()),
        Key::Character("s".into()),
        Key::Named(Named::Backspace),
        Key::Named(Named::Delete),
        Key::Named(Named::Enter),
    ] {
        let _ = app.handle_key_pressed(key, unmapped_key(), keyboard::Modifiers::empty());
    }
    assert!(
        app.pending_text
            .as_ref()
            .is_some_and(|(_, typed)| typed == "hello")
    );
    assert_eq!(app.doc.annotations.len(), 1);
    assert_eq!(app.active_tool, tool);
    assert!(!app.busy_ocr);
    assert!(!app.busy_export);
    assert!(app.snap_enabled);
}

#[test]
fn a_failed_export_keeps_the_editor_open() {
    for result in [
        Message::ExportFinished {
            result: Err("disk full".to_string()),
            exit_after: true,
        },
        Message::PinFinished(Err("disk full".to_string())),
    ] {
        let mut app = test_app(Config::default());
        let _ = app.update(Message::AddAnnotation(AnnotationKind::Censor {
            rect: Rect::new(10.0, 10.0, 20.0, 20.0),
        }));
        app.busy_export = true;
        let task = app.update(result);
        assert_eq!(task.units(), 0);
        assert!(!app.busy_export);
        let toast = app.toast.as_ref().expect("a toast");
        assert!(toast.is_error);
        assert_eq!(toast.text, "disk full");
        assert_eq!(app.doc.annotations.len(), 1);
    }
    let mut app = test_app(Config::default());
    let task = app.update(Message::ExportFinished {
        result: Ok(ExportSuccess {
            message: "Saved".to_string(),
            warning: None,
        }),
        exit_after: true,
    });
    assert_eq!(task.units(), 1);
}

fn draw(app: &mut App) {
    let _ = app.update(Message::AddAnnotation(AnnotationKind::Censor {
        rect: Rect::new(10.0, 10.0, 20.0, 20.0),
    }));
}

fn exits(app: &mut App, message: Message) -> bool {
    app.update(message).units() == 1
}

fn hold_key(
    app: &mut App,
    key: Key,
    code: keyboard::key::Code,
    modifiers: keyboard::Modifiers,
    status: iced::event::Status,
) -> bool {
    let event = iced::Event::Keyboard(keyboard::Event::KeyPressed {
        modified_key: key.clone(),
        key,
        physical_key: keyboard::key::Physical::Code(code),
        location: keyboard::Location::Standard,
        modifiers,
        text: None,
        repeat: false,
    });
    let message = editor_event(event, status, window::Id::unique());
    exits(app, message.expect("the press is handled"))
}

fn release_key(app: &mut App, key: Key, code: keyboard::key::Code) {
    let event = iced::Event::Keyboard(keyboard::Event::KeyReleased {
        modified_key: key.clone(),
        key,
        physical_key: keyboard::key::Physical::Code(code),
        location: keyboard::Location::Standard,
        modifiers: keyboard::Modifiers::empty(),
    });
    let message = editor_event(event, iced::event::Status::Captured, window::Id::unique());
    let _ = app.update(message.expect("the release is always handled"));
}

fn hold_escape(app: &mut App) -> bool {
    hold_key(
        app,
        Key::Named(Named::Escape),
        keyboard::key::Code::Escape,
        keyboard::Modifiers::empty(),
        iced::event::Status::Captured,
    )
}

fn release_escape(app: &mut App) {
    release_key(app, Key::Named(Named::Escape), keyboard::key::Code::Escape);
}

fn escape_exits(app: &mut App) -> bool {
    let exits = hold_escape(app);
    release_escape(app);
    exits
}

fn saved(result: Result<&str, &str>) -> Message {
    Message::ExportFinished {
        result: result
            .map(|msg| ExportSuccess {
                message: msg.to_string(),
                warning: None,
            })
            .map_err(str::to_string),
        exit_after: false,
    }
}

#[test]
fn escape_exits_at_once_when_nothing_is_drawn() {
    assert!(escape_exits(&mut test_app(Config::default())));
    let mut app = test_app(Config::default());
    draw(&mut app);
    let _ = app.update(Message::Undo);
    assert!(escape_exits(&mut app));

    let mut app = test_app(Config::default());
    draw(&mut app);
    let _ = app.update(Message::SaveImage);
    let _ = app.update(saved(Ok("Saved")));
    let _ = app.update(Message::Undo);
    assert!(escape_exits(&mut app));
}

#[test]
fn escape_and_cancel_ask_before_discarding_edits() {
    for ask in [escape_exits, |app: &mut App| exits(app, Message::Cancel)] {
        let mut app = test_app(Config::default());
        draw(&mut app);
        app.bars_hidden = true;
        assert!(!ask(&mut app));
        assert!(
            app.toast
                .as_ref()
                .is_some_and(|t| t.text == DISCARD_QUESTION)
        );
        assert!(!app.bars_hidden);
        assert_eq!(app.doc.annotations.len(), 1);
        assert!(ask(&mut app));
    }
}

#[test]
fn a_held_escape_never_discards_edits() {
    let mut app = app_with_typed_label();
    draw(&mut app);
    for _ in 0..5 {
        assert!(!hold_escape(&mut app));
    }
    assert!(app.pending_text.is_none() && app.toast.is_none());
    release_escape(&mut app);
    for _ in 0..5 {
        assert!(!hold_escape(&mut app));
    }
    let lost_focus = editor_event(
        iced::Event::Window(window::Event::Unfocused),
        iced::event::Status::Ignored,
        window::Id::unique(),
    );
    let _ = app.update(lost_focus.expect("losing focus ends the hold"));
    assert!(hold_escape(&mut app));
}

#[test]
fn an_old_question_does_not_count_as_the_first_press() {
    let mut app = test_app(Config::default());
    draw(&mut app);
    assert!(!escape_exits(&mut app));
    app.toast.as_mut().unwrap().expires_at = Instant::now();
    assert!(!escape_exits(&mut app));
    assert!(escape_exits(&mut app));

    let mut app = test_app(Config::default());
    draw(&mut app);
    assert!(!escape_exits(&mut app));
    let _ = app.update(Message::ToggleSnap);
    assert!(!escape_exits(&mut app));
}

#[test]
fn editing_or_saving_after_the_question_asks_again() {
    for act in [draw, |app: &mut App| {
        let _ = app.update(Message::SaveImage);
    }] {
        let mut app = test_app(Config::default());
        draw(&mut app);
        assert!(!escape_exits(&mut app));
        act(&mut app);
        assert!(!escape_exits(&mut app));
        assert!(escape_exits(&mut app));
    }
}

#[test]
fn only_a_finished_export_makes_edits_safe() {
    for start in [Message::SaveImage, Message::CopyAndExit] {
        let mut app = test_app(Config::default());
        draw(&mut app);
        let _ = app.update(start);
        assert!(app.busy_export);
        assert!(!escape_exits(&mut app));
        app.toast = None;
        let _ = app.update(saved(Err("disk full")));
        assert!(!escape_exits(&mut app));
        app.toast = None;
        let _ = app.update(Message::SaveImage);
        let _ = app.update(saved(Ok("Saved")));
        assert!(escape_exits(&mut app));
    }
}

#[test]
fn an_edit_made_during_a_save_is_still_unsaved() {
    let mut app = test_app(Config::default());
    draw(&mut app);
    let _ = app.update(Message::SaveImage);
    draw(&mut app);
    let _ = app.update(saved(Ok("Saved")));
    assert!(!escape_exits(&mut app));
    app.toast = None;
    let _ = app.update(Message::Undo);
    assert!(escape_exits(&mut app));
}

#[test]
fn escape_in_the_label_prompt_only_closes_the_prompt() {
    let mut app = app_with_typed_label();
    draw(&mut app);
    assert!(!escape_exits(&mut app));
    assert!(app.pending_text.is_none());
    assert!(app.toast.is_none());
    assert_eq!(app.doc.annotations.len(), 1);
}

#[test]
fn cancel_keeps_a_label_that_is_still_being_typed() {
    let mut app = app_with_typed_label();
    assert!(!exits(&mut app, Message::Cancel));
    assert_eq!(app.doc.annotations.len(), 1);
    assert!(exits(&mut app, Message::Cancel));
}

#[test]
fn closing_the_window_goes_through_the_question() {
    assert!(!window_settings(false, 800, 600, None).exit_on_close_request);
}

#[test]
fn the_preview_hides_and_shows_an_area_with_undo_and_redo() {
    let mut app = test_app(Config::default());
    let white = ColorRgba::rgb(255, 255, 255);
    app.base_frame = Arc::new(RgbaFrame::new_filled(400, 300, white));
    app.rebuild_display_handle();
    let shown = |app: &App| match &app.display_tiles[0][0].handle {
        image::Handle::Rgba { pixels, width, .. } => {
            let at = (20 * *width as usize + 20) * 4;
            pixels[at]
        }
        _ => panic!("no pixels"),
    };
    assert_eq!(shown(&app), 255);
    for (message, red) in [
        (
            Message::AddAnnotation(AnnotationKind::Censor {
                rect: Rect::new(10.0, 10.0, 20.0, 20.0),
            }),
            0,
        ),
        (Message::Undo, 255),
        (Message::Redo, 0),
        (Message::ClearAnnotations, 255),
        (Message::Undo, 0),
    ] {
        let _ = app.update(message);
        assert_eq!(shown(&app), red);
    }
}

#[test]
fn damaged_settings_are_reported_in_the_editor() {
    assert!(test_app(Config::default()).toast.is_none());
    let app = test_app(Config {
        damaged_file: Some(PathBuf::from("config.json.corrupt")),
        ..Config::default()
    });
    assert!(
        app.toast
            .is_some_and(|t| t.is_error && t.text.contains("config.json.corrupt"))
    );
}

#[test]
fn tool_slot_geometry_is_monotonic_and_matches_widths() {
    let mut prev_end = -TOOL_SPACING;
    for (idx, tool) in ToolKind::ALL.into_iter().enumerate() {
        let (x, w) = tool_slot_geometry(tool);
        assert!((w - TOOL_SLOT_WIDTHS[idx]).abs() < 1e-4);
        assert!((x - (prev_end + TOOL_SPACING)).abs() < 1e-4);
        prev_end = x + w;
    }
}

#[test]
fn damp_towards_and_damp_rect_converge_and_snap() {
    let mid = damp_towards(0.0, 100.0, 0.5, 0.25);
    assert!((mid - 50.0).abs() < 1e-4);
    assert_eq!(damp_towards(99.8, 100.0, 0.5, 0.25), 100.0);

    let a = Rect::new(0.0, 0.0, 100.0, 50.0);
    let b = Rect::new(20.0, 10.0, 200.0, 90.0);
    let stepped = damp_rect(a, b, 0.5, 0.35);
    assert!((stepped.x - 10.0).abs() < 1e-4);
    assert!((stepped.w - 150.0).abs() < 1e-4);
    assert!(!rects_close(stepped, b, 0.35));

    let almost = Rect::new(19.9, 10.1, 200.2, 89.8);
    assert!(rects_close(almost, b, 0.35));
    assert_eq!(damp_rect(almost, b, 0.5, 0.35), b);
}

#[test]
fn slice_frame_into_tiles_covers_exact_dimensions_under_sync_cap() {
    const MAX_SYNC_BYTES: usize = 2 * 1024 * 1024;
    for (fw, fh) in [(2560, 1440), (100, 75), (513, 513)] {
        let frame = RgbaFrame::new_filled(fw, fh, ColorRgba::BLUE);
        let rows = slice_frame_into_tiles(&frame);
        let mut total_h = 0u32;
        for r in &rows {
            let mut row_w = 0u32;
            let row_h = r[0].h;
            for tile in r {
                assert_eq!(tile.h, row_h);
                let bytes = (tile.w as usize) * (tile.h as usize) * 4;
                assert!(bytes < MAX_SYNC_BYTES, "tile {bytes} bytes exceeds 2MB cap");
                row_w += tile.w;
            }
            assert_eq!(row_w, fw);
            total_h += row_h;
        }
        assert_eq!(total_h, fh);
    }
}

#[test]
fn non_latin_layout_triggers_shortcuts_via_physical_key() {
    let mut app = test_app(Config::default());
    let _ = app.handle_key_pressed(
        Key::Character("ц".into()),
        keyboard::key::Physical::Code(keyboard::key::Code::KeyC),
        keyboard::Modifiers::empty(),
    );
    assert_eq!(app.active_tool, ToolKind::Censor);

    let _ = app.handle_key_pressed(
        Key::Character("с".into()),
        keyboard::key::Physical::Code(keyboard::key::Code::KeyS),
        keyboard::Modifiers::CTRL,
    );
    assert!(app.busy_export);
}

#[test]
fn first_crop_restores_the_remembered_tool() {
    let cfg = Config {
        last_tool: Some("censor".to_string()),
        last_region: Some([20.0, 20.0, 100.0, 80.0]),
        ..Config::default()
    };

    let mut dragged = test_overlay(cfg.clone());
    assert_eq!(dragged.active_tool, ToolKind::Select);
    let _ = dragged.update(Message::SetCrop(Some(Rect::new(10.0, 10.0, 80.0, 60.0))));
    assert_eq!(dragged.active_tool, ToolKind::Censor);

    let mut full = test_overlay(cfg.clone());
    let _ = full.update(Message::SelectFullScreen);
    assert_eq!(full.active_tool, ToolKind::Censor);

    let mut repeated = test_overlay(cfg);
    let _ = repeated.update(Message::RepeatLastRegion);
    assert_eq!(repeated.active_tool, ToolKind::Censor);
}

#[test]
fn after_save_warning_still_marks_edits_saved_and_respects_save_exits() {
    let mut app = test_app(Config::default());
    draw(&mut app);
    let _ = app.update(Message::SaveImage);
    let task = app.update(Message::ExportFinished {
        result: Ok(ExportSuccess {
            message: "Saved /tmp/a.png".to_string(),
            warning: Some("Saved, but could not run dropline: not found".to_string()),
        }),
        exit_after: false,
    });
    assert_eq!(task.units(), 0);
    assert!(
        app.toast
            .as_ref()
            .is_some_and(|t| t.is_error && t.text.contains("Saved, but could not run"))
    );
    // Edits were saved, so Esc exits immediately without asking to discard.
    assert!(escape_exits(&mut app));

    let mut exiting = test_app(Config::default());
    draw(&mut exiting);
    let _ = exiting.update(Message::SaveImage);
    let task = exiting.update(Message::ExportFinished {
        result: Ok(ExportSuccess {
            message: "Saved /tmp/a.png".to_string(),
            warning: Some("Saved, but could not run dropline: not found".to_string()),
        }),
        exit_after: true,
    });
    // Windows has no notifications, so the editor stays open to show the warning.
    assert_eq!(task.units(), usize::from(!cfg!(windows)));
}

#[test]
fn clamp_region_returns_none_when_outside_smaller_screen() {
    assert_eq!(
        clamp_region([3000.0, 200.0, 600.0, 400.0], 1920, 1080),
        None
    );
    assert_eq!(
        clamp_region([1918.0, 200.0, 600.0, 400.0], 1920, 1080),
        None
    );
    assert_eq!(
        clamp_region([1500.0, 200.0, 600.0, 400.0], 1920, 1080),
        Some(Rect::new(1500.0, 200.0, 420.0, 400.0))
    );
}

#[test]
fn opened_file_does_not_overwrite_remembered_region() {
    let saved_region = [50.0, 60.0, 120.0, 90.0];
    let mut file_app = test_app(Config {
        last_region: Some(saved_region),
        ..Config::default()
    });
    let _ = file_app.update(Message::CopyAndExit);
    assert_eq!(file_app.config.last_region, Some(saved_region));

    let mut overlay_app = test_overlay(Config {
        last_region: Some(saved_region),
        ..Config::default()
    });
    let _ = overlay_app.update(Message::SetCrop(Some(Rect::new(10.0, 20.0, 200.0, 150.0))));
    let _ = overlay_app.update(Message::CopyAndExit);
    assert_eq!(
        overlay_app.config.last_region,
        Some([10.0, 20.0, 200.0, 150.0])
    );
}

#[test]
fn record_asks_before_discarding_unsaved_edits() {
    let mut app = test_overlay(Config::default());
    let _ = app.update(Message::SetCrop(Some(Rect::new(10.0, 10.0, 200.0, 150.0))));
    draw(&mut app);
    app.bars_hidden = true;
    let task = app.update(Message::Record(Format::Mp4));
    assert_eq!(task.units(), 0);
    assert!(!app.bars_hidden);
    assert!(
        app.toast
            .as_ref()
            .is_some_and(|t| t.is_error && t.text == RECORD_DISCARD_QUESTION)
    );
}

#[cfg(target_os = "linux")]
#[test]
fn a_held_record_shortcut_asks_but_only_a_second_press_discards() {
    use keyboard::key::Code;
    let ctrl = keyboard::Modifiers::CTRL;
    let ignored = iced::event::Status::Ignored;
    for (key, code, modifiers) in [
        (Key::Character("r".into()), Code::KeyR, ctrl),
        (Key::Character("g".into()), Code::KeyG, ctrl),
        (
            Key::Named(Named::Enter),
            Code::Enter,
            keyboard::Modifiers::empty(),
        ),
    ] {
        let mut app = test_overlay(Config::default());
        app.record = Some(Format::Mp4);
        app.desktop = Some(Rect::new(0.0, 0.0, 400.0, 300.0));
        draw(&mut app);
        for _ in 0..5 {
            assert!(!hold_key(&mut app, key.clone(), code, modifiers, ignored));
        }
        assert!(
            app.toast
                .as_ref()
                .is_some_and(|t| t.text == RECORD_DISCARD_QUESTION)
        );
        release_key(&mut app, key.clone(), code);
        // Starts this test binary instead of a recorder; it rejects the arguments and quits.
        assert!(hold_key(&mut app, key, code, modifiers, ignored));
    }
}

#[test]
fn dropping_the_selection_keeps_the_drawing_tool() {
    let crop = Some(Rect::new(10.0, 10.0, 80.0, 60.0));
    let mut app = test_overlay(Config::default());
    for message in [
        Message::SetCrop(crop),
        Message::SelectTool(ToolKind::Censor),
        Message::SelectTool(ToolKind::Select),
        Message::SetCrop(None),
    ] {
        let _ = app.update(message);
    }
    assert_eq!(app.active_tool, ToolKind::Select);
    assert_eq!(app.config.last_tool.as_deref(), Some("censor"));
    let _ = app.update(Message::SetCrop(crop));
    assert_eq!(app.active_tool, ToolKind::Censor);

    let mut old_settings = test_overlay(Config {
        last_tool: Some("select".to_string()),
        ..Config::default()
    });
    let _ = old_settings.update(Message::SetCrop(crop));
    assert_eq!(old_settings.active_tool, ToolKind::Arrow);
}

#[test]
fn pref_saver_patches_disk_and_flushes_on_drop() {
    let dir = std::env::temp_dir().join(format!("reticle-pref-saver-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("config.json");
    let external = Config {
        after_save: vec!["notify".to_string(), "{file}".to_string()],
        ..Config::default()
    };
    external.save_to(&path).expect("save external");

    {
        let saver = PrefSaver::new(path.clone());
        saver.queue(ConfigPatch {
            last_tool: Some("blur".to_string()),
            ..ConfigPatch::default()
        });
        saver.queue(ConfigPatch {
            default_stroke: Some(7.0),
            ..ConfigPatch::default()
        });
    }

    let reloaded = Config::load_from(&path);
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(reloaded.last_tool.as_deref(), Some("blur"));
    assert_eq!(reloaded.default_stroke, 7.0);
    assert_eq!(reloaded.after_save, external.after_save);
}

#[test]
fn editor_window_starts_wide_enough_for_toolbar() {
    let small = window_settings(false, 400, 300, None);
    assert!(small.size.width >= 1020.0);
}
