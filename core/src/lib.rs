pub mod annotations;
pub mod capture;
pub mod config;
pub mod detect;
pub mod ocr;
pub mod output;
#[cfg(target_os = "linux")]
mod portal;
pub mod record;
pub mod render;
pub mod shapes;
pub mod updates;

use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static ATOMIC_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct Point {
    pub x: f32,
    pub y: f32,
}

impl Point {
    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }

    pub fn distance_to(self, other: Self) -> f32 {
        let dx = self.x - other.x;
        let dy = self.y - other.y;
        (dx * dx + dy * dy).sqrt()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    pub fn from_points(a: Point, b: Point) -> Self {
        let x = a.x.min(b.x);
        let y = a.y.min(b.y);
        let w = (a.x - b.x).abs();
        let h = (a.y - b.y).abs();
        Self { x, y, w, h }
    }

    pub fn normalized(self) -> Self {
        let x = if self.w < 0.0 {
            self.x + self.w
        } else {
            self.x
        };
        let y = if self.h < 0.0 {
            self.y + self.h
        } else {
            self.y
        };
        Self {
            x,
            y,
            w: self.w.abs(),
            h: self.h.abs(),
        }
    }

    pub fn right(self) -> f32 {
        self.x + self.w
    }

    pub fn bottom(self) -> f32 {
        self.y + self.h
    }

    pub fn center(self) -> Point {
        Point::new(self.x + self.w * 0.5, self.y + self.h * 0.5)
    }

    pub fn contains(self, p: Point) -> bool {
        let r = self.normalized();
        p.x >= r.x && p.x <= r.right() && p.y >= r.y && p.y <= r.bottom()
    }

    pub fn expand(self, margin: f32) -> Self {
        let r = self.normalized();
        Self {
            x: r.x - margin,
            y: r.y - margin,
            w: (r.w + margin * 2.0).max(0.0),
            h: (r.h + margin * 2.0).max(0.0),
        }
    }

    pub fn translate(self, dx: f32, dy: f32) -> Self {
        Self {
            x: self.x + dx,
            y: self.y + dy,
            w: self.w,
            h: self.h,
        }
    }

    pub fn to_whole_pixels(self) -> Self {
        Self::from_points(
            Point::new(self.x.round(), self.y.round()),
            Point::new(self.right().round(), self.bottom().round()),
        )
    }

    pub fn clamp_to(self, width: u32, height: u32) -> Self {
        let r = self.normalized();
        let max_w = width as f32;
        let max_h = height as f32;
        let x0 = r.x.clamp(0.0, max_w);
        let y0 = r.y.clamp(0.0, max_h);
        let x1 = r.right().clamp(x0, max_w);
        let y1 = r.bottom().clamp(y0, max_h);
        Self {
            x: x0,
            y: y0,
            w: x1 - x0,
            h: y1 - y0,
        }
    }

    pub fn to_pixel_bounds(self, max_w: u32, max_h: u32) -> Option<(u32, u32, u32, u32)> {
        if max_w == 0 || max_h == 0 {
            return None;
        }
        let r = self.normalized();
        let x0 = (r.x.floor().max(0.0) as u32).min(max_w);
        let y0 = (r.y.floor().max(0.0) as u32).min(max_h);
        let x1 = (r.right().ceil().max(0.0) as u32).min(max_w);
        let y1 = (r.bottom().ceil().max(0.0) as u32).min(max_h);
        if x1 <= x0 || y1 <= y0 {
            return None;
        }
        Some((x0, y0, x1 - x0, y1 - y0))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ColorRgba {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl ColorRgba {
    pub const RED: Self = Self::rgb(0xEF, 0x44, 0x44);
    pub const AMBER: Self = Self::rgb(0xF5, 0x9E, 0x0B);
    pub const GREEN: Self = Self::rgb(0x10, 0xB9, 0x81);
    pub const BLUE: Self = Self::rgb(0x3B, 0x82, 0xF6);
    pub const VIOLET: Self = Self::rgb(0x8B, 0x5C, 0xF6);
    pub const WHITE: Self = Self::rgb(0xF4, 0xF4, 0xF5);
    pub const BLACK: Self = Self::rgb(0x11, 0x12, 0x16);

    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    pub fn with_alpha(self, a: u8) -> Self {
        Self { a, ..self }
    }

    pub fn from_hex(hex: &str) -> Option<Self> {
        let s = hex.trim().trim_start_matches('#');
        match s.len() {
            6 => {
                let r = u8::from_str_radix(&s[0..2], 16).ok()?;
                let g = u8::from_str_radix(&s[2..4], 16).ok()?;
                let b = u8::from_str_radix(&s[4..6], 16).ok()?;
                Some(Self::rgb(r, g, b))
            }
            8 => {
                let r = u8::from_str_radix(&s[0..2], 16).ok()?;
                let g = u8::from_str_radix(&s[2..4], 16).ok()?;
                let b = u8::from_str_radix(&s[4..6], 16).ok()?;
                let a = u8::from_str_radix(&s[6..8], 16).ok()?;
                Some(Self::rgba(r, g, b, a))
            }
            3 => {
                let r = u8::from_str_radix(&s[0..1], 16).ok()? * 17;
                let g = u8::from_str_radix(&s[1..2], 16).ok()? * 17;
                let b = u8::from_str_radix(&s[2..3], 16).ok()? * 17;
                Some(Self::rgb(r, g, b))
            }
            _ => None,
        }
    }

    pub fn to_hex(self) -> String {
        format!("#{:02X}{:02X}{:02X}", self.r, self.g, self.b)
    }
}

/// Raw tightly-packed RGBA8 framebuffer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RgbaFrame {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

impl RgbaFrame {
    pub fn new_filled(width: u32, height: u32, color: ColorRgba) -> Self {
        let count = (width as usize) * (height as usize);
        let mut pixels = Vec::with_capacity(count * 4);
        let px = [color.r, color.g, color.b, color.a];
        for _ in 0..count {
            pixels.extend_from_slice(&px);
        }
        Self {
            width,
            height,
            pixels,
        }
    }

    pub fn full_rect(&self) -> Rect {
        Rect::new(0.0, 0.0, self.width as f32, self.height as f32)
    }

    pub fn pixel_at(&self, x: u32, y: u32) -> Option<[u8; 4]> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let idx = ((y as usize) * (self.width as usize) + (x as usize)) * 4;
        let slice = self.pixels.get(idx..idx + 4)?;
        Some([slice[0], slice[1], slice[2], slice[3]])
    }

    pub fn crop(&self, rect: Rect) -> Self {
        let Some((x0, y0, w, h)) = rect.to_pixel_bounds(self.width, self.height) else {
            return Self::new_filled(1, 1, ColorRgba::BLACK);
        };
        let mut out = vec![0u8; (w as usize) * (h as usize) * 4];
        let src_stride = (self.width as usize) * 4;
        let dst_stride = (w as usize) * 4;
        for row in 0..h as usize {
            let src_start = ((y0 as usize) + row) * src_stride + (x0 as usize) * 4;
            let dst_start = row * dst_stride;
            out[dst_start..dst_start + dst_stride]
                .copy_from_slice(&self.pixels[src_start..src_start + dst_stride]);
        }
        Self {
            width: w,
            height: h,
            pixels: out,
        }
    }
}

#[cfg(target_os = "windows")]
pub(crate) const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[cfg(target_os = "windows")]
pub fn attach_parent_console() {
    use ::windows::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
    let _ = unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
}

#[cfg(target_os = "windows")]
pub fn show_error_box(message: &str) {
    use ::windows::Win32::System::Console::GetConsoleWindow;
    use ::windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_SETFOREGROUND, MessageBoxW};
    use ::windows::core::{HSTRING, w};
    unsafe {
        if GetConsoleWindow().is_invalid() {
            let style = MB_ICONERROR | MB_SETFOREGROUND;
            MessageBoxW(None, &HSTRING::from(message), w!("Reticle"), style);
        }
    }
}

pub fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Resolve symlinks so atomic rewrites update the target instead of replacing the link,
/// even when the final target file does not exist yet.
pub(crate) fn follow_link(path: &Path) -> std::path::PathBuf {
    if let Ok(canon) = fs::canonicalize(path) {
        return canon;
    }
    let mut current = path.to_path_buf();
    for _ in 0..16 {
        match fs::read_link(&current) {
            Ok(target) => {
                current = if target.is_absolute() {
                    target
                } else {
                    current
                        .parent()
                        .map(|parent| parent.join(&target))
                        .unwrap_or(target)
                };
            }
            Err(_) => break,
        }
    }
    current
}

/// Write `bytes` atomically to `path` via a unique temp file in the same directory.
/// A symlink at `path` is replaced, never followed: in a shared folder it may be someone else's.
pub fn write_file_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    if !parent.as_os_str().is_empty() {
        fs::create_dir_all(parent)?;
    }

    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".to_string());
    let pid = std::process::id();

    let (tmp_path, mut file) = {
        let mut attempt = 0usize;
        loop {
            let seq = ATOMIC_SEQ.fetch_add(1, Ordering::Relaxed);
            let candidate = parent.join(format!(".{file_name}.{pid}.{seq}.tmp"));
            let mut options = OpenOptions::new();
            options.write(true).create_new(true);
            // Pinned screenshots and `config.json` must stay user-only readable on
            // multi-user hosts, so never let the temp file be created group/world
            // readable (the process umask would otherwise decide).
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            match options.open(&candidate) {
                Ok(f) => break (candidate, f),
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists && attempt < 16 => {
                    attempt += 1;
                }
                Err(err) => return Err(err),
            }
        }
    };

    let write_res = (|| {
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(())
    })();
    drop(file);

    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    #[cfg(windows)]
    {
        use ::windows::Win32::Storage::FileSystem::{
            MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
        };
        use ::windows::core::PCWSTR;
        use std::os::windows::ffi::OsStrExt;

        let src: Vec<u16> = tmp_path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let dst: Vec<u16> = path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let res = unsafe {
            MoveFileExW(
                PCWSTR(src.as_ptr()),
                PCWSTR(dst.as_ptr()),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        };
        if let Err(err) = res {
            let _ = fs::remove_file(&tmp_path);
            return Err(io::Error::other(err.to_string()));
        }
        Ok(())
    }

    #[cfg(not(windows))]
    {
        if let Err(err) = fs::rename(&tmp_path, path) {
            let _ = fs::remove_file(&tmp_path);
            return Err(err);
        }
        Ok(())
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn atomic_writes_create_user_only_files() {
        let seq = ATOMIC_SEQ.fetch_add(1, Ordering::Relaxed);
        let name = format!("reticle-atomic-mode-{}-{seq}", std::process::id());
        let dir = std::env::temp_dir().join(name);
        let path = dir.join("config.json");
        write_file_atomic(&path, b"{\"ok\":true}").expect("atomic write should succeed");
        let mode = fs::metadata(&path)
            .expect("written file should exist")
            .permissions()
            .mode()
            & 0o777;
        let _ = fs::remove_dir_all(&dir);
        assert_eq!(mode, 0o600, "file mode was {mode:#o}, expected 0o600");
    }

    #[test]
    fn atomic_writes_replace_a_link_and_spare_its_target() {
        let dir = std::env::temp_dir().join(format!("reticle-atomic-link-{}", std::process::id()));
        fs::create_dir_all(&dir).expect("create folder");
        let (target, link) = (dir.join("precious"), dir.join("pin.png"));
        fs::write(&target, "keep").expect("write target");
        std::os::unix::fs::symlink(&target, &link).expect("create link");
        write_file_atomic(&link, b"png").expect("atomic write should succeed");
        let (kept, written) = (fs::read(&target), fs::read(&link));
        let still_link = link.is_symlink();
        let _ = fs::remove_dir_all(&dir);
        assert_eq!(kept.expect("target"), b"keep");
        assert_eq!(written.expect("written file"), b"png");
        assert!(!still_link);
    }
}
