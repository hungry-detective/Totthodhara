//! The island at the top of its Settings page: closed and open, at one scale
//! that never changes, so a wider or taller island is seen to grow. It shows
//! what the setting under the pointer is about.

use windows::Foundation::Numerics::Vector2;

use super::widgets::{self, faint, ink};
use crate::config::{Config, Dodge, Idle, IslandCfg, Rgba, Shape};
use crate::i18n::{tr, trf};
use crate::layout::{RectF, SHOULDER_DIP, SizeClass, island_size_dip};
use crate::panels::PanelId;
use crate::ui::painter::{Align, Painter, TextStyle};

pub const HEIGHT: f32 = 184.0;
const EDGE: f32 = 10.0;
const CAPTION_H: f32 = 28.0;
/// The largest island the sliders allow: it must fit.
const OPEN_MOST: (f32, f32) = (800.0, 424.0);
const CLOSED_MOST: f32 = 340.0;

/// Which closed island shows what `focus` (a key of `[island]`) does.
fn closed_as(cfg: &IslandCfg, focus: Option<&str>) -> SizeClass {
    match focus {
        Some("idle") => match cfg.idle {
            Idle::Clock => SizeClass::Idle,
            Idle::Line => SizeClass::Slim,
            Idle::Pill => SizeClass::Collapsed,
        },
        Some("slim_h") => SizeClass::Slim,
        Some("dodge") if cfg.dodge == Dodge::Slim => SizeClass::Slim,
        Some("music_line") if cfg.music_line => SizeClass::Slim,
        Some("music_title") if cfg.music_title => SizeClass::Music,
        _ => SizeClass::Collapsed,
    }
}

/// The outline of a notch in `r`, joined to the top edge by shoulders `s`
/// wide, with corners of `radius`.
fn notch(r: RectF, s: f32, radius: f32) -> Vec<Vector2> {
    let radius = radius.min(r.h / 2.0).min(r.w / 4.0);
    let s = s.min(r.h - radius).max(0.0);
    // A quarter turn about (x, y).
    let arc = |x: f32, y: f32, rad: f32, from: f32, to: f32| {
        (0..=10).map(move |i| {
            let a = (from + (to - from) * i as f32 / 10.0).to_radians();
            Vector2 { x: x + rad * a.cos(), y: y + rad * a.sin() }
        })
    };
    let (left, right, bottom) = (r.x + s, r.x + r.w - s, r.y + r.h);
    arc(r.x, r.y + s, s, -90.0, 0.0)
        .chain(arc(left + radius, bottom - radius, radius, 180.0, 90.0))
        .chain(arc(right - radius, bottom - radius, radius, 90.0, 0.0))
        .chain(arc(r.x + r.w, r.y + s, s, 180.0, 270.0))
        .collect()
}

struct Scene<'a> {
    cfg: &'a Config,
    focus: Option<&'a str>,
}

/// Draws it in `r`; `focus` is the island's key being changed or pointed at.
pub fn draw(p: &mut Painter, r: RectF, cfg: &Config, focus: Option<&str>) {
    widgets::card(p, r);
    let (h, gap) = (r.h - EDGE - CAPTION_H, 10.0);
    let all = r.w - 2.0 * EDGE - gap;
    let left = RectF { x: r.x + EDGE, y: r.y + EDGE, w: (all * 0.42).round(), h };
    let right = RectF { x: left.x + left.w + gap, w: all - left.w, ..left };
    let s = Scene { cfg, focus };
    s.closed(p, left);
    s.open(p, right);
}

/// A piece of a screen: a quiet picture for the glass to sit on.
fn screen(p: &mut Painter, r: RectF) {
    let light = widgets::is_light();
    p.round_rect(r, 6.0, if light { Rgba(0xB9, 0xCD, 0xE4, 0xFF) } else { Rgba(0x26, 0x36, 0x4E, 0xFF) });
    p.push_clip(r);
    let a = p.theme.accent;
    p.glow(r.x + r.w * 0.2, r.y + r.h, r.h * 0.9, Rgba(a.0, a.1, a.2, 0x50));
    p.glow(r.x + r.w * 0.95, r.y, r.h * 0.9, Rgba(0x9A, 0x6C, 0xE8, 0x50));
    p.pop_clip();
}

impl Scene<'_> {
    fn is(&self, keys: &[&str]) -> bool {
        self.focus.is_some_and(|f| keys.contains(&f))
    }

    /// The island in `r` (its scale `k`); outlined while its corners change.
    fn shape(&self, p: &mut Painter, r: RectF, radius: f32, k: f32, solid: bool, outlined: bool) {
        let t = self.cfg.active_theme().tint;
        let fill = Rgba(t.0, t.1, t.2, if solid { 0xFF } else { t.3.max(0xB8) });
        let accent = p.theme.accent;
        // The thin line has no shoulders, and hangs whatever the shape.
        if self.cfg.island.shape == Shape::Hanging {
            let line = notch(r, if r.h < 14.0 * k { 0.0 } else { SHOULDER_DIP * k }, radius * k);
            p.fill_polygon(&line, fill);
            if outlined {
                p.stroke(&line, 2.0, accent);
            }
        } else {
            let radius = (radius * k).min(r.h / 2.0);
            p.round_rect(r, radius, fill);
            if outlined {
                p.round_rect_stroke(r, radius, 2.0, accent);
            }
        }
    }

    fn place(&self, on: RectF, k: f32, size: SizeClass) -> RectF {
        let (w, h) = island_size_dip(&self.cfg.island, size);
        let (w, h) = ((w * k).min(on.w - 8.0), (h * k).min(on.h - 4.0));
        let floats = self.cfg.island.shape == Shape::Floating && size != SizeClass::Slim;
        let gap = if floats { self.cfg.island.top_offset * k } else { 0.0 };
        RectF { x: on.x + (on.w - w) / 2.0, y: on.y + gap, w, h }
    }

    /// A line with ends beside `r`, to show its width or height changing.
    fn measure(&self, p: &mut Painter, r: RectF, wide: bool) {
        let c = p.theme.accent;
        let bar = |x, y, w, h| RectF { x, y, w, h };
        if wide {
            let y = r.y + r.h + 7.0;
            p.round_rect(bar(r.x, y, r.w, 2.0), 1.0, c);
            for x in [r.x, r.x + r.w - 2.0] {
                p.round_rect(bar(x, y - 4.0, 2.0, 10.0), 1.0, c);
            }
        } else {
            let x = r.x + r.w + 7.0;
            p.round_rect(bar(x, r.y, 2.0, r.h), 1.0, c);
            for y in [r.y, r.y + r.h - 2.0] {
                p.round_rect(bar(x - 4.0, y, 10.0, 2.0), 1.0, c);
            }
        }
    }

    fn gap(&self, p: &mut Painter, on: RectF, r: RectF) {
        if self.is(&["top_offset"]) && r.y - on.y >= 1.0 {
            p.round_rect(RectF { x: r.x + r.w / 2.0 - 1.0, y: on.y, w: 2.0, h: r.y - on.y }, 1.0, p.theme.accent);
        }
    }

    fn closed(&self, p: &mut Painter, on: RectF) {
        screen(p, on);
        let isl = &self.cfg.island;
        let k = ((on.w - 16.0) / CLOSED_MOST).min(1.0);
        let size = closed_as(isl, self.focus);
        let r = self.place(on, k, size);
        p.push_clip(on);
        let gone = self.is(&["hide_in_fullscreen"]) && isl.hide_in_fullscreen;
        // What it does to windows is shown with one.
        if self.is(&["hide_in_fullscreen", "dodge", "reserve", "slim_h"]) {
            let full = self.is(&["hide_in_fullscreen"]);
            let y = if isl.reserve && !full { r.y + r.h + 4.0 } else { on.y };
            p.round_rect(RectF { y, h: on.y + on.h - y, ..on }, 4.0, if full { Rgba(0, 0, 0, 0xFF) } else { Rgba(0xF4, 0xF4, 0xF6, 0xFF) });
            for i in 0..if full { 0 } else { 3 } {
                p.round_rect(RectF { x: on.x + 14.0, y: y + 58.0 + i as f32 * 14.0, w: on.w * (0.7 - i as f32 * 0.14), h: 5.0 }, 2.5, Rgba(0, 0, 0, 0x28));
            }
            if full {
                p.icon('\u{E768}', on, 26.0, Rgba(0xFF, 0xFF, 0xFF, 0x90));
            }
        }
        if !gone {
            self.shape(p, r, isl.radius_collapsed, k, isl.solid, self.is(&["radius_collapsed"]));
            self.closed_words(p, r, size);
        }
        self.gap(p, on, r);
        for (key, wide) in [("collapsed_w", true), ("collapsed_h", false)] {
            if self.is(&[key]) {
                self.measure(p, r, wide);
            }
        }
        p.pop_clip();
        let (w, h) = island_size_dip(isl, size);
        let words = match self.focus {
            Some("hover_delay_ms") => format!("{} · {} ms", tr(k!("Open after hovering")), isl.hover_delay_ms),
            Some("radius_collapsed") => format!("{} · {}", tr(k!("Closed corners")), isl.radius_collapsed),
            Some("top_offset") => format!("{} · {}", tr(k!("Gap from top")), isl.top_offset),
            _ if gone => tr(k!("Hidden")).to_string(),
            _ => trf("Closed: {} × {}", &[&w.round(), &h.round()]),
        };
        let lit = self.is(&["collapsed_w", "collapsed_h", "radius_collapsed", "top_offset", "slim_h", "hover_delay_ms"]);
        caption(p, on, &words, lit);
    }

    fn closed_words(&self, p: &mut Painter, r: RectF, size: SizeClass) {
        let t = self.cfg.active_theme().clone();
        let st = TextStyle { size: (r.h * 0.46).clamp(7.0, 13.0), weight: 600, color: t.text, align: Align::Center, ..TextStyle::default() };
        match size {
            SizeClass::Slim => {}
            SizeClass::Idle => p.text("10:30", r, &st),
            // The empty pill.
            _ if self.is(&["idle"]) => {}
            _ => {
                // Its cover, what plays, and the bars that dance.
                let side = r.h * 0.6;
                let pad = r.h * 0.2 + 8.0;
                let y = r.y + (r.h - side) / 2.0;
                p.round_rect(RectF { x: r.x + pad, y, w: side, h: side }, side * 0.25, t.accent);
                let end = r.x + r.w - pad;
                for (i, f) in [0.5, 1.0, 0.65].into_iter().enumerate() {
                    let h = side * f;
                    p.round_rect(RectF { x: end - (3 - i) as f32 * 4.0, y: r.y + (r.h - h) / 2.0, w: 2.5, h }, 1.2, t.accent);
                }
                let mid = RectF { x: r.x + pad + side + 6.0, w: (end - 16.0 - (r.x + pad + side + 6.0)).max(0.0), ..r };
                if self.cfg.island.music_buttons && self.focus != Some("music_title") {
                    let n = side.min(12.0);
                    for (i, g) in ['\u{E892}', '\u{E769}', '\u{E893}'].into_iter().enumerate() {
                        p.icon(g, RectF { x: mid.x + mid.w / 2.0 + (i as f32 - 1.0) * n * 1.7 - n / 2.0, w: n, ..r }, n * 0.8, t.text);
                    }
                } else if size == SizeClass::Music {
                    p.text(tr(k!("Song title on the closed island")), mid, &TextStyle { align: Align::Left, ..st });
                }
            }
        }
    }

    fn open(&self, p: &mut Painter, on: RectF) {
        screen(p, on);
        let isl = &self.cfg.island;
        let k = ((on.w - 24.0) / OPEN_MOST.0).min((on.h - 12.0) / OPEN_MOST.1);
        let r = self.place(on, k, SizeClass::Expanded);
        p.push_clip(on);
        self.shape(p, r, isl.radius_expanded, k, false, self.is(&["radius_expanded"]));
        self.open_words(p, r);
        self.gap(p, on, r);
        for (key, wide) in [("expanded_w", true), ("expanded_h", false)] {
            if self.is(&[key]) {
                self.measure(p, r, wide);
            }
        }
        p.pop_clip();
        let (w, h) = island_size_dip(isl, SizeClass::Expanded);
        let words = match self.focus {
            Some("collapse_delay_ms") => format!("{} · {} ms", tr(k!("Close after leaving")), isl.collapse_delay_ms),
            Some("radius_expanded") => format!("{} · {}", tr(k!("Open corners")), isl.radius_expanded),
            _ => trf("Open: {} × {}", &[&w.round(), &h.round()]),
        };
        caption(p, on, &words, self.is(&["expanded_w", "expanded_h", "radius_expanded", "collapse_delay_ms"]));
    }

    /// The user's own tabs, and something playing under them.
    fn open_words(&self, p: &mut Painter, r: RectF) {
        let t = self.cfg.active_theme().clone();
        let soft = |a: u8| Rgba(t.text.0, t.text.1, t.text.2, a);
        let pad = 12.0;
        let tabs: Vec<PanelId> = self.cfg.panels.iter().filter_map(|n| PanelId::from_config_name(n)).collect();
        let step = 15.0;
        let fit = ((r.w - 2.0 * pad) / step) as usize;
        for (i, id) in tabs.iter().take(fit).enumerate() {
            let c = RectF { x: r.x + pad + i as f32 * step, y: r.y + 6.0, w: 13.0, h: 13.0 };
            if i == 0 {
                p.round_rect(c, 3.0, soft(0x2C));
            }
            p.icon(id.glyph(), c, 8.0, soft(if i == 0 { 0xFF } else { 0xA0 }));
        }
        let top = r.y + 26.0;
        let side = (r.y + r.h - top - 12.0).min(56.0);
        if side < 14.0 {
            return;
        }
        p.round_rect(RectF { x: r.x + pad, y: top, w: side, h: side }, 5.0, t.accent);
        let x = r.x + pad + side + 9.0;
        let w = (r.x + r.w - pad - x).max(10.0);
        p.round_rect(RectF { x, y: top + 3.0, w: w * 0.6, h: 5.0 }, 2.5, soft(0xE0));
        p.round_rect(RectF { x, y: top + 13.0, w: w * 0.38, h: 4.0 }, 2.0, soft(0x80));
        if side > 30.0 {
            p.progress(RectF { x, y: top + side - 7.0, w, h: 3.0 }, 0.4, t.accent);
        }
    }
}

fn caption(p: &mut Painter, on: RectF, words: &str, lit: bool) {
    let st = TextStyle { size: 12.0, weight: if lit { 600 } else { 400 }, color: if lit { ink() } else { faint(0xA8) }, align: Align::Center, ..TextStyle::default() };
    p.text(words, RectF { y: on.y + on.h + 5.0, h: 18.0, ..on }, &st);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_preview_shows_what_the_setting_does() {
        let mut c = Config::default().island;
        assert_eq!(closed_as(&c, None), SizeClass::Collapsed);
        assert_eq!(closed_as(&c, Some("idle")), SizeClass::Idle, "the clock");
        assert_eq!(closed_as(&c, Some("slim_h")), SizeClass::Slim);
        c.dodge = Dodge::Off;
        assert_eq!(closed_as(&c, Some("dodge")), SizeClass::Collapsed);
        c.music_title = true;
        assert_eq!(closed_as(&c, Some("music_title")), SizeClass::Music);
        assert_eq!(closed_as(&c, Some("collapsed_w")), SizeClass::Collapsed, "the width itself, not the song's");
    }

    #[test]
    fn a_notch_keeps_to_its_place() {
        let r = RectF { x: 10.0, y: 0.0, w: 100.0, h: 30.0 };
        for (s, radius) in [(0.0, 4.0), (12.0, 22.0), (12.0, 60.0)] {
            let pts = notch(r, s, radius);
            assert!(pts.iter().all(|p| p.x >= 9.9 && p.x <= 110.1 && p.y >= -0.1 && p.y <= 30.1), "{s} {radius}");
        }
    }
}
