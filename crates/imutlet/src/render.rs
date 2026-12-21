//! Turning SVG (and what is drawn as SVG) into images the editor and the file viewer
//! show. A picture is drawn as a PNG at twice its own size, so that it stays sharp on
//! screens that scale, and is shown at its own size.

use std::sync::{Arc, OnceLock};

use gpui::{Image, ImageFormat};
use resvg::{tiny_skia, usvg};

/// How much larger than its own size a picture is drawn.
const SCALE: f32 = 2.;
/// The most pixels a picture is drawn with along a side.
const MAX_SIDE: f32 = 8192.;

/// An image and its own size, in logical pixels.
pub struct Picture {
    pub image: Arc<Image>,
    pub width: f32,
    pub height: f32,
}

/// The system's fonts, for the text in SVG; read once, as it takes a moment.
fn fonts() -> Arc<usvg::fontdb::Database> {
    static FONTS: OnceLock<Arc<usvg::fontdb::Database>> = OnceLock::new();
    FONTS
        .get_or_init(|| {
            let mut fonts = usvg::fontdb::Database::new();
            fonts.load_system_fonts();
            Arc::new(fonts)
        })
        .clone()
}

/// Draws an SVG document at its own size.
pub fn svg(bytes: &[u8]) -> Result<Picture, String> {
    let options = usvg::Options { fontdb: fonts(), ..Default::default() };
    let tree = usvg::Tree::from_data(bytes, &options).map_err(|error| format!("not a readable SVG: {error}"))?;
    let size = tree.size();
    let (width, height) = (size.width(), size.height());
    if width < 1. || height < 1. {
        return Err("the SVG has no size".into());
    }
    let scale = SCALE.min(MAX_SIDE / width.max(height));
    let mut pixmap = tiny_skia::Pixmap::new((width * scale).ceil() as u32, (height * scale).ceil() as u32)
        .ok_or_else(|| "the SVG is too large to draw".to_string())?;
    resvg::render(&tree, tiny_skia::Transform::from_scale(scale, scale), &mut pixmap.as_mut());
    let png = pixmap.encode_png().map_err(|error| format!("the SVG could not be drawn: {error}"))?;
    Ok(Picture { image: Arc::new(Image::from_bytes(ImageFormat::Png, png)), width, height })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draws_an_svg_at_its_own_size() {
        let picture = svg(br#"<svg xmlns="http://www.w3.org/2000/svg" width="120" height="40"><rect width="120" height="40" fill="red"/></svg>"#)
            .unwrap();
        assert_eq!((picture.width, picture.height), (120., 40.));
        let png = picture.image.bytes();
        // The PNG header's width and height, at twice the size.
        assert_eq!(u32::from_be_bytes(png[16..20].try_into().unwrap()), 240);
        assert_eq!(u32::from_be_bytes(png[20..24].try_into().unwrap()), 80);
        assert!(svg(b"not svg").is_err());
    }
}
