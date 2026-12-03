//! SVG pictures (`image/svg+xml`): parsed by `usvg` and drawn by `resvg` into a bitmap of the
//! size the slide needs, so they go through the same crop, tile and recolour path as any other
//! picture. Text draws from DeckCraft's own bundled fonts (the same faces slide text uses), not
//! the system's, so the result doesn't depend on what the machine has installed and stays
//! wasm-safe.

use std::sync::{Arc, OnceLock};

use deckcraft_fonts::bundled;

/// Largest side drawn.
const MAX_SIDE: u32 = 8192;

/// Is `bytes` an SVG file? Checks for the XML/SVG text signature, not a header magic number:
/// `image` 0.25 has no SVG decoder, so the bytes arrive raw.
pub fn is_svg(bytes: &[u8]) -> bool {
    // The `<svg` element, or an XML declaration before it, with or without whitespace; gzip SVGZ
    // starts with 0x1f 0x8b and is not decoded here (the media type check in the engine already
    // recognises `<svg` text only).
    let windows = bytes.windows(4).take(1024).any(|w| w == b"<svg");
    if windows {
        return true;
    }
    bytes.starts_with(b"<?xml") && bytes.windows(5).take(2048).any(|w| w == b"<svg ")
}

/// A font database with DeckCraft's bundled faces, built once and shared.
fn fontdb() -> &'static Arc<resvg::usvg::fontdb::Database> {
    static DB: OnceLock<Arc<resvg::usvg::fontdb::Database>> = OnceLock::new();
    DB.get_or_init(|| {
        let mut db = resvg::usvg::fontdb::Database::new();
        for data in bundled() {
            db.load_font_data(data.to_vec());
        }
        // Generic families fall back to the bundled faces rather than the names `fontdb` starts
        // with (Arial, Times New Roman…), which may not be among them.
        db.set_sans_serif_family("Inter");
        db.set_serif_family("Caladea");
        db.set_monospace_family("Ubuntu Mono");
        Arc::new(db)
    })
}

/// Parse `bytes` into a tree, its text drawn from DeckCraft's bundled fonts.
fn tree(bytes: &[u8]) -> Option<resvg::usvg::Tree> {
    let opt = resvg::usvg::Options { fontdb: fontdb().clone(), ..Default::default() };
    resvg::usvg::Tree::from_data(bytes, &opt).ok()
}

/// The SVG's own size in 96-dpi pixels (its `width`/`height`/`viewBox`, or a 100×100 default),
/// scaled to 72-dpi points as PowerPoint sizes pictures. `None` for anything unreadable.
pub fn natural_size(bytes: &[u8]) -> Option<(f64, f64)> {
    let size = tree(bytes)?.size();
    Some((f64::from(size.width()) * 0.75, f64::from(size.height()) * 0.75))
}

/// Draw the SVG `bytes` into straight RGBA with its longer side `side` px (transparent where it
/// draws nothing). `None` when it doesn't parse.
pub fn rasterize(bytes: &[u8], side: u32) -> Option<image::RgbaImage> {
    let tree = tree(bytes)?;
    let side = side.clamp(16, MAX_SIDE) as f32;
    let (pw, ph) = (tree.size().width(), tree.size().height());
    if !(pw > 0.0 && ph > 0.0) {
        return None;
    }
    let k = side / pw.max(ph);
    let w = (pw * k).round().clamp(1.0, MAX_SIDE as f32) as u32;
    let h = (ph * k).round().clamp(1.0, MAX_SIDE as f32) as u32;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(w, h)?;
    resvg::render(&tree, resvg::tiny_skia::Transform::from_scale(k, k), &mut pixmap.as_mut());
    // Straight RGBA (tiny-skia stores premultiplied; the picture pipeline wants straight).
    let px = pixmap.take_demultiplied();
    image::RgbaImage::from_raw(w, h, px)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 2:1 SVG, red on its left half and nothing on its right.
    const HALF_RED: &str =
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="100"><rect x="0" y="0" width="100" height="100" fill="#d00"/></svg>"##;

    #[test]
    fn svg_is_recognised_and_its_natural_size_is_read() {
        assert!(is_svg(HALF_RED.as_bytes()));
        assert!(is_svg(b"<?xml version=\"1.0\"?>\n<svg xmlns=\"x\" width=\"1\" height=\"1\"></svg>"));
        assert!(!is_svg(b"\x89PNG\r\n\x1a\n"));
        assert!(!is_svg(b"<not-svg/>"));
        let (w, h) = natural_size(HALF_RED.as_bytes()).expect("sized");
        assert_eq!((w, h), (150.0, 75.0));
    }

    #[test]
    fn svg_rasterizes_red_on_the_left_and_nothing_on_the_right() {
        let img = rasterize(HALF_RED.as_bytes(), 200).expect("parses");
        assert_eq!(img.dimensions(), (200, 100));
        let left = img.get_pixel(50, 50).0;
        assert!(left[0] > 200 && left[1] < 60 && left[2] < 60, "left half red: {left:?}");
        let right = img.get_pixel(150, 50).0;
        assert_eq!(right, [0, 0, 0, 0], "right half transparent: {right:?}");
    }

    #[test]
    fn svg_text_draws_with_the_bundled_fonts() {
        // A solid text run in the middle: it must draw something (not tofu boxes or nothing),
        // proving the bundled-font database actually serves the SVG's text.
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="50"><text x="5" y="35" font-size="24" font-family="Ubuntu, sans-serif" fill="#000">Hi</text></svg>"##;
        let img = rasterize(svg.as_bytes(), 100).expect("parses");
        assert_eq!(img.dimensions(), (100, 50));
        let drawn = img.pixels().any(|p| p[3] > 0);
        assert!(drawn, "text glyphs painted some pixels");
    }

    #[test]
    fn broken_svg_rasterizes_to_nothing() {
        assert!(rasterize(b"<svg", 64).is_none());
        assert!(rasterize(b"not svg at all", 64).is_none());
        assert!(natural_size(b"garbage").is_none());
    }
}
