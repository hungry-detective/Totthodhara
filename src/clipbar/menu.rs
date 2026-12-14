//! The shelf's right-click menu: glass like the bar, icons beside the
//! words, rounded. It runs a little loop of its own until a choice is made,
//! a click lands outside it, Esc is pressed or it loses the focus, as
//! Windows' own menus do.

use std::cell::Cell;
use std::sync::Once;

use windows::Foundation::Numerics::Vector2;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_USE_HOSTBACKDROPBRUSH, DwmSetWindowAttribute};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetCapture, ReleaseCapture, SetCapture, SetFocus, VK_DOWN, VK_ESCAPE, VK_RETURN, VK_UP};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, HWND_TOPMOST, MSG, PostQuitMessage, RegisterClassExW,
    SWP_SHOWWINDOW, SetForegroundWindow, SetWindowPos, TranslateMessage, WM_ACTIVATE, WM_CANCELMODE, WM_CAPTURECHANGED, WM_KEYDOWN,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_NCLBUTTONDOWN, WM_NCRBUTTONDOWN, WM_QUIT, WM_RBUTTONDOWN, WM_RBUTTONUP, WNDCLASSEXW,
    WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{BOOL, PCWSTR, Result, w};

use crate::config::{Rgba, Theme};
use crate::layout::{RectF, RectI};
use crate::log;
use crate::render::device::RenderDevice;
use crate::render::island::IslandVisual;
use crate::ui::painter::{TextCache, TextStyle, draw_on};

const CLASS: PCWSTR = w!("TotthodharaShelfMenu");

/// Sizes (DIP).
const PAD: f32 = 6.0;
const ITEM_H: f32 = 34.0;
const SEP_H: f32 = 9.0;
const ICON: f32 = 15.0;
const TEXT: f32 = 13.5;
const RADIUS: f32 = 10.0;
const MIN_W: f32 = 140.0;
/// Room for the icon at the left and some at the right of the words.
const LEFT: f32 = 42.0;
const RIGHT: f32 = 22.0;

/// One line of the menu: an icon, its words, what choosing it returns.
pub struct Item {
    pub glyph: char,
    pub label: String,
    pub id: usize,
}

/// A line of the menu, or a thin rule between groups.
pub enum Line {
    Item(Item),
    Rule,
}

pub fn item(glyph: char, label: &str, id: usize) -> Line {
    Line::Item(Item { glyph, label: label.to_string(), id })
}

/// Where each line sits (DIP, from the menu's corner), and the menu's height.
pub fn lay_out(lines: &[Line], w: f32) -> (Vec<RectF>, f32) {
    let mut y = PAD;
    let rects = lines
        .iter()
        .map(|l| {
            let h = match l {
                Line::Item(_) => ITEM_H,
                Line::Rule => SEP_H,
            };
            let r = RectF { x: PAD, y, w: w - 2.0 * PAD, h };
            y += h;
            r
        })
        .collect();
    (rects, y + PAD)
}

/// The menu's corner: at the pointer, turned up and left as needed so the
/// whole of it stays on `screen`.
pub fn place(at: (i32, i32), size: (i32, i32), screen: RectI) -> (i32, i32) {
    let (x, y) = at;
    let (w, h) = size;
    let x = if x + w > screen.right { (x - w).max(screen.left) } else { x };
    let y = if y + h > screen.bottom { (y - h).max(screen.top) } else { y };
    (x, y)
}

/// The item under (`x`, `y`) (DIP), if any.
fn under(lines: &[Line], rects: &[RectF], x: f32, y: f32) -> Option<usize> {
    rects.iter().position(|r| x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h).filter(|&i| matches!(lines[i], Line::Item(_)))
}

thread_local! {
    /// Set by the window when the menu must close: focus lost, capture taken.
    static CLOSE: Cell<bool> = const { Cell::new(false) };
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
    match msg {
        WM_ACTIVATE if wp.0 & 0xFFFF == 0 => CLOSE.set(true),
        WM_CAPTURECHANGED | WM_CANCELMODE => CLOSE.set(true),
        _ => {}
    }
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

fn draw(visual: &IslandVisual, dev: &RenderDevice, cache: &TextCache, theme: &Theme, s: f32, lines: &[Line], rects: &[RectF], hover: Option<usize>) -> Result<()> {
    draw_on(visual.content_surface(), &dev.dwrite, cache, theme, s, |p| {
        let tint = |a: u8| Rgba(theme.text.0, theme.text.1, theme.text.2, a);
        for (i, (l, r)) in lines.iter().zip(rects).enumerate() {
            match l {
                Line::Rule => p.round_rect(RectF { x: r.x + 8.0, y: r.y + r.h / 2.0, w: r.w - 16.0, h: 1.0 }, 0.0, tint(0x22)),
                Line::Item(it) => {
                    if hover == Some(i) {
                        p.round_rect(*r, 6.0, tint(0x1C));
                    }
                    p.icon(it.glyph, RectF { x: r.x + 8.0, w: 22.0, ..*r }, ICON, theme.text);
                    let st = TextStyle { size: TEXT, color: theme.text, ..TextStyle::default() };
                    p.text(&it.label, RectF { x: r.x + LEFT - PAD, w: r.w - LEFT, ..*r }, &st);
                }
            }
        }
    })
}

/// Shows the menu at `at` (screen px) on `screen` and waits for a choice;
/// 0 when none was made.
pub fn pick(dev: &RenderDevice, cache: &TextCache, theme: &Theme, lines: &[Line], at: (i32, i32), screen: RectI, scale: f32) -> usize {
    match run(dev, cache, theme, lines, at, screen, scale) {
        Ok(id) => id,
        Err(e) => {
            log::debug(&format!("shelf menu failed: {e}"));
            0
        }
    }
}

fn run(dev: &RenderDevice, cache: &TextCache, theme: &Theme, lines: &[Line], at: (i32, i32), screen: RectI, scale: f32) -> Result<usize> {
    register_class();
    let s = scale;
    // Near enough for Segoe UI: the menu is only as wide as its words.
    let widest = lines
        .iter()
        .filter_map(|l| match l {
            Line::Item(it) => Some(it.label.chars().count() as f32 * TEXT * 0.56),
            Line::Rule => None,
        })
        .fold(0.0f32, f32::max);
    let w_dip = (widest + LEFT + RIGHT + 2.0 * PAD).max(MIN_W).ceil();
    let (rects, h_dip) = lay_out(lines, w_dip);
    let (w, h) = ((w_dip * s).round() as i32, (h_dip * s).round() as i32);
    let (x, y) = place(at, (w, h), screen);
    let ex = WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOREDIRECTIONBITMAP;
    let hwnd = unsafe { CreateWindowExW(ex, CLASS, w!("Totthodhara menu"), WS_POPUP, x, y, w, h, None, None, Some(GetModuleHandleW(None)?.into()), None)? };
    let result = (|| -> Result<usize> {
        let on = BOOL(1);
        unsafe {
            let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_HOSTBACKDROPBRUSH, (&on as *const BOOL).cast(), size_of::<BOOL>() as u32);
        }
        let mut visual = IslandVisual::new(dev, hwnd)?;
        visual.set_theme(theme)?;
        visual.resize_content(dev, w as f32, h as f32)?;
        let mut hover = None;
        draw(&visual, dev, cache, theme, s, lines, &rects, hover)?;
        visual.set_shape(Vector2 { x: w as f32, y: h as f32 }, Vector2 { x: 0.0, y: 0.0 }, RADIUS * s, None, 0.0, false)?;
        CLOSE.set(false);
        unsafe {
            SetWindowPos(hwnd, Some(HWND_TOPMOST), x, y, w, h, SWP_SHOWWINDOW)?;
            let _ = SetForegroundWindow(hwnd);
            let _ = SetFocus(Some(hwnd));
            SetCapture(hwnd);
        }
        let dip = |lp: LPARAM| ((lp.0 & 0xFFFF) as i16 as f32 / s, ((lp.0 >> 16) & 0xFFFF) as i16 as f32 / s);
        let items: Vec<usize> = (0..lines.len()).filter(|&i| matches!(lines[i], Line::Item(_))).collect();
        let mut chosen = 0;
        let mut msg = MSG::default();
        // A press inside the menu: the choice is made when it is let go.
        let mut pressed = false;
        loop {
            if CLOSE.get() {
                break;
            }
            if !unsafe { GetMessageW(&mut msg, None, 0, 0) }.as_bool() {
                // Quitting: leave the message for the app's own loop.
                unsafe { PostQuitMessage(msg.wParam.0 as i32) };
                break;
            }
            if msg.message == WM_QUIT {
                break;
            }
            if msg.hwnd == hwnd {
                match msg.message {
                    WM_MOUSEMOVE => {
                        let (mx, my) = dip(msg.lParam);
                        let now = under(lines, &rects, mx, my);
                        if now != hover {
                            hover = now;
                            draw(&visual, dev, cache, theme, s, lines, &rects, hover)?;
                        }
                        continue;
                    }
                    WM_LBUTTONDOWN | WM_RBUTTONDOWN => {
                        let (mx, my) = dip(msg.lParam);
                        if mx < 0.0 || my < 0.0 || mx > w_dip || my > h_dip {
                            break;
                        }
                        pressed = true;
                        continue;
                    }
                    WM_LBUTTONUP | WM_RBUTTONUP => {
                        let (mx, my) = dip(msg.lParam);
                        if pressed && let Some(i) = under(lines, &rects, mx, my) {
                            if let Line::Item(it) = &lines[i] {
                                chosen = it.id;
                            }
                            break;
                        }
                        continue;
                    }
                    WM_KEYDOWN => {
                        let key = msg.wParam.0 as u16;
                        if key == VK_ESCAPE.0 {
                            break;
                        }
                        if key == VK_RETURN.0 {
                            if let Some(Line::Item(it)) = hover.map(|i| &lines[i]) {
                                chosen = it.id;
                            }
                            break;
                        }
                        if (key == VK_DOWN.0 || key == VK_UP.0) && !items.is_empty() {
                            let at = hover.and_then(|h| items.iter().position(|&i| i == h));
                            let next = match (at, key == VK_DOWN.0) {
                                (None, true) => 0,
                                (None, false) => items.len() - 1,
                                (Some(a), true) => (a + 1) % items.len(),
                                (Some(a), false) => (a + items.len() - 1) % items.len(),
                            };
                            hover = Some(items[next]);
                            draw(&visual, dev, cache, theme, s, lines, &rects, hover)?;
                        }
                        continue;
                    }
                    _ => {}
                }
            } else if matches!(msg.message, WM_NCLBUTTONDOWN | WM_NCRBUTTONDOWN) {
                break;
            }
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        Ok(chosen)
    })();
    unsafe {
        if GetCapture() == hwnd {
            let _ = ReleaseCapture();
        }
        let _ = DestroyWindow(hwnd);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_are_thinner_than_items_and_padding_surrounds_them() {
        let lines = [item('a', "One", 1), Line::Rule, item('b', "Two", 2)];
        let (rects, h) = lay_out(&lines, 200.0);
        assert_eq!(rects[1].h, SEP_H);
        assert_eq!(h, 2.0 * PAD + 2.0 * ITEM_H + SEP_H);
        assert_eq!(rects[2].y, PAD + ITEM_H + SEP_H);
    }

    #[test]
    fn a_menu_near_the_bottom_right_opens_up_and_left() {
        let screen = RectI { left: 0, top: 0, right: 1000, bottom: 800 };
        assert_eq!(place((100, 100), (200, 150), screen), (100, 100));
        assert_eq!(place((950, 780), (200, 150), screen), (750, 630));
    }

    #[test]
    fn only_items_can_be_under_the_pointer() {
        let lines = [item('a', "One", 1), Line::Rule, item('b', "Two", 2)];
        let (rects, _) = lay_out(&lines, 200.0);
        assert_eq!(under(&lines, &rects, 50.0, PAD + 2.0), Some(0));
        assert_eq!(under(&lines, &rects, 50.0, PAD + ITEM_H + 2.0), None);
        assert_eq!(under(&lines, &rects, 500.0, PAD + 2.0), None);
    }
}
