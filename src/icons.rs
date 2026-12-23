use iced::window;
use std::sync::OnceLock;

pub const APP_LOGO_SVG: &str = include_str!("../assets/reticle.svg");

pub fn rasterize_svg(svg: &str, pixels: u32) -> Option<Vec<u8>> {
    if pixels == 0 {
        return None;
    }
    let tree = resvg::usvg::Tree::from_data(
        svg.as_bytes(),
        &resvg::usvg::Options::default(),
        &resvg::usvg::Resolvers::default(),
    )
    .ok()?;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(pixels, pixels)?;
    let size = tree.size();
    if size.width() <= 0.0 || size.height() <= 0.0 {
        return None;
    }
    let scale = (pixels as f32 / size.width()).min(pixels as f32 / size.height());
    let tx = (pixels as f32 - size.width() * scale) * 0.5;
    let ty = (pixels as f32 - size.height() * scale) * 0.5;
    let transform = resvg::tiny_skia::Transform::from_scale(scale, scale).post_translate(tx, ty);
    resvg::render(&tree, transform, &mut pixmap.as_mut());

    let src = pixmap.pixels();
    let mut rgba = Vec::with_capacity(src.len() * 4);
    for px in src {
        let c = px.demultiply();
        rgba.extend_from_slice(&[c.red(), c.green(), c.blue(), c.alpha()]);
    }
    Some(rgba)
}

pub fn app_window_icon() -> Option<window::Icon> {
    const SIZE: u32 = 64;
    static ICON: OnceLock<Option<Vec<u8>>> = OnceLock::new();
    let rgba = ICON
        .get_or_init(|| rasterize_svg(APP_LOGO_SVG, SIZE))
        .clone()?;
    window::icon::from_rgba(rgba, SIZE, SIZE).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logo_rasterizes() {
        let rgba = rasterize_svg(APP_LOGO_SVG, 32).expect("rasterize logo");
        assert_eq!(rgba.len(), 32 * 32 * 4);
        assert!(rgba.chunks(4).any(|px| px[0] > 200 && px[3] > 200));
    }
}
