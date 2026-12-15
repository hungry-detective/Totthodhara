//! A click-through window drawn from a picture with alpha per pixel, so round
//! things get soft edges. A window region can only cut whole pixels, which
//! made the spotlight's circle and the click marks look like pixel art.

use std::ffi::c_void;

use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, POINT, RECT, SIZE};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject,
    GdiFlush, HBITMAP, HDC, HGDIOBJ, SelectObject,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;

use super::LAYER;

pub struct Canvas {
    pub hwnd: HWND,
    dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u32,
    pub w: i32,
    pub h: i32,
    pos: (i32, i32),
}

impl Canvas {
    /// A window at `(x, y)` of `w` by `h`, all clear, not shown yet.
    pub fn new((x, y, w, h): (i32, i32, i32, i32)) -> Option<Canvas> {
        let (w, h) = (w.max(1), h.max(1));
        let ex = WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
        unsafe {
            let inst: HINSTANCE = GetModuleHandleW(None).ok()?.into();
            let dc = CreateCompatibleDC(None);
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h, // top-down
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut c_void = std::ptr::null_mut();
            let Ok(bmp) = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0) else {
                let _ = DeleteDC(dc);
                return None;
            };
            if bits.is_null() {
                let _ = DeleteObject(bmp.into());
                let _ = DeleteDC(dc);
                return None;
            }
            let old = SelectObject(dc, bmp.into());
            let Ok(hwnd) = CreateWindowExW(ex, LAYER, windows::core::w!(""), WS_POPUP, x, y, w, h, None, None, Some(inst), None) else {
                SelectObject(dc, old);
                let _ = DeleteObject(bmp.into());
                let _ = DeleteDC(dc);
                return None;
            };
            Some(Canvas { hwnd, dc, bmp, old, bits: bits.cast(), w, h, pos: (x, y) })
        }
    }

    /// The picture: premultiplied BGRA, a row after another.
    pub fn pixels(&mut self) -> &mut [u32] {
        // The DIB lives as long as `self` and nobody else writes to it.
        unsafe { std::slice::from_raw_parts_mut(self.bits, (self.w * self.h) as usize) }
    }

    /// Shows what changed inside `dirty` (all when `None`), the whole picture
    /// faded by `alpha`.
    pub fn show(&mut self, dirty: Option<RECT>, alpha: u8) {
        let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: alpha, AlphaFormat: AC_SRC_ALPHA as u8 };
        let dst = POINT { x: self.pos.0, y: self.pos.1 };
        let size = SIZE { cx: self.w, cy: self.h };
        let src = POINT { x: 0, y: 0 };
        let all = RECT { left: 0, top: 0, right: self.w, bottom: self.h };
        let dirty = dirty.unwrap_or(all);
        let info = UPDATELAYEREDWINDOWINFO {
            cbSize: size_of::<UPDATELAYEREDWINDOWINFO>() as u32,
            hdcDst: HDC::default(),
            pptDst: &dst,
            psize: &size,
            hdcSrc: self.dc,
            pptSrc: &src,
            crKey: COLORREF(0),
            pblend: &blend,
            dwFlags: ULW_ALPHA,
            prcDirty: &dirty,
        };
        unsafe {
            let _ = GdiFlush();
            let _ = UpdateLayeredWindowIndirect(self.hwnd, &info);
        }
    }

    /// Moves the window without drawing again.
    pub fn move_to(&mut self, x: i32, y: i32) {
        self.pos = (x, y);
        unsafe {
            let _ = SetWindowPos(self.hwnd, Some(HWND_TOPMOST), x, y, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE);
        }
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.hwnd);
            SelectObject(self.dc, self.old);
            let _ = DeleteObject(self.bmp.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

/// How much of a pixel whose centre is `d` from a circle's centre lies
/// outside a circle of radius `r`: 0 inside, 1 outside, soft over one pixel.
pub fn outside(d: f32, r: f32) -> f32 {
    (d - r + 0.5).clamp(0.0, 1.0)
}

/// Paints black shade with a soft round hole at (`cx`, `cy`), radius `r`,
/// over the part of a `w`-wide picture inside `dirty`.
pub fn paint_hole(px: &mut [u32], w: i32, dirty: RECT, (cx, cy): (f32, f32), r: f32) {
    for y in dirty.top..dirty.bottom {
        let dy = y as f32 + 0.5 - cy;
        let row = (y * w) as usize;
        for x in dirty.left..dirty.right {
            let dx = x as f32 + 0.5 - cx;
            let a = (outside((dx * dx + dy * dy).sqrt(), r) * 255.0).round() as u32;
            px[row + x as usize] = a << 24;
        }
    }
}

/// How far a point is from the segment `a`-`b`.
fn to_segment(p: (f32, f32), a: (f32, f32), b: (f32, f32)) -> f32 {
    let (vx, vy) = (b.0 - a.0, b.1 - a.1);
    let len2 = vx * vx + vy * vy;
    let t = if len2 > 0.0 { (((p.0 - a.0) * vx + (p.1 - a.1) * vy) / len2).clamp(0.0, 1.0) } else { 0.0 };
    let (dx, dy) = (p.0 - a.0 - t * vx, p.1 - a.1 - t * vy);
    (dx * dx + dy * dy).sqrt()
}

/// How much of a pixel `d` from a line's middle a line of `width` covers.
fn on_line(d: f32, width: f32) -> f32 {
    (width / 2.0 - d + 0.5).clamp(0.0, 1.0)
}

/// The rays of a click at `k` (0 to 1 of the burst), each from where to where
/// out from the middle (DIP), and how strong.
pub fn rays_at(k: f32) -> (f32, f32, f32) {
    let ease = 1.0 - (1.0 - k).powi(3);
    let inner = 9.0 + 13.0 * ease;
    let outer = inner + 9.0 * (1.0 - k).max(0.25);
    (inner, outer, 1.0 - k * k)
}

/// How a click is marked.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ClickStyle {
    /// One ring going out.
    #[default]
    Ripple,
    /// Short rays springing out.
    Sparkle,
    /// Rays and a ring together.
    Burst,
    /// Three rings, one after another.
    Waves,
    /// A soft dot that grows a little and fades.
    Dot,
}

fn ease_out(k: f32) -> f32 {
    1.0 - (1.0 - k.clamp(0.0, 1.0)).powi(3)
}

/// A ring going out from 6 to 28 DIP: its radius and strength at `k`.
fn ring_at(k: f32) -> (f32, f32) {
    (6.0 + 22.0 * ease_out(k), 1.0 - k.clamp(0.0, 1.0))
}

/// A click's mark in `style` at `k` (0 to 1 of its time), in the middle of
/// a `size` square, fading as it goes.
pub fn paint_click(px: &mut [u32], size: i32, k: f32, colour: u32, scale: f32, style: ClickStyle) {
    let c = size as f32 / 2.0;
    let (inner, outer, fade) = rays_at(k);
    let (inner, outer) = (inner * scale, outer * scale);
    let width = 2.6 * scale;
    let rays: Vec<((f32, f32), (f32, f32))> = if matches!(style, ClickStyle::Sparkle | ClickStyle::Burst) {
        (0..8)
            .map(|i| {
                let a = i as f32 * std::f32::consts::FRAC_PI_4 + std::f32::consts::FRAC_PI_8;
                let (s, co) = a.sin_cos();
                ((c + co * inner, c + s * inner), (c + co * outer, c + s * outer))
            })
            .collect()
    } else {
        Vec::new()
    };
    // Rings: (radius, strength, thickness), all in px.
    let rings: Vec<(f32, f32, f32)> = match style {
        ClickStyle::Ripple => {
            let (r, a) = ring_at(k);
            vec![(r * scale, a, 2.4 * scale)]
        }
        ClickStyle::Burst => {
            let (r, a) = ring_at(k);
            vec![(r * scale, a * 0.45, 1.3 * scale)]
        }
        ClickStyle::Waves => (0..3)
            .filter_map(|i| {
                let t = (k - i as f32 * 0.18) / 0.64;
                (0.0..1.0).contains(&t).then(|| {
                    let (r, a) = ring_at(t);
                    (r * scale, a * 0.9, 2.0 * scale)
                })
            })
            .collect(),
        _ => Vec::new(),
    };
    let dot = (style == ClickStyle::Dot).then(|| ((10.0 + 6.0 * ease_out(k)) * scale, (1.0 - k) * 0.75));
    let (cr, cg, cb) = ((colour >> 16) & 0xFF, (colour >> 8) & 0xFF, colour & 0xFF);
    for y in 0..size {
        for x in 0..size {
            let p = (x as f32 + 0.5, y as f32 + 0.5);
            let d = ((p.0 - c).powi(2) + (p.1 - c).powi(2)).sqrt();
            let mut a: f32 = 0.0;
            for (r, s, t) in &rings {
                a = a.max(on_line((d - r).abs(), *t) * s);
            }
            if let Some((r, s)) = dot {
                a = a.max((1.0 - outside(d, r)) * s);
            }
            if !rays.is_empty() && d >= inner - width && d <= outer + width {
                for (s, e) in &rays {
                    a = a.max(on_line(to_segment(p, *s, *e), width) * fade);
                }
            }
            let k8 = |v: u32| (v as f32 * a).round() as u32;
            px[(y * size + x) as usize] = (((a * 255.0).round() as u32) << 24) | (k8(cr) << 16) | (k8(cg) << 8) | k8(cb);
        }
    }
}

/// The square around a circle, one pixel more on each side, inside `w` by `h`.
pub fn around((cx, cy): (f32, f32), r: f32, w: i32, h: i32) -> RECT {
    RECT {
        left: ((cx - r).floor() as i32 - 1).clamp(0, w),
        top: ((cy - r).floor() as i32 - 1).clamp(0, h),
        right: ((cx + r).ceil() as i32 + 1).clamp(0, w),
        bottom: ((cy + r).ceil() as i32 + 1).clamp(0, h),
    }
}

pub fn union(a: RECT, b: RECT) -> RECT {
    RECT { left: a.left.min(b.left), top: a.top.min(b.top), right: a.right.max(b.right), bottom: a.bottom.max(b.bottom) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_circles_edge_is_soft_over_one_pixel() {
        assert_eq!(outside(10.0, 50.0), 0.0);
        assert_eq!(outside(80.0, 50.0), 1.0);
        assert_eq!(outside(50.0, 50.0), 0.5);
    }

    #[test]
    fn the_hole_is_clear_in_the_middle_and_shaded_outside() {
        let (w, h) = (40, 40);
        let mut px = vec![0u32; (w * h) as usize];
        paint_hole(&mut px, w, RECT { left: 0, top: 0, right: w, bottom: h }, (20.0, 20.0), 10.0);
        assert_eq!(px[(20 * w + 20) as usize] >> 24, 0);
        assert_eq!(px[0] >> 24, 255);
        // Somewhere along the edge a pixel is neither.
        let soft = (0..w).map(|x| px[(20 * w + x) as usize] >> 24).filter(|a| *a > 0 && *a < 255).count();
        assert!(soft >= 1, "no soft edge");
    }

    #[test]
    fn a_burst_has_rays_but_leaves_the_tip_and_corners_clear() {
        let size = 64;
        let mut px = vec![0u32; (size * size) as usize];
        paint_click(&mut px, size, 0.3, 0xFF_D2_00, 1.0, ClickStyle::Burst);
        assert_eq!(px[(32 * size + 32) as usize] >> 24, 0, "the pointer's tip stays clear");
        assert_eq!(px[0], 0, "corners clear");
        assert!(px.iter().any(|p| p >> 24 > 200), "some ray is strong");
        // Premultiplied: no colour brighter than its alpha.
        assert!(px.iter().all(|p| ((p >> 16) & 0xFF) <= p >> 24));
    }

    /// Frames of a burst side by side, as raw BGRA, into `NP_SHOTS`.
    #[test]
    #[ignore = "a picture to look at"]
    fn picture_click_burst() {
        let (size, n) = (128, 6);
        let styles = [ClickStyle::Ripple, ClickStyle::Sparkle, ClickStyle::Burst, ClickStyle::Waves, ClickStyle::Dot];
        let rows = styles.len() as i32;
        let mut strip = vec![0u32; (size * size * n * rows) as usize];
        for (row, style) in styles.iter().enumerate() {
            for f in 0..n {
                let mut px = vec![0u32; (size * size) as usize];
                paint_click(&mut px, size, f as f32 / n as f32, 0xFF_D2_00, 2.0, *style);
                for y in 0..size {
                    for x in 0..size {
                        strip[((row as i32 * size + y) * size * n + f * size + x) as usize] = px[(y * size + x) as usize];
                    }
                }
            }
        }
        let dir = std::env::var("NP_SHOTS").expect("NP_SHOTS");
        let bytes: Vec<u8> = strip.iter().flat_map(|p| p.to_le_bytes()).collect();
        std::fs::write(format!("{dir}/burst-{}x{}.raw", size * n, size * rows), bytes).unwrap();
    }

    #[test]
    fn rays_move_out_and_fade() {
        let (i0, _, f0) = rays_at(0.0);
        let (i1, _, f1) = rays_at(0.9);
        assert!(i1 > i0 && f1 < f0);
        assert_eq!(rays_at(1.0).2, 0.0);
    }

    #[test]
    fn the_square_around_a_circle_stays_on_the_picture() {
        let r = around((5.0, 5.0), 20.0, 100, 50);
        assert_eq!((r.left, r.top), (0, 0));
        assert_eq!((r.right, r.bottom), (26, 26));
    }
}
