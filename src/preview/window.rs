//! The preview's window: glass in the middle of the screen, never taking
//! the keyboard.

use std::collections::HashMap;
use std::sync::Once;

use windows::Foundation::Numerics::Vector2;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Direct2D::ID2D1Bitmap1;
use windows::Win32::Graphics::Dwm::{DWMWA_USE_HOSTBACKDROPBRUSH, DwmSetWindowAttribute};
use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromWindow, ScreenToClient};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetCapture, ReleaseCapture, SetCapture, VK_END, VK_HOME, VK_PRIOR};
use windows::Win32::UI::WindowsAndMessaging::{
    CS_DBLCLKS, CreateWindowExW, DefWindowProcW, DestroyWindow, GWLP_USERDATA, GetClientRect, GetWindowLongPtrW, HWND_TOPMOST, IDC_ARROW, LoadCursorW, MA_NOACTIVATE,
    PostMessageW, RegisterClassExW, SWP_NOACTIVATE, SWP_SHOWWINDOW, SetWindowLongPtrW, SetWindowPos, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE,
    WM_MOUSEHWHEEL, WM_MOUSEMOVE, WM_MOUSEWHEEL,
    WNDCLASSEXW, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{BOOL, PCWSTR, Result, w};

use super::content::{self, Body, Loaded, Pixels};
use super::pages::{self, on_view, thumb};
use super::player::{self, Player};
use super::{Signal, keys};
use crate::config::{Rgba, Theme};
use crate::events::WM_APP_PREVIEW;
use crate::layout::RectF;
use crate::log;
use crate::monitors::{self, MonitorInfo};
use crate::render::device::RenderDevice;
use crate::render::image::upload_pbgra;
use crate::render::island::IslandVisual;
use crate::ui::painter::{Align, Painter, TextCache, TextStyle, draw_on};

const CLASS: PCWSTR = w!("TotthodharaPreview");

/// Sizes in DIP.
const RADIUS: f32 = 18.0;
const HEAD: f32 = 52.0;
const PAD: f32 = 12.0;
const BUTTON: f32 = 36.0;
/// A picture never gets more of the screen than this, nor less room than that.
const SHARE: f32 = 0.78;
const LEAST: (f32, f32) = (400.0, 180.0);
const TEXT_PAGE: (f32, f32) = (780.0, 620.0);
const ICON_PAGE: (f32, f32) = (400.0, 190.0);
const ICON: f32 = 128.0;
/// The widest a video plays, and a sound's window.
const VIDEO_W: f32 = 960.0;
const SOUND_PAGE: (f32, f32) = (460.0, 230.0);
const LINE_H: f32 = 18.0;
const TEXT: f32 = 13.0;
/// How far one notch of the wheel goes.
const WHEEL_LINES: f32 = 3.0;
const WHEEL_PAGE: f32 = 100.0;
/// The scrollbar beside pages and text.
const BAR: f32 = 14.0;
/// How much a notch, a key or a button enlarges, and pressing twice.
const STEP: f32 = 1.2;
const TWICE: f32 = 2.5;
const PERCENT_W: f32 = 46.0;
const DENSE: u8 = 0xF6;
const TAB: &str = "    ";

const GLYPH_OPEN: char = '\u{E8A7}';
const GLYPH_CLOSER: char = '\u{E8A3}';
const GLYPH_FARTHER: char = '\u{E71F}';
const GLYPH_CLOSE: char = '\u{E711}';

#[derive(Debug, Clone, Copy, PartialEq)]
enum Held {
    Nothing,
    Scrollbar,
    /// The player's line.
    Line,
    /// The picture or page itself: from where, and how it was scrolled then.
    Sheet { from: (f32, f32), was: (f32, f32) },
}

/// How the wheel turned.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Turn {
    pub by: i16,
    /// With Ctrl, as two fingers spread on a touchpad come too.
    pub zooms: bool,
    pub sideways: bool,
}

impl Turn {
    /// With its place, in one number for a message.
    fn packed(self, at: isize) -> isize {
        (at & 0xFFFF_FFFF) | ((self.by as u16 as isize) << 32) | ((self.zooms as isize) << 48) | ((self.sideways as isize) << 49)
    }

    pub fn from_packed(v: isize) -> Turn {
        Turn { by: (v >> 32) as i16, zooms: (v >> 48) & 1 == 1, sideways: (v >> 49) & 1 == 1 }
    }
}

/// Where the view starts after `old` became `new` long, so that what is at
/// `at` of the `view` stays there. Shorter than the view, it is in the middle.
fn kept(from: f32, at: f32, view: f32, old: f32, new: f32) -> f32 {
    let start = if old < view { (view - old) / 2.0 } else { -from };
    let part = ((at - start) / old.max(1.0)).clamp(0.0, 1.0);
    (part * new - at).clamp(0.0, (new - view).max(0.0))
}

/// What moves the pages or the text.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Move {
    /// The wheel's turn; a touchpad's is smaller than a notch.
    Wheel(i32),
    /// Page Up or Down, Home or End.
    Key(u16),
    /// The scrollbar held at this height of the window.
    Track(f32),
}

/// Where that leads from `top`, with `page` of `all` on view.
fn moved(by: Move, top: f32, page: f32, all: f32, notch: f32) -> f32 {
    let last = (all - page).max(0.0);
    let to = match by {
        Move::Wheel(turn) => top - turn as f32 / 120.0 * notch,
        Move::Key(k) if k == VK_HOME.0 => 0.0,
        Move::Key(k) if k == VK_END.0 => last,
        Move::Key(k) => top + if k == VK_PRIOR.0 { -0.9 } else { 0.9 } * page,
        Move::Track(y) => {
            let len = thumb(top, page, all, page).map_or(0.0, |t| t.1);
            last * ((y - HEAD - len / 2.0) / (page - len).max(1.0))
        }
    };
    to.clamp(0.0, last)
}

/// The body's size (DIP) for a file on a screen of `screen` DIP.
fn body_size(body: &Body, screen: (f32, f32), scale: f32) -> (f32, f32) {
    let most = (screen.0 * SHARE, screen.1 * SHARE - HEAD);
    match body {
        Body::Picture(p) => {
            let own = (p.size.0.max(1) as f32 / scale, p.size.1.max(1) as f32 / scale);
            let k = (most.0 / own.0).min(most.1 / own.1).min(1.0);
            ((own.0 * k).round(), (own.1 * k).round())
        }
        Body::Text(_) => (TEXT_PAGE.0.min(most.0), TEXT_PAGE.1.min(most.1)),
        Body::Pages(s) => {
            let w = s.wide.min(most.0 - BAR);
            (w + BAR, s.height(w).min(most.1))
        }
        Body::Media { video: true, still } => {
            let own = still.as_ref().map_or((16.0, 9.0), |p| (p.size.0.max(1) as f32, p.size.1.max(1) as f32));
            let k = (most.0.min(VIDEO_W) / own.0).min((most.1 - player::BAR_H) / own.1);
            ((own.0 * k).round(), (own.1 * k).round() + player::BAR_H)
        }
        Body::Media { video: false, .. } => SOUND_PAGE,
        Body::Icon(_) => ICON_PAGE,
    }
}

/// `text` in lines of at most `cols` characters.
fn lines(text: &str, cols: usize) -> Vec<String> {
    let cols = cols.max(8);
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.replace('\t', TAB);
        let chars: Vec<char> = line.chars().filter(|c| !c.is_control()).collect();
        if chars.is_empty() {
            out.push(String::new());
        }
        out.extend(chars.chunks(cols).map(|c| c.iter().collect::<String>()));
    }
    out
}

/// The theme with a thicker tint: what is behind must not show through the
/// words of a text.
fn dense(theme: &Theme) -> Theme {
    let t = theme.tint;
    Theme { tint: Rgba(t.0, t.1, t.2, t.3.max(DENSE)), ..theme.clone() }
}

/// The header's buttons for a window `w` DIP wide: smaller, larger, open,
/// close. The first two are only there for what can be enlarged.
fn buttons(w: f32) -> [RectF; 4] {
    let y = (HEAD - BUTTON) / 2.0;
    let close = RectF { x: w - PAD - BUTTON + 4.0, y, w: BUTTON, h: BUTTON };
    [3.0, 2.0, 1.0, 0.0].map(|k| RectF { x: close.x - k * BUTTON, ..close })
}

fn register_class() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| unsafe {
        let Ok(instance) = GetModuleHandleW(None) else { return };
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: CS_DBLCLKS,
            lpfnWndProc: Some(wndproc),
            hInstance: instance.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: CLASS,
            ..Default::default()
        };
        RegisterClassExW(&wc);
    });
}

/// Clicks and the wheel go to the island's window, which owns everything.
unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        let say = |s: Signal, l: isize| {
            let island = HWND(GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut _);
            let _ = PostMessageW(Some(island), WM_APP_PREVIEW, WPARAM(s as usize), LPARAM(l));
        };
        match msg {
            WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK | WM_MOUSEMOVE => {
                let scale = windows::Win32::UI::HiDpi::GetDpiForWindow(hwnd).max(96) as f32 / 96.0;
                let (x, y) = ((lp.0 & 0xFFFF) as i16 as f32 / scale, ((lp.0 >> 16) & 0xFFFF) as i16 as f32 / scale);
                let at = (x as i16 as u16 as isize) | ((y as i16 as isize) << 16);
                if msg != WM_MOUSEMOVE && y > HEAD {
                    SetCapture(hwnd);
                    say(if msg == WM_LBUTTONDBLCLK { Signal::Double } else { Signal::Press }, at);
                } else if GetCapture() == hwnd {
                    say(Signal::Drag, at);
                }
                LRESULT(0)
            }
            WM_LBUTTONUP if GetCapture() == hwnd => {
                let _ = ReleaseCapture();
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                let mut r = Default::default();
                let _ = GetClientRect(hwnd, &mut r);
                let scale = windows::Win32::UI::HiDpi::GetDpiForWindow(hwnd).max(96) as f32 / 96.0;
                let (x, y) = ((lp.0 & 0xFFFF) as i16 as f32 / scale, ((lp.0 >> 16) & 0xFFFF) as i16 as f32 / scale);
                let [farther, closer, open, close] = buttons(r.right as f32 / scale);
                if close.contains(x, y) {
                    say(Signal::Close, 0);
                } else if open.contains(x, y) {
                    say(Signal::Open, 0);
                } else if closer.contains(x, y) {
                    say(Signal::Closer, 0);
                } else if farther.contains(x, y) {
                    say(Signal::Farther, 0);
                }
                LRESULT(0)
            }
            WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
                let mut pt = POINT { x: (lp.0 & 0xFFFF) as i16 as i32, y: ((lp.0 >> 16) & 0xFFFF) as i16 as i32 };
                let _ = ScreenToClient(hwnd, &mut pt);
                let scale = windows::Win32::UI::HiDpi::GetDpiForWindow(hwnd).max(96) as f32 / 96.0;
                let at = ((pt.x as f32 / scale) as i16 as u16 as isize) | (((pt.y as f32 / scale) as i16 as isize) << 16);
                let turn = ((wp.0 >> 16) & 0xFFFF) as i16;
                // Shift, or a wheel that tips, goes sideways.
                let (tips, shift, ctrl) = (msg == WM_MOUSEHWHEEL, wp.0 & 0x04 != 0, wp.0 & 0x08 != 0);
                let turn = Turn { by: if tips { turn.saturating_neg() } else { turn }, zooms: ctrl && !tips, sideways: tips || shift };
                say(Signal::Wheel, turn.packed(at));
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

pub struct PreviewWindow {
    hwnd: HWND,
    visual: IslandVisual,
    file: Loaded,
    picture: Option<ID2D1Bitmap1>,
    lines: Vec<String>,
    /// How far down it is scrolled (DIP).
    top: f32,
    /// And how far to the right, once enlarged.
    left: f32,
    /// How much it is enlarged; 1 as it first fits.
    zoom: f32,
    /// A sharper picture was asked for.
    sharp: bool,
    /// The pages' pictures and how wide they were asked for (px); None while
    /// the first is being made.
    pages: HashMap<usize, (u32, Option<ID2D1Bitmap1>)>,
    player: Option<Player>,
    /// How the player was when last drawn.
    played: player::State,
    /// What the pressed button holds.
    held: Held,
    size: (f32, f32),
    scale: f32,
}

impl PreviewWindow {
    pub fn open(file: Loaded, explorer: HWND, island: HWND, dev: &RenderDevice, text: &TextCache, theme: &Theme) -> Result<PreviewWindow> {
        register_class();
        let ex = WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP;
        let hwnd =
            unsafe { CreateWindowExW(ex, CLASS, w!("Totthodhara preview"), WS_POPUP, 0, 0, 16, 16, None, None, Some(GetModuleHandleW(None)?.into()), None)? };
        let on = BOOL(1);
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, island.0 as isize);
            let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_HOSTBACKDROPBRUSH, (&on as *const BOOL).cast(), size_of::<BOOL>() as u32);
        }
        let visual = IslandVisual::new(dev, hwnd).inspect_err(|_| unsafe {
            let _ = DestroyWindow(hwnd);
        })?;
        // From here on dropping it destroys the window.
        let mut w = PreviewWindow { hwnd, visual, file, picture: None, lines: Vec::new(), top: 0.0, left: 0.0, zoom: 1.0, sharp: false, pages: HashMap::new(), player: None, played: player::State::default(), held: Held::Nothing, size: LEAST, scale: 1.0 };
        w.visual.set_theme(&dense(theme))?;
        w.refresh(explorer, dev, text, theme)?;
        let middle = Vector2 { x: w.size.0 * w.scale / 2.0, y: w.size.1 * w.scale / 2.0 };
        w.visual.pop(middle, true)?;
        Ok(w)
    }

    pub fn file(&self) -> &Loaded {
        &self.file
    }

    /// Shows another file in the same window.
    pub fn show(&mut self, file: Loaded, explorer: HWND, dev: &RenderDevice, text: &TextCache, theme: &Theme) -> Result<()> {
        self.file = file;
        self.refresh(explorer, dev, text, theme)
    }

    fn refresh(&mut self, explorer: HWND, dev: &RenderDevice, text: &TextCache, theme: &Theme) -> Result<()> {
        let mon: MonitorInfo = monitors::info_for(unsafe { MonitorFromWindow(explorer, MONITOR_DEFAULTTONEAREST) }).ok_or_else(windows::core::Error::empty)?;
        let s = mon.scale;
        self.scale = s;
        let (bw, bh) = body_size(&self.file.body, (mon.rect.width() as f32 / s, mon.rect.height() as f32 / s), s);
        self.size = (bw.max(LEAST.0) + 2.0 * PAD, bh.max(LEAST.1) + HEAD + PAD);
        self.picture = match &self.file.body {
            Body::Picture(p) | Body::Icon(Some(p)) | Body::Media { still: Some(p), .. } => Some(upload_pbgra(dev, p.size.0, p.size.1, &p.data)?),
            Body::Text(_) | Body::Pages(_) | Body::Icon(None) | Body::Media { still: None, .. } => None,
        };
        // The graphics card has it now; only its size is still needed.
        if let Body::Picture(p) | Body::Icon(Some(p)) | Body::Media { still: Some(p), .. } = &mut self.file.body {
            p.data = Vec::new();
        }
        (self.top, self.left, self.zoom, self.sharp) = (0.0, 0.0, 1.0, false);
        self.pages.clear();
        self.player = None;
        self.played = player::State::default();
        self.held = Held::Nothing;
        self.lines = Vec::new();
        let (w, h) = ((self.size.0 * s).round(), (self.size.1 * s).round());
        self.visual.resize_content(dev, w, h)?;
        self.visual.set_shape(Vector2 { x: w, y: h }, Vector2 { x: 0.0, y: 0.0 }, RADIUS * s, None, 0.0, false)?;
        if let Body::Media { video, .. } = self.file.body {
            let at = video.then(|| self.stage());
            self.player = Player::start(dev, self.visual.over(), &self.file.path, at, s).inspect_err(|e| log::debug(&format!("preview can't play: {e}"))).ok();
            self.played = self.player.as_ref().map_or(player::State { failed: true, ..Default::default() }, Player::state);
        }
        self.draw(dev, text, theme)?;
        self.tell_keys();
        let (x, y) = (mon.rect.left + (mon.rect.width() - w as i32) / 2, mon.rect.top + (mon.rect.height() - h as i32) / 2);
        unsafe { SetWindowPos(self.hwnd, Some(HWND_TOPMOST), x, y, w as i32, h as i32, SWP_NOACTIVATE | SWP_SHOWWINDOW) }
    }

    fn body_rect(&self) -> RectF {
        RectF { x: PAD, y: HEAD, w: self.size.0 - 2.0 * PAD, h: self.size.1 - HEAD - PAD }
    }

    /// Where a video plays, above its controls.
    fn stage(&self) -> RectF {
        let b = self.body_rect();
        RectF { h: b.h - player::BAR_H, ..b }
    }

    fn controls(&self) -> RectF {
        let b = self.body_rect();
        RectF { y: b.y + b.h - player::BAR_H + 4.0, h: player::BAR_H, ..b }
    }

    /// The player's time goes on.
    pub fn tick(&mut self, dev: &RenderDevice, text: &TextCache, theme: &Theme) {
        let Some(s) = self.player.as_ref().map(Player::state) else { return };
        let line = player::parts(self.controls()).1;
        let seen = |s: &player::State| (s.at as u32, s.len as u32, (s.at / s.len.max(0.01) * line.w) as i32, s.playing, s.muted, s.failed);
        if seen(&s) != seen(&self.played) {
            self.played = s;
            self.redraw(dev, text, theme);
        }
    }

    /// The button went down at `at` under the title, or moved while held.
    pub fn pointer(&mut self, at: (f32, f32), down: bool, dev: &RenderDevice, text: &TextCache, theme: &Theme) {
        let (x, y) = at;
        if down {
            self.held = Held::Nothing;
            if let Some(p) = &self.player {
                let (play, line, sound) = player::parts(self.controls());
                if play.contains(x, y) || self.stage().contains(x, y) {
                    p.toggle();
                } else if sound.contains(x, y) {
                    p.mute();
                } else if line.contains(x, y) {
                    self.held = Held::Line;
                }
            } else if x > self.size.0 - PAD - BAR && matches!(self.file.body, Body::Pages(_) | Body::Text(_)) {
                self.held = Held::Scrollbar;
            } else if matches!(self.file.body, Body::Pages(_) | Body::Picture(_)) {
                self.held = Held::Sheet { from: at, was: (self.left, self.top) };
            }
        }
        match self.held {
            Held::Scrollbar => self.scroll(Move::Track(y), dev, text, theme),
            Held::Line => {
                let part = player::part_at(player::parts(self.controls()).1, x);
                if let Some(p) = &self.player {
                    p.seek(part);
                }
            }
            Held::Sheet { from, was } => self.go((was.0 - (x - from.0), was.1 - (y - from.1)), dev, text, theme),
            Held::Nothing => {}
        }
        self.tick(dev, text, theme);
    }

    /// How much is on view and how much there is (DIP), and a wheel's notch.
    fn extent(&self) -> (f32, f32, f32) {
        let notch = match self.file.body {
            Body::Text(_) => WHEEL_LINES * LINE_H * self.zoom,
            _ => WHEEL_PAGE,
        };
        (self.view().h, self.whole().1, notch)
    }

    /// Where the content shows, beside its scrollbar.
    fn view(&self) -> RectF {
        let b = self.body_rect();
        if matches!(self.file.body, Body::Pages(_)) { RectF { w: b.w - BAR, ..b } } else { b }
    }

    /// How large everything is, as enlarged now (DIP).
    fn whole(&self) -> (f32, f32) {
        let v = self.view();
        match &self.file.body {
            Body::Picture(px) => {
                let r = fitted(px.size, v, self.scale);
                (r.w * self.zoom, r.h * self.zoom)
            }
            Body::Pages(s) => (v.w * self.zoom, s.height(v.w * self.zoom)),
            Body::Text(_) => (v.w, self.lines.len() as f32 * LINE_H * self.zoom + 2.0 * PAD),
            _ => (v.w, v.h),
        }
    }

    /// The most it can be enlarged; 1 when it can't be.
    fn most(&self) -> f32 {
        match self.file.body {
            Body::Picture(_) => 10.0,
            Body::Pages(_) => 5.0,
            Body::Text(_) => 3.0,
            _ => 1.0,
        }
    }

    fn tell_keys(&self) {
        let (page, all, _) = self.extent();
        keys::set_scrolls(all > page + 0.5);
        keys::set_zooms(self.most() > 1.0);
    }

    /// Enlarges to `zoom`; what is at `at` stays under the pointer.
    fn enlarge(&mut self, zoom: f32, at: (f32, f32), dev: &RenderDevice, text: &TextCache, theme: &Theme) {
        // Back to exactly as it was, not nearly.
        let zoom = if (zoom - 1.0).abs() < 0.02 { 1.0 } else { zoom.clamp(1.0, self.most().max(1.0)) };
        if zoom == self.zoom {
            return;
        }
        let (v, old) = (self.view(), self.whole());
        self.zoom = zoom;
        if matches!(self.file.body, Body::Text(_)) {
            // Other lines fit now: drawing breaks them.
            self.lines.clear();
            self.redraw(dev, text, theme);
        }
        let new = self.whole();
        self.left = kept(self.left, at.0 - v.x, v.w, old.0, new.0);
        self.top = kept(self.top, at.1 - v.y, v.h, old.1, new.1);
        // Held, it would jump back to where it was taken.
        self.held = Held::Nothing;
        self.tell_keys();
        self.redraw(dev, text, theme);
    }

    fn middle(&self) -> (f32, f32) {
        let v = self.view();
        (v.x + v.w / 2.0, v.y + v.h / 2.0)
    }

    /// A step larger or smaller, around the middle.
    pub fn step(&mut self, closer: bool, dev: &RenderDevice, text: &TextCache, theme: &Theme) {
        self.enlarge(self.zoom * if closer { STEP } else { 1.0 / STEP }, self.middle(), dev, text, theme);
    }

    /// Pressed twice: a closer look there, or everything again.
    pub fn twice(&mut self, at: (f32, f32), dev: &RenderDevice, text: &TextCache, theme: &Theme) {
        if matches!(self.file.body, Body::Picture(_) | Body::Pages(_)) {
            self.enlarge(if self.zoom > 1.0 { 1.0 } else { TWICE }, at, dev, text, theme);
        } else {
            self.pointer(at, true, dev, text, theme);
        }
    }

    /// The wheel: a picture gets larger, everything else scrolls, unless
    /// Ctrl is held.
    pub fn wheel(&mut self, turn: Turn, at: (f32, f32), dev: &RenderDevice, text: &TextCache, theme: &Theme) {
        let notches = turn.by as f32 / 120.0;
        if turn.sideways {
            self.go((self.left - notches * WHEEL_PAGE, self.top), dev, text, theme);
        } else if turn.zooms || matches!(self.file.body, Body::Picture(_)) {
            self.enlarge(self.zoom * STEP.powf(notches), at, dev, text, theme);
        } else {
            self.scroll(Move::Wheel(turn.by as i32), dev, text, theme);
        }
    }

    /// Goes to this place from its left and top, no further than its ends.
    fn go(&mut self, to: (f32, f32), dev: &RenderDevice, text: &TextCache, theme: &Theme) {
        let (v, all) = (self.view(), self.whole());
        let to = (to.0.clamp(0.0, (all.0 - v.w).max(0.0)), to.1.clamp(0.0, (all.1 - v.h).max(0.0)));
        if (to.0 - self.left).abs() > 0.1 || (to.1 - self.top).abs() > 0.1 {
            (self.left, self.top) = to;
            self.redraw(dev, text, theme);
        }
    }

    /// Pages on view, or next to it, that have no picture yet or need a
    /// sharper one, and how wide (px). They are given out once; pictures far
    /// from here are let go of.
    pub fn missing(&mut self) -> Vec<(usize, u32)> {
        let v = self.view();
        let s = match &self.file.body {
            Body::Pages(s) => s,
            // Only once it shows more pixels than there are.
            Body::Picture(px) if self.zoom > 1.0 && !self.sharp && self.whole().0 * self.scale > px.size.0 as f32 * 1.05 && content::has_more(&self.file.path, px.size) => {
                self.sharp = true;
                return vec![(0, content::SHARP_PX)];
            }
            _ => return Vec::new(),
        };
        let seen = on_view(&s.places(v.w * self.zoom), self.top, v.h);
        let sharp = s.sharper && v.w * self.zoom * self.scale > pages::PAGE_PX as f32 * 1.05;
        let wide = if sharp { pages::SHARP_PX } else { pages::PAGE_PX };
        // Sharp ones are large: none ahead of time.
        let near = if sharp { seen.clone() } else { seen.start.saturating_sub(1)..(seen.end + 1).min(s.sizes.len()) };
        self.pages.retain(|i, _| near.contains(i));
        let mut new = Vec::new();
        // Those on view first.
        for i in seen.chain(near) {
            let page = self.pages.entry(i).or_insert((0, None));
            if page.0 < wide {
                page.0 = wide;
                new.push((i, wide));
            }
        }
        new
    }

    pub fn add_page(&mut self, i: usize, px: &Pixels, dev: &RenderDevice, text: &TextCache, theme: &Theme) {
        let place = match self.file.body {
            // The same picture, sharper, or a GIF's next frame.
            Body::Picture(_) => &mut self.picture,
            _ => match self.pages.get_mut(&i) {
                Some(p) => &mut p.1,
                // Scrolled past meanwhile.
                None => return,
            },
        };
        if let Ok(bmp) = upload_pbgra(dev, px.size.0, px.size.1, &px.data) {
            *place = Some(bmp);
            self.redraw(dev, text, theme);
        }
    }

    fn redraw(&mut self, dev: &RenderDevice, text: &TextCache, theme: &Theme) {
        if let Err(e) = self.draw(dev, text, theme) {
            log::debug(&format!("preview redraw failed: {e}"));
        }
    }

    pub fn scroll(&mut self, by: Move, dev: &RenderDevice, text: &TextCache, theme: &Theme) {
        let (page, all, notch) = self.extent();
        let top = moved(by, self.top, page, all, notch);
        if (top - self.top).abs() > 0.1 {
            self.top = top;
            self.redraw(dev, text, theme);
        }
    }

    fn draw(&mut self, dev: &RenderDevice, text: &TextCache, theme: &Theme) -> Result<()> {
        let body = self.body_rect();
        let (view, whole, left, zoom, most) = (self.view(), self.whole(), self.left, self.zoom, self.most());
        let line_h = LINE_H * zoom;
        let mono = TextStyle { size: TEXT * zoom, color: theme.text, mono: true, ..TextStyle::default() };
        let (stage, controls, played) = (self.stage(), self.controls(), self.played);
        let top = self.top;
        let PreviewWindow { visual, file, picture, lines: shown, size, scale, pages, .. } = self;
        draw_on(visual.content_surface(), &dev.dwrite, text, theme, *scale, |p| {
            draw_head(p, size.0, file, (most > 1.0).then_some(zoom), theme);
            match (&file.body, &*picture) {
                (Body::Picture(px), Some(bmp)) if zoom == 1.0 => p.image(bmp, fitted(px.size, body, *scale), 10.0),
                (Body::Picture(_), Some(bmp)) => {
                    let from = |at: f32, view: f32, all: f32, off: f32| if all < view { at + (view - all) / 2.0 } else { at - off };
                    p.push_clip(view);
                    p.scaled_image(bmp, RectF { x: from(view.x, view.w, whole.0, left), y: from(view.y, view.h, whole.1, top), w: whole.0, h: whole.1 });
                    p.pop_clip();
                }
                (Body::Media { video, still }, bmp) => {
                    if let (Some(bmp), Some(px)) = (bmp, still) {
                        let r = if *video { stage } else { stage.inset(14.0) };
                        p.image(bmp, fitted(px.size, r, if *video { 0.01 } else { *scale }), 10.0);
                    }
                    player::draw(p, controls, played);
                }
                (Body::Icon(_), Some(bmp)) => p.scaled_image(bmp, RectF { x: body.x + (body.w - ICON) / 2.0, y: body.y + (body.h - ICON) / 2.0, w: ICON, h: ICON }),
                (Body::Text(t), _) => {
                    p.round_rect(body, 10.0, Rgba(theme.text.0, theme.text.1, theme.text.2, 0x0E));
                    let inner = RectF { w: body.w - 2.0 * PAD - BAR, ..body.inset(PAD) };
                    if shown.is_empty() {
                        let one = p.text_width("0000000000", &mono) / 10.0;
                        *shown = lines(t, (inner.w / one.max(1.0)).floor() as usize);
                    }
                    p.push_clip(body);
                    let first = ((top - PAD) / line_h).max(0.0) as usize;
                    for (k, l) in shown.iter().enumerate().skip(first).take((body.h / line_h) as usize + 2) {
                        p.text(l, RectF { y: (inner.y + k as f32 * line_h - top).round(), h: line_h, ..inner }, &mono);
                    }
                    p.pop_clip();
                    draw_bar(p, body, top, shown.len() as f32 * line_h + 2.0 * PAD, theme);
                }
                (Body::Pages(s), _) => {
                    let w = whole.0;
                    let places = s.places(w);
                    p.push_clip(view);
                    for i in on_view(&places, top, body.h) {
                        let r = RectF { x: body.x - left, y: body.y + places[i].0 - top, w, h: places[i].1 };
                        match pages.get(&i) {
                            Some((_, Some(bmp))) => p.scaled_image(bmp, r),
                            _ => p.round_rect(r, 0.0, Rgba(0xFF, 0xFF, 0xFF, 0xE0)),
                        }
                    }
                    p.pop_clip();
                    draw_bar(p, body, top, whole.1, theme);
                }
                _ => {}
            }
        })
    }
}

fn draw_bar(p: &mut Painter, body: RectF, top: f32, all: f32, theme: &Theme) {
    if let Some((y, len)) = thumb(top, body.h, all, body.h) {
        let r = RectF { x: body.x + body.w - 8.0, y: body.y + y, w: 5.0, h: len };
        p.round_rect(r, 2.5, Rgba(theme.text.0, theme.text.1, theme.text.2, 0x70));
    }
}

/// A picture in the middle of `r`, no larger than it is.
fn fitted(px: (u32, u32), r: RectF, scale: f32) -> RectF {
    let own = (px.0.max(1) as f32 / scale, px.1.max(1) as f32 / scale);
    let k = (r.w / own.0).min(r.h / own.1).min(1.0);
    let (w, h) = (own.0 * k, own.1 * k);
    RectF { x: r.x + (r.w - w) / 2.0, y: r.y + (r.h - h) / 2.0, w, h }
}

/// The name and facts, and the buttons; `zoom` when it can be enlarged.
fn draw_head(p: &mut Painter, w: f32, file: &Loaded, zoom: Option<f32>, theme: &Theme) {
    let [farther, closer, open, close] = buttons(w);
    let x = PAD + 6.0;
    let mut room = open.x - x - 8.0;
    if let Some(z) = zoom {
        room = farther.x - x - 8.0;
        if z > 1.0 {
            room -= PERCENT_W;
            let st = TextStyle { size: 12.0, color: theme.subtext, align: Align::Right, ..TextStyle::default() };
            p.text(&format!("{:.0}%", z * 100.0), RectF { x: farther.x - PERCENT_W, w: PERCENT_W - 4.0, ..farther }, &st);
        }
        p.icon(GLYPH_FARTHER, farther, 14.0, if z > 1.0 { theme.text } else { theme.subtext });
        p.icon(GLYPH_CLOSER, closer, 14.0, theme.text);
    }
    p.text(&file.name, RectF { x, y: 8.0, w: room, h: 20.0 }, &TextStyle { size: 14.0, weight: 600, color: theme.text, ..TextStyle::default() });
    p.text(&file.facts, RectF { x, y: 27.0, w: room, h: 16.0 }, &TextStyle { size: 11.5, color: theme.subtext, align: Align::Left, ..TextStyle::default() });
    p.icon(GLYPH_OPEN, open, 14.0, theme.text);
    p.icon(GLYPH_CLOSE, close, 13.0, theme.text);
}

impl Drop for PreviewWindow {
    fn drop(&mut self) {
        self.player = None;
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::content::Pixels;
    use super::*;

    const SCREEN: (f32, f32) = (1536.0, 864.0);

    fn picture(w: u32, h: u32) -> Body {
        Body::Picture(Pixels { size: (w, h), data: Vec::new() })
    }

    #[test]
    fn pictures_keep_their_shape_and_fit_the_screen() {
        let (w, h) = body_size(&picture(4000, 3000), SCREEN, 1.25);
        assert!(w <= SCREEN.0 * SHARE && h + HEAD <= SCREEN.1 * SHARE + 1.0);
        assert!((w / h - 4.0 / 3.0).abs() < 0.01);
        // A small one isn't blown up.
        assert_eq!(body_size(&picture(125, 50), SCREEN, 1.25), (100.0, 40.0));
    }

    #[test]
    fn pages_move_by_wheel_keys_and_scrollbar_but_never_past_their_ends() {
        let go = |by, top| moved(by, top, 500.0, 2000.0, 100.0);
        assert_eq!(go(Move::Wheel(-120), 0.0), 100.0);
        assert_eq!(go(Move::Wheel(-30), 0.0), 25.0, "a touchpad's small turns count");
        assert_eq!(go(Move::Wheel(120), 40.0), 0.0);
        assert_eq!(go(Move::Key(VK_END.0), 0.0), 1500.0);
        assert_eq!(go(Move::Key(VK_HOME.0), 900.0), 0.0);
        assert_eq!(go(Move::Key(VK_PRIOR.0), 900.0), 450.0);
        assert_eq!(go(Move::Track(HEAD), 700.0), 0.0);
        assert_eq!(go(Move::Track(HEAD + 500.0), 0.0), 1500.0);
        assert_eq!(moved(Move::Wheel(-120), 0.0, 500.0, 300.0, 100.0), 0.0, "all on view");
    }

    #[test]
    fn what_is_under_the_pointer_stays_there_when_it_grows() {
        // 300 of a 400 long view, all of it on view: that part, twice as far.
        assert_eq!(kept(0.0, 300.0, 400.0, 400.0, 800.0), 300.0);
        // From there back, it fits again.
        assert_eq!(kept(300.0, 300.0, 400.0, 800.0, 400.0), 0.0);
        // Never past an end, and centred while it is shorter than the view.
        assert_eq!(kept(0.0, 0.0, 400.0, 400.0, 800.0), 0.0);
        assert_eq!(kept(0.0, 200.0, 400.0, 100.0, 1000.0), 300.0, "its middle stays the middle");
    }

    #[test]
    fn the_wheels_turn_and_place_come_back_from_one_number() {
        for t in [Turn { by: -120, zooms: true, sideways: false }, Turn { by: 30, zooms: false, sideways: true }] {
            let at = (-5i16 as u16 as isize) | ((-7i16 as isize) << 16);
            let v = t.packed(at);
            assert_eq!(Turn::from_packed(v), t);
            assert_eq!((v as i16, (v >> 16) as i16), (-5, -7));
        }
    }

    #[test]
    fn a_video_gets_room_for_its_controls_and_keeps_its_shape() {
        let still = Some(Pixels { size: (320, 180), data: Vec::new() });
        let (w, h) = body_size(&Body::Media { video: true, still }, SCREEN, 1.0);
        assert!(w <= VIDEO_W && ((h - player::BAR_H) / w - 0.5625).abs() < 0.01, "{w} {h}");
        let tall = Some(Pixels { size: (180, 320), data: Vec::new() });
        let (_, h) = body_size(&Body::Media { video: true, still: tall }, SCREEN, 1.0);
        assert!(h + HEAD <= SCREEN.1 * SHARE + 1.0);
    }

    #[test]
    fn a_small_picture_sits_in_the_middle() {
        let r = fitted((125, 50), RectF { x: 0.0, y: 0.0, w: 300.0, h: 140.0 }, 1.25);
        assert_eq!(r, RectF { x: 100.0, y: 50.0, w: 100.0, h: 40.0 });
    }

    #[test]
    fn long_lines_go_on_below_and_empty_ones_stay() {
        assert_eq!(lines("0123456789ab\n\nx\ty", 10), ["0123456789", "ab", "", "x    y"]);
    }

    #[test]
    fn the_buttons_are_inside_the_header() {
        let [farther, closer, open, close] = buttons(424.0);
        assert!(farther.x - PERCENT_W > 200.0, "the name has room");
        assert!(farther.x + farther.w <= closer.x && closer.x + closer.w <= open.x);
        assert!(open.x + open.w <= close.x && close.x + close.w <= 424.0);
        assert!(open.y >= 0.0 && open.y + open.h <= HEAD);
    }
}
