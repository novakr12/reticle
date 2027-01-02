#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]

mod app;
mod bars;
mod canvas;
mod icons;
mod ocr_box;
mod pin;
#[cfg(target_os = "linux")]
mod recorder;
mod theme;

use app::{App, LaunchContext};
use reticle_core::config::Config;
use reticle_core::record::Format;
use reticle_core::{Rect, capture, output};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

#[derive(Debug, Clone, PartialEq)]
struct CliOptions {
    full: bool,
    copy: bool,
    save: bool,
    save_path: Option<PathBuf>,
    input_file: Option<PathBuf>,
    pin_file: Option<PathBuf>,
    cleanup_pin: bool,
    delay_ms: u64,
    record: bool,
    record_region: Option<Rect>,
    gif: bool,
    color: bool,
    repeat: bool,
    help: bool,
    version: bool,
}

fn parse_args(args: &[String]) -> Result<CliOptions, String> {
    let mut opts = CliOptions {
        full: false,
        copy: false,
        save: false,
        save_path: None,
        input_file: None,
        pin_file: None,
        cleanup_pin: false,
        delay_ms: 0,
        record: false,
        record_region: None,
        gif: false,
        color: false,
        repeat: false,
        help: false,
        version: false,
    };

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--region" | "-r" => {
                opts.full = false;
            }
            "--full" | "-f" => {
                opts.full = true;
            }
            "--copy" | "-c" => {
                opts.copy = true;
            }
            "--save" | "-s" => {
                opts.save = true;
                if let Some(next) = args.get(i + 1)
                    && !next.starts_with('-')
                {
                    opts.save_path = Some(PathBuf::from(next));
                    i += 1;
                }
            }
            "--file" => {
                let Some(next) = args.get(i + 1) else {
                    return Err("--file requires a path".to_string());
                };
                opts.input_file = Some(PathBuf::from(next));
                i += 1;
            }
            "--pin" => {
                let Some(next) = args.get(i + 1) else {
                    return Err("--pin requires a path".to_string());
                };
                opts.pin_file = Some(PathBuf::from(next));
                i += 1;
            }
            "--cleanup" => {
                opts.cleanup_pin = true;
            }
            "--delay" => {
                let Some(next) = args.get(i + 1) else {
                    return Err("--delay requires milliseconds".to_string());
                };
                opts.delay_ms = next
                    .parse::<u64>()
                    .map_err(|_| format!("invalid --delay value: {next}"))?;
                i += 1;
            }
            "--record" => {
                opts.record = true;
            }
            "--record-region" => {
                let region = args.get(i + 1).and_then(|value| parse_region(value));
                if region.is_none() {
                    return Err("--record-region requires X,Y,WIDTH,HEIGHT".to_string());
                }
                opts.record_region = region;
                i += 1;
            }
            "--gif" => {
                opts.gif = true;
            }
            "--color" => {
                opts.color = true;
            }
            "--repeat" => {
                opts.repeat = true;
            }
            "--help" | "-h" => {
                opts.help = true;
            }
            "--version" | "-V" => {
                opts.version = true;
            }
            other => {
                return Err(format!("unknown argument: {other}"));
            }
        }
        i += 1;
    }

    if opts.gif && !opts.record && opts.record_region.is_none() {
        return Err("--gif needs --record".to_string());
    }
    Ok(opts)
}

fn parse_region(value: &str) -> Option<Rect> {
    let numbers: Vec<f32> = value
        .split(',')
        .map(|n| n.parse().ok().filter(|n: &f32| n.is_finite()))
        .collect::<Option<_>>()?;
    let [x, y, w, h] = numbers[..] else {
        return None;
    };
    (w > 0.0 && h > 0.0).then(|| Rect::new(x, y, w, h))
}

#[cfg(target_os = "linux")]
fn record(region: Rect, format: Format) -> ! {
    let code = match recorder::run(region, format) {
        Ok(()) => 0,
        Err(err) => {
            eprintln!("recording failed: {err}");
            1
        }
    };
    std::process::exit(code);
}

fn notify(title: &str, body: &str) {
    #[cfg(target_os = "linux")]
    reticle_core::record::notify(title, body);
    #[cfg(not(target_os = "linux"))]
    let _ = (title, body);
}

fn warn(message: &str) {
    eprintln!("{message}");
    notify("Reticle", message);
    #[cfg(windows)]
    reticle_core::show_error_box(message);
}

fn fail(message: &str) -> ! {
    eprintln!("{message}");
    notify("Screenshot failed", message);
    #[cfg(windows)]
    reticle_core::show_error_box(message);
    std::process::exit(1);
}

fn print_help() {
    println!(
        "Reticle {}\n\
         Fast, local-first screenshot and annotation tool\n\n\
         USAGE:\n\
           reticle [OPTIONS]\n\n\
         OPTIONS:\n\
           -r, --region         Open overlay to select a region (default)\n\
           -f, --full           Select the full screen\n\
           -c, --copy           Copy directly to clipboard (headless with --full)\n\
           -s, --save [PATH]    Save PNG to PATH or default Screenshots folder\n\
               --file <PATH>    Open an existing image for annotation\n\
               --pin <PATH>     Float an existing image as a pinned preview\n\
               --delay <MS>     Wait MS milliseconds before capturing\n\
               --record         Record a region as MP4, or stop the running recording\n\
               --gif            With --record, save a GIF instead\n\
           -h, --help           Show this help\n\
           -V, --version        Show version",
        env!("CARGO_PKG_VERSION")
    );
}

fn main() {
    #[cfg(windows)]
    reticle_core::attach_parent_console();

    let raw_args: Vec<String> = std::env::args().skip(1).collect();
    let opts = match parse_args(&raw_args) {
        Ok(o) => o,
        Err(err) => {
            eprintln!("error: {err}\nRun `reticle --help` for usage.");
            std::process::exit(2);
        }
    };

    if opts.help {
        print_help();
        return;
    }
    if opts.version {
        println!("reticle {}", env!("CARGO_PKG_VERSION"));
        return;
    }

    if let Some(pin_path) = &opts.pin_file {
        let frame = match capture::load_image_file(pin_path) {
            Ok(f) => f,
            Err(err) => {
                eprintln!("failed to open {}: {err}", pin_path.display());
                std::process::exit(1);
            }
        };
        if opts.cleanup_pin {
            let _ = std::fs::remove_file(pin_path);
        }
        if let Err(err) = pin::run(Arc::new(frame)) {
            eprintln!("pin window error: {err}");
            std::process::exit(1);
        }
        return;
    }

    let format = if opts.gif { Format::Gif } else { Format::Mp4 };
    #[cfg(target_os = "linux")]
    {
        if let Some(region) = opts.record_region {
            record(region, format);
        }
        if opts.record && reticle_core::record::stop_running() {
            return;
        }
    }
    #[cfg(not(target_os = "linux"))]
    if opts.record || opts.record_region.is_some() {
        eprintln!("recording is only available on Linux");
        std::process::exit(1);
    }

    if opts.delay_ms > 0 {
        std::thread::sleep(Duration::from_millis(opts.delay_ms));
    }

    #[cfg(target_os = "linux")]
    if opts.record && opts.full {
        let Some(desktop) = capture::logical_desktop_bounds() else {
            eprintln!("recording failed: no Wayland display detected");
            std::process::exit(1);
        };
        record(desktop, format);
    }

    let focused = if opts.full || opts.input_file.is_some() {
        None
    } else {
        capture::capture_focused_monitor()
    };
    let (focused_frame, monitor) = focused.unzip();
    let frame = match &opts.input_file {
        Some(path) => match capture::load_image_file(path) {
            Ok(f) => f,
            Err(err) => {
                eprintln!("failed to open {}: {err}", path.display());
                std::process::exit(1);
            }
        },
        None => focused_frame.unwrap_or_else(|| {
            capture::capture_screen().unwrap_or_else(|err| fail(&format!("capture failed: {err}")))
        }),
    };

    // Headless mode for `--full --copy` / `--full --save`.
    if opts.full && (opts.copy || opts.save) {
        let png = match output::encode_png(&frame) {
            Ok(b) => b,
            Err(err) => fail(&format!("PNG encode failed: {err}")),
        };
        let mut saved = None;
        if opts.save {
            let cfg = Config::load();
            if let Some(message) = cfg.damage_message() {
                eprintln!("{message}");
                notify("Reticle", &message);
            }
            match output::save_png(&png, &cfg.effective_save_dir(), opts.save_path.as_deref()) {
                Ok(path) => {
                    println!("{}", path.display());
                    saved = Some((path, cfg.after_save));
                }
                Err(err) => fail(&format!("save failed: {err}")),
            }
        }
        let copied = if opts.copy {
            output::copy_png_to_clipboard(&png, &frame)
        } else {
            Ok(())
        };
        // After copying, because the warning box on Windows waits for a click.
        if let Some((path, after_save)) = &saved
            && let Err(err) = output::run_after_save(after_save, path)
        {
            warn(&err.to_string());
        }
        if let Err(err) = copied {
            fail(&format!("clipboard copy failed: {err}"));
        }
        let body = saved.as_ref().map(|(path, _)| path.display().to_string());
        let title = match (&body, opts.copy) {
            (Some(_), true) => "Screenshot saved and copied",
            (Some(_), false) => "Screenshot saved",
            (None, _) => "Screenshot copied",
        };
        notify(title, body.as_deref().unwrap_or(""));
        return;
    }

    let config = Config::load();
    let fullscreen = opts.input_file.is_none();
    let initial_crop = if opts.full || opts.input_file.is_some() {
        Some(frame.full_rect())
    } else if opts.repeat {
        config
            .last_region
            .and_then(|r| app::clamp_region(r, frame.width, frame.height))
    } else {
        None
    };
    let (w, h) = (frame.width, frame.height);
    let area = monitor.as_ref().map(|monitor| monitor.area);

    app::store_launch_context(LaunchContext {
        frame: Arc::new(frame),
        config,
        initial_crop,
        save_path: opts.save_path,
        is_overlay: fullscreen,
        remember_region: fullscreen && !opts.full,
        monitor,
        record: opts.record.then_some(format),
        color_picker: opts.color,
    });

    #[cfg(target_os = "linux")]
    if fullscreen && capture::supports_layer_shell() {
        if let Err(err) = app::run_layer_shell() {
            fail(&format!("layer-shell overlay error: {err}"));
        }
        return;
    }

    if let Err(err) = iced::application(App::boot, App::update, App::view)
        .title(App::title)
        .theme(App::theme)
        .subscription(App::subscription)
        .window(app::window_settings(fullscreen, w, h, area))
        .antialiasing(true)
        .run()
    {
        fail(&format!("reticle error: {err}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_cli_options() {
        let def = parse_args(&[]).expect("default");
        assert!(!def.full && !def.copy && !def.save && def.input_file.is_none());

        let full_save =
            parse_args(&["--full".into(), "--save".into(), "/tmp/out.png".into()]).expect("save");
        assert!(full_save.full && full_save.save);
        assert_eq!(full_save.save_path, Some(PathBuf::from("/tmp/out.png")));

        let file = parse_args(&[
            "--file".into(),
            "shot.png".into(),
            "--delay".into(),
            "500".into(),
        ])
        .expect("file");
        assert_eq!(file.input_file, Some(PathBuf::from("shot.png")));
        assert_eq!(file.delay_ms, 500);

        let pin = parse_args(&["--pin".into(), "tmp.png".into(), "--cleanup".into()]).expect("pin");
        assert_eq!(pin.pin_file, Some(PathBuf::from("tmp.png")));
        assert!(pin.cleanup_pin);

        let gif = parse_args(&["--record".into(), "--gif".into()]).expect("gif");
        assert!(gif.record && gif.gif);
        assert!(parse_args(&["--gif".into()]).is_err());
        let region = parse_args(&["--record-region".into(), "-1920,0,640.5,360".into()]);
        assert_eq!(
            region.expect("region").record_region,
            Some(Rect::new(-1920.0, 0.0, 640.5, 360.0))
        );
        for bad in ["1,2,3", "1,2,0,4", "1,2,NaN,4", "a,b,c,d"] {
            assert!(parse_args(&["--record-region".into(), bad.into()]).is_err());
        }

        assert!(parse_args(&["--unknown".into()]).is_err());
        assert!(parse_args(&["--delay".into(), "abc".into()]).is_err());
        assert!(parse_args(&["--pin".into()]).is_err());
    }

    #[test]
    fn parses_color_and_repeat_flags() {
        let def = parse_args(&[]).expect("default");
        assert!(!def.color && !def.repeat);

        let color = parse_args(&["--color".into()]).expect("color");
        assert!(color.color && !color.repeat);

        let repeat = parse_args(&["--repeat".into()]).expect("repeat");
        assert!(repeat.repeat && !repeat.color);

        let both = parse_args(&["--color".into(), "--repeat".into()]).expect("color and repeat");
        assert!(both.color && both.repeat);
        assert!(!both.full && both.save_path.is_none() && both.input_file.is_none());
    }
}
