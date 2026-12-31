#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Mp4,
    Gif,
}

#[cfg(target_os = "linux")]
pub use linux::*;

#[cfg(target_os = "linux")]
mod linux {
    use crate::capture::{logical_desktop_bounds, monitor_pixels};
    use crate::config::Quality;
    use crate::{Rect, portal};
    use futures_core::Stream;
    use std::collections::HashMap;
    use std::fs;
    use std::io::{self, BufRead, BufReader};
    use std::os::fd::{AsRawFd, OwnedFd};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::os::unix::process::CommandExt;
    use std::path::{Path, PathBuf};
    use std::pin::Pin;
    use std::process::{Child, Command, Stdio};
    use std::thread::JoinHandle;
    use std::time::{Duration, Instant};
    use zbus::{OwnedObjectPath, OwnedVariant, Variant};

    const SCREENCAST: &str = "org.freedesktop.portal.ScreenCast";
    const FINISH_TIMEOUT: Duration = Duration::from_secs(10);
    const CLICK_TIMEOUT: Duration = Duration::from_secs(300);
    const NOTIFY_TIMEOUT: Duration = Duration::from_secs(2);
    const MIN_SIDE: u32 = 16;
    const SMOOTH_BUFFERS: u32 = 8;
    const ANY_BUFFERS: u32 = 1;
    const FRAME_QUEUE: &str = "queue max-size-buffers=4 max-size-bytes=0";

    pub struct Recording {
        worker: JoinHandle<io::Result<()>>,
    }

    impl Recording {
        pub fn is_finished(&self) -> bool {
            self.worker.is_finished()
        }

        pub fn wait(self) -> io::Result<()> {
            self.worker
                .join()
                .unwrap_or_else(|_| Err(io::Error::other("the recorder crashed")))
        }
    }

    struct Screencast {
        conn: zbus::Connection,
        session: OwnedObjectPath,
        node: u32,
        monitor: Option<Rect>,
        restore_token: Option<String>,
    }

    fn socket_path() -> io::Result<PathBuf> {
        dirs::runtime_dir()
            .map(|dir| dir.join("reticle-record.sock"))
            .ok_or_else(|| io::Error::other("XDG_RUNTIME_DIR is not set"))
    }

    // Connecting to the runtime socket acts as both the "already recording" check and the stop signal.
    pub fn stop_running() -> bool {
        socket_path().is_ok_and(|path| UnixStream::connect(path).is_ok())
    }

    fn claim_socket() -> io::Result<UnixListener> {
        if stop_running() {
            return Err(io::Error::other("a recording was already running"));
        }
        let path = socket_path()?;
        let _ = fs::remove_file(&path);
        let listener = UnixListener::bind(path)?;
        listener.set_nonblocking(true)?;
        Ok(listener)
    }

    pub fn start(region: Rect, path: &Path, quality: Quality, fps: u32) -> io::Result<Recording> {
        check_gstreamer()?;
        let fps = fps.clamp(5, 240);
        let raw = path.with_extension("mkv");
        let listener = claim_socket()?;
        let runtime = session_runtime()?;
        let (cast, child) = runtime
            .block_on(async {
                let mut saved_token = fs::read_to_string(token_path()).ok();
                loop {
                    let cast = open_screencast(saved_token.as_deref()).await?;
                    let monitor = cast
                        .monitor
                        .or_else(logical_desktop_bounds)
                        .unwrap_or(region);
                    if crop_margins(region, monitor, monitor.w as u32, monitor.h as u32).is_none() {
                        cast.close().await;
                        // Saved restore token pointed to a different monitor, so clear it and re-prompt.
                        if saved_token.take().is_some() {
                            continue;
                        }
                        return Err(io::Error::other(
                            "the chosen screen does not contain the selected area",
                        ));
                    }
                    if let Some(token) = &cast.restore_token {
                        let _ = crate::write_file_atomic(&token_path(), token.as_bytes());
                    }
                    if listener.accept().is_ok() {
                        return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
                    }
                    let mut size = monitor_pixels(monitor);
                    let mut buffers = SMOOTH_BUFFERS;
                    loop {
                        let margins = crop_margins(region, monitor, size.0, size.1)
                            .ok_or_else(|| io::Error::other("the selected area is too small"))?;
                        let [left, top, right, bottom] = margins;
                        let output = (size.0 - left - right, size.1 - top - bottom);
                        let stages = encoder_stages(quality, output, fps)?;
                        let source = Source {
                            remote: cast.remote().await?,
                            node: cast.node,
                            buffers,
                        };
                        let mut child = spawn_encoder(&source, margins, fps, &stages, &raw)?;
                        let actual = match read_stream_size(&mut child) {
                            Err(_) if buffers == SMOOTH_BUFFERS => {
                                buffers = ANY_BUFFERS;
                                continue;
                            }
                            actual => actual?,
                        };
                        if actual == size {
                            return Ok((cast, child));
                        }
                        child.kill()?;
                        child.wait()?;
                        size = actual;
                    }
                }
            })
            .inspect_err(|_| release_socket())?;

        let path = path.to_path_buf();
        let worker = std::thread::spawn(move || {
            let result = supervise(child, &listener);
            release_socket();
            runtime.block_on(cast.close());
            finish_video(&raw, &path).map_err(|err| result.err().unwrap_or(err))
        });
        Ok(Recording { worker })
    }

    fn finish_video(raw: &Path, path: &Path) -> io::Result<()> {
        if fs::metadata(raw)?.len() == 0 {
            fs::remove_file(raw)?;
            return Err(io::Error::other("nothing was recorded"));
        }
        let status = Command::new("gst-launch-1.0")
            .args(["-q", "filesrc"])
            .arg(location(raw))
            .args(["!", "matroskademux", "!", "h264parse", "!", "mp4mux"])
            .args(["!", "filesink"])
            .arg(location(path))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .status()?;
        if !status.success() {
            let _ = fs::remove_file(path);
            return Err(io::Error::other(format!(
                "could not make the MP4; the recording is in {}",
                raw.display()
            )));
        }
        fs::remove_file(raw)
    }

    fn location(path: &Path) -> std::ffi::OsString {
        let mut argument = std::ffi::OsString::from("location=");
        argument.push(path);
        argument
    }

    fn release_socket() {
        if let Ok(path) = socket_path() {
            let _ = fs::remove_file(path);
        }
    }

    fn token_path() -> PathBuf {
        crate::config::config_dir().join("screencast-token")
    }

    fn supervise(mut child: Child, listener: &UnixListener) -> io::Result<()> {
        let mut stopping: Option<Instant> = None;
        loop {
            if let Some(status) = child.try_wait()? {
                return if status.success() {
                    Ok(())
                } else {
                    Err(io::Error::other(format!("gst-launch-1.0: {status}")))
                };
            }
            match stopping {
                None if listener.accept().is_ok() => {
                    unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGINT) };
                    stopping = Some(Instant::now());
                }
                Some(since) if since.elapsed() > FINISH_TIMEOUT => {
                    child.kill()?;
                    child.wait()?;
                    return Err(io::Error::other("the video could not be finished"));
                }
                _ => {}
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    impl Screencast {
        async fn remote(&self) -> io::Result<OwnedFd> {
            let options: HashMap<&str, Variant<'_>> = HashMap::new();
            let fd: zbus::OwnedFd = portal::proxy(&self.conn, SCREENCAST)
                .await?
                .call("OpenPipeWireRemote", &(&self.session, options))
                .await
                .map_err(io::Error::other)?;
            Ok(fd.into())
        }

        async fn close(&self) {
            let _ = self
                .conn
                .call_method(
                    Some("org.freedesktop.portal.Desktop"),
                    &self.session,
                    Some("org.freedesktop.portal.Session"),
                    "Close",
                    &(),
                )
                .await;
        }
    }

    async fn open_screencast(restore_token: Option<&str>) -> io::Result<Screencast> {
        let conn = zbus::Connection::session()
            .await
            .map_err(io::Error::other)?;

        let token = portal::token("create");
        let options = HashMap::from([
            ("handle_token", Variant::from(token.as_str())),
            ("session_handle_token", Variant::from(token.as_str())),
        ]);
        let created =
            portal::request(&conn, SCREENCAST, "CreateSession", &token, &(options,)).await?;
        let session = created
            .get("session_handle")
            .and_then(|v| <&str>::try_from(v).ok())
            .and_then(|path| OwnedObjectPath::try_from(path).ok())
            .ok_or_else(|| io::Error::other("the portal returned no session"))?;

        let token = portal::token("select");
        let mut options = HashMap::from([
            ("handle_token", Variant::from(token.as_str())),
            ("types", Variant::from(1u32)),
            ("cursor_mode", Variant::from(2u32)),
            ("persist_mode", Variant::from(2u32)),
        ]);
        if let Some(saved) = restore_token {
            options.insert("restore_token", Variant::from(saved));
        }
        portal::request(
            &conn,
            SCREENCAST,
            "SelectSources",
            &token,
            &(&session, options),
        )
        .await?;

        let token = portal::token("start");
        let options = HashMap::from([("handle_token", Variant::from(token.as_str()))]);
        let mut started =
            portal::request(&conn, SCREENCAST, "Start", &token, &(&session, "", options)).await?;
        let streams: Vec<(u32, HashMap<String, OwnedVariant>)> = started
            .remove("streams")
            .and_then(|v| v.try_into().ok())
            .unwrap_or_default();
        let (node, properties) = streams
            .into_iter()
            .next()
            .ok_or_else(|| io::Error::other("the portal returned no screen"))?;
        let pair = |key: &str| -> Option<(i32, i32)> {
            properties.get(key)?.try_clone().ok()?.try_into().ok()
        };
        let monitor = pair("position")
            .zip(pair("size"))
            .map(|((x, y), (w, h))| Rect::new(x as f32, y as f32, w as f32, h as f32));
        Ok(Screencast {
            conn,
            session,
            node,
            monitor,
            restore_token: started
                .remove("restore_token")
                .and_then(|v| v.try_into().ok()),
        })
    }

    fn gst_launch(remote: &OwnedFd) -> Command {
        let fd = remote.as_raw_fd();
        let mut command = Command::new("gst-launch-1.0");
        command.stdin(Stdio::null());
        unsafe {
            command.pre_exec(move || {
                if libc::fcntl(fd, libc::F_SETFD, 0) < 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        command
    }

    fn read_stream_size(child: &mut Child) -> io::Result<(u32, u32)> {
        let stdout = child.stdout.take().expect("stdout is piped");
        let mut lines = BufReader::new(stdout).lines();
        let size = lines
            .by_ref()
            .map_while(Result::ok)
            .filter(|line| line.contains("GstPipeWireSrc"))
            .find_map(|line| parse_size(&line));
        std::thread::spawn(move || lines.for_each(drop));
        size.ok_or_else(|| {
            let _ = child.kill();
            let _ = child.wait();
            io::Error::other("the screen could not be read")
        })
    }

    fn parse_size(caps: &str) -> Option<(u32, u32)> {
        let number = |key: &str| -> Option<u32> {
            let rest = caps.split(key).nth(1)?;
            let end = rest.find(|c: char| !c.is_ascii_digit())?;
            rest[..end].parse().ok()
        };
        Some((number(" width=(int)")?, number(" height=(int)")?))
    }

    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Encoder {
        Nvidia,
        X264,
        OpenH264,
    }

    impl Encoder {
        const BY_PREFERENCE: [Self; 3] = [Self::Nvidia, Self::X264, Self::OpenH264];

        fn stages(self, quality: Quality, (width, height): (u32, u32), fps: u32) -> String {
            const TO_I420: &str =
                "videoconvert n-threads=4 ! video/x-raw,format=I420,colorimetry=bt709";
            let pick = |low: u32, medium: u32, high: u32| match quality {
                Quality::Low => low,
                Quality::Medium => medium,
                Quality::High => high,
            };
            match self {
                Self::Nvidia => {
                    let quantizer = pick(38, 32, 27);
                    format!(
                        "nvh264enc bframes=0 rc-mode=constqp \
                         qp-const-i={} qp-const-p={quantizer}",
                        quantizer - 2
                    )
                }
                Self::X264 => format!(
                    "{TO_I420} ! {FRAME_QUEUE} ! x264enc speed-preset=superfast bframes=0 \
                     pass=qual quantizer={} bitrate=200000",
                    pick(34, 27, 20)
                ),
                Self::OpenH264 => {
                    let pixels = u64::from(width) * u64::from(height) * u64::from(fps);
                    let bitrate =
                        (pixels * u64::from(pick(7, 18, 40)) / 100).clamp(1_000_000, 100_000_000);
                    format!(
                        "{TO_I420} ! {FRAME_QUEUE} ! openh264enc rate-control=bitrate \
                         bitrate={bitrate} max-bitrate={}",
                        bitrate * 2
                    )
                }
            }
        }

        fn works(self, quality: Quality, size: (u32, u32), fps: u32) -> bool {
            Command::new("gst-launch-1.0")
                .args(["-q", "videotestsrc", "num-buffers=2", "!"])
                .arg(format!(
                    "video/x-raw,format=BGRx,width={},height={},framerate={fps}/1",
                    size.0, size.1
                ))
                .arg("!")
                .args(self.stages(quality, size, fps).split_whitespace())
                .args(["!", "fakesink"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|status| status.success())
        }
    }

    fn encoder_stages(quality: Quality, size: (u32, u32), fps: u32) -> io::Result<String> {
        Encoder::BY_PREFERENCE
            .into_iter()
            .find(|encoder| encoder.works(quality, size, fps))
            .map(|encoder| encoder.stages(quality, size, fps))
            .ok_or_else(|| {
                io::Error::other(
                    "recording needs an H.264 encoder for GStreamer (x264 or openh264)",
                )
            })
    }

    fn check_gstreamer() -> io::Result<()> {
        let status = Command::new("gst-inspect-1.0")
            .args(["--exists", "pipewiresrc"])
            .status()
            .map_err(|_| io::Error::other("recording needs GStreamer (gst-launch-1.0)"))?;
        if status.success() {
            Ok(())
        } else {
            Err(io::Error::other(
                "recording needs the PipeWire plugin for GStreamer",
            ))
        }
    }

    struct Source {
        remote: OwnedFd,
        node: u32,
        buffers: u32,
    }

    fn spawn_encoder(
        source: &Source,
        [left, top, right, bottom]: [u32; 4],
        fps: u32,
        stages: &str,
        path: &Path,
    ) -> io::Result<Child> {
        gst_launch(&source.remote)
            .args(["-v", "-e", "pipewiresrc", "do-timestamp=true"])
            .arg("keepalive-time=100")
            .arg(format!("min-buffers={}", source.buffers))
            .arg(format!("fd={}", source.remote.as_raw_fd()))
            .arg(format!("path={}", source.node))
            .args(["!", "video/x-raw"])
            .args(["!", "videocrop"])
            .arg(format!("left={left}"))
            .arg(format!("top={top}"))
            .arg(format!("right={right}"))
            .arg(format!("bottom={bottom}"))
            .args(["!", "videorate", "!"])
            .arg(format!("video/x-raw,framerate={fps}/1"))
            .args(["!", "queue", "leaky=downstream"])
            .args(["max-size-bytes=0", "max-size-time=0"])
            .arg(format!("max-size-buffers={}", 4 + fps / 8))
            .arg("!")
            .args(stages.split_whitespace())
            .args(["!", "h264parse", "!", "matroskamux"])
            .args(["!", "filesink", "buffer-mode=unbuffered"])
            .arg(location(path))
            .stdout(Stdio::piped())
            .spawn()
    }

    fn crop_margins(region: Rect, monitor: Rect, width: u32, height: u32) -> Option<[u32; 4]> {
        let span = |start: f32, length: f32, origin: f32, extent: f32, pixels: u32| {
            let scale = pixels as f32 / extent;
            let edge = |v: f32| ((v - origin) * scale).round().clamp(0.0, pixels as f32) as u32;
            let first = edge(start);
            let size = (edge(start + length) - first) & !1;
            (size >= MIN_SIDE).then_some((first, pixels - first - size))
        };
        let (left, right) = span(region.x, region.w, monitor.x, monitor.w, width)?;
        let (top, bottom) = span(region.y, region.h, monitor.y, monitor.h, height)?;
        Some([left, top, right, bottom])
    }

    pub fn frame_to_desktop(rect: Rect, desktop: Option<Rect>, frame_w: u32, frame_h: u32) -> Rect {
        let Some(desktop) = desktop.or_else(logical_desktop_bounds) else {
            return rect;
        };
        let (sx, sy) = (desktop.w / frame_w as f32, desktop.h / frame_h as f32);
        Rect::new(
            desktop.x + rect.x * sx,
            desktop.y + rect.y * sy,
            rect.w * sx,
            rect.h * sy,
        )
    }

    pub fn can_make_gifs() -> bool {
        Command::new("ffmpeg")
            .arg("-version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok()
    }

    pub fn gif_fps(quality: Quality) -> u32 {
        match quality {
            Quality::Low => 10,
            Quality::Medium => 15,
            Quality::High => 25,
        }
    }

    pub fn convert_to_gif(video: &Path, quality: Quality) -> io::Result<PathBuf> {
        let fps = gif_fps(quality);
        let width = match quality {
            Quality::Low => 640,
            Quality::Medium => 960,
            Quality::High => 1280,
        };
        let scale = format!("fps={fps},scale='min({width},iw)':-1:flags=lanczos");
        let gif = video.with_extension("gif");
        let palette = video.with_extension("palette.png");
        let ffmpeg = |filter: &str, inputs: &[&Path], output: &Path| {
            let mut command = Command::new("ffmpeg");
            command.args(["-v", "error", "-y"]).stdin(Stdio::null());
            for input in inputs {
                command.arg("-i").arg(input);
            }
            let status = command.args(["-lavfi", filter]).arg(output).status()?;
            if status.success() {
                Ok(())
            } else {
                Err(io::Error::other(format!("ffmpeg: {status}")))
            }
        };
        let result = ffmpeg(
            &format!("{scale},palettegen=stats_mode=diff"),
            &[video],
            &palette,
        )
        .and_then(|()| {
            ffmpeg(
                &format!("{scale}[v];[v][1:v]paletteuse=dither=bayer:bayer_scale=5"),
                &[video, &palette],
                &gif,
            )
        });
        let _ = fs::remove_file(&palette);
        if let Err(err) = result {
            let _ = fs::remove_file(&gif);
            return Err(err);
        }
        fs::remove_file(video)?;
        Ok(gif)
    }

    pub fn notify(title: &str, body: &str) {
        let _ = session_runtime().map(|runtime| {
            let send = async {
                let conn = zbus::Connection::session().await?;
                send_notification(&notifications(&conn).await?, title, body, &[]).await
            };
            runtime.block_on(async { tokio::time::timeout(NOTIFY_TIMEOUT, send).await })
        });
    }

    pub fn notify_saved(file: &Path) {
        let _ = session_runtime().map(|runtime| {
            let clicked = async {
                let conn = zbus::Connection::session().await?;
                let proxy = notifications(&conn).await?;
                let mut signals = proxy.receive_all_signals().await?;
                let id = send_notification(
                    &proxy,
                    "Recording saved",
                    &file.display().to_string(),
                    &["default", "Open folder"],
                )
                .await?;
                let mut activation_token = None;
                while let Some(signal) =
                    std::future::poll_fn(|cx| Pin::new(&mut signals).poll_next(cx)).await
                {
                    let header = signal.header();
                    let member = header.member().map_or("", |name| name.as_str());
                    if member == "NotificationClosed" {
                        if signal.body().deserialize::<(u32, u32)>()?.0 == id {
                            break;
                        }
                    } else if let Ok((target, value)) = signal.body().deserialize::<(u32, String)>()
                        && target == id
                    {
                        if member == "ActivationToken" {
                            activation_token = Some(value);
                        } else if member == "ActionInvoked" {
                            open_folder(file, activation_token);
                            break;
                        }
                    }
                }
                Ok::<(), zbus::Error>(())
            };
            runtime.block_on(async { tokio::time::timeout(CLICK_TIMEOUT, clicked).await })
        });
    }

    fn session_runtime() -> io::Result<tokio::runtime::Runtime> {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
    }

    async fn notifications(conn: &zbus::Connection) -> zbus::Result<zbus::Proxy<'static>> {
        zbus::Proxy::new(
            conn,
            "org.freedesktop.Notifications",
            "/org/freedesktop/Notifications",
            "org.freedesktop.Notifications",
        )
        .await
    }

    async fn send_notification(
        proxy: &zbus::Proxy<'_>,
        title: &str,
        body: &str,
        actions: &[&str],
    ) -> zbus::Result<u32> {
        let hints: HashMap<&str, Variant<'_>> = HashMap::new();
        let icon = "io.github.novakr12.Reticle";
        proxy
            .call(
                "Notify",
                &("Reticle", 0u32, icon, title, body, actions, hints, -1i32),
            )
            .await
    }

    fn open_folder(file: &Path, activation_token: Option<String>) {
        let Some(folder) = file.parent() else {
            return;
        };
        let mut command = Command::new("xdg-open");
        if let Some(token) = activation_token {
            command.env("XDG_ACTIVATION_TOKEN", token);
        }
        let _ = command
            .arg(folder)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn crop_follows_the_monitor_position_and_scale() {
            let right_monitor = Rect::new(1920.0, 0.0, 1280.0, 720.0);
            let region = Rect::new(2020.0, 50.0, 200.5, 100.0);
            assert_eq!(
                crop_margins(region, right_monitor, 2560, 1440),
                Some([200, 100, 1960, 1140])
            );
            let both = Rect::new(0.0, 0.0, 3200.0, 1080.0);
            assert_eq!(
                crop_margins(both, right_monitor, 2560, 1440),
                Some([0, 0, 0, 0])
            );
            let elsewhere = Rect::new(10.0, 10.0, 300.0, 300.0);
            assert_eq!(crop_margins(elsewhere, right_monitor, 2560, 1440), None);
        }

        #[test]
        fn selections_on_one_monitor_keep_their_desktop_position() {
            let right_monitor = Rect::new(1920.0, 100.0, 1280.0, 720.0);
            assert_eq!(
                frame_to_desktop(
                    Rect::new(200.0, 100.0, 400.0, 300.0),
                    Some(right_monitor),
                    2560,
                    1440
                ),
                Rect::new(2020.0, 150.0, 200.0, 150.0)
            );
        }

        #[test]
        fn openh264_bitrate_follows_quality_and_size() {
            let bitrate = |quality, size| {
                let stages = Encoder::OpenH264.stages(quality, size, 60);
                let value = stages
                    .split_whitespace()
                    .find_map(|word| word.strip_prefix("bitrate="))
                    .expect("bitrate");
                value.parse::<u32>().expect("number")
            };
            assert_eq!(bitrate(Quality::Medium, (1280, 720)), 9_953_280);
            assert!(bitrate(Quality::Low, (1280, 720)) < bitrate(Quality::High, (1280, 720)));
            assert_eq!(bitrate(Quality::Low, (16, 16)), 1_000_000);
            assert_eq!(bitrate(Quality::High, (7680, 4320)), 100_000_000);
        }

        #[test]
        fn reads_the_stream_size_from_gstreamer() {
            let caps = "caps = video/x-raw, format=(string)BGRx, width=(int)2560, height=(int)1440, max-framerate=(fraction)60/1";
            assert_eq!(parse_size(caps), Some((2560, 1440)));
            assert_eq!(parse_size("no caps here"), None);
        }
    }
}
