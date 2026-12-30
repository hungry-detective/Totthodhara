//! The smart shelf: shaking the mouse (no button held) while typing brings
//! the newest copies in a small glass list right under the text cursor, so
//! one click pastes them where the words go. The list never takes the
//! keyboard: the app being typed in keeps it, and gets the paste.

use std::sync::Once;
use std::sync::atomic::{AtomicIsize, Ordering::SeqCst};

use windows::Foundation::Numerics::Vector2;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_USE_HOSTBACKDROPBRUSH, DwmSetWindowAttribute};
use windows::Win32::Graphics::Gdi::{ClientToScreen, MONITOR_DEFAULTTONEAREST, MonitorFromWindow};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, IDC_HAND, LoadCursorW, DestroyWindow, GUITHREADINFO, GetForegroundWindow, GetGUIThreadInfo, GetWindowThreadProcessId, HWND_TOPMOST, MA_NOACTIVATE,
    RegisterClassExW, SWP_NOACTIVATE, SWP_SHOWWINDOW, SendMessageW, SetWindowPos, WM_MOUSEACTIVATE, WNDCLASSEXW, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{BOOL, PCWSTR, Result, w};

use super::Card;
use crate::config::{Rgba, Theme};
use crate::layout::{RectF, RectI};
use crate::render::device::RenderDevice;
use crate::render::island::IslandVisual;
use crate::ui::painter::{Painter, TextCache, draw_on};

const CLASS: PCWSTR = w!("TotthodharaSmartShelf");

/// Sizes (DIP).
pub const W: f32 = 280.0;
pub const ROW_H: f32 = 34.0;
pub const PAD: f32 = 6.0;
const RADIUS: f32 = 14.0;
/// Between the text cursor and the list.
const GAP: f32 = 6.0;
/// How many copies it may show.
pub const MOST: usize = 8;

/// The app's window, which gets this window's mouse.
static OWNER: AtomicIsize = AtomicIsize::new(0);

/// The list's height for `n` copies (DIP).
pub fn height(n: usize) -> f32 {
    2.0 * PAD + n.max(1) as f32 * ROW_H
}

/// Where the list goes: just under `anchor` (the text cursor, screen px),
/// or above it when there is no room below; inside `work`.
pub fn place(anchor: RectI, work: RectI, n: usize, scale: f32) -> RectI {
    let px = |v: f32| (v * scale).round() as i32;
    let (w, h, gap) = (px(W), px(height(n)), px(GAP));
    let left = anchor.left.clamp(work.left, (work.right - w).max(work.left));
    let below = anchor.bottom + gap;
    let top = if below + h <= work.bottom { below } else { (anchor.top - gap - h).max(work.top) };
    RectI { left, top, right: left + w, bottom: top + h }
}

/// The room "Paste all" takes under the rows once copies are chosen (DIP).
pub const CHOSEN_H: f32 = 38.0;

/// Which row is under `y` (DIP), if any.
pub fn row_at(y: f32, n: usize) -> Option<usize> {
    let i = ((y - PAD) / ROW_H).floor();
    (y >= PAD && (i as usize) < n).then_some(i as usize)
}

/// What kind of thing has the keyboard, as UI Automation says.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Focus {
    /// A text box: one line or several.
    Edit,
    /// A whole document (Word, a page in a browser).
    Document,
    /// A cell of a spreadsheet, or a row of a list.
    Cell,
    Other,
}

/// Whether what has the keyboard takes typing. `editable`: its value can
/// be changed (none: it doesn't say); `caret`: Windows' own text cursor
/// blinks in the app. A web page is a document too, but read-only.
pub fn takes_typing(focus: Focus, editable: Option<bool>, caret: bool) -> bool {
    match focus {
        Focus::Edit => editable != Some(false),
        Focus::Document => editable == Some(true) || (editable.is_none() && caret),
        Focus::Cell => editable == Some(true),
        Focus::Other => false,
    }
}

/// Where the list goes when the field doesn't say where its cursor is:
/// under a one-line field; in a tall one at the pointer if it is inside,
/// else at the field's top left.
pub fn anchor_in(field: RectI, pointer: (i32, i32), scale: f32) -> RectI {
    let line = (28.0 * scale) as i32;
    if field.height() <= 2 * line {
        return field;
    }
    let (x, y) = pointer;
    if x >= field.left && x < field.right && y >= field.top && y < field.bottom {
        return RectI { left: x, top: y - line / 2, right: x + 1, bottom: y + line / 2 };
    }
    RectI { left: field.left, top: field.top, right: field.left + 1, bottom: field.top + line }
}

/// Where the list goes: at the text cursor, unless the last click in the
/// same window (screen px) was far from it. A spreadsheet's selected cell
/// shows no cursor, and the field it types into may be hidden elsewhere.
pub fn near_click(caret: RectI, click: Option<(i32, i32)>, scale: f32) -> RectI {
    let Some((x, y)) = click else { return caret };
    let far = (400.0 * scale) as i64;
    let (dx, dy) = ((caret.left - x) as i64, (caret.bottom - y) as i64);
    if dx * dx + dy * dy <= far * far {
        return caret;
    }
    let half = (12.0 * scale) as i32;
    RectI { left: x, top: y - half, right: x + 1, bottom: y + half }
}

/// Where the text cursor of the window in front is (screen px), only when
/// what has the keyboard really takes typing: a window merely in front, a
/// page being read, a button, isn't.
pub fn caret(pointer: (i32, i32), scale: f32) -> Option<RectI> {
    unsafe {
        let fg = GetForegroundWindow();
        if fg.is_invalid() {
            return None;
        }
        let mut pid = 0u32;
        let thread = GetWindowThreadProcessId(fg, Some(&mut pid));
        let mut info = GUITHREADINFO { cbSize: size_of::<GUITHREADINFO>() as u32, ..Default::default() };
        let system = if GetGUIThreadInfo(thread, &mut info).is_ok() && !info.hwndCaret.is_invalid() {
            let r = info.rcCaret;
            let mut a = POINT { x: r.left, y: r.top };
            let mut b = POINT { x: r.right, y: r.bottom };
            (ClientToScreen(info.hwndCaret, &mut a).as_bool() && ClientToScreen(info.hwndCaret, &mut b).as_bool() && (a.x, a.y) != (0, 0))
                .then(|| RectI { left: a.x, top: a.y, right: b.x.max(a.x + 1), bottom: b.y.max(a.y + 1) })
        } else {
            None
        };
        match focused_field(pid, system.is_some()) {
            Some(field) => system.or(field.caret).or_else(|| {
                let focus = if info.hwndFocus.is_invalid() { fg } else { info.hwndFocus };
                accessible_caret(focus).filter(|c| c.left >= field.rect.left - 4 && c.left <= field.rect.right + 4)
            }).or(Some(anchor_in(field.rect, pointer, scale))),
            // UI Automation can't be asked: Windows' own cursor still says.
            None if !uia_works() => system,
            None => None,
        }
    }
}

struct Field {
    rect: RectI,
    caret: Option<RectI>,
}

thread_local! {
    static UIA: std::cell::RefCell<Option<windows::Win32::UI::Accessibility::IUIAutomation>> = const { std::cell::RefCell::new(None) };
}

fn uia() -> Option<windows::Win32::UI::Accessibility::IUIAutomation> {
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
    UIA.with(|u| {
        let mut u = u.borrow_mut();
        if u.is_none() {
            *u = unsafe { CoCreateInstance(&windows::Win32::UI::Accessibility::CUIAutomation, None, CLSCTX_INPROC_SERVER) }.ok();
        }
        u.clone()
    })
}

fn uia_works() -> bool {
    uia().is_some()
}

/// The field that has the keyboard in process `pid`, if it takes typing.
fn focused_field(pid: u32, system_caret: bool) -> Option<Field> {
    use windows::Win32::UI::Accessibility::*;
    unsafe {
        let el = uia()?.GetFocusedElement().ok()?;
        if el.CurrentProcessId().ok()? as u32 != pid {
            return None;
        }
        let focus = match el.CurrentControlType().ok()? {
            t if t == UIA_EditControlTypeId => Focus::Edit,
            t if t == UIA_DocumentControlTypeId => Focus::Document,
            t if t == UIA_DataItemControlTypeId => Focus::Cell,
            _ => Focus::Other,
        };
        let editable = el.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId).ok().and_then(|v| v.CurrentIsReadOnly().ok()).map(|r| !r.as_bool());
        if !takes_typing(focus, editable, system_caret) {
            return None;
        }
        let r = el.CurrentBoundingRectangle().ok()?;
        let rect = RectI { left: r.left, top: r.top, right: r.right, bottom: r.bottom };
        Some(Field { rect, caret: text_caret(&el) })
    }
}

/// The caret as a text field tells UI Automation (browsers, new apps).
fn text_caret(el: &windows::Win32::UI::Accessibility::IUIAutomationElement) -> Option<RectI> {
    use windows::Win32::System::Ole::{SafeArrayAccessData, SafeArrayDestroy, SafeArrayGetUBound, SafeArrayUnaccessData};
    use windows::Win32::UI::Accessibility::*;
    unsafe {
        let tp: IUIAutomationTextPattern2 = el.GetCurrentPatternAs(UIA_TextPattern2Id).ok()?;
        let mut active = windows::core::BOOL(0);
        let range = tp.GetCaretRange(&mut active).ok()?;
        let rects = |range: &IUIAutomationTextRange| -> Option<Vec<f64>> {
            let sa = range.GetBoundingRectangles().ok()?;
            if sa.is_null() {
                return None;
            }
            let hi = SafeArrayGetUBound(sa, 1).unwrap_or(-1);
            let mut out = Vec::new();
            let mut data: *mut core::ffi::c_void = core::ptr::null_mut();
            if hi >= 3 && SafeArrayAccessData(sa, &mut data).is_ok() {
                out = std::slice::from_raw_parts(data as *const f64, (hi + 1) as usize).to_vec();
                let _ = SafeArrayUnaccessData(sa);
            }
            let _ = SafeArrayDestroy(sa);
            (out.len() >= 4).then_some(out)
        };
        // An empty range often has no rectangle: the character after it does.
        let v = rects(&range).or_else(|| {
            let wide = range.Clone().ok()?;
            wide.ExpandToEnclosingUnit(TextUnit_Character).ok()?;
            rects(&wide)
        })?;
        let (x, y, h) = (v[0] as i32, v[1] as i32, v[3].max(1.0) as i32);
        ((x, y) != (0, 0)).then_some(RectI { left: x, top: y, right: x + 1, bottom: y + h })
    }
}

/// The caret as accessibility tools see it (browsers, Office, many others).
fn accessible_caret(hwnd: HWND) -> Option<RectI> {
    use windows::Win32::UI::Accessibility::{AccessibleObjectFromWindow, IAccessible};
    use windows::Win32::System::Variant::VARIANT;
    use windows::core::Interface;
    const OBJID_CARET: i32 = -8;
    unsafe {
        let mut obj: *mut core::ffi::c_void = core::ptr::null_mut();
        AccessibleObjectFromWindow(hwnd, OBJID_CARET as u32, &IAccessible::IID, &mut obj).ok()?;
        if obj.is_null() {
            return None;
        }
        let acc = IAccessible::from_raw(obj);
        let (mut x, mut y, mut w, mut h) = (0, 0, 0, 0);
        acc.accLocation(&mut x, &mut y, &mut w, &mut h, &VARIANT::from(0i32)).ok()?;
        (h > 0 && (x, y) != (0, 0)).then_some(RectI { left: x, top: y, right: x + w.max(1), bottom: y + h })
    }
}

fn register_class() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| unsafe {
        let Ok(instance) = GetModuleHandleW(None) else { return };
        // A hand: each row is something to click.
        let hand = LoadCursorW(None, IDC_HAND).unwrap_or_default();
        let wc = WNDCLASSEXW { cbSize: size_of::<WNDCLASSEXW>() as u32, lpfnWndProc: Some(wndproc), hInstance: instance.into(), hCursor: hand, lpszClassName: CLASS, ..Default::default() };
        RegisterClassExW(&wc);
    });
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // A click must leave the keyboard with the app being typed in.
    if msg == WM_MOUSEACTIVATE {
        return LRESULT(MA_NOACTIVATE as isize);
    }
    let owner = OWNER.load(SeqCst);
    if owner != 0 && ((0x0200..=0x020E).contains(&msg) || msg == 0x02A3) {
        let packed = (wp.0 & 0xFFFF_0000) | msg as usize;
        return unsafe { SendMessageW(HWND(owner as *mut _), crate::events::WM_APP_SMART, Some(WPARAM(packed)), Some(lp)) };
    }
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

pub struct Smart {
    pub hwnd: HWND,
    visual: IslandVisual,
    pub scale: f32,
    pub rect: RectI,
    pub cards: Vec<Card>,
    pub hover: Option<usize>,
    pub tracking: bool,
    /// The window being typed in, which gets the paste.
    pub target: HWND,
    /// When it came (ms) and whether the pointer has been on it.
    pub since: u64,
    pub visited: bool,
    /// Looks that found the pointer far from it.
    pub away: u8,
    /// Its right-click menu is open.
    pub menu: bool,
    /// Chosen with Shift, in the order of the clicks.
    pub chosen: Vec<u64>,
    /// "Paste all", and the way out of choosing (DIP).
    pub bar: Option<(RectF, RectF)>,
}

impl Smart {
    pub fn open(dev: &RenderDevice, theme: &Theme, owner: HWND, cards: Vec<Card>, rect: RectI, scale: f32, target: HWND, now: u64) -> Result<Smart> {
        register_class();
        OWNER.store(owner.0 as isize, SeqCst);
        let ex = WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP;
        let (w, h) = (rect.width(), rect.height());
        let hwnd = unsafe { CreateWindowExW(ex, CLASS, w!("Totthodhara smart shelf"), WS_POPUP, rect.left, rect.top, w, h, None, None, Some(GetModuleHandleW(None)?.into()), None)? };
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
            visual.pop(Vector2 { x: 0.0, y: 0.0 }, true)?;
            Ok(visual)
        })();
        match built {
            Ok(visual) => Ok(Smart { hwnd, visual, scale, rect, cards, hover: None, tracking: false, target, since: now, visited: false, away: 0, menu: false, chosen: Vec::new(), bar: None }),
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
        if let Err(e) = self.fit(dev) {
            crate::log::debug(&format!("smart shelf resize failed: {e}"));
        }
        let (cards, hover, chosen) = (&self.cards, self.hover, &self.chosen);
        let mut bar = None;
        let res = draw_on(self.visual.content_surface(), &dev.dwrite, cache, theme, self.scale, |p| bar = paint(p, cards, hover, chosen, theme));
        self.bar = bar;
        if let Err(e) = res {
            crate::log::debug(&format!("smart shelf draw failed: {e}"));
        }
    }

    /// Makes it as tall as its rows, and the button when copies are chosen.
    /// It grows down, or up where the screen ends.
    fn fit(&mut self, dev: &RenderDevice) -> Result<()> {
        let extra = if self.chosen.is_empty() { 0.0 } else { CHOSEN_H };
        let h = ((height(self.cards.len()) + extra) * self.scale).round() as i32;
        let r = self.rect;
        if (h - r.height()).abs() <= 1 {
            return Ok(());
        }
        let screen = crate::monitors::info_for(unsafe { MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTONEAREST) }).map(|m| crate::monitors::work_area(m.rect).unwrap_or(m.rect));
        let top = screen.map_or(r.top, |s| r.top.min(s.bottom - h).max(s.top));
        self.rect = RectI { top, bottom: top + h, ..r };
        let (w, hf) = (r.width() as f32, h as f32);
        self.visual.resize_content(dev, w, hf)?;
        self.visual.set_shape(Vector2 { x: w, y: hf }, Vector2 { x: 0.0, y: 0.0 }, RADIUS * self.scale, None, 0.0, false)?;
        unsafe { SetWindowPos(self.hwnd, Some(HWND_TOPMOST), r.left, top, r.width(), h, SWP_NOACTIVATE) }
    }

    /// Whether the pointer (screen px) is near the list.
    pub fn near(&self, x: i32, y: i32) -> bool {
        let m = (48.0 * self.scale) as i32;
        let r = self.rect;
        x >= r.left - m && x < r.right + m && y >= r.top - m && y < r.bottom + m
    }
}

/// The copies, one a row, numbered as on the bar; the one under the
/// pointer is lit, chosen ones are marked. Where "Paste all" and the way
/// out are, once there are any.
fn paint(p: &mut Painter, cards: &[Card], hover: Option<usize>, chosen: &[u64], theme: &Theme) -> Option<(RectF, RectF)> {
    for (i, c) in cards.iter().enumerate() {
        let r = RectF { x: PAD, y: PAD + i as f32 * ROW_H, w: W - 2.0 * PAD, h: ROW_H - 4.0 };
        if hover == Some(i) {
            p.round_rect(r, 9.0, Rgba(theme.accent.0, theme.accent.1, theme.accent.2, 0x40));
        }
        super::draw_card(p, r, i + 1, c, theme, false);
        if let Some(n) = chosen.iter().position(|id| *id == c.id) {
            crate::clipboard::panel::draw_chosen(p, r, 9.0, n + 1);
        }
    }
    let y = PAD + cards.len() as f32 * ROW_H + 2.0;
    (!chosen.is_empty()).then(|| crate::clipboard::panel::draw_paste_bar(p, RectF { x: PAD, y, w: W - 2.0 * PAD, h: CHOSEN_H }, chosen.len()))
}

impl Drop for Smart {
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
    fn the_list_sits_under_the_text_cursor_or_above_it_near_the_foot() {
        let work = RectI { left: 0, top: 0, right: 1920, bottom: 1040 };
        let caret = RectI { left: 400, top: 300, right: 401, bottom: 320 };
        let r = place(caret, work, 5, 1.0);
        assert_eq!((r.left, r.top), (400, 326));
        assert_eq!(r.height(), height(5) as i32);
        let low = RectI { left: 1900, top: 1000, right: 1901, bottom: 1020 };
        let r = place(low, work, 5, 1.0);
        assert_eq!(r.bottom, 1000 - 6, "above it when there's no room below");
        assert_eq!(r.right, 1920, "and kept on the screen");
    }

    #[test]
    fn only_a_field_that_takes_typing_brings_it() {
        assert!(takes_typing(Focus::Edit, None, false), "a text box");
        assert!(!takes_typing(Focus::Edit, Some(false), true), "a read-only one");
        assert!(takes_typing(Focus::Document, None, true), "Word: its own cursor blinks");
        assert!(!takes_typing(Focus::Document, None, false), "a page being read");
        assert!(!takes_typing(Focus::Document, Some(false), true));
        assert!(takes_typing(Focus::Cell, Some(true), false), "a spreadsheet's cell");
        assert!(!takes_typing(Focus::Cell, None, false), "a row of a list");
        assert!(!takes_typing(Focus::Other, Some(true), true), "a button or a window");
    }

    #[test]
    fn a_far_click_wins_over_a_cursor_hidden_elsewhere() {
        let caret = RectI { left: 10, top: 10, right: 11, bottom: 30 };
        assert_eq!(near_click(caret, None, 1.0), caret);
        assert_eq!(near_click(caret, Some((60, 40)), 1.0), caret, "a click near it: the cursor");
        let cell = near_click(caret, Some((900, 700)), 1.0);
        assert_eq!((cell.left, cell.bottom), (900, 712), "the cell clicked");
    }

    #[test]
    fn without_a_cursor_the_list_goes_by_the_field() {
        let one_line = RectI { left: 100, top: 500, right: 600, bottom: 530 };
        assert_eq!(anchor_in(one_line, (0, 0), 1.0), one_line, "under a one-line field");
        let tall = RectI { left: 100, top: 100, right: 900, bottom: 800 };
        assert_eq!(anchor_in(tall, (300, 400), 1.0).left, 300, "at the pointer inside a tall one");
        assert_eq!(anchor_in(tall, (5, 5), 1.0).top, 100, "else at its top");
    }

    #[test]
    fn rows_are_found_under_the_pointer() {
        assert_eq!(row_at(PAD + 1.0, 3), Some(0));
        assert_eq!(row_at(PAD + ROW_H * 2.5, 3), Some(2));
        assert_eq!(row_at(PAD + ROW_H * 3.5, 3), None);
        assert_eq!(row_at(1.0, 3), None);
    }

    #[test]
    #[ignore = "a picture to look at"]
    fn picture_smart_shelf() {
        use crate::clipboard::store::ClipKind;
        let theme = Theme::default();
        let card = |id: u64, kind, label: &str| Card { id, kind, label: label.into(), text: None, pinned: false, private: false, thumb: None, image: None, files: Vec::new() };
        let cards = vec![
            card(1, ClipKind::Text, "15 December 2026"),
            card(2, ClipKind::Link, "https://example.com/report"),
            card(3, ClipKind::Text, "See you at the station at six"),
            card(4, ClipKind::Files, "Quarterly report.docx"),
            Card { private: true, ..card(5, ClipKind::Text, "••••••••") },
        ];
        let h = height(cards.len());
        crate::ui::painter::shot::take("smart_shelf", W as u32, h as u32, |p| {
            p.round_rect(RectF { x: 0.0, y: 0.0, w: W, h }, RADIUS, Rgba(0x20, 0x22, 0x28, 0xFF));
            paint(p, &cards, Some(1), &[], &theme);
        });
        crate::ui::painter::shot::take("smart_shelf_choosing", W as u32, (h + CHOSEN_H) as u32, |p| {
            p.round_rect(RectF { x: 0.0, y: 0.0, w: W, h: h + CHOSEN_H }, RADIUS, Rgba(0x20, 0x22, 0x28, 0xFF));
            paint(p, &cards, None, &[3, 1], &theme);
        });
    }
}
