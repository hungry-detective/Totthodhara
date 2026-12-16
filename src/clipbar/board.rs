//! The clipboard as a window of its own, opened from the shelf bar's grid
//! button: above the bar, glass like it, and open until its × is pressed.
//! It shows the clipboard tab itself (its filters, search, pins), and never
//! takes the focus, so a click on an item pastes it into the app being
//! worked in. Only typing a search makes it the window in front for a while.

use std::sync::Once;
use std::sync::atomic::{AtomicIsize, Ordering::SeqCst};

use windows::Foundation::Numerics::Vector2;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_USE_HOSTBACKDROPBRUSH, DwmSetWindowAttribute};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, HWND_TOPMOST, MA_NOACTIVATE, RegisterClassExW, SWP_NOACTIVATE, SWP_SHOWWINDOW, SendMessageW,
    SetWindowPos, WM_MOUSEACTIVATE, WNDCLASSEXW, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{BOOL, PCWSTR, Result, w};

use crate::config::{Rgba, Theme};
use crate::layout::{RectF, RectI};
use crate::render::device::RenderDevice;
use crate::render::island::IslandVisual;
use crate::ui::hit::HitRegion;
use crate::ui::painter::{Painter, TextStyle};

const CLASS: PCWSTR = w!("TotthodharaClipboardWindow");

/// Sizes (DIP).
pub const W: f32 = 360.0;
pub const H: f32 = 440.0;
const RADIUS: f32 = 14.0;
pub const HEAD_H: f32 = 40.0;
const PAD: f32 = 10.0;
const CLOSE: f32 = 28.0;
/// Between the window and the bar under it.
const GAP: f32 = 8.0;

/// The app's window, which gets this window's messages.
static OWNER: AtomicIsize = AtomicIsize::new(0);

/// Where the window goes: above `anchor` (the grid button, screen px),
/// its right edge on the button's, inside `work`.
pub fn place(anchor: RectI, work: RectI, scale: f32) -> RectI {
    let px = |v: f32| (v * scale).round() as i32;
    let w = px(W).min(work.width() - px(2.0 * GAP));
    let h = px(H).min(anchor.top - work.top - px(2.0 * GAP));
    let right = (anchor.right + px(GAP)).min(work.right - px(GAP));
    let left = (right - w).max(work.left + px(GAP));
    let bottom = anchor.top - px(GAP);
    RectI { left, top: bottom - h, right: left + w, bottom }
}

/// Search as a launcher: wide, in the middle of `work`.
pub const LAUNCHER_W: f32 = 560.0;
pub const LAUNCHER_H: f32 = 470.0;
pub fn place_launcher(work: RectI, scale: f32) -> RectI {
    let px = |v: f32| (v * scale).round() as i32;
    let w = px(LAUNCHER_W).min(work.width() - px(2.0 * GAP));
    let h = px(LAUNCHER_H).min(work.height() - px(2.0 * GAP));
    let left = work.left + (work.width() - w) / 2;
    let top = work.top + ((work.height() - h) / 2).max(px(GAP));
    RectI { left, top, right: left + w, bottom: top + h }
}

/// The part under the title where the clipboard tab draws (DIP).
pub fn body(w: f32, h: f32) -> RectF {
    RectF { x: PAD, y: HEAD_H + 2.0, w: w - 2.0 * PAD, h: h - HEAD_H - 2.0 - PAD }
}

/// The room in the title row after the title and before the ×, for the
/// panel's own tools (DIP).
pub fn head_room(w: f32, title_w: f32, bar_button: bool) -> RectF {
    let x = PAD + 32.0 + title_w + 12.0;
    let h = 26.0;
    let end = if bar_button { bar_rect(w).x } else { close_rect(w).x };
    RectF { x, y: (HEAD_H - h) / 2.0 + 2.0, w: (end - 8.0 - x).max(0.0), h }
}

/// The grid button left of the ×: back to the Clip Bar (DIP).
pub fn bar_rect(w: f32) -> RectF {
    let c = close_rect(w);
    RectF { x: c.x - CLOSE - 4.0, ..c }
}

/// The × at the top right (DIP).
pub fn close_rect(w: f32) -> RectF {
    RectF { x: w - PAD - CLOSE, y: (HEAD_H - CLOSE) / 2.0 + 2.0, w: CLOSE, h: CLOSE }
}

pub struct Board {
    pub hwnd: HWND,
    /// The tab it shows: the clipboard, or Search when opened as a launcher.
    pub which: crate::panels::PanelId,
    visual: IslandVisual,
    /// Where it is (screen px).
    pub rect: RectI,
    pub scale: f32,
    pub hits: Vec<HitRegion>,
    /// A press on an item: where (DIP) and what dragging it would do.
    pub press: Option<(f32, f32, crate::ui::hit::Action)>,
    /// The window in front before a search took the keyboard.
    pub before: Option<HWND>,
    /// The pointer is over the ×.
    pub over_close: bool,
    /// The pointer is over the button back to the Clip Bar.
    pub over_bar: bool,
}

thread_local! {
    /// Windows says when the pointer leaves: asked for once per visit.
    static LEAVE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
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
    let owner = OWNER.load(SeqCst);
    // Mouse, leave, char and keys go to the app.
    let ours = (0x0200..=0x020E).contains(&msg) || msg == 0x02A3 || msg == 0x0102 || msg == 0x0100 || msg == 0x0006;
    if owner != 0 && ours {
        let packed = (wp.0 & 0xFFFF_0000) | msg as usize;
        let packed = if matches!(msg, 0x0102 | 0x0100 | 0x0006) { ((wp.0 & 0xFFFF) << 16) | msg as usize } else { packed };
        return unsafe { SendMessageW(HWND(owner as *mut _), crate::events::WM_APP_BOARD, Some(WPARAM(packed)), Some(lp)) };
    }
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

impl Board {
    pub fn open(dev: &RenderDevice, theme: &Theme, owner: HWND, rect: RectI, scale: f32, which: crate::panels::PanelId) -> Result<Board> {
        register_class();
        OWNER.store(owner.0 as isize, SeqCst);
        let ex = WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP;
        let (w, h) = (rect.width(), rect.height());
        let hwnd = unsafe { CreateWindowExW(ex, CLASS, w!("Totthodhara clipboard"), WS_POPUP, rect.left, rect.top, w, h, None, None, Some(GetModuleHandleW(None)?.into()), None)? };
        let built = (|| {
            let on = BOOL(1);
            unsafe {
                let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_HOSTBACKDROPBRUSH, (&on as *const BOOL).cast(), size_of::<BOOL>() as u32);
            }
            let mut visual = IslandVisual::new(dev, hwnd)?;
            visual.set_theme(theme)?;
            visual.resize_content(dev, w as f32, h as f32)?;
            visual.set_shape(Vector2 { x: w as f32, y: h as f32 }, Vector2 { x: 0.0, y: 0.0 }, RADIUS * scale, None, 0.0, false)?;
            unsafe { SetWindowPos(hwnd, Some(HWND_TOPMOST), rect.left, rect.top, w, h, SWP_SHOWWINDOW | SWP_NOACTIVATE)? };
            Ok(visual)
        })();
        match built {
            Ok(visual) => Ok(Board { hwnd, which, visual, rect, scale, hits: Vec::new(), press: None, before: None, over_close: false, over_bar: false }),
            Err(e) => {
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
                Err(e)
            }
        }
    }

    pub fn surface(&self) -> &windows::UI::Composition::CompositionDrawingSurface {
        self.visual.content_surface()
    }

    pub fn set_theme(&mut self, theme: &Theme) {
        let _ = self.visual.set_theme(theme);
    }

    /// Its size (DIP).
    pub fn size_dip(&self) -> (f32, f32) {
        (self.rect.width() as f32 / self.scale, self.rect.height() as f32 / self.scale)
    }

    /// Whether Windows will already say when the pointer leaves; asks it
    /// to from now on.
    pub fn tracking_leave(&mut self) -> bool {
        LEAVE.replace(true)
    }

    /// The pointer has left: the next visit asks again.
    pub fn left(&mut self) {
        LEAVE.set(false);
    }

    /// A point of the window (DIP) from a mouse message's lParam.
    pub fn dip(&self, lp: LPARAM) -> (f32, f32) {
        ((lp.0 & 0xFFFF) as i16 as f32 / self.scale, ((lp.0 >> 16) & 0xFFFF) as i16 as f32 / self.scale)
    }
}

/// The title row: the clipboard's icon and name, and the ×.
/// The title row: the icon, `title`, the button back to the bar when
/// `bar` is Some (whether the pointer is on it), and the ×.
pub fn draw_head(p: &mut Painter, w: f32, theme: &Theme, title: &str, over_close: bool, bar: Option<bool>, glyph: char) {
    if let Some(over) = bar {
        let b = bar_rect(w);
        if over {
            p.round_rect(b, 7.0, Rgba(theme.text.0, theme.text.1, theme.text.2, 0x22));
        }
        p.icon(glyph, b, 13.0, theme.text);
    }
    let st = TextStyle { size: 14.0, weight: 600, color: theme.text, ..TextStyle::default() };
    p.icon('\u{E77F}', RectF { x: PAD + 4.0, y: 6.0, w: 20.0, h: HEAD_H - 6.0 }, 15.0, theme.text);
    p.text(title, RectF { x: PAD + 32.0, y: 6.0, w: w - 2.0 * PAD - 80.0, h: HEAD_H - 6.0 }, &st);
    let c = close_rect(w);
    if over_close {
        p.round_rect(c, 7.0, Rgba(0xC4, 0x2B, 0x1C, 0xE0));
    }
    p.icon('\u{E8BB}', c, 11.0, theme.text);
}

impl Drop for Board {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_sits_above_the_button_inside_the_screen() {
        let work = RectI { left: 0, top: 0, right: 1366, bottom: 700 };
        let button = RectI { left: 1300, top: 706, right: 1330, bottom: 730 };
        let r = place(button, work, 1.0);
        assert!(r.bottom <= button.top && r.right <= work.right && r.left >= work.left && r.top >= work.top);
        assert_eq!(r.width(), W as i32);
    }

    #[test]
    fn a_short_screen_makes_the_window_shorter() {
        let work = RectI { left: 0, top: 0, right: 1366, bottom: 400 };
        let button = RectI { left: 600, top: 406, right: 630, bottom: 430 };
        let r = place(button, work, 1.0);
        assert!(r.top >= work.top && r.height() < H as i32);
    }
}
