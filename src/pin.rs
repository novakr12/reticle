use crate::ocr_box::{self, OcrBox};
use crate::theme;
use iced::border::Radius;
use iced::keyboard::{self, Key, key::Named};
use iced::mouse;
use iced::time::{self, Duration};
use iced::widget::{
    button, column, container, image, mouse_area, row, space, stack, text, text_editor,
};
use iced::{
    Alignment, Background, Border, Color, ContentFit, Element, Fill, Padding, Size, Subscription,
    Task, Theme, window,
};
use reticle_core::RgbaFrame;
use reticle_core::config::Config;
use reticle_core::output;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

const MIN_ZOOM: f32 = 0.35;
const MAX_ZOOM: f32 = 5.0;

// Stashes the decoded frame for iced's zero-arg boot closure so we don't re-read the PNG.
static PIN_CTX: OnceLock<Mutex<Option<Arc<RgbaFrame>>>> = OnceLock::new();

pub fn run(frame: Arc<RgbaFrame>) -> iced::Result {
    let scale_factor = reticle_core::capture::primary_scale();
    let initial_size = compute_initial_size(frame.width, frame.height, scale_factor);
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

// Fit large captures inside 1200x800 logical pixels without upscaling, and keep tiny ones draggable.
fn compute_initial_size(width: u32, height: u32, scale_factor: f32) -> Size {
    let scale_factor = if scale_factor.is_finite() && scale_factor > 0.0 {
        scale_factor
    } else {
        1.0
    };
    let w = width.max(1) as f32 / scale_factor;
    let h = height.max(1) as f32 / scale_factor;
    let fit = (1200.0 / w).min(800.0 / h).min(1.0);
    Size::new((w * fit).max(140.0), (h * fit).max(90.0))
}

#[derive(Debug, Clone)]
struct Toast {
    text: String,
    is_error: bool,
    expires_at: Instant,
}

#[derive(Debug, Clone)]
struct ActionDone {
    message: String,
    warning: Option<String>,
}

#[derive(Debug, Clone)]
enum PinMessage {
    StartDrag,
    HoverChanged(bool),
    Scroll(mouse::ScrollDelta),
    KeyEvent(keyboard::Event),
    CopyImage,
    SaveImage,
    OcrRead,
    OcrFinished(Result<String, String>),
    OcrEdited(text_editor::Action),
    OcrCopy,
    OcrClose,
    ActionFinished(Result<ActionDone, String>),
    ZoomDelta(f32),
    OpacityDelta(f32),
    ResetView,
    ToastTick,
    WindowOpened(window::Id),
    ScaleChanged(f32),
    Resized(Size),
    Close,
}

struct PinApp {
    frame: Arc<RgbaFrame>,
    handle: image::Handle,
    scale_factor: f32,
    base_size: Size,
    size: Size,
    zoom: f32,
    opacity: f32,
    hovered: bool,
    shift_down: bool,
    toast: Option<Toast>,
    config: Config,
    busy: bool,
    ocr_box: Option<OcrBox>,
}

impl PinApp {
    fn boot() -> (Self, Task<PinMessage>) {
        let frame = take_pin_context();
        let handle = image::Handle::from_rgba(frame.width, frame.height, frame.pixels.clone());
        let scale_factor = reticle_core::capture::primary_scale();
        let base_size = compute_initial_size(frame.width, frame.height, scale_factor);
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
                scale_factor,
                base_size,
                size: base_size,
                zoom: 1.0,
                opacity: 1.0,
                hovered: false,
                shift_down: false,
                toast,
                config,
                busy: false,
                ocr_box: None,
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
        let mut subs = vec![iced::event::listen_with(|event, status, _id| match event {
            iced::Event::Keyboard(keyboard::Event::KeyPressed { key, .. })
                if status == iced::event::Status::Captured
                    && !matches!(key, Key::Named(Named::Escape)) =>
            {
                None
            }
            iced::Event::Keyboard(
                ev @ (keyboard::Event::KeyPressed { .. }
                | keyboard::Event::KeyReleased { .. }
                | keyboard::Event::ModifiersChanged(_)),
            ) => Some(PinMessage::KeyEvent(ev)),
            iced::Event::Window(window::Event::Rescaled(scale)) => {
                Some(PinMessage::ScaleChanged(scale))
            }
            _ => None,
        })];
        subs.push(window::open_events().map(PinMessage::WindowOpened));
        subs.push(window::resize_events().map(|(_, size)| PinMessage::Resized(size)));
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

    fn window_size(&self) -> Size {
        let Size { width, height } = self.size;
        if self.ocr_box.is_none() {
            return self.size;
        }
        let extra = if height < 2.0 * ocr_box::SIZE.height {
            ocr_box::SIZE.height
        } else {
            0.0
        };
        Size::new(width.max(ocr_box::SIZE.width), height + extra)
    }

    fn resize(&self) -> Task<PinMessage> {
        let size = self.window_size();
        window::latest().and_then(move |id| window::resize(id, size))
    }

    fn apply_zoom(&mut self, next_zoom: f32) -> Task<PinMessage> {
        self.zoom = next_zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        self.size = Size::new(
            (self.base_size.width * self.zoom).max(120.0),
            (self.base_size.height * self.zoom).max(80.0),
        );
        self.resize()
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
                keyboard::Event::KeyPressed {
                    key,
                    physical_key,
                    modifiers,
                    ..
                } => {
                    self.shift_down = modifiers.shift();
                    let latin = key.to_latin(physical_key).map(|ch| ch.to_ascii_lowercase());
                    if self.ocr_box.is_some() {
                        if matches!(key, Key::Named(Named::Escape)) {
                            return self.update(PinMessage::OcrClose);
                        }
                        if modifiers.control() && latin == Some('c') {
                            return self.update(PinMessage::OcrCopy);
                        }
                        return Task::none();
                    }
                    if matches!(key, Key::Named(Named::Escape)) {
                        return iced::exit();
                    }
                    if modifiers.control() {
                        return match latin {
                            Some('c') => self.update(PinMessage::CopyImage),
                            Some('s') => self.update(PinMessage::SaveImage),
                            Some('o') => self.update(PinMessage::OcrRead),
                            _ => Task::none(),
                        };
                    }
                    match key {
                        Key::Named(Named::Enter) => self.update(PinMessage::CopyImage),
                        _ => match latin {
                            Some('q') => iced::exit(),
                            Some('o') => self.update(PinMessage::OcrRead),
                            Some('+' | '=') => self.update(PinMessage::ZoomDelta(0.10)),
                            Some('-' | '_') => self.update(PinMessage::ZoomDelta(-0.10)),
                            Some('0') => self.update(PinMessage::ResetView),
                            Some('[') => self.update(PinMessage::OpacityDelta(-0.10)),
                            Some(']') => self.update(PinMessage::OpacityDelta(0.10)),
                            _ => Task::none(),
                        },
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
                            Ok::<ActionDone, String>(ActionDone {
                                message: "Copied".to_string(),
                                warning: None,
                            })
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
                            let warning = output::run_after_save(&after_save, &saved)
                                .err()
                                .map(|e| e.to_string());
                            Ok::<ActionDone, String>(ActionDone {
                                message: format!(
                                    "Saved {}",
                                    saved.file_name().and_then(|n| n.to_str()).unwrap_or("PNG")
                                ),
                                warning,
                            })
                        })
                        .await
                        .map_err(|e| e.to_string())?
                    },
                    PinMessage::ActionFinished,
                )
            }
            PinMessage::OcrRead => {
                if self.busy || self.ocr_box.is_some() {
                    return Task::none();
                }
                self.busy = true;
                let frame = Arc::clone(&self.frame);
                Task::perform(
                    async move {
                        let lang = reticle_core::config::Config::load().sanitized_ocr_lang();
                        tokio::task::spawn_blocking(move || ocr_box::read(&frame, &lang))
                            .await
                            .map_err(|e| e.to_string())?
                    },
                    PinMessage::OcrFinished,
                )
            }
            PinMessage::OcrFinished(res) => {
                self.busy = false;
                match res {
                    Ok(text) => {
                        self.toast = None;
                        let (ocr_box, focus) = OcrBox::open(&text);
                        self.ocr_box = Some(ocr_box);
                        Task::batch([self.resize(), focus])
                    }
                    Err(err) => {
                        self.set_toast(err, true);
                        Task::none()
                    }
                }
            }
            PinMessage::OcrEdited(action) => {
                if let Some(ocr_box) = &mut self.ocr_box {
                    ocr_box.edit(action);
                }
                Task::none()
            }
            PinMessage::OcrCopy => {
                let Some(ocr_box) = &self.ocr_box else {
                    return Task::none();
                };
                match ocr_box.copy() {
                    Ok(msg) => self.set_toast(msg, false),
                    Err(err) => self.set_toast(err, true),
                }
                Task::none()
            }
            PinMessage::OcrClose => {
                self.ocr_box = None;
                self.resize()
            }
            PinMessage::ActionFinished(res) => {
                self.busy = false;
                match res {
                    Ok(done) => match done.warning {
                        Some(warn) => self.set_toast(warn, true),
                        None => self.set_toast(done.message, false),
                    },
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
            PinMessage::WindowOpened(id) => window::scale_factor(id).map(PinMessage::ScaleChanged),
            PinMessage::ScaleChanged(scale) => {
                if !scale.is_finite() || scale <= 0.0 || (scale - self.scale_factor).abs() <= 0.001
                {
                    return Task::none();
                }
                self.scale_factor = scale;
                self.base_size = compute_initial_size(self.frame.width, self.frame.height, scale);
                self.apply_zoom(self.zoom)
            }
            PinMessage::Resized(size) => {
                if self.ocr_box.is_none() {
                    self.size = size;
                    if self.base_size.width > 0.0 && self.base_size.height > 0.0 {
                        let ratio = (size.width / self.base_size.width)
                            .min(size.height / self.base_size.height);
                        if ratio.is_finite() && ratio > 0.0 {
                            self.zoom = ratio.clamp(MIN_ZOOM, MAX_ZOOM);
                        }
                    }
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

        if self.ocr_box.is_none() && (self.hovered || self.toast.is_some()) {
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
                            .on_press(PinMessage::OcrRead),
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

        let ocr_panel = self.ocr_box.as_ref().map(|ocr_box| {
            let notice = self.toast.as_ref().map(|t| (t.text.as_str(), t.is_error));
            container(ocr_box.view(
                notice,
                PinMessage::OcrEdited,
                PinMessage::OcrCopy,
                PinMessage::OcrClose,
            ))
            .height(ocr_box::SIZE.height)
        });

        let opacity = self.opacity;
        let frame_box = container(column![layers, ocr_panel])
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

#[cfg(test)]
mod tests {
    use super::*;
    use reticle_core::ColorRgba;

    #[test]
    fn the_pin_makes_room_for_the_ocr_box_and_shrinks_back() {
        let frame = Arc::new(RgbaFrame::new_filled(200, 100, ColorRgba::BLACK));
        let mut app = PinApp {
            handle: image::Handle::from_rgba(200, 100, frame.pixels.clone()),
            frame,
            scale_factor: 1.0,
            base_size: Size::new(200.0, 100.0),
            size: Size::new(200.0, 100.0),
            zoom: 1.0,
            opacity: 1.0,
            hovered: false,
            shift_down: false,
            toast: None,
            config: Config::default(),
            busy: true,
            ocr_box: None,
        };
        let _ = app.update(PinMessage::OcrFinished(Ok("helo".to_string())));
        assert!(!app.busy);
        assert_eq!(
            app.window_size(),
            Size::new(ocr_box::SIZE.width, 100.0 + ocr_box::SIZE.height)
        );
        let _ = app.update(PinMessage::Resized(Size::new(480.0, 340.0)));
        let _ = app.update(PinMessage::OcrClose);
        assert_eq!(app.window_size(), Size::new(200.0, 100.0));

        let resized_by_hand = Size::new(1200.0, 675.0);
        let _ = app.update(PinMessage::Resized(resized_by_hand));
        let _ = app.update(PinMessage::OcrFinished(Ok("helo".to_string())));
        assert_eq!(app.window_size(), resized_by_hand);
    }

    #[test]
    fn hidpi_scale_sizes_pin_in_logical_pixels_and_zoom_keeps_hand_resize() {
        let frame = Arc::new(RgbaFrame::new_filled(800, 600, ColorRgba::BLACK));
        let base_size = compute_initial_size(800, 600, 1.0);
        let mut app = PinApp {
            handle: image::Handle::from_rgba(800, 600, frame.pixels.clone()),
            frame,
            scale_factor: 1.0,
            base_size,
            size: base_size,
            zoom: 1.0,
            opacity: 1.0,
            hovered: false,
            shift_down: false,
            toast: None,
            config: Config::default(),
            busy: false,
            ocr_box: None,
        };
        let _ = app.update(PinMessage::ScaleChanged(2.0));
        assert_eq!(app.base_size, Size::new(400.0, 300.0));
        assert_eq!(app.size, Size::new(400.0, 300.0));
        assert!((app.zoom - 1.0).abs() < 1e-4);

        // Hand-resize to 1000x750 (250%), then scroll up one notch to 260%.
        let _ = app.update(PinMessage::Resized(Size::new(1000.0, 750.0)));
        assert!((app.zoom - 2.5).abs() < 1e-4);
        let _ = app.update(PinMessage::ZoomDelta(0.10));
        assert!((app.zoom - 2.6).abs() < 1e-4);
        assert!((app.size.width - 1040.0).abs() < 1e-2);
        assert!((app.size.height - 780.0).abs() < 1e-2);

        // Non-Latin layout shortcut (physical Q key) still closes the pin.
        let quit_task = app.update(PinMessage::KeyEvent(keyboard::Event::KeyPressed {
            key: Key::Character("љ".into()),
            modified_key: Key::Character("љ".into()),
            physical_key: keyboard::key::Physical::Code(keyboard::key::Code::KeyQ),
            location: keyboard::Location::Standard,
            modifiers: keyboard::Modifiers::empty(),
            text: None,
            repeat: false,
        }));
        assert_eq!(quit_task.units(), 1);
    }
}
