#[cfg(not(target_os = "windows"))]
use crate::now_unix_secs;
use crate::{RgbaFrame, write_file_atomic};
use image::ImageEncoder;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Encode an `RgbaFrame` into a PNG byte buffer.
pub fn encode_png(frame: &RgbaFrame) -> io::Result<Vec<u8>> {
    let mut out = Vec::new();
    let encoder = image::codecs::png::PngEncoder::new(&mut out);
    encoder
        .write_image(
            &frame.pixels,
            frame.width,
            frame.height,
            image::ExtendedColorType::Rgba8,
        )
        .map_err(io::Error::other)?;
    Ok(out)
}

#[cfg(target_os = "linux")]
fn run_wl_copy(args: &[&str], bytes: &[u8]) -> io::Result<()> {
    use std::io::Write;
    use std::process::{Command, Stdio};

    let mut child = Command::new("wl-copy")
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|err| {
            if err.kind() == io::ErrorKind::NotFound {
                io::Error::new(io::ErrorKind::NotFound, "Install wl-clipboard to copy")
            } else {
                err
            }
        })?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(bytes)?;
    }
    let status = child.wait()?;
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!("wl-copy exited with {status}")))
    }
}

/// Copy a PNG image to the OS clipboard (`wl-copy` on Wayland, `arboard` otherwise).
pub fn copy_png_to_clipboard(png_bytes: &[u8], frame: &RgbaFrame) -> io::Result<()> {
    #[cfg(target_os = "linux")]
    if is_wayland() {
        return run_wl_copy(&["--type", "image/png"], png_bytes);
    }

    let _ = png_bytes;
    let mut cb = arboard::Clipboard::new().map_err(io::Error::other)?;
    cb.set_image(arboard::ImageData {
        width: frame.width as usize,
        height: frame.height as usize,
        bytes: std::borrow::Cow::Borrowed(&frame.pixels),
    })
    .map_err(io::Error::other)
}

/// Copy plain UTF-8 text (e.g. a `#RRGGBB` color) to the OS clipboard.
pub fn copy_text_to_clipboard(text: &str) -> io::Result<()> {
    #[cfg(target_os = "linux")]
    if is_wayland() {
        // Explicit MIME type stops wl-copy from invoking xdg-mime guessing on short or magic-header text.
        return run_wl_copy(&["--type", "text/plain;charset=utf-8"], text.as_bytes());
    }

    let mut cb = arboard::Clipboard::new().map_err(io::Error::other)?;
    cb.set_text(text.to_string()).map_err(io::Error::other)
}

/// Save PNG bytes atomically to `explicit_path` or a timestamped file inside `dir`.
pub fn save_png(png_bytes: &[u8], dir: &Path, explicit_path: Option<&Path>) -> io::Result<PathBuf> {
    let target = match explicit_path {
        Some(p) => {
            if let Some(parent) = p.parent()
                && !parent.as_os_str().is_empty()
            {
                fs::create_dir_all(parent)?;
            }
            p.to_path_buf()
        }
        None => timestamped_path(dir, "png")?,
    };
    write_file_atomic(&target, png_bytes)?;
    Ok(target)
}

pub fn timestamped_path(dir: &Path, extension: &str) -> io::Result<PathBuf> {
    fs::create_dir_all(dir)?;
    let stamp = current_timestamp();
    let mut candidate = dir.join(format!("reticle-{stamp}.{extension}"));
    let mut suffix = 1usize;
    while candidate.exists() && suffix < 1_000 {
        candidate = dir.join(format!("reticle-{stamp}-{suffix}.{extension}"));
        suffix += 1;
    }
    Ok(candidate)
}

pub fn run_after_save(command: &[String], file: &Path) -> io::Result<()> {
    let Some((program, args)) = command.split_first() else {
        return Ok(());
    };
    let mut command = std::process::Command::new(program);
    #[cfg(target_os = "windows")]
    std::os::windows::process::CommandExt::creation_flags(&mut command, crate::CREATE_NO_WINDOW);
    let mut child = match command
        .args(after_save_args(args, file))
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::inherit())
        .spawn()
    {
        Ok(child) => child,
        Err(e) => {
            return Err(io::Error::new(
                e.kind(),
                format!("Saved, but could not run {program}: {e}"),
            ));
        }
    };
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

fn after_save_args(args: &[String], file: &Path) -> Vec<OsString> {
    let mut out = Vec::with_capacity(args.len());
    let mut replaced = false;
    for arg in args {
        if arg == "{file}" {
            out.push(file.as_os_str().to_owned());
            replaced = true;
        } else if arg.contains("{file}") {
            out.push(OsString::from(
                arg.replace("{file}", &file.to_string_lossy()),
            ));
            replaced = true;
        } else {
            out.push(OsString::from(arg));
        }
    }
    if !replaced {
        out.push(file.as_os_str().to_owned());
    }
    out
}

#[cfg(target_os = "linux")]
fn is_wayland() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some()
        || std::env::var("XDG_SESSION_TYPE").is_ok_and(|v| v.eq_ignore_ascii_case("wayland"))
}

fn current_timestamp() -> String {
    #[cfg(target_os = "windows")]
    {
        let st = unsafe { ::windows::Win32::System::SystemInformation::GetLocalTime() };
        format!(
            "{:04}-{:02}-{:02}_{:02}-{:02}-{:02}",
            st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond
        )
    }

    #[cfg(not(target_os = "windows"))]
    format_timestamp(now_unix_secs())
}

#[cfg(not(target_os = "windows"))]
fn format_timestamp(unix_secs: u64) -> String {
    #[cfg(target_os = "linux")]
    {
        let secs = unix_secs as libc::time_t;
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        let ptr = unsafe { libc::localtime_r(&secs, &mut tm) };
        if !ptr.is_null() {
            return format!(
                "{:04}-{:02}-{:02}_{:02}-{:02}-{:02}",
                tm.tm_year + 1900,
                tm.tm_mon + 1,
                tm.tm_mday,
                tm.tm_hour,
                tm.tm_min,
                tm.tm_sec
            );
        }
    }

    // Pure-Rust UTC fallback (Howard Hinnant's civil-from-days algorithm).
    let days = (unix_secs / 86_400) as i64;
    let rem = unix_secs % 86_400;
    let hour = rem / 3_600;
    let min = (rem % 3_600) / 60;
    let sec = rem % 60;

    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(m <= 2);
    format!("{year:04}-{m:02}-{d:02}_{hour:02}-{min:02}-{sec:02}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ColorRgba;

    #[test]
    fn png_encode_and_atomic_save_round_trip() {
        let frame = RgbaFrame::new_filled(12, 8, ColorRgba::BLUE);
        let bytes = encode_png(&frame).expect("encode png");
        let decoded = image::load_from_memory(&bytes)
            .expect("decode png")
            .to_rgba8();
        assert_eq!(decoded.dimensions(), (12, 8));
        assert_eq!(decoded.get_pixel(0, 0).0, [0x3B, 0x82, 0xF6, 0xFF]);

        let dir = std::env::temp_dir().join(format!("reticle-save-test-{}", std::process::id()));
        let saved = save_png(&bytes, &dir, None).expect("save png");
        assert!(saved.is_file());
        let saved_bytes = fs::read(&saved).expect("read saved");
        assert_eq!(saved_bytes, bytes);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn pictures_saved_in_the_same_second_do_not_replace_each_other() {
        let dir = std::env::temp_dir().join(format!("reticle-same-second-{}", std::process::id()));
        let saved = [b"one", b"two", b"six"]
            .map(|bytes| (save_png(bytes, &dir, None).expect("save"), bytes));
        let kept: Vec<_> = saved
            .iter()
            .map(|(path, _)| fs::read(path).expect("read"))
            .collect();
        let _ = fs::remove_dir_all(&dir);
        assert_eq!(kept[0], b"one");
        assert_eq!(kept[1], b"two");
        assert_eq!(kept[2], b"six");
    }

    #[test]
    fn after_save_args_substitutes_and_appends_file() {
        let file = Path::new("/tmp/shot.png");

        let exact = after_save_args(&["{file}".to_string()], file);
        assert_eq!(exact, vec![OsString::from("/tmp/shot.png")]);

        let embedded = after_save_args(&["--file={file}".to_string()], file);
        assert_eq!(embedded, vec![OsString::from("--file=/tmp/shot.png")]);

        let appended = after_save_args(&["send".to_string()], file);
        assert_eq!(
            appended,
            vec![OsString::from("send"), OsString::from("/tmp/shot.png")]
        );
    }

    #[cfg(unix)]
    #[test]
    fn run_after_save_reports_missing_program() {
        let err = run_after_save(
            &["reticle-no-such-program".to_string()],
            Path::new("/tmp/a.png"),
        )
        .expect_err("missing program must fail");
        assert!(err.to_string().contains("Saved, but could not run"));
        assert!(run_after_save(&[], Path::new("/tmp/a.png")).is_ok());
    }
}
