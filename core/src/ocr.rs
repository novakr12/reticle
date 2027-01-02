use crate::RgbaFrame;
use image::ImageEncoder;
use std::io::Write;
use std::process::{Command, Stdio};

const OCR_BORDER_PX: u32 = 16;

/// Preprocess an RGBA crop into a 1-byte-per-pixel grayscale buffer tuned for Tesseract LSTM:
/// - RGB → luma conversion, with transparency filled to contrast with what is visible
/// - Auto-invert dark-mode regions so white-on-dark UI text becomes black-on-white
/// - 2× bilinear upscale for small captures (improves tiny UI font accuracy)
/// - 16px white quiet border so edge-touching glyphs are preserved
pub fn preprocess_for_ocr(frame: &RgbaFrame) -> (Vec<u8>, u32, u32) {
    let w = frame.width;
    let h = frame.height;
    let count = (w as usize) * (h as usize);
    let mut gray = Vec::with_capacity(count);
    let mut sum: u64 = 0;

    let (chunks, _) = frame.pixels.as_chunks::<4>();
    let luma_of = |px: &[u8; 4]| {
        (u32::from(px[0]) * 77 + u32::from(px[1]) * 150 + u32::from(px[2]) * 29) >> 8
    };
    let (visible, weight) = chunks.iter().take(count).fold((0u64, 0u64), |(v, w), px| {
        let alpha = u64::from(px[3]);
        (v + u64::from(luma_of(px)) * alpha, w + alpha)
    });
    // Light text on transparency needs a dark background, dark text a light one.
    let background = if visible < weight * 128 { 255 } else { 0 };
    for px in chunks.iter().take(count) {
        let alpha = u32::from(px[3]);
        let luma = ((luma_of(px) * alpha + background * (255 - alpha)) / 255) as u8;
        sum += u64::from(luma);
        gray.push(luma);
    }

    let mean = if count > 0 {
        sum as f64 / count as f64
    } else {
        255.0
    };
    if mean < 128.0 {
        for g in &mut gray {
            *g = 255 - *g;
        }
    }

    let (scaled, sw, sh) =
        if w < 900 && h < 600 && w.saturating_mul(2) <= 2400 && h.saturating_mul(2) <= 2400 {
            (upscale_2x_bilinear(&gray, w, h), w * 2, h * 2)
        } else {
            (gray, w, h)
        };

    let pw = sw + OCR_BORDER_PX * 2;
    let ph = sh + OCR_BORDER_PX * 2;
    let mut padded = vec![255u8; (pw as usize) * (ph as usize)];
    for y in 0..sh {
        let src_start = (y as usize) * (sw as usize);
        let dst_start = ((y + OCR_BORDER_PX) as usize) * (pw as usize) + (OCR_BORDER_PX as usize);
        padded[dst_start..dst_start + sw as usize]
            .copy_from_slice(&scaled[src_start..src_start + sw as usize]);
    }
    (padded, pw, ph)
}

fn upscale_2x_bilinear(src: &[u8], w: u32, h: u32) -> Vec<u8> {
    let dw = w * 2;
    let dh = h * 2;
    let mut dst = vec![255u8; (dw as usize) * (dh as usize)];
    if w == 0 || h == 0 {
        return dst;
    }
    let max_x = w - 1;
    let max_y = h - 1;
    for dy in 0..dh {
        let sy = (dy as f32 + 0.5) * 0.5 - 0.5;
        let y0 = sy.floor().clamp(0.0, max_y as f32) as u32;
        let y1 = (y0 + 1).min(max_y);
        let fy = (sy - y0 as f32).clamp(0.0, 1.0);
        for dx in 0..dw {
            let sx = (dx as f32 + 0.5) * 0.5 - 0.5;
            let x0 = sx.floor().clamp(0.0, max_x as f32) as u32;
            let x1 = (x0 + 1).min(max_x);
            let fx = (sx - x0 as f32).clamp(0.0, 1.0);

            let p00 = f32::from(src[(y0 * w + x0) as usize]);
            let p10 = f32::from(src[(y0 * w + x1) as usize]);
            let p01 = f32::from(src[(y1 * w + x0) as usize]);
            let p11 = f32::from(src[(y1 * w + x1) as usize]);

            let top = p00 + (p10 - p00) * fx;
            let bot = p01 + (p11 - p01) * fx;
            dst[(dy * dw + dx) as usize] = (top + (bot - top) * fy).round().clamp(0.0, 255.0) as u8;
        }
    }
    dst
}

/// Language requested through `TESSERACT_LANG`, which wins over the configured one.
pub fn env_ocr_lang() -> Option<String> {
    std::env::var("TESSERACT_LANG")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn clean_text(raw: &str) -> String {
    raw.replace("\r\n", "\n").trim().to_string()
}

/// Extract text from a frame with the default English model.
pub fn recognize_text(frame: &RgbaFrame) -> Result<String, String> {
    recognize_text_with_lang(frame, crate::config::DEFAULT_OCR_LANG)
}

/// Extract text from a frame with a Tesseract language such as `"eng"` or `"deu+eng"`.
pub fn recognize_text_with_lang(frame: &RgbaFrame, lang: &str) -> Result<String, String> {
    if frame.width < 2 || frame.height < 2 {
        return Ok(String::new());
    }

    let (gray, w, h) = preprocess_for_ocr(frame);
    let lang = crate::config::sanitize_ocr_lang(lang);

    #[cfg(target_os = "linux")]
    if let Some(res) = try_libtesseract(&gray, w, h, &lang) {
        return res.map(|s| clean_text(&s));
    }

    extract_via_cli(&gray, w, h, &lang).map(|s| clean_text(&s))
}

/// Extract text locally using `libtesseract.so` (via `dlopen` on Linux) with CLI fallback.
/// `TESSERACT_LANG` overrides the language when it is set.
pub fn extract_text(frame: &RgbaFrame) -> Result<String, String> {
    let lang = env_ocr_lang().unwrap_or_else(|| crate::config::DEFAULT_OCR_LANG.to_string());
    recognize_text_with_lang(frame, &lang)
}

fn extract_via_cli(gray: &[u8], w: u32, h: u32, lang: &str) -> Result<String, String> {
    let mut png = Vec::new();
    let encoder = image::codecs::png::PngEncoder::new(&mut png);
    encoder
        .write_image(gray, w, h, image::ExtendedColorType::L8)
        .map_err(|e| format!("OCR encode failed: {e}"))?;

    let mut command = Command::new("tesseract");
    #[cfg(target_os = "windows")]
    std::os::windows::process::CommandExt::creation_flags(&mut command, crate::CREATE_NO_WINDOW);
    let mut child = command
        .args(["stdin", "stdout", "-l", lang, "--dpi", "144"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|err| {
            if err.kind() == std::io::ErrorKind::NotFound {
                #[cfg(target_os = "linux")]
                {
                    "OCR requires tesseract-libs + tesseract-langpack-eng (or tesseract CLI)"
                        .to_string()
                }
                #[cfg(not(target_os = "linux"))]
                {
                    "OCR requires tesseract to be installed and on PATH".to_string()
                }
            } else {
                format!("Failed to run tesseract: {err}")
            }
        })?;

    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(&png);
    }

    let out = child
        .wait_with_output()
        .map_err(|e| format!("Failed waiting for tesseract: {e}"))?;
    if !out.status.success() {
        return Err(format!("tesseract exited with {}", out.status));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

#[cfg(target_os = "linux")]
fn try_libtesseract(gray: &[u8], w: u32, h: u32, lang: &str) -> Option<Result<String, String>> {
    use std::ffi::{CStr, CString, c_char, c_int, c_void};
    use std::path::Path;
    use std::sync::{Mutex, OnceLock};

    // Automatic layout keeps columns apart but misses a lone character, which one block finds.
    const PSM_AUTO: c_int = 3;
    const PSM_SINGLE_BLOCK: c_int = 6;

    struct TessLib {
        create: unsafe extern "C" fn() -> *mut c_void,
        init3: unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char) -> c_int,
        set_image: unsafe extern "C" fn(*mut c_void, *const u8, c_int, c_int, c_int, c_int),
        set_page_seg_mode: unsafe extern "C" fn(*mut c_void, c_int),
        set_source_resolution: Option<unsafe extern "C" fn(*mut c_void, c_int)>,
        get_utf8_text: unsafe extern "C" fn(*mut c_void) -> *mut c_char,
        delete_text: unsafe extern "C" fn(*mut c_char),
        end: unsafe extern "C" fn(*mut c_void),
        delete: unsafe extern "C" fn(*mut c_void),
    }

    unsafe impl Send for TessLib {}
    unsafe impl Sync for TessLib {}

    unsafe fn load_sym(handle: *mut c_void, name: &CStr) -> *mut c_void {
        unsafe { libc::dlsym(handle, name.as_ptr()) }
    }

    fn load_lib() -> Option<TessLib> {
        const CANDIDATES: &[&str] = &[
            "libtesseract.so.5",
            "libtesseract.so.5.5",
            "libtesseract.so.4",
            "libtesseract.so",
        ];
        for name in CANDIDATES {
            let cname = CString::new(*name).ok()?;
            let handle = unsafe { libc::dlopen(cname.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
            if handle.is_null() {
                continue;
            }
            unsafe {
                let create = load_sym(handle, c"TessBaseAPICreate");
                let init3 = load_sym(handle, c"TessBaseAPIInit3");
                let set_image = load_sym(handle, c"TessBaseAPISetImage");
                let set_psm = load_sym(handle, c"TessBaseAPISetPageSegMode");
                let set_res = load_sym(handle, c"TessBaseAPISetSourceResolution");
                let get_text = load_sym(handle, c"TessBaseAPIGetUTF8Text");
                let del_text = load_sym(handle, c"TessDeleteText");
                let end = load_sym(handle, c"TessBaseAPIEnd");
                let delete = load_sym(handle, c"TessBaseAPIDelete");

                if create.is_null()
                    || init3.is_null()
                    || set_image.is_null()
                    || set_psm.is_null()
                    || get_text.is_null()
                    || del_text.is_null()
                    || end.is_null()
                    || delete.is_null()
                {
                    continue;
                }

                return Some(TessLib {
                    create: std::mem::transmute::<*mut c_void, unsafe extern "C" fn() -> *mut c_void>(
                        create,
                    ),
                    init3: std::mem::transmute::<
                        *mut c_void,
                        unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char) -> c_int,
                    >(init3),
                    set_image: std::mem::transmute::<
                        *mut c_void,
                        unsafe extern "C" fn(*mut c_void, *const u8, c_int, c_int, c_int, c_int),
                    >(set_image),
                    set_page_seg_mode: std::mem::transmute::<
                        *mut c_void,
                        unsafe extern "C" fn(*mut c_void, c_int),
                    >(set_psm),
                    set_source_resolution: if set_res.is_null() {
                        None
                    } else {
                        Some(std::mem::transmute::<
                            *mut c_void,
                            unsafe extern "C" fn(*mut c_void, c_int),
                        >(set_res))
                    },
                    get_utf8_text: std::mem::transmute::<
                        *mut c_void,
                        unsafe extern "C" fn(*mut c_void) -> *mut c_char,
                    >(get_text),
                    delete_text: std::mem::transmute::<
                        *mut c_void,
                        unsafe extern "C" fn(*mut c_char),
                    >(del_text),
                    end: std::mem::transmute::<*mut c_void, unsafe extern "C" fn(*mut c_void)>(end),
                    delete: std::mem::transmute::<*mut c_void, unsafe extern "C" fn(*mut c_void)>(
                        delete,
                    ),
                });
            }
        }
        None
    }

    static LIB: OnceLock<Option<TessLib>> = OnceLock::new();
    static GUARD: Mutex<()> = Mutex::new(());

    let lib = LIB.get_or_init(load_lib).as_ref()?;
    let _lock = GUARD.lock().ok()?;

    let tessdata = std::env::var("TESSDATA_PREFIX")
        .ok()
        .filter(|p| Path::new(p).is_dir())
        .or_else(|| {
            [
                "/usr/share/tesseract/tessdata",
                "/usr/share/tesseract-ocr/5/tessdata",
                "/usr/share/tesseract-ocr/4.00/tessdata",
                "/usr/share/tessdata",
                "/usr/local/share/tessdata",
            ]
            .into_iter()
            .find(|p| Path::new(p).is_dir())
            .map(str::to_string)
        });

    let c_tessdata = tessdata.and_then(|s| CString::new(s).ok());
    let c_lang = CString::new(lang).ok()?;

    unsafe {
        let api = (lib.create)();
        if api.is_null() {
            return Some(Err("TessBaseAPICreate returned null".to_string()));
        }

        let datapath_ptr = c_tessdata.as_ref().map_or(std::ptr::null(), |s| s.as_ptr());
        let rc = (lib.init3)(api, datapath_ptr, c_lang.as_ptr());
        if rc != 0 {
            (lib.delete)(api);
            return None; // Fall back to CLI if tessdata/lang init failed.
        }

        let mut result = String::new();
        for mode in [PSM_AUTO, PSM_SINGLE_BLOCK] {
            (lib.set_page_seg_mode)(api, mode);
            (lib.set_image)(api, gray.as_ptr(), w as c_int, h as c_int, 1, w as c_int);
            if let Some(set_res) = lib.set_source_resolution {
                set_res(api, 144);
            }

            let text_ptr = (lib.get_utf8_text)(api);
            if !text_ptr.is_null() {
                result = CStr::from_ptr(text_ptr).to_string_lossy().into_owned();
                (lib.delete_text)(text_ptr);
            }
            if !result.trim().is_empty() {
                break;
            }
        }

        (lib.end)(api);
        (lib.delete)(api);
        Some(Ok(result))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ColorRgba;

    #[test]
    fn preprocess_inverts_dark_background_and_pads() {
        let frame = RgbaFrame::new_filled(100, 40, ColorRgba::rgb(20, 20, 24));
        let (gray, pw, ph) = preprocess_for_ocr(&frame);
        // 2x upscale + 16px border on both sides.
        assert_eq!(pw, 100 * 2 + OCR_BORDER_PX * 2);
        assert_eq!(ph, 40 * 2 + OCR_BORDER_PX * 2);
        assert_eq!(gray.len(), (pw * ph) as usize);
        // Border is white.
        assert_eq!(gray[0], 255);
        // Center was dark (~20), so inverted should be bright (> 200).
        let center = gray[((ph / 2) * pw + (pw / 2)) as usize];
        assert!(
            center > 200,
            "expected inverted bright center, got {center}"
        );
    }

    #[test]
    fn preprocess_keeps_light_background() {
        let frame = RgbaFrame::new_filled(100, 40, ColorRgba::rgb(240, 240, 240));
        let (gray, pw, ph) = preprocess_for_ocr(&frame);
        let center = gray[((ph / 2) * pw + (pw / 2)) as usize];
        assert!(
            center > 220,
            "expected light center preserved, got {center}"
        );
    }

    #[test]
    fn text_on_a_transparent_background_becomes_black_on_white() {
        for text in [0, 255] {
            let mut frame = RgbaFrame::new_filled(100, 40, ColorRgba::rgb(0, 0, 0));
            frame.pixels.fill(0);
            for y in 10..30 {
                for x in 20..30 {
                    let at = (y * 100 + x) * 4;
                    frame.pixels[at..at + 4].copy_from_slice(&[text, text, text, 255]);
                }
            }
            let (gray, pw, _) = preprocess_for_ocr(&frame);
            let at = |x: u32, y: u32| {
                gray[((y * 2 + OCR_BORDER_PX) * pw + x * 2 + OCR_BORDER_PX) as usize]
            };
            assert_eq!((at(25, 20), at(70, 20)), (0, 255), "text brightness {text}");
        }
    }

    #[test]
    fn tiny_frames_need_no_recognition_and_no_language() {
        let tiny = RgbaFrame::new_filled(1, 1, ColorRgba::rgb(255, 255, 255));
        assert_eq!(recognize_text(&tiny), Ok(String::new()));
        assert_eq!(
            recognize_text_with_lang(&tiny, "deu+eng"),
            Ok(String::new())
        );
        assert_eq!(recognize_text_with_lang(&tiny, ""), Ok(String::new()));
    }

    #[cfg(target_os = "linux")]
    fn libtesseract_installed() -> bool {
        std::path::Path::new("/usr/lib64/libtesseract.so.5.5").exists()
            || std::path::Path::new("/usr/lib64/libtesseract.so.5").exists()
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn libtesseract_keeps_columns_apart_if_installed() {
        if !libtesseract_installed() {
            return;
        }
        let left = [
            "The quick brown fox",
            "jumped over a lazy",
            "dog near the river",
            "while rain was falling",
            "on the green hills",
        ];
        let right = [
            "Invoices are due on",
            "the first day of each",
            "month without delay",
            "and must be paid by",
            "bank transfer only",
        ];
        let text = |x: f32, line: usize, content: &str| crate::annotations::Annotation {
            id: 0,
            color: ColorRgba::BLACK,
            stroke: 2.0,
            kind: crate::annotations::AnnotationKind::Text {
                pos: crate::Point::new(x, 20.0 + line as f32 * 36.0),
                content: content.to_string(),
                font_size: 22.0,
            },
        };
        let mut lines = Vec::new();
        for (x, column) in [(20.0, left), (420.0, right)] {
            lines.extend(column.iter().enumerate().map(|(i, line)| text(x, i, line)));
        }
        let page = RgbaFrame::new_filled(760, 230, ColorRgba::rgb(255, 255, 255));
        let page = crate::render::render_export(
            &page,
            page.full_rect(),
            &lines,
            crate::render::ExportStyle::default(),
        );
        let out = recognize_text(&page).expect("ocr two columns");
        let lines: Vec<&str> = out.lines().filter(|line| !line.is_empty()).collect();
        assert_eq!(lines.len(), 10, "columns are mixed: {out:?}");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn libtesseract_handles_blank_frame_if_installed() {
        if !libtesseract_installed() {
            return;
        }
        let blank = RgbaFrame::new_filled(200, 60, ColorRgba::rgb(255, 255, 255));
        let out = extract_text(&blank).expect("ocr blank image");
        assert!(
            out.is_empty(),
            "expected empty text on blank image, got {out:?}"
        );
    }
}
