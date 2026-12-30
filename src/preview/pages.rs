//! Things to scroll through: a PDF's pages, or a web page in strips. Only
//! those on view are drawn and kept as pictures.

use std::path::Path;

use super::content::Pixels;
use super::web::{self, Strip};
use crate::tools::pages::Pdf;

/// How wide a page's picture is made (px), and one that is enlarged.
pub const PAGE_PX: u32 = 1500;
pub const SHARP_PX: u32 = 3000;
/// A longer document stops here.
const MOST: u32 = 2000;

/// What the window has to know of them.
#[derive(Debug, Clone, PartialEq)]
pub struct Sheets {
    /// Each one's own width and height; only their shape counts.
    pub sizes: Vec<(f32, f32)>,
    /// How wide they are shown at most, and the room between two (DIP).
    pub wide: f32,
    pub gap: f32,
    /// Whether they can be drawn sharper for a closer look.
    pub sharper: bool,
}

/// Where their pictures come from; it stays on the loading thread.
pub enum Source {
    Pdf(Pdf),
    Web(Vec<Strip>),
}

impl Source {
    pub fn pdf(path: &str) -> Result<(Source, Sheets, u32), String> {
        let pdf = Pdf::open(Path::new(path))?;
        let n = pdf.count();
        let sizes: Vec<(f32, f32)> = (0..n.min(MOST)).map(|i| pdf.size(i)).collect();
        if sizes.is_empty() {
            return Err("no pages".into());
        }
        Ok((Source::Pdf(pdf), Sheets { sizes, wide: 860.0, gap: 10.0, sharper: true }, n))
    }

    pub fn web(path: &str, online: bool) -> Result<(Source, Sheets), String> {
        let strips = web::shoot(path, online)?;
        let sizes = strips.iter().map(|(h, _)| (web::WIDE, *h)).collect();
        Ok((Source::Web(strips), Sheets { sizes, wide: 1000.0, gap: 0.0, sharper: false }))
    }

    pub fn picture(&self, i: usize, wide: u32) -> Option<Pixels> {
        let made;
        let bytes = match self {
            Source::Pdf(p) => {
                made = p.png(i as u32, wide).ok()?;
                &made
            }
            Source::Web(all) => &all.get(i)?.1,
        };
        let (w, h, data) = crate::render::image::decode_pixels(bytes, 6000).ok()?;
        Some(Pixels { size: (w, h), data })
    }
}

impl Sheets {
    /// Where each one is when shown `w` wide: its top and its height.
    pub fn places(&self, w: f32) -> Vec<(f32, f32)> {
        let mut y = 0.0;
        let place = |s: &(f32, f32)| {
            let h = w * s.1.max(1.0) / s.0.max(1.0);
            let at = (y, h);
            y += h + self.gap;
            at
        };
        self.sizes.iter().map(place).collect()
    }

    pub fn height(&self, w: f32) -> f32 {
        self.places(w).last().map_or(0.0, |(y, h)| y + h)
    }
}

/// Which of `places` show between `top` and `top + h`.
pub fn on_view(places: &[(f32, f32)], top: f32, h: f32) -> std::ops::Range<usize> {
    let from = places.partition_point(|(y, ph)| y + ph <= top);
    from..places.partition_point(|(y, _)| *y < top + h).max(from)
}

/// The scrollbar's thumb in a track `track` tall: where it starts and how
/// long it is; None when everything is on view.
pub fn thumb(top: f32, page: f32, all: f32, track: f32) -> Option<(f32, f32)> {
    if all <= page + 0.5 {
        return None;
    }
    let len = (track * page / all).max(28.0).min(track);
    Some(((track - len) * (top / (all - page)).clamp(0.0, 1.0), len))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_stand_under_each_other_and_only_those_on_view_count() {
        let s = Sheets { sizes: vec![(100.0, 200.0), (200.0, 100.0), (100.0, 100.0)], wide: 500.0, gap: 10.0, sharper: true };
        let p = s.places(100.0);
        assert_eq!(p, [(0.0, 200.0), (210.0, 50.0), (270.0, 100.0)]);
        assert_eq!(s.height(100.0), 370.0);
        assert_eq!(on_view(&p, 0.0, 150.0), 0..1);
        assert_eq!(on_view(&p, 190.0, 100.0), 0..3);
        assert_eq!(on_view(&p, 265.0, 50.0), 2..3);
    }

    #[test]
    fn the_thumb_goes_from_end_to_end() {
        assert_eq!(thumb(0.0, 100.0, 100.0, 100.0), None);
        assert_eq!(thumb(0.0, 100.0, 200.0, 100.0), Some((0.0, 50.0)));
        assert_eq!(thumb(100.0, 100.0, 200.0, 100.0), Some((50.0, 50.0)));
        assert_eq!(thumb(1e6, 10.0, 1e6, 100.0), Some((72.0, 28.0)));
    }
}
