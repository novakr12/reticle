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
use reticle_core::config::{Config, ConfigPatch};
use reticle_core::detect::SnapMap;
use reticle_core::output;
use reticle_core::record::Format;
use reticle_core::render::{self, ExportStyle};
use reticle_core::updates::{self, UpdateCheck};
use reticle_core::{ColorRgba, Point, Rect, RgbaFrame};
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::Instant;

#[cfg(target_os = "linux")]
pub use platform::run_layer_shell;
pub use platform::window_settings;
pub use view::{kbd, kbd_on_accent};

const TOOL_SLOT_WIDTHS: [f32; 10] = [48.0, 48.0, 40.0, 64.0, 58.0, 40.0, 42.0, 38.0, 40.0, 52.0];
const TOOL_SPACING: f32 = 2.0;
const SLOT_HEIGHT: f32 = 26.0;
const DISCARD_QUESTION: &str = "Press Esc again to discard your edits";
const RECORD_DISCARD_QUESTION: &str = "Press Record again to discard your edits";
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
    let x0 = raw[0].clamp(0.0, fw);
    let y0 = raw[1].clamp(0.0, fh);
    let x1 = (raw[0] + raw[2]).clamp(0.0, fw);
    let y1 = (raw[1] + raw[3]).clamp(0.0, fh);
    let w = x1 - x0;
    let h = y1 - y0;
    if w < 4.0 || h < 4.0 {
        return None;
    }
    Some(Rect::new(x0, y0, w, h).to_whole_pixels())
}

struct PrefSaverState {
    pending: Option<ConfigPatch>,
    shutdown: bool,
}

/// Serializes preference patches onto a single writer thread and drains any
/// pending write before the application exits.
struct PrefSaver {
    shared: Arc<(Mutex<PrefSaverState>, Condvar)>,
    worker: Option<JoinHandle<()>>,
}

impl PrefSaver {
    fn new(path: PathBuf) -> Self {
        let shared = Arc::new((
            Mutex::new(PrefSaverState {
                pending: None,
                shutdown: false,
            }),
            Condvar::new(),
        ));
        let bg = Arc::clone(&shared);
        let worker = std::thread::spawn(move || {
            let (lock, cvar) = &*bg;
            loop {
                let patch = {
                    let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
                    while state.pending.is_none() && !state.shutdown {
                        state = cvar.wait(state).unwrap_or_else(|e| e.into_inner());
                    }
                    match state.pending.take() {
                        Some(patch) => patch,
                        None => return,
                    }
                };
                let _ = Config::apply_patch_to(&path, &patch);
            }
        });
        Self {
            shared,
            worker: Some(worker),
        }
    }

    fn queue(&self, patch: ConfigPatch) {
        let (lock, cvar) = &*self.shared;
        let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
        match &mut state.pending {
            Some(existing) => existing.merge(patch),
            None => state.pending = Some(patch),
        }
        cvar.notify_one();
    }
}

impl Drop for PrefSaver {
    fn drop(&mut self) {
        {
            let (lock, cvar) = &*self.shared;
            let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
            state.shutdown = true;
            cvar.notify_one();
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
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

fn remembered_tool(config: &Config) -> ToolKind {
    config
        .last_tool
        .as_deref()
        .and_then(tool_from_key)
        .filter(|tool| *tool != ToolKind::Select)
        .unwrap_or(ToolKind::Arrow)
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
    pub config: Config,
    pub initial_crop: Option<Rect>,
    pub save_path: Option<PathBuf>,
    pub is_overlay: bool,
    pub remember_region: bool,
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
pub struct ExportSuccess {
    pub message: String,
    pub warning: Option<String>,
}

#[derive(Debug, Clone)]
pub enum Message {
    KeyPressed(keyboard::Event),
    KeyReleased(keyboard::key::Physical),
    FocusLost,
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
        result: Result<ExportSuccess, String>,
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
    remember_region: bool,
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
    pref_saver: Option<PrefSaver>,
    save_path: Option<PathBuf>,
    record: Option<Format>,
    color_mode: bool,
    busy_export: bool,
    exporting: Vec<Annotation>,
    exported: Vec<Annotation>,
    asked_to_discard: Vec<Annotation>,
    asked_to_record: Option<Format>,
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
    held_key: Option<keyboard::key::Physical>,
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
        iced::Event::Keyboard(keyboard::Event::KeyReleased { physical_key, .. }) => {
            Some(Message::KeyReleased(physical_key))
        }
        iced::Event::Window(window::Event::Unfocused) => Some(Message::FocusLost),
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
        Self::new(
            take_launch_context(),
            Some(reticle_core::config::config_path()),
        )
    }

    fn new(ctx: LaunchContext, prefs_path: Option<PathBuf>) -> (Self, Task<Message>) {
        let config = ctx.config;
        let active_color = ColorRgba::from_hex(&config.default_color_hex).unwrap_or(ColorRgba::RED);
        let stroke_width = config.default_stroke.clamp(2.0, 12.0);
        let beautify = config.beautify_frame;
        let display_tiles = slice_frame_into_tiles(&ctx.frame);

        let initial_tool = if ctx.initial_crop.is_some() {
            remembered_tool(&config)
        } else {
            ToolKind::Select
        };
        let (tool_pill_x, tool_pill_w) = tool_slot_geometry(initial_tool);
        let stroke_pill_x = stroke_slot_x(stroke_width);
        let toolbar_slide = if ctx.initial_crop.is_some() { 1.0 } else { 0.0 };
        let base_for_detect = Arc::clone(&ctx.frame);
        let desktop = ctx.monitor.map(|monitor| monitor.area);
        let live = ctx.is_overlay;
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
            remember_region: ctx.remember_region,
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
            pref_saver: prefs_path.map(PrefSaver::new),
            save_path: ctx.save_path,
            record: ctx.record,
            color_mode: ctx.color_picker,
            busy_export: false,
            exporting: Vec::new(),
            exported: Vec::new(),
            asked_to_discard: Vec::new(),
            asked_to_record: None,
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
            held_key: None,
        };
        let detect_task = Task::perform(
            async move {
                let map = tokio::task::spawn_blocking(move || {
                    SnapMap::detect(&base_for_detect, desktop, live)
                })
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

    fn save_pref(&self, patch: ConfigPatch) {
        if let Some(saver) = &self.pref_saver {
            saver.queue(patch);
        }
    }

    fn handle_key(&mut self, event: keyboard::Event) -> Task<Message> {
        let keyboard::Event::KeyPressed {
            key,
            physical_key,
            modifiers,
            repeat,
            ..
        } = event
        else {
            return Task::none();
        };
        let latin = key.to_latin(physical_key).map(|ch| ch.to_ascii_lowercase());
        let can_discard = matches!(key, Key::Named(Named::Escape | Named::Enter))
            || (modifiers.control() && matches!(latin, Some('r' | 'g')));
        // The layer-shell backend sends key repeats with `repeat: false`.
        if can_discard && (self.held_key.replace(physical_key) == Some(physical_key) || repeat) {
            return Task::none();
        }
        self.handle_key_pressed(key, physical_key, modifiers)
    }

    fn handle_key_pressed(
        &mut self,
        key: Key,
        physical_key: keyboard::key::Physical,
        modifiers: keyboard::Modifiers,
    ) -> Task<Message> {
        let latin = key.to_latin(physical_key).map(|ch| ch.to_ascii_lowercase());

        if self.ocr_box.is_some() {
            if modifiers.control() && latin == Some('c') {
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
            if let Some(ch) = latin {
                match ch {
                    'c' => return self.update(Message::CopyAndExit),
                    's' => return self.update(Message::SaveImage),
                    'o' => return self.update(Message::OcrRegion),
                    'p' => return self.update(Message::PinImage),
                    'r' if self.can_record() => return self.update(Message::Record(Format::Mp4)),
                    'g' if self.can_record() => return self.update(Message::Record(Format::Gif)),
                    'a' => return self.update(Message::SelectFullScreen),
                    'z' if modifiers.shift() => return self.update(Message::Redo),
                    'z' => return self.update(Message::Undo),
                    'y' => return self.update(Message::Redo),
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
            _ => match latin {
                Some('1' | 'v') => self.update(Message::SelectTool(ToolKind::Select)),
                Some('2' | 'a') => self.update(Message::SelectTool(ToolKind::Arrow)),
                Some('3') => self.update(Message::SelectTool(ToolKind::Rect)),
                Some('r') if modifiers.shift() => self.update(Message::RepeatLastRegion),
                Some('r') => self.update(Message::SelectTool(ToolKind::Rect)),
                Some('4' | 'h') => self.update(Message::SelectTool(ToolKind::Highlight)),
                Some('5' | 'p') => self.update(Message::SelectTool(ToolKind::Pixelate)),
                Some('6' | 'b') => self.update(Message::SelectTool(ToolKind::Blur)),
                Some('7' | 'n') => self.update(Message::SelectTool(ToolKind::Callout)),
                Some('8' | 'f') => self.update(Message::SelectTool(ToolKind::Freehand)),
                Some('9' | 't') => self.update(Message::SelectTool(ToolKind::Text)),
                Some('0' | 'c') => self.update(Message::SelectTool(ToolKind::Censor)),
                Some('g') => self.update(Message::ToggleBeautify),
                Some('o') => self.update(Message::OcrRegion),
                Some('s') => self.update(Message::ToggleSnap),
                _ => Task::none(),
            },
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
            Message::KeyReleased(key) => {
                self.held_key.take_if(|held| *held == key);
                Task::none()
            }
            Message::FocusLost => {
                self.held_key = None;
                Task::none()
            }
            Message::SelectTool(tool) => {
                self.active_tool = tool;
                if tool != ToolKind::Select {
                    let key = tool_to_key(tool).to_owned();
                    self.config.last_tool = Some(key.clone());
                    self.save_pref(ConfigPatch {
                        last_tool: Some(key),
                        ..ConfigPatch::default()
                    });
                    self.selected_annotation = None;
                }
                if tool != ToolKind::Text {
                    return self.on_commit_text_input();
                }
                Task::none()
            }
            Message::SelectColor(color) => {
                self.active_color = color;
                let hex = color.to_hex();
                self.config.default_color_hex.clone_from(&hex);
                self.save_pref(ConfigPatch {
                    default_color_hex: Some(hex),
                    ..ConfigPatch::default()
                });
                Task::none()
            }
            Message::SelectStroke(width) => {
                self.stroke_width = width;
                self.config.default_stroke = width;
                self.save_pref(ConfigPatch {
                    default_stroke: Some(width),
                    ..ConfigPatch::default()
                });
                Task::none()
            }
            Message::ToggleBeautify => {
                self.beautify = !self.beautify;
                self.config.beautify_frame = self.beautify;
                self.save_pref(ConfigPatch {
                    beautify_frame: Some(self.beautify),
                    ..ConfigPatch::default()
                });
                Task::none()
            }
            Message::SetCrop(crop) => self.on_set_crop(crop),
            Message::SelectFullScreen => self.on_set_crop(Some(self.base_frame.full_rect())),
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
                let Some(saved) = self.config.last_region else {
                    self.set_toast("No previous region saved", false);
                    return Task::none();
                };
                if let Some(crop) =
                    clamp_region(saved, self.base_frame.width, self.base_frame.height)
                {
                    return self.on_set_crop(Some(crop));
                }
                self.set_toast("Saved region is outside this screen", false);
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
            Message::Record(format) => self.on_record(format),
            Message::CycleRecordQuality => {
                let quality = self.config.record_quality.next();
                self.config.record_quality = quality;
                self.save_pref(ConfigPatch {
                    record_quality: Some(quality),
                    ..ConfigPatch::default()
                });
                Task::none()
            }
            Message::CycleRecordFps => {
                let fps = match self.config.record_fps {
                    30 => 60,
                    60 => 120,
                    _ => 30,
                };
                self.config.record_fps = fps;
                self.save_pref(ConfigPatch {
                    record_fps: Some(fps),
                    ..ConfigPatch::default()
                });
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
