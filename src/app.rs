mod handlers;
mod platform;
#[cfg(test)]
mod tests;
mod view;

use crate::ocr_box::{self, OcrBox};
use crate::theme;
use iced::keyboard::{self, Key, key::Named};
use iced::mouse;
use iced::time::{self, Duration};
use iced::widget::{Id, image, operation, text_editor};
use iced::{Subscription, Task, Theme, window};
use platform::{spawn_pinned_preview, spawn_recorder};
use reticle_core::annotations::{Annotation, AnnotationKind, Document, ToolKind};
use reticle_core::capture::Monitor;
use reticle_core::config::Config;
use reticle_core::detect::SnapMap;
use reticle_core::output;
use reticle_core::record::Format;
use reticle_core::render::{self, ExportStyle};
use reticle_core::updates::{self, UpdateCheck};
use reticle_core::{ColorRgba, Point, Rect, RgbaFrame};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

#[cfg(target_os = "linux")]
pub use platform::run_layer_shell;
pub use platform::window_settings;
pub use view::{kbd, kbd_on_accent};

const TOOL_SLOT_WIDTHS: [f32; 10] = [48.0, 48.0, 40.0, 64.0, 58.0, 40.0, 42.0, 38.0, 40.0, 52.0];
const TOOL_SPACING: f32 = 2.0;
const SLOT_HEIGHT: f32 = 26.0;
const DISCARD_QUESTION: &str = "Press Esc again to discard your edits";
const PLAIN_ARROW: mouse::Interaction = if cfg!(target_os = "linux") {
    mouse::Interaction::ContextMenu
} else {
    mouse::Interaction::Idle
};
const STROKE_SLOT_WIDTH: f32 = 26.0;
const STROKE_SPACING: f32 = 2.0;

fn tool_slot_geometry(tool: ToolKind) -> (f32, f32) {
    let mut x = 0.0_f32;
    for (idx, candidate) in ToolKind::ALL.into_iter().enumerate() {
        let w = TOOL_SLOT_WIDTHS[idx];
        if candidate == tool {
            return (x, w);
        }
        x += w + TOOL_SPACING;
    }
    (0.0, TOOL_SLOT_WIDTHS[0])
}

fn stroke_slot_x(width: f32) -> f32 {
    if (width - 2.5).abs() < 0.25 {
        0.0
    } else if (width - 4.0).abs() < 0.25 {
        STROKE_SLOT_WIDTH + STROKE_SPACING
    } else {
        (STROKE_SLOT_WIDTH + STROKE_SPACING) * 2.0
    }
}

fn damp_towards(current: f32, target: f32, t: f32, eps: f32) -> f32 {
    let diff = target - current;
    if diff.abs() <= eps {
        target
    } else {
        current + diff * t
    }
}

fn damp_rect(current: Rect, target: Rect, t: f32, eps: f32) -> Rect {
    Rect::new(
        damp_towards(current.x, target.x, t, eps),
        damp_towards(current.y, target.y, t, eps),
        damp_towards(current.w, target.w, t, eps),
        damp_towards(current.h, target.h, t, eps),
    )
}

fn rects_close(a: Rect, b: Rect, eps: f32) -> bool {
    (a.x - b.x).abs() <= eps
        && (a.y - b.y).abs() <= eps
        && (a.w - b.w).abs() <= eps
        && (a.h - b.h).abs() <= eps
}

const TILE_SIZE: u32 = 512;

struct DisplayTile {
    w: u32,
    h: u32,
    handle: image::Handle,
}

fn slice_frame_into_tiles(frame: &RgbaFrame) -> Vec<Vec<DisplayTile>> {
    let fw = frame.width;
    let fh = frame.height;
    let stride = (fw as usize) * 4;
    let mut rows = Vec::new();
    let mut y = 0u32;
    while y < fh {
        let th = TILE_SIZE.min(fh - y);
        let mut cols = Vec::new();
        let mut x = 0u32;
        while x < fw {
            let tw = TILE_SIZE.min(fw - x);
            let row_bytes = (tw as usize) * 4;
            let mut pixels = Vec::with_capacity(row_bytes * th as usize);
            for r in 0..th as usize {
                let start = ((y as usize) + r) * stride + (x as usize) * 4;
                pixels.extend_from_slice(&frame.pixels[start..start + row_bytes]);
            }
            cols.push(DisplayTile {
                w: tw,
                h: th,
                handle: image::Handle::from_rgba(tw, th, pixels),
            });
            x += tw;
        }
        rows.push(cols);
        y += th;
    }
    rows
}

pub fn clamp_region(raw: [f32; 4], width: u32, height: u32) -> Option<Rect> {
    let fw = width as f32;
    let fh = height as f32;
    if raw.iter().any(|v| !v.is_finite()) || raw[2] < 4.0 || raw[3] < 4.0 || fw < 4.0 || fh < 4.0 {
        return None;
    }
    let x = raw[0].clamp(0.0, fw - 4.0);
    let y = raw[1].clamp(0.0, fh - 4.0);
    let w = raw[2].clamp(4.0, fw - x);
    let h = raw[3].clamp(4.0, fh - y);
    Some(Rect::new(x, y, w, h).to_whole_pixels())
}

fn tool_to_key(tool: ToolKind) -> &'static str {
    match tool {
        ToolKind::Select => "select",
        ToolKind::Arrow => "arrow",
        ToolKind::Rect => "rect",
        ToolKind::Highlight => "highlight",
        ToolKind::Pixelate => "pixelate",
        ToolKind::Blur => "blur",
        ToolKind::Callout => "callout",
        ToolKind::Freehand => "freehand",
        ToolKind::Text => "text",
        ToolKind::Censor => "censor",
    }
}

fn tool_from_key(key: &str) -> Option<ToolKind> {
    match key {
        "select" => Some(ToolKind::Select),
        "arrow" => Some(ToolKind::Arrow),
        "rect" => Some(ToolKind::Rect),
        "highlight" => Some(ToolKind::Highlight),
        "pixelate" => Some(ToolKind::Pixelate),
        "blur" => Some(ToolKind::Blur),
        "callout" => Some(ToolKind::Callout),
        "freehand" => Some(ToolKind::Freehand),
        "text" => Some(ToolKind::Text),
        "censor" => Some(ToolKind::Censor),
        _ => None,
    }
}

pub struct LaunchContext {
    pub frame: Arc<RgbaFrame>,
    pub initial_crop: Option<Rect>,
    pub save_path: Option<PathBuf>,
    pub is_overlay: bool,
    pub monitor: Option<Monitor>,
    pub record: Option<Format>,
    pub color_picker: bool,
}

static LAUNCH_CTX: OnceLock<Mutex<Option<LaunchContext>>> = OnceLock::new();

pub fn store_launch_context(ctx: LaunchContext) {
    let slot = LAUNCH_CTX.get_or_init(|| Mutex::new(None));
    if let Ok(mut guard) = slot.lock() {
        *guard = Some(ctx);
    }
}

#[cfg(target_os = "linux")]
fn launch_monitor_name() -> Option<String> {
    let guard = LAUNCH_CTX.get()?.lock().ok()?;
    Some(guard.as_ref()?.monitor.as_ref()?.name.clone())
}

fn take_launch_context() -> LaunchContext {
    LAUNCH_CTX
        .get()
        .and_then(|s| s.lock().ok().and_then(|mut g| g.take()))
        .expect("launch context must be stored before boot")
}

#[derive(Debug, Clone)]
struct Toast {
    text: String,
    is_error: bool,
    expires_at: Instant,
}

#[derive(Debug, Clone)]
pub enum Message {
    KeyPressed(keyboard::Event),
    EscapeReleased,
    SelectTool(ToolKind),
    SelectColor(ColorRgba),
    SelectStroke(f32),
    ToggleBeautify,
    SetCrop(Option<Rect>),
    SelectFullScreen,
    AddAnnotation(AnnotationKind),
    TranslateAnnotation {
        id: u64,
        dx: f32,
        dy: f32,
    },
    HideBars,
    ShowBars,
    SelectAnnotation(Option<u64>),
    DeleteSelected,
    BeginTextInput(Point),
    TextInputChanged(String),
    CommitTextInput,
    CancelTextInput,
    Undo,
    Redo,
    ClearAnnotations,
    CopyHexValue(String),
    RepeatLastRegion,
    SnapMapReady(Arc<SnapMap>),
    HoverBoxChanged(Option<Rect>),
    AnimationFrame(Instant),
    ToggleSnap,
    OcrRegion,
    OcrFinished(Result<String, String>),
    OcrEdited(text_editor::Action),
    OcrCopy,
    OcrClose,
    PinImage,
    PinFinished(Result<(), String>),
    CopyAndExit,
    SaveImage,
    Record(Format),
    CycleRecordQuality,
    CycleRecordFps,
    ExportFinished {
        result: Result<String, String>,
        exit_after: bool,
    },
    ToastTick,
    CheckForUpdates,
    UpdateChecked(UpdateCheck),
    OpenDownloads,
    Cancel,
}

pub struct App {
    base_frame: Arc<RgbaFrame>,
    display_tiles: Vec<Vec<DisplayTile>>,
    hidden_patches: render::PatchCache,
    is_overlay: bool,
    desktop: Option<Rect>,
    snap_map: Arc<SnapMap>,
    snap_enabled: bool,
    doc: Document,
    active_tool: ToolKind,
    active_color: ColorRgba,
    stroke_width: f32,
    selected_annotation: Option<u64>,
    beautify: bool,
    pending_text: Option<(Point, String)>,
    text_input_id: Id,
    toast: Option<Toast>,
    update_check: UpdateCheck,
    config: Config,
    save_path: Option<PathBuf>,
    record: Option<Format>,
    color_mode: bool,
    busy_export: bool,
    exporting: Vec<Annotation>,
    exported: Vec<Annotation>,
    asked_to_discard: Vec<Annotation>,
    busy_ocr: bool,
    ocr_box: Option<OcrBox>,
    ocr_area: Rect,
    tool_pill_x: f32,
    tool_pill_w: f32,
    stroke_pill_x: f32,
    toolbar_slide: f32,
    hover_box_target: Option<Rect>,
    hover_box_anim: Option<Rect>,
    last_frame: Option<Instant>,
    bars_hidden: bool,
    escape_held: bool,
}

fn editor_event(
    event: iced::Event,
    status: iced::event::Status,
    _id: window::Id,
) -> Option<Message> {
    let is_escape = matches!(
        event,
        iced::Event::Keyboard(keyboard::Event::KeyPressed {
            key: Key::Named(Named::Escape),
            ..
        })
    );
    match event {
        iced::Event::Keyboard(keyboard::Event::KeyReleased {
            key: Key::Named(Named::Escape),
            ..
        })
        | iced::Event::Window(window::Event::Unfocused) => Some(Message::EscapeReleased),
        iced::Event::Keyboard(ev @ keyboard::Event::KeyPressed { .. })
            if is_escape || status == iced::event::Status::Ignored =>
        {
            Some(Message::KeyPressed(ev))
        }
        _ => None,
    }
}

impl App {
    pub fn boot() -> (Self, Task<Message>) {
        Self::new(take_launch_context(), Config::load())
    }

    fn new(ctx: LaunchContext, config: Config) -> (Self, Task<Message>) {
        let active_color = ColorRgba::from_hex(&config.default_color_hex).unwrap_or(ColorRgba::RED);
        let stroke_width = config.default_stroke.clamp(2.0, 12.0);
        let beautify = config.beautify_frame;
        let display_tiles = slice_frame_into_tiles(&ctx.frame);

        let initial_tool = if ctx.initial_crop.is_some() {
            config
                .last_tool
                .as_deref()
                .and_then(tool_from_key)
                .unwrap_or(ToolKind::Arrow)
        } else {
            ToolKind::Select
        };
        let (tool_pill_x, tool_pill_w) = tool_slot_geometry(initial_tool);
        let stroke_pill_x = stroke_slot_x(stroke_width);
        let toolbar_slide = if ctx.initial_crop.is_some() { 1.0 } else { 0.0 };
        let base_for_detect = Arc::clone(&ctx.frame);
        let desktop = ctx.monitor.map(|monitor| monitor.area);
        let toast = config.damage_message().map(|text| Toast {
            text,
            is_error: true,
            expires_at: Instant::now() + Duration::from_secs(10),
        });
        let app = Self {
            base_frame: ctx.frame,
            display_tiles,
            hidden_patches: render::PatchCache::default(),
            is_overlay: ctx.is_overlay,
            desktop,
            snap_map: Arc::new(SnapMap::default()),
            snap_enabled: true,
            doc: Document::new(ctx.initial_crop),
            active_tool: initial_tool,
            active_color,
            stroke_width,
            selected_annotation: None,
            beautify,
            pending_text: None,
            text_input_id: Id::new("reticle-text-input"),
            toast,
            update_check: UpdateCheck::default(),
            config,
            save_path: ctx.save_path,
            record: ctx.record,
            color_mode: ctx.color_picker,
            busy_export: false,
            exporting: Vec::new(),
            exported: Vec::new(),
            asked_to_discard: Vec::new(),
            busy_ocr: false,
            ocr_box: None,
            ocr_area: Rect::default(),
            tool_pill_x,
            tool_pill_w,
            stroke_pill_x,
            toolbar_slide,
            hover_box_target: None,
            hover_box_anim: None,
            last_frame: None,
            bars_hidden: false,
            escape_held: false,
        };
        let detect_task = Task::perform(
            async move {
                let map =
                    tokio::task::spawn_blocking(move || SnapMap::detect(&base_for_detect, desktop))
                        .await
                        .unwrap_or_default();
                Arc::new(map)
            },
            Message::SnapMapReady,
        );
        (app, detect_task)
    }

    pub fn title(&self) -> String {
        "Reticle".to_string()
    }

    pub fn theme(&self) -> Theme {
        theme::app_theme()
    }

    fn is_animating(&self) -> bool {
        let (target_tx, target_tw) = tool_slot_geometry(self.active_tool);
        let target_sx = stroke_slot_x(self.stroke_width);
        let target_tb = if self.doc.crop.is_some() { 1.0 } else { 0.0 };
        let ui_moving = (self.tool_pill_x - target_tx).abs() > 0.25
            || (self.tool_pill_w - target_tw).abs() > 0.25
            || (self.stroke_pill_x - target_sx).abs() > 0.25
            || (self.toolbar_slide - target_tb).abs() > 0.005;
        let box_moving = match (self.hover_box_anim, self.hover_box_target) {
            (Some(cur), Some(tgt)) => !rects_close(cur, tgt, 0.35),
            _ => false,
        };
        ui_moving || box_moving
    }

    pub fn subscription(&self) -> Subscription<Message> {
        let mut subs = vec![
            iced::event::listen_with(editor_event),
            window::close_requests().map(|_| Message::Cancel),
        ];
        if self.toast.is_some() {
            subs.push(time::every(Duration::from_millis(400)).map(|_| Message::ToastTick));
        }
        if self.is_animating() {
            subs.push(window::frames().map(Message::AnimationFrame));
        }
        Subscription::batch(subs)
    }

    fn set_toast(&mut self, text: impl Into<String>, is_error: bool) {
        self.toast = Some(Toast {
            text: text.into(),
            is_error,
            expires_at: Instant::now() + std::time::Duration::from_secs(3),
        });
    }

    fn has_privacy_filters(&self) -> bool {
        self.doc.annotations.iter().any(|a| a.kind.hides_pixels())
    }

    fn rebuild_display_handle(&mut self) {
        if !self.has_privacy_filters() {
            self.display_tiles = slice_frame_into_tiles(&self.base_frame);
            return;
        }
        let mut baked = (*self.base_frame).clone();
        render::hide_pixels(&mut baked, &self.doc.annotations, &mut self.hidden_patches);
        self.display_tiles = slice_frame_into_tiles(&baked);
    }

    fn export_style(&self) -> ExportStyle {
        ExportStyle {
            beautify: self.beautify,
            padding: self.config.frame_padding,
            corner_radius: self.config.frame_radius,
        }
    }

    fn effective_crop(&self) -> Rect {
        self.doc
            .crop
            .unwrap_or_else(|| self.base_frame.full_rect())
            .clamp_to(self.base_frame.width, self.base_frame.height)
    }

    fn can_record(&self) -> bool {
        cfg!(target_os = "linux") && self.is_overlay
    }

    fn primary_action(&self) -> (&'static str, Message) {
        match (self.record, self.doc.crop.is_some()) {
            (Some(format), true) => ("Record", Message::Record(format)),
            (Some(format), false) => ("Record full", Message::Record(format)),
            (None, _) if self.busy_export => ("Copying…", Message::CopyAndExit),
            (None, true) => ("Copy", Message::CopyAndExit),
            (None, false) => ("Copy full", Message::CopyAndExit),
        }
    }

    fn save_prefs(&self) {
        let cfg = self.config.clone();
        std::thread::spawn(move || {
            let _ = cfg.save();
        });
    }

    fn handle_key(&mut self, event: keyboard::Event) -> Task<Message> {
        let keyboard::Event::KeyPressed {
            key,
            modifiers,
            repeat,
            ..
        } = event
        else {
            return Task::none();
        };
        if matches!(key, Key::Named(Named::Escape))
            && (std::mem::replace(&mut self.escape_held, true) || repeat)
        {
            return Task::none();
        }
        self.handle_key_pressed(key, modifiers)
    }

    fn handle_key_pressed(&mut self, key: Key, modifiers: keyboard::Modifiers) -> Task<Message> {
        if self.ocr_box.is_some() {
            if modifiers.control()
                && let Key::Character(ref c) = key
                && c.eq_ignore_ascii_case("c")
            {
                return self.update(Message::OcrCopy);
            }
            if matches!(key, Key::Named(Named::Escape)) {
                return self.update(Message::OcrClose);
            }
            return Task::none();
        }

        if self.pending_text.is_some() {
            if matches!(key, Key::Named(Named::Escape)) {
                return self.update(Message::CancelTextInput);
            }
            return Task::none();
        }

        if matches!(key, Key::Named(Named::Escape)) {
            return self.update(Message::Cancel);
        }

        if modifiers.control() {
            if let Key::Character(ref c) = key {
                match c.to_ascii_lowercase().as_str() {
                    "c" => return self.update(Message::CopyAndExit),
                    "s" => return self.update(Message::SaveImage),
                    "o" => return self.update(Message::OcrRegion),
                    "p" => return self.update(Message::PinImage),
                    "r" if self.can_record() => return self.update(Message::Record(Format::Mp4)),
                    "g" if self.can_record() => return self.update(Message::Record(Format::Gif)),
                    "a" => return self.update(Message::SelectFullScreen),
                    "z" if modifiers.shift() => return self.update(Message::Redo),
                    "z" => return self.update(Message::Undo),
                    "y" => return self.update(Message::Redo),
                    _ => {}
                }
            }
            return Task::none();
        }

        match key {
            Key::Named(Named::Enter) => self.update(self.primary_action().1),
            Key::Named(Named::Delete | Named::Backspace) => self.update(Message::DeleteSelected),
            Key::Named(Named::ArrowLeft) => {
                self.nudge_crop(if modifiers.shift() { -10.0 } else { -1.0 }, 0.0)
            }
            Key::Named(Named::ArrowRight) => {
                self.nudge_crop(if modifiers.shift() { 10.0 } else { 1.0 }, 0.0)
            }
            Key::Named(Named::ArrowUp) => {
                self.nudge_crop(0.0, if modifiers.shift() { -10.0 } else { -1.0 })
            }
            Key::Named(Named::ArrowDown) => {
                self.nudge_crop(0.0, if modifiers.shift() { 10.0 } else { 1.0 })
            }
            Key::Character(ref c) => match c.to_ascii_lowercase().as_str() {
                "1" | "v" => self.update(Message::SelectTool(ToolKind::Select)),
                "2" | "a" => self.update(Message::SelectTool(ToolKind::Arrow)),
                "3" => self.update(Message::SelectTool(ToolKind::Rect)),
                "r" if modifiers.shift() => self.update(Message::RepeatLastRegion),
                "r" => self.update(Message::SelectTool(ToolKind::Rect)),
                "4" | "h" => self.update(Message::SelectTool(ToolKind::Highlight)),
                "5" | "p" => self.update(Message::SelectTool(ToolKind::Pixelate)),
                "6" | "b" => self.update(Message::SelectTool(ToolKind::Blur)),
                "7" | "n" => self.update(Message::SelectTool(ToolKind::Callout)),
                "8" | "f" => self.update(Message::SelectTool(ToolKind::Freehand)),
                "9" | "t" => self.update(Message::SelectTool(ToolKind::Text)),
                "0" | "c" => self.update(Message::SelectTool(ToolKind::Censor)),
                "g" => self.update(Message::ToggleBeautify),
                "o" => self.update(Message::OcrRegion),
                "s" => self.update(Message::ToggleSnap),
                _ => Task::none(),
            },
            _ => Task::none(),
        }
    }

    fn nudge_crop(&mut self, dx: f32, dy: f32) -> Task<Message> {
        if let Some(crop) = self.doc.crop {
            let max_x = (self.base_frame.width as f32 - crop.w).max(0.0);
            let max_y = (self.base_frame.height as f32 - crop.h).max(0.0);
            self.doc.crop = Some(Rect::new(
                (crop.x + dx).clamp(0.0, max_x),
                (crop.y + dy).clamp(0.0, max_y),
                crop.w,
                crop.h,
            ));
        }
        Task::none()
    }

    pub fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::KeyPressed(ev) => self.handle_key(ev),
            Message::EscapeReleased => {
                self.escape_held = false;
                Task::none()
            }
            Message::SelectTool(tool) => {
                self.active_tool = tool;
                self.config.last_tool = Some(tool_to_key(tool).to_owned());
                self.save_prefs();
                if tool != ToolKind::Select {
                    self.selected_annotation = None;
                }
                if tool != ToolKind::Text {
                    return self.on_commit_text_input();
                }
                Task::none()
            }
            Message::SelectColor(color) => {
                self.active_color = color;
                self.config.default_color_hex = color.to_hex();
                self.save_prefs();
                Task::none()
            }
            Message::SelectStroke(width) => {
                self.stroke_width = width;
                self.config.default_stroke = width;
                self.save_prefs();
                Task::none()
            }
            Message::ToggleBeautify => {
                self.beautify = !self.beautify;
                self.config.beautify_frame = self.beautify;
                self.save_prefs();
                Task::none()
            }
            Message::SetCrop(crop) => self.on_set_crop(crop),
            Message::SelectFullScreen => {
                self.doc.crop = Some(self.base_frame.full_rect());
                self.hover_box_target = None;
                self.hover_box_anim = None;
                if self.active_tool == ToolKind::Select {
                    self.active_tool = ToolKind::Arrow;
                }
                Task::none()
            }
            Message::AddAnnotation(kind) => self.on_add_annotation(kind),
            Message::TranslateAnnotation { id, dx, dy } => self.on_translate_annotation(id, dx, dy),
            Message::HideBars => {
                self.bars_hidden = true;
                Task::none()
            }
            Message::ShowBars => {
                self.bars_hidden = false;
                Task::none()
            }
            Message::SelectAnnotation(id) => {
                self.selected_annotation = id;
                Task::none()
            }
            Message::DeleteSelected => self.on_delete_selected(),
            Message::BeginTextInput(pos) => {
                if self.busy_ocr {
                    return Task::none();
                }
                self.pending_text = Some((pos, String::new()));
                operation::focus(self.text_input_id.clone())
            }
            Message::TextInputChanged(val) => {
                if let Some((_, ref mut s)) = self.pending_text {
                    *s = val;
                }
                Task::none()
            }
            Message::CommitTextInput => self.on_commit_text_input(),
            Message::CancelTextInput => {
                self.pending_text = None;
                Task::none()
            }
            Message::Undo => {
                let had_privacy = self.has_privacy_filters();
                if self.doc.undo() {
                    self.selected_annotation = None;
                    if had_privacy || self.has_privacy_filters() {
                        self.rebuild_display_handle();
                    }
                }
                Task::none()
            }
            Message::Redo => {
                let had_privacy = self.has_privacy_filters();
                if self.doc.redo() {
                    self.selected_annotation = None;
                    if had_privacy || self.has_privacy_filters() {
                        self.rebuild_display_handle();
                    }
                }
                Task::none()
            }
            Message::ClearAnnotations => {
                let had_privacy = self.has_privacy_filters();
                self.doc.clear();
                self.selected_annotation = None;
                if had_privacy {
                    self.rebuild_display_handle();
                }
                Task::none()
            }
            Message::CopyHexValue(hex) => {
                if self.ocr_box.is_some() {
                    return Task::none();
                }
                match output::copy_text_to_clipboard(&hex) {
                    Ok(()) => {
                        if self.color_mode {
                            crate::notify("Color copied", &hex);
                            return iced::exit();
                        }
                        self.set_toast(format!("Copied {hex}"), false);
                    }
                    Err(err) => self.set_toast(format!("Copy failed: {err}"), true),
                }
                Task::none()
            }
            Message::RepeatLastRegion => {
                if let Some(crop) = self
                    .config
                    .last_region
                    .and_then(|r| clamp_region(r, self.base_frame.width, self.base_frame.height))
                {
                    return self.on_set_crop(Some(crop));
                }
                self.set_toast("No previous region saved", false);
                Task::none()
            }
            Message::SnapMapReady(map) => {
                self.snap_map = map;
                Task::none()
            }
            Message::HoverBoxChanged(next) => self.on_hover_box_changed(next),
            Message::AnimationFrame(now) => self.on_animation_frame(now),
            Message::ToggleSnap => {
                self.snap_enabled = !self.snap_enabled;
                self.set_toast(
                    if self.snap_enabled {
                        "Snap on"
                    } else {
                        "Snap off"
                    },
                    false,
                );
                Task::none()
            }
            Message::OcrRegion => self.on_ocr_region(),
            Message::OcrFinished(res) => {
                self.busy_ocr = false;
                match res {
                    Ok(text) => {
                        self.toast = None;
                        let (ocr_box, focus) = OcrBox::open(&text);
                        self.ocr_box = Some(ocr_box);
                        return focus;
                    }
                    Err(err) => self.set_toast(err, true),
                }
                Task::none()
            }
            Message::OcrEdited(action) => {
                if let Some(ocr_box) = &mut self.ocr_box {
                    ocr_box.edit(action);
                }
                Task::none()
            }
            Message::OcrCopy => {
                let Some(ocr_box) = &self.ocr_box else {
                    return Task::none();
                };
                match ocr_box.copy() {
                    Ok(msg) => self.set_toast(msg, false),
                    Err(err) => self.set_toast(err, true),
                }
                Task::none()
            }
            Message::OcrClose => {
                self.ocr_box = None;
                Task::none()
            }
            Message::PinImage => self.on_pin_image(),
            Message::PinFinished(res) => {
                self.busy_export = false;
                match res {
                    Ok(()) => iced::exit(),
                    Err(err) => {
                        self.set_toast(err, true);
                        Task::none()
                    }
                }
            }
            Message::CopyAndExit => self.on_copy_and_exit(),
            Message::SaveImage => self.on_save_image(),
            Message::Record(format) => {
                match spawn_recorder(
                    self.effective_crop(),
                    self.desktop,
                    &self.base_frame,
                    format,
                ) {
                    Ok(()) => iced::exit(),
                    Err(err) => {
                        self.set_toast(err, true);
                        Task::none()
                    }
                }
            }
            Message::CycleRecordQuality => {
                self.config.record_quality = self.config.record_quality.next();
                self.save_prefs();
                Task::none()
            }
            Message::CycleRecordFps => {
                self.config.record_fps = match self.config.record_fps {
                    30 => 60,
                    60 => 120,
                    _ => 30,
                };
                self.save_prefs();
                Task::none()
            }
            Message::ExportFinished { result, exit_after } => {
                self.on_export_finished(result, exit_after)
            }
            Message::ToastTick => {
                if self
                    .toast
                    .as_ref()
                    .is_some_and(|t| Instant::now() >= t.expires_at)
                {
                    self.toast = None;
                }
                Task::none()
            }
            Message::CheckForUpdates => {
                self.update_check = UpdateCheck::Checking;
                Task::perform(
                    updates::check(env!("CARGO_PKG_VERSION")),
                    Message::UpdateChecked,
                )
            }
            Message::UpdateChecked(result) => {
                self.update_check = result;
                Task::none()
            }
            Message::OpenDownloads => match updates::open_downloads() {
                Ok(()) => self.on_cancel(),
                Err(err) => {
                    self.set_toast(format!("Couldn't open the download page: {err}"), true);
                    Task::none()
                }
            },
            Message::Cancel => self.on_cancel(),
        }
    }
}
