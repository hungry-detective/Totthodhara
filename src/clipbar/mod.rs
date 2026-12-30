//! Totthodhara's shelf bar: the newest clipboard cards in a glass bar along
//! the bottom of the main screen, above Windows' taskbar or the dock, with
//! CPU and memory meters and world clocks at the left and the network's
//! speed at the right. Drawn like the dock (glass, springs, a gliding
//! highlight); the cards themselves live in the clipboard tab.
//!
//! The bar is a Windows app bar, so maximised windows stop above it. Its
//! window passes every message to the island's window (`WM_APP_SHELFBAR`),
//! where `App` answers on the one UI thread.

pub mod clocks;
pub mod drop;
pub mod finder;
pub mod dropshelf;
pub mod import;
pub mod meters;
pub mod board;
pub mod menu;
pub mod peek;
pub mod shifts;
pub mod smart;
pub mod taskspeed;
pub mod zone;
pub mod transform;

use std::sync::Once;
use std::sync::atomic::{AtomicIsize, Ordering::SeqCst};

use windows::Foundation::Numerics::Vector2;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::ID2D1Bitmap1;
use windows::Win32::Graphics::Dwm::{DWMWA_USE_HOSTBACKDROPBRUSH, DwmSetWindowAttribute};
use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTOPRIMARY, MonitorFromPoint};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{ABE_BOTTOM, ABM_NEW, ABM_REMOVE, ABM_SETPOS, APPBARDATA, SHAppBarMessage};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, HWND_TOPMOST, IDC_ARROW, LoadCursorW, MA_NOACTIVATE, RegisterClassExW, SWP_HIDEWINDOW, SWP_NOACTIVATE,
    SWP_SHOWWINDOW, SendMessageW, SetWindowPos, WM_MOUSEACTIVATE, WM_NCHITTEST, WNDCLASSEXW, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{BOOL, PCWSTR, Result, w};

use crate::clipboard::panel::on_accent;
use crate::clipboard::store::ClipKind;
use crate::config::{CardsAlign, Rgba, ShelfBarCfg, Side, Theme};
use crate::events::{WM_APP_SHELFBAR, WM_APP_SHELFBAR_APPBAR};
use crate::layout::{RectF, RectI};
use crate::log;
use crate::monitors::{self, MonitorInfo};
use crate::render::device::RenderDevice;
use crate::render::island::IslandVisual;
use crate::ui::painter::{Align, Painter, TextCache, TextStyle, draw_on};

const CLASS: PCWSTR = w!("TotthodharaShelfBar");

/// Gap above and below the bar (none: it sits flush on the taskbar or dock
/// and windows end right on it), and to the screen's sides (DIP).
const GAP: f32 = 0.0;
const SIDE: f32 = 0.0;
const RADIUS: f32 = 14.0;
/// Room inside the bar's ends, and between its parts (DIP).
const PAD: f32 = 8.0;
const SPACE: f32 = 5.0;
/// Above and below the chips: little, so they nearly fill the bar.
const EDGE: f32 = 2.5;
/// A card's narrowest and widest (DIP); in between it fits its words.
const CARD_MIN: f32 = 72.0;
/// Room for two or three words, so more cards fit; the rest is cut with "…".
const CARD_MAX: f32 = 180.0;
const CARD_GAP: f32 = 6.0;
const ARROW_W: f32 = 24.0;
const BUTTON_W: f32 = 32.0;
const CHIP_R: f32 = 9.0;
const HOVER_ALPHA: u8 = 0x1F;

const G_CPU: char = '\u{E9D9}';
const G_RAM: char = '\u{E964}';
const G_CLOCK: char = '\u{E823}';
const G_UP: char = '\u{E74A}';
const G_DOWN: char = '\u{E74B}';
const G_PREV: char = '\u{E76B}';
const G_NEXT: char = '\u{E76C}';
const G_PANEL: char = '\u{F0E2}';
const G_SETTINGS: char = '\u{E713}';
const G_TEXT: char = '\u{E8A5}';
const G_LINK: char = '\u{E71B}';
const G_IMAGE: char = '\u{EB9F}';
const G_FILES: char = '\u{E8B7}';
const G_PINNED: char = '\u{E840}';
const G_LOCK: char = '\u{E72E}';
const G_EMPTY: char = '\u{E77F}';

/// The island's window, which answers for the bar.
static OWNER: AtomicIsize = AtomicIsize::new(0);

/// One card as the bar shows it.
#[derive(Clone)]
pub struct Card {
    pub id: u64,
    pub kind: ClipKind,
    pub label: String,
    /// The whole text, for transforms (text and links only).
    pub text: Option<String>,
    pub pinned: bool,
    pub private: bool,
    pub thumb: Option<ID2D1Bitmap1>,
    /// The saved picture, for the preview.
    pub image: Option<std::path::PathBuf>,
    pub files: Vec<String>,
}

/// What can sit at the bar's ends, and be dragged about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    /// Processor and memory.
    Meters,
    Clocks,
    /// Upload and download speed.
    Net,
}

impl Group {
    pub const ALL: [Group; 3] = [Group::Meters, Group::Clocks, Group::Net];

    pub fn name(self) -> &'static str {
        match self {
            Group::Meters => "meters",
            Group::Clocks => "clocks",
            Group::Net => "network",
        }
    }

    pub fn from_name(s: &str) -> Option<Group> {
        Group::ALL.into_iter().find(|g| g.name() == s)
    }

    /// Whether it can go on Windows' taskbar.
    pub fn travels(self) -> bool {
        self != Group::Clocks
    }
}

/// The groups at each end, in order, each once: names not known are left
/// out, and a group in neither list goes to its usual end.
pub fn ends(left: &[String], right: &[String]) -> (Vec<Group>, Vec<Group>) {
    let mut seen = Vec::new();
    let mut take = |names: &[String]| -> Vec<Group> {
        names
            .iter()
            .filter_map(|n| Group::from_name(n))
            .filter(|g| {
                let new = !seen.contains(g);
                seen.push(*g);
                new
            })
            .collect()
    };
    let (mut l, mut r) = (take(left), take(right));
    for g in Group::ALL {
        if !l.contains(&g) && !r.contains(&g) {
            if g == Group::Net { r.push(g) } else { l.push(g) }
        }
    }
    (l, r)
}

/// The ends with `g` taken out and put at `side`, before the `at`th of
/// those left there.
pub fn moved(left: &[Group], right: &[Group], g: Group, side: Side, at: usize) -> (Vec<Group>, Vec<Group>) {
    let mut l: Vec<Group> = left.iter().copied().filter(|x| *x != g).collect();
    let mut r: Vec<Group> = right.iter().copied().filter(|x| *x != g).collect();
    let list = if side == Side::Left { &mut l } else { &mut r };
    list.insert(at.min(list.len()), g);
    (l, r)
}

/// Where a group dragged to `x` (DIP, bar) lands: the end of the bar's half
/// it is over, before the first of the others there whose middle is right of it.
pub fn drop_spot(x: f32, w: f32, others: &[(Group, Side, f32)]) -> (Side, usize) {
    let side = if x < w / 2.0 { Side::Left } else { Side::Right };
    let at = others.iter().filter(|(_, s, mid)| *s == side && *mid < x).count();
    (side, at)
}

/// A group being dragged along the bar: drawn lifted under the pointer, with
/// a gap where it will land.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ghost {
    pub group: Group,
    /// The pointer (DIP, bar), and how far right of the group's start it took hold.
    pub x: f32,
    pub grab: f32,
    /// Where it lands; None while it is off the bar.
    pub spot: Option<(Side, usize)>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Hit {
    Card(u64),
    /// Pastes the chosen cards, or lets go of them.
    PasteAll,
    ChooseNone,
    Prev,
    Next,
    Panel,
    Settings,
    /// Meters, clocks or speed: they can be dragged along the bar, and
    /// meters and speed onto Windows' taskbar.
    Group(Group),
}

/// Where everything goes along the bar (DIP, bar coordinates).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Parts {
    /// Meters and clocks at the left, net at the right: their chips.
    pub left: Vec<RectF>,
    pub right: Vec<RectF>,
    /// The cards' strip between them, and its arrows when they don't fit.
    pub strip: RectF,
    pub prev: Option<RectF>,
    pub next: Option<RectF>,
    pub panel: RectF,
    pub settings: RectF,
}

/// Lays the bar out: chips of the given widths at both ends, buttons at the
/// far right, cards in between (with arrows when `cards` don't all fit).
pub fn lay_out(w: f32, h: f32, left: &[f32], right: &[f32], cards: &[f32], align: CardsAlign) -> Parts {
    let chip_h = h - 2.0 * EDGE;
    let y = EDGE;
    let mut x = PAD;
    let mut l = Vec::new();
    for cw in left {
        l.push(RectF { x, y, w: *cw, h: chip_h });
        x += cw + SPACE;
    }
    let settings = RectF { x: w - PAD - BUTTON_W, y, w: BUTTON_W, h: chip_h };
    let panel = RectF { x: settings.x - BUTTON_W - 2.0, ..settings };
    let mut rx = panel.x - SPACE;
    let mut r = Vec::new();
    for cw in right.iter().rev() {
        rx -= cw;
        r.insert(0, RectF { x: rx, y, w: *cw, h: chip_h });
        rx -= SPACE;
    }
    let (mut from, mut to) = (x + SPACE, rx);
    let need = row_width(cards);
    let (prev, next) = if need > to - from && !cards.is_empty() {
        // Round buttons as tall as the cards.
        let p = RectF { x: from, y, w: chip_h, h: chip_h };
        let n = RectF { x: to - chip_h, y, w: chip_h, h: chip_h };
        from += chip_h + SPACE;
        to -= chip_h + SPACE;
        (Some(p), Some(n))
    } else {
        // They all fit: gathered at the left, in the middle or at the right.
        let k = match align {
            CardsAlign::Left => 0.0,
            CardsAlign::Center => 0.5,
            CardsAlign::Right => 1.0,
        };
        if !cards.is_empty() {
            let extra = (to - from - need).max(0.0);
            from += (extra * k).floor();
            to = from + need;
        }
        (None, None)
    };
    Parts { left: l, right: r, strip: RectF { x: from, y, w: (to - from).max(0.0), h: chip_h }, prev, next, panel, settings }
}

/// Lays the bar out with a pill `pill` wide ("Paste all") by the cards: in the
/// free room beside them, so that no card moves under the pointer while more
/// are chosen. Only when there is none do the cards make room for it.
pub fn lay_out_with(w: f32, h: f32, left: &[f32], right: &[f32], cards: &[f32], align: CardsAlign, pill: f32) -> (Parts, RectF) {
    let plain = lay_out(w, h, left, right, cards, align);
    let need = pill + SPACE;
    if plain.prev.is_none() {
        let s = plain.strip;
        let from = plain.left.last().map_or(PAD, |l| l.x + l.w) + SPACE;
        let to = plain.right.first().map_or(plain.panel.x, |r| r.x) - SPACE;
        if s.x + s.w + need <= to {
            return (plain, RectF { x: s.x + s.w + SPACE, w: pill, ..s });
        }
        if s.x - need >= from {
            return (plain, RectF { x: s.x - need, w: pill, ..s });
        }
    }
    let right: Vec<f32> = std::iter::once(pill).chain(right.iter().copied()).collect();
    let mut parts = lay_out(w, h, left, &right, cards, align);
    let at = parts.right.remove(0);
    (parts, at)
}

/// All cards of these widths side by side (DIP).
fn row_width(cards: &[f32]) -> f32 {
    (cards.iter().sum::<f32>() + cards.len().saturating_sub(1) as f32 * CARD_GAP).max(0.0)
}

/// The furthest the cards scroll: the last one ends at the strip's end.
pub fn max_scroll(cards: &[f32], view: f32) -> f32 {
    (row_width(cards) - view).max(0.0)
}

/// Where card `i` of these widths is, scrolled by `scroll`.
pub fn card_rect(strip: RectF, cards: &[f32], i: usize, scroll: f32) -> RectF {
    let before: f32 = cards[..i].iter().sum::<f32>() + i as f32 * CARD_GAP;
    RectF { x: strip.x + before - scroll, w: cards[i], ..strip }
}

/// What a card takes before and after its words: the number and the
/// icon or picture, and a little room at the end (DIP).
fn card_chrome(c: &Card) -> f32 {
    // By kind, not by whether the thumbnail has loaded yet: the card keeps
    // its width, and nothing beside it moves.
    let picture = c.kind == ClipKind::Image && !c.private;
    28.0 + if picture { 42.0 } else { 28.0 } + 10.0 + if c.pinned { 16.0 } else { 0.0 }
}

/// A card just wide enough for its words.
pub fn card_width(c: &Card, words: f32) -> f32 {
    (card_chrome(c) + words.ceil()).clamp(CARD_MIN, CARD_MAX)
}

/// The strip of the screen the bar holds as an app bar, given where Windows
/// lets it go (`bottom`: the top of the taskbar or dock below it).
pub fn strip_above(mon: RectI, bottom: i32, scale: f32, height: f32) -> RectI {
    let h = ((height + 2.0 * GAP) * scale).round() as i32;
    RectI { left: mon.left, top: bottom - h, right: mon.right, bottom }
}

/// The closed line in the bar's place: `w` wide (pixels), at its side.
pub fn line_in(bar: RectI, w: i32, align: CardsAlign) -> RectI {
    let w = w.clamp(1, bar.width().max(1));
    let left = match align {
        CardsAlign::Left => bar.left,
        CardsAlign::Center => bar.left + (bar.width() - w) / 2,
        CardsAlign::Right => bar.right - w,
    };
    RectI { left, right: left + w, ..bar }
}

/// The bar's own rectangle in its strip.
pub fn bar_in(strip: RectI, scale: f32) -> RectI {
    let (side, gap) = ((SIDE * scale).round() as i32, (GAP * scale).round() as i32);
    RectI { left: strip.left + side, top: strip.top + gap, right: strip.right - side, bottom: strip.bottom - gap }
}

fn register_class() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| unsafe {
        let Ok(instance) = GetModuleHandleW(None) else { return };
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: instance.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: CLASS,
            ..Default::default()
        };
        RegisterClassExW(&wc);
    });
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_MOUSEACTIVATE {
        return LRESULT(MA_NOACTIVATE as isize);
    }
    if msg == WM_NCHITTEST {
        return unsafe { DefWindowProcW(hwnd, msg, wp, lp) };
    }
    let owner = OWNER.load(SeqCst);
    let ours = msg == WM_APP_SHELFBAR_APPBAR || (0x0200..=0x020E).contains(&msg) || msg == 0x02A3 || msg == 0x0113;
    if owner != 0 && ours && msg <= 0xFFFF {
        let packed = (wp.0 & 0xFFFF_0000) | msg as usize;
        // For the app bar's news, its code (wParam) goes in the high part.
        let packed = if msg == WM_APP_SHELFBAR_APPBAR { ((wp.0 & 0xFFFF) << 16) | msg as usize } else { packed };
        return unsafe { SendMessageW(HWND(owner as *mut _), WM_APP_SHELFBAR, Some(WPARAM(packed)), Some(lp)) };
    }
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

fn appbar_data(hwnd: HWND, r: RectI) -> APPBARDATA {
    APPBARDATA {
        cbSize: size_of::<APPBARDATA>() as u32,
        hWnd: hwnd,
        uCallbackMessage: WM_APP_SHELFBAR_APPBAR,
        uEdge: ABE_BOTTOM,
        rc: RECT { left: r.left, top: r.top, right: r.right, bottom: r.bottom },
        lParam: LPARAM(0),
    }
}

fn primary() -> Option<MonitorInfo> {
    unsafe { monitors::info_for(MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY)) }
}

/// What the bar draws.
#[derive(Clone, Default)]
pub struct Scene {
    pub cards: Vec<Card>,
    pub meters: Option<meters::Sample>,
    pub clocks: Vec<(String, String)>,
    /// The groups shown at each end, in order.
    pub left: Vec<Group>,
    pub right: Vec<Group>,
    /// Pills behind meters, clocks and speed.
    pub pills: bool,
    /// No glass: chips go bare and cards get an outline instead of a fill.
    pub transparent: bool,
}

/// One chip at an end of the bar.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Chip {
    Cpu,
    Ram,
    Clock(usize),
    Up,
    Down,
    /// Where a dragged group will land, as wide as it.
    Gap(f32),
}

fn chips_of(g: Group, sc: &Scene) -> Vec<Chip> {
    match g {
        Group::Meters if sc.meters.is_some() => vec![Chip::Cpu, Chip::Ram],
        Group::Net if sc.meters.is_some() => vec![Chip::Up, Chip::Down],
        Group::Clocks => (0..sc.clocks.len()).map(Chip::Clock).collect(),
        _ => Vec::new(),
    }
}

/// How long after asking Windows its answer counts as an echo (ms).
const ECHO_MS: u64 = 1000;

pub struct ShelfBar {
    pub hwnd: HWND,
    visual: IslandVisual,
    monitor: MonitorInfo,
    height: f32,
    /// The strip Windows holds for the bar.
    strip: Option<RectI>,
    /// The bar's window (physical px).
    pub rect: RectI,
    /// Hidden for a fullscreen app.
    fullscreen: bool,
    /// When the bar last asked Windows for its place: Windows answers that
    /// with "positions changed", which must not start it over.
    asked: Option<std::time::Instant>,
    parts: Parts,
    hits: Vec<(RectF, Hit)>,
    pub scroll: f32,
    /// Cards chosen with Shift, in that order, and where "Paste all" and
    /// the way out are (DIP).
    pub chosen: Vec<u64>,
    paste: Option<(RectF, RectF)>,
    scene: Scene,
    hover: Option<Hit>,
    pub tracking: bool,
    /// Each card's width, as last drawn (DIP).
    widths: Vec<f32>,
    /// The chips at each end, and the group each belongs to, as last drawn.
    chips: (Vec<(Group, Chip)>, Vec<(Group, Chip)>),
    /// A group being dragged along it.
    pub ghost: Option<Ghost>,
    /// Something is dragged over the bar: a pill to drop on, since then.
    pub drop_since: Option<std::time::Instant>,
    pub align: CardsAlign,
    /// The closed line's width (DIP, the closed island's) and side.
    line: (f32, CardsAlign),
    rounded: bool,
    /// Solid when closed: a thin line until pointed at; windows get the room.
    slim: bool,
    /// Opened over the windows from its line.
    open: bool,
    /// What its look was made from, to make it again when it opens or closes.
    look: (Theme, bool),
}

/// The line a closed bar keeps (DIP), as thick as the island's.
pub const LINE: f32 = 6.0;

impl ShelfBar {
    pub fn new(dev: &RenderDevice, owner: HWND, cfg: &ShelfBarCfg, theme: &Theme) -> Result<ShelfBar> {
        OWNER.store(owner.0 as isize, SeqCst);
        register_class();
        let monitor = primary().ok_or_else(windows::core::Error::from_thread)?;
        let hwnd = unsafe {
            let instance = GetModuleHandleW(None)?;
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP,
                CLASS,
                w!("Totthodhara shelf"),
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                Some(instance.into()),
                None,
            )?
        };
        unsafe {
            let on = BOOL(1);
            let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_HOSTBACKDROPBRUSH, (&on as *const BOOL).cast(), size_of::<BOOL>() as u32);
        }
        let visual = match IslandVisual::new(dev, hwnd) {
            Ok(v) => v,
            Err(e) => {
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
                return Err(e);
            }
        };
        let mut bar = ShelfBar {
            hwnd,
            visual,
            monitor,
            height: cfg.height_dip(),
            strip: None,
            rect: RectI::default(),
            fullscreen: false,
            asked: None,
            parts: Parts::default(),
            hits: Vec::new(),
            scroll: 0.0,
            chosen: Vec::new(),
            paste: None,
            scene: Scene::default(),
            hover: None,
            tracking: false,
            widths: Vec::new(),
            chips: (Vec::new(), Vec::new()),
            ghost: None,
            drop_since: None,
            align: cfg.align,
            rounded: cfg.rounded,
            line: (crate::config::IslandCfg::default().collapsed_w, cfg.line_align),
            slim: cfg.solid,
            open: false,
            look: (theme.clone(), cfg.transparent),
        };
        bar.apply_look();
        unsafe {
            let mut d = appbar_data(hwnd, RectI::default());
            SHAppBarMessage(ABM_NEW, &mut d);
        }
        bar.place(dev);
        Ok(bar)
    }

    /// With glass, or bare over what is behind.
    pub fn set_theme(&mut self, theme: &Theme, transparent: bool) {
        self.look = (theme.clone(), transparent);
        self.apply_look();
    }

    /// A closed line is solid in the theme's colour, as the closed island
    /// is; an open bar has its glass, or none when transparent.
    fn apply_look(&mut self) {
        let closed = self.is_line();
        self.visual.set_glass(closed || !self.look.1);
        if let Err(e) = self.visual.set_theme(&solid_if(&self.look.0, closed)) {
            log::debug(&format!("shelf bar theme failed: {e}"));
        }
    }

    /// Only its thin line shows.
    pub fn is_line(&self) -> bool {
        self.slim && !self.open
    }

    /// Thin line or whole bar.
    pub fn set_slim(&mut self, dev: &RenderDevice, on: bool) {
        if self.slim != on {
            self.slim = on;
            self.open = false;
            self.place(dev);
            self.apply_look();
        }
    }

    /// The closed line's width (DIP) and where it sits.
    pub fn set_line(&mut self, dev: &RenderDevice, w: f32, align: CardsAlign) {
        if self.line != (w, align) {
            self.line = (w, align);
            if self.is_line() {
                self.place(dev);
            }
        }
    }

    /// Opens a closed line into the whole bar over the windows, or closes it.
    pub fn set_open(&mut self, dev: &RenderDevice, on: bool) {
        if self.slim && self.open != on {
            self.open = on;
            self.place(dev);
            self.apply_look();
        }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    fn radius(&self) -> f32 {
        if self.is_line() {
            self.rect.height() as f32 / 2.0
        } else if self.rounded {
            RADIUS * self.monitor.scale
        } else {
            0.0
        }
    }

    /// Rounded ends or square ones.
    pub fn set_rounded(&mut self, on: bool) {
        if self.rounded == on {
            return;
        }
        self.rounded = on;
        let size = Vector2 { x: self.rect.width() as f32, y: self.rect.height() as f32 };
        if let Err(e) = self.visual.set_shape(size, Vector2 { x: 0.0, y: 0.0 }, self.radius(), None, 0.0, false) {
            log::debug(&format!("shelf bar shape failed: {e}"));
        }
    }

    pub fn set_height(&mut self, dev: &RenderDevice, height: f32) {
        if self.height != height {
            self.height = height;
            self.place(dev);
        }
    }

    /// Where the bar stands on `mon`: on top of Windows' taskbar when that is
/// along this screen's bottom and showing, else on the screen's edge.
pub fn floor(mon: RectI, taskbar: Option<RectI>) -> i32 {
    match taskbar {
        Some(t) if t.width() > t.height() && t.left < mon.right && t.right > mon.left && t.top > mon.top + mon.height() / 2 && t.top < mon.bottom - 2 => {
            t.top.min(mon.bottom)
        }
        _ => mon.bottom,
    }
}

/// Asks Windows for the strip above the taskbar or dock and goes there.
    pub fn place(&mut self, dev: &RenderDevice) {
        if let Some(m) = primary() {
            self.monitor = m;
        }
        let (mon, s) = (self.monitor.rect, self.monitor.scale);
        self.asked = Some(std::time::Instant::now());
        // On Windows' taskbar, read from the taskbar itself. Windows' own
        // answer (ABM_QUERYPOS) sometimes counts the bar's old strip as taken
        // and puts it a bar higher, and the next time back: maximised
        // windows then jump up and down.
        let bottom = Self::floor(mon, crate::clipbar::taskspeed::taskbar().map(|t| t.0));
        // Solid when closed: no room is kept from windows, so they reach
        // the taskbar; the line and the opened bar stand over them.
        let strip = if self.slim { RectI { top: bottom, ..strip_above(mon, bottom, s, 0.0) } } else { strip_above(mon, bottom, s, self.height) };
        let want = if self.is_line() {
            line_in(bar_in(strip_above(mon, bottom, s, LINE), s), (self.line.0 * s).round() as i32, self.line.1)
        } else {
            bar_in(strip_above(mon, bottom, s, self.height), s)
        };
        // Maximised windows end right on the bar: Windows' hidden taskbar
        // can leave its old strip held below it.
        let fix_work = |strip: RectI| {
            if let Some(work) = monitors::work_area(mon)
                && work.bottom != strip.top
                && work.top < strip.top
            {
                crate::taskbar::workarea::change(work, RectI { bottom: strip.top, ..work });
            }
        };
        // Already there: telling Windows again would make it announce a new
        // work area, which brings us back here, round and round.
        if self.strip == Some(strip) && self.rect == want {
            fix_work(strip);
            return;
        }
        if self.strip != Some(strip) {
            let mut d = appbar_data(self.hwnd, strip);
            unsafe { SHAppBarMessage(ABM_SETPOS, &mut d) };
            self.strip = Some(strip);
            log::debug(&format!("shelf bar: monitor {mon:?} scale {s}, Windows gave bottom {}", d.rc.bottom));
        }
        fix_work(strip);
        let r = want;
        self.rect = r;
        let show = if self.fullscreen { SWP_HIDEWINDOW } else { SWP_SHOWWINDOW };
        unsafe {
            if let Err(e) = SetWindowPos(self.hwnd, Some(HWND_TOPMOST), r.left, r.top, r.width(), r.height(), SWP_NOACTIVATE | show) {
                log::debug(&format!("shelf bar move failed: {e}"));
            }
        }
        let size = Vector2 { x: r.width() as f32, y: r.height() as f32 };
        let res = self
            .visual
            .resize_content(dev, size.x, size.y)
            .and_then(|_| self.visual.set_shape(size, Vector2 { x: 0.0, y: 0.0 }, self.radius(), None, 0.0, false));
        if let Err(e) = res {
            log::debug(&format!("shelf bar shape failed: {e}"));
        }
    }

    /// Whether a "positions changed" from Windows is most likely the echo
    /// of the bar's own question a moment ago.
    pub fn is_echo(&self) -> bool {
        self.asked.is_some_and(|t| t.elapsed() < std::time::Duration::from_millis(ECHO_MS))
    }

    /// A fullscreen app came or went on the bar's screen.
    pub fn set_fullscreen(&mut self, on: bool) {
        log::debug(&format!("shelf bar: fullscreen {on}"));
        if self.fullscreen == on {
            return;
        }
        self.fullscreen = on;
        let r = self.rect;
        let show = if on { SWP_HIDEWINDOW } else { SWP_SHOWWINDOW };
        unsafe {
            let _ = SetWindowPos(self.hwnd, Some(if on { HWND::default() } else { HWND_TOPMOST }), r.left, r.top, r.width(), r.height(), SWP_NOACTIVATE | show);
        }
    }

    /// Pixels per DIP of what the bar draws: its contents grow and shrink
    /// with its height, as drawn at 32.
    fn content_scale(&self) -> f32 {
        self.monitor.scale * (self.height / BASE_H).max(0.1)
    }

    fn size_dip(&self) -> (f32, f32) {
        let s = self.content_scale();
        (self.rect.width() as f32 / s, self.rect.height() as f32 / s)
    }

    /// Draws `scene` (or the last one again).
    pub fn draw(&mut self, dev: &RenderDevice, text: &TextCache, theme: &Theme, scene: Option<Scene>) {
        if let Some(sc) = scene {
            self.scene = sc;
            self.chosen.retain(|id| self.scene.cards.iter().any(|c| c.id == *id));
        }
        let theme = &ink_for(theme, self.scene.transparent);
        // A closed line shows nothing but itself.
        if self.is_line() {
            if let Err(e) = draw_on(self.visual.content_surface(), &dev.dwrite, text, theme, self.monitor.scale, |_| {}) {
                log::debug(&format!("shelf bar draw failed: {e}"));
            }
            self.hits.clear();
            self.hover = None;
            let _ = self.visual.set_highlight(None, 0.0, Rgba(0, 0, 0, 0));
            return;
        }
        let (w, h) = self.size_dip();
        let sc = &self.scene;
        let chosen = &self.chosen;
        let ghost = self.ghost;
        let align = self.align;
        let s = self.content_scale();
        let was = self.scroll;
        let drop = self.drop_since.map(|t| t.elapsed().as_secs_f32());
        let lit = match self.hover {
            Some(Hit::Group(g)) => Some(g),
            _ => None,
        };
        let mut laid = None;
        // Laid out while drawing: the words are measured as they will be drawn.
        let res = draw_on(self.visual.content_surface(), &dev.dwrite, text, theme, s, |p| {
            let small = TextStyle { size: CHIP_TEXT, weight: 600, mono: true, ..TextStyle::default() };
            let measure = |p: &Painter, c: Chip| -> f32 {
                let words = match c {
                    Chip::Cpu | Chip::Ram => "100%".to_string(),
                    Chip::Up | Chip::Down => "999.9 KB/s".to_string(),
                    Chip::Clock(i) => sc.clocks.get(i).map(|(t, time)| format!("{t} {time}")).unwrap_or_default(),
                    Chip::Gap(w) => return w,
                };
                (p.text_width(&words, &small) + 29.0 + 10.0).ceil()
            };
            // Each end's chips, the dragged group lifted out and a gap where it lands.
            let lifted = ghost.map(|g| g.group);
            let side = |groups: &[Group]| -> Vec<(Group, Chip)> { groups.iter().filter(|g| Some(**g) != lifted).flat_map(|g| chips_of(*g, sc).into_iter().map(move |c| (*g, c))).collect() };
            let (mut lc, mut rc) = (side(&sc.left), side(&sc.right));
            let mut ghost_chips = Vec::new();
            if let Some(g) = ghost {
                ghost_chips = chips_of(g.group, sc);
                let gw: f32 = ghost_chips.iter().map(|c| measure(p, *c)).sum::<f32>() + SPACE * ghost_chips.len().saturating_sub(1) as f32;
                if let Some((s, at)) = g.spot
                    && !ghost_chips.is_empty()
                {
                    let list = if s == Side::Left { &mut lc } else { &mut rc };
                    // Before the `at`th group's first chip.
                    let mut seen = Vec::new();
                    let pos = list
                        .iter()
                        .position(|(grp, _)| {
                            if !seen.contains(grp) {
                                seen.push(*grp);
                            }
                            seen.len() > at
                        })
                        .unwrap_or(list.len());
                    list.insert(pos, (g.group, Chip::Gap(gw)));
                }
            }
            let left: Vec<f32> = lc.iter().map(|(_, c)| measure(p, *c)).collect();
            let right: Vec<f32> = rc.iter().map(|(_, c)| measure(p, *c)).collect();
            let label = TextStyle { size: CARD_TEXT, weight: 500, ..TextStyle::default() };
            let widths: Vec<f32> = sc.cards.iter().map(|c| card_width(c, p.text_width(&c.label, &label))).collect();
            let (parts, pill) = if chosen.is_empty() {
                (lay_out(w, h, &left, &right, &widths, align), None)
            } else {
                let (parts, at) = lay_out_with(w, h, &left, &right, &widths, align, paste_width(p, chosen.len(), h - 2.0 * EDGE));
                (parts, Some(at))
            };
            let scroll = was.clamp(0.0, max_scroll(&widths, parts.strip.w));
            paint(p, &parts, sc, (&lc, &rc), &widths, scroll, theme, drop, lit, chosen);
            let paste = pill.filter(|_| drop.is_none()).map(|r| draw_paste(p, r, chosen.len(), theme));
            if let Some(g) = ghost {
                let mut x = g.x - g.grab;
                let y = parts.strip.y;
                for c in &ghost_chips {
                    let cw = measure(p, *c);
                    let r = RectF { x, y: y - 1.0, w: cw, h: parts.strip.h };
                    // Lifted: a soft shadow under it, and a brighter pill.
                    p.round_rect(RectF { x: r.x + 1.0, y: r.y + 2.0, ..r }, CHIP_R, Rgba(0, 0, 0, 0x55));
                    p.round_rect(r, CHIP_R, Rgba(theme.accent.0, theme.accent.1, theme.accent.2, 0x60));
                    draw_chip(p, r, *c, sc, theme, false);
                    x += cw + SPACE;
                }
            }
            laid = Some((parts, widths, scroll, (lc, rc), paste));
        });
        if let Err(e) = res {
            log::debug(&format!("shelf bar draw failed: {e}"));
        }
        if let Some((parts, widths, scroll, chips, paste)) = laid {
            (self.parts, self.widths, self.scroll, self.chips, self.paste) = (parts, widths, scroll, chips, paste);
        }
        self.hits = self.hits_now();
        let _ = self.show_hover(self.hover, theme);
    }

    fn hits_now(&self) -> Vec<(RectF, Hit)> {
        let mut v = Vec::new();
        let strip = self.parts.strip;
        for (i, c) in self.scene.cards.iter().enumerate().take(self.widths.len()) {
            let r = card_rect(strip, &self.widths, i, self.scroll);
            if r.x + r.w <= strip.x || r.x >= strip.x + strip.w {
                continue;
            }
            // Cut at the strip's ends.
            let x0 = r.x.max(strip.x);
            let x1 = (r.x + r.w).min(strip.x + strip.w);
            v.push((RectF { x: x0, w: x1 - x0, ..r }, Hit::Card(c.id)));
        }
        if let Some((all, none)) = self.paste {
            v.push((all, Hit::PasteAll));
            v.push((none, Hit::ChooseNone));
        }
        if let Some(p) = self.parts.prev {
            v.push((p, Hit::Prev));
        }
        if let Some(n) = self.parts.next {
            v.push((n, Hit::Next));
        }
        for (r, (g, _)) in self.parts.left.iter().zip(&self.chips.0).chain(self.parts.right.iter().zip(&self.chips.1)) {
            v.push((*r, Hit::Group(*g)));
        }
        v.push((self.parts.panel, Hit::Panel));
        v.push((self.parts.settings, Hit::Settings));
        v
    }

    /// What is under a point on the screen (physical px).
    pub fn hit(&self, x: i32, y: i32) -> Option<Hit> {
        let s = self.content_scale();
        let (x, y) = ((x - self.rect.left) as f32 / s, (y - self.rect.top) as f32 / s);
        self.hits.iter().find(|(r, _)| x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h).map(|(_, h)| *h)
    }

    /// Where a group dragged to screen `x` would land, and where the pointer
    /// is along the bar (DIP).
    pub fn spot_at(&self, x: i32, dragged: Group) -> ((Side, usize), f32) {
        let s = self.content_scale();
        let xd = (x - self.rect.left) as f32 / s;
        // Each other group's span, from its first chip to its last.
        let mut spans: Vec<(Group, Side, f32, f32)> = Vec::new();
        for (side, parts, chips) in [(Side::Left, &self.parts.left, &self.chips.0), (Side::Right, &self.parts.right, &self.chips.1)] {
            for (r, (g, c)) in parts.iter().zip(chips) {
                if *g == dragged || matches!(c, Chip::Gap(_)) {
                    continue;
                }
                match spans.iter_mut().find(|o| o.0 == *g) {
                    Some(o) => o.3 = r.x + r.w,
                    None => spans.push((*g, side, r.x, r.x + r.w)),
                }
            }
        }
        let others: Vec<(Group, Side, f32)> = spans.into_iter().map(|(g, s, a, b)| (g, s, (a + b) / 2.0)).collect();
        (drop_spot(xd, self.size_dip().0, &others), xd)
    }

    /// Where a group starts along the bar (DIP), as last drawn.
    pub fn group_start(&self, g: Group) -> Option<f32> {
        self.parts.left.iter().zip(&self.chips.0).chain(self.parts.right.iter().zip(&self.chips.1)).find(|(_, (x, _))| *x == g).map(|(r, _)| r.x)
    }

    /// The bar's left edge on the screen and its scale.
    pub fn origin(&self) -> (i32, f32) {
        (self.rect.left, self.content_scale())
    }

    /// The card with this id, as last drawn.
    pub fn card(&self, id: u64) -> Option<&Card> {
        self.scene.cards.iter().find(|c| c.id == id)
    }

    pub fn scroll_by(&mut self, dip: f32) {
        self.scroll = (self.scroll + dip).clamp(0.0, max_scroll(&self.widths, self.parts.strip.w));
    }

    /// One page of cards along.
    pub fn page(&self) -> f32 {
        (self.parts.strip.w * 0.8).max(CARD_MIN + CARD_GAP)
    }

    /// Glides the highlight to `part` (or fades it). A group's chips light
    /// up each on its own, drawn with them: true when the bar must be drawn
    /// again for that.
    pub fn show_hover(&mut self, part: Option<Hit>, theme: &Theme) -> bool {
        let lit = |h: Option<Hit>| match h {
            Some(Hit::Group(g)) => Some(g),
            _ => None,
        };
        let redraw = lit(self.hover) != lit(part);
        self.hover = part;
        let theme = &ink_for(theme, self.scene.transparent);
        let s = self.content_scale();
        let glide = if lit(part).is_some() { None } else { part };
        let r = glide.and_then(|p| self.rect_of(p)).map(|r| RectF { x: r.x * s, y: r.y * s, w: r.w * s, h: r.h * s });
        let c = Rgba(theme.text.0, theme.text.1, theme.text.2, HOVER_ALPHA);
        // The arrows are round, and so is their highlight.
        let radius = match (part, r) {
            (Some(Hit::Prev | Hit::Next | Hit::PasteAll | Hit::ChooseNone), Some(r)) => r.h / 2.0,
            _ => CHIP_R * s,
        };
        if let Err(e) = self.visual.set_highlight(r, radius, c) {
            log::debug(&format!("shelf bar hover failed: {e}"));
        }
        redraw
    }

    /// Where a part is (DIP): a group of several chips, such as upload and
    /// download, is one part around all of them.
    fn rect_of(&self, part: Hit) -> Option<RectF> {
        self.hits.iter().filter(|(_, h)| *h == part).map(|(r, _)| *r).reduce(|a, b| {
            let (x0, y0) = (a.x.min(b.x), a.y.min(b.y));
            let (x1, y1) = ((a.x + a.w).max(b.x + b.w), (a.y + a.h).max(b.y + b.h));
            RectF { x: x0, y: y0, w: x1 - x0, h: y1 - y0 }
        })
    }

    pub fn hovered(&self) -> Option<Hit> {
        self.hover
    }

    /// Where a part is on the screen (physical px), as last drawn.
    pub fn part_on_screen(&self, part: Hit) -> Option<RectI> {
        let s = self.content_scale();
        let r = self.rect_of(part)?;
        let l = self.rect.left + (r.x * s).round() as i32;
        let t = self.rect.top + (r.y * s).round() as i32;
        Some(RectI { left: l, top: t, right: l + (r.w * s).round() as i32, bottom: t + (r.h * s).round() as i32 })
    }

    pub fn screen(&self) -> (RectI, f32) {
        (self.monitor.rect, self.monitor.scale)
    }
}

impl Drop for ShelfBar {
    fn drop(&mut self) {
        unsafe {
            let mut d = appbar_data(self.hwnd, RectI::default());
            SHAppBarMessage(ABM_REMOVE, &mut d);
            let _ = windows::Win32::System::Ole::RevokeDragDrop(self.hwnd);
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

/// The theme's own colour, fully covering, when the bar is solid.
fn solid_if(theme: &Theme, solid: bool) -> Theme {
    if !solid {
        return theme.clone();
    }
    let t = theme.tint;
    Theme { backdrop: crate::config::Backdrop::Solid, tint: Rgba(t.0, t.1, t.2, 0xFF), ..theme.clone() }
}

/// Without glass the bar's words stand on whatever is behind it: white while
/// Windows is dark, black while it is light, as on its own taskbar.
fn ink_for(theme: &Theme, transparent: bool) -> Theme {
    if !transparent {
        return theme.clone();
    }
    let (text, subtext) = ink(taskspeed::light_taskbar());
    Theme { text, subtext, ..theme.clone() }
}

fn ink(light: bool) -> (Rgba, Rgba) {
    if light { (Rgba(0x1A, 0x1A, 0x1A, 0xFF), Rgba(0x1A, 0x1A, 0x1A, 0xB0)) } else { (Rgba(0xFF, 0xFF, 0xFF, 0xFF), Rgba(0xFF, 0xFF, 0xFF, 0xB8)) }
}

fn faint(c: Rgba, a: u8) -> Rgba {
    Rgba(c.0, c.1, c.2, a)
}

/// A card's words.
const CARD_TEXT: f32 = 13.0;

/// The height the bar's contents are drawn for; others scale them.
const BASE_H: f32 = 32.0;

/// Text in the chips: one size, so icons, tags and values line up.
const CHIP_TEXT: f32 = 12.5;
const CHIP_ICON: f32 = 14.0;

fn chip(p: &mut Painter, r: RectF, glyph: char, words: &str, theme: &Theme, glyph_color: Rgba, pill: bool) {
    if pill {
        p.round_rect(r, CHIP_R, faint(theme.text, 0x10));
    }
    // Processor and memory are fine lines: a little bigger to be read.
    let size = if glyph == G_CPU || glyph == G_RAM { CHIP_ICON + 3.0 } else { CHIP_ICON };
    p.icon(glyph, RectF { x: r.x + 6.0, w: 20.0, ..r }, size, glyph_color);
    let st = TextStyle { size: CHIP_TEXT, weight: 600, color: theme.text, mono: true, ..TextStyle::default() };
    p.text(words, RectF { x: r.x + 29.0, w: r.w - 33.0, ..r }, &st);
}

/// One chip at an end: a meter, a clock, a speed, or the gap a dragged group leaves.
fn draw_chip(p: &mut Painter, r: RectF, c: Chip, sc: &Scene, theme: &Theme, pill: bool) {
    let m = sc.meters.unwrap_or_default();
    match c {
        Chip::Cpu => chip(p, r, G_CPU, &format!("{}%", m.cpu), theme, theme.text, pill),
        Chip::Ram => chip(p, r, G_RAM, &format!("{}%", m.ram), theme, theme.text, pill),
        Chip::Up => chip(p, r, G_UP, &meters::format_pair(m.up, m.down).0, theme, theme.subtext, pill),
        Chip::Down => chip(p, r, G_DOWN, &meters::format_pair(m.up, m.down).1, theme, theme.subtext, pill),
        Chip::Clock(i) => {
            let Some((tag, time)) = sc.clocks.get(i) else { return };
            // Tag and time in one size and one box, so they share a baseline.
            chip(p, r, G_CLOCK, &format!("{tag} {time}"), theme, theme.text, pill);
        }
        Chip::Gap(_) => p.round_rect_stroke(r, CHIP_R, 1.2, faint(theme.text, 0x50)),
    }
}

/// The drop pill's full width (DIP), and how long it takes to grow (s).
const DROP_W: f32 = 150.0;
const DROP_GROW: f32 = 0.22;

/// How wide the drop pill is `t` seconds after it came: it grows, easing out.
pub fn drop_width(t: f32) -> f32 {
    let k = (t / DROP_GROW).clamp(0.0, 1.0);
    DROP_W * (1.0 - (1.0 - k).powi(3))
}

/// A place to drop on, in the accent colour: it breathes, and its arrow bobs.
fn draw_drop_pill(p: &mut Painter, r: RectF, t: f32, theme: &Theme) {
    let tau = std::f32::consts::TAU;
    let pulse = (t * tau / 1.2).sin() * 0.5 + 0.5;
    let a = |lo: f32, hi: f32| (lo + (hi - lo) * pulse) as u8;
    let ac = theme.accent;
    p.round_rect(r, CHIP_R, Rgba(ac.0, ac.1, ac.2, a(34.0, 72.0)));
    let o = RectF { x: r.x + 0.75, y: r.y + 0.75, w: r.w - 1.5, h: r.h - 1.5 };
    p.round_rect_stroke(o, CHIP_R, 1.5, Rgba(ac.0, ac.1, ac.2, a(140.0, 250.0)));
    if r.w < 40.0 {
        return;
    }
    let bob = (t * tau / 0.9).sin() * 1.5;
    p.icon('\u{E896}', RectF { x: r.x + 10.0, y: r.y + bob, w: 20.0, h: r.h }, 13.0, theme.text);
    let st = TextStyle { size: CARD_TEXT, weight: 600, color: theme.text, ..TextStyle::default() };
    p.text(crate::i18n::tr("Drop here"), RectF { x: r.x + 36.0, w: (r.w - 44.0).max(0.0), ..r }, &st);
}

#[allow(clippy::too_many_arguments)]
fn paint(p: &mut Painter, parts: &Parts, sc: &Scene, chips: (&[(Group, Chip)], &[(Group, Chip)]), widths: &[f32], scroll: f32, theme: &Theme, drop: Option<f32>, lit: Option<Group>, chosen: &[u64]) {
    for (r, (g, c)) in parts.left.iter().zip(chips.0).chain(parts.right.iter().zip(chips.1)) {
        // The pointer is on this group: each of its chips lights up.
        if lit == Some(*g) && !matches!(c, Chip::Gap(_)) {
            p.round_rect(*r, CHIP_R, faint(theme.text, HOVER_ALPHA));
        }
        draw_chip(p, *r, *c, sc, theme, sc.pills && !sc.transparent);
    }
    // Cards, moved aside for the drop pill while something is dragged over.
    let strip = parts.strip;
    let (strip, scroll) = match drop {
        Some(t) => {
            // Cards gathered in the middle or at the right have room to the left.
            let (from, to) = if parts.prev.is_some() {
                (strip.x, strip.x + strip.w)
            } else {
                (parts.left.last().map_or(PAD, |l| l.x + l.w + SPACE) + SPACE, parts.right.first().map_or(parts.panel.x, |r| r.x) - SPACE)
            };
            let pw = drop_width(t);
            draw_drop_pill(p, RectF { x: from, w: pw, ..strip }, t, theme);
            let room = pw + CARD_GAP;
            (RectF { x: from + room, w: (to - from - room).max(0.0), ..strip }, scroll)
        }
        None => (strip, scroll),
    };
    if sc.cards.is_empty() && drop.is_none() {
        // The icon, some room, then the words: centred together.
        let st = TextStyle { size: 12.0, color: theme.subtext, ..TextStyle::default() };
        let words = crate::i18n::tr("Copy something and it shows up here");
        let tw = p.text_width(words, &st).ceil();
        let (icon_w, room) = (16.0, 8.0);
        let x = strip.x + ((strip.w - icon_w - room - tw) / 2.0).max(0.0);
        p.icon(G_EMPTY, RectF { x, w: icon_w, ..strip }, 13.0, theme.subtext);
        p.text(words, RectF { x: x + icon_w + room, w: tw + 2.0, ..strip }, &st);
    }
    // Cards slide out of sight softly where there are more.
    let more_left = scroll > 0.5;
    let more_right = scroll < max_scroll(widths, strip.w) - 0.5;
    p.push_fade(strip, 28.0, more_left, more_right);
    for (i, c) in sc.cards.iter().enumerate().take(widths.len()) {
        let r = card_rect(strip, widths, i, scroll);
        if r.x + r.w < strip.x || r.x > strip.x + strip.w {
            continue;
        }
        draw_card(p, r, i + 1, c, theme, sc.transparent);
        if let Some(n) = chosen.iter().position(|id| *id == c.id) {
            // A frame, and which one it is in place of the card's number.
            p.round_rect_stroke(RectF { x: r.x + 1.0, y: r.y + 1.0, w: r.w - 2.0, h: r.h - 2.0 }, CHIP_R - 1.0, 2.0, theme.accent);
            let dot = RectF { x: r.x + 6.0, y: r.y + (r.h - 18.0) / 2.0, w: 18.0, h: 18.0 };
            p.round_rect(dot, 9.0, theme.accent);
            p.text(&(n + 1).to_string(), dot, &TextStyle { size: 11.0, weight: 700, color: on_accent(theme.accent), align: Align::Center, ..TextStyle::default() });
        }
    }
    p.pop_fade();
    // The arrows sit on a round button, so they read as something to click.
    for (r, g) in [(parts.prev, G_PREV), (parts.next, G_NEXT)] {
        if let Some(r) = r {
            let radius = r.w.min(r.h) / 2.0;
            p.circle(r.x + r.w / 2.0, r.y + r.h / 2.0, radius, faint(theme.text, 0x1C));
            p.icon(g, r, 11.0, theme.text);
        }
    }
    p.icon(G_PANEL, parts.panel, 16.0, theme.text);
    p.icon(G_SETTINGS, parts.settings, 16.0, theme.text);
}

fn paste_words(n: usize) -> (String, TextStyle) {
    (crate::i18n::trf("Paste all ({})", &[&n]), TextStyle { size: CARD_TEXT, weight: 700, align: Align::Center, ..TextStyle::default() })
}

/// How wide "Paste all" and its × are together, `h` high.
fn paste_width(p: &Painter, n: usize, h: f32) -> f32 {
    let (words, st) = paste_words(n);
    p.text_width(&words, &st).ceil() + 28.0 + 4.0 + h
}

/// Draws them in `r`: where the two are.
fn draw_paste(p: &mut Painter, r: RectF, n: usize, theme: &Theme) -> (RectF, RectF) {
    let all = RectF { w: r.w - r.h - 4.0, ..r };
    let none = RectF { x: r.x + r.w - r.h, w: r.h, ..r };
    let (words, st) = paste_words(n);
    p.round_rect(all, r.h / 2.0, theme.accent);
    p.text(&words, all, &TextStyle { color: on_accent(theme.accent), ..st });
    p.circle(none.x + none.w / 2.0, none.y + none.h / 2.0, none.h / 2.0, faint(theme.text, 0x1C));
    p.icon('\u{E711}', none, 10.0, theme.text);
    (all, none)
}

pub(crate) fn draw_card(p: &mut Painter, r: RectF, n: usize, c: &Card, theme: &Theme, outline: bool) {
    if outline {
        // Inset by half the line, so the whole outline stays inside the card.
        let o = RectF { x: r.x + 0.5, y: r.y + 0.5, w: r.w - 1.0, h: r.h - 1.0 };
        p.round_rect_stroke(o, CHIP_R, 1.0, faint(theme.text, 0x70));
    } else {
        p.round_rect(r, CHIP_R, faint(theme.text, 0x14));
    }
    let num = TextStyle { size: 13.0, weight: 700, color: theme.text, align: Align::Center, mono: true, ..TextStyle::default() };
    p.text(&n.to_string(), RectF { x: r.x + 4.0, w: 22.0, ..r }, &num);
    let icon = RectF { x: r.x + 28.0, y: r.y + (r.h - 22.0) / 2.0, w: 22.0, h: 22.0 };
    match (&c.thumb, c.kind) {
        (Some(b), ClipKind::Image) => p.image(b, RectF { x: icon.x - 2.0, y: r.y + 3.0, w: 38.0, h: r.h - 6.0 }, 5.0),
        (Some(b), _) => p.image(b, icon, 0.0),
        (None, k) => {
            let g = match k {
                _ if c.private => G_LOCK,
                ClipKind::Text => G_TEXT,
                ClipKind::Link => G_LINK,
                ClipKind::Image => G_IMAGE,
                ClipKind::Files => G_FILES,
            };
            p.icon(g, icon, 15.0, theme.text);
        }
    }
    let after = if c.kind == ClipKind::Image && !c.private { 42.0 } else { 28.0 };
    let pin_w = if c.pinned { 16.0 } else { 0.0 };
    let st = TextStyle { size: CARD_TEXT, weight: 500, color: theme.text, ..TextStyle::default() };
    p.text(&c.label, RectF { x: icon.x + after, w: r.x + r.w - icon.x - after - 8.0 - pin_w, ..r }, &st);
    if c.pinned {
        p.icon(G_PINNED, RectF { x: r.x + r.w - 20.0, w: 16.0, ..r }, 10.0, theme.text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_drop_pill_grows_quickly_then_holds_its_width() {
        assert_eq!(drop_width(0.0), 0.0);
        assert!(drop_width(DROP_GROW / 2.0) > DROP_W / 2.0);
        assert_eq!(drop_width(DROP_GROW), DROP_W);
        assert_eq!(drop_width(5.0), DROP_W);
    }

    #[test]
    fn chips_go_to_the_ends_and_cards_between() {
        let p = lay_out(1000.0, 40.0, &[60.0, 60.0], &[90.0], &[120.0, 200.0], CardsAlign::Left);
        assert_eq!(p.left[0].x, PAD);
        assert_eq!(p.left[1].x, PAD + 60.0 + SPACE);
        assert!(p.right[0].x + p.right[0].w < p.panel.x);
        assert!(p.panel.x < p.settings.x && p.settings.x + p.settings.w <= 1000.0 - PAD + 0.01);
        assert!(p.strip.x > p.left[1].x + p.left[1].w && p.strip.x + p.strip.w < p.right[0].x);
        assert!(p.prev.is_none(), "two cards fit");
    }

    #[test]
    fn paste_all_takes_free_room_before_any_card_moves() {
        let cards = [100.0, 100.0];
        for a in [CardsAlign::Left, CardsAlign::Center, CardsAlign::Right] {
            let plain = lay_out(1000.0, 32.0, &[60.0], &[60.0], &cards, a);
            let (p, pill) = lay_out_with(1000.0, 32.0, &[60.0], &[60.0], &cards, a, 140.0);
            assert_eq!(p, plain, "nothing moves");
            assert!(pill.x >= p.strip.x + p.strip.w || pill.x + pill.w <= p.strip.x);
            assert!(pill.x >= p.left[0].x + p.left[0].w && pill.x + pill.w <= p.right[0].x);
        }
        // A full bar: the cards' strip ends sooner.
        let many = [150.0; 20];
        let plain = lay_out(900.0, 32.0, &[], &[60.0], &many, CardsAlign::Left);
        let (p, pill) = lay_out_with(900.0, 32.0, &[], &[60.0], &many, CardsAlign::Left, 140.0);
        assert_eq!((p.strip.x, p.right.len()), (plain.strip.x, 1));
        let n = p.next.unwrap();
        assert!(n.x + n.w <= pill.x && pill.x + pill.w <= p.right[0].x);
    }

    #[test]
    fn arrows_come_when_the_cards_do_not_fit() {
        let cards = [150.0; 20];
        let p = lay_out(600.0, 40.0, &[], &[], &cards, CardsAlign::Left);
        assert!(p.prev.is_some() && p.next.is_some());
        assert!(max_scroll(&cards, p.strip.w) > 0.0);
        assert_eq!(max_scroll(&[150.0], 600.0), 0.0);
    }

    #[test]
    fn cards_follow_each_other_at_their_own_widths() {
        let strip = RectF { x: 10.0, y: 0.0, w: 500.0, h: 30.0 };
        let w = [80.0, 200.0, 120.0];
        let r = card_rect(strip, &w, 2, 0.0);
        assert_eq!((r.x, r.w), (10.0 + 80.0 + 200.0 + 2.0 * CARD_GAP, 120.0));
        assert_eq!(card_rect(strip, &w, 1, 50.0).x, 10.0 + 80.0 + CARD_GAP - 50.0);
    }

    #[test]
    fn a_card_is_as_wide_as_its_words_within_limits() {
        let c = Card { id: 1, kind: ClipKind::Text, label: "hi".into(), text: None, pinned: false, private: false, thumb: None, image: None, files: Vec::new() };
        assert_eq!(card_width(&c, 1.0), CARD_MIN);
        assert_eq!(card_width(&c, 60.0), 28.0 + 28.0 + 10.0 + 60.0);
        assert_eq!(card_width(&c, 900.0), CARD_MAX);
    }

    #[test]
    fn the_strip_sits_on_what_is_below_it() {
        let mon = RectI { left: 0, top: 0, right: 1920, bottom: 1080 };
        let s = strip_above(mon, 1032, 1.0, 40.0);
        assert_eq!((s.top, s.bottom), (1032 - 40, 1032));
        let b = bar_in(s, 1.0);
        assert_eq!((b.left, b.right, b.top, b.bottom), (0, 1920, 992, 1032));
    }

    #[test]
    fn the_closed_line_is_island_wide_at_its_side() {
        let bar = RectI { left: 10, top: 990, right: 1910, bottom: 994 };
        let at = |a| {
            let r = line_in(bar, 200, a);
            (r.left, r.right, r.top, r.bottom)
        };
        assert_eq!(at(CardsAlign::Left), (10, 210, 990, 994));
        assert_eq!(at(CardsAlign::Center), (860, 1060, 990, 994));
        assert_eq!(at(CardsAlign::Right), (1710, 1910, 990, 994));
        assert_eq!(line_in(bar, 5000, CardsAlign::Center).width(), bar.width(), "never wider than the bar");
    }
    #[test]
    fn the_bar_stands_on_the_taskbar_or_the_edge() {
        let mon = RectI { left: 0, top: 0, right: 1366, bottom: 768 };
        assert_eq!(ShelfBar::floor(mon, Some(RectI { left: 0, top: 736, right: 1366, bottom: 768 })), 736);
        // Auto-hidden (moved off), at the side, at the top, or none.
        assert_eq!(ShelfBar::floor(mon, Some(RectI { left: 0, top: 766, right: 1366, bottom: 798 })), 768);
        assert_eq!(ShelfBar::floor(mon, Some(RectI { left: 0, top: 0, right: 48, bottom: 768 })), 768);
        assert_eq!(ShelfBar::floor(mon, Some(RectI { left: 0, top: 0, right: 1366, bottom: 32 })), 768);
        assert_eq!(ShelfBar::floor(mon, None), 768);
        // On another screen.
        assert_eq!(ShelfBar::floor(mon, Some(RectI { left: 1366, top: 736, right: 2732, bottom: 768 })), 768);
    }


    #[test]
    fn cards_that_fit_gather_left_in_the_middle_or_right() {
        let at = |a| lay_out(1000.0, 32.0, &[], &[], &[100.0, 100.0], a).strip;
        let (l, c, r) = (at(CardsAlign::Left), at(CardsAlign::Center), at(CardsAlign::Right));
        assert_eq!(l.w, 100.0 * 2.0 + CARD_GAP);
        assert!(l.x < c.x && c.x < r.x);
        assert_eq!((c.w, r.w), (l.w, l.w));
    }

    #[test]
    fn each_group_sits_at_one_end_once() {
        let n = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(ends(&n(&["meters", "clocks"]), &n(&["network"])), (vec![Group::Meters, Group::Clocks], vec![Group::Net]));
        assert_eq!(ends(&n(&["network", "meters", "network"]), &n(&["meters", "x"])), (vec![Group::Net, Group::Meters, Group::Clocks], vec![]));
        assert_eq!(ends(&[], &[]), (vec![Group::Meters, Group::Clocks], vec![Group::Net]));
    }

    #[test]
    fn a_dragged_group_lands_where_it_is_dropped() {
        let (l, r) = (vec![Group::Meters, Group::Clocks], vec![Group::Net]);
        assert_eq!(moved(&l, &r, Group::Meters, Side::Right, 1), (vec![Group::Clocks], vec![Group::Net, Group::Meters]));
        assert_eq!(moved(&l, &r, Group::Clocks, Side::Left, 0), (vec![Group::Clocks, Group::Meters], vec![Group::Net]));
        assert_eq!(moved(&l, &r, Group::Net, Side::Left, 9), (vec![Group::Meters, Group::Clocks, Group::Net], vec![]));
        let others = [(Group::Clocks, Side::Left, 150.0), (Group::Net, Side::Right, 900.0)];
        assert_eq!(drop_spot(60.0, 1000.0, &others), (Side::Left, 0));
        assert_eq!(drop_spot(200.0, 1000.0, &others), (Side::Left, 1));
        assert_eq!(drop_spot(950.0, 1000.0, &others), (Side::Right, 1));
        assert_eq!(drop_spot(700.0, 1000.0, &others), (Side::Right, 0));
    }


    #[test]
    fn a_bare_bar_writes_black_on_light_windows_and_white_on_dark() {
        assert_eq!(ink(true).0, Rgba(0x1A, 0x1A, 0x1A, 0xFF));
        assert_eq!(ink(false).0, Rgba(0xFF, 0xFF, 0xFF, 0xFF));
        let t = Theme::default();
        assert_eq!(ink_for(&t, false), t, "with glass the theme decides");
    }

    #[test]
    #[ignore = "a picture to look at"]
    fn picture_shelf_bar() {
        use crate::ui::painter::shot;
        let card = |id: u64, label: &str| Card { id, kind: ClipKind::Text, label: label.into(), text: None, pinned: false, private: false, thumb: None, image: None, files: Vec::new() };
        let sc = Scene {
            cards: (1..12).map(|i| card(i, "A line of copied words")).collect(),
            meters: Some(meters::Sample { cpu: 12, ram: 64, up: 0.4, down: 312.0 }),
            clocks: vec![("PHX".into(), "5:52 PM".into())],
            left: vec![Group::Meters, Group::Clocks],
            right: vec![Group::Net],
            pills: true,
            transparent: std::env::var("NP_TRANSPARENT").is_ok(),
        };
        let theme = Theme::default();
        let (w, h) = (1100.0, std::env::var("NP_HEIGHT").ok().and_then(|v| v.parse().ok()).unwrap_or(32.0));
        shot::take("shelf_bar", w as u32, h as u32 + 8, |p| {
            let chip_w = |s: &str| (p.text_width(s, &TextStyle { size: CHIP_TEXT, weight: 600, mono: true, ..TextStyle::default() }) + 39.0).ceil();
            let (lc, rc) = (vec![(Group::Meters, Chip::Cpu), (Group::Meters, Chip::Ram), (Group::Clocks, Chip::Clock(0))], vec![(Group::Net, Chip::Up), (Group::Net, Chip::Down)]);
            let left = [chip_w("100%"), chip_w("100%"), chip_w("PHX 5:52 PM")];
            let right = [chip_w("999.9 KB/s"), chip_w("999.9 KB/s")];
            let widths = vec![160.0; sc.cards.len()];
            let chosen: Vec<u64> = std::env::var("NP_CHOSEN").map(|_| vec![4, 3, 6]).unwrap_or_default();
            let (parts, at) = if chosen.is_empty() { (lay_out(w, h, &left, &right, &widths, CardsAlign::Left), None) } else { let (a, b) = lay_out_with(w, h, &left, &right, &widths, CardsAlign::Left, paste_width(p, 3, h - 2.0 * EDGE)); (a, Some(b)) };
            let drop = std::env::var("NP_DROP").ok().map(|_| 0.6);
            paint(p, &parts, &sc, (&lc, &rc), &widths, if drop.is_some() { 0.0 } else { 200.0 }, &theme, drop, std::env::var("NP_LIT").ok().map(|_| Group::Net), &chosen);
            if let Some(r) = at {
                draw_paste(p, r, chosen.len(), &theme);
            }
        });
    }

}
