//! The drop shelf: a small glass square at the side of the screen that
//! comes when the mouse is shaken while something is dragged. What is
//! dropped on it waits there, as a stack, until it is dragged out again in
//! one go; then the shelf goes. Only paths and text are kept: the files stay
//! where they are, and whatever they are dropped on copies or moves them.

use std::sync::Once;
use std::sync::atomic::{AtomicIsize, Ordering::SeqCst};

use windows::Foundation::Numerics::Vector2;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Direct2D::ID2D1Bitmap1;
use windows::Win32::Graphics::Dwm::{DWMWA_USE_HOSTBACKDROPBRUSH, DwmSetWindowAttribute};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Ole::RevokeDragDrop;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, HWND_TOPMOST, MA_NOACTIVATE, RegisterClassExW, SWP_NOACTIVATE, SWP_SHOWWINDOW, SendMessageW, SetWindowPos,
    WM_MOUSEACTIVATE, WNDCLASSEXW, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{BOOL, PCWSTR, Result, w};

use crate::config::{Rgba, Theme};
use crate::i18n::{tr, trf};
use crate::layout::{RectF, RectI};
use crate::render::device::RenderDevice;
use crate::render::island::IslandVisual;
use crate::ui::painter::{Align, Painter, TextCache, TextStyle, draw_on};

const CLASS: PCWSTR = w!("TotthodharaDropShelf");

/// Sizes (DIP).
pub const W: f32 = 140.0;
pub const H: f32 = 164.0;
const RADIUS: f32 = 18.0;
/// From the screen's side.
const MARGIN: f32 = 14.0;
const CLOSE: f32 = 24.0;
/// How far a press moves before it is a drag (DIP).
pub const DRAG_DIP: f32 = 5.0;

/// The app's window, which gets this window's mouse.
static OWNER: AtomicIsize = AtomicIsize::new(0);

/// What waits on the shelf.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Held {
    pub files: Vec<String>,
    pub texts: Vec<String>,
}

impl Held {
    /// Adds what was dropped; a path already there is not added twice.
    pub fn add(&mut self, files: Vec<String>, text: Option<String>) {
        for f in files {
            if !self.files.iter().any(|g| g.eq_ignore_ascii_case(&f)) {
                self.files.push(f);
            }
        }
        if let Some(t) = text.filter(|t| !t.trim().is_empty()) {
            self.texts.push(t);
        }
    }

    pub fn count(&self) -> usize {
        self.files.len() + self.texts.len()
    }

    pub fn is_empty(&self) -> bool {
        self.count() == 0
    }

    /// Files moved or deleted elsewhere since are let go.
    pub fn forget_missing(&mut self, exists: impl Fn(&str) -> bool) {
        self.files.retain(|f| exists(f));
    }

    /// The name the stack shows: the newest thing on it.
    pub fn top_name(&self) -> String {
        if let Some(t) = self.texts.last().filter(|_| self.files.is_empty()) {
            return t.split_whitespace().collect::<Vec<_>>().join(" ");
        }
        self.files.last().map(|f| f.rsplit(['\\', '/']).find(|s| !s.is_empty()).unwrap_or(f).to_string()).unwrap_or_default()
    }

    /// What a drag out carries: the files, or else the text.
    pub fn text_out(&self) -> String {
        self.texts.join("\n")
    }
}

/// Where the shelf goes: at the `right` (or left) side of `work`, halfway
/// down.
pub fn place(work: RectI, right: bool, scale: f32) -> RectI {
    let px = |v: f32| (v * scale).round() as i32;
    let (w, h) = (px(W), px(H));
    let left = if right { work.right - px(MARGIN) - w } else { work.left + px(MARGIN) };
    let top = work.top + (work.height() - h) / 2;
    RectI { left, top, right: left + w, bottom: top + h }
}

/// The × in its corner (DIP).
pub fn close_rect() -> RectF {
    RectF { x: W - CLOSE - 8.0, y: 8.0, w: CLOSE, h: CLOSE }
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
    // Mouse and leave go to the app.
    if owner != 0 && ((0x0200..=0x020E).contains(&msg) || msg == 0x02A3) {
        let packed = (wp.0 & 0xFFFF_0000) | msg as usize;
        return unsafe { SendMessageW(HWND(owner as *mut _), crate::events::WM_APP_DROPSHELF, Some(WPARAM(packed)), Some(lp)) };
    }
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

pub struct DropShelf {
    pub hwnd: HWND,
    visual: IslandVisual,
    pub scale: f32,
    pub held: Held,
    /// Something is dragged over it.
    pub over: bool,
    pub over_close: bool,
    /// Where the left button went down (DIP), until it is a drag.
    pub press: Option<(f32, f32)>,
    pub tracking: bool,
    /// The newest file's icon.
    icon: Option<(String, ID2D1Bitmap1)>,
}

impl DropShelf {
    pub fn open(dev: &RenderDevice, theme: &Theme, owner: HWND, tx: crate::events::EventSender, rect: RectI, scale: f32) -> Result<DropShelf> {
        register_class();
        OWNER.store(owner.0 as isize, SeqCst);
        let ex = WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP;
        let (w, h) = (rect.width(), rect.height());
        let hwnd = unsafe { CreateWindowExW(ex, CLASS, w!("Totthodhara drop shelf"), WS_POPUP, rect.left, rect.top, w, h, None, None, Some(GetModuleHandleW(None)?.into()), None)? };
        let built = (|| {
            let on = BOOL(1);
            unsafe {
                let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_HOSTBACKDROPBRUSH, (&on as *const BOOL).cast(), size_of::<BOOL>() as u32);
            }
            let mut visual = IslandVisual::new(dev, hwnd)?;
            visual.set_theme(theme)?;
            visual.resize_content(dev, w as f32, h as f32)?;
            visual.set_shape(Vector2 { x: w as f32, y: h as f32 }, Vector2 { x: 0.0, y: 0.0 }, RADIUS * scale, None, 0.0, false)?;
            super::drop::accept_shelf(hwnd, tx);
            unsafe { SetWindowPos(hwnd, Some(HWND_TOPMOST), rect.left, rect.top, w, h, SWP_SHOWWINDOW | SWP_NOACTIVATE)? };
            visual.pop(Vector2 { x: w as f32 / 2.0, y: h as f32 / 2.0 }, true)?;
            Ok(visual)
        })();
        match built {
            Ok(visual) => Ok(DropShelf { hwnd, visual, scale, held: Held::default(), over: false, over_close: false, press: None, tracking: false, icon: None }),
            Err(e) => {
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
                Err(e)
            }
        }
    }

    pub fn dip(&self, lp: LPARAM) -> (f32, f32) {
        ((lp.0 & 0xFFFF) as i16 as f32 / self.scale, ((lp.0 >> 16) & 0xFFFF) as i16 as f32 / self.scale)
    }

    pub fn draw(&mut self, dev: &RenderDevice, cache: &TextCache, theme: &Theme) {
        // The newest file's own icon, made once per file.
        let newest = self.held.files.last().cloned();
        if newest.as_deref() != self.icon.as_ref().map(|(p, _)| p.as_str()) {
            self.icon = None;
        }
        let want_icon = self.icon.is_none().then_some(newest).flatten();
        let held = self.held.clone();
        let (over, over_close) = (self.over, self.over_close);
        let mut made = None;
        let icon = self.icon.as_ref().map(|(_, b)| b.clone());
        let res = draw_on(self.visual.content_surface(), &dev.dwrite, cache, theme, self.scale, |p| {
            let icon = icon.or_else(|| {
                let path = want_icon.as_ref()?;
                let (w, h, px) = crate::taskbar::icons::icon_pixels(path, 64).ok()?;
                let b = p.bitmap_from(w, h, &px)?;
                made = Some((path.clone(), b.clone()));
                Some(b)
            });
            paint(p, &held, theme, over, over_close, icon.as_ref());
        });
        if let Some(m) = made {
            self.icon = Some(m);
        }
        if let Err(e) = res {
            crate::log::debug(&format!("drop shelf draw failed: {e}"));
        }
    }
}

fn faint(c: Rgba, a: u8) -> Rgba {
    Rgba(c.0, c.1, c.2, a)
}

/// The shelf: a dashed-looking place to drop on while empty, else a stack of
/// tiles with the newest in front, its name and how many there are.
fn paint(p: &mut Painter, held: &Held, theme: &Theme, over: bool, over_close: bool, icon: Option<&ID2D1Bitmap1>) {
    let tile = RectF { x: (W - 84.0) / 2.0, y: 34.0, w: 84.0, h: 76.0 };
    if held.is_empty() {
        let edge = RectF { x: 10.0, y: 10.0, w: W - 20.0, h: H - 20.0 };
        p.round_rect_stroke(edge, RADIUS - 8.0, if over { 2.0 } else { 1.4 }, faint(theme.text, if over { 0x90 } else { 0x48 }));
        if over {
            p.round_rect(edge, RADIUS - 8.0, faint(theme.accent, 0x30));
        }
        p.icon('\u{E896}', RectF { x: 0.0, y: 40.0, w: W, h: 40.0 }, 28.0, theme.text);
        let st = TextStyle { size: 13.0, weight: 600, color: theme.text, align: Align::Center, ..TextStyle::default() };
        p.text(tr("Drop here"), RectF { x: 12.0, y: 92.0, w: W - 24.0, h: 20.0 }, &st);
        return;
    }
    if over {
        p.round_rect(RectF { x: 6.0, y: 6.0, w: W - 12.0, h: H - 12.0 }, RADIUS - 4.0, faint(theme.accent, 0x28));
    }
    // Tiles behind the front one, a little up and aside, like a pile.
    let behind = held.count().min(3) - 1;
    for k in (1..=behind).rev() {
        let d = k as f32 * 5.0;
        let r = RectF { x: tile.x + d, y: tile.y - d, ..tile };
        p.round_rect(r, 10.0, faint(theme.text, 0x10 + 0x08 * (3 - k as u8)));
        p.round_rect_stroke(r, 10.0, 1.0, faint(theme.text, 0x30));
    }
    p.round_rect(RectF { x: tile.x + 1.0, y: tile.y + 2.0, ..tile }, 10.0, Rgba(0, 0, 0, 0x40));
    p.round_rect(tile, 10.0, faint(theme.text, 0x24));
    p.round_rect_stroke(tile, 10.0, 1.0, faint(theme.text, 0x50));
    let mid = RectF { x: tile.x + (tile.w - 40.0) / 2.0, y: tile.y + (tile.h - 40.0) / 2.0, w: 40.0, h: 40.0 };
    match icon {
        Some(b) => p.image(b, mid, 0.0),
        None => {
            let g = if held.files.is_empty() { '\u{E8D2}' } else { '\u{E8A5}' };
            p.icon(g, mid, 26.0, theme.text);
        }
    }
    let name = TextStyle { size: 12.0, weight: 600, color: theme.text, align: Align::Center, ..TextStyle::default() };
    p.text(&held.top_name(), RectF { x: 10.0, y: tile.y + tile.h + 10.0, w: W - 20.0, h: 17.0 }, &name);
    let n = held.count();
    let sub = TextStyle { size: 11.0, color: theme.subtext, align: Align::Center, ..TextStyle::default() };
    let words = if n == 1 { tr("Drag it out").to_string() } else { trf("{} items: drag them out", &[&n.to_string()]) };
    p.text(&words, RectF { x: 8.0, y: tile.y + tile.h + 28.0, w: W - 16.0, h: 16.0 }, &sub);
    // The ×, which lets everything go.
    let c = close_rect();
    if over_close {
        p.round_rect(c, CLOSE / 2.0, faint(theme.text, 0x22));
    }
    p.icon('\u{E711}', c, 10.0, faint(theme.text, if over_close { 0xFF } else { 0xA0 }));
}

impl Drop for DropShelf {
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

    #[test]
    fn a_path_dropped_twice_is_held_once() {
        let mut h = Held::default();
        h.add(vec![r"C:\a\x.txt".into()], None);
        h.add(vec![r"c:\A\X.TXT".into(), r"C:\a\y.txt".into()], Some("  ".into()));
        assert_eq!(h.files.len(), 2);
        assert_eq!(h.count(), 2, "blank text is nothing");
        assert_eq!(h.top_name(), "y.txt");
    }

    #[test]
    fn text_alone_shows_its_words_on_one_line() {
        let mut h = Held::default();
        h.add(Vec::new(), Some("hello\n  world".into()));
        assert_eq!(h.top_name(), "hello world");
        assert_eq!(h.text_out(), "hello\n  world");
    }

    #[test]
    fn files_gone_elsewhere_are_let_go() {
        let mut h = Held::default();
        h.add(vec!["C:\\a".into(), "C:\\b".into()], None);
        h.forget_missing(|p| p == "C:\\b");
        assert_eq!(h.files, ["C:\\b"]);
    }

    #[test]
    fn the_shelf_sits_halfway_down_the_chosen_side() {
        let work = RectI { left: 0, top: 0, right: 1920, bottom: 1040 };
        let r = place(work, true, 1.0);
        assert_eq!(r.right, 1920 - 14);
        assert_eq!(r.top, (1040 - 164) / 2);
        assert_eq!(place(work, false, 2.0).left, 28);
    }

    #[test]
    #[ignore = "a picture to look at"]
    fn picture_drop_shelf() {
        use crate::ui::painter::shot;
        let theme = Theme::default();
        let mut h = Held::default();
        h.add(vec![r"C:\Users\me\Pictures\holiday.jpg".into(), r"C:\Users\me\Documents\Quarterly report.docx".into()], None);
        h.add(Vec::new(), Some("note".into()));
        shot::take("drop_shelf", W as u32, H as u32, |p| {
            p.round_rect(RectF { x: 0.0, y: 0.0, w: W, h: H }, RADIUS, Rgba(0x20, 0x22, 0x28, 0xFF));
            paint(p, &h, &theme, false, false, None);
        });
        shot::take("drop_shelf_empty", W as u32, H as u32, |p| {
            p.round_rect(RectF { x: 0.0, y: 0.0, w: W, h: H }, RADIUS, Rgba(0x20, 0x22, 0x28, 0xFF));
            paint(p, &Held::default(), &theme, true, false, None);
        });
    }
}
