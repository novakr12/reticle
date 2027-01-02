use crate::theme;
use iced::time::{self, Duration};
use iced::widget::{button, container, row, space, text};
use iced::{Alignment, Border, Element, Fill, Font, Subscription, Task};
use iced_layershell::reexport::{
    Anchor, KeyboardInteractivity, Layer, NewLayerShellSettings, OutputOption,
};
use iced_layershell::settings::{LayerShellSettings, StartMode};
use reticle_core::capture::Monitor;
use reticle_core::config::Config;
use reticle_core::record::{self, Format, Recording};
use reticle_core::{Rect, capture, output};
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Instant;

const BAR_WIDTH: f32 = 148.0;
const BAR_HEIGHT: f32 = 42.0;
const BAR_GAP: f32 = 10.0;
const OUTLINE: f32 = 3.0;
const OUTLINE_GAP: f32 = 1.0;

pub fn run(region: Rect, format: Format) -> Result<(), String> {
    match record_and_save(region, format) {
        Ok((path, warning)) => {
            // The terminal may be gone by now, and println! would panic before `after_save` runs.
            let _ = writeln!(io::stdout(), "{}", path.display());
            let command = Config::load().after_save;
            if let Err(err) = output::run_after_save(&command, &path) {
                let msg = err.to_string();
                let _ = writeln!(io::stderr(), "{msg}");
                record::notify("Reticle", &msg);
            }
            if let Some(warn) = warning {
                let _ = writeln!(io::stderr(), "{warn}: {}", path.display());
                record::notify_saved_with(
                    "Recording stopped early",
                    &format!("{warn}\nSaved to {}", path.display()),
                    &path,
                );
            } else {
                record::notify_saved(&path);
            }
            Ok(())
        }
        Err(err) if err.kind() == io::ErrorKind::Interrupted => Ok(()),
        Err(err) => Err(report(&err.to_string())),
    }
}

fn report(err: &str) -> String {
    record::notify("Reticle", err);
    err.to_string()
}

fn record_and_save(region: Rect, format: Format) -> io::Result<(PathBuf, Option<String>)> {
    if format == Format::Gif && !record::can_make_gifs() {
        return Err(io::Error::other("recording a GIF needs ffmpeg"));
    }
    let _signals = record::install_stop_signals();
    let config = Config::load();
    if let Some(message) = config.damage_message() {
        record::notify("Reticle", &message);
    }
    let quality = config.record_quality;
    let fps = match format {
        Format::Mp4 => config.record_fps,
        Format::Gif => record::gif_fps(quality),
    };
    let path = output::timestamped_path(&config.effective_save_dir(), "mp4")?;
    let recording = record::start(region, &path, quality, fps)?;
    let recording = show_bar(recording, region);
    let warning = recording.wait()?;
    let final_path = match format {
        Format::Mp4 => path,
        Format::Gif => record::convert_to_gif(&path, quality)?,
    };
    Ok((final_path, warning))
}

fn show_bar(recording: Recording, region: Rect) -> Recording {
    let center = (region.x + region.w / 2.0, region.y + region.h / 2.0);
    let Some(Monitor {
        name,
        area: monitor,
    }) = capture::monitor_at(center.0, center.1)
    else {
        return recording;
    };
    let (x, y) = bar_position(region, monitor);
    if !capture::supports_layer_shell() {
        return recording;
    }

    let strips = outline_strips(region, monitor);

    let shared = Arc::new(Mutex::new(Some(recording)));
    let bar = Arc::clone(&shared);
    let output_name = name.clone();
    let result = iced_layershell::daemon(
        move || {
            let mut outline = Vec::with_capacity(strips.len());
            let tasks: Vec<Task<Message>> = strips
                .iter()
                .map(|&strip| {
                    let id = iced::window::Id::unique();
                    outline.push(id);
                    Task::done(Message::Outline {
                        id,
                        settings: strip_settings(strip, &output_name),
                    })
                })
                .collect();
            (
                Bar {
                    recording: Arc::clone(&bar),
                    started: Instant::now(),
                    stopping: false,
                    outline,
                },
                Task::batch(tasks),
            )
        },
        "reticle-recording",
        Bar::update,
        Bar::view,
    )
    .theme(|_: &Bar, _: iced::window::Id| theme::app_theme())
    .style(|_, _| iced::theme::Style {
        background_color: theme::with_alpha(theme::SURFACE, 1.0),
        text_color: theme::TEXT,
    })
    .subscription(Bar::subscription)
    .layer_settings(LayerShellSettings {
        anchor: Anchor::Top | Anchor::Left,
        layer: Layer::Overlay,
        exclusive_zone: -1,
        size: Some((BAR_WIDTH as u32, BAR_HEIGHT as u32)),
        margin: (y, 0, 0, x),
        keyboard_interactivity: KeyboardInteractivity::None,
        start_mode: StartMode::TargetScreen(name),
        events_transparent: false,
    })
    .antialiasing(true)
    .run();
    if let Err(err) = result {
        eprintln!("recording bar error: {err}");
    }
    let mut guard = shared.lock().unwrap_or_else(|e| e.into_inner());
    guard.take().expect("only the bar reads the recording")
}

fn bar_position(region: Rect, monitor: Rect) -> (i32, i32) {
    let (left, top) = (region.x - monitor.x, region.y - monitor.y);
    let (right, bottom) = (left + region.w, top + region.h);
    let centered_x = (left + (region.w - BAR_WIDTH) / 2.0).clamp(0.0, monitor.w - BAR_WIDTH);
    let centered_y = (top + (region.h - BAR_HEIGHT) / 2.0).clamp(0.0, monitor.h - BAR_HEIGHT);
    let spot = if bottom + BAR_GAP + BAR_HEIGHT <= monitor.h {
        (centered_x, bottom + BAR_GAP)
    } else if top - BAR_GAP - BAR_HEIGHT >= 0.0 {
        (centered_x, top - BAR_GAP - BAR_HEIGHT)
    } else if right + BAR_GAP + BAR_WIDTH <= monitor.w {
        (right + BAR_GAP, centered_y)
    } else if left - BAR_GAP - BAR_WIDTH >= 0.0 {
        (left - BAR_GAP - BAR_WIDTH, centered_y)
    } else {
        (centered_x, monitor.h - BAR_GAP - BAR_HEIGHT)
    };
    (spot.0.round() as i32, spot.1.round() as i32)
}

fn outline_strips(region: Rect, monitor: Rect) -> Vec<Rect> {
    let left = (region.x - monitor.x).floor() - OUTLINE_GAP;
    let top = (region.y - monitor.y).floor() - OUTLINE_GAP;
    let right = (region.x - monitor.x + region.w).ceil() + OUTLINE_GAP;
    let bottom = (region.y - monitor.y + region.h).ceil() + OUTLINE_GAP;
    let outer_left = (left - OUTLINE).max(0.0);
    let outer_right = (right + OUTLINE).min(monitor.w);
    let inner_top = top.max(0.0);
    let inner_bottom = bottom.min(monitor.h);
    let candidates = [
        Rect::new(outer_left, top - OUTLINE, outer_right - outer_left, OUTLINE),
        Rect::new(outer_left, bottom, outer_right - outer_left, OUTLINE),
        Rect::new(left - OUTLINE, inner_top, OUTLINE, inner_bottom - inner_top),
        Rect::new(right, inner_top, OUTLINE, inner_bottom - inner_top),
    ];
    candidates
        .into_iter()
        .filter(|strip| {
            strip.x >= 0.0
                && strip.y >= 0.0
                && strip.x + strip.w <= monitor.w
                && strip.y + strip.h <= monitor.h
        })
        .collect()
}

fn strip_settings(strip: Rect, output: &str) -> NewLayerShellSettings {
    NewLayerShellSettings {
        size: Some((strip.w as u32, strip.h as u32)),
        layer: Layer::Overlay,
        anchor: Anchor::Top | Anchor::Left,
        exclusive_zone: Some(-1),
        margin: Some((strip.y as i32, 0, 0, strip.x as i32)),
        keyboard_interactivity: KeyboardInteractivity::None,
        output_option: OutputOption::OutputName(output.to_string()),
        events_transparent: true,
        namespace: Some("reticle-recording".to_string()),
    }
}

fn clock(elapsed: Duration) -> String {
    let secs = elapsed.as_secs();
    format!("{}:{:02}", secs / 60, secs % 60)
}

#[derive(Debug, Clone)]
enum Message {
    Tick,
    Stop,
    Outline {
        id: iced::window::Id,
        settings: NewLayerShellSettings,
    },
}

impl TryInto<iced_layershell::actions::LayerShellCustomActionWithId> for Message {
    type Error = Self;

    fn try_into(
        self,
    ) -> Result<iced_layershell::actions::LayerShellCustomActionWithId, Self::Error> {
        match self {
            Message::Outline { id, settings } => {
                Ok(iced_layershell::actions::LayerShellCustomActionWithId::new(
                    None,
                    iced_layershell::actions::LayerShellCustomAction::NewLayerShell {
                        settings,
                        id,
                    },
                ))
            }
            other => Err(other),
        }
    }
}

struct Bar {
    recording: Arc<Mutex<Option<Recording>>>,
    started: Instant,
    stopping: bool,
    outline: Vec<iced::window::Id>,
}

impl Bar {
    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Tick => {
                if record::stop_requested() {
                    self.stopping = true;
                }
                let finished = self
                    .recording
                    .lock()
                    .is_ok_and(|r| r.as_ref().is_none_or(Recording::is_finished));
                if finished {
                    return iced::exit();
                }
            }
            Message::Stop => {
                self.stopping = true;
                record::stop_running();
            }
            Message::Outline { .. } => {}
        }
        Task::none()
    }

    fn subscription(&self) -> Subscription<Message> {
        time::every(Duration::from_millis(250)).map(|_| Message::Tick)
    }

    fn view(&self, window: iced::window::Id) -> Element<'_, Message> {
        if self.outline.contains(&window) {
            return container(space())
                .width(Fill)
                .height(Fill)
                .style(|_| container::Style {
                    background: Some(theme::DANGER.into()),
                    ..container::Style::default()
                })
                .into();
        }
        let dot = container(space().width(9).height(9)).style(|_| container::Style {
            background: Some(theme::DANGER.into()),
            border: Border {
                radius: 4.5.into(),
                ..Border::default()
            },
            ..container::Style::default()
        });
        let stop = button(text(if self.stopping { "Saving…" } else { "Stop" }).size(11.5))
            .padding([5, 11])
            .style(theme::primary_button())
            .on_press_maybe((!self.stopping).then_some(Message::Stop));
        container(
            row![
                dot,
                text(clock(self.started.elapsed()))
                    .size(12)
                    .font(Font::MONOSPACE),
                space().width(Fill),
                stop,
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        )
        .width(Fill)
        .height(Fill)
        .center_y(Fill)
        .padding([0, 8])
        .style(|_| container::Style {
            border: Border {
                color: theme::BORDER,
                width: 1.0,
                ..Border::default()
            },
            ..container::Style::default()
        })
        .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bar_stays_out_of_the_recording_when_it_fits() {
        let monitor = Rect::new(1920.0, 0.0, 1000.0, 800.0);
        let at = |x: f32, y, w, h| bar_position(Rect::new(1920.0 + x, y, w, h), monitor);
        assert_eq!(at(100.0, 100.0, 348.0, 200.0), (200, 310));
        assert_eq!(at(0.0, 300.0, 100.0, 500.0), (0, 248));
        assert_eq!(at(0.0, 0.0, 500.0, 800.0), (510, 379));
        assert_eq!(at(500.0, 0.0, 500.0, 800.0), (342, 379));
        assert_eq!(at(0.0, 0.0, 1000.0, 800.0), (426, 748));
    }

    #[test]
    fn outline_surrounds_the_area_and_skips_monitor_edges() {
        let monitor = Rect::new(1920.0, 0.0, 1000.0, 800.0);
        assert_eq!(
            outline_strips(Rect::new(2020.0, 100.0, 300.0, 200.0), monitor),
            vec![
                Rect::new(96.0, 96.0, 308.0, 3.0),
                Rect::new(96.0, 301.0, 308.0, 3.0),
                Rect::new(96.0, 99.0, 3.0, 202.0),
                Rect::new(401.0, 99.0, 3.0, 202.0),
            ]
        );
        assert_eq!(
            outline_strips(Rect::new(1920.0, 0.0, 500.0, 800.0), monitor),
            vec![Rect::new(501.0, 0.0, 3.0, 800.0)]
        );
        assert!(outline_strips(monitor, monitor).is_empty());
    }

    #[test]
    fn clock_shows_minutes_and_seconds() {
        assert_eq!(clock(Duration::from_secs(5)), "0:05");
        assert_eq!(clock(Duration::from_secs(754)), "12:34");
    }
}
