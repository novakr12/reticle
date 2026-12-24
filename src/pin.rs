use crate::theme;
use iced::border::Radius;
use iced::keyboard::{self, Key, key::Named};
use iced::mouse;
use iced::time::{self, Duration};
use iced::widget::{button, column, container, image, mouse_area, row, space, stack, text};
use iced::{
    Alignment, Background, Border, Color, ContentFit, Element, Fill, Padding, Size, Subscription,
    Task, Theme, window,
};
use reticle_core::RgbaFrame;
use reticle_core::config::Config;
use reticle_core::ocr;
use reticle_core::output;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

static PIN_CTX: OnceLock<Mutex<Option<Arc<RgbaFrame>>>> = OnceLock::new();

pub fn run(frame: Arc<RgbaFrame>) -> iced::Result {
    let initial_size = compute_initial_size(frame.width, frame.height);
    let slot = PIN_CTX.get_or_init(|| Mutex::new(None));
    if let Ok(mut guard) = slot.lock() {
        *guard = Some(frame);
    }

    let settings = window::Settings {
        size: initial_size,
        decorations: false,
        transparent: true,
        resizable: true,
        level: window::Level::AlwaysOnTop,
        position: window::Position::Centered,
        icon: crate::icons::app_window_icon(),
        #[cfg(target_os = "linux")]
        platform_specific: window::settings::PlatformSpecific {
            application_id: "io.github.novakr12.ReticlePin".to_string(),
            ..Default::default()
        },
        ..window::Settings::default()
    };

    iced::application(PinApp::boot, PinApp::update, PinApp::view)
        .title(PinApp::title)
        .theme(PinApp::theme)
        .style(PinApp::style)
        .subscription(PinApp::subscription)
        .window(settings)
        .antialiasing(true)
        .run()
}

fn take_pin_context() -> Arc<RgbaFrame> {
    PIN_CTX
        .get()
        .and_then(|s| s.lock().ok().and_then(|mut g| g.take()))
        .expect("pin context must be stored before boot")
}

fn compute_initial_size(width: u32, height: u32) -> Size {
    let w = width.max(1) as f32;
    let h = height.max(1) as f32;
    let scale = (1200.0 / w).min(800.0 / h).min(1.0);
    Size::new((w * scale).max(140.0), (h * scale).max(90.0))
}

#[derive(Debug, Clone)]
struct Toast {
    text: String,
    is_error: bool,
    expires_at: Instant,
}

#[derive(Debug, Clone)]
enum PinMessage {
    StartDrag,
    HoverChanged(bool),
    Scroll(mouse::ScrollDelta),
    KeyEvent(keyboard::Event),
    CopyImage,
    SaveImage,
    OcrCopy,
    ActionFinished(Result<String, String>),
    ZoomDelta(f32),
    OpacityDelta(f32),
    ResetView,
    ToastTick,
    Close,
}

struct PinApp {
    frame: Arc<RgbaFrame>,
    handle: image::Handle,
    base_size: Size,
    zoom: f32,
    opacity: f32,
    hovered: bool,
    shift_down: bool,
    toast: Option<Toast>,
    config: Config,
    busy: bool,
}

impl PinApp {
    fn boot() -> (Self, Task<PinMessage>) {
        let frame = take_pin_context();
        let handle = image::Handle::from_rgba(frame.width, frame.height, frame.pixels.clone());
        let base_size = compute_initial_size(frame.width, frame.height);
        let config = Config::load();
        let toast = config.damage_message().map(|text| Toast {
            text,
            is_error: true,
            expires_at: Instant::now() + Duration::from_secs(10),
        });
        (
            Self {
                frame,
                handle,
                base_size,
                zoom: 1.0,
                opacity: 1.0,
                hovered: false,
                shift_down: false,
                toast,
                config,
                busy: false,
            },
            Task::none(),
        )
    }

    fn title(&self) -> String {
        "Reticle Pin".to_string()
    }

    fn theme(&self) -> Theme {
        theme::app_theme()
    }

    fn style(&self, _theme: &Theme) -> iced::theme::Style {
        iced::theme::Style {
            background_color: Color::TRANSPARENT,
            text_color: theme::TEXT,
        }
    }

    fn subscription(&self) -> Subscription<PinMessage> {
        let mut subs = vec![iced::event::listen_with(
            |event, _status, _id| match event {
                iced::Event::Keyboard(
                    ev @ (keyboard::Event::KeyPressed { .. }
                    | keyboard::Event::KeyReleased { .. }
                    | keyboard::Event::ModifiersChanged(_)),
                ) => Some(PinMessage::KeyEvent(ev)),
                _ => None,
            },
        )];
        if self.toast.is_some() {
            subs.push(time::every(Duration::from_millis(350)).map(|_| PinMessage::ToastTick));
        }
        Subscription::batch(subs)
    }

    fn set_toast(&mut self, text: impl Into<String>, is_error: bool) {
        self.toast = Some(Toast {
            text: text.into(),
            is_error,
            expires_at: Instant::now() + std::time::Duration::from_secs(2),
        });
    }

    fn apply_zoom(&mut self, next_zoom: f32) -> Task<PinMessage> {
        self.zoom = next_zoom.clamp(0.35, 3.0);
        let new_size = Size::new(
            (self.base_size.width * self.zoom).max(120.0),
            (self.base_size.height * self.zoom).max(80.0),
        );
        window::latest().and_then(move |id| window::resize(id, new_size))
    }

    fn update(&mut self, message: PinMessage) -> Task<PinMessage> {
        match message {
            PinMessage::StartDrag => window::latest().and_then(window::drag),
            PinMessage::HoverChanged(h) => {
                self.hovered = h;
                Task::none()
            }
            PinMessage::Scroll(delta) => {
                let y = match delta {
                    mouse::ScrollDelta::Lines { y, .. } => y,
                    mouse::ScrollDelta::Pixels { y, .. } => y / 24.0,
                };
                if y.abs() < 0.01 {
                    return Task::none();
                }
                let step = if y > 0.0 { 0.10 } else { -0.10 };
                if self.shift_down {
                    self.opacity = (self.opacity + step).clamp(0.25, 1.0);
                    self.set_toast(
                        format!("Opacity {}%", (self.opacity * 100.0).round() as u32),
                        false,
                    );
                    Task::none()
                } else {
                    self.apply_zoom(self.zoom + step)
                }
            }
            PinMessage::KeyEvent(ev) => match ev {
                keyboard::Event::ModifiersChanged(mods) => {
                    self.shift_down = mods.shift();
                    Task::none()
                }
                keyboard::Event::KeyReleased { modifiers, .. } => {
                    self.shift_down = modifiers.shift();
                    Task::none()
                }
                keyboard::Event::KeyPressed { key, modifiers, .. } => {
                    self.shift_down = modifiers.shift();
                    if matches!(key, Key::Named(Named::Escape)) {
                        return iced::exit();
                    }
                    if modifiers.control()
                        && let Key::Character(ref c) = key
                    {
                        return match c.to_ascii_lowercase().as_str() {
                            "c" => self.update(PinMessage::CopyImage),
                            "s" => self.update(PinMessage::SaveImage),
                            "o" => self.update(PinMessage::OcrCopy),
                            _ => Task::none(),
                        };
                    }
                    match key {
                        Key::Named(Named::Enter) => self.update(PinMessage::CopyImage),
                        Key::Character(ref c) => match c.to_ascii_lowercase().as_str() {
                            "q" => iced::exit(),
                            "o" => self.update(PinMessage::OcrCopy),
                            "+" | "=" => self.update(PinMessage::ZoomDelta(0.10)),
                            "-" | "_" => self.update(PinMessage::ZoomDelta(-0.10)),
                            "0" => self.update(PinMessage::ResetView),
                            "[" => self.update(PinMessage::OpacityDelta(-0.10)),
                            "]" => self.update(PinMessage::OpacityDelta(0.10)),
                            _ => Task::none(),
                        },
                        _ => Task::none(),
                    }
                }
            },
            PinMessage::ZoomDelta(delta) => self.apply_zoom(self.zoom + delta),
            PinMessage::OpacityDelta(delta) => {
                self.opacity = (self.opacity + delta).clamp(0.25, 1.0);
                self.set_toast(
                    format!("Opacity {}%", (self.opacity * 100.0).round() as u32),
                    false,
                );
                Task::none()
            }
            PinMessage::ResetView => {
                self.opacity = 1.0;
                self.apply_zoom(1.0)
            }
            PinMessage::CopyImage => {
                if self.busy {
                    return Task::none();
                }
                self.busy = true;
                let frame = Arc::clone(&self.frame);
                Task::perform(
                    async move {
                        tokio::task::spawn_blocking(move || {
                            let png = output::encode_png(&frame).map_err(|e| e.to_string())?;
                            output::copy_png_to_clipboard(&png, &frame)
                                .map_err(|e| e.to_string())?;
                            Ok::<String, String>("Copied".to_string())
                        })
                        .await
                        .map_err(|e| e.to_string())?
                    },
                    PinMessage::ActionFinished,
                )
            }
            PinMessage::SaveImage => {
                if self.busy {
                    return Task::none();
                }
                self.busy = true;
                let frame = Arc::clone(&self.frame);
                let dir = self.config.effective_save_dir();
                let after_save = self.config.after_save.clone();
                Task::perform(
                    async move {
                        tokio::task::spawn_blocking(move || {
                            let png = output::encode_png(&frame).map_err(|e| e.to_string())?;
                            let saved =
                                output::save_png(&png, &dir, None).map_err(|e| e.to_string())?;
                            output::run_after_save(&after_save, &saved)
                                .map_err(|e| e.to_string())?;
                            Ok::<String, String>(format!(
                                "Saved {}",
                                saved.file_name().and_then(|n| n.to_str()).unwrap_or("PNG")
                            ))
                        })
                        .await
                        .map_err(|e| e.to_string())?
                    },
                    PinMessage::ActionFinished,
                )
            }
            PinMessage::OcrCopy => {
                if self.busy {
                    return Task::none();
                }
                self.busy = true;
                let frame = Arc::clone(&self.frame);
                Task::perform(
                    async move {
                        tokio::task::spawn_blocking(move || {
                            let extracted = ocr::extract_text(&frame)?;
                            if extracted.is_empty() {
                                return Err("No text detected".to_string());
                            }
                            output::copy_text_to_clipboard(&extracted)
                                .map_err(|e| e.to_string())?;
                            let chars = extracted.chars().count();
                            Ok::<String, String>(format!("Copied {chars} chars"))
                        })
                        .await
                        .map_err(|e| e.to_string())?
                    },
                    PinMessage::ActionFinished,
                )
            }
            PinMessage::ActionFinished(res) => {
                self.busy = false;
                match res {
                    Ok(msg) => self.set_toast(msg, false),
                    Err(err) => self.set_toast(err, true),
                }
                Task::none()
            }
            PinMessage::ToastTick => {
                if self
                    .toast
                    .as_ref()
                    .is_some_and(|t| Instant::now() >= t.expires_at)
                {
                    self.toast = None;
                }
                Task::none()
            }
            PinMessage::Close => iced::exit(),
        }
    }

    fn view(&self) -> Element<'_, PinMessage> {
        let img = mouse_area(
            image(self.handle.clone())
                .width(Fill)
                .height(Fill)
                .content_fit(ContentFit::Contain)
                .opacity(self.opacity),
        )
        .on_press(PinMessage::StartDrag)
        .on_double_click(PinMessage::Close)
        .on_middle_press(PinMessage::Close)
        .on_scroll(PinMessage::Scroll);

        let mut layers = stack![img].width(Fill).height(Fill);

        if self.hovered || self.toast.is_some() {
            let mut overlay = column![].width(Fill).height(Fill).padding(Padding::from(8));

            if self.hovered {
                let pct = format!("{}%", (self.zoom * 100.0).round() as u32);
                let pill = container(
                    row![
                        button(text("Copy").size(11))
                            .padding([3, 7])
                            .style(theme::pill_button(false))
                            .on_press(PinMessage::CopyImage),
                        button(text("OCR").size(11))
                            .padding([3, 7])
                            .style(theme::pill_button(false))
                            .on_press(PinMessage::OcrCopy),
                        button(text("Save").size(11))
                            .padding([3, 7])
                            .style(theme::pill_button(false))
                            .on_press(PinMessage::SaveImage),
                        button(text(pct).size(10.5))
                            .padding([3, 6])
                            .style(theme::ghost_button(true))
                            .on_press(PinMessage::ResetView),
                        button(text("×").size(12))
                            .padding([2, 6])
                            .style(theme::ghost_button(true))
                            .on_press(PinMessage::Close),
                    ]
                    .spacing(2)
                    .align_y(Alignment::Center),
                )
                .padding([3, 5])
                .style(theme::toolbar_pill());

                overlay = overlay.push(row![space().width(Fill), pill]);
            }

            overlay = overlay.push(space().height(Fill));

            if let Some(toast) = &self.toast {
                let color = if toast.is_error {
                    theme::DANGER
                } else {
                    theme::SUCCESS
                };
                let toast_pill = container(text(&toast.text).size(11).color(color))
                    .padding([4, 8])
                    .style(theme::toolbar_pill());
                overlay = overlay.push(row![toast_pill, space().width(Fill)]);
            }

            layers = layers.push(overlay);
        }

        let opacity = self.opacity;
        let frame_box =
            container(layers)
                .width(Fill)
                .height(Fill)
                .style(move |_| container::Style {
                    background: Some(Background::Color(if opacity < 0.99 {
                        Color::TRANSPARENT
                    } else {
                        Color::from_rgb8(0x12, 0x12, 0x15)
                    })),
                    border: Border {
                        color: Color::from_rgba8(0xE4, 0xE4, 0xE7, 0.28),
                        width: 1.0,
                        radius: Radius::from(0.0),
                    },
                    ..Default::default()
                });

        mouse_area(frame_box)
            .on_enter(PinMessage::HoverChanged(true))
            .on_exit(PinMessage::HoverChanged(false))
            .into()
    }
}
