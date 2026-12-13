//! The preview above a shelf card the pointer rests on: the picture larger,
//! the whole text, or the files' names. Glass like the dock's tips; it never
//! takes focus or the pointer.

use std::sync::Once;

use windows::Foundation::Numerics::Vector2;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Direct2D::ID2D1Bitmap1;
use windows::Win32::Graphics::Dwm::{DWMWA_USE_HOSTBACKDROPBRUSH, DwmSetWindowAttribute};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, HTTRANSPARENT, HWND_TOPMOST, RegisterClassExW, SWP_NOACTIVATE, SWP_SHOWWINDOW,
    SetWindowPos, WM_NCHITTEST, WNDCLASSEXW, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::{BOOL, PCWSTR, Result, w};

use crate::config::Theme;
use crate::layout::{RectF, RectI};
use crate::render::device::RenderDevice;
use crate::render::island::IslandVisual;
use crate::ui::painter::{TextCache, TextStyle, draw_on};

const CLASS: PCWSTR = w!("TotthodharaShelfPeek");

/// Sizes (DIP).
const W: f32 = 320.0;
const PAD: f32 = 10.0;
const RADIUS: f32 = 12.0;
const PIC_MAX_H: f32 = 220.0;
const TEXT: f32 = 13.0;
const LINE_H: f32 = 18.0;
const MAX_LINES: usize = 10;
const CAPTION_H: f32 = 22.0;
/// Gap above the card.
const GAP: f32 = 8.0;
/// How long the pointer rests on a card before its preview shows (ms).
pub const DWELL_MS: u32 = 450;
/// The largest picture decoded for a preview (px).
pub const PIC_PX: u32 = 640;

/// What a preview shows.
pub enum Look {
    Picture(ID2D1Bitmap1, String),
    Text(String),
}

/// Lines of `text` as they wrap at about `per_line` characters: how many
/// rows it takes, at most `MAX_LINES`.
pub fn rows(text: &str, per_line: usize) -> usize {
    let per_line = per_line.max(1);
    let n: usize = text.lines().map(|l| l.chars().count().div_ceil(per_line).max(1)).sum();
    n.clamp(1, MAX_LINES)
}

/// The text a preview shows: the first lines, without runs of blank ones.
pub fn shown_text(text: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    for l in text.lines().map(str::trim_end) {
        if l.trim().is_empty() && out.last().is_none_or(|p| p.trim().is_empty()) {
            continue;
        }
        out.push(l);
        if out.len() >= MAX_LINES {
            break;
        }
    }
    let s: String = out.join("\n");
    if s.chars().count() > 900 { s.chars().take(900).collect::<String>() + "\u{2026}" } else { s }
}

pub struct Peek {
    hwnd: HWND,
    _visual: IslandVisual,
}

fn register_class() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| unsafe {
        let Ok(instance) = GetModuleHandleW(None) else { return };
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: instance.into(),
            lpszClassName: CLASS,
            ..Default::default()
        };
        RegisterClassExW(&wc);
    });
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_NCHITTEST {
        return LRESULT(HTTRANSPARENT as isize);
    }
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

impl Peek {
    /// Opens above `anchor` (screen px) inside `screen`.
    pub fn open(dev: &RenderDevice, cache: &TextCache, theme: &Theme, look: &Look, anchor: RectI, screen: RectI, scale: f32) -> Result<Peek> {
        register_class();
        let s = scale;
        let px = |v: f32| (v * s).round() as i32;
        let inner = W - 2.0 * PAD;
        let body_h = match look {
            Look::Picture(b, _) => {
                let p = unsafe { b.GetPixelSize() };
                let (bw, bh) = (p.width.max(1) as f32, p.height.max(1) as f32);
                (inner * bh / bw).min(PIC_MAX_H) + CAPTION_H
            }
            Look::Text(t) => rows(t, (inner / (TEXT * 0.52)) as usize) as f32 * LINE_H,
        };
        let h_dip = body_h + 2.0 * PAD;
        let (w, h) = (px(W), px(h_dip));
        let ex = WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT | WS_EX_NOREDIRECTIONBITMAP;
        let hwnd = unsafe { CreateWindowExW(ex, CLASS, w!("Totthodhara preview"), WS_POPUP, 0, 0, w, h, None, None, Some(GetModuleHandleW(None)?.into()), None)? };
        let built = (|| {
            let on = BOOL(1);
            unsafe {
                let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_HOSTBACKDROPBRUSH, (&on as *const BOOL).cast(), size_of::<BOOL>() as u32);
            }
            let mut visual = IslandVisual::new(dev, hwnd)?;
            visual.set_theme(theme)?;
            visual.resize_content(dev, w as f32, h as f32)?;
            draw_on(visual.content_surface(), &dev.dwrite, cache, theme, s, |p| match look {
                Look::Picture(b, caption) => {
                    let ph = body_h - CAPTION_H;
                    let sz = unsafe { b.GetPixelSize() };
                    let (bw, bh) = (sz.width.max(1) as f32, sz.height.max(1) as f32);
                    // Contained, not cropped: the whole picture shows.
                    let k = (inner / bw).min(ph / bh);
                    let (dw, dh) = (bw * k, bh * k);
                    p.image(b, RectF { x: PAD + (inner - dw) / 2.0, y: PAD + (ph - dh) / 2.0, w: dw, h: dh }, 6.0);
                    let st = TextStyle { size: 12.0, weight: 600, color: theme.subtext, mono: true, ..TextStyle::default() };
                    p.text(caption, RectF { x: PAD, y: PAD + ph + 4.0, w: inner, h: CAPTION_H - 4.0 }, &st);
                }
                Look::Text(t) => {
                    let st = TextStyle { size: TEXT, color: theme.text, ellipsis: false, ..TextStyle::default() };
                    if let Some(l) = p.lines(t, inner, &st) {
                        p.push_clip(RectF { x: PAD, y: PAD, w: inner, h: body_h });
                        p.draw_lines(&l, PAD, PAD, theme.text);
                        p.pop_clip();
                    }
                }
            })?;
            visual.set_shape(Vector2 { x: w as f32, y: h as f32 }, Vector2 { x: 0.0, y: 0.0 }, RADIUS * s, None, 0.0, false)?;
            let x = ((anchor.left + anchor.right - w) / 2).clamp(screen.left + px(GAP), screen.right - px(GAP) - w);
            let y = (anchor.top - px(GAP) - h).max(screen.top);
            let cx = ((anchor.left + anchor.right) / 2 - x) as f32;
            visual.pop(Vector2 { x: cx.clamp(0.0, w as f32), y: h as f32 }, true)?;
            unsafe { SetWindowPos(hwnd, Some(HWND_TOPMOST), x, y, w, h, SWP_SHOWWINDOW | SWP_NOACTIVATE)? };
            Ok(visual)
        })();
        match built {
            Ok(visual) => Ok(Peek { hwnd, _visual: visual }),
            Err(e) => {
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
                Err(e)
            }
        }
    }
}

impl Drop for Peek {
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
    fn long_lines_take_more_rows_up_to_a_limit() {
        assert_eq!(rows("short", 40), 1);
        assert_eq!(rows(&"x".repeat(85), 40), 3);
        assert_eq!(rows(&"line\n".repeat(30), 40), MAX_LINES);
    }

    #[test]
    fn blank_runs_are_dropped_from_the_preview() {
        assert_eq!(shown_text("a\n\n\n\nb\n"), "a\n\nb");
        assert_eq!(shown_text("\n\nfirst"), "first");
    }
}
