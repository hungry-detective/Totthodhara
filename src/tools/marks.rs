//! Marks drawn on a screenshot before it is kept: pen, highlighter, arrow,
//! line, box, ellipse and text. They stay shapes until the end, so they can
//! be picked up again, moved, resized, turned, restyled, erased and undone;
//! they are drawn into the picture's pixels only when it is kept.

use std::f32::consts::{FRAC_PI_2, PI};

use windows::Foundation::Numerics::Vector2;
use windows::Win32::Graphics::Direct2D::ID2D1Device;
use windows::Win32::Graphics::DirectWrite::IDWriteFactory;
use windows::core::Result;

use super::capture::Shot;
use crate::config::{Rgba, Theme};
use crate::layout::RectF;
use crate::render::device::RenderDevice;
use crate::ui::painter::{self, Painter, TextCache, TextStyle};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tool {
    Pen,
    Marker,
    Eraser,
    Arrow,
    Line,
    Rect,
    Ellipse,
    Text,
}

impl Tool {
    pub const ALL: [Tool; 8] = [Tool::Pen, Tool::Marker, Tool::Eraser, Tool::Arrow, Tool::Line, Tool::Rect, Tool::Ellipse, Tool::Text];

    /// The letter that picks it while marking.
    pub fn key(self) -> u8 {
        match self {
            Tool::Pen => b'P',
            Tool::Marker => b'H',
            Tool::Eraser => b'X',
            Tool::Arrow => b'A',
            Tool::Line => b'L',
            Tool::Rect => b'R',
            Tool::Ellipse => b'E',
            Tool::Text => b'T',
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Tool::Pen => k!("Pen"),
            Tool::Marker => k!("Highlighter"),
            Tool::Eraser => k!("Eraser"),
            Tool::Arrow => k!("Arrow"),
            Tool::Line => k!("Line"),
            Tool::Rect => k!("Rectangle"),
            Tool::Ellipse => k!("Ellipse"),
            Tool::Text => k!("Text"),
        }
    }

    /// Shapes (and text) can be picked up again with their own tool.
    pub fn shape(self) -> bool {
        matches!(self, Tool::Arrow | Tool::Line | Tool::Rect | Tool::Ellipse | Tool::Text)
    }

    /// Only boxes and ellipses have an inside to fill and can be turned.
    pub fn area(self) -> bool {
        matches!(self, Tool::Rect | Tool::Ellipse)
    }
}

/// The colours offered; red first, as most marks point at something.
pub const COLOURS: [Rgba; 10] = [
    Rgba(0xE8, 0x11, 0x23, 0xFF),
    Rgba(0xF7, 0x63, 0x0C, 0xFF),
    Rgba(0xFF, 0xC8, 0x00, 0xFF),
    Rgba(0x16, 0xC6, 0x0C, 0xFF),
    Rgba(0x00, 0xB7, 0xC3, 0xFF),
    Rgba(0x00, 0x78, 0xD4, 0xFF),
    Rgba(0x87, 0x64, 0xB8, 0xFF),
    Rgba(0xE3, 0x00, 0x8C, 0xFF),
    Rgba(0x10, 0x10, 0x10, 0xFF),
    Rgba(0xFF, 0xFF, 0xFF, 0xFF),
];
/// Lines and text for the three sizes, in DIP.
const WIDTHS: [f32; 3] = [3.0, 5.0, 9.0];
const TEXT_SIZES: [f32; 3] = [18.0, 26.0, 38.0];
pub const SIZES: usize = 3;
/// How much wider and how see-through the highlighter is.
const MARKER_WIDTH: f32 = 4.0;
const MARKER_ALPHA: u8 = 0x66;
/// How far above a box its turning handle is, DIP.
const ROTATE_GAP: f32 = 26.0;
/// Text runs on until a new line is typed.
pub const TEXT_ROOM: f32 = 8000.0;

pub type Pt = (f32, f32);

#[derive(Clone, Debug, PartialEq)]
pub struct Mark {
    pub tool: Tool,
    pub color: Rgba,
    /// Inside a box or ellipse.
    pub fill: Option<Rgba>,
    /// Line width, px.
    pub width: f32,
    pub text_size: f32,
    /// Where the pen went; the two ends of a line; two corners of a box as
    /// it stands before it is turned; where text starts.
    pub pts: Vec<Pt>,
    pub text: String,
    /// Clockwise, in radians, around the middle (boxes and ellipses).
    pub angle: f32,
}

impl Mark {
    pub fn new(tool: Tool, color: Rgba, fill: Option<Rgba>, size: usize, scale: f32, at: Pt) -> Mark {
        let size = size.min(SIZES - 1);
        let fill = fill.filter(|_| tool.area());
        Mark { tool, color, fill, width: WIDTHS[size] * scale, text_size: TEXT_SIZES[size] * scale, pts: vec![at], text: String::new(), angle: 0.0 }
    }

    /// The pointer moved on to `at` while drawing.
    pub fn extend(&mut self, at: Pt) {
        match self.tool {
            Tool::Pen | Tool::Marker => {
                let last = *self.pts.last().unwrap_or(&at);
                if (last.0 - at.0).hypot(last.1 - at.1) >= 1.0 {
                    self.pts.push(at);
                }
            }
            Tool::Arrow | Tool::Line | Tool::Rect | Tool::Ellipse => {
                self.pts.truncate(1);
                self.pts.push(at);
            }
            Tool::Text | Tool::Eraser => {}
        }
    }

    /// A slip of the mouse or empty text leaves nothing behind.
    pub fn worth_keeping(&self) -> bool {
        match self.tool {
            Tool::Pen | Tool::Marker => !self.pts.is_empty(),
            Tool::Arrow | Tool::Line | Tool::Rect | Tool::Ellipse => match self.pts[..] {
                [a, b] => (a.0 - b.0).abs().max((a.1 - b.1).abs()) >= 3.0,
                _ => false,
            },
            Tool::Text => !self.text.trim().is_empty(),
            Tool::Eraser => false,
        }
    }

    /// Takes a new colour, fill or size, keeping where it is.
    pub fn restyle(&mut self, color: Rgba, fill: Option<Rgba>, size: usize, scale: f32) {
        let size = size.min(SIZES - 1);
        (self.color, self.width, self.text_size) = (color, WIDTHS[size] * scale, TEXT_SIZES[size] * scale);
        self.fill = fill.filter(|_| self.tool.area());
    }
}

/// What has been drawn, with every earlier state for undo and redo: a move,
/// a resize or a new colour is undone like a new mark.
#[derive(Default)]
pub struct Marks {
    pub done: Vec<Mark>,
    past: Vec<Vec<Mark>>,
    future: Vec<Vec<Mark>>,
}

impl Marks {
    /// Before a change: what is there now can come back.
    pub fn begin(&mut self) {
        self.past.push(self.done.clone());
    }

    /// After a change: nothing to undo if nothing changed; else what was
    /// undone before can't come back.
    pub fn settle(&mut self) {
        if self.past.last() == Some(&self.done) {
            self.past.pop();
        } else {
            self.future.clear();
        }
    }

    /// Where it went, if it was worth keeping.
    pub fn add(&mut self, m: Mark) -> Option<usize> {
        if !m.worth_keeping() {
            return None;
        }
        self.begin();
        self.done.push(m);
        self.settle();
        Some(self.done.len() - 1)
    }

    pub fn undo(&mut self) -> bool {
        let Some(before) = self.past.pop() else { return false };
        self.future.push(std::mem::replace(&mut self.done, before));
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(after) = self.future.pop() else { return false };
        self.past.push(std::mem::replace(&mut self.done, after));
        true
    }

    pub fn can_undo(&self) -> bool {
        !self.past.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.future.is_empty()
    }

    /// The top mark under `at`, of those `pick` allows.
    pub fn at(&self, at: Pt, slack: f32, pick: impl Fn(&Mark) -> bool) -> Option<usize> {
        self.done.iter().rposition(|m| pick(m) && hit(m, at, slack))
    }
}

/// `p` turned by `a` around `c`.
pub fn turn(p: Pt, c: Pt, a: f32) -> Pt {
    let (s, co) = a.sin_cos();
    let (dx, dy) = (p.0 - c.0, p.1 - c.1);
    (c.0 + dx * co - dy * s, c.1 + dx * s + dy * co)
}

/// How far `p` is from the segment `a`–`b`.
fn to_segment(p: Pt, a: Pt, b: Pt) -> f32 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len2 = dx * dx + dy * dy;
    let t = if len2 == 0.0 { 0.0 } else { (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / len2).clamp(0.0, 1.0) };
    (p.0 - a.0 - t * dx).hypot(p.1 - a.1 - t * dy)
}

/// The rectangle between two corners, dragged either way.
pub fn between(a: Pt, b: Pt) -> RectF {
    RectF { x: a.0.min(b.0), y: a.1.min(b.1), w: (a.0 - b.0).abs(), h: (a.1 - b.1).abs() }
}

/// About how much room text takes; for picking it up, not for drawing.
pub fn text_extent(m: &Mark) -> (f32, f32) {
    let lines = m.text.split('\n');
    let longest = lines.clone().map(|l| l.chars().count()).max().unwrap_or(0).max(1);
    (longest as f32 * m.text_size * 0.56, lines.count() as f32 * m.text_size * 1.33)
}

/// Where a mark is before it is turned.
pub fn frame(m: &Mark) -> RectF {
    match (m.tool, &m.pts[..]) {
        (Tool::Text, [a, ..]) => {
            let (w, h) = text_extent(m);
            RectF { x: a.0, y: a.1, w, h }
        }
        (_, [first, rest @ ..]) => rest.iter().fold(between(*first, *first), |r, p| {
            let (x, y) = (r.x.min(p.0), r.y.min(p.1));
            RectF { x, y, w: (r.x + r.w).max(p.0) - x, h: (r.y + r.h).max(p.1) - y }
        }),
        _ => RectF::default(),
    }
}

pub fn middle(m: &Mark) -> Pt {
    let r = frame(m);
    (r.x + r.w / 2.0, r.y + r.h / 2.0)
}

/// Whether `at` is on `m`, give or take `slack`.
pub fn hit(m: &Mark, at: Pt, slack: f32) -> bool {
    let half = m.width / 2.0 + slack;
    match m.tool {
        Tool::Pen | Tool::Marker => {
            let half = if m.tool == Tool::Marker { m.width * MARKER_WIDTH / 2.0 + slack } else { half };
            match &m.pts[..] {
                [one] => (one.0 - at.0).hypot(one.1 - at.1) <= half,
                pts => pts.windows(2).any(|w| to_segment(at, w[0], w[1]) <= half),
            }
        }
        Tool::Arrow | Tool::Line => match m.pts[..] {
            [a, b] => to_segment(at, a, b) <= half,
            _ => false,
        },
        Tool::Rect | Tool::Ellipse => {
            // Anywhere inside: a box is easiest to pick up by its middle.
            let p = turn(at, middle(m), -m.angle);
            let r = frame(m);
            p.0 >= r.x - half && p.0 <= r.x + r.w + half && p.1 >= r.y - half && p.1 <= r.y + r.h + half
        }
        Tool::Text => {
            let r = frame(m);
            at.0 >= r.x - slack && at.0 <= r.x + r.w + slack && at.1 >= r.y - slack && at.1 <= r.y + r.h + slack
        }
        Tool::Eraser => false,
    }
}

/// What can be dragged on a picked-up mark.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Handle {
    /// A corner of a box, counted clockwise from the top left.
    Corner(usize),
    /// An end of a line or arrow.
    End(usize),
    Rotate,
}

/// The corners of a box or ellipse, turned as it is.
pub fn corners(m: &Mark) -> [Pt; 4] {
    let r = frame(m);
    let c = middle(m);
    [(r.x, r.y), (r.x + r.w, r.y), (r.x + r.w, r.y + r.h), (r.x, r.y + r.h)].map(|p| turn(p, c, m.angle))
}

pub fn handles(m: &Mark, scale: f32) -> Vec<(Handle, Pt)> {
    match m.tool {
        Tool::Rect | Tool::Ellipse => {
            let r = frame(m);
            let c = middle(m);
            let top = turn((c.0, r.y - m.width / 2.0 - ROTATE_GAP * scale), c, m.angle);
            corners(m).into_iter().enumerate().map(|(i, p)| (Handle::Corner(i), p)).chain([(Handle::Rotate, top)]).collect()
        }
        Tool::Arrow | Tool::Line => m.pts.iter().enumerate().map(|(i, p)| (Handle::End(i), *p)).collect(),
        _ => Vec::new(),
    }
}

/// Moves the whole mark.
pub fn shift(m: &mut Mark, dx: f32, dy: f32) {
    for p in &mut m.pts {
        (p.0, p.1) = (p.0 + dx, p.1 + dy);
    }
}

/// A box's corner dragged to `at` while the opposite one, `anchor`, stays
/// where it is on the screen: the box keeps its turn.
pub fn stretch(m: &mut Mark, anchor: Pt, at: Pt) {
    let c = ((anchor.0 + at.0) / 2.0, (anchor.1 + at.1) / 2.0);
    // The new corners as they stand before turning, around the new middle.
    let a = turn(anchor, c, -m.angle);
    let b = turn(at, c, -m.angle);
    m.pts = vec![a, b];
}

/// The angle that points the turning handle at `at`; near a quarter turn
/// it snaps to it, so a box is easily put straight again.
pub fn angle_to(m: &Mark, at: Pt) -> f32 {
    let c = middle(m);
    let a = (at.1 - c.1).atan2(at.0 - c.0) + FRAC_PI_2;
    let quarter = (a / FRAC_PI_2).round() * FRAC_PI_2;
    let a = if (a - quarter).abs() < 0.07 { quarter } else { a };
    // Between -π and π.
    (a + PI).rem_euclid(2.0 * PI) - PI
}

/// The arrow's head, `[tip, corner, corner]`, and where its line stops (in
/// the head, so the line's round end doesn't show past the tip).
pub fn arrow_head(from: Pt, to: Pt, width: f32) -> Option<([Pt; 3], Pt)> {
    let (dx, dy) = (to.0 - from.0, to.1 - from.1);
    let len = dx.hypot(dy);
    if len < 1.0 {
        return None;
    }
    let (ux, uy) = (dx / len, dy / len);
    let long = (width * 3.0 + 8.0).min(len);
    let half = long * 0.55;
    let back = (to.0 - ux * long, to.1 - uy * long);
    let head = [to, (back.0 - uy * half, back.1 + ux * half), (back.0 + uy * half, back.1 - ux * half)];
    let stop = (to.0 - ux * long * 0.6, to.1 - uy * long * 0.6);
    Some((head, stop))
}

pub fn text_style(m: &Mark) -> TextStyle {
    TextStyle { size: m.text_size, weight: 600, color: m.color, ellipsis: false, ..TextStyle::default() }
}

/// Draws `m`, its points moved by `-origin`.
pub fn draw(p: &mut Painter, m: &Mark, origin: Pt) {
    let at = |q: Pt| Vector2 { x: q.0 - origin.0, y: q.1 - origin.1 };
    let pts: Vec<Vector2> = m.pts.iter().map(|q| at(*q)).collect();
    match m.tool {
        Tool::Pen | Tool::Marker => {
            let (w, c) = if m.tool == Tool::Marker { (m.width * MARKER_WIDTH, Rgba(m.color.0, m.color.1, m.color.2, MARKER_ALPHA)) } else { (m.width, m.color) };
            match pts[..] {
                [] => {}
                [one] => p.circle(one.x, one.y, w / 2.0, c),
                _ => p.stroke(&pts, w, c),
            }
        }
        Tool::Arrow => {
            let [a, b] = m.pts[..] else { return };
            let Some((head, stop)) = arrow_head(a, b, m.width) else { return };
            p.stroke(&[at(a), at(stop)], m.width, m.color);
            p.fill_polygon(&head.map(at), m.color);
        }
        Tool::Line => {
            if pts.len() == 2 {
                p.stroke(&pts, m.width, m.color);
            }
        }
        Tool::Rect | Tool::Ellipse => {
            let f = frame(m);
            let r = RectF { x: f.x - origin.0, y: f.y - origin.1, ..f };
            let c = middle(m);
            let old = p.push_rotation(m.angle, at(c));
            let w = m.width;
            if m.tool == Tool::Rect {
                if let Some(fill) = m.fill {
                    p.round_rect(r, w / 2.0, fill);
                }
                // Centred on the line dragged, like the ellipse.
                let h = w / 2.0;
                p.round_rect_stroke(RectF { x: r.x - h, y: r.y - h, w: r.w + w, h: r.h + w }, w, w, m.color);
            } else {
                if let Some(fill) = m.fill {
                    p.ellipse_fill(r, fill);
                }
                p.ellipse_stroke(r, w, m.color);
            }
            p.set_transform(old);
        }
        Tool::Text => {
            let Some(&start) = pts.first() else { return };
            if let Some(l) = p.lines(&m.text, TEXT_ROOM, &text_style(m)) {
                p.draw_lines(&l, start.x, start.y, m.color);
            }
        }
        Tool::Eraser => {}
    }
}

/// The frame and handles of a picked-up mark.
pub fn draw_chosen(p: &mut Painter, m: &Mark, scale: f32) {
    let line = Rgba(0xFF, 0xFF, 0xFF, 0xC0);
    let v = |q: Pt| Vector2 { x: q.0, y: q.1 };
    match m.tool {
        Tool::Rect | Tool::Ellipse | Tool::Text => {
            let out = m.width / 2.0 + 3.0 * scale;
            let f = frame(m);
            let c = middle(m);
            let r = [(f.x - out, f.y - out), (f.x + f.w + out, f.y - out), (f.x + f.w + out, f.y + f.h + out), (f.x - out, f.y + f.h + out)].map(|q| v(turn(q, c, m.angle)));
            p.stroke(&[r[0], r[1], r[2], r[3], r[0]], scale.max(1.0), line);
        }
        _ => {}
    }
    for (h, q) in handles(m, scale) {
        if h == Handle::Rotate {
            p.circle(q.0, q.1, 10.0 * scale, Rgba(0x1C, 0x1C, 0x1E, 0xF0));
            p.icon('\u{E7AD}', RectF { x: q.0 - 10.0 * scale, y: q.1 - 10.0 * scale, w: 20.0 * scale, h: 20.0 * scale }, 12.0 * scale, Rgba(0xFF, 0xFF, 0xFF, 0xFF));
        } else {
            p.circle(q.0, q.1, 5.5 * scale, Rgba(0x1C, 0x1C, 0x1E, 0xFF));
            p.circle(q.0, q.1, 4.0 * scale, Rgba(0xFF, 0xFF, 0xFF, 0xFF));
        }
    }
}

/// The picture `shot` with `marks` drawn on it; `origin` is where the
/// picture's top-left corner is in the marks' space.
pub fn burn(dev: &RenderDevice, cache: &TextCache, theme: &Theme, shot: &Shot, marks: &[Mark], origin: Pt) -> Result<Shot> {
    burn_with(&dev.d2d, &dev.dwrite, cache, theme, shot, marks, origin)
}

fn burn_with(d2d: &ID2D1Device, dwrite: &IDWriteFactory, cache: &TextCache, theme: &Theme, shot: &Shot, marks: &[Mark], origin: Pt) -> Result<Shot> {
    let (w, h) = (shot.at.width() as u32, shot.at.height() as u32);
    let px = painter::offscreen(d2d, dwrite, cache, theme, (w, h), |p| {
        if let Some(bmp) = p.bitmap_from(w, h, &shot.px) {
            p.scaled_image(&bmp, RectF { x: 0.0, y: 0.0, w: w as f32, h: h as f32 });
        }
        for m in marks {
            draw(p, m, origin);
        }
    })?;
    Ok(Shot { at: shot.at, px })
}

#[cfg(test)]
mod tests {
    use super::*;

    const RED: Rgba = COLOURS[0];

    fn shape(tool: Tool, a: Pt, b: Pt) -> Mark {
        let mut m = Mark::new(tool, RED, None, 1, 1.0, a);
        m.extend(b);
        m
    }

    fn near(a: Pt, b: Pt) -> bool {
        (a.0 - b.0).abs() < 0.01 && (a.1 - b.1).abs() < 0.01
    }

    #[test]
    fn a_click_with_a_shape_leaves_nothing_but_a_pen_leaves_a_dot() {
        let mut box_ = Mark::new(Tool::Rect, RED, None, 1, 1.0, (10.0, 10.0));
        box_.extend((11.0, 11.0));
        assert!(!box_.worth_keeping());
        box_.extend((40.0, 12.0));
        assert!(box_.worth_keeping());
        assert_eq!(box_.pts.len(), 2, "a shape keeps only its two ends");
        assert!(Mark::new(Tool::Pen, RED, None, 1, 1.0, (5.0, 5.0)).worth_keeping());
        let mut text = Mark::new(Tool::Text, RED, None, 1, 1.0, (5.0, 5.0));
        text.text = "  ".into();
        assert!(!text.worth_keeping());
    }

    #[test]
    fn undone_marks_come_back_until_something_new_is_drawn() {
        let mut marks = Marks::default();
        let dot = |x| Mark::new(Tool::Pen, RED, None, 0, 1.0, (x, 0.0));
        marks.add(dot(1.0));
        marks.add(dot(2.0));
        assert!(marks.undo() && marks.can_redo());
        assert!(marks.redo() && !marks.can_redo());
        assert_eq!(marks.done.len(), 2);
        marks.undo();
        marks.add(dot(3.0));
        assert!(!marks.can_redo(), "a new mark forgets what was undone");
        assert!(marks.undo() && marks.undo() && !marks.undo());
    }

    #[test]
    fn a_move_is_undone_like_a_mark_and_a_click_that_moved_nothing_is_not() {
        let mut marks = Marks::default();
        marks.add(shape(Tool::Rect, (0.0, 0.0), (20.0, 10.0)));
        marks.begin();
        marks.settle();
        assert!(marks.undo() && marks.done.is_empty(), "only the drawing was there to undo");
        marks.redo();
        marks.begin();
        shift(&mut marks.done[0], 5.0, 5.0);
        marks.settle();
        assert!(marks.undo());
        assert_eq!(marks.done[0].pts[0], (0.0, 0.0));
    }

    #[test]
    fn marks_are_picked_up_where_they_are_drawn() {
        let line = shape(Tool::Line, (0.0, 0.0), (100.0, 0.0));
        assert!(hit(&line, (50.0, 3.0), 2.0) && !hit(&line, (50.0, 20.0), 2.0) && !hit(&line, (120.0, 0.0), 2.0));
        let box_ = shape(Tool::Rect, (10.0, 10.0), (50.0, 30.0));
        assert!(hit(&box_, (30.0, 20.0), 0.0), "inside a box");
        assert!(!hit(&box_, (70.0, 20.0), 2.0));
        let mut marks = Marks::default();
        marks.add(box_.clone());
        marks.add(shape(Tool::Ellipse, (20.0, 15.0), (40.0, 25.0)));
        assert_eq!(marks.at((30.0, 20.0), 2.0, |_| true), Some(1), "the top one");
        assert_eq!(marks.at((12.0, 12.0), 2.0, |_| true), Some(0));
    }

    #[test]
    fn a_turned_box_is_picked_up_where_it_shows() {
        let mut long = shape(Tool::Rect, (0.0, 45.0), (100.0, 55.0));
        assert!(!hit(&long, (50.0, 10.0), 1.0));
        long.angle = FRAC_PI_2;
        assert!(hit(&long, (50.0, 10.0), 1.0), "standing up now");
        assert!(!hit(&long, (5.0, 50.0), 1.0));
    }

    #[test]
    fn a_corner_drag_keeps_the_opposite_corner_and_the_turn() {
        let mut m = shape(Tool::Rect, (0.0, 0.0), (40.0, 20.0));
        m.angle = 0.5;
        let before = corners(&m);
        let anchor = before[0];
        stretch(&mut m, anchor, (before[2].0 + 10.0, before[2].1 + 10.0));
        let after = corners(&m);
        assert!(after.iter().any(|c| near(*c, anchor)), "the far corner stayed: {after:?}");
        assert!(after.iter().any(|c| near(*c, (before[2].0 + 10.0, before[2].1 + 10.0))));
        assert_eq!(m.angle, 0.5);
    }

    #[test]
    fn the_turning_handle_snaps_straight() {
        let m = shape(Tool::Rect, (0.0, 0.0), (40.0, 40.0));
        assert_eq!(angle_to(&m, (20.0, -50.0)), 0.0, "straight above");
        assert!((angle_to(&m, (90.0, 20.0)) - FRAC_PI_2).abs() < 0.001, "to the right: a quarter turn");
        assert!((angle_to(&m, (90.0, -10.0)) - FRAC_PI_2).abs() > 0.1, "in between stays in between");
        let hs = handles(&m, 1.0);
        assert_eq!(hs.len(), 5);
        assert!(hs.iter().any(|(h, p)| *h == Handle::Rotate && p.1 < 0.0));
        assert_eq!(handles(&shape(Tool::Arrow, (0.0, 0.0), (9.0, 9.0)), 1.0).len(), 2);
        assert!(handles(&Mark::new(Tool::Pen, RED, None, 0, 1.0, (0.0, 0.0)), 1.0).is_empty());
    }

    #[test]
    fn only_boxes_and_ellipses_are_filled() {
        let fill = Some(COLOURS[2]);
        assert_eq!(Mark::new(Tool::Rect, RED, fill, 0, 1.0, (0.0, 0.0)).fill, fill);
        assert_eq!(Mark::new(Tool::Arrow, RED, fill, 0, 1.0, (0.0, 0.0)).fill, None);
        let mut line = Mark::new(Tool::Line, RED, None, 0, 1.0, (0.0, 0.0));
        line.restyle(RED, fill, 2, 1.0);
        assert_eq!(line.fill, None);
    }

    #[test]
    fn the_arrow_head_points_where_the_drag_ended() {
        let (head, stop) = arrow_head((0.0, 0.0), (100.0, 0.0), 4.0).unwrap();
        assert_eq!(head[0], (100.0, 0.0));
        assert!(head[1].0 < 100.0 && head[2].0 < 100.0);
        assert!((head[1].1 + head[2].1).abs() < 0.001, "both corners lie the same way off the line");
        assert!(stop.0 < 100.0 && stop.0 > head[1].0, "the line ends inside the head");
        // A short arrow is all head, and none at all for a click.
        let (short, _) = arrow_head((0.0, 0.0), (5.0, 0.0), 4.0).unwrap();
        assert_eq!(short[1].0, 0.0);
        assert!(arrow_head((3.0, 3.0), (3.0, 3.0), 4.0).is_none());
    }

    #[test]
    fn sizes_grow_with_the_screens_scale() {
        let small = Mark::new(Tool::Pen, RED, None, 0, 1.0, (0.0, 0.0));
        let big = Mark::new(Tool::Pen, RED, None, 0, 2.0, (0.0, 0.0));
        assert_eq!(big.width, small.width * 2.0);
        assert_eq!(Mark::new(Tool::Text, RED, None, 9, 1.0, (0.0, 0.0)).text_size, TEXT_SIZES[2]);
    }

    #[test]
    fn marks_end_up_in_the_kept_picture() {
        let dev = painter::shot::device();
        let shot = Shot { at: crate::layout::RectI { left: 100, top: 50, right: 140, bottom: 70 }, px: vec![0xFF; 40 * 20 * 4] };
        let mut line = Mark::new(Tool::Pen, Rgba(0, 0, 0xFF, 0xFF), None, 2, 1.0, (100.0, 60.0));
        line.extend((140.0, 60.0));
        let dwrite = unsafe { windows::Win32::Graphics::DirectWrite::DWriteCreateFactory(windows::Win32::Graphics::DirectWrite::DWRITE_FACTORY_TYPE_SHARED) }.unwrap();
        let kept = burn_with(&dev, &dwrite, &TextCache::default(), &Theme::default(), &shot, &[line], (100.0, 50.0)).unwrap();
        assert_eq!(kept.at, shot.at);
        let px = kept.px;
        let at = |x: usize, y: usize| &px[(y * 40 + x) * 4..][..3];
        assert_eq!(at(20, 10), &[0xFF, 0, 0], "blue across the middle");
        assert_eq!(at(20, 1), &[0xFF, 0xFF, 0xFF], "white above it");
    }
}
