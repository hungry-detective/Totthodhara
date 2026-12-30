//! SVG drawings, drawn as a browser would: with their styles, text and
//! gradients. Windows' own SVG drawing leaves out CSS and words.

use std::io::Read;

use resvg::{tiny_skia, usvg};

use super::content::Pixels;

/// Larger files aren't looked into.
const MOST_BYTES: u64 = 20 * 1024 * 1024;
/// The longest side a drawing gets (px): an icon is drawn large enough to
/// see, a poster no larger than a screen.
const LEAST: f32 = 640.0;
const MOST: f32 = 2048.0;

/// How much a drawing `w` × `h` is enlarged (or shrunk), to a longest side
/// of `exact` when that is given.
fn zoom(w: f32, h: f32, exact: Option<u32>) -> f32 {
    let side = w.max(h).max(0.01);
    exact.map_or(side.clamp(LEAST, MOST), |e| e as f32) / side
}

/// The drawing in `path` and its own size.
pub fn load(path: &str, exact: Option<u32>) -> Result<(Pixels, (u32, u32)), String> {
    let len = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
    if len > MOST_BYTES {
        return Err("too large".into());
    }
    draw(&std::fs::read(path).map_err(|e| e.to_string())?, exact)
}

fn draw(bytes: &[u8], exact: Option<u32>) -> Result<(Pixels, (u32, u32)), String> {
    // A packed drawing (.svgz), unpacked no further than an unpacked one may be.
    let mut plain = Vec::new();
    let bytes = if bytes.starts_with(&[0x1F, 0x8B]) {
        flate2::read::GzDecoder::new(bytes).take(MOST_BYTES).read_to_end(&mut plain).map_err(|e| e.to_string())?;
        &plain[..]
    } else {
        bytes
    };
    let how = usvg::Options::default();
    // Reads this PC's fonts only when the drawing has words.
    let font = usvg::FontdbResolver::system();
    // Pictures inside the drawing are shown; other files it names are left
    // alone: one on a network share would be asked for just by looking.
    let image_href = usvg::ImageHrefResolver { resolve_string: Box::new(|_, _, _| None), ..Default::default() };
    let resolvers = usvg::Resolvers { font: &font, image_href };
    let tree = usvg::Tree::from_data(bytes, &how, &resolvers).map_err(|e| e.to_string())?;
    let own = tree.size();
    let k = zoom(own.width(), own.height(), exact);
    let px = |v: f32| (v * k).round().max(1.0) as u32;
    let (w, h) = (px(own.width()), px(own.height()));
    let mut map = tiny_skia::Pixmap::new(w, h).ok_or("no room for it")?;
    resvg::render(&tree, tiny_skia::Transform::from_scale(k, k), &mut map.as_mut());
    let mut data = map.take();
    // RGBA as drawn, BGRA as shown.
    for p in data.chunks_exact_mut(4) {
        p.swap(0, 2);
    }
    Ok((Pixels { size: (w, h), data }, (own.width().round() as u32, own.height().round() as u32)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_small_drawing_is_shown_large_with_its_css() {
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24"><style>.a{fill:#ff0000}</style><rect class="a" width="24" height="24"/></svg>"#;
        let (p, own) = draw(svg, None).expect("drawn");
        assert_eq!(own, (24, 24));
        assert_eq!(p.size, (640, 640));
        assert_eq!(draw(svg, Some(900)).expect("sharper").0.size, (900, 900));
        assert_eq!(p.data[..4], [0, 0, 255, 255], "red, blue first");
    }

    #[test]
    fn words_in_a_drawing_are_drawn() {
        let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="60"><text x="10" y="40" font-size="30" fill="#fff">Hello</text></svg>"##;
        let (p, _) = draw(svg, None).expect("drawn");
        assert!(p.data.chunks_exact(4).any(|c| c[3] == 0xFF), "something is there");
    }

    #[test]
    fn what_is_no_drawing_is_refused() {
        assert!(draw(b"hello", None).is_err());
        assert_eq!(zoom(4096.0, 1024.0, None), 0.5);
        assert_eq!(zoom(1000.0, 500.0, None), 1.0);
    }
}
