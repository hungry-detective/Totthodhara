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
pub mod import;
pub mod meters;
pub mod board;
pub mod menu;
pub mod peek;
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

use crate::clipboard::store::ClipKind;
use crate::config::{Rgba, ShelfBarCfg, Theme};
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
/// A card's narrowest and widest (DIP); in between it fits its words.
const CARD_MIN: f32 = 72.0;
const CARD_MAX: f32 = 300.0;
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

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Hit {
    Card(u64),
    Prev,
    Next,
    Panel,
    Settings,
    /// The network speed's chips: they can be dragged to Windows' taskbar.
    Net,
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
pub fn lay_out(w: f32, h: f32, left: &[f32], right: &[f32], cards: &[f32]) -> Parts {
    let chip_h = h - 2.0 * SPACE;
    let y = SPACE;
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
        let p = RectF { x: from, y, w: ARROW_W, h: chip_h };
        let n = RectF { x: to - ARROW_W, y, w: ARROW_W, h: chip_h };
        from += ARROW_W + 2.0;
        to -= ARROW_W + 2.0;
        (Some(p), Some(n))
    } else {
        (None, None)
    };
    Parts { left: l, right: r, strip: RectF { x: from, y, w: (to - from).max(0.0), h: chip_h }, prev, next, panel, settings }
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
    pub show_meters: bool,
    pub show_net: bool,
    pub clocks: Vec<(String, String)>,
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
    scene: Scene,
    hover: Option<Hit>,
    pub tracking: bool,
    /// Each card's width, as last drawn (DIP).
    widths: Vec<f32>,
}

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
            scene: Scene::default(),
            hover: None,
            tracking: false,
            widths: Vec::new(),
        };
        bar.visual.set_theme(theme)?;
        unsafe {
            let mut d = appbar_data(hwnd, RectI::default());
            SHAppBarMessage(ABM_NEW, &mut d);
        }
        bar.place(dev);
        Ok(bar)
    }

    pub fn set_theme(&mut self, theme: &Theme) {
        if let Err(e) = self.visual.set_theme(theme) {
            log::debug(&format!("shelf bar theme failed: {e}"));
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
        let strip = strip_above(mon, bottom, s, self.height);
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
        if self.strip == Some(strip) && self.rect == bar_in(strip, s) {
            fix_work(strip);
            return;
        }
        let mut d = appbar_data(self.hwnd, strip);
        unsafe { SHAppBarMessage(ABM_SETPOS, &mut d) };
        self.strip = Some(strip);
        fix_work(strip);
        let r = bar_in(strip, s);
        log::debug(&format!("shelf bar: monitor {mon:?} scale {s}, Windows gave bottom {}, bar {r:?}", d.rc.bottom));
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
            .and_then(|_| self.visual.set_shape(size, Vector2 { x: 0.0, y: 0.0 }, RADIUS * s, None, 0.0, false));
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

    fn size_dip(&self) -> (f32, f32) {
        let s = self.monitor.scale;
        (self.rect.width() as f32 / s, self.rect.height() as f32 / s)
    }

    /// Draws `scene` (or the last one again).
    pub fn draw(&mut self, dev: &RenderDevice, text: &TextCache, theme: &Theme, scene: Option<Scene>) {
        if let Some(sc) = scene {
            self.scene = sc;
        }
        let (w, h) = self.size_dip();
        let sc = &self.scene;
        let s = self.monitor.scale;
        let was = self.scroll;
        let mut laid = None;
        // Laid out while drawing: the words are measured as they will be drawn.
        let res = draw_on(self.visual.content_surface(), &dev.dwrite, text, theme, s, |p| {
            let small = TextStyle { size: CHIP_TEXT, weight: 600, mono: true, ..TextStyle::default() };
            let measure = |p: &Painter, s: &str| (p.text_width(s, &small) + 29.0 + 10.0).ceil();
            let mut left = Vec::new();
            if sc.show_meters && sc.meters.is_some() {
                left.push(measure(p, "100%"));
                left.push(measure(p, "100%"));
            }
            for (tag, time) in &sc.clocks {
                left.push(measure(p, &format!("{tag} {time}")));
            }
            let mut right = Vec::new();
            if sc.show_net && sc.meters.is_some() {
                right.push(measure(p, "999.9 KB/s"));
                right.push(measure(p, "999.9 KB/s"));
            }
            let label = TextStyle { size: CARD_TEXT, weight: 500, ..TextStyle::default() };
            let widths: Vec<f32> = sc.cards.iter().map(|c| card_width(c, p.text_width(&c.label, &label))).collect();
            let parts = lay_out(w, h, &left, &right, &widths);
            let scroll = was.clamp(0.0, max_scroll(&widths, parts.strip.w));
            paint(p, &parts, sc, &widths, scroll, theme);
            laid = Some((parts, widths, scroll));
        });
        if let Err(e) = res {
            log::debug(&format!("shelf bar draw failed: {e}"));
        }
        if let Some((parts, widths, scroll)) = laid {
            (self.parts, self.widths, self.scroll) = (parts, widths, scroll);
        }
        self.hits = self.hits_now();
        self.show_hover(self.hover, theme);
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
        if let Some(p) = self.parts.prev {
            v.push((p, Hit::Prev));
        }
        if let Some(n) = self.parts.next {
            v.push((n, Hit::Next));
        }
        for r in &self.parts.right {
            v.push((*r, Hit::Net));
        }
        v.push((self.parts.panel, Hit::Panel));
        v.push((self.parts.settings, Hit::Settings));
        v
    }

    /// What is under a point on the screen (physical px).
    pub fn hit(&self, x: i32, y: i32) -> Option<Hit> {
        let s = self.monitor.scale;
        let (x, y) = ((x - self.rect.left) as f32 / s, (y - self.rect.top) as f32 / s);
        self.hits.iter().find(|(r, _)| x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h).map(|(_, h)| *h)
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

    /// Glides the highlight to `part` (or fades it).
    pub fn show_hover(&mut self, part: Option<Hit>, theme: &Theme) {
        self.hover = part;
        let s = self.monitor.scale;
        let r = part.and_then(|p| self.hits.iter().find(|(_, h)| *h == p)).map(|(r, _)| RectF { x: r.x * s, y: r.y * s, w: r.w * s, h: r.h * s });
        let c = Rgba(theme.text.0, theme.text.1, theme.text.2, HOVER_ALPHA);
        if let Err(e) = self.visual.set_highlight(r, CHIP_R * s, c) {
            log::debug(&format!("shelf bar hover failed: {e}"));
        }
    }

    pub fn hovered(&self) -> Option<Hit> {
        self.hover
    }

    /// Where a part is on the screen (physical px), as last drawn.
    pub fn part_on_screen(&self, part: Hit) -> Option<RectI> {
        let s = self.monitor.scale;
        let (r, _) = self.hits.iter().find(|(_, h)| *h == part)?;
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

fn faint(c: Rgba, a: u8) -> Rgba {
    Rgba(c.0, c.1, c.2, a)
}

/// A card's words.
const CARD_TEXT: f32 = 13.0;

/// Text in the chips: one size, so icons, tags and values line up.
const CHIP_TEXT: f32 = 12.5;
const CHIP_ICON: f32 = 14.0;

/// A memory stick, plainer than the icon font's: a body with a notch-free
/// outline and four pins below, centred on (`cx`, `cy`).
fn ram_icon(p: &mut Painter, cx: f32, cy: f32, c: Rgba) {
    // A memory module seen from the front: its outline, and the chips in it.
    let body = RectF { x: cx - 8.0, y: cy - 5.0, w: 16.0, h: 10.0 };
    p.round_rect_stroke(body, 2.0, 1.3, c);
    let inner = RectF { x: body.x + 2.6, y: body.y + 2.6, w: body.w - 5.2, h: body.h - 5.2 };
    let n = 4;
    let gap = 0.9;
    let w = (inner.w - gap * (n - 1) as f32) / n as f32;
    for i in 0..n {
        p.round_rect(RectF { x: inner.x + i as f32 * (w + gap), w, ..inner }, 0.4, c);
    }
}

fn chip(p: &mut Painter, r: RectF, glyph: char, words: &str, theme: &Theme, glyph_color: Rgba) {
    p.round_rect(r, CHIP_R, faint(theme.text, 0x10));
    if glyph == G_RAM {
        ram_icon(p, r.x + 16.0, r.y + r.h / 2.0, glyph_color);
    } else {
        p.icon(glyph, RectF { x: r.x + 7.0, w: 18.0, ..r }, CHIP_ICON, glyph_color);
    }
    let st = TextStyle { size: CHIP_TEXT, weight: 600, color: theme.text, mono: true, ..TextStyle::default() };
    p.text(words, RectF { x: r.x + 29.0, w: r.w - 33.0, ..r }, &st);
}

fn paint(p: &mut Painter, parts: &Parts, sc: &Scene, widths: &[f32], scroll: f32, theme: &Theme) {
    let mut left = parts.left.iter();
    if sc.show_meters
        && let Some(m) = sc.meters
    {
        if let Some(r) = left.next() {
            chip(p, *r, G_CPU, &format!("{}%", m.cpu), theme, theme.text);
        }
        if let Some(r) = left.next() {
            chip(p, *r, G_RAM, &format!("{}%", m.ram), theme, theme.text);
        }
    }
    for ((tag, time), r) in sc.clocks.iter().zip(left) {
        p.round_rect(*r, CHIP_R, faint(theme.text, 0x10));
        p.icon(G_CLOCK, RectF { x: r.x + 7.0, w: 18.0, ..*r }, CHIP_ICON, theme.text);
        // Tag and time in one size and one box, so they share a baseline.
        let st = TextStyle { size: CHIP_TEXT, weight: 600, color: theme.text, mono: true, ..TextStyle::default() };
        p.text(&format!("{tag} {time}"), RectF { x: r.x + 29.0, w: r.w - 33.0, ..*r }, &st);
    }
    if sc.show_net
        && let Some(m) = sc.meters
    {
        let (up, down) = meters::format_pair(m.up, m.down);
        if let [u, d] = parts.right[..] {
            chip(p, u, G_UP, &up, theme, theme.subtext);
            chip(p, d, G_DOWN, &down, theme, theme.subtext);
        }
    }
    // Cards.
    let strip = parts.strip;
    if sc.cards.is_empty() {
        let st = TextStyle { size: 12.0, color: theme.subtext, align: Align::Center, ..TextStyle::default() };
        p.icon(G_EMPTY, RectF { x: strip.x + strip.w / 2.0 - 110.0, w: 20.0, ..strip }, 13.0, theme.subtext);
        p.text(crate::i18n::tr("Copy something and it shows up here"), strip, &st);
    }
    p.push_clip(strip);
    for (i, c) in sc.cards.iter().enumerate().take(widths.len()) {
        let r = card_rect(strip, widths, i, scroll);
        if r.x + r.w < strip.x || r.x > strip.x + strip.w {
            continue;
        }
        draw_card(p, r, i + 1, c, theme);
    }
    p.pop_clip();
    // The arrows sit on a round button, so they read as something to click.
    for (r, g) in [(parts.prev, G_PREV), (parts.next, G_NEXT)] {
        if let Some(r) = r {
            let radius = (r.w.min(r.h) / 2.0 - 1.0).max(6.0);
            p.circle(r.x + r.w / 2.0, r.y + r.h / 2.0, radius, faint(theme.text, 0x1C));
            p.icon(g, r, 11.0, theme.text);
        }
    }
    p.icon(G_PANEL, parts.panel, 16.0, theme.text);
    p.icon(G_SETTINGS, parts.settings, 16.0, theme.text);
}

fn draw_card(p: &mut Painter, r: RectF, n: usize, c: &Card, theme: &Theme) {
    p.round_rect(r, CHIP_R, faint(theme.text, 0x14));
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
            p.icon(g, icon, 15.0, theme.accent);
        }
    }
    let after = if c.kind == ClipKind::Image && !c.private { 42.0 } else { 28.0 };
    let pin_w = if c.pinned { 16.0 } else { 0.0 };
    let st = TextStyle { size: CARD_TEXT, weight: 500, color: theme.text, ..TextStyle::default() };
    p.text(&c.label, RectF { x: icon.x + after, w: r.x + r.w - icon.x - after - 8.0 - pin_w, ..r }, &st);
    if c.pinned {
        p.icon(G_PINNED, RectF { x: r.x + r.w - 20.0, w: 16.0, ..r }, 10.0, theme.accent);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chips_go_to_the_ends_and_cards_between() {
        let p = lay_out(1000.0, 40.0, &[60.0, 60.0], &[90.0], &[120.0, 200.0]);
        assert_eq!(p.left[0].x, PAD);
        assert_eq!(p.left[1].x, PAD + 60.0 + SPACE);
        assert!(p.right[0].x + p.right[0].w < p.panel.x);
        assert!(p.panel.x < p.settings.x && p.settings.x + p.settings.w <= 1000.0 - PAD + 0.01);
        assert!(p.strip.x > p.left[1].x + p.left[1].w && p.strip.x + p.strip.w < p.right[0].x);
        assert!(p.prev.is_none(), "two cards fit");
    }

    #[test]
    fn arrows_come_when_the_cards_do_not_fit() {
        let cards = [150.0; 20];
        let p = lay_out(600.0, 40.0, &[], &[], &cards);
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

}
