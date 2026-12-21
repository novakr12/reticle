mod app;
mod canvas;
mod icons;
mod pin;
mod theme;

use app::{App, LaunchContext};
use reticle_core::capture;
use reticle_core::config::Config;
use reticle_core::output;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq)]
struct CliOptions {
    full: bool,
    copy: bool,
    save: bool,
    save_path: Option<PathBuf>,
    input_file: Option<PathBuf>,
    pin_file: Option<PathBuf>,
    cleanup_pin: bool,
    delay_ms: u64,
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

    Ok(opts)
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
           -h, --help           Show this help\n\
           -V, --version        Show version",
        env!("CARGO_PKG_VERSION")
    );
}

fn main() {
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

    if opts.delay_ms > 0 {
        std::thread::sleep(Duration::from_millis(opts.delay_ms));
    }

    let frame = match &opts.input_file {
        Some(path) => match capture::load_image_file(path) {
            Ok(f) => f,
            Err(err) => {
                eprintln!("failed to open {}: {err}", path.display());
                std::process::exit(1);
            }
        },
        None => match capture::capture_screen() {
            Ok(f) => f,
            Err(err) => {
                eprintln!("capture failed: {err}");
                std::process::exit(1);
            }
        },
    };

    // Headless mode for `--full --copy` / `--full --save`.
    if opts.full && (opts.copy || opts.save) {
        let png = match output::encode_png(&frame) {
            Ok(b) => b,
            Err(err) => {
                eprintln!("PNG encode failed: {err}");
                std::process::exit(1);
            }
        };
        if opts.save {
            let cfg = Config::load();
            match output::save_png(&png, &cfg.effective_save_dir(), opts.save_path.as_deref()) {
                Ok(path) => println!("{}", path.display()),
                Err(err) => {
                    eprintln!("save failed: {err}");
                    std::process::exit(1);
                }
            }
        }
        if opts.copy
            && let Err(err) = output::copy_png_to_clipboard(&png, &frame)
        {
            eprintln!("clipboard copy failed: {err}");
            std::process::exit(1);
        }
        return;
    }

    let fullscreen = opts.input_file.is_none();
    let initial_crop = (opts.full || opts.input_file.is_some()).then(|| frame.full_rect());
    let (w, h) = (frame.width, frame.height);

    app::store_launch_context(LaunchContext {
        frame: Arc::new(frame),
        initial_crop,
        save_path: opts.save_path,
        is_overlay: fullscreen,
    });

    #[cfg(target_os = "linux")]
    if fullscreen && capture::supports_layer_shell() {
        if let Err(err) = app::run_layer_shell() {
            eprintln!("layer-shell overlay error: {err}");
            std::process::exit(1);
        }
        return;
    }

    if let Err(err) = iced::application(App::boot, App::update, App::view)
        .title(App::title)
        .theme(App::theme)
        .subscription(App::subscription)
        .window(app::window_settings(fullscreen, w, h))
        .antialiasing(true)
        .run()
    {
        eprintln!("reticle error: {err}");
        std::process::exit(1);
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

        assert!(parse_args(&["--unknown".into()]).is_err());
        assert!(parse_args(&["--delay".into(), "abc".into()]).is_err());
        assert!(parse_args(&["--pin".into()]).is_err());
    }
}
