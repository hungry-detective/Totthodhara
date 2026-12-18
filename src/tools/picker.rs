//! Picking what a screenshot shows: the screen stands still and dark, and
//! the part under the pointer (an area, a window or a whole screen, as the
//! bar at the top says) is bright. With Quick markup on, the part then stays
//! for marking up from a bar below it: pen, highlighter, eraser, arrow,
//! line, box, ellipse, text; shapes can be picked up again, moved, resized
//! and turned, and the part itself resized by its handles. It is kept with
//! the marks drawn in: saved and copied, saved where the user says, or only
//! copied.

use std::cell::Cell;
use std::sync::Once;
use std::sync::atomic::{AtomicU8, Ordering};

use windows::Foundation::Numerics::Vector2;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Direct2D::ID2D1Bitmap1;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, SetFocus, VK_BACK, VK_CONTROL, VK_DELETE, VK_ESCAPE, VK_RETURN, VK_SHIFT};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GWLP_USERDATA, GetCursorPos, GetForegroundWindow, GetWindowLongPtrW, HTCLIENT, HWND_TOPMOST, IDC_ARROW, IDC_CROSS,
    IDC_HAND, IDC_IBEAM, IDC_SIZEALL, IDC_SIZENESW, IDC_SIZENS, IDC_SIZENWSE, IDC_SIZEWE, LoadCursorW, PostMessageW, RegisterClassExW, SWP_SHOWWINDOW, SetCursor, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, WA_INACTIVE,
    WM_ACTIVATE, WM_CHAR, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_RBUTTONUP, WM_SETCURSOR, WNDCLASSEXW, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{PCWSTR, Result, w};

use super::capture::{Shot, windows as open_windows};
use super::marks::{self, COLOURS, Handle, Mark, Marks, Pt, SIZES, Tool};
use crate::config::{Backdrop, Rgba, Theme};
use crate::events::WM_APP_PICKER;
use crate::i18n::tr;
use crate::layout::{RectF, RectI};
use crate::monitors::{self, MonitorInfo};
use crate::render::device::RenderDevice;
use crate::render::image::upload_pbgra;
use crate::render::island::IslandVisual;
use crate::ui::painter::{Align, Painter, TextCache, TextStyle, draw_on};

const CLASS: PCWSTR = w!("TotthodharaPicker");
const HINT: &str = k!("Drag over an area, or click a window  ·  Enter takes everything  ·  Esc");
const HINT_WINDOW: &str = k!("Click a window  ·  Esc");
const HINT_SCREEN: &str = k!("Click a screen  ·  Esc");
const DONE: &str = k!("Done");
/// Less movement than this (px) is a click, not an area.
const CLICK: i32 = 4;
const SHADE: Rgba = Rgba(0, 0, 0, 0x73);
const PILL: Rgba = Rgba(0x1C, 0x1C, 0x1E, 0xF0);
const WHITE: Rgba = Rgba(0xFF, 0xFF, 0xFF, 0xFF);
const DIM: Rgba = Rgba(0xFF, 0xFF, 0xFF, 0x50);
const EDGE: Rgba = Rgba(0xFF, 0xFF, 0xFF, 0x24);
/// Sizes in DIP.
const LINE: f32 = 1.5;
const PILL_H: f32 = 32.0;
const LABEL_H: f32 = 24.0;
/// The bars' buttons, the space around them, and a separator's room.
const BTN: f32 = 36.0;
const DONE_W: f32 = 70.0;
const MORE_W: f32 = 24.0;
const PAD: f32 = 4.0;
const SEP: f32 = 9.0;
const SWATCH: f32 = 30.0;
const MENU_W: f32 = 210.0;
const MENU_ROW: f32 = 34.0;
/// Between the part and the bar, and from the screen's edges.
const GAP: f32 = 10.0;
/// How near (DIP) a handle has to be to take it.
const GRIP: f32 = 9.0;
/// The part is never made smaller than this (px).
const SMALLEST: f32 = 8.0;

/// What the picker's window tells the island's.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Signal {
    Move = 1,
    Down,
    Up,
    /// A key went down: its code, with Ctrl and Shift (`key_of`).
    Key,
    /// A character was typed (one UTF-16 unit).
    Char,
    /// The right button: no screenshot, while picking.
    Right,
    /// Another window came to the front.
    Cancel,
}

impl Signal {
    pub fn from_id(id: usize) -> Option<Signal> {
        [Signal::Move, Signal::Down, Signal::Up, Signal::Key, Signal::Char, Signal::Right, Signal::Cancel].into_iter().find(|s| *s as usize == id)
    }
}

const CTRL: isize = 1 << 16;
const SHIFT: isize = 1 << 17;

/// A key signal's code, and whether Ctrl and Shift were down.
fn key_of(lp: LPARAM) -> (u16, bool, bool) {
    ((lp.0 & 0xFFFF) as u16, lp.0 & CTRL != 0, lp.0 & SHIFT != 0)
}

/// How a screenshot is kept.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Keep {
    /// In the Screenshots folder (and on the clipboard, if that is on).
    Save,
    /// Where the user says.
    SaveAs,
    /// Only on the clipboard.
    CopyOnly,
}

/// How picking ended.
pub enum Picked {
    Nothing,
    Part(Shot, Keep),
}

/// What a click takes, as Snipping Tool calls it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    /// A dragged area, or the window clicked.
    Area,
    Window,
    Screen,
}

/// What would be taken with the pointer at `at`, pressed at `from`.
fn part(from: Option<(i32, i32)>, at: (i32, i32), windows: &[RectI], screens: &[RectI], all: RectI, mode: Mode) -> RectI {
    if mode == Mode::Area
        && let Some(f) = from.filter(|f| (f.0 - at.0).abs() >= CLICK || (f.1 - at.1).abs() >= CLICK)
    {
        // Both ends are in it: the last row and column can be reached.
        return RectI { left: f.0.min(at.0), top: f.1.min(at.1), right: f.0.max(at.0) + 1, bottom: f.1.max(at.1) + 1 };
    }
    let windows = if mode == Mode::Screen { &[][..] } else { windows };
    windows.iter().chain(screens).find(|r| r.contains(at.0, at.1)).copied().unwrap_or(all)
}

/// The pointer the window shows.
static POINTER: AtomicU8 = AtomicU8::new(CROSS);
const CROSS: u8 = 0;
const ARROW: u8 = 1;
const BEAM: u8 = 2;
/// The four-way arrow of something that can be moved.
const MOVE: u8 = 3;
/// Two-way arrows: ↖↘, ↗↙, ↔, ↕.
const SIZE_NWSE: u8 = 4;
const SIZE_NESW: u8 = 5;
const SIZE_WE: u8 = 6;
const SIZE_NS: u8 = 7;
/// Over the handle that turns a shape.
const TURN: u8 = 8;

/// The two-way arrow for pulling a handle in the direction (dx, dy) from
/// the middle of what it resizes (y grows downwards).
fn size_pointer(dx: f32, dy: f32) -> u8 {
    // The direction folded into half a turn, in eighths.
    let eighth = (dy.atan2(dx).to_degrees().rem_euclid(180.0) / 45.0).round() as i32 % 4;
    [SIZE_WE, SIZE_NWSE, SIZE_NS, SIZE_NESW][eighth as usize]
}

/// The pointer for one of the part's handles.
fn side_pointer(sides: (bool, bool, bool, bool)) -> u8 {
    let dx = if sides.0 { -1.0 } else if sides.2 { 1.0 } else { 0.0 };
    let dy = if sides.1 { -1.0 } else if sides.3 { 1.0 } else { 0.0 };
    size_pointer(dx, dy)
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
    unsafe {
        if msg == WM_SETCURSOR && (lp.0 & 0xFFFF) as u32 == HTCLIENT {
            let which = match POINTER.load(Ordering::Relaxed) {
                ARROW => IDC_ARROW,
                BEAM => IDC_IBEAM,
                MOVE => IDC_SIZEALL,
                SIZE_NWSE => IDC_SIZENWSE,
                SIZE_NESW => IDC_SIZENESW,
                SIZE_WE => IDC_SIZEWE,
                SIZE_NS => IDC_SIZENS,
                TURN => IDC_HAND,
                _ => IDC_CROSS,
            };
            SetCursor(LoadCursorW(None, which).ok());
            return LRESULT(1);
        }
        let down = |vk| GetKeyState(vk as i32) < 0;
        let (signal, lp) = match msg {
            WM_MOUSEMOVE => (Signal::Move, lp),
            WM_LBUTTONDOWN => (Signal::Down, lp),
            WM_LBUTTONUP => (Signal::Up, lp),
            WM_RBUTTONUP => (Signal::Right, lp),
            WM_KEYDOWN => {
                let mods = if down(VK_CONTROL.0) { CTRL } else { 0 } | if down(VK_SHIFT.0) { SHIFT } else { 0 };
                (Signal::Key, LPARAM((wp.0 as isize & 0xFFFF) | mods))
            }
            WM_CHAR => (Signal::Char, LPARAM(wp.0 as isize & 0xFFFF)),
            WM_ACTIVATE if wp.0 as u32 & 0xFFFF == WA_INACTIVE => (Signal::Cancel, lp),
            _ => return DefWindowProcW(hwnd, msg, wp, lp),
        };
        let island = GetWindowLongPtrW(hwnd, GWLP_USERDATA);
        if island != 0 {
            let _ = PostMessageW(Some(HWND(island as *mut _)), WM_APP_PICKER, WPARAM(signal as usize), lp);
        }
    }
    LRESULT(0)
}

/// A button of the bar at the top, while picking.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Top {
    Mode(Mode),
    Markup,
    Close,
}

/// The bar at the top of the screen: what a click takes, Quick markup, close.
fn top_layout(screen: RectF, s: f32) -> (RectF, Vec<(Top, RectF)>, Vec<f32>) {
    let (btn, pad, sep) = (BTN * s, PAD * s, SEP * s);
    let groups: [&[Top]; 3] = [&[Top::Mode(Mode::Area), Top::Mode(Mode::Window), Top::Mode(Mode::Screen)], &[Top::Markup], &[Top::Close]];
    let w = 2.0 * pad + btn * 5.0 + sep * 2.0;
    let back = RectF { x: screen.x + (screen.w - w) / 2.0, y: screen.y + 14.0 * s, w, h: btn + 2.0 * pad };
    let (mut out, mut seps, mut at) = (Vec::new(), Vec::new(), back.x + pad);
    for (i, g) in groups.iter().enumerate() {
        if i > 0 {
            seps.push(at + sep / 2.0);
            at += sep;
        }
        for t in g.iter() {
            out.push((*t, RectF { x: at, y: back.y + pad, w: btn, h: btn }));
            at += btn;
        }
    }
    (back, out, seps)
}

/// A button of the marking bar, its colours or its menu.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Button {
    Done,
    /// The other ways to keep it.
    More,
    Tool(Tool),
    Colour,
    Undo,
    Redo,
    Clear,
    Cancel,
    Swatch(usize),
    Size(usize),
    /// None: no fill.
    Fill(Option<usize>),
    SaveAs,
    CopyOnly,
}

/// Where the marking bar and its buttons go, all in px.
struct Bar {
    back: RectF,
    buttons: Vec<(Button, RectF)>,
    /// Between groups of buttons.
    seps: Vec<f32>,
    /// The colours, sizes and fills, while open.
    palette: Option<RectF>,
    /// The ways to keep it, while open.
    menu: Option<RectF>,
}

/// Something opened from the bar.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Open {
    Palette,
    Menu,
}

/// Under the part when there is room, else above it, else inside it at the
/// bottom; never off the screen. What it opens goes on the far side of it.
fn bar_layout(part: RectF, screen: RectF, s: f32, open: Option<Open>) -> Bar {
    let (btn, pad, sep, gap) = (BTN * s, PAD * s, SEP * s, GAP * s);
    let tools: Vec<Button> = Tool::ALL.iter().map(|t| Button::Tool(*t)).collect();
    let groups: [&[Button]; 5] = [&[Button::Done, Button::More], &tools, &[Button::Colour], &[Button::Undo, Button::Redo, Button::Clear], &[Button::Cancel]];
    let width = |b: &Button| match b {
        Button::Done => DONE_W * s,
        Button::More => MORE_W * s,
        _ => btn,
    };
    let w = 2.0 * pad + groups.iter().flat_map(|g| g.iter()).map(width).sum::<f32>() + sep * (groups.len() - 1) as f32;
    let h = btn + 2.0 * pad;
    let x = (part.x + (part.w - w) / 2.0).min(screen.x + screen.w - gap - w).max(screen.x + gap);
    let below = part.y + part.h + gap;
    let above = part.y - gap - h;
    let y = if below + h <= screen.y + screen.h - gap {
        below
    } else if above >= screen.y + gap {
        above
    } else {
        (part.y + part.h).min(screen.y + screen.h) - gap - h
    };
    let back = RectF { x, y, w, h };
    let (mut buttons, mut seps, mut at) = (Vec::new(), Vec::new(), x + pad);
    for (i, g) in groups.iter().enumerate() {
        if i > 0 {
            seps.push(at + sep / 2.0);
            at += sep;
        }
        for b in g.iter() {
            buttons.push((*b, RectF { x: at, y: y + pad, w: width(b), h: btn }));
            at += width(b);
        }
    }
    // Away from the part when the bar is outside it; on the screen anyway.
    let far = |ph: f32| {
        let under = y + h + gap / 2.0;
        let y = if y > part.y + part.h / 2.0 && under + ph <= screen.y + screen.h { under } else { y - gap / 2.0 - ph };
        if y < screen.y { under } else { y }
    };
    let place_x = |left: f32, pw: f32| left.min(screen.x + screen.w - gap - pw).max(screen.x + gap);
    let find = |b: Button, buttons: &[(Button, RectF)]| buttons.iter().find(|(x, _)| *x == b).map_or(back, |(_, r)| *r);
    let palette = (open == Some(Open::Palette)).then(|| {
        let sw = SWATCH * s;
        let pw = 2.0 * pad + sw * (COLOURS.len() + SIZES) as f32 + sep;
        let ph = 2.0 * sw + 3.0 * pad;
        let colour = find(Button::Colour, &buttons);
        let (px, py) = (place_x(colour.x + colour.w / 2.0 - pw / 2.0, pw), far(ph));
        // The line's colour and size, then the fill.
        let mut at = px + pad;
        for i in 0..COLOURS.len() {
            buttons.push((Button::Swatch(i), RectF { x: at, y: py + pad, w: sw, h: sw }));
            at += sw;
        }
        at += sep;
        for i in 0..SIZES {
            buttons.push((Button::Size(i), RectF { x: at, y: py + pad, w: sw, h: sw }));
            at += sw;
        }
        let row = py + 2.0 * pad + sw;
        let mut at = px + pad;
        for f in std::iter::once(None).chain((0..COLOURS.len()).map(Some)) {
            buttons.push((Button::Fill(f), RectF { x: at, y: row, w: sw, h: sw }));
            at += sw;
        }
        RectF { x: px, y: py, w: pw, h: ph }
    });
    let menu = (open == Some(Open::Menu)).then(|| {
        let (mw, mh) = (MENU_W * s, 2.0 * MENU_ROW * s + 2.0 * pad);
        let done = find(Button::Done, &buttons);
        let (mx, my) = (place_x(done.x, mw), far(mh));
        for (i, b) in [Button::SaveAs, Button::CopyOnly].into_iter().enumerate() {
            buttons.push((b, RectF { x: mx + pad, y: my + pad + i as f32 * MENU_ROW * s, w: mw - 2.0 * pad, h: MENU_ROW * s }));
        }
        RectF { x: mx, y: my, w: mw, h: mh }
    });
    Bar { back, buttons, seps, palette, menu }
}

/// What a button is called, shown while the pointer rests on it.
fn tip(b: Button) -> Option<String> {
    let with = |name: &str, key: &str| format!("{}  {key}", tr(name));
    Some(match b {
        Button::Done => with(DONE, "Enter"),
        Button::More => tr(k!("More ways to keep it")).to_string(),
        Button::Tool(t) => with(t.name(), &(t.key() as char).to_string()),
        Button::Colour => tr(k!("Colour, size and fill")).to_string(),
        Button::Undo => with(k!("Undo"), "Ctrl+Z"),
        Button::Redo => with(k!("Redo"), "Ctrl+Y"),
        Button::Clear => tr(k!("Delete all")).to_string(),
        Button::Cancel => with(k!("Close"), "Esc"),
        Button::Fill(None) => tr(k!("No fill")).to_string(),
        Button::Swatch(_) | Button::Size(_) | Button::Fill(Some(_)) | Button::SaveAs | Button::CopyOnly => return None,
    })
}

fn top_tip(t: Top) -> String {
    match t {
        Top::Mode(Mode::Area) => tr(k!("Area or window")).to_string(),
        Top::Mode(Mode::Window) => tr(k!("Window")).to_string(),
        Top::Mode(Mode::Screen) => tr(k!("Full screen")).to_string(),
        Top::Markup => format!("{}  Ctrl+E", tr(k!("Quick markup"))),
        Top::Close => format!("{}  Esc", tr(k!("Close"))),
    }
}

/// The part's own handles: its corners and the middles of its sides, as
/// which sides they move (left, top, right, bottom).
fn area_handles(r: RectF) -> [((bool, bool, bool, bool), Pt); 8] {
    let (l, t, rr, b) = (r.x, r.y, r.x + r.w, r.y + r.h);
    let (mx, my) = ((l + rr) / 2.0, (t + b) / 2.0);
    [
        ((true, true, false, false), (l, t)),
        ((false, true, false, false), (mx, t)),
        ((false, true, true, false), (rr, t)),
        ((false, false, true, false), (rr, my)),
        ((false, false, true, true), (rr, b)),
        ((false, false, false, true), (mx, b)),
        ((true, false, false, true), (l, b)),
        ((true, false, false, false), (l, my)),
    ]
}

/// The part with the sides `sides` pulled to `at`; never inside out,
/// never smaller than `SMALLEST`, never off `all`.
fn pull(r: RectF, sides: (bool, bool, bool, bool), at: Pt, all: RectF) -> RectF {
    let (mut l, mut t, mut rr, mut b) = (r.x, r.y, r.x + r.w, r.y + r.h);
    let (x, y) = (at.0.clamp(all.x, all.x + all.w), at.1.clamp(all.y, all.y + all.h));
    if sides.0 {
        l = x.min(rr - SMALLEST);
    }
    if sides.1 {
        t = y.min(b - SMALLEST);
    }
    if sides.2 {
        rr = x.max(l + SMALLEST);
    }
    if sides.3 {
        b = y.max(t + SMALLEST);
    }
    RectF { x: l.round(), y: t.round(), w: (rr - l).round(), h: (b - t).round() }
}

thread_local! {
    /// The tool, colour, size and fill last used: the next screenshot
    /// starts with them, and with the same way of picking.
    static LAST: Cell<(Tool, usize, usize, Option<usize>)> = const { Cell::new((Tool::Arrow, 0, 1, None)) };
    static LAST_MODE: Cell<Mode> = const { Cell::new(Mode::Area) };
}

/// What a press inside the marking holds on to while the button is down.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Grab {
    Draw,
    /// The picked-up mark, from where the pointer was last.
    Move { last: Pt, moved: bool },
    /// A box's corner; the opposite one stays.
    Corner { anchor: Pt },
    End(usize),
    Rotate,
    /// The part's own sides.
    Area((bool, bool, bool, bool)),
    Erase,
}

/// Marking up the part that was picked.
struct Marking {
    /// In the window's px.
    part: RectF,
    /// All the screens, in the window's px: the part stays on them.
    all: RectF,
    /// The scale of the screen it is on.
    scale: f32,
    screen: RectF,
    tool: Tool,
    colour: usize,
    size: usize,
    fill: Option<usize>,
    marks: Marks,
    /// Being drawn, while the button is down.
    drawing: Option<Mark>,
    /// Being typed.
    typing: Option<Mark>,
    /// The first half of a character outside the basic plane.
    high: Option<u16>,
    /// The picked-up mark.
    chosen: Option<usize>,
    grab: Option<Grab>,
    open: Option<Open>,
    hover: Option<Button>,
}

impl Marking {
    fn bar(&self) -> Bar {
        bar_layout(self.part, self.screen, self.scale, self.open)
    }

    fn button_at(&self, x: f32, y: f32) -> Option<Button> {
        self.bar().buttons.into_iter().find(|(_, r)| r.contains(x, y)).map(|(b, _)| b)
    }

    fn on_bar(&self, x: f32, y: f32) -> bool {
        let bar = self.bar();
        [Some(bar.back), bar.palette, bar.menu].into_iter().flatten().any(|r| r.contains(x, y))
    }

    fn colour(&self) -> Rgba {
        COLOURS[self.colour]
    }

    fn fill(&self) -> Option<Rgba> {
        self.fill.map(|i| COLOURS[i])
    }

    fn end_typing(&mut self) {
        if let Some(t) = self.typing.take() {
            self.marks.add(t);
        }
        self.high = None;
    }

    /// The new colour, size or fill: for what is typed or picked up, and next time.
    fn restyle(&mut self) {
        let (c, fill, size, scale) = (self.colour(), self.fill(), self.size, self.scale);
        if let Some(t) = &mut self.typing {
            t.restyle(c, fill, size, scale);
        }
        if let Some(i) = self.chosen {
            self.marks.begin();
            self.marks.done[i].restyle(c, fill, size, scale);
            self.marks.settle();
        }
        LAST.set((self.tool, self.colour, self.size, self.fill));
    }

    fn chosen(&self) -> Option<&Mark> {
        self.chosen.and_then(|i| self.marks.done.get(i))
    }

    /// The handle of the picked-up mark under `at`.
    fn handle_at(&self, at: Pt) -> Option<Handle> {
        let m = self.chosen()?;
        let grip = GRIP * self.scale + m.width / 2.0;
        marks::handles(m, self.scale).into_iter().find(|(_, p)| (p.0 - at.0).hypot(p.1 - at.1) <= grip).map(|(h, _)| h)
    }

    fn area_handle_at(&self, at: Pt) -> Option<(bool, bool, bool, bool)> {
        let grip = GRIP * self.scale;
        area_handles(self.part).into_iter().find(|(_, p)| (p.0 - at.0).abs() <= grip && (p.1 - at.1).abs() <= grip).map(|(s, _)| s)
    }

    /// A mark the current tool can pick up under `at`.
    fn mark_at(&self, at: Pt) -> Option<usize> {
        if !self.tool.shape() {
            return None;
        }
        self.marks.at(at, 3.0 * self.scale, |m| m.tool.shape())
    }

    /// What the pointer shows over (x, y): the same order a press follows.
    fn pointer(&self, x: f32, y: f32) -> u8 {
        if self.on_bar(x, y) {
            return ARROW;
        }
        if let (Some(h), Some(m)) = (self.handle_at((x, y)), self.chosen()) {
            let c = marks::middle(m);
            let at = match h {
                Handle::Rotate => return TURN,
                Handle::Corner(i) => marks::corners(m)[i],
                Handle::End(i) => m.pts.get(i).copied().unwrap_or(c),
            };
            return size_pointer(at.0 - c.0, at.1 - c.1);
        }
        if self.mark_at((x, y)).is_some() {
            MOVE
        } else if let Some(sides) = self.area_handle_at((x, y)) {
            side_pointer(sides)
        } else if self.tool == Tool::Text && self.part.contains(x, y) {
            BEAM
        } else {
            CROSS
        }
    }

    fn erase_at(&mut self, at: Pt) {
        let slack = 4.0 * self.scale;
        let before = self.marks.done.len();
        self.marks.done.retain(|m| !marks::hit(m, at, slack));
        if self.marks.done.len() != before {
            self.chosen = None;
        }
    }
}

pub struct Picker {
    hwnd: HWND,
    visual: IslandVisual,
    shot: Shot,
    picture: ID2D1Bitmap1,
    windows: Vec<RectI>,
    screens: Vec<MonitorInfo>,
    from: Option<(i32, i32)>,
    at: (i32, i32),
    /// What was drawn last while picking; nothing new, nothing drawn.
    shown: Option<(RectI, bool, Mode, bool, Option<Top>)>,
    /// The window that had the keyboard before.
    prev: HWND,
    /// Quick markup: marking up comes after picking.
    mark_up: bool,
    mode: Mode,
    top_hover: Option<Top>,
    marking: Option<Marking>,
}

impl Picker {
    pub fn open(shot: Shot, island: HWND, dev: &RenderDevice, text: &TextCache, theme: &Theme, mark_up: bool) -> Result<Picker> {
        register_class();
        POINTER.store(CROSS, Ordering::Relaxed);
        let all = shot.at;
        let windows = open_windows();
        let picture = upload_pbgra(dev, all.width() as u32, all.height() as u32, &shot.px)?;
        let (w, h) = (all.width(), all.height());
        unsafe {
            let mut pt = POINT::default();
            GetCursorPos(&mut pt)?;
            let ex = WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOREDIRECTIONBITMAP;
            let instance = GetModuleHandleW(None)?.into();
            let hwnd = CreateWindowExW(ex, CLASS, w!("Totthodhara screenshot"), WS_POPUP, all.left, all.top, w, h, None, None, Some(instance), None)?;
            let visual = IslandVisual::new(dev, hwnd).inspect_err(|_| {
                let _ = DestroyWindow(hwnd);
            })?;
            let prev = GetForegroundWindow();
            // From here on dropping it destroys the window.
            let mut p = Picker {
                hwnd,
                visual,
                shot,
                picture,
                windows,
                screens: monitors::enumerate(),
                from: None,
                at: (pt.x, pt.y),
                shown: None,
                prev,
                mark_up,
                mode: LAST_MODE.get(),
                top_hover: None,
                marking: None,
            };
            let size = Vector2 { x: w as f32, y: h as f32 };
            p.visual.set_theme(&Theme { backdrop: Backdrop::Solid, tint: Rgba(0, 0, 0, 0xFF), ..theme.clone() })?;
            p.visual.resize_content(dev, size.x, size.y)?;
            p.visual.set_shape(size, Vector2 { x: 0.0, y: 0.0 }, 0.0, None, 0.0, false)?;
            p.draw(dev, text, theme)?;
            SetWindowPos(hwnd, Some(HWND_TOPMOST), all.left, all.top, w, h, SWP_SHOWWINDOW)?;
            let _ = SetForegroundWindow(hwnd);
            let _ = SetFocus(Some(hwnd));
            // Last: what happened while it opened doesn't count.
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, island.0 as isize);
            Ok(p)
        }
    }

    fn part(&self) -> RectI {
        let screens: Vec<RectI> = self.screens.iter().map(|m| m.rect).collect();
        part(self.from, self.at, &self.windows, &screens, self.shot.at, self.mode)
    }

    /// In the window's px.
    fn local(&self, r: RectI) -> RectF {
        let all = self.shot.at;
        RectF { x: (r.left - all.left) as f32, y: (r.top - all.top) as f32, w: r.width() as f32, h: r.height() as f32 }
    }

    /// The screen (scale, rect) that holds the point `at` (screen px).
    fn screen_at(&self, at: (i32, i32)) -> (f32, RectI) {
        self.screens.iter().find(|m| m.rect.contains(at.0, at.1)).map_or((1.0, self.shot.at), |m| (m.scale, m.rect))
    }

    /// The bar at the top, on the screen the pointer is on.
    fn top(&self) -> (RectF, Vec<(Top, RectF)>, Vec<f32>, f32) {
        let (s, sr) = self.screen_at(self.at);
        let (back, buttons, seps) = top_layout(self.local(sr), s);
        (back, buttons, seps, s)
    }

    fn top_at(&self, x: f32, y: f32) -> Option<Top> {
        self.top().1.into_iter().find(|(_, r)| r.contains(x, y)).map(|(t, _)| t)
    }

    /// `Some` once something (or nothing) was picked.
    pub fn on_signal(&mut self, s: Signal, lp: LPARAM, dev: &RenderDevice, text: &TextCache, theme: &Theme) -> Option<Picked> {
        if self.marking.is_some() {
            return self.on_marking(s, lp, dev, text, theme);
        }
        let local = ((lp.0 & 0xFFFF) as i16 as f32, ((lp.0 >> 16) & 0xFFFF) as i16 as f32);
        let here = (local.0 as i32 + self.shot.at.left, local.1 as i32 + self.shot.at.top);
        match s {
            Signal::Cancel | Signal::Right => return Some(Picked::Nothing),
            Signal::Key => match key_of(lp) {
                (k, _, _) if k == VK_ESCAPE.0 => return Some(Picked::Nothing),
                (k, _, _) if k == VK_RETURN.0 => return self.picked(self.shot.at, dev, text, theme),
                (0x45, true, _) => self.toggle_markup(),
                _ => return None,
            },
            Signal::Char => return None,
            Signal::Down => match self.top_at(local.0, local.1) {
                Some(Top::Close) => return Some(Picked::Nothing),
                Some(Top::Markup) => self.toggle_markup(),
                Some(Top::Mode(m)) => {
                    self.mode = m;
                    LAST_MODE.set(m);
                }
                None => (self.from, self.at) = (Some(here), here),
            },
            // Pressed before the picker was there, or on its bar: not a pick.
            Signal::Up if self.from.is_none() => {}
            Signal::Up => {
                self.at = here;
                return self.picked(self.part(), dev, text, theme);
            }
            Signal::Move => {
                // Where it is by now: moves that waited are skipped.
                let mut pt = POINT::default();
                if unsafe { GetCursorPos(&mut pt) }.is_ok() {
                    self.at = (pt.x, pt.y);
                }
                let now = ((self.at.0 - self.shot.at.left) as f32, (self.at.1 - self.shot.at.top) as f32);
                self.top_hover = if self.from.is_none() { self.top_at(now.0, now.1) } else { None };
                POINTER.store(if self.top_hover.is_some() { ARROW } else { CROSS }, Ordering::Relaxed);
            }
        }
        self.redraw(dev, text, theme);
        None
    }

    /// Quick markup on or off, here and in the settings.
    fn toggle_markup(&mut self) {
        self.mark_up = !self.mark_up;
        let value = if self.mark_up { "true" } else { "false" };
        crate::net::spawn("screenshot-markup", move || {
            if let Err(e) = crate::settings::edit::save_key("screenshots", "mark", value) {
                crate::log::debug(&format!("quick markup not kept: {e}"));
            }
        });
    }

    fn redraw(&mut self, dev: &RenderDevice, text: &TextCache, theme: &Theme) {
        if let Err(e) = self.draw(dev, text, theme) {
            crate::log::debug(&format!("picker redraw failed: {e}"));
        }
    }

    /// `r` is chosen: kept at once, or marked up first.
    fn picked(&mut self, r: RectI, dev: &RenderDevice, text: &TextCache, theme: &Theme) -> Option<Picked> {
        if !self.mark_up {
            return Some(self.shot.cut(r).map_or(Picked::Nothing, |s| Picked::Part(s, Keep::Save)));
        }
        let (scale, screen) = self.screen_at(((r.left + r.right) / 2, (r.top + r.bottom) / 2));
        let (tool, colour, size, fill) = LAST.get();
        self.marking = Some(Marking {
            part: self.local(r),
            all: self.local(self.shot.at),
            scale,
            screen: self.local(screen),
            tool,
            colour,
            size,
            fill,
            marks: Marks::default(),
            drawing: None,
            typing: None,
            high: None,
            chosen: None,
            grab: None,
            open: None,
            hover: None,
        });
        self.redraw(dev, text, theme);
        None
    }

    fn on_marking(&mut self, s: Signal, lp: LPARAM, dev: &RenderDevice, text: &TextCache, theme: &Theme) -> Option<Picked> {
        let m = self.marking.as_mut()?;
        let at = ((lp.0 & 0xFFFF) as i16 as f32, ((lp.0 >> 16) & 0xFFFF) as i16 as f32);
        match s {
            Signal::Cancel => return Some(Picked::Nothing),
            Signal::Right => return None,
            Signal::Move => {
                let mut pt = POINT::default();
                let now = if unsafe { GetCursorPos(&mut pt) }.is_ok() { ((pt.x - self.shot.at.left) as f32, (pt.y - self.shot.at.top) as f32) } else { at };
                // While something is held, the pointer stays what it was when it was taken.
                match m.grab {
                    None => POINTER.store(m.pointer(now.0, now.1), Ordering::Relaxed),
                    Some(Grab::Draw | Grab::Erase) => POINTER.store(CROSS, Ordering::Relaxed),
                    Some(_) => {}
                }
                let p = m.part;
                let inside = (now.0.clamp(p.x, p.x + p.w), now.1.clamp(p.y, p.y + p.h));
                match m.grab {
                    None => {
                        let hover = m.button_at(now.0, now.1);
                        if hover == m.hover {
                            return None;
                        }
                        m.hover = hover;
                    }
                    Some(Grab::Draw) => {
                        if let Some(d) = &mut m.drawing {
                            // Kept inside the part: nothing is drawn where nothing is kept.
                            d.extend(inside);
                        }
                    }
                    Some(Grab::Erase) => m.erase_at(now),
                    Some(Grab::Area(sides)) => m.part = pull(m.part, sides, now, m.all),
                    Some(Grab::Move { last, .. }) => {
                        if let Some(i) = m.chosen {
                            marks::shift(&mut m.marks.done[i], now.0 - last.0, now.1 - last.1);
                        }
                        m.grab = Some(Grab::Move { last: now, moved: true });
                    }
                    Some(grab) => {
                        let Some(i) = m.chosen else { return None };
                        let mark = &mut m.marks.done[i];
                        match grab {
                            Grab::Corner { anchor } => marks::stretch(mark, anchor, now),
                            Grab::End(e) => {
                                if let Some(p) = mark.pts.get_mut(e) {
                                    *p = now;
                                }
                            }
                            Grab::Rotate => mark.angle = marks::angle_to(mark, now),
                            _ => {}
                        }
                    }
                }
            }
            Signal::Down => {
                if let Some(b) = m.button_at(at.0, at.1) {
                    return self.press(b, dev, text, theme);
                }
                if m.on_bar(at.0, at.1) {
                    return None;
                }
                // What was open closes, and the press goes on.
                m.open = None;
                POINTER.store(m.pointer(at.0, at.1), Ordering::Relaxed);
                if let Some(h) = m.handle_at(at) {
                    m.end_typing();
                    m.marks.begin();
                    m.grab = Some(match h {
                        Handle::Corner(c) => Grab::Corner { anchor: m.chosen().map_or(at, |mk| marks::corners(mk)[(c + 2) % 4]) },
                        Handle::End(e) => Grab::End(e),
                        Handle::Rotate => Grab::Rotate,
                    });
                } else if let Some(i) = m.mark_at(at) {
                    m.end_typing();
                    m.chosen = Some(i);
                    m.marks.begin();
                    m.grab = Some(Grab::Move { last: at, moved: false });
                } else if let Some(sides) = m.area_handle_at(at) {
                    m.end_typing();
                    m.chosen = None;
                    m.grab = Some(Grab::Area(sides));
                } else if m.part.contains(at.0, at.1) {
                    m.end_typing();
                    m.chosen = None;
                    match m.tool {
                        Tool::Eraser => {
                            m.marks.begin();
                            m.erase_at(at);
                            m.grab = Some(Grab::Erase);
                        }
                        Tool::Text => m.typing = Some(Mark::new(Tool::Text, m.colour(), None, m.size, m.scale, at)),
                        t => {
                            m.drawing = Some(Mark::new(t, m.colour(), m.fill(), m.size, m.scale, at));
                            m.grab = Some(Grab::Draw);
                        }
                    }
                } else {
                    m.end_typing();
                    m.chosen = None;
                }
            }
            Signal::Up => match m.grab.take() {
                Some(Grab::Draw) => {
                    if let Some(d) = m.drawing.take() {
                        let shape = d.tool.shape();
                        let at = m.marks.add(d);
                        // A shape stays picked up, ready to be moved or resized.
                        m.chosen = at.filter(|_| shape);
                    }
                }
                Some(Grab::Move { moved: false, .. }) if m.tool == Tool::Text && m.chosen().is_some_and(|mk| mk.tool == Tool::Text) => {
                    // A click on text with the text tool: typing on in it.
                    m.marks.settle();
                    if let Some(i) = m.chosen.take() {
                        m.marks.begin();
                        m.typing = Some(m.marks.done.remove(i));
                        m.marks.settle();
                    }
                }
                Some(Grab::Area(_)) | None => {}
                Some(_) => m.marks.settle(),
            },
            Signal::Char => {
                let Some(t) = &mut m.typing else { return None };
                let unit = lp.0 as u16;
                match unit {
                    0xD800..=0xDBFF => {
                        m.high = Some(unit);
                        return None;
                    }
                    0xDC00..=0xDFFF => {
                        let Some(high) = m.high.take() else { return None };
                        t.text.extend(char::decode_utf16([high, unit]).flatten());
                    }
                    u if u >= 0x20 && u != 0x7F => t.text.extend(char::from_u32(u as u32)),
                    _ => return None,
                }
            }
            Signal::Key => {
                let (k, ctrl, shift) = key_of(lp);
                if let Some(t) = &mut m.typing {
                    match k {
                        k if k == VK_RETURN.0 && shift => t.text.push('\n'),
                        k if k == VK_RETURN.0 || k == VK_ESCAPE.0 => m.end_typing(),
                        k if k == VK_BACK.0 => {
                            t.text.pop();
                        }
                        _ => return None,
                    }
                } else {
                    let b = match k {
                        k if k == VK_ESCAPE.0 && m.open.is_some() => {
                            m.open = None;
                            None
                        }
                        k if k == VK_ESCAPE.0 && m.chosen.is_some() => {
                            m.chosen = None;
                            None
                        }
                        k if k == VK_ESCAPE.0 => return Some(Picked::Nothing),
                        k if (k == VK_DELETE.0 || k == VK_BACK.0) && m.chosen.is_some() => {
                            if let Some(i) = m.chosen.take() {
                                m.marks.begin();
                                m.marks.done.remove(i);
                                m.marks.settle();
                            }
                            None
                        }
                        k if k == VK_RETURN.0 => Some(Button::Done),
                        0x43 if ctrl => Some(Button::CopyOnly),
                        0x53 if ctrl => Some(Button::SaveAs),
                        0x5A if ctrl && shift => Some(Button::Redo),
                        0x5A if ctrl => Some(Button::Undo),
                        0x59 if ctrl => Some(Button::Redo),
                        k if !ctrl => match Tool::ALL.into_iter().find(|t| t.key() as u16 == k) {
                            Some(t) => Some(Button::Tool(t)),
                            None => return None,
                        },
                        _ => return None,
                    };
                    if let Some(b) = b {
                        return self.press(b, dev, text, theme);
                    }
                }
            }
        }
        self.redraw(dev, text, theme);
        None
    }

    fn press(&mut self, b: Button, dev: &RenderDevice, text: &TextCache, theme: &Theme) -> Option<Picked> {
        let m = self.marking.as_mut()?;
        match b {
            Button::Done => return self.keep(Keep::Save, dev, text, theme),
            Button::SaveAs => return self.keep(Keep::SaveAs, dev, text, theme),
            Button::CopyOnly => return self.keep(Keep::CopyOnly, dev, text, theme),
            Button::Cancel => return Some(Picked::Nothing),
            Button::More => m.open = if m.open == Some(Open::Menu) { None } else { Some(Open::Menu) },
            Button::Colour => m.open = if m.open == Some(Open::Palette) { None } else { Some(Open::Palette) },
            Button::Tool(t) => {
                m.end_typing();
                if !t.shape() || m.chosen().is_some_and(|mk| mk.tool != t) {
                    m.chosen = None;
                }
                m.tool = t;
                LAST.set((m.tool, m.colour, m.size, m.fill));
            }
            Button::Swatch(i) => {
                m.colour = i;
                m.restyle();
            }
            Button::Size(i) => {
                m.size = i;
                m.restyle();
            }
            Button::Fill(f) => {
                m.fill = f;
                m.restyle();
            }
            Button::Undo => {
                m.end_typing();
                m.chosen = None;
                m.marks.undo();
            }
            Button::Redo => {
                m.end_typing();
                m.chosen = None;
                m.marks.redo();
            }
            Button::Clear => {
                m.end_typing();
                m.chosen = None;
                if !m.marks.done.is_empty() {
                    m.marks.begin();
                    m.marks.done.clear();
                    m.marks.settle();
                }
            }
        }
        self.redraw(dev, text, theme);
        None
    }

    /// The part, with the marks drawn in.
    fn keep(&mut self, how: Keep, dev: &RenderDevice, text: &TextCache, theme: &Theme) -> Option<Picked> {
        let m = self.marking.as_mut()?;
        m.end_typing();
        let m = self.marking.as_ref()?;
        let all = self.shot.at;
        let r = RectI {
            left: all.left + m.part.x as i32,
            top: all.top + m.part.y as i32,
            right: all.left + (m.part.x + m.part.w) as i32,
            bottom: all.top + (m.part.y + m.part.h) as i32,
        };
        let cut = self.shot.cut(r)?;
        if m.marks.done.is_empty() {
            return Some(Picked::Part(cut, how));
        }
        // The marks are in the window's px; the cut starts at its own corner.
        let origin = ((cut.at.left - all.left) as f32, (cut.at.top - all.top) as f32);
        match marks::burn(dev, text, theme, &cut, &m.marks.done, origin) {
            Ok(marked) => Some(Picked::Part(marked, how)),
            Err(e) => {
                crate::log::debug(&format!("marks could not be drawn in: {e}"));
                Some(Picked::Part(cut, how))
            }
        }
    }

    fn draw(&mut self, dev: &RenderDevice, text: &TextCache, theme: &Theme) -> Result<()> {
        if self.marking.is_some() {
            return self.draw_marking(dev, text, theme);
        }
        let part = self.part();
        let dragging = self.from.is_some();
        let now = Some((part, dragging, self.mode, self.mark_up, self.top_hover));
        if self.shown == now {
            return Ok(());
        }
        self.shown = now;
        let (s, sr) = self.screen_at(self.at);
        let (full, bright, sr) = (self.local(self.shot.at), self.local(part), self.local(sr));
        let picture = &self.picture;
        let (top, mode, mark_up, hover) = (self.top(), self.mode, self.mark_up, self.top_hover);
        let st = TextStyle { size: 13.0 * s, weight: 600, color: WHITE, align: Align::Center, ..TextStyle::default() };
        let hint = tr(match mode {
            Mode::Area => HINT,
            Mode::Window => HINT_WINDOW,
            Mode::Screen => HINT_SCREEN,
        });
        // Drawn in px: the screens may differ in scale.
        draw_on(self.visual.content_surface(), &dev.dwrite, text, theme, 1.0, |p| {
            p.scaled_image(picture, full);
            p.round_rect(full, 0.0, SHADE);
            edge(p, bright, s, theme.accent);
            p.push_clip(bright);
            p.scaled_image(picture, full);
            p.pop_clip();
            let size = format!("{} × {}", part.width(), part.height());
            let w = p.text_width(&size, &st) + 20.0 * s;
            let label = label_place(bright, (w, LABEL_H * s), 8.0 * s, sr);
            p.round_rect(label, label.h / 2.0, PILL);
            p.text(&size, label, &st);
            if !dragging {
                let w = p.text_width(hint, &st) + 36.0 * s;
                let pill = RectF { x: sr.x + (sr.w - w) / 2.0, y: sr.y + sr.h * 0.82, w, h: PILL_H * s };
                p.round_rect(pill, pill.h / 2.0, PILL);
                p.text(hint, pill, &st);
                draw_top(p, &top, mode, mark_up, hover, theme, sr);
            }
        })
    }

    fn draw_marking(&mut self, dev: &RenderDevice, text: &TextCache, theme: &Theme) -> Result<()> {
        let Some(m) = &self.marking else { return Ok(()) };
        let full = self.local(self.shot.at);
        let picture = &self.picture;
        draw_on(self.visual.content_surface(), &dev.dwrite, text, theme, 1.0, |p| {
            p.scaled_image(picture, full);
            p.round_rect(full, 0.0, SHADE);
            edge(p, m.part, m.scale, theme.accent);
            p.push_clip(m.part);
            p.scaled_image(picture, full);
            for mark in m.marks.done.iter().chain(&m.drawing) {
                marks::draw(p, mark, (0.0, 0.0));
            }
            if let Some(t) = &m.typing {
                draw_typing(p, t, m.scale);
            }
            p.pop_clip();
            draw_area_handles(p, m.part, m.scale);
            if let Some(c) = m.chosen() {
                marks::draw_chosen(p, c, m.scale);
            }
            draw_bar(p, m, theme);
        })
    }
}

/// The accent line around the part.
fn edge(p: &mut Painter, r: RectF, s: f32, c: Rgba) {
    let line = (LINE * s).round().max(1.0);
    p.round_rect(RectF { x: r.x - line, y: r.y - line, w: r.w + 2.0 * line, h: r.h + 2.0 * line }, 0.0, c);
}

fn draw_area_handles(p: &mut Painter, part: RectF, s: f32) {
    for (_, q) in area_handles(part) {
        let h = 4.5 * s;
        p.round_rect(RectF { x: q.0 - h - 1.0, y: q.1 - h - 1.0, w: 2.0 * h + 2.0, h: 2.0 * h + 2.0 }, 3.0 * s, Rgba(0x1C, 0x1C, 0x1E, 0xFF));
        p.round_rect(RectF { x: q.0 - h, y: q.1 - h, w: 2.0 * h, h: 2.0 * h }, 2.5 * s, WHITE);
    }
}

/// Text being typed: the text, a frame around it and the caret at its end.
fn draw_typing(p: &mut Painter, t: &Mark, s: f32) {
    let Some(&(x, y)) = t.pts.first() else { return };
    let Some(lines) = p.lines(&t.text, marks::TEXT_ROOM, &marks::text_style(t)) else { return };
    let (w, h) = Painter::lines_size(&lines);
    let (cx, cy, ch) = Painter::caret(&lines, t.text.encode_utf16().count() as u32);
    let pad = 4.0 * s;
    let frame = RectF { x: x - pad, y: y - pad, w: w.max(t.text_size * 0.6) + 2.0 * pad + 2.0 * s, h: h + 2.0 * pad };
    p.round_rect_stroke(frame, 3.0 * s, 1.0 * s.max(1.0), Rgba(0xFF, 0xFF, 0xFF, 0xB0));
    p.draw_lines(&lines, x, y, t.color);
    p.round_rect(RectF { x: x + cx + s, y: y + cy, w: (2.0 * s).max(1.0), h: ch }, 0.0, t.color);
}

/// A name under (or over) the button the pointer rests on.
fn draw_tip(p: &mut Painter, text: &str, under: RectF, s: f32, screen: RectF, over: bool) {
    let st = TextStyle { size: 12.0 * s, weight: 500, color: WHITE, align: Align::Center, ..TextStyle::default() };
    let w = p.text_width(text, &st) + 20.0 * s;
    let h = 26.0 * s;
    let below = under.y + under.h + 8.0 * s;
    let above = under.y - 8.0 * s - h;
    let y = if (over && above >= screen.y) || below + h > screen.y + screen.h { above } else { below };
    let x = (under.x + under.w / 2.0 - w / 2.0).min(screen.x + screen.w - w - 4.0).max(screen.x + 4.0);
    let r = RectF { x, y, w, h };
    p.round_rect(r, 6.0 * s, Rgba(0x2C, 0x2C, 0x2E, 0xF8));
    p.round_rect_stroke(r, 6.0 * s, 1.0, EDGE);
    p.text(text, r, &st);
}

/// Dark on a light colour, white on a dark one.
fn on(c: Rgba) -> Rgba {
    if 0.299 * c.0 as f32 + 0.587 * c.1 as f32 + 0.114 * c.2 as f32 > 150.0 { Rgba(0x0B, 0x0B, 0x0C, 0xFF) } else { WHITE }
}

fn draw_top(p: &mut Painter, top: &(RectF, Vec<(Top, RectF)>, Vec<f32>, f32), mode: Mode, mark_up: bool, hover: Option<Top>, theme: &Theme, screen: RectF) {
    let (back, buttons, seps, s) = (top.0, &top.1, &top.2, top.3);
    p.round_rect(back, 10.0 * s, PILL);
    p.round_rect_stroke(back, 10.0 * s, 1.0, EDGE);
    for x in seps {
        p.round_rect(RectF { x: x - 0.5, y: back.y + back.h * 0.28, w: 1.0, h: back.h * 0.44 }, 0.0, Rgba(0xFF, 0xFF, 0xFF, 0x30));
    }
    for (t, r) in buttons {
        let inner = r.inset(2.0 * s);
        let lit = match t {
            Top::Mode(m) => *m == mode,
            Top::Markup => mark_up,
            Top::Close => false,
        };
        let c = if *t == Top::Markup && mark_up {
            p.round_rect(inner, 8.0 * s, if hover == Some(*t) { lighter(theme.accent) } else { theme.accent });
            on(theme.accent)
        } else {
            if lit {
                p.round_rect(inner, 8.0 * s, Rgba(0xFF, 0xFF, 0xFF, 0x2A));
            } else if hover == Some(*t) {
                p.round_rect(inner, 8.0 * s, Rgba(0xFF, 0xFF, 0xFF, 0x16));
            }
            WHITE
        };
        // Snipping Tool's own icons: rectangle snip, window, screen, markup.
        let glyph = match t {
            Top::Mode(Mode::Area) => '\u{F407}',
            Top::Mode(Mode::Window) => '\u{E737}',
            Top::Mode(Mode::Screen) => '\u{E7F4}',
            Top::Markup => '\u{E929}',
            Top::Close => '\u{E711}',
        };
        p.icon(glyph, *r, if *t == Top::Close { 15.0 } else { 17.0 } * s, c);
    }
    if let Some((t, r)) = hover.and_then(|h| buttons.iter().find(|(t, _)| *t == h)) {
        draw_tip(p, &top_tip(*t), *r, s, screen, false);
    }
}

fn draw_bar(p: &mut Painter, m: &Marking, theme: &Theme) {
    let s = m.scale;
    let bar = m.bar();
    let radius = |r: RectF| r.h / 2.0;
    p.round_rect(bar.back, radius(bar.back), PILL);
    p.round_rect_stroke(bar.back, radius(bar.back), 1.0, EDGE);
    for x in &bar.seps {
        p.round_rect(RectF { x: x - 0.5, y: bar.back.y + bar.back.h * 0.28, w: 1.0, h: bar.back.h * 0.44 }, 0.0, Rgba(0xFF, 0xFF, 0xFF, 0x30));
    }
    for r in [bar.palette, bar.menu].into_iter().flatten() {
        p.round_rect(r, 12.0 * s, PILL);
        p.round_rect_stroke(r, 12.0 * s, 1.0, EDGE);
    }
    if let Some(r) = bar.palette {
        // Which row is which.
        let st = TextStyle { size: 11.0 * s, weight: 600, color: Rgba(0xFF, 0xFF, 0xFF, 0x99), align: Align::Center, ..TextStyle::default() };
        let row = SWATCH * s;
        let x = r.x + r.w - PAD * s - row * SIZES as f32;
        p.text(tr(k!("Fill")), RectF { x, y: r.y + r.h - PAD * s - row, w: row * SIZES as f32, h: row }, &st);
    }
    let icon = 16.0 * s;
    // The swatch lit is the picked-up mark's own colour.
    let lit_colour = m.chosen().and_then(|mk| COLOURS.iter().position(|c| *c == mk.color)).unwrap_or(m.colour);
    for (b, r) in &bar.buttons {
        let chosen = match b {
            Button::Tool(t) => *t == m.tool,
            Button::Colour => m.open == Some(Open::Palette),
            Button::More => m.open == Some(Open::Menu),
            Button::Size(i) => *i == m.size,
            _ => false,
        };
        let enabled = match b {
            Button::Undo => m.marks.can_undo() || m.typing.is_some(),
            Button::Redo => m.marks.can_redo(),
            Button::Clear => !m.marks.done.is_empty(),
            _ => true,
        };
        let hover = enabled && m.hover == Some(*b);
        let inner = r.inset(2.0 * s);
        let (cx, cy) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
        match b {
            Button::Done | Button::More => {
                // One button in two halves, as Snipping Tool's Capture: a
                // single pill, rounded like the bar's own ends, with a thin
                // line between its halves; only the half under the pointer lights.
                let whole = |p: &mut Painter, c: Rgba| {
                    let left = bar.buttons.iter().find(|(x, _)| *x == Button::Done).map_or(*r, |(_, r)| *r);
                    let right = bar.buttons.iter().find(|(x, _)| *x == Button::More).map_or(*r, |(_, r)| *r);
                    let pill = RectF { x: left.x + 2.0 * s, y: inner.y, w: right.x + right.w - left.x - 4.0 * s, h: inner.h };
                    p.round_rect(pill, pill.h / 2.0, c);
                };
                if *b == Button::Done {
                    whole(p, theme.accent);
                }
                if hover || chosen {
                    p.push_clip(*r);
                    whole(p, lighter(theme.accent));
                    p.pop_clip();
                }
                let ink = on(theme.accent);
                if *b == Button::Done {
                    let st = TextStyle { size: 13.0 * s, weight: 600, color: ink, align: Align::Center, ..TextStyle::default() };
                    p.text(tr(DONE), RectF { x: inner.x + 3.0 * s, ..inner }, &st);
                } else {
                    p.round_rect(RectF { x: r.x - 0.5, y: inner.y + 8.0 * s, w: 1.0, h: inner.h - 16.0 * s }, 0.0, Rgba(ink.0, ink.1, ink.2, 0x50));
                    p.icon('\u{E70D}', RectF { x: r.x - 1.0 * s, ..*r }, 10.0 * s, ink);
                }
                continue;
            }
            Button::SaveAs | Button::CopyOnly => {
                if hover {
                    p.round_rect(*r, 7.0 * s, Rgba(0xFF, 0xFF, 0xFF, 0x16));
                }
                let (glyph, name, key) = if *b == Button::SaveAs { ('\u{E792}', tr(k!("Save as…")), "Ctrl+S") } else { ('\u{E8C8}', tr(k!("Copy only")), "Ctrl+C") };
                p.icon(glyph, RectF { x: r.x + 6.0 * s, y: r.y, w: 24.0 * s, h: r.h }, 15.0 * s, WHITE);
                let st = TextStyle { size: 13.0 * s, weight: 500, color: WHITE, ..TextStyle::default() };
                p.text(name, RectF { x: r.x + 38.0 * s, y: r.y, w: r.w - 100.0 * s, h: r.h }, &st);
                let st = TextStyle { size: 12.0 * s, color: Rgba(0xFF, 0xFF, 0xFF, 0x80), align: Align::Right, ..TextStyle::default() };
                p.text(key, RectF { x: r.x, y: r.y, w: r.w - 10.0 * s, h: r.h }, &st);
                continue;
            }
            _ => {}
        }
        if chosen {
            p.round_rect(inner, 8.0 * s, Rgba(0xFF, 0xFF, 0xFF, 0x2A));
        } else if hover {
            p.round_rect(inner, 8.0 * s, Rgba(0xFF, 0xFF, 0xFF, 0x16));
        }
        let c = if enabled { WHITE } else { DIM };
        match b {
            Button::Tool(t) => tool_icon(p, *t, cx, cy, s, c, m.colour()),
            Button::Colour => {
                p.circle(cx, cy, 9.0 * s, WHITE);
                p.circle(cx, cy, 7.0 * s, m.colour());
                if let Some(f) = m.fill() {
                    p.circle(cx, cy, 3.5 * s, f);
                }
            }
            Button::Undo => p.icon('\u{E7A7}', *r, icon, c),
            Button::Redo => p.icon('\u{E7A6}', *r, icon, c),
            Button::Clear => p.icon('\u{E74D}', *r, icon, c),
            Button::Cancel => p.icon('\u{E711}', *r, icon, c),
            Button::Swatch(i) => {
                if *i == lit_colour {
                    p.circle(cx, cy, 11.0 * s, WHITE);
                }
                p.circle(cx, cy, 9.0 * s, Rgba(0x50, 0x50, 0x50, 0xFF));
                p.circle(cx, cy, 8.0 * s, COLOURS[*i]);
            }
            Button::Size(i) => p.circle(cx, cy, (2.5 + 2.5 * *i as f32) * s, c),
            Button::Fill(f) => {
                if *f == m.fill {
                    p.circle(cx, cy, 11.0 * s, WHITE);
                }
                p.circle(cx, cy, 9.0 * s, Rgba(0x50, 0x50, 0x50, 0xFF));
                match f {
                    Some(i) => p.round_rect(RectF { x: cx - 6.0 * s, y: cy - 6.0 * s, w: 12.0 * s, h: 12.0 * s }, 3.0 * s, COLOURS[*i]),
                    None => {
                        p.circle(cx, cy, 8.0 * s, PILL);
                        p.stroke(&[Vector2 { x: cx - 5.0 * s, y: cy + 5.0 * s }, Vector2 { x: cx + 5.0 * s, y: cy - 5.0 * s }], 1.5 * s, WHITE);
                    }
                }
            }
            _ => {}
        }
    }
    if let Some((b, r)) = m.hover.and_then(|h| bar.buttons.iter().find(|(b, _)| *b == h))
        && let Some(t) = tip(*b)
    {
        // Not over what the bar has opened below it.
        let over = [bar.palette, bar.menu].into_iter().flatten().any(|o| o.y > bar.back.y);
        draw_tip(p, &t, *r, s, m.screen, over);
    }
}

/// A small picture of each tool, so they need no words.
fn tool_icon(p: &mut Painter, t: Tool, cx: f32, cy: f32, s: f32, c: Rgba, colour: Rgba) {
    let box_ = |dy: f32| RectF { x: cx - 12.0 * s, y: cy - 12.0 * s + dy, w: 24.0 * s, h: 24.0 * s };
    let size = 17.0 * s;
    // The pen and highlighter show their colour under them, as in Snipping Tool.
    let under = |p: &mut Painter, a: u8| p.round_rect(RectF { x: cx - 7.0 * s, y: cy + 9.0 * s, w: 14.0 * s, h: 2.5 * s }, 1.2 * s, Rgba(colour.0, colour.1, colour.2, a));
    match t {
        Tool::Pen => {
            p.icon('\u{E76D}', box_(-2.0 * s), size, c);
            under(p, 0xFF);
        }
        Tool::Marker => {
            p.icon('\u{E7E6}', box_(-2.0 * s), size, c);
            under(p, 0xC0);
        }
        Tool::Eraser => p.icon('\u{E75C}', box_(0.0), size, c),
        Tool::Arrow => p.icon('\u{E8AD}', box_(0.0), 15.0 * s, c),
        // No glyph is a plain slanted line.
        Tool::Line => p.stroke(&[Vector2 { x: cx - 6.5 * s, y: cy + 6.5 * s }, Vector2 { x: cx + 6.5 * s, y: cy - 6.5 * s }], 1.3 * s, c),
        Tool::Rect => p.icon('\u{E739}', box_(0.0), 16.0 * s, c),
        Tool::Ellipse => p.icon('\u{EA3A}', box_(0.0), 16.0 * s, c),
        Tool::Text => p.icon('\u{E8D2}', box_(0.0), size, c),
    }
}

fn lighter(c: Rgba) -> Rgba {
    let up = |v: u8| v.saturating_add((0xFF - v) / 5);
    Rgba(up(c.0), up(c.1), up(c.2), c.3)
}

/// Where the size goes: under the part's right end, or inside it when there
/// is no room below.
fn label_place(part: RectF, size: (f32, f32), gap: f32, screen: RectF) -> RectF {
    let below = part.y + part.h + gap;
    let y = if below + size.1 <= screen.y + screen.h { below } else { part.y + part.h - gap - size.1 };
    let x = (part.x + part.w - size.0).min(screen.x + screen.w - gap - size.0).max(screen.x + gap);
    RectF { x, y: y.max(screen.y), w: size.0, h: size.1 }
}

impl Drop for Picker {
    fn drop(&mut self) {
        unsafe {
            // Nothing it says from now on counts.
            SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
            // The keyboard goes back, unless the user has moved on.
            if GetForegroundWindow() == self.hwnd && !self.prev.is_invalid() {
                let _ = SetForegroundWindow(self.prev);
            }
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn r(left: i32, top: i32, right: i32, bottom: i32) -> RectI {
        RectI { left, top, right, bottom }
    }
    const SCREEN: RectI = r(0, 0, 1920, 1080);
    const SCREEN_F: RectF = RectF { x: 0.0, y: 0.0, w: 1920.0, h: 1080.0 };

    #[test]
    fn a_click_takes_the_front_window_or_the_screen() {
        let windows = [r(100, 100, 500, 400), r(0, 0, 900, 900)];
        let at = |x, y| part(Some((x, y)), (x + 1, y), &windows, &[SCREEN], SCREEN, Mode::Area);
        assert_eq!(at(200, 200), windows[0]);
        assert_eq!(at(50, 50), windows[1]);
        assert_eq!(at(1500, 50), SCREEN);
    }

    #[test]
    fn a_drag_takes_the_area_in_any_direction() {
        let drag = |a, b| part(Some(a), b, &[SCREEN], &[SCREEN], SCREEN, Mode::Area);
        assert_eq!(drag((10, 20), (110, 70)), r(10, 20, 111, 71));
        assert_eq!(drag((110, 70), (10, 20)), r(10, 20, 111, 71));
        // To the very last pixel.
        assert_eq!(drag((0, 0), (1919, 1079)), SCREEN);
    }

    #[test]
    fn window_and_screen_modes_take_no_areas() {
        let windows = [r(100, 100, 500, 400)];
        let drag = |mode| part(Some((150, 150)), (300, 300), &windows, &[SCREEN], SCREEN, mode);
        assert_eq!(drag(Mode::Window), windows[0], "a drag still takes the window");
        assert_eq!(drag(Mode::Screen), SCREEN, "and the screen, over a window");
    }

    #[test]
    fn the_size_stays_on_the_screen() {
        let l = label_place(RectF { x: 10.0, y: 10.0, w: 300.0, h: 200.0 }, (80.0, 24.0), 8.0, SCREEN_F);
        assert_eq!((l.x, l.y), (230.0, 218.0));
        let l = label_place(SCREEN_F, (80.0, 24.0), 8.0, SCREEN_F);
        assert!(l.y + l.h <= 1080.0 && l.x + l.w <= 1920.0);
        let tiny = label_place(RectF { x: 0.0, y: 0.0, w: 5.0, h: 5.0 }, (80.0, 24.0), 8.0, SCREEN_F);
        assert!(tiny.x >= 0.0);
    }

    #[test]
    fn signals_come_back_from_their_numbers() {
        assert_eq!(Signal::from_id(Signal::Up as usize), Some(Signal::Up));
        assert_eq!(Signal::from_id(Signal::Cancel as usize), Some(Signal::Cancel));
        assert_eq!(Signal::from_id(0), None);
        assert_eq!(key_of(LPARAM(b'Z' as isize | CTRL)), (b'Z' as u16, true, false));
    }

    fn inside(outer: RectF, r: RectF) -> bool {
        r.x >= outer.x - 0.01 && r.y >= outer.y - 0.01 && r.x + r.w <= outer.x + outer.w + 0.01 && r.y + r.h <= outer.y + outer.h + 0.01
    }

    #[test]
    fn the_bar_goes_under_the_part_else_above_else_inside() {
        let small = RectF { x: 600.0, y: 300.0, w: 700.0, h: 300.0 };
        let bar = bar_layout(small, SCREEN_F, 1.0, None);
        assert!(bar.back.y > small.y + small.h, "under it");
        assert!((bar.back.x + bar.back.w / 2.0 - (small.x + small.w / 2.0)).abs() < 0.01, "centred on it");
        let low = RectF { y: 900.0, h: 170.0, ..small };
        assert!(bar_layout(low, SCREEN_F, 1.0, None).back.y + 46.0 < low.y, "above it at the bottom of the screen");
        let all = bar_layout(SCREEN_F, SCREEN_F, 1.0, None);
        assert!(inside(SCREEN_F, all.back), "inside a part that fills the screen");
    }

    #[test]
    fn the_bar_and_what_it_opens_stay_on_the_screen() {
        for part in [RectF { x: 0.0, y: 0.0, w: 40.0, h: 30.0 }, RectF { x: 1890.0, y: 1050.0, w: 30.0, h: 30.0 }, SCREEN_F] {
            for s in [1.0, 1.5] {
                for open in [Open::Palette, Open::Menu] {
                    let bar = bar_layout(part, SCREEN_F, s, Some(open));
                    assert!(inside(SCREEN_F, bar.back), "{part:?} at {s}");
                    let extra = bar.palette.or(bar.menu).unwrap();
                    assert!(inside(SCREEN_F, extra), "{open:?} for {part:?} at {s}");
                    assert!(extra.y + extra.h <= bar.back.y || extra.y >= bar.back.y + bar.back.h, "not over the bar");
                    for (b, r) in &bar.buttons {
                        let home = match b {
                            Button::Swatch(_) | Button::Size(_) | Button::Fill(_) => bar.palette.unwrap(),
                            Button::SaveAs | Button::CopyOnly => bar.menu.unwrap(),
                            _ => bar.back,
                        };
                        assert!(inside(home, *r), "{b:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn every_tool_has_a_button_a_key_and_a_name() {
        let bar = bar_layout(RectF { x: 600.0, y: 300.0, w: 500.0, h: 300.0 }, SCREEN_F, 1.0, None);
        for t in Tool::ALL {
            assert!(bar.buttons.iter().any(|(b, _)| *b == Button::Tool(t)));
            assert!(tip(Button::Tool(t)).is_some_and(|n| n.ends_with(t.key() as char)));
        }
        let keys: std::collections::HashSet<u8> = Tool::ALL.iter().map(|t| t.key()).collect();
        assert_eq!(keys.len(), Tool::ALL.len());
    }

    #[test]
    fn each_handle_shows_the_arrow_it_pulls_along() {
        assert_eq!(size_pointer(1.0, 0.0), SIZE_WE);
        assert_eq!(size_pointer(-1.0, 0.0), SIZE_WE);
        assert_eq!(size_pointer(0.0, -1.0), SIZE_NS);
        assert_eq!(size_pointer(1.0, 1.0), SIZE_NWSE, "bottom right");
        assert_eq!(size_pointer(-1.0, -1.0), SIZE_NWSE, "top left");
        assert_eq!(size_pointer(1.0, -1.0), SIZE_NESW, "top right");
        assert_eq!(size_pointer(-1.0, 1.0), SIZE_NESW, "bottom left");
        // A box turned a quarter: its bottom right corner is now bottom left.
        assert_eq!(size_pointer(-1.0, 0.9), SIZE_NESW);
        let r = RectF { x: 0.0, y: 0.0, w: 100.0, h: 50.0 };
        let kinds: Vec<u8> = area_handles(r).iter().map(|(sides, _)| side_pointer(*sides)).collect();
        assert_eq!(kinds, [SIZE_NWSE, SIZE_NS, SIZE_NESW, SIZE_WE, SIZE_NWSE, SIZE_NS, SIZE_NESW, SIZE_WE]);
    }

    #[test]
    fn the_top_bar_sits_at_the_top_of_its_screen() {
        let right = RectF { x: 1920.0, y: 0.0, w: 1280.0, h: 1024.0 };
        let (back, buttons, _) = top_layout(right, 1.0);
        assert!(inside(right, back));
        assert!((back.x + back.w / 2.0 - (right.x + right.w / 2.0)).abs() < 0.01);
        assert_eq!(buttons.len(), 5);
    }

    #[test]
    fn the_part_is_resized_by_its_sides_and_never_turned_inside_out() {
        let r0 = RectF { x: 100.0, y: 100.0, w: 200.0, h: 100.0 };
        let r = pull(r0, (false, false, true, true), (400.0, 300.0), SCREEN_F);
        assert_eq!((r.x, r.y, r.w, r.h), (100.0, 100.0, 300.0, 200.0));
        let r = pull(r0, (true, false, false, false), (500.0, 0.0), SCREEN_F);
        assert_eq!(r.w, SMALLEST, "the left side stops short of the right");
        let r = pull(r0, (true, true, false, false), (-50.0, -50.0), SCREEN_F);
        assert_eq!((r.x, r.y), (0.0, 0.0), "not off the screens");
        let hs = area_handles(r0);
        assert_eq!(hs.iter().filter(|(s, _)| s.0).count(), 3, "three handles move the left side");
    }

    /// The marking bar over a picture, and the bar at the top while picking.
    #[test]
    fn picture_marking_a_screenshot() {
        use crate::ui::painter::shot;
        let (w, h) = (820u32, 520u32);
        shot::take("screenshot-marking", w, h, |p| {
            let bg = shot::landscape(p, w, h, 1);
            let full = RectF { x: 0.0, y: 0.0, w: w as f32, h: h as f32 };
            p.scaled_image(&bg, full);
            p.round_rect(full, 0.0, SHADE);
            let part = RectF { x: 150.0, y: 30.0, w: 520.0, h: 300.0 };
            let theme = Theme::default();
            edge(p, part, 1.0, theme.accent);
            p.push_clip(part);
            p.scaled_image(&bg, full);
            let mut marks = Marks::default();
            let mut arrow = Mark::new(Tool::Arrow, COLOURS[0], None, 1, 1.0, (560.0, 270.0));
            arrow.extend((440.0, 160.0));
            marks.add(arrow);
            let mut ring = Mark::new(Tool::Ellipse, COLOURS[2], None, 1, 1.0, (330.0, 100.0));
            ring.extend((430.0, 160.0));
            marks.add(ring);
            let mut boxed = Mark::new(Tool::Rect, COLOURS[5], Some(COLOURS[9]), 0, 1.0, (200.0, 220.0));
            boxed.extend((300.0, 270.0));
            boxed.angle = -0.2;
            let chosen = marks.add(boxed);
            for mark in &marks.done {
                marks::draw(p, mark, (0.0, 0.0));
            }
            let mut typing = Mark::new(Tool::Text, WHITE, None, 1, 1.0, (180.0, 50.0));
            typing.text = "Look here".into();
            draw_typing(p, &typing, 1.0);
            p.pop_clip();
            let m = Marking {
                part,
                all: full,
                scale: 1.0,
                screen: full,
                tool: Tool::Rect,
                colour: 5,
                size: 0,
                fill: Some(9),
                marks,
                drawing: None,
                typing: None,
                high: None,
                chosen,
                grab: None,
                open: Some(Open::Palette),
                hover: Some(Button::Tool(Tool::Eraser)),
            };
            draw_area_handles(p, m.part, 1.0);
            if let Some(c) = m.chosen() {
                marks::draw_chosen(p, c, 1.0);
            }
            draw_bar(p, &m, &theme);
        });
        shot::take("screenshot-picking", 760, 200, |p| {
            let bg = shot::landscape(p, 760, 200, 2);
            let full = RectF { x: 0.0, y: 0.0, w: 760.0, h: 200.0 };
            p.scaled_image(&bg, full);
            p.round_rect(full, 0.0, SHADE);
            let (back, buttons, seps) = top_layout(full, 1.0);
            draw_top(p, &(back, buttons, seps, 1.0), Mode::Area, true, Some(Top::Markup), &Theme::default(), full);
        });
    }
}

