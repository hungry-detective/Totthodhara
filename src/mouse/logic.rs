//! The mouse tools' decisions, kept apart from Windows so they can be
//! tested: Ctrl pressed twice, where the pointer wraps to, how the
//! spotlight shrinks and where the crosshairs' lines go.

use crate::layout::RectI;

/// Two taps of Ctrl alone, close together.
#[derive(Default, Debug)]
pub struct Taps {
    /// When the first tap was let go (ms).
    first: Option<u64>,
    /// Ctrl is down, and nothing else was pressed since.
    alone: bool,
    held: bool,
}

/// Taps further apart than this are two single ones (ms).
pub const TAP_GAP: u64 = 450;

impl Taps {
    /// The key now down was held for something else: no tap.
    pub fn spoil(&mut self) {
        self.alone = false;
        self.first = None;
    }

    /// A key went down or up; true on the second tap.
    pub fn key(&mut self, ctrl: bool, down: bool, now: u64) -> bool {
        if !ctrl {
            if down {
                self.alone = false;
                self.first = None;
            }
            return false;
        }
        if down {
            // Held down, Windows repeats the key: that is still one tap.
            if !self.held {
                self.held = true;
                self.alone = true;
            }
            return false;
        }
        let tapped = self.held && self.alone;
        self.held = false;
        if !tapped {
            self.first = None;
            return false;
        }
        match self.first {
            Some(t) if now.saturating_sub(t) <= TAP_GAP => {
                self.first = None;
                true
            }
            _ => {
                self.first = Some(now);
                false
            }
        }
    }
}

/// Which edges the pointer goes through.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Wrap {
    pub sides: bool,
    pub ends: bool,
}

/// Where the pointer goes when it reaches the outer edge of the screens,
/// coming from `prev`; None when it stays.
pub fn wrapped(pt: (i32, i32), prev: (i32, i32), screens: &[RectI], way: Wrap) -> Option<(i32, i32)> {
    let (x, y) = pt;
    if way.sides {
        // The screens this row of pixels crosses.
        let row = screens.iter().filter(|s| y >= s.top && y < s.bottom);
        let (left, right) = row.fold((i32::MAX, i32::MIN), |(l, r), s| (l.min(s.left), r.max(s.right)));
        if left < right {
            if x <= left && prev.0 > x {
                return Some((right - 2, y));
            }
            if x >= right - 1 && prev.0 < x {
                return Some((left + 1, y));
            }
        }
    }
    if way.ends {
        let column = screens.iter().filter(|s| x >= s.left && x < s.right);
        let (top, bottom) = column.fold((i32::MAX, i32::MIN), |(t, b), s| (t.min(s.top), b.max(s.bottom)));
        if top < bottom {
            if y <= top && prev.1 > y {
                return Some((x, bottom - 2));
            }
            if y >= bottom - 1 && prev.1 < y {
                return Some((x, top + 1));
            }
        }
    }
    None
}

/// How long the spotlight takes to close in, and how long it stays while
/// the pointer is still (ms).
pub const SPOT_IN: u64 = 380;
pub const SPOT_STILL: u64 = 1600;
pub const SPOT_OUT: u64 = 180;

/// The spotlight's radius and the shade's opacity `t` ms after it began;
/// `small` is the radius it ends at.
pub fn spot_at(t: u64, small: f32) -> (f32, u8) {
    let k = (t as f32 / SPOT_IN as f32).min(1.0);
    let ease = 1.0 - (1.0 - k).powi(3);
    let big = small * 8.0;
    let r = big + (small - big) * ease;
    let shade = (170.0 * (t as f32 / 200.0).min(1.0)) as u8;
    (r, shade)
}

/// The four lines of the crosshairs on `screen`: left, right, up, down;
/// each leaves `gap` free around the pointer and is `t` thick.
pub fn cross_lines(pt: (i32, i32), screen: RectI, gap: i32, t: i32) -> [RectI; 4] {
    let (x, y) = pt;
    let half = t / 2;
    let line = |left: i32, top: i32, right: i32, bottom: i32| RectI { left, top, right: right.max(left), bottom: bottom.max(top) };
    [
        line(screen.left, y - half, x - gap, y - half + t),
        line(x + gap, y - half, screen.right, y - half + t),
        line(x - half, screen.top, x - half + t, y - gap),
        line(x - half, y + gap, x - half + t, screen.bottom),
    ]
}

/// The picture of all screens in Mouse Jump: as big as fits in 60% of
/// `area`, keeping the screens' shape, centred.
pub fn jump_rect(all: RectI, area: RectI) -> RectI {
    let (aw, ah) = ((area.right - area.left) as f32, (area.bottom - area.top) as f32);
    let (w, h) = (((all.right - all.left) as f32).max(1.0), ((all.bottom - all.top) as f32).max(1.0));
    let s = (aw * 0.6 / w).min(ah * 0.6 / h);
    let (pw, ph) = ((w * s).round() as i32, (h * s).round() as i32);
    let left = area.left + (area.right - area.left - pw) / 2;
    let top = area.top + (area.bottom - area.top - ph) / 2;
    RectI { left, top, right: left + pw, bottom: top + ph }
}

/// The point on the screens that `at` in the picture `pic` stands for.
pub fn jump_target(at: (i32, i32), pic: RectI, all: RectI) -> (i32, i32) {
    let fx = (at.0 - pic.left) as f32 / (pic.right - pic.left).max(1) as f32;
    let fy = (at.1 - pic.top) as f32 / (pic.bottom - pic.top).max(1) as f32;
    let x = all.left + (fx.clamp(0.0, 1.0) * (all.right - all.left - 1) as f32).round() as i32;
    let y = all.top + (fy.clamp(0.0, 1.0) * (all.bottom - all.top - 1) as f32).round() as i32;
    (x, y)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(left: i32, top: i32, right: i32, bottom: i32) -> RectI {
        RectI { left, top, right, bottom }
    }

    #[test]
    fn ctrl_pressed_twice_alone_finds_the_pointer() {
        let mut t = Taps::default();
        assert!(!t.key(true, true, 0));
        assert!(!t.key(true, false, 80));
        assert!(!t.key(true, true, 200));
        assert!(!t.key(true, true, 230), "a repeat while held is the same tap");
        assert!(t.key(true, false, 300));
        // A third tap starts again.
        assert!(!t.key(true, true, 400));
        assert!(!t.key(true, false, 450));
    }

    #[test]
    fn ctrl_with_another_key_or_taps_far_apart_do_nothing() {
        let mut t = Taps::default();
        t.key(true, true, 0);
        t.key(true, false, 50);
        t.key(true, true, 100);
        t.key(false, true, 120); // Ctrl+C
        assert!(!t.key(true, false, 150));
        let mut t = Taps::default();
        t.key(true, true, 0);
        t.key(true, false, 50);
        t.key(true, true, 900);
        assert!(!t.key(true, false, 950));
    }

    #[test]
    fn the_pointer_wraps_from_one_side_to_the_other() {
        let screens = [r(0, 0, 1366, 768)];
        let sides = Wrap { sides: true, ends: false };
        assert_eq!(wrapped((0, 300), (5, 300), &screens, sides), Some((1364, 300)));
        assert_eq!(wrapped((1365, 300), (1360, 300), &screens, sides), Some((1, 300)));
        // Moving along the edge, or away from it, it stays.
        assert_eq!(wrapped((0, 300), (0, 290), &screens, sides), None);
        assert_eq!(wrapped((1364, 300), (1365, 300), &screens, sides), None);
        // Top and bottom only when asked for: the island lives up there.
        assert_eq!(wrapped((300, 0), (300, 5), &screens, sides), None);
        assert_eq!(wrapped((300, 0), (300, 5), &screens, Wrap { sides: false, ends: true }), Some((300, 766)));
    }

    #[test]
    fn with_two_screens_it_wraps_around_both() {
        let screens = [r(0, 0, 1920, 1080), r(1920, 200, 3200, 1000)];
        let sides = Wrap { sides: true, ends: false };
        assert_eq!(wrapped((0, 500), (4, 500), &screens, sides), Some((3198, 500)));
        // Where only the first screen is, its own right edge is the end.
        assert_eq!(wrapped((0, 100), (4, 100), &screens, sides), Some((1918, 100)));
        // Between the screens is no edge.
        assert_eq!(wrapped((1919, 500), (1915, 500), &screens, sides), None);
    }

    #[test]
    fn the_spotlight_closes_in_then_stays() {
        let (r0, a0) = spot_at(0, 90.0);
        let (r1, a1) = spot_at(SPOT_IN, 90.0);
        assert!(r0 > 600.0 && a0 == 0);
        assert_eq!((r1, a1), (90.0, 170));
        assert_eq!(spot_at(SPOT_IN * 5, 90.0).0, 90.0);
    }

    #[test]
    fn crosshairs_leave_room_around_the_pointer() {
        let [l, rr, u, d] = cross_lines((500, 400), r(0, 0, 1366, 768), 20, 4);
        assert_eq!((l.left, l.right, l.top, l.bottom), (0, 480, 398, 402));
        assert_eq!((rr.left, rr.right), (520, 1366));
        assert_eq!((u.top, u.bottom, u.left, u.right), (0, 380, 498, 502));
        assert_eq!((d.top, d.bottom), (420, 768));
        // At the very edge a line has no length rather than a negative one.
        let [l, ..] = cross_lines((5, 400), r(0, 0, 1366, 768), 20, 4);
        assert_eq!(l.right, l.left);
    }

    #[test]
    fn mouse_jump_maps_the_picture_back_to_the_screens() {
        let all = r(0, 0, 3840, 1080);
        let pic = jump_rect(all, r(0, 0, 1920, 1040));
        assert_eq!(pic.right - pic.left, 1152);
        assert_eq!(pic.bottom - pic.top, 324);
        assert_eq!(jump_target((pic.left, pic.top), pic, all), (0, 0));
        let mid = ((pic.left + pic.right) / 2, (pic.top + pic.bottom) / 2);
        let (x, y) = jump_target(mid, pic, all);
        assert!((x - 1920).abs() <= 2 && (y - 540).abs() <= 2);
    }
}
