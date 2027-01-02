use super::{BoxSource, DetectedBox};
#[cfg(any(target_os = "linux", target_os = "windows"))]
use crate::Point;
use crate::Rect;

pub(super) fn clip_rect_to_frame(x: f32, y: f32, w: f32, h: f32, fw: u32, fh: u32) -> Option<Rect> {
    let x0 = x.max(0.0);
    let y0 = y.max(0.0);
    let x1 = (x + w).min(fw as f32);
    let y1 = (y + h).min(fh as f32);
    let cw = x1 - x0;
    let ch = y1 - y0;
    if cw < 48.0 || ch < 48.0 {
        return None;
    }
    Some(Rect::new(x0, y0, cw, ch))
}

/// Whether `rect` lies fully inside one of the windows in front of it.
#[cfg(any(target_os = "linux", target_os = "windows"))]
fn is_covered(rect: Rect, mut in_front: impl Iterator<Item = Rect>) -> bool {
    in_front.any(|front| {
        // Scaling to frame pixels can move equal edges apart by a rounding error.
        let front = front.expand(0.5);
        front.contains(Point::new(rect.x, rect.y))
            && front.contains(Point::new(rect.right(), rect.bottom()))
    })
}

/// Sort windows by layer, later ones in a layer being higher, and keep those not fully
/// covered, frontmost first.
#[cfg(target_os = "linux")]
fn uncovered_boxes<L: Ord>(mut windows: Vec<(L, DetectedBox)>) -> Vec<DetectedBox> {
    windows.sort_by(|(a, _), (b, _)| a.cmp(b));
    let mut kept: Vec<DetectedBox> = Vec::new();
    for (_, window) in windows.into_iter().rev() {
        if !is_covered(window.rect, kept.iter().map(|b| b.rect)) {
            kept.push(window);
        }
    }
    kept
}

#[cfg(target_os = "linux")]
pub(super) fn truncate_label(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut chars = trimmed.chars();
    let short: String = chars.by_ref().take(32).collect();
    if chars.next().is_some() {
        Some(format!("{short}…"))
    } else {
        Some(short)
    }
}

#[cfg(target_os = "linux")]
pub(super) struct FrameMap {
    x: f64,
    y: f64,
    scale_x: f64,
    scale_y: f64,
    frame_w: u32,
    frame_h: u32,
}

#[cfg(target_os = "linux")]
impl FrameMap {
    pub(super) fn new(desktop: Option<Rect>, frame_w: u32, frame_h: u32) -> Self {
        let d = desktop.unwrap_or(Rect::new(0.0, 0.0, frame_w as f32, frame_h as f32));
        Self {
            x: d.x.into(),
            y: d.y.into(),
            scale_x: f64::from(frame_w) / f64::from(d.w),
            scale_y: f64::from(frame_h) / f64::from(d.h),
            frame_w,
            frame_h,
        }
    }

    pub(super) fn clip(&self, x: f64, y: f64, w: f64, h: f64) -> Option<Rect> {
        clip_rect_to_frame(
            ((x - self.x) * self.scale_x) as f32,
            ((y - self.y) * self.scale_y) as f32,
            (w * self.scale_x) as f32,
            (h * self.scale_y) as f32,
            self.frame_w,
            self.frame_h,
        )
    }
}

#[cfg(target_os = "linux")]
pub(super) fn detect_os_windows(
    desktop: Option<Rect>,
    frame_w: u32,
    frame_h: u32,
) -> Vec<DetectedBox> {
    use std::process::Command;

    let desktop = desktop.or_else(crate::capture::logical_desktop_bounds);
    let map = FrameMap::new(desktop, frame_w, frame_h);

    if std::env::var_os("UMBRIEL_SOCKET").is_some()
        && let Ok(out) = Command::new("umbriel").args(["windows", "--json"]).output()
        && out.status.success()
        && let Ok(val) = serde_json::from_slice::<serde_json::Value>(&out.stdout)
        && let Some(arr) = val.as_array()
    {
        let mut boxes = Vec::new();
        for w in arr {
            let visible = w.get("visible").and_then(|v| v.as_bool()).unwrap_or(false);
            let minimized = w
                .get("minimized")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let tab_hidden = w
                .get("tab_hidden")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            if !visible || minimized || tab_hidden {
                continue;
            }
            let (Some(x), Some(y), Some(width), Some(height)) = (
                w.get("x").and_then(|v| v.as_f64()),
                w.get("y").and_then(|v| v.as_f64()),
                w.get("w").and_then(|v| v.as_f64()),
                w.get("h").and_then(|v| v.as_f64()),
            ) else {
                continue;
            };
            if let Some(rect) = map.clip(x, y, width, height) {
                let label = w
                    .get("title")
                    .and_then(|v| v.as_str())
                    .and_then(truncate_label)
                    .or_else(|| {
                        w.get("app_id")
                            .and_then(|v| v.as_str())
                            .and_then(truncate_label)
                    });
                boxes.push(DetectedBox {
                    rect,
                    label,
                    source: BoxSource::Window,
                    fitted: false,
                });
            }
        }
        return boxes;
    }

    if std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some()
        && let Some(clients) = hyprctl("clients")
        && let Some(monitors) = hyprctl("monitors")
    {
        return hyprland_boxes(&clients, &monitors, &map);
    }

    if std::env::var_os("SWAYSOCK").is_some()
        && let Ok(out) = Command::new("swaymsg").args(["-t", "get_tree"]).output()
        && out.status.success()
        && let Ok(root) = serde_json::from_slice::<serde_json::Value>(&out.stdout)
    {
        return sway_boxes(&root, &map);
    }

    Vec::new()
}

#[cfg(target_os = "linux")]
fn hyprctl(what: &str) -> Option<Vec<serde_json::Value>> {
    let out = std::process::Command::new("hyprctl")
        .args([what, "-j"])
        .output()
        .ok()?;
    serde_json::from_slice(&out.stdout).ok()
}

#[cfg(target_os = "linux")]
pub(super) fn hyprland_boxes(
    clients: &[serde_json::Value],
    monitors: &[serde_json::Value],
    map: &FrameMap,
) -> Vec<DetectedBox> {
    let workspace_id = |v: &serde_json::Value, key: &str| v[key]["id"].as_i64();
    let shown: Vec<i64> = monitors
        .iter()
        .filter_map(|m| {
            workspace_id(m, "specialWorkspace")
                .filter(|id| *id != 0)
                .or_else(|| workspace_id(m, "activeWorkspace"))
        })
        .collect();
    let is_shown = |w: &serde_json::Value| {
        w["mapped"].as_bool() == Some(true)
            && w["hidden"].as_bool() != Some(true)
            && (w["pinned"].as_bool() == Some(true)
                || workspace_id(w, "workspace").is_some_and(|id| shown.contains(&id)))
    };
    let is_fullscreen =
        |w: &serde_json::Value| w["fullscreen"].as_i64() == Some(2) || w["fullscreen"] == true;
    let covered: Vec<Option<i64>> = clients
        .iter()
        .filter(|w| is_shown(w) && is_fullscreen(w))
        .map(|w| workspace_id(w, "workspace"))
        .collect();

    let windows = clients
        .iter()
        .filter(|w| is_shown(w))
        .filter(|w| is_fullscreen(w) || !covered.contains(&workspace_id(w, "workspace")))
        .filter_map(|w| {
            let rect = map.clip(
                w["at"][0].as_f64()?,
                w["at"][1].as_f64()?,
                w["size"][0].as_f64()?,
                w["size"][1].as_f64()?,
            )?;
            let label = ["title", "class"]
                .iter()
                .find_map(|key| w[*key].as_str().and_then(truncate_label));
            let layer = (
                w["pinned"].as_bool() == Some(true),
                w["floating"].as_bool() == Some(true),
                w["fullscreen"].as_i64().is_some_and(|mode| mode != 0),
            );
            let found = DetectedBox {
                rect,
                label,
                source: BoxSource::Window,
                fitted: false,
            };
            Some((layer, found))
        })
        .collect();
    uncovered_boxes(windows)
}

#[cfg(target_os = "linux")]
pub(super) fn sway_boxes(root: &serde_json::Value, map: &FrameMap) -> Vec<DetectedBox> {
    let mut windows = Vec::new();
    collect_sway_nodes(root, false, map, &mut windows);
    uncovered_boxes(windows)
}

#[cfg(target_os = "linux")]
fn collect_sway_nodes(
    node: &serde_json::Value,
    floating: bool,
    map: &FrameMap,
    out: &mut Vec<(bool, DetectedBox)>,
) {
    let is_visible = node
        .get("visible")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let node_type = node.get("type").and_then(|v| v.as_str()).unwrap_or("");
    let has_nodes = node
        .get("nodes")
        .and_then(|v| v.as_array())
        .is_some_and(|a| !a.is_empty());
    let has_floating = node
        .get("floating_nodes")
        .and_then(|v| v.as_array())
        .is_some_and(|a| !a.is_empty());

    if is_visible
        && !has_nodes
        && !has_floating
        && matches!(node_type, "con" | "floating_con")
        && let Some(r) = node.get("rect")
        && let (Some(x), Some(y), Some(w), Some(h)) = (
            r.get("x").and_then(|v| v.as_f64()),
            r.get("y").and_then(|v| v.as_f64()),
            r.get("width").and_then(|v| v.as_f64()),
            r.get("height").and_then(|v| v.as_f64()),
        )
        && let Some(rect) = map.clip(x, y, w, h)
    {
        let label = node
            .get("name")
            .and_then(|v| v.as_str())
            .and_then(truncate_label)
            .or_else(|| {
                node.get("app_id")
                    .and_then(|v| v.as_str())
                    .and_then(truncate_label)
            });
        let found = DetectedBox {
            rect,
            label,
            source: BoxSource::Window,
            fitted: false,
        };
        out.push((floating, found));
    }

    for key in ["nodes", "floating_nodes"] {
        if let Some(children) = node.get(key).and_then(|v| v.as_array()) {
            for child in children {
                collect_sway_nodes(child, floating || key == "floating_nodes", map, out);
            }
        }
    }
}

#[cfg(target_os = "windows")]
pub(super) fn detect_os_windows(
    desktop: Option<Rect>,
    frame_w: u32,
    frame_h: u32,
) -> Vec<DetectedBox> {
    use ::windows::Win32::Foundation::{HWND, LPARAM, RECT};
    use ::windows::Win32::Graphics::Dwm::{
        DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
    };
    use ::windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GWL_EXSTYLE, GetSystemMetrics, GetWindowLongW, GetWindowRect,
        GetWindowThreadProcessId, IsIconic, IsWindowVisible, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
        WS_EX_LAYERED, WS_EX_TRANSPARENT,
    };
    use ::windows::core::BOOL;

    struct Ctx {
        origin: Point,
        frame_w: u32,
        frame_h: u32,
        out: Vec<DetectedBox>,
        opaque: Vec<Rect>,
    }

    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        unsafe {
            if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
                return BOOL(1);
            }
            // Windows on other virtual desktops and suspended Store apps still count as visible.
            let mut cloaked = 0u32;
            let asked = DwmGetWindowAttribute(
                hwnd,
                DWMWA_CLOAKED,
                (&raw mut cloaked).cast(),
                size_of::<u32>() as u32,
            );
            // Reticle's own window opens after the capture and covers everything in it.
            let mut owner = 0u32;
            GetWindowThreadProcessId(hwnd, Some(&raw mut owner));
            if (asked.is_ok() && cloaked != 0) || owner == std::process::id() {
                return BOOL(1);
            }
            let mut r = RECT::default();
            let visible_part = DwmGetWindowAttribute(
                hwnd,
                DWMWA_EXTENDED_FRAME_BOUNDS,
                (&raw mut r).cast(),
                size_of::<RECT>() as u32,
            );
            if visible_part.is_ok() || GetWindowRect(hwnd, &mut r).is_ok() {
                let ctx = &mut *(lparam.0 as *mut Ctx);
                let w = (r.right - r.left) as f32;
                let h = (r.bottom - r.top) as f32;
                let x = r.left as f32 - ctx.origin.x;
                let y = r.top as f32 - ctx.origin.y;
                if let Some(rect) = clip_rect_to_frame(x, y, w, h, ctx.frame_w, ctx.frame_h)
                    && !is_covered(rect, ctx.opaque.iter().copied())
                {
                    // Full-screen overlays of other apps are see-through and hide nothing.
                    let see_through = (WS_EX_LAYERED | WS_EX_TRANSPARENT).0;
                    if GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & see_through == 0 {
                        ctx.opaque.push(rect);
                    }
                    ctx.out.push(DetectedBox {
                        rect,
                        label: None,
                        source: BoxSource::Window,
                        fitted: false,
                    });
                }
            }
            BOOL(1)
        }
    }

    let origin = desktop.map_or_else(
        || unsafe {
            Point::new(
                GetSystemMetrics(SM_XVIRTUALSCREEN) as f32,
                GetSystemMetrics(SM_YVIRTUALSCREEN) as f32,
            )
        },
        |area| Point::new(area.x, area.y),
    );
    let mut ctx = Ctx {
        origin,
        frame_w,
        frame_h,
        out: Vec::new(),
        opaque: Vec::new(),
    };
    unsafe {
        let _ = EnumWindows(Some(enum_proc), LPARAM(&mut ctx as *mut Ctx as isize));
    }
    ctx.out
}

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
pub(super) fn detect_os_windows(
    _desktop: Option<Rect>,
    _frame_w: u32,
    _frame_h: u32,
) -> Vec<DetectedBox> {
    Vec::new()
}
