use crate::RgbaFrame;
use std::io;
use std::path::Path;

/// Load an existing image file (PNG, JPEG, WebP) into an `RgbaFrame`.
pub fn load_image_file(path: &Path) -> io::Result<RgbaFrame> {
    let img = image::ImageReader::open(path)?
        .with_guessed_format()?
        .decode()
        .map_err(io::Error::other)?
        .to_rgba8();
    let (width, height) = img.dimensions();
    Ok(RgbaFrame {
        width,
        height,
        pixels: img.into_raw(),
    })
}

/// Returns `true` when running on a Wayland compositor that advertises `zwlr_layer_shell_v1`.
pub fn supports_layer_shell() -> bool {
    #[cfg(target_os = "linux")]
    {
        linux::supports_layer_shell()
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Monitor {
    pub name: String,
    pub area: crate::Rect,
}

pub fn capture_focused_monitor() -> Option<(RgbaFrame, Monitor)> {
    #[cfg(target_os = "linux")]
    {
        linux::capture_focused_monitor()
    }
    #[cfg(target_os = "windows")]
    {
        win::capture_focused_monitor()
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        None
    }
}

pub fn primary_scale() -> f32 {
    #[cfg(target_os = "windows")]
    {
        win::primary_scale()
    }
    #[cfg(not(target_os = "windows"))]
    {
        1.0
    }
}

/// Capture the current desktop into an `RgbaFrame`.
pub fn capture_screen() -> io::Result<RgbaFrame> {
    #[cfg(target_os = "linux")]
    {
        linux::capture_linux()
    }
    #[cfg(target_os = "windows")]
    {
        win::capture_windows()
    }
    #[cfg(all(not(target_os = "linux"), not(target_os = "windows")))]
    {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "screen capture is not yet implemented for this OS",
        ))
    }
}

#[cfg(target_os = "linux")]
pub(crate) use linux::{OutputGeometry, monitor_pixels, output_geometries};
#[cfg(target_os = "linux")]
pub use linux::{logical_desktop_bounds, monitor_at};

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use std::os::fd::AsFd;
    use std::os::unix::io::{FromRawFd, OwnedFd};
    use std::process::{Command, Stdio};
    use wayland_client::protocol::{
        wl_buffer::WlBuffer,
        wl_output::{self, WlOutput},
        wl_registry,
        wl_shm::{self, WlShm},
        wl_shm_pool::WlShmPool,
    };
    use wayland_client::{Connection, Dispatch, QueueHandle, WEnum};
    use wayland_protocols::xdg::xdg_output::zv1::client::{
        zxdg_output_manager_v1::ZxdgOutputManagerV1,
        zxdg_output_v1::{self, ZxdgOutputV1},
    };
    use wayland_protocols_wlr::screencopy::v1::client::{
        zwlr_screencopy_frame_v1::{self, ZwlrScreencopyFrameV1},
        zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1,
    };

    pub fn supports_layer_shell() -> bool {
        if std::env::var_os("WAYLAND_DISPLAY").is_none() {
            return false;
        }
        let Ok(conn) = Connection::connect_to_env() else {
            return false;
        };
        let mut queue = conn.new_event_queue::<LayerProbe>();
        let qh = queue.handle();
        let display = conn.display();
        let _registry = display.get_registry(&qh, ());
        let mut probe = LayerProbe { found: false };
        queue.roundtrip(&mut probe).is_ok() && probe.found
    }

    struct LayerProbe {
        found: bool,
    }

    impl Dispatch<wl_registry::WlRegistry, ()> for LayerProbe {
        fn event(
            state: &mut Self,
            _registry: &wl_registry::WlRegistry,
            event: wl_registry::Event,
            _data: &(),
            _conn: &Connection,
            _qh: &QueueHandle<Self>,
        ) {
            if let wl_registry::Event::Global { interface, .. } = event
                && interface == "zwlr_layer_shell_v1"
            {
                state.found = true;
            }
        }
    }

    pub fn capture_linux() -> io::Result<RgbaFrame> {
        let mut errors = Vec::new();

        if std::env::var_os("WAYLAND_DISPLAY").is_some() {
            match capture_wlr_screencopy(None) {
                Ok(frame) => return Ok(frame),
                Err(e) => errors.push(format!("wlr-screencopy: {e}")),
            }
            match capture_grim(None) {
                Ok(frame) => return Ok(frame),
                Err(e) => errors.push(format!("grim: {e}")),
            }
            match capture_portal() {
                Ok(frame) => return Ok(frame),
                Err(e) => errors.push(format!("xdg-portal: {e}")),
            }
        }

        Err(io::Error::other(format!(
            "screen capture failed ({})",
            if errors.is_empty() {
                "no Wayland display detected".to_string()
            } else {
                errors.join("; ")
            }
        )))
    }

    pub fn capture_focused_monitor() -> Option<(RgbaFrame, Monitor)> {
        let name = focused_output()?;
        let area = find_monitor(|monitor| monitor.name == name)?.area;
        let frame = capture_wlr_screencopy(Some(&name))
            .or_else(|_| capture_grim(Some(&name)))
            .ok()?;
        Some((frame, Monitor { name, area }))
    }

    fn focused_output() -> Option<String> {
        let (program, args) = [
            (
                "UMBRIEL_SOCKET",
                "umbriel",
                ["outputs", "--json"].as_slice(),
            ),
            (
                "HYPRLAND_INSTANCE_SIGNATURE",
                "hyprctl",
                &["monitors", "-j"],
            ),
            ("SWAYSOCK", "swaymsg", &["-t", "get_outputs"]),
            ("NIRI_SOCKET", "niri", &["msg", "--json", "focused-output"]),
        ]
        .into_iter()
        .find(|(socket, ..)| std::env::var_os(socket).is_some())
        .map(|(_, program, args)| (program, args))?;
        let out = Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()?;
        focused_name(&out.stdout)
    }

    fn focused_name(outputs: &[u8]) -> Option<String> {
        let outputs: serde_json::Value = serde_json::from_slice(outputs).ok()?;
        let focused = match outputs.as_array() {
            Some(all) => all.iter().find(|o| o["focused"] == true)?,
            None => &outputs,
        };
        Some(focused["name"].as_str()?.to_string())
    }

    struct OutputInfo {
        output: WlOutput,
        name: String,
        logical_x: i32,
        logical_y: i32,
        logical_w: i32,
        logical_h: i32,
        mode: (i32, i32),
        rotated: bool,
    }

    #[derive(Default)]
    struct FrameCapture {
        width: u32,
        height: u32,
        stride: u32,
        format: Option<wl_shm::Format>,
        y_invert: bool,
        ready: bool,
        failed: bool,
    }

    struct WlrState {
        shm: Option<WlShm>,
        screencopy: Option<ZwlrScreencopyManagerV1>,
        xdg_output_mgr: Option<ZxdgOutputManagerV1>,
        outputs: Vec<OutputInfo>,
        current: FrameCapture,
    }

    impl Dispatch<wl_registry::WlRegistry, ()> for WlrState {
        fn event(
            state: &mut Self,
            registry: &wl_registry::WlRegistry,
            event: wl_registry::Event,
            _: &(),
            _: &Connection,
            qh: &QueueHandle<Self>,
        ) {
            if let wl_registry::Event::Global {
                name,
                interface,
                version,
            } = event
            {
                match interface.as_str() {
                    "wl_shm" => {
                        state.shm = Some(registry.bind(name, version.min(1), qh, ()));
                    }
                    "zwlr_screencopy_manager_v1" => {
                        state.screencopy = Some(registry.bind(name, version.min(3), qh, ()));
                    }
                    "zxdg_output_manager_v1" => {
                        state.xdg_output_mgr = Some(registry.bind(name, version.min(3), qh, ()));
                    }
                    "wl_output" => {
                        let idx = state.outputs.len();
                        let output = registry.bind(name, version.min(4), qh, idx);
                        state.outputs.push(OutputInfo {
                            output,
                            name: String::new(),
                            logical_x: 0,
                            logical_y: 0,
                            logical_w: 0,
                            logical_h: 0,
                            mode: (0, 0),
                            rotated: false,
                        });
                    }
                    _ => {}
                }
            }
        }
    }

    impl Dispatch<WlShm, ()> for WlrState {
        fn event(
            _: &mut Self,
            _: &WlShm,
            _: wl_shm::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<WlShmPool, ()> for WlrState {
        fn event(
            _: &mut Self,
            _: &WlShmPool,
            _: wayland_client::protocol::wl_shm_pool::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<WlBuffer, ()> for WlrState {
        fn event(
            _: &mut Self,
            _: &WlBuffer,
            _: wayland_client::protocol::wl_buffer::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<ZwlrScreencopyManagerV1, ()> for WlrState {
        fn event(
            _: &mut Self,
            _: &ZwlrScreencopyManagerV1,
            _: wayland_protocols_wlr::screencopy::v1::client::zwlr_screencopy_manager_v1::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<ZxdgOutputManagerV1, ()> for WlrState {
        fn event(
            _: &mut Self,
            _: &ZxdgOutputManagerV1,
            _: wayland_protocols::xdg::xdg_output::zv1::client::zxdg_output_manager_v1::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }

    impl Dispatch<WlOutput, usize> for WlrState {
        fn event(
            state: &mut Self,
            _: &WlOutput,
            event: wl_output::Event,
            idx: &usize,
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            let Some(out) = state.outputs.get_mut(*idx) else {
                return;
            };
            match event {
                wl_output::Event::Geometry {
                    x, y, transform, ..
                } => {
                    out.rotated = transform != WEnum::Value(wl_output::Transform::Normal);
                    if out.logical_w == 0 {
                        out.logical_x = x;
                        out.logical_y = y;
                    }
                }
                wl_output::Event::Mode {
                    flags: WEnum::Value(flags),
                    width,
                    height,
                    ..
                } if flags.contains(wl_output::Mode::Current) => out.mode = (width, height),
                _ => {}
            }
        }
    }

    impl Dispatch<ZxdgOutputV1, usize> for WlrState {
        fn event(
            state: &mut Self,
            _: &ZxdgOutputV1,
            event: zxdg_output_v1::Event,
            idx: &usize,
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            let Some(out) = state.outputs.get_mut(*idx) else {
                return;
            };
            match event {
                zxdg_output_v1::Event::LogicalPosition { x, y } => {
                    out.logical_x = x;
                    out.logical_y = y;
                }
                zxdg_output_v1::Event::LogicalSize { width, height } => {
                    out.logical_w = width;
                    out.logical_h = height;
                }
                zxdg_output_v1::Event::Name { name } => out.name = name,
                _ => {}
            }
        }
    }

    impl Dispatch<ZwlrScreencopyFrameV1, ()> for WlrState {
        fn event(
            state: &mut Self,
            _: &ZwlrScreencopyFrameV1,
            event: zwlr_screencopy_frame_v1::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            match event {
                zwlr_screencopy_frame_v1::Event::Buffer {
                    format: WEnum::Value(fmt),
                    width,
                    height,
                    stride,
                } => {
                    state.current.format = Some(fmt);
                    state.current.width = width;
                    state.current.height = height;
                    state.current.stride = stride;
                }
                zwlr_screencopy_frame_v1::Event::Flags {
                    flags: WEnum::Value(f),
                } => {
                    state.current.y_invert = f.contains(zwlr_screencopy_frame_v1::Flags::YInvert);
                }
                zwlr_screencopy_frame_v1::Event::Ready { .. } => {
                    state.current.ready = true;
                }
                zwlr_screencopy_frame_v1::Event::Failed => {
                    state.current.failed = true;
                }
                _ => {}
            }
        }
    }

    fn create_shm_memfd(size: usize) -> io::Result<OwnedFd> {
        let cname = c"reticle-screencopy";
        let raw_fd = unsafe { libc::memfd_create(cname.as_ptr(), libc::MFD_CLOEXEC) };
        if raw_fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let fd = unsafe { OwnedFd::from_raw_fd(raw_fd) };
        let trunc = unsafe { libc::ftruncate(raw_fd, size as libc::off_t) };
        if trunc < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(fd)
    }

    fn decode_shm_to_rgba(
        ptr: *const u8,
        width: u32,
        height: u32,
        stride: u32,
        format: wl_shm::Format,
        y_invert: bool,
    ) -> io::Result<RgbaFrame> {
        let mut pixels = vec![0u8; (width as usize) * (height as usize) * 4];
        let src_stride = stride as usize;
        let dst_stride = (width as usize) * 4;
        for row in 0..height as usize {
            let src_row = if y_invert {
                (height as usize - 1) - row
            } else {
                row
            };
            let src_slice =
                unsafe { std::slice::from_raw_parts(ptr.add(src_row * src_stride), dst_stride) };
            let dst_slice = &mut pixels[row * dst_stride..(row + 1) * dst_stride];
            let (src_px, _) = src_slice.as_chunks::<4>();
            let (dst_px, _) = dst_slice.as_chunks_mut::<4>();
            for (s, d) in src_px.iter().zip(dst_px.iter_mut()) {
                match format {
                    wl_shm::Format::Argb8888 => {
                        d[0] = s[2];
                        d[1] = s[1];
                        d[2] = s[0];
                        d[3] = s[3];
                    }
                    wl_shm::Format::Xrgb8888 => {
                        d[0] = s[2];
                        d[1] = s[1];
                        d[2] = s[0];
                        d[3] = 255;
                    }
                    wl_shm::Format::Abgr8888 => {
                        d[0] = s[0];
                        d[1] = s[1];
                        d[2] = s[2];
                        d[3] = s[3];
                    }
                    wl_shm::Format::Xbgr8888 => {
                        d[0] = s[0];
                        d[1] = s[1];
                        d[2] = s[2];
                        d[3] = 255;
                    }
                    other => {
                        return Err(io::Error::new(
                            io::ErrorKind::Unsupported,
                            format!("unsupported wl_shm format: {other:?}"),
                        ));
                    }
                }
            }
        }
        Ok(RgbaFrame {
            width,
            height,
            pixels,
        })
    }

    fn connect_outputs() -> io::Result<(wayland_client::EventQueue<WlrState>, WlrState)> {
        let conn = Connection::connect_to_env().map_err(io::Error::other)?;
        let mut queue = conn.new_event_queue::<WlrState>();
        let qh = queue.handle();

        let mut state = WlrState {
            shm: None,
            screencopy: None,
            xdg_output_mgr: None,
            outputs: Vec::new(),
            current: FrameCapture::default(),
        };

        let _registry = conn.display().get_registry(&qh, ());
        queue.roundtrip(&mut state).map_err(io::Error::other)?;

        if let Some(mgr) = &state.xdg_output_mgr {
            for (idx, out) in state.outputs.iter().enumerate() {
                let _xdg = mgr.get_xdg_output(&out.output, &qh, idx);
            }
        }
        queue.roundtrip(&mut state).map_err(io::Error::other)?;
        Ok((queue, state))
    }

    fn find_monitor(wanted: impl Fn(&Monitor) -> bool) -> Option<Monitor> {
        let (_queue, state) = connect_outputs().ok()?;
        state
            .outputs
            .into_iter()
            .map(|o| Monitor {
                name: o.name,
                area: crate::Rect::new(
                    o.logical_x as f32,
                    o.logical_y as f32,
                    o.logical_w as f32,
                    o.logical_h as f32,
                ),
            })
            .find(|monitor| monitor.area.w > 0.0 && monitor.area.h > 0.0 && wanted(monitor))
    }

    pub fn monitor_at(x: f32, y: f32) -> Option<Monitor> {
        find_monitor(|Monitor { area, .. }| {
            (area.x..area.x + area.w).contains(&x) && (area.y..area.y + area.h).contains(&y)
        })
    }

    #[derive(Debug, Clone, PartialEq)]
    pub(crate) struct OutputGeometry {
        pub name: String,
        pub logical: crate::Rect,
        pub pixels: (u32, u32),
    }

    pub(crate) fn output_geometries() -> Vec<OutputGeometry> {
        let Ok((_queue, state)) = connect_outputs() else {
            return Vec::new();
        };
        state
            .outputs
            .into_iter()
            .filter(|o| o.logical_w > 0 && o.logical_h > 0)
            .map(|o| {
                let logical = crate::Rect::new(
                    o.logical_x as f32,
                    o.logical_y as f32,
                    o.logical_w as f32,
                    o.logical_h as f32,
                );
                let pixels = if o.mode.0 > 0 && o.mode.1 > 0 {
                    let (mw, mh) = (o.mode.0 as u32, o.mode.1 as u32);
                    if (mw > mh) == (logical.w > logical.h) {
                        (mw, mh)
                    } else {
                        (mh, mw)
                    }
                } else {
                    (o.logical_w as u32, o.logical_h as u32)
                };
                OutputGeometry {
                    name: o.name,
                    logical,
                    pixels,
                }
            })
            .collect()
    }

    pub fn monitor_pixels(area: crate::Rect) -> (u32, u32) {
        let mode = connect_outputs().ok().and_then(|(_queue, state)| {
            let monitor = state.outputs.into_iter().find(|o| {
                (o.logical_x as f32, o.logical_y as f32) == (area.x, area.y) && o.mode.0 > 0
            })?;
            Some((monitor.mode.0 as u32, monitor.mode.1 as u32))
        });
        match mode {
            Some((w, h)) if (w > h) == (area.w > area.h) => (w, h),
            Some((w, h)) => (h, w),
            None => (area.w as u32, area.h as u32),
        }
    }

    pub fn logical_desktop_bounds() -> Option<crate::Rect> {
        let (_queue, state) = connect_outputs().ok()?;
        let outs = &state.outputs;
        if outs.iter().any(|o| o.logical_w <= 0 || o.logical_h <= 0) {
            return None;
        }
        let x = outs.iter().map(|o| o.logical_x).min()?;
        let y = outs.iter().map(|o| o.logical_y).min()?;
        let right = outs.iter().map(|o| o.logical_x + o.logical_w).max()?;
        let bottom = outs.iter().map(|o| o.logical_y + o.logical_h).max()?;
        Some(crate::Rect::new(
            x as f32,
            y as f32,
            (right - x) as f32,
            (bottom - y) as f32,
        ))
    }

    fn capture_wlr_screencopy(only: Option<&str>) -> io::Result<RgbaFrame> {
        let (mut queue, mut state) = connect_outputs()?;
        state
            .outputs
            .retain(|o| only.is_none_or(|name| o.name == name));
        let qh = queue.handle();

        let shm = state
            .shm
            .clone()
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "missing wl_shm"))?;
        let manager = state.screencopy.clone().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "missing zwlr_screencopy_manager_v1",
            )
        })?;
        if state.outputs.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "no Wayland outputs",
            ));
        }

        if state.outputs.iter().any(|o| o.rotated) {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "a rotated monitor needs grim or the screenshot portal",
            ));
        }

        let mut captures: Vec<OutputCapture> = Vec::with_capacity(state.outputs.len());
        let output_count = state.outputs.len();
        for idx in 0..output_count {
            let output = state.outputs[idx].output.clone();
            let out = &state.outputs[idx];
            let logical = (out.logical_x, out.logical_y, out.logical_w, out.logical_h);
            state.current = FrameCapture::default();

            let frame = manager.capture_output(0, &output, &qh, ());
            while state.current.format.is_none() && !state.current.failed {
                queue
                    .blocking_dispatch(&mut state)
                    .map_err(io::Error::other)?;
            }
            if state.current.failed {
                frame.destroy();
                return Err(io::Error::other(
                    "compositor failed screencopy buffer negotiation",
                ));
            }

            let width = state.current.width;
            let height = state.current.height;
            let stride = state.current.stride;
            let format = state
                .current
                .format
                .ok_or_else(|| io::Error::other("missing screencopy format"))?;
            let size = (stride as usize)
                .checked_mul(height as usize)
                .ok_or_else(|| io::Error::other("buffer size overflow"))?;

            let fd = create_shm_memfd(size)?;
            let pool = shm.create_pool(fd.as_fd(), size as i32, &qh, ());
            let buffer = pool.create_buffer(
                0,
                width as i32,
                height as i32,
                stride as i32,
                format,
                &qh,
                (),
            );
            frame.copy(&buffer);

            while !state.current.ready && !state.current.failed {
                queue
                    .blocking_dispatch(&mut state)
                    .map_err(io::Error::other)?;
            }
            let y_invert = state.current.y_invert;
            let failed = state.current.failed;

            if failed {
                buffer.destroy();
                pool.destroy();
                frame.destroy();
                return Err(io::Error::other("compositor failed screencopy copy"));
            }

            let raw_ptr = unsafe {
                libc::mmap(
                    std::ptr::null_mut(),
                    size,
                    libc::PROT_READ,
                    libc::MAP_SHARED,
                    std::os::fd::AsRawFd::as_raw_fd(&fd),
                    0,
                )
            };
            if raw_ptr == libc::MAP_FAILED {
                buffer.destroy();
                pool.destroy();
                frame.destroy();
                return Err(io::Error::last_os_error());
            }

            let decoded = decode_shm_to_rgba(
                raw_ptr as *const u8,
                width,
                height,
                stride,
                format,
                y_invert,
            );
            unsafe {
                libc::munmap(raw_ptr, size);
            }
            buffer.destroy();
            pool.destroy();
            frame.destroy();

            captures.push((logical, decoded?));
        }

        if captures.len() == 1 {
            return Ok(captures.remove(0).1);
        }
        Ok(stitch_outputs(captures))
    }

    type OutputCapture = ((i32, i32, i32, i32), RgbaFrame);

    /// Place outputs by logical position at the density of the sharpest one, upscaling the others
    /// so monitors with different scales line up without overlapping.
    fn stitch_outputs(captures: Vec<OutputCapture>) -> RgbaFrame {
        let density = |lw: i32, f: &RgbaFrame| {
            if lw > 0 {
                f64::from(f.width) / f64::from(lw)
            } else {
                1.0
            }
        };
        let scale = captures
            .iter()
            .map(|((_, _, lw, _), f)| density(*lw, f))
            .fold(1.0, f64::max);
        let min_x = captures.iter().map(|((x, ..), _)| *x).min().unwrap_or(0);
        let min_y = captures.iter().map(|((_, y, ..), _)| *y).min().unwrap_or(0);
        let px = |logical: i32| (f64::from(logical) * scale).round() as i64;

        let mut placed = Vec::with_capacity(captures.len());
        for ((x, y, lw, lh), f) in captures {
            let (w, h) = if lw > 0 && lh > 0 {
                (px(lw) as u32, px(lh) as u32)
            } else {
                (f.width, f.height)
            };
            let Some(img) = image::RgbaImage::from_raw(f.width, f.height, f.pixels) else {
                continue;
            };
            let img = if img.dimensions() == (w, h) {
                img
            } else {
                image::imageops::resize(&img, w, h, image::imageops::FilterType::Triangle)
            };
            placed.push((px(x - min_x), px(y - min_y), img));
        }

        let extent = |end: fn(&(i64, i64, image::RgbaImage)) -> i64| {
            placed.iter().map(end).max().unwrap_or(1).max(1) as u32
        };
        let width = extent(|(x, _, i)| x + i64::from(i.width()));
        let height = extent(|(_, y, i)| y + i64::from(i.height()));
        let mut canvas = image::RgbaImage::from_pixel(width, height, image::Rgba([0, 0, 0, 255]));
        for (x, y, img) in &placed {
            image::imageops::replace(&mut canvas, img, *x, *y);
        }
        RgbaFrame {
            width,
            height,
            pixels: canvas.into_raw(),
        }
    }

    fn file_uri_to_path(uri: &str) -> Option<std::path::PathBuf> {
        use std::os::unix::ffi::OsStringExt;
        let raw = uri.strip_prefix("file://")?.as_bytes();
        let mut out = Vec::with_capacity(raw.len());
        let mut i = 0;
        while i < raw.len() {
            let escape = (raw[i] == b'%')
                .then(|| raw.get(i + 1..i + 3))
                .flatten()
                .and_then(|hex| std::str::from_utf8(hex).ok())
                .and_then(|hex| u8::from_str_radix(hex, 16).ok());
            out.push(escape.unwrap_or(raw[i]));
            i += if escape.is_some() { 3 } else { 1 };
        }
        Some(std::ffi::OsString::from_vec(out).into())
    }

    fn capture_grim(only: Option<&str>) -> io::Result<RgbaFrame> {
        let mut command = Command::new("grim");
        if let Some(name) = only {
            command.args(["-o", name]);
        }
        let out = command
            .args(["-t", "png", "-"])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()?;
        if !out.status.success() {
            return Err(io::Error::other(format!("grim exited with {}", out.status)));
        }
        let img = image::load_from_memory(&out.stdout)
            .map_err(io::Error::other)?
            .to_rgba8();
        let (width, height) = img.dimensions();
        Ok(RgbaFrame {
            width,
            height,
            pixels: img.into_raw(),
        })
    }

    fn capture_portal() -> io::Result<RgbaFrame> {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(io::Error::other)?;
        rt.block_on(async {
            let conn = zbus::Connection::session()
                .await
                .map_err(io::Error::other)?;
            let token = crate::portal::token("screenshot");
            let options = std::collections::HashMap::from([
                ("interactive", zbus::Variant::from(false)),
                ("handle_token", zbus::Variant::from(token.as_str())),
            ]);
            let results = crate::portal::request(
                &conn,
                "org.freedesktop.portal.Screenshot",
                "Screenshot",
                &token,
                &("", options),
            )
            .await?;
            let uri_val = results
                .get("uri")
                .ok_or_else(|| io::Error::other("portal response missing uri"))?;
            let uri = <&str>::try_from(uri_val).map_err(io::Error::other)?;
            let path = file_uri_to_path(uri)
                .ok_or_else(|| io::Error::other(format!("unexpected portal uri: {uri}")))?;
            let frame = load_image_file(&path)?;
            let _ = std::fs::remove_file(&path);
            Ok(frame)
        })
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::ColorRgba;

        #[test]
        fn stitches_mixed_scale_outputs_without_overlap() {
            let (red, blue) = (ColorRgba::rgb(255, 0, 0), ColorRgba::rgb(0, 0, 255));
            let out = stitch_outputs(vec![
                ((0, 0, 100, 50), RgbaFrame::new_filled(200, 100, red)),
                ((100, 0, 80, 50), RgbaFrame::new_filled(80, 50, blue)),
            ]);
            assert_eq!((out.width, out.height), (360, 100));
            assert_eq!(out.pixel_at(199, 99), Some([255, 0, 0, 255]));
            assert_eq!(out.pixel_at(200, 0), Some([0, 0, 255, 255]));
            assert_eq!(out.pixel_at(359, 99), Some([0, 0, 255, 255]));
        }

        #[test]
        fn finds_the_focused_output() {
            let two = br#"[{"name":"DP-1","focused":false},{"name":"DP-2","focused":true}]"#;
            assert_eq!(focused_name(two).as_deref(), Some("DP-2"));
            assert_eq!(focused_name(br#"[{"name":"DP-1"}]"#), None);
            assert_eq!(focused_name(b"not running"), None);
            let niri = br#"{"name":"eDP-1","make":"BOE","logical":{"x":0,"y":0}}"#;
            assert_eq!(focused_name(niri).as_deref(), Some("eDP-1"));
            assert_eq!(focused_name(b"null"), None);
        }

        #[test]
        fn decodes_portal_file_uris() {
            let path = |u| file_uri_to_path(u).map(|p| p.to_string_lossy().into_owned());
            assert_eq!(
                path("file:///home/a/Screenshot%20From%202026.png").as_deref(),
                Some("/home/a/Screenshot From 2026.png")
            );
            assert_eq!(
                path("file:///tmp/100%.png").as_deref(),
                Some("/tmp/100%.png")
            );
            assert_eq!(path("https://x/y.png"), None);
        }
    }
}

#[cfg(target_os = "windows")]
mod win {
    use super::*;
    use ::windows::Win32::Foundation::POINT;
    use ::windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC,
        DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, GetDIBits, GetMonitorInfoW, HBITMAP,
        MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint,
        ReleaseDC, SRCCOPY, SelectObject,
    };
    use ::windows::Win32::UI::HiDpi::{
        DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForMonitor, MDT_EFFECTIVE_DPI,
        SetProcessDpiAwarenessContext,
    };
    use ::windows::Win32::UI::WindowsAndMessaging::{
        GetCursorPos, GetSystemMetrics, SM_CMONITORS, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN,
        SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
    };

    pub fn capture_focused_monitor() -> Option<(RgbaFrame, Monitor)> {
        let area = unsafe {
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            if GetSystemMetrics(SM_CMONITORS) < 2 {
                return None;
            }
            let mut pointer = POINT::default();
            GetCursorPos(&mut pointer).ok()?;
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            let monitor = MonitorFromPoint(pointer, MONITOR_DEFAULTTONEAREST);
            GetMonitorInfoW(monitor, &mut info).ok().ok()?;
            info.rcMonitor
        };
        let (w, h) = (area.right - area.left, area.bottom - area.top);
        let frame = capture_area(area.left, area.top, w, h).ok()?;
        let area = crate::Rect::new(area.left as f32, area.top as f32, w as f32, h as f32);
        let name = String::new();
        Some((frame, Monitor { name, area }))
    }

    pub fn primary_scale() -> f32 {
        let (mut dpi, mut dpi_y) = (96, 96);
        unsafe {
            let primary = MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY);
            let _ = GetDpiForMonitor(primary, MDT_EFFECTIVE_DPI, &mut dpi, &mut dpi_y);
        }
        dpi as f32 / 96.0
    }

    pub fn capture_windows() -> io::Result<RgbaFrame> {
        unsafe {
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
            let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
            let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN);
            let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN);
            capture_area(vx, vy, vw, vh)
        }
    }

    fn capture_area(vx: i32, vy: i32, vw: i32, vh: i32) -> io::Result<RgbaFrame> {
        unsafe {
            if vw <= 0 || vh <= 0 {
                return Err(io::Error::other("invalid virtual screen dimensions"));
            }

            let screen_dc = GetDC(None);
            if screen_dc.is_invalid() {
                return Err(io::Error::other("GetDC failed"));
            }
            let mem_dc = CreateCompatibleDC(Some(screen_dc));
            if mem_dc.is_invalid() {
                ReleaseDC(None, screen_dc);
                return Err(io::Error::other("CreateCompatibleDC failed"));
            }
            let bmp: HBITMAP = CreateCompatibleBitmap(screen_dc, vw, vh);
            if bmp.is_invalid() {
                let _ = DeleteDC(mem_dc);
                ReleaseDC(None, screen_dc);
                return Err(io::Error::other("CreateCompatibleBitmap failed"));
            }

            let prev = SelectObject(mem_dc, bmp.into());
            let blit_ok = BitBlt(mem_dc, 0, 0, vw, vh, Some(screen_dc), vx, vy, SRCCOPY).is_ok();

            let mut bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: vw,
                    biHeight: -vh, // top-down DIB
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };

            let mut bgra = vec![0u8; (vw as usize) * (vh as usize) * 4];
            let lines = if blit_ok {
                GetDIBits(
                    mem_dc,
                    bmp,
                    0,
                    vh as u32,
                    Some(bgra.as_mut_ptr().cast()),
                    &mut bmi,
                    DIB_RGB_COLORS,
                )
            } else {
                0
            };

            SelectObject(mem_dc, prev);
            let _ = DeleteObject(bmp.into());
            let _ = DeleteDC(mem_dc);
            ReleaseDC(None, screen_dc);

            if !blit_ok || lines == 0 {
                return Err(io::Error::other(
                    "failed to read desktop pixels via BitBlt/GetDIBits",
                ));
            }

            // BGRA -> RGBA with opaque alpha.
            let (pxs, _) = bgra.as_chunks_mut::<4>();
            for px in pxs {
                px.swap(0, 2);
                px[3] = 255;
            }

            Ok(RgbaFrame {
                width: vw as u32,
                height: vh as u32,
                pixels: bgra,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ColorRgba;

    #[test]
    fn pictures_open_whatever_their_extension_says() {
        let red = RgbaFrame::new_filled(20, 10, ColorRgba::rgb(255, 0, 0));
        let png = crate::output::encode_png(&red).expect("encode png");
        for name in ["mislabelled.jpg", "no-extension"] {
            let path = std::env::temp_dir().join(format!("reticle-{}-{name}", std::process::id()));
            std::fs::write(&path, &png).expect("write picture");
            let loaded = load_image_file(&path);
            let _ = std::fs::remove_file(&path);
            assert_eq!(loaded.expect(name).pixels, red.pixels);
        }
    }
}
