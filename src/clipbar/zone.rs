//! The drop zone: while something is dragged, a glass place to drop it
//! shows above the shelf bar, as in Drop Shelf. It comes when the drag
//! touches the bar, or when the mouse is shaken with the button held; what
//! is dropped becomes a card on the shelf (its paths only: files stay where
//! they are). It goes once the drag has left it and the button is up.

use std::sync::Once;

use windows::Foundation::Numerics::Vector2;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_USE_HOSTBACKDROPBRUSH, DwmSetWindowAttribute};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Ole::RevokeDragDrop;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, HWND_TOPMOST, MA_NOACTIVATE, RegisterClassExW, SWP_NOACTIVATE, SWP_SHOWWINDOW, SetWindowPos,
    WM_MOUSEACTIVATE, WNDCLASSEXW, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{BOOL, PCWSTR, Result, w};

use crate::config::{Rgba, Theme};
use crate::events::EventSender;
use crate::layout::{RectF, RectI};
use crate::render::device::RenderDevice;
use crate::render::island::IslandVisual;
use crate::ui::painter::{TextCache, TextStyle, draw_on};

const CLASS: PCWSTR = w!("TotthodharaDropZone");

/// Sizes (DIP).
const W: f32 = 300.0;
const H: f32 = 132.0;
const RADIUS: f32 = 16.0;
/// Between the zone and the bar, or the pointer.
const GAP: f32 = 12.0;

/// Shaking: at least this many turns, each this far (px at 100 %), within
/// this long (ms).
const SHAKE_TURNS: usize = 3;
const SHAKE_LEG: f32 = 28.0;
const SHAKE_MS: u64 = 1200;

/// The mouse's sideways path while its button is held, to notice a shake.
#[derive(Default)]
pub struct Shake {
    /// Where the current leg started, and which way it goes (+1, -1, 0).
    from: f32,
    way: i8,
    last: f32,
    /// When each turn happened (ms).
    turns: Vec<u64>,
}

impl Shake {
    /// The pointer is at `x` (px) at `now` (ms), the button held or not;
    /// true once it has been shaken.
    pub fn feed(&mut self, x: f32, held: bool, now: u64, scale: f32) -> bool {
        if !held {
            *self = Shake { from: x, last: x, ..Shake::default() };
            return false;
        }
        let way = if x > self.last { 1 } else if x < self.last { -1 } else { 0 };
        if way != 0 && way != self.way {
            // A turn counts only after a leg long enough.
            if self.way != 0 && (self.last - self.from).abs() >= SHAKE_LEG * scale {
                self.turns.push(now);
            }
            self.way = way;
            self.from = self.last;
        }
        self.last = x;
        self.turns.retain(|&t| now.saturating_sub(t) <= SHAKE_MS);
        if self.turns.len() >= SHAKE_TURNS {
            self.turns.clear();
            return true;
        }
        false
    }
}

/// Where the zone goes: centred above `bar` (screen px), or above the
/// pointer when there is no bar; inside `screen`.
pub fn place(bar: Option<RectI>, pointer: (i32, i32), screen: RectI, scale: f32) -> RectI {
    let px = |v: f32| (v * scale).round() as i32;
    let (w, h) = (px(W), px(H));
    let (cx, bottom) = match bar {
        Some(b) => (pointer.0, b.top - px(GAP)),
        None => (pointer.0, pointer.1 - px(GAP)),
    };
    let left = (cx - w / 2).clamp(screen.left + px(GAP), (screen.right - px(GAP) - w).max(screen.left));
    let top = (bottom - h).max(screen.top);
    RectI { left, top, right: left + w, bottom: top + h }
}

pub struct Zone {
    hwnd: HWND,
    visual: IslandVisual,
    scale: f32,
    /// Something is being dragged over it.
    pub over: bool,
}

fn register_class() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| unsafe {
        let Ok(instance) = GetModuleHandleW(None) else { return };
        let wc = WNDCLASSEXW { cbSize: size_of::<WNDCLASSEXW>() as u32, lpfnWndProc: Some(wndproc), hInstance: instance.into(), lpszClassName: CLASS, ..Default::default() };
        RegisterClassExW(&wc);
    });
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_MOUSEACTIVATE {
        return LRESULT(MA_NOACTIVATE as isize);
    }
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

impl Zone {
    pub fn open(dev: &RenderDevice, cache: &TextCache, theme: &Theme, tx: EventSender, rect: RectI, scale: f32) -> Result<Zone> {
        register_class();
        let ex = WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP;
        let (w, h) = (rect.width(), rect.height());
        let hwnd = unsafe { CreateWindowExW(ex, CLASS, w!("Totthodhara drop zone"), WS_POPUP, rect.left, rect.top, w, h, None, None, Some(GetModuleHandleW(None)?.into()), None)? };
        let built = (|| {
            let on = BOOL(1);
            unsafe {
                let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_HOSTBACKDROPBRUSH, (&on as *const BOOL).cast(), size_of::<BOOL>() as u32);
            }
            let mut visual = IslandVisual::new(dev, hwnd)?;
            visual.set_theme(theme)?;
            visual.resize_content(dev, w as f32, h as f32)?;
            visual.set_shape(Vector2 { x: w as f32, y: h as f32 }, Vector2 { x: 0.0, y: 0.0 }, RADIUS * scale, None, 0.0, false)?;
            let mut z = Zone { hwnd, visual, scale, over: false };
            z.draw(dev, cache, theme);
            super::drop::accept_zone(hwnd, tx);
            unsafe { SetWindowPos(hwnd, Some(HWND_TOPMOST), rect.left, rect.top, w, h, SWP_SHOWWINDOW | SWP_NOACTIVATE)? };
            z.visual.pop(Vector2 { x: w as f32 / 2.0, y: h as f32 }, true)?;
            Ok(z)
        })();
        if built.is_err() {
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
        }
        built
    }

    pub fn draw(&mut self, dev: &RenderDevice, cache: &TextCache, theme: &Theme) {
        let (w, h) = (W, H);
        let over = self.over;
        let res = draw_on(self.visual.content_surface(), &dev.dwrite, cache, theme, self.scale, |p| {
            let edge = RectF { x: 8.0, y: 8.0, w: w - 16.0, h: h - 16.0 };
            let a = if over { 0x90 } else { 0x48 };
            p.round_rect_stroke(edge, RADIUS - 6.0, if over { 2.0 } else { 1.5 }, Rgba(theme.text.0, theme.text.1, theme.text.2, a));
            if over {
                p.round_rect(edge, RADIUS - 6.0, Rgba(theme.accent.0, theme.accent.1, theme.accent.2, 0x30));
            }
            p.icon('\u{E896}', RectF { x: 0.0, y: 22.0, w, h: 40.0 }, 28.0, theme.text);
            let st = TextStyle { size: 15.0, weight: 600, color: theme.text, align: crate::ui::painter::Align::Center, ..TextStyle::default() };
            p.text(crate::i18n::tr("Drop here"), RectF { x: 16.0, y: 66.0, w: w - 32.0, h: 22.0 }, &st);
            let sub = TextStyle { size: 12.0, color: theme.subtext, align: crate::ui::painter::Align::Center, ..TextStyle::default() };
            p.text(crate::i18n::tr("It stays on the shelf until you drag it out"), RectF { x: 16.0, y: 90.0, w: w - 32.0, h: 18.0 }, &sub);
        });
        if let Err(e) = res {
            crate::log::debug(&format!("drop zone draw failed: {e}"));
        }
    }
}

impl Drop for Zone {
    fn drop(&mut self) {
        unsafe {
            let _ = RevokeDragDrop(self.hwnd);
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(xs: &[(f32, u64)]) -> bool {
        let mut s = Shake::default();
        s.feed(xs[0].0, false, 0, 1.0);
        xs.iter().any(|&(x, t)| s.feed(x, true, t, 1.0))
    }

    #[test]
    fn three_quick_turns_with_the_button_held_are_a_shake() {
        assert!(run(&[(100.0, 0), (160.0, 100), (100.0, 200), (160.0, 300), (100.0, 400), (160.0, 500)]));
    }

    #[test]
    fn small_wiggles_and_slow_sweeps_are_not() {
        assert!(!run(&[(100.0, 0), (110.0, 100), (100.0, 200), (110.0, 300), (100.0, 400), (110.0, 500)]));
        assert!(!run(&[(100.0, 0), (160.0, 900), (100.0, 1800), (160.0, 2700), (100.0, 3600)]));
    }

    #[test]
    fn letting_go_starts_over() {
        let mut s = Shake::default();
        s.feed(100.0, true, 0, 1.0);
        s.feed(160.0, true, 100, 1.0);
        s.feed(100.0, true, 200, 1.0);
        s.feed(100.0, false, 250, 1.0);
        assert!(!s.feed(160.0, true, 300, 1.0));
        assert!(!s.feed(100.0, true, 400, 1.0));
    }

    #[test]
    fn the_zone_stays_on_screen_above_the_bar() {
        let screen = RectI { left: 0, top: 0, right: 1366, bottom: 768 };
        let bar = RectI { left: 0, top: 700, right: 1366, bottom: 736 };
        let r = place(Some(bar), (5, 720), screen, 1.0);
        assert!(r.left >= 0 && r.bottom <= bar.top && r.right <= screen.right);
    }
}
