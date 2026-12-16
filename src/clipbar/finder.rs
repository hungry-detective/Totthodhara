//! A long list to pick one line from, with a search line at its top, glass
//! like the shelf's menu: typing filters it at once, the arrows, Page keys
//! and the wheel move through it, Enter or a click picks. Settings uses it
//! for the Clip Bar's time zones.

use std::cell::Cell;
use std::sync::Once;

use windows::Foundation::Numerics::Vector2;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_USE_HOSTBACKDROPBRUSH, DwmSetWindowAttribute};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetCapture, ReleaseCapture, SetCapture, SetFocus, VK_BACK, VK_DOWN, VK_END, VK_ESCAPE, VK_HOME, VK_NEXT, VK_PRIOR, VK_RETURN, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, HWND_TOPMOST, MSG, PostQuitMessage, RegisterClassExW,
    SWP_SHOWWINDOW, SetForegroundWindow, SetWindowPos, TranslateMessage, WM_ACTIVATE, WM_CANCELMODE, WM_CAPTURECHANGED, WM_CHAR, WM_KEYDOWN,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCLBUTTONDOWN, WM_NCRBUTTONDOWN, WM_QUIT, WM_RBUTTONDOWN, WNDCLASSEXW,
    WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{BOOL, PCWSTR, Result, w};

use crate::config::{Rgba, Theme};
use crate::layout::{RectF, RectI};
use crate::log;
use crate::render::device::RenderDevice;
use crate::render::island::IslandVisual;
use crate::ui::painter::{TextCache, TextStyle, draw_on};

const CLASS: PCWSTR = w!("TotthodharaFinder");

/// Sizes (DIP).
const PAD: f32 = 6.0;
const SEARCH_H: f32 = 40.0;
const ROW_H: f32 = 34.0;
/// Rows shown at once; the rest scroll.
const ROWS: usize = 12;
const TEXT: f32 = 13.5;
const RADIUS: f32 = 10.0;

/// One line: what it shows, and what a search looks in.
pub struct Entry {
    pub label: String,
    pub words: String,
}

/// What the list says: its search line's hint, and when nothing matches.
pub struct Words<'a> {
    pub hint: &'a str,
    pub none: &'a str,
}

/// The lines `query` keeps: every word of it is somewhere in a line's
/// words, case ignored. Indices into `entries`.
pub fn filter(entries: &[Entry], query: &str) -> Vec<usize> {
    let q: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    entries
        .iter()
        .enumerate()
        .filter(|(_, e)| {
            let w = e.words.to_lowercase();
            q.iter().all(|x| w.contains(x.as_str()))
        })
        .map(|(i, _)| i)
        .collect()
}

/// The first line shown, moved just enough that `sel` is among those shown.
pub fn keep_in_view(sel: usize, top: usize, rows: usize) -> usize {
    if sel < top {
        sel
    } else if sel >= top + rows {
        sel + 1 - rows
    } else {
        top
    }
}

/// The first line shown after scrolling `by` lines, within the list.
pub fn scrolled(top: usize, by: i32, len: usize, rows: usize) -> usize {
    let most = len.saturating_sub(rows) as i32;
    (top as i32 + by).clamp(0, most.max(0)) as usize
}

struct State {
    query: String,
    shown: Vec<usize>,
    /// Index into `shown`.
    sel: usize,
    top: usize,
    hover: Option<usize>,
}

impl State {
    fn refilter(&mut self, entries: &[Entry]) {
        self.shown = filter(entries, &self.query);
        self.sel = 0;
        self.top = 0;
        self.hover = None;
    }

    fn select(&mut self, sel: usize) {
        if self.shown.is_empty() {
            return;
        }
        self.sel = sel.min(self.shown.len() - 1);
        self.top = keep_in_view(self.sel, self.top, ROWS);
    }
}

thread_local! {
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

struct Look<'a> {
    dev: &'a RenderDevice,
    cache: &'a TextCache,
    theme: &'a Theme,
    s: f32,
    w: f32,
    words: Words<'a>,
}

fn row_rect(look: &Look, k: usize, top: usize) -> RectF {
    RectF { x: PAD, y: PAD + SEARCH_H + (k - top) as f32 * ROW_H, w: look.w - 2.0 * PAD - 6.0, h: ROW_H }
}

fn draw(visual: &IslandVisual, look: &Look, entries: &[Entry], marked: &[usize], st: &State) -> Result<()> {
    let theme = look.theme;
    draw_on(visual.content_surface(), &look.dev.dwrite, look.cache, theme, look.s, |p| {
        let tint = |a: u8| Rgba(theme.text.0, theme.text.1, theme.text.2, a);
        // The search line.
        let sr = RectF { x: PAD, y: PAD, w: look.w - 2.0 * PAD, h: SEARCH_H - PAD };
        p.round_rect(sr, 6.0, tint(0x12));
        p.round_rect(RectF { x: sr.x + 8.0, y: sr.y + sr.h - 2.0, w: sr.w - 16.0, h: 1.5 }, 0.75, theme.accent);
        p.icon('\u{E721}', RectF { x: sr.x + 6.0, w: 22.0, ..sr }, 12.0, tint(0xA0));
        let words = RectF { x: sr.x + 34.0, w: sr.w - 44.0, ..sr };
        if st.query.is_empty() {
            p.text(look.words.hint, words, &TextStyle { size: 13.0, color: tint(0x80), ..TextStyle::default() });
        } else {
            let ts = TextStyle { size: 13.0, color: theme.text, ..TextStyle::default() };
            p.text(&st.query, words, &ts);
            let x = (words.x + p.text_width(&st.query, &ts) + 1.0).min(words.x + words.w);
            p.round_rect(RectF { x, y: sr.y + 9.0, w: 1.5, h: sr.h - 18.0 }, 0.5, theme.text);
        }
        if st.shown.is_empty() {
            let r = RectF { x: PAD + 12.0, y: PAD + SEARCH_H, w: look.w - 2.0 * PAD - 24.0, h: ROW_H };
            p.text(look.words.none, r, &TextStyle { size: 13.0, color: tint(0x90), ..TextStyle::default() });
        }
        let ts = TextStyle { size: TEXT, color: theme.text, ..TextStyle::default() };
        for (k, &i) in st.shown.iter().enumerate().skip(st.top).take(ROWS) {
            let r = row_rect(look, k, st.top);
            if k == st.sel {
                p.round_rect(r, 6.0, tint(0x1C));
            } else if st.hover == Some(k) {
                p.round_rect(r, 6.0, tint(0x10));
            }
            // The chosen ones carry a short accent bar, as in Windows' lists.
            if marked.contains(&i) {
                p.round_rect(RectF { x: r.x + 1.0, y: r.y + 10.0, w: 3.0, h: r.h - 20.0 }, 1.5, theme.accent);
            }
            p.text(&entries[i].label, RectF { x: r.x + 14.0, w: r.w - 20.0, ..r }, &ts);
        }
        // Where in the list this is.
        let len = st.shown.len();
        if len > ROWS {
            let track = ROWS as f32 * ROW_H;
            let th = (track * ROWS as f32 / len as f32).max(24.0);
            let ty = PAD + SEARCH_H + (track - th) * st.top as f32 / (len - ROWS) as f32;
            p.round_rect(RectF { x: look.w - PAD - 3.0, y: ty, w: 3.0, h: th }, 1.5, tint(0x40));
        }
    })
}

/// Shows the list under `at` (screen px), `w` DIP wide, and waits for a
/// choice. `marked` are the lines already chosen; `start` is selected first.
#[allow(clippy::too_many_arguments)]
pub fn pick(dev: &RenderDevice, cache: &TextCache, theme: &Theme, entries: &[Entry], marked: &[usize], start: usize, words: Words, at: (i32, i32), w: f32, screen: RectI, scale: f32) -> Option<usize> {
    let look = Look { dev, cache, theme, s: scale, w, words };
    match run(&look, entries, marked, start, at, screen) {
        Ok(c) => c,
        Err(e) => {
            log::debug(&format!("list failed: {e}"));
            None
        }
    }
}

fn run(look: &Look, entries: &[Entry], marked: &[usize], start: usize, at: (i32, i32), screen: RectI) -> Result<Option<usize>> {
    register_class();
    let s = look.s;
    let h_dip = PAD + SEARCH_H + ROWS.min(entries.len()).max(1) as f32 * ROW_H + PAD;
    let (w, h) = ((look.w * s).round() as i32, (h_dip * s).round() as i32);
    let (x, y) = super::menu::place(at, (w, h), screen);
    let ex = WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOREDIRECTIONBITMAP;
    let hwnd = unsafe { CreateWindowExW(ex, CLASS, w!("Totthodhara list"), WS_POPUP, x, y, w, h, None, None, Some(GetModuleHandleW(None)?.into()), None)? };
    let result = (|| -> Result<Option<usize>> {
        let on = BOOL(1);
        unsafe {
            let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_HOSTBACKDROPBRUSH, (&on as *const BOOL).cast(), size_of::<BOOL>() as u32);
        }
        let mut visual = IslandVisual::new(look.dev, hwnd)?;
        visual.set_theme(look.theme)?;
        visual.resize_content(look.dev, w as f32, h as f32)?;
        let mut st = State { query: String::new(), shown: (0..entries.len()).collect(), sel: 0, top: 0, hover: None };
        // The start line in the middle, as Windows' lists open.
        st.sel = start.min(entries.len().saturating_sub(1));
        st.top = scrolled(0, st.sel as i32 - ROWS as i32 / 2, entries.len(), ROWS);
        draw(&visual, look, entries, marked, &st)?;
        visual.set_shape(Vector2 { x: w as f32, y: h as f32 }, Vector2 { x: 0.0, y: 0.0 }, RADIUS * s, None, 0.0, false)?;
        CLOSE.set(false);
        unsafe {
            SetWindowPos(hwnd, Some(HWND_TOPMOST), x, y, w, h, SWP_SHOWWINDOW)?;
            let _ = SetForegroundWindow(hwnd);
            let _ = SetFocus(Some(hwnd));
            SetCapture(hwnd);
        }
        let dip = |lp: LPARAM| ((lp.0 & 0xFFFF) as i16 as f32 / s, ((lp.0 >> 16) & 0xFFFF) as i16 as f32 / s);
        let row_at = |st: &State, mx: f32, my: f32| -> Option<usize> {
            let y0 = PAD + SEARCH_H;
            if mx < PAD || mx > look.w - PAD || my < y0 {
                return None;
            }
            let k = st.top + ((my - y0) / ROW_H) as usize;
            (k < st.shown.len() && k < st.top + ROWS).then_some(k)
        };
        let mut chosen = None;
        let mut pressed = false;
        let mut msg = MSG::default();
        loop {
            if CLOSE.get() {
                break;
            }
            if !unsafe { GetMessageW(&mut msg, None, 0, 0) }.as_bool() {
                unsafe { PostQuitMessage(msg.wParam.0 as i32) };
                break;
            }
            if msg.message == WM_QUIT {
                break;
            }
            if msg.hwnd != hwnd {
                if matches!(msg.message, WM_NCLBUTTONDOWN | WM_NCRBUTTONDOWN) {
                    break;
                }
                unsafe {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                continue;
            }
            let before = (st.sel, st.top, st.hover, st.query.len());
            match msg.message {
                WM_MOUSEMOVE => {
                    let (mx, my) = dip(msg.lParam);
                    st.hover = row_at(&st, mx, my);
                }
                WM_LBUTTONDOWN | WM_RBUTTONDOWN => {
                    let (mx, my) = dip(msg.lParam);
                    if mx < 0.0 || my < 0.0 || mx > look.w || my > h_dip {
                        break;
                    }
                    pressed = true;
                }
                WM_LBUTTONUP => {
                    let (mx, my) = dip(msg.lParam);
                    if pressed && let Some(k) = row_at(&st, mx, my) {
                        chosen = Some(st.shown[k]);
                        break;
                    }
                }
                WM_MOUSEWHEEL => {
                    let delta = ((msg.wParam.0 >> 16) & 0xFFFF) as i16 as i32;
                    st.top = scrolled(st.top, -delta * 3 / 120, st.shown.len(), ROWS);
                    st.hover = None;
                }
                WM_KEYDOWN => {
                    // Typed letters come as WM_CHAR.
                    unsafe {
                        let _ = TranslateMessage(&msg);
                    }
                    let key = msg.wParam.0 as u16;
                    let last = st.shown.len().saturating_sub(1);
                    match key {
                        k if k == VK_ESCAPE.0 => {
                            if st.query.is_empty() {
                                break;
                            }
                            st.query.clear();
                            st.refilter(entries);
                        }
                        k if k == VK_RETURN.0 => {
                            chosen = st.shown.get(st.sel).copied();
                            break;
                        }
                        k if k == VK_BACK.0 => {
                            if st.query.pop().is_some() {
                                st.refilter(entries);
                            }
                        }
                        k if k == VK_DOWN.0 => st.select(st.sel + 1),
                        k if k == VK_UP.0 => st.select(st.sel.saturating_sub(1)),
                        k if k == VK_NEXT.0 => st.select(st.sel + ROWS - 1),
                        k if k == VK_PRIOR.0 => st.select(st.sel.saturating_sub(ROWS - 1)),
                        k if k == VK_HOME.0 => st.select(0),
                        k if k == VK_END.0 => st.select(last),
                        _ => {}
                    }
                }
                WM_CHAR => {
                    if let Some(c) = char::from_u32(msg.wParam.0 as u32).filter(|c| !c.is_control()) {
                        st.query.push(c);
                        st.refilter(entries);
                    }
                }
                _ => {
                    unsafe {
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                    continue;
                }
            }
            if before != (st.sel, st.top, st.hover, st.query.len()) {
                draw(&visual, look, entries, marked, &st)?;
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

    fn list(words: &[&str]) -> Vec<Entry> {
        words.iter().map(|w| Entry { label: w.to_string(), words: w.to_string() }).collect()
    }

    #[test]
    fn every_typed_word_must_be_found_in_a_line() {
        let l = list(&["(UTC+06:00) Dhaka Bangladesh", "(UTC+06:00) Omsk", "(UTC+05:30) Chennai, Kolkata"]);
        assert_eq!(filter(&l, "dhaka"), vec![0]);
        assert_eq!(filter(&l, "+06"), vec![0, 1]);
        assert_eq!(filter(&l, "kol CHEN"), vec![2]);
        assert_eq!(filter(&l, ""), vec![0, 1, 2]);
        assert!(filter(&l, "tokyo").is_empty());
    }

    #[test]
    fn the_selected_line_stays_in_view_and_scrolling_stays_in_the_list() {
        assert_eq!(keep_in_view(5, 0, 12), 0);
        assert_eq!(keep_in_view(12, 0, 12), 1);
        assert_eq!(keep_in_view(3, 10, 12), 3);
        assert_eq!(scrolled(0, -3, 100, 12), 0);
        assert_eq!(scrolled(80, 30, 100, 12), 88);
        assert_eq!(scrolled(0, 5, 4, 12), 0);
    }
}
