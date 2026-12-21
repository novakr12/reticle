use crate::RgbaFrame;
use std::io;
use std::path::Path;

/// Load an existing image file (PNG, JPEG, WebP) into an `RgbaFrame`.
pub fn load_image_file(path: &Path) -> io::Result<RgbaFrame> {
    let img = image::open(path).map_err(io::Error::other)?.to_rgba8();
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
            match capture_wlr_screencopy() {
                Ok(frame) => return Ok(frame),
                Err(e) => errors.push(format!("wlr-screencopy: {e}")),
            }
            match capture_grim() {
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

    struct OutputInfo {
        output: WlOutput,
        logical_x: i32,
        logical_y: i32,
        logical_w: i32,
        logical_h: i32,
        pixel_w: u32,
        pixel_h: u32,
        scale: i32,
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
                            logical_x: 0,
                            logical_y: 0,
                            logical_w: 0,
                            logical_h: 0,
                            pixel_w: 0,
                            pixel_h: 0,
                            scale: 1,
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
                wl_output::Event::Geometry { x, y, .. } => {
                    if out.logical_w == 0 {
                        out.logical_x = x;
                        out.logical_y = y;
                    }
                }
                wl_output::Event::Mode {
                    flags,
                    width,
                    height,
                    ..
                } => {
                    if let WEnum::Value(f) = flags
                        && f.contains(wl_output::Mode::Current)
                    {
                        out.pixel_w = width.max(0) as u32;
                        out.pixel_h = height.max(0) as u32;
                    }
                }
                wl_output::Event::Scale { factor } => {
                    out.scale = factor.max(1);
                }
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

    fn capture_wlr_screencopy() -> io::Result<RgbaFrame> {
        let conn = Connection::connect_to_env().map_err(io::Error::other)?;
        let display = conn.display();
        let mut queue = conn.new_event_queue::<WlrState>();
        let qh = queue.handle();

        let mut state = WlrState {
            shm: None,
            screencopy: None,
            xdg_output_mgr: None,
            outputs: Vec::new(),
            current: FrameCapture::default(),
        };

        let _registry = display.get_registry(&qh, ());
        queue.roundtrip(&mut state).map_err(io::Error::other)?;

        if let Some(mgr) = &state.xdg_output_mgr {
            for (idx, out) in state.outputs.iter().enumerate() {
                let _xdg = mgr.get_xdg_output(&out.output, &qh, idx);
            }
        }
        queue.roundtrip(&mut state).map_err(io::Error::other)?;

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

        let mut captures: Vec<(i32, i32, RgbaFrame)> = Vec::with_capacity(state.outputs.len());
        let output_count = state.outputs.len();
        for idx in 0..output_count {
            let output = state.outputs[idx].output.clone();
            let lx = state.outputs[idx].logical_x;
            let ly = state.outputs[idx].logical_y;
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

            captures.push((lx, ly, decoded?));
        }

        if captures.len() == 1 {
            return Ok(captures.remove(0).2);
        }

        // Stitch multiple outputs using logical offsets scaled by each output's density.
        let min_x = captures.iter().map(|(x, _, _)| *x).min().unwrap_or(0);
        let min_y = captures.iter().map(|(_, y, _)| *y).min().unwrap_or(0);
        let total_w = captures
            .iter()
            .map(|(x, _, f)| (*x - min_x).max(0) as u32 + f.width)
            .max()
            .unwrap_or(1);
        let total_h = captures
            .iter()
            .map(|(_, y, f)| (*y - min_y).max(0) as u32 + f.height)
            .max()
            .unwrap_or(1);

        let mut stitched = RgbaFrame::new_filled(total_w, total_h, crate::ColorRgba::BLACK);
        let dst_stride = (total_w as usize) * 4;
        for (x, y, f) in captures {
            let ox = (x - min_x).max(0) as usize;
            let oy = (y - min_y).max(0) as usize;
            let src_stride = (f.width as usize) * 4;
            for row in 0..f.height as usize {
                let s0 = row * src_stride;
                let d0 = (oy + row) * dst_stride + ox * 4;
                stitched.pixels[d0..d0 + src_stride]
                    .copy_from_slice(&f.pixels[s0..s0 + src_stride]);
            }
        }
        Ok(stitched)
    }

    fn capture_grim() -> io::Result<RgbaFrame> {
        let out = Command::new("grim")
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
            use std::collections::HashMap;
            use zbus::zvariant::OwnedValue;

            let conn = zbus::Connection::session()
                .await
                .map_err(io::Error::other)?;
            let proxy: zbus::Proxy<'_> = zbus::proxy::Builder::new(&conn)
                .destination("org.freedesktop.portal.Desktop")
                .map_err(io::Error::other)?
                .path("/org/freedesktop/portal/desktop")
                .map_err(io::Error::other)?
                .interface("org.freedesktop.portal.Screenshot")
                .map_err(io::Error::other)?
                .build()
                .await
                .map_err(io::Error::other)?;

            let mut opts: HashMap<&str, zbus::zvariant::Value<'_>> = HashMap::new();
            opts.insert("interactive", zbus::zvariant::Value::from(false));
            let handle: zbus::zvariant::OwnedObjectPath = proxy
                .call("Screenshot", &("", opts))
                .await
                .map_err(io::Error::other)?;

            let req_proxy: zbus::Proxy<'_> = zbus::proxy::Builder::new(&conn)
                .destination("org.freedesktop.portal.Desktop")
                .map_err(io::Error::other)?
                .path(handle.as_str())
                .map_err(io::Error::other)?
                .interface("org.freedesktop.portal.Request")
                .map_err(io::Error::other)?
                .build()
                .await
                .map_err(io::Error::other)?;

            let mut stream = req_proxy
                .receive_signal("Response")
                .await
                .map_err(io::Error::other)?;
            use zbus::export::futures_core::Stream;
            let msg = std::future::poll_fn(|cx| std::pin::Pin::new(&mut stream).poll_next(cx))
                .await
                .ok_or_else(|| io::Error::other("portal response stream ended"))?;
            let (code, results): (u32, HashMap<String, OwnedValue>) =
                msg.body().deserialize().map_err(io::Error::other)?;
            if code != 0 {
                return Err(io::Error::other("portal screenshot cancelled or failed"));
            }
            let uri_val = results
                .get("uri")
                .ok_or_else(|| io::Error::other("portal response missing uri"))?;
            let uri = <&str>::try_from(uri_val).map_err(io::Error::other)?;
            let path_str = uri
                .strip_prefix("file://")
                .ok_or_else(|| io::Error::other(format!("unexpected portal uri: {uri}")))?;
            let frame = load_image_file(Path::new(path_str))?;
            let _ = std::fs::remove_file(path_str);
            Ok(frame)
        })
    }
}

#[cfg(target_os = "windows")]
mod win {
    use super::*;
    use ::windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC,
        DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, GetDIBits, HBITMAP, ReleaseDC, SRCCOPY,
        SelectObject,
    };
    use ::windows::Win32::UI::WindowsAndMessaging::{
        GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
        SM_YVIRTUALSCREEN,
    };

    pub fn capture_windows() -> io::Result<RgbaFrame> {
        unsafe {
            let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
            let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
            let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN);
            let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN);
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
