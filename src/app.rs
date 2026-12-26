mod handlers;

use crate::bars::{self, Spot};
use crate::canvas::{ReticleCanvas, on_screen};
use crate::ocr_box::{self, OcrBox};
use crate::theme;
use iced::alignment::Horizontal;
use iced::font::{self, Font};
use iced::keyboard::{self, Key, key::Named};
use iced::mouse;
use iced::time::{self, Duration};
use iced::widget::{
    Id, button, canvas, column, container, image, mouse_area, opaque, operation, responsive, row,
    space, stack, text, text_editor, text_input,
};
use iced::{Alignment, ContentFit, Element, Fill, Padding, Subscription, Task, Theme, window};
use reticle_core::annotations::{AnnotationKind, Document, ToolKind};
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

const TOOL_SLOT_WIDTHS: [f32; 10] = [48.0, 48.0, 40.0, 64.0, 58.0, 40.0, 42.0, 38.0, 40.0, 52.0];
const TOOL_SPACING: f32 = 2.0;
const SLOT_HEIGHT: f32 = 26.0;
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

pub struct LaunchContext {
    pub frame: Arc<RgbaFrame>,
    pub initial_crop: Option<Rect>,
    pub save_path: Option<PathBuf>,
    pub is_overlay: bool,
    pub monitor: Option<Monitor>,
    pub record: Option<Format>,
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
    busy_export: bool,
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
            ToolKind::Arrow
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
            busy_export: false,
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
        let mut subs = vec![iced::event::listen_with(|event, status, _id| {
            let is_escape = matches!(
                event,
                iced::Event::Keyboard(keyboard::Event::KeyPressed {
                    key: Key::Named(Named::Escape),
                    ..
                })
            );
            if status != iced::event::Status::Ignored && !is_escape {
                return None;
            }
            match event {
                iced::Event::Keyboard(ev @ keyboard::Event::KeyPressed { .. }) => {
                    Some(Message::KeyPressed(ev))
                }
                _ => None,
            }
        })];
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
        let keyboard::Event::KeyPressed { key, modifiers, .. } = event else {
            return Task::none();
        };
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
                "3" | "r" => self.update(Message::SelectTool(ToolKind::Rect)),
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
            Message::SelectTool(tool) => {
                self.active_tool = tool;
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
                    Ok(()) => self.set_toast(format!("Copied {hex}"), false),
                    Err(err) => self.set_toast(format!("Copy failed: {err}"), true),
                }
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
                Ok(()) => iced::exit(),
                Err(err) => {
                    self.set_toast(format!("Couldn't open the download page: {err}"), true);
                    Task::none()
                }
            },
            Message::Cancel => iced::exit(),
        }
    }

    pub fn view(&self) -> Element<'_, Message> {
        let iw = self.base_frame.width.max(1) as f32;
        let ih = self.base_frame.height.max(1) as f32;
        let tiles_grid = responsive(move |bounds| {
            let scale = (bounds.width / iw).min(bounds.height / ih).max(0.0001);
            let mut col = column![].spacing(0);
            for tile_row in &self.display_tiles {
                let mut r = row![].spacing(0);
                for tile in tile_row {
                    r = r.push(
                        image(tile.handle.clone())
                            .width(tile.w as f32 * scale)
                            .height(tile.h as f32 * scale)
                            .content_fit(ContentFit::Fill),
                    );
                }
                col = col.push(r);
            }
            container(col)
                .width(Fill)
                .height(Fill)
                .center_x(Fill)
                .center_y(Fill)
                .into()
        });
        let base_layer = if self.is_overlay {
            container(tiles_grid)
                .width(Fill)
                .height(Fill)
                .style(theme::transparent_backdrop())
        } else {
            container(tiles_grid)
                .width(Fill)
                .height(Fill)
                .style(theme::dark_backdrop())
        };

        let canvas_layer = canvas(ReticleCanvas {
            base_frame: &self.base_frame,
            snap_map: &self.snap_map,
            snap_enabled: self.snap_enabled,
            doc: &self.doc,
            active_tool: self.active_tool,
            active_color: self.active_color,
            stroke_width: self.stroke_width,
            selected_annotation: self.selected_annotation,
            pending_text_pos: self.pending_text.as_ref().map(|(p, _)| *p),
            beautify: self.beautify,
            frame_radius: self.config.frame_radius,
            hover_box_anim: self.hover_box_anim,
            bars_hidden: self.bars_hidden,
        })
        .width(Fill)
        .height(Fill);

        stack![
            base_layer,
            canvas_layer,
            responsive(move |size| self.view_bars(size))
        ]
        .width(Fill)
        .height(Fill)
        .into()
    }

    fn view_bars(&self, size: iced::Size) -> Element<'_, Message> {
        if let Some(ocr_box) = &self.ocr_box {
            return self.view_ocr_box(ocr_box, size);
        }
        let spots = self
            .doc
            .crop
            .map(|crop| bars::place(size, on_screen(size, &self.base_frame, crop)));
        let tools = spots.filter(|_| !self.bars_hidden).map(|bars| bars.tools);
        let actions = (!self.bars_hidden).then(|| {
            spots.map_or(
                Spot {
                    top: false,
                    side: Horizontal::Center,
                    covers: false,
                },
                |bars| bars.actions,
            )
        });

        let mut col = column![].width(Fill).height(Fill);

        if let Some(spot) = tools.filter(|spot| spot.top) {
            col = col.push(bar_row(
                self.view_top_toolbar(),
                spot.side,
                Padding {
                    top: 2.0 + 12.0 * self.toolbar_slide,
                    right: bars::MARGIN,
                    bottom: 0.0,
                    left: bars::MARGIN,
                },
            ));
        }

        if let Some(spot) = actions.filter(|spot| spot.top) {
            col = col.push(bar_row(
                self.view_bottom_bar(),
                spot.side,
                Padding {
                    top: bars::GAP,
                    right: bars::MARGIN,
                    bottom: 0.0,
                    left: bars::MARGIN,
                },
            ));
        }

        col = col.push(space().height(Fill));

        if let Some((_, ref draft)) = self.pending_text {
            let prompt = container(
                row![
                    text_input("Type label and press Enter…", draft)
                        .id(self.text_input_id.clone())
                        .on_input(Message::TextInputChanged)
                        .on_submit(Message::CommitTextInput)
                        .size(13)
                        .padding([6, 10])
                        .style(theme::form_input())
                        .width(260),
                    button(text("Add").size(12).font(medium_font()))
                        .padding([6, 12])
                        .style(theme::primary_button())
                        .on_press(Message::CommitTextInput),
                    button(
                        row![text("Cancel").size(12), kbd("Esc")]
                            .spacing(6)
                            .align_y(Alignment::Center),
                    )
                    .padding([5, 9])
                    .style(theme::subtle_button())
                    .on_press(Message::CancelTextInput),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            )
            .padding(8)
            .style(theme::toolbar_pill());

            col = col
                .push(container(solid(prompt)).width(Fill).center_x(Fill))
                .push(space().height(10));
        }

        if let Some(spot) = tools.filter(|spot| !spot.top) {
            col = col.push(bar_row(
                self.view_top_toolbar(),
                spot.side,
                Padding {
                    top: 0.0,
                    right: bars::MARGIN,
                    bottom: bars::GAP,
                    left: bars::MARGIN,
                },
            ));
        }

        if let Some(spot) = actions.filter(|spot| !spot.top) {
            col = col.push(bar_row(
                self.view_bottom_bar(),
                spot.side,
                Padding {
                    top: 0.0,
                    right: bars::MARGIN,
                    bottom: bars::MARGIN,
                    left: bars::MARGIN,
                },
            ));
        }

        col.into()
    }

    fn view_ocr_box<'a>(&'a self, ocr_box: &'a OcrBox, size: iced::Size) -> Element<'a, Message> {
        let panel = iced::Size::new(
            ocr_box::SIZE.width.min(size.width),
            ocr_box::SIZE.height.min(size.height),
        );
        let crop = on_screen(size, &self.base_frame, self.ocr_area);
        let spot = bars::beside(size, crop, panel);
        let notice = self.toast.as_ref().map(|t| (t.text.as_str(), t.is_error));
        let content = ocr_box.view(
            notice,
            Message::OcrEdited,
            Message::OcrCopy,
            Message::OcrClose,
        );
        solid(
            container(container(content).width(panel.width).height(panel.height))
                .width(Fill)
                .height(Fill)
                .padding(Padding {
                    top: spot.y,
                    left: spot.x,
                    ..Padding::ZERO
                }),
        )
    }

    fn view_top_toolbar(&self) -> Element<'_, Message> {
        let mut tools_row = row![].spacing(TOOL_SPACING).align_y(Alignment::Center);
        for (idx, tool) in ToolKind::ALL.into_iter().enumerate() {
            let active = self.active_tool == tool;
            let weight = if active {
                font::Weight::Medium
            } else {
                font::Weight::Normal
            };
            let w = TOOL_SLOT_WIDTHS[idx];
            tools_row = tools_row.push(
                button(
                    container(text(tool.label()).size(11.5).font(Font {
                        weight,
                        ..Font::DEFAULT
                    }))
                    .width(Fill)
                    .height(Fill)
                    .center_x(Fill)
                    .center_y(Fill),
                )
                .width(w)
                .height(SLOT_HEIGHT)
                .padding(0)
                .style(theme::slot_button(active))
                .on_press(Message::SelectTool(tool)),
            );
        }
        let tool_pill_layer = row![
            space().width(self.tool_pill_x.max(0.0)),
            container(space().width(self.tool_pill_w.max(1.0)).height(SLOT_HEIGHT))
                .style(theme::sliding_pill()),
        ]
        .align_y(Alignment::Center);
        let tools = stack![tools_row].push_under(tool_pill_layer);

        let mut swatches = row![].spacing(3).align_y(Alignment::Center);
        for color in theme::SWATCH_COLORS {
            let selected = self.active_color == color;
            swatches = swatches.push(
                container(
                    button(space().width(14).height(14))
                        .padding(0)
                        .width(14)
                        .height(14)
                        .style(theme::swatch_dot(color))
                        .on_press(Message::SelectColor(color)),
                )
                .padding(2)
                .style(theme::swatch_ring(selected)),
            );
        }

        let mut strokes_row = row![].spacing(STROKE_SPACING).align_y(Alignment::Center);
        for (label, width) in [("S", 2.5_f32), ("M", 4.0), ("L", 7.0)] {
            let active = (self.stroke_width - width).abs() < 0.25;
            strokes_row = strokes_row.push(
                button(
                    container(text(label).size(11).font(if active {
                        medium_font()
                    } else {
                        Font::DEFAULT
                    }))
                    .width(Fill)
                    .height(Fill)
                    .center_x(Fill)
                    .center_y(Fill),
                )
                .width(STROKE_SLOT_WIDTH)
                .height(SLOT_HEIGHT)
                .padding(0)
                .style(theme::slot_button(active))
                .on_press(Message::SelectStroke(width)),
            );
        }
        let stroke_pill_layer = row![
            space().width(self.stroke_pill_x.max(0.0)),
            container(space().width(STROKE_SLOT_WIDTH).height(SLOT_HEIGHT))
                .style(theme::sliding_pill()),
        ]
        .align_y(Alignment::Center);
        let strokes = stack![strokes_row].push_under(stroke_pill_layer);

        let undo_enabled = self.doc.can_undo();
        let undo_btn = button(text("Undo").size(11.5))
            .padding([5, 8])
            .style(theme::ghost_button(undo_enabled));
        let undo_btn = if undo_enabled {
            undo_btn.on_press(Message::Undo)
        } else {
            undo_btn
        };

        let redo_enabled = self.doc.can_redo();
        let redo_btn = button(text("Redo").size(11.5))
            .padding([5, 8])
            .style(theme::ghost_button(redo_enabled));
        let redo_btn = if redo_enabled {
            redo_btn.on_press(Message::Redo)
        } else {
            redo_btn
        };

        let clear_enabled = !self.doc.annotations.is_empty();
        let clear_btn = button(text("Clear").size(11.5))
            .padding([5, 8])
            .style(theme::ghost_button(clear_enabled));
        let clear_btn = if clear_enabled {
            clear_btn.on_press(Message::ClearAnnotations)
        } else {
            clear_btn
        };

        let actions = row![
            button(text("Frame").size(11.5).font(if self.beautify {
                medium_font()
            } else {
                Font::DEFAULT
            }))
            .padding([5, 9])
            .style(theme::pill_button(self.beautify))
            .on_press(Message::ToggleBeautify),
            undo_btn,
            redo_btn,
            clear_btn,
        ]
        .spacing(2)
        .align_y(Alignment::Center);

        let bar = row![
            tools,
            v_divider(),
            swatches,
            v_divider(),
            strokes,
            v_divider(),
            actions,
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        container(bar)
            .padding([6, 10])
            .style(theme::toolbar_pill())
            .into()
    }

    fn record_options(&self, format: Format) -> Element<'_, Message> {
        let quality = button(text(self.config.record_quality.label()).size(11.5))
            .padding([5, 9])
            .style(theme::subtle_button())
            .on_press(Message::CycleRecordQuality);
        let fps = (format == Format::Mp4).then(|| {
            button(text(format!("{} fps", self.config.record_fps)).size(11.5))
                .padding([5, 9])
                .style(theme::subtle_button())
                .on_press(Message::CycleRecordFps)
        });
        row![quality, fps].spacing(6).into()
    }

    fn update_button(&self) -> Element<'_, Message> {
        let (label, color) = match &self.update_check {
            UpdateCheck::Idle => (
                concat!("v", env!("CARGO_PKG_VERSION")).to_string(),
                theme::MUTED,
            ),
            UpdateCheck::Checking => ("Checking…".to_string(), theme::MUTED),
            UpdateCheck::UpToDate => (
                format!("v{} · up to date", env!("CARGO_PKG_VERSION")),
                theme::MUTED,
            ),
            UpdateCheck::Available(version) => (format!("{version} is out"), theme::SUCCESS),
            UpdateCheck::Failed(err) => (err.clone(), theme::DANGER),
        };
        let press = match &self.update_check {
            UpdateCheck::Checking => None,
            UpdateCheck::Available(_) => Some(Message::OpenDownloads),
            _ => Some(Message::CheckForUpdates),
        };
        button(text(label).size(11).color(color))
            .padding([5, 7])
            .style(theme::subtle_button())
            .on_press_maybe(press)
            .into()
    }

    fn view_bottom_bar(&self) -> Element<'_, Message> {
        let left: Element<'_, Message> = if let Some(toast) = &self.toast {
            let color = if toast.is_error {
                theme::DANGER
            } else {
                theme::SUCCESS
            };
            text(&toast.text).size(12).color(color).into()
        } else if let Some(crop) = self.doc.crop {
            let mut info = row![
                container(
                    text(format!("{} × {}", crop.w as u32, crop.h as u32))
                        .size(11.5)
                        .font(Font::MONOSPACE)
                        .color(theme::TEXT),
                )
                .padding([3, 7])
                .style(theme::badge_chip()),
            ]
            .spacing(8)
            .align_y(Alignment::Center);

            if self.beautify {
                info = info.push(
                    container(text("Frame").size(10.5).color(theme::MUTED))
                        .padding([3, 6])
                        .style(theme::badge_chip()),
                );
            }

            let count = self.doc.annotations.len();
            if matches!(self.active_tool, ToolKind::Blur | ToolKind::Pixelate) {
                info = info.push(text("Use Censor for secrets").size(11).color(theme::MUTED));
            } else if count > 0 {
                let noun = if count == 1 { "edit" } else { "edits" };
                info = info.push(text(format!("{count} {noun}")).size(11).color(theme::MUTED));
            }

            if self.selected_annotation.is_some() {
                info = info.push(key_hint("Del", "Delete"));
            }

            info.into()
        } else {
            let mut hints = row![].spacing(12).align_y(Alignment::Center);
            if self.snap_enabled && self.snap_map.has_data() {
                hints = hints
                    .push(key_hint("Click", "Snap box"))
                    .push(key_hint("Drag", "Select"))
                    .push(key_hint("Scroll", "Cycle"))
                    .push(key_hint("X", "Hex"));
            } else {
                hints = hints
                    .push(key_hint("Drag", "Select"))
                    .push(key_hint("↵", "Full screen"))
                    .push(key_hint("X", "Copy hex"));
            }
            hints.into()
        };

        let (primary_label, primary_message) = self.primary_action();
        let mut right = row![].spacing(6).align_y(Alignment::Center);
        if self.can_record() && self.record.is_none() {
            let record_label = if self.doc.crop.is_some() {
                "Record"
            } else {
                "Record full"
            };
            right = right.push(self.record_options(Format::Mp4));
            for (label, key, format) in [
                (record_label, "Ctrl+R", Format::Mp4),
                ("GIF", "Ctrl+G", Format::Gif),
            ] {
                right = right.push(
                    button(
                        row![text(label).size(11.5), kbd(key)]
                            .spacing(6)
                            .align_y(Alignment::Center),
                    )
                    .padding([5, 9])
                    .style(theme::subtle_button())
                    .on_press(Message::Record(format)),
                );
            }
            right = right.push(v_divider());
        }
        if self.doc.crop.is_some() {
            right = right.push(
                button(
                    row![
                        text(if self.busy_ocr { "Reading…" } else { "OCR" }).size(11.5),
                        kbd("O"),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                )
                .padding([5, 9])
                .style(theme::subtle_button())
                .on_press(Message::OcrRegion),
            );
            right = right.push(
                button(
                    row![text("Pin").size(11.5), kbd("Ctrl+P")]
                        .spacing(6)
                        .align_y(Alignment::Center),
                )
                .padding([5, 9])
                .style(theme::subtle_button())
                .on_press(Message::PinImage),
            );
            right = right.push(
                button(
                    row![text("Full").size(11.5), kbd("Ctrl+A")]
                        .spacing(6)
                        .align_y(Alignment::Center),
                )
                .padding([5, 9])
                .style(theme::subtle_button())
                .on_press(Message::SelectFullScreen),
            );
            right = right.push(
                button(
                    row![
                        text(if self.busy_export {
                            "Saving…"
                        } else {
                            "Save"
                        })
                        .size(11.5),
                        kbd("Ctrl+S"),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                )
                .padding([5, 9])
                .style(theme::subtle_button())
                .on_press(Message::SaveImage),
            );
            right = right.push(
                button(
                    row![
                        text(primary_label).size(11.5).font(medium_font()),
                        kbd_on_accent("↵"),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                )
                .padding([5, 11])
                .style(theme::primary_button())
                .on_press(primary_message),
            );
        } else {
            right = right.push(
                button(
                    row![
                        text(primary_label).size(11.5).font(medium_font()),
                        kbd_on_accent("↵"),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                )
                .padding([5, 10])
                .style(theme::primary_button())
                .on_press(primary_message),
            );
        }

        if let Some(format) = self.record {
            right = right.push(self.record_options(format));
        }

        right = right.push(
            button(
                row![text("Cancel").size(11.5), kbd("Esc")]
                    .spacing(6)
                    .align_y(Alignment::Center),
            )
            .padding([5, 9])
            .style(theme::subtle_button())
            .on_press(Message::Cancel),
        );

        if self.doc.crop.is_none() {
            right = right.push(self.update_button());
        }

        let bar = row![left, v_divider(), right]
            .spacing(12)
            .align_y(Alignment::Center);

        container(bar)
            .padding([6, 10])
            .style(theme::toolbar_pill())
            .into()
    }
}

fn spawn_pinned_preview(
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
fn spawn_recorder(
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
        .env("ICED_BACKEND", "tiny-skia")
        .stdin(Stdio::null())
        .spawn()
        .map_err(|e| format!("Failed to start recording: {e}"))?;
    Ok(())
}

#[cfg(not(target_os = "linux"))]
fn spawn_recorder(
    _crop: Rect,
    _desktop: Option<Rect>,
    _frame: &RgbaFrame,
    _format: Format,
) -> Result<(), String> {
    Err("Recording is only available on Linux".to_string())
}

fn medium_font() -> Font {
    Font {
        weight: font::Weight::Medium,
        ..Font::DEFAULT
    }
}

pub fn kbd<'a, M: 'a>(key: &'a str) -> Element<'a, M> {
    container(text(key).size(10).font(medium_font()))
        .padding(Padding::from([2, 5]))
        .style(theme::kbd_chip())
        .into()
}

pub fn kbd_on_accent<'a, M: 'a>(key: &'a str) -> Element<'a, M> {
    container(
        text(key)
            .size(10)
            .font(medium_font())
            .color(theme::ON_ACCENT),
    )
    .padding(Padding::from([2, 5]))
    .style(theme::kbd_chip_on_accent())
    .into()
}

fn key_hint<'a>(key: &'a str, label: &'a str) -> Element<'a, Message> {
    row![kbd(key), text(label).size(11).color(theme::MUTED)]
        .spacing(5)
        .align_y(Alignment::Center)
        .into()
}

fn solid<'a>(content: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    opaque(mouse_area(content).interaction(PLAIN_ARROW))
}

fn bar_row<'a>(
    bar: Element<'a, Message>,
    side: Horizontal,
    padding: Padding,
) -> Element<'a, Message> {
    container(solid(bar))
        .width(Fill)
        .align_x(side)
        .padding(padding)
        .into()
}

fn v_divider<'a>() -> Element<'a, Message> {
    container(space().width(1).height(18))
        .style(theme::vertical_divider())
        .into()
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

fn on_monitor(area: Rect) -> window::Position {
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
    let w = (width as f32).clamp(640.0, 1440.0);
    let h = (height as f32).clamp(420.0, 900.0);
    window::Settings {
        size: iced::Size::new(w, h),
        fullscreen,
        decorations: !fullscreen,
        resizable: !fullscreen,
        position: monitor.map_or(window::Position::Centered, on_monitor),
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

#[cfg(test)]
mod tests {
    use super::*;

    fn test_app(config: Config) -> App {
        let frame = RgbaFrame::new_filled(400, 300, ColorRgba::BLACK);
        let ctx = LaunchContext {
            initial_crop: Some(frame.full_rect()),
            frame: Arc::new(frame),
            save_path: None,
            is_overlay: false,
            monitor: None,
            record: None,
        };
        App::new(ctx, config).0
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
        let _ = app.handle_key_pressed(Key::Named(Named::Escape), keyboard::Modifiers::empty());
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
            let _ = app.handle_key_pressed(pressed, keyboard::Modifiers::empty());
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
            let _ = app.handle_key_pressed(key, keyboard::Modifiers::empty());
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
            result: Ok("Saved".to_string()),
            exit_after: true,
        });
        assert_eq!(task.units(), 1);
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
}
