use super::*;

pub(super) fn spawn_pinned_preview(
    base: &RgbaFrame,
    crop: Rect,
    anns: &[reticle_core::annotations::Annotation],
    style: ExportStyle,
) -> Result<(), String> {
    use std::process::{Command, Stdio};

    let rendered = render::render_export(base, crop, anns, style);
    let png = output::encode_png(&rendered).map_err(|e| format!("PNG encode failed: {e}"))?;
    let path = std::env::temp_dir().join(format!(
        "reticle-pin-{}-{}.png",
        std::process::id(),
        reticle_core::now_unix_secs()
    ));
    reticle_core::write_file_atomic(&path, &png).map_err(|e| format!("Pin write failed: {e}"))?;

    let exe = std::env::current_exe().map_err(|e| format!("Cannot find reticle binary: {e}"))?;
    let path_str = path.to_string_lossy();

    // Under Umbriel, ask the compositor to float the pin window instead of tiling it.
    #[cfg(target_os = "linux")]
    if std::env::var_os("UMBRIEL_SOCKET").is_some() {
        let exe_str = exe.to_string_lossy();
        if let Ok(status) = Command::new("umbriel")
            .args([
                "msg",
                "spawn-floating",
                &exe_str,
                "--pin",
                &path_str,
                "--cleanup",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            && status.success()
        {
            return Ok(());
        }
    }

    Command::new(&exe)
        .args(["--pin", &path_str, "--cleanup"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Failed to spawn pin window: {e}"))?;
    Ok(())
}

#[cfg(target_os = "linux")]
pub(super) fn spawn_recorder(
    crop: Rect,
    desktop: Option<Rect>,
    frame: &RgbaFrame,
    format: Format,
) -> Result<(), String> {
    use std::process::{Command, Stdio};

    let region = reticle_core::record::frame_to_desktop(crop, desktop, frame.width, frame.height);
    let exe = std::env::current_exe().map_err(|e| format!("Cannot find reticle binary: {e}"))?;
    let mut command = Command::new(exe);
    command.arg("--record-region").arg(format!(
        "{},{},{},{}",
        region.x, region.y, region.w, region.h
    ));
    if format == Format::Gif {
        command.arg("--gif");
    }
    command
        // Keep the small recording HUD on CPU rendering so it doesn't allocate a GPU context while recording.
        .env("ICED_BACKEND", "tiny-skia")
        .stdin(Stdio::null())
        .spawn()
        .map_err(|e| format!("Failed to start recording: {e}"))?;
    Ok(())
}

#[cfg(not(target_os = "linux"))]
pub(super) fn spawn_recorder(
    _crop: Rect,
    _desktop: Option<Rect>,
    _frame: &RgbaFrame,
    _format: Format,
) -> Result<(), String> {
    Err("Recording is only available on Linux".to_string())
}

#[cfg(target_os = "linux")]
impl TryInto<iced_layershell::actions::LayerShellCustomActionWithId> for Message {
    type Error = Self;

    fn try_into(
        self,
    ) -> Result<iced_layershell::actions::LayerShellCustomActionWithId, Self::Error> {
        Err(self)
    }
}

#[cfg(target_os = "linux")]
pub fn run_layer_shell() -> iced_layershell::Result {
    use iced_layershell::reexport::{Anchor, KeyboardInteractivity, Layer};
    use iced_layershell::settings::{LayerShellSettings, StartMode};

    iced_layershell::application(App::boot, "reticle-overlay", App::update, App::view)
        .theme(App::theme)
        .style(|_app, _theme| iced::theme::Style {
            background_color: iced::Color::TRANSPARENT,
            text_color: theme::TEXT,
        })
        .subscription(App::subscription)
        .layer_settings(LayerShellSettings {
            anchor: Anchor::Top | Anchor::Bottom | Anchor::Left | Anchor::Right,
            layer: Layer::Overlay,
            exclusive_zone: -1,
            size: None,
            margin: (0, 0, 0, 0),
            keyboard_interactivity: KeyboardInteractivity::Exclusive,
            start_mode: launch_monitor_name().map_or(StartMode::Active, StartMode::TargetScreen),
            events_transparent: false,
        })
        .antialiasing(true)
        .run()
}

pub(super) fn on_monitor(area: Rect) -> window::Position {
    static AREA: OnceLock<Rect> = OnceLock::new();
    let scale = reticle_core::capture::primary_scale();
    let area = Rect::new(
        area.x / scale,
        area.y / scale,
        area.w / scale,
        area.h / scale,
    );
    let _ = AREA.set(area);
    window::Position::SpecificWith(|size, _| {
        let center = AREA.get().map_or_else(Point::default, |area| area.center());
        iced::Point::new(center.x - size.width / 2.0, center.y - size.height / 2.0)
    })
}

pub fn window_settings(
    fullscreen: bool,
    width: u32,
    height: u32,
    monitor: Option<Rect>,
) -> window::Settings {
    let w = (width as f32).clamp(1020.0, 1440.0);
    let h = (height as f32).clamp(420.0, 900.0);
    window::Settings {
        size: iced::Size::new(w, h),
        fullscreen,
        decorations: !fullscreen,
        resizable: !fullscreen,
        position: monitor.map_or(window::Position::Centered, on_monitor),
        exit_on_close_request: false,
        level: if fullscreen {
            window::Level::AlwaysOnTop
        } else {
            window::Level::Normal
        },
        icon: crate::icons::app_window_icon(),
        #[cfg(target_os = "linux")]
        platform_specific: window::settings::PlatformSpecific {
            application_id: "io.github.novakr12.Reticle".to_string(),
            ..Default::default()
        },
        ..window::Settings::default()
    }
}
