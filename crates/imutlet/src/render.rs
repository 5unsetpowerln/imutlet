//! Turning SVG, math and Mermaid diagrams drawn as SVG, and the pages of PDF, into
//! images the editor and the file viewer show. A picture is drawn as a PNG at twice its own size, so that it stays sharp on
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

/// Typesets TeX math with an em of `size` pixels, in the colour given as `#rrggbb`.
pub fn math(tex: &str, display: bool, size: f32, colour: &str) -> Result<Picture, String> {
    use ratex_types::{color::Color, math_style::MathStyle};
    let ast = ratex_parser::parser::parse(tex).map_err(|error| error.to_string())?;
    let style = if display { MathStyle::Display } else { MathStyle::Text };
    let options = ratex_layout::LayoutOptions::default().with_style(style).with_color(Color::parse(colour).unwrap_or(Color::BLACK));
    let layout = ratex_layout::layout(&ast, &options);
    ratex_layout::validate_layout(&layout)?;
    let list = ratex_layout::to_display_list(&layout);
    let options = ratex_svg::SvgOptions { font_size: size as f64, padding: 2., embed_glyphs: true, ..Default::default() };
    svg(ratex_svg::render_to_svg(&list, &options).as_bytes())
}

/// Draws a Mermaid diagram, in Mermaid's dark theme when `dark` and the diagram
/// picks none of its own.
pub fn mermaid(source: &str, dark: bool) -> Result<Picture, String> {
    let source = if dark && !source.contains("%%{") {
        format!("%%{{init: {{\"theme\": \"dark\"}}}}%%\n{source}")
    } else {
        source.to_string()
    };
    let output = merman::Renderer::new().render_svg(&source).map_err(|error| error.to_string())?;
    svg(output.svg().as_bytes())
}

/// A PDF, read once, whose pages are drawn one at a time.
pub struct Pdf {
    document: hayro::hayro_syntax::Pdf,
}

impl Pdf {
    pub fn open(bytes: Vec<u8>) -> Result<Pdf, String> {
        let document = hayro::hayro_syntax::Pdf::new(Arc::new(bytes)).map_err(|error| format!("not a readable PDF ({error:?})"))?;
        Ok(Pdf { document })
    }

    /// The size of each page, in points, turned as the page is shown.
    pub fn sizes(&self) -> Vec<(f32, f32)> {
        self.document.pages().iter().map(|page| page.render_dimensions()).collect()
    }

    /// Draws a page, counted from 0, at its own size.
    pub fn page(&self, index: usize) -> Result<Picture, String> {
        let pages = self.document.pages();
        let page = pages.get(index).ok_or_else(|| format!("there is no page {}", index + 1))?;
        let (width, height) = page.render_dimensions();
        if width < 1. || height < 1. {
            return Err(format!("page {} has no size", index + 1));
        }
        let scale = SCALE.min(MAX_SIDE / width.max(height));
        let white = hayro::vello_cpu::color::palette::css::WHITE;
        let settings = hayro::PixmapSettings { x_scale: scale, y_scale: scale, bg_color: white };
        let interpret = hayro::hayro_interpret::InterpreterSettings::default();
        let pixmap = hayro::render(page, &hayro::RenderCache::new(), &interpret, &hayro::RenderSettings::default(), &settings);
        let png = pixmap.into_png().map_err(|error| format!("page {} could not be drawn ({error:?})", index + 1))?;
        Ok(Picture { image: Arc::new(Image::from_bytes(ImageFormat::Png, png)), width, height })
    }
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

    #[test]
    fn draws_the_pages_of_a_pdf() {
        // A PDF of two pages, 200 by 100 and 100 by 300 points, with offsets counted here.
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>",
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] >>",
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 300] >>",
        ];
        let mut bytes = b"%PDF-1.4\n".to_vec();
        let mut offsets = Vec::new();
        for (index, object) in objects.iter().enumerate() {
            offsets.push(bytes.len());
            bytes.extend(format!("{} 0 obj\n{object}\nendobj\n", index + 1).bytes());
        }
        let xref = bytes.len();
        bytes.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).bytes());
        for offset in offsets {
            bytes.extend(format!("{offset:010} 00000 n \n").bytes());
        }
        bytes.extend(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objects.len() + 1).bytes());
        let pdf = Pdf::open(bytes).unwrap();
        assert_eq!(pdf.sizes(), vec![(200., 100.), (100., 300.)]);
        let page = pdf.page(1).unwrap();
        assert_eq!((page.width, page.height), (100., 300.));
        assert!(pdf.page(2).is_err());
        assert!(Pdf::open(b"not a pdf".to_vec()).is_err());
    }

    #[test]
    fn draws_math_and_diagrams() {
        let small = math("x", false, 16., "#ffffff").unwrap();
        let tall = math(r"\frac{a}{b}", true, 16., "#ffffff").unwrap();
        assert!(tall.height > small.height);
        assert!(math(r"\frac{a}", true, 16., "#ffffff").is_err());
        let diagram = mermaid("flowchart LR\n  A --> B", true).unwrap();
        assert!(diagram.width > diagram.height);
        assert!(mermaid("flowchart LR\n  A --", false).is_err());
    }
}
