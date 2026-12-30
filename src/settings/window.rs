//! The Settings window: a normal app window with Windows 11 acrylic glass,
//! a sidebar of pages with coloured icons, and rows of switches, choices
//! and sliders grouped into glass cards. Every change is
//! written straight into config.toml, which the island already watches, so
//! it applies live.

use std::cell::Cell;
use std::ops::Range;
use std::time::{Duration, Instant};

use windows::Foundation::Numerics::Vector2;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::{CompositionDrawingSurface, CompositionStretch, SpriteVisual};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMSBT_MAINWINDOW, DWMWA_CAPTION_COLOR, DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_TEXT_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE,
    DwmExtendFrameIntoClientArea,
    DwmSetWindowAttribute,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::WinRT::Composition::ICompositorDesktopInterop;
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, KillTimer, SetTimer, WM_TIMER, HWND_NOTOPMOST, HWND_TOPMOST, SWP_NOMOVE, SWP_NOSIZE, CW_USEDEFAULT, CreateWindowExW, DefWindowProcW, DestroyWindow, GWLP_USERDATA, GetClientRect,
    GetSystemMetrics, GetWindowLongPtrW, HICON, IDC_ARROW, IMAGE_ICON, IsIconic, LR_DEFAULTCOLOR, LoadCursorW, LoadIconW, LoadImageW, MINMAXINFO,
    SM_CXSMICON, SM_CYSMICON, RegisterClassExW, SW_RESTORE, SW_SHOWNORMAL,
    SWP_NOACTIVATE, SWP_NOZORDER, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, SetWindowTextW, ShowWindow, WM_ACTIVATE, WM_CAPTURECHANGED,
    WM_CLOSE, WM_DPICHANGED, WM_GETMINMAXINFO, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCDESTROY,
    WM_SIZE, WNDCLASSEXW, WS_EX_NOREDIRECTIONBITMAP, WS_OVERLAPPEDWINDOW,
};
use windows::core::{BOOL, HSTRING, Interface, PCWSTR, Result, w};

use super::apps::{self, AppsHit};
use super::calendars::{self, CalHit, PROVIDERS};
use super::edit::{toml_array, toml_string};
use crate::calendar::feeds::{self, Check};
use super::island_preview;
use super::model::{BEHAVIOUR, CLICK_STYLES, Control, ISLAND_PAGES, Page, Row, cards, chosen_language, languages, pages, reset, slider_toml, slider_value, toggle_panel, with_island, Values};
use super::widgets::{self, INSET, Look, Pointer, R_CARD, R_CONTROL, WHITE, faint, ink, lit};
use crate::config::{self, Config, Rgba, Theme};
use crate::i18n::{tr, trf};
use crate::layout::RectF;
use crate::log;
use crate::render::device::RenderDevice;
use crate::update::Status;
use crate::ui::painter::{Align, Painter, TextCache, TextStyle, draw_on};
use crate::ui::touch;

const CLASS: PCWSTR = w!("TotthodharaSettings");
const START_W: f32 = 880.0;
const START_H: f32 = 760.0;
const MIN_W: f32 = 720.0;
const MIN_H: f32 = 540.0;
/// Room kept free around the window inside the work area (DIP).
const FIT_MARGIN: f32 = 16.0;

/// The window at `w`×`h` px, made smaller to fit `work` with `margin` to
/// spare and centred there, so no part hides behind a taskbar or bar.
pub fn fit_in(work: crate::layout::RectI, w: i32, h: i32, margin: i32) -> crate::layout::RectI {
    let w = w.min(work.width() - 2 * margin).max(1);
    let h = h.min(work.height() - 2 * margin).max(1);
    let left = work.left + (work.width() - w) / 2;
    let top = work.top + (work.height() - h) / 2;
    crate::layout::RectI { left, top, right: left + w, bottom: top + h }
}
const SIDEBAR_W: f32 = 236.0;
const PAD: f32 = 32.0;
/// Where the page's title and the line under it sit.
const TITLE_Y: f32 = 26.0;
const SUBTITLE_Y: f32 = 64.0;
/// Where the page's cards start to show (they scroll under the title).
const TOP: f32 = 104.0;
/// Pages get no wider than this, however wide the window.
const CONTENT_MAX_W: f32 = 1400.0;
/// Between two cards.
const CARD_GAP: f32 = 18.0;
/// Room left under the last card when scrolled to the end.
const BOTTOM_ROOM: f32 = 28.0;
const WHEEL_STEP: f32 = 60.0;
/// The sidebar's pages: where the first is, how far apart, how tall.
const NAV_TOP: f32 = 82.0;
const NAV_STEP: f32 = 36.0;
/// In a lower window they move together, this close at most.
const NAV_STEP_MIN: f32 = 24.0;
const NAV_GAP: f32 = 4.0;
/// From the window's side to a sidebar line.
const NAV_X: f32 = 8.0;
/// How far in a page that belongs to another stands.
const NAV_IN: f32 = 18.0;
/// A sidebar line's icon, and the accent bar of the chosen one.
const NAV_ICON: f32 = 16.0;
const NAV_BAR_W: f32 = 3.0;
const NAV_BAR_H: f32 = 16.0;
/// The least room under the last line.
const NAV_FOOT: f32 = 12.0;
/// The line of the island's pages, under the title.
const FAMILY_H: f32 = 46.0;
/// From one such line to the next, when they don't fit on one.
const FAMILY_STEP: f32 = 40.0;
/// From this height on, the island's preview stays while the page scrolls.
const PIN_FROM_H: f32 = 600.0;
/// Windows' message when the pointer leaves the window.
const WM_MOUSELEAVE: u32 = 0x02A3;
/// Set in a mouse message's wparam while the left button is down.
const MK_LBUTTON: usize = 0x0001;

thread_local! {
    /// The open window, so the tray brings it forward instead of opening a second.
    static OPEN: Cell<isize> = const { Cell::new(0) };
    /// To the island, which follows a slider while it is dragged.
    static ISLAND: std::cell::RefCell<Option<crate::events::EventSender>> = const { std::cell::RefCell::new(None) };
}

/// Where the island listens.
pub fn tell(tx: crate::events::EventSender) {
    ISLAND.with(|i| *i.borrow_mut() = Some(tx));
}

fn try_on(t: Option<(&'static str, f32)>) {
    ISLAND.with(|i| {
        if let Some(tx) = i.borrow().as_ref() {
            tx.send(crate::events::AppEvent::Trial(t));
        }
    });
}

#[derive(Clone, Debug)]
enum Hit {
    Nav(usize),
    Toggle(&'static str, &'static str, bool),
    Choice(&'static str, &'static str, &'static str),
    Language(&'static str),
    /// The language box, where it is (DIP).
    LanguageMenu(RectF),
    GetEverything,
    ClearSearches,
    /// The page back to the defaults, or that undone.
    Reset,
    Slider(usize, RectF),
    Panel(&'static str, bool),
    Theme(String),
    /// The box of the other themes, where it is (DIP).
    MoreThemes(RectF),
    Unmute(String),
    /// Keep the clipboard copies of this app again.
    Unskip(String),
    OpenData,
    OpenConfig,
    LiveChoose,
    LiveClear,
    Project,
    CheckUpdate,
    InstallUpdate,
    LiveFolder,
    LiveFolderClear,
    /// A file of the folder's gallery: it becomes the wallpaper.
    LivePick(String),
    Cal(CalHit),
    Apps(AppsHit),
}

/// Looks again while a calendar link is being checked.
const TIMER_CHECK: usize = 1;
/// Looks again while the apps on this PC are being read.
const TIMER_APPS: usize = 2;
const CHECK_MS: u32 = 250;
/// Redraws a switch while it slides.
const TIMER_SLIDE: usize = 3;
const SLIDE_FRAME_MS: u32 = 15;
/// While the Mouse page shows its click marks playing.
/// While Everything is being got, its row is drawn again.
const TIMER_EVERYTHING: usize = 5;
const TIMER_PREVIEW: usize = 4;
/// Frames of a row's glow.
const TIMER_FLASH: usize = 6;
/// While the gallery's thumbnails come in.
const TIMER_THUMBS: usize = 7;
/// The file preview's numbers, while they are on view.
const TIMER_COST: usize = 8;
const COST_MS: u32 = 1000;
const PREVIEW_FRAME_MS: u32 = 33;
/// A click mark's tile there, and the mark in it (DIP).
const CLICK_TILE_H: f32 = 96.0;
const CLICK_MARK: f32 = 64.0;
/// One mark played slowly, so it can be seen, then a short rest, again and again.
const CLICK_PLAY_MS: f32 = 1100.0;
const CLICK_LOOP_MS: u128 = 1500;

struct Win {
    hwnd: HWND,
    dev: RenderDevice,
    _target: DesktopWindowTarget,
    content: SpriteVisual,
    surface: CompositionDrawingSurface,
    text: TextCache,
    view: View,
    hits: Vec<(RectF, Hit)>,
    /// A finger down: where, its last height, and whether it has dragged.
    finger: Option<((f32, f32), f32, bool)>,
    /// Windows will say when the mouse leaves.
    tracking: bool,
    scale: f32,
    /// The live wallpaper gallery's video under the pointer, playing.
    preview: Option<super::livegallery::Preview>,
}

/// What the window shows, and everything needed to draw it.
struct View {
    /// The app's own icon, beside its name at the top of the sidebar.
    logo: Option<windows::Win32::Graphics::Direct2D::ID2D1Bitmap1>,
    pages: Vec<Page>,
    page: usize,
    cfg: Config,
    scroll: f32,
    /// Slider being dragged: (row index, track, value shown).
    drag: Option<(usize, RectF, f32)>,
    /// Whose steps "Your calendars" shows.
    provider: usize,
    /// What the last Paste link found wrong.
    apps_said: Option<&'static str>,
    /// The mouse, for what lights up under it.
    ptr: Pointer,
    /// The client area in DIPs.
    size: (f32, f32),
    /// The switch flipped last: its table, key, the side it went to, and when.
    flip: Option<(&'static str, &'static str, bool, Instant)>,
    /// A row shown from elsewhere (a right-click on the Clip Bar): it glows
    /// for a moment so it is found.
    flash: Option<(usize, Instant)>,
    /// Search's history was just cleared: the button says so.
    cleared_searches: bool,
    /// What the file preview used, as last drawn.
    cost: Option<crate::preview::cost::Look>,
    /// What undoes the last reset, until something else is changed.
    undo: Values,
}

/// How long a row shown from elsewhere glows.
const FLASH_MS: u128 = 1600;

/// The glow `ms` after it began: up twice, then gone (0 to 1).
fn flash_strength(ms: u128) -> f32 {
    if ms >= FLASH_MS {
        return 0.0;
    }
    let t = ms as f32 / FLASH_MS as f32;
    ((t * 2.0 * std::f32::consts::TAU).cos() * -0.5 + 0.5) * (1.0 - t)
}

/// Opens the Settings window, or brings it forward if it is already open.
pub fn open(dev: &RenderDevice) {
    let open = OPEN.with(|o| o.get());
    if open != 0 {
        let h = HWND(open as *mut _);
        unsafe {
            if IsIconic(h).as_bool() {
                let _ = ShowWindow(h, SW_RESTORE);
            }
            raise(h);
        }
        return;
    }
    if let Err(e) = create(dev) {
        log::debug(&format!("settings window failed: {e}"));
    }
}

/// Opens Settings at page `page`, scrolled to the row named `row` (their
/// English names).
pub fn open_at(dev: &RenderDevice, page: &str, row: &str) {
    open(dev);
    let Some(w) = state(HWND(OPEN.get() as *mut _)) else { return };
    let Some(i) = w.view.pages.iter().position(|p| p.title == page) else { return };
    w.view.page = i;
    w.view.scroll = 0.0;
    let heights = w.view.row_heights();
    let roll = w.view.rolling_preview();
    let p = &w.view.pages[i];
    if let Some(r) = p.rows.iter().position(|r| r.label == row) {
        let (ys, _) = stack(&heights, &cards(&p.rows));
        w.view.scroll = roll + ys[r] - 12.0;
        w.view.flash = Some((r, Instant::now()));
        unsafe {
            SetTimer(Some(w.hwnd), TIMER_FLASH, 30, None);
        }
    }
    w.view.clamp_scroll();
    w.redraw();
}

/// Something it shows has changed elsewhere.
pub fn refresh() {
    if let Some(w) = state(HWND(OPEN.get() as *mut _)) {
        w.redraw();
    }
}

/// The settings themselves mean something else now.
pub fn reread() {
    if let Some(w) = state(HWND(OPEN.get() as *mut _)) {
        w.view.cfg = read_config();
        w.retitle();
        w.redraw();
    }
}

fn create(dev: &RenderDevice) -> Result<()> {
    unsafe {
        let instance = GetModuleHandleW(None)?;
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wndproc),
            hInstance: instance.into(),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            // The app icon (resource 1) on the title bar and taskbar button.
            hIcon: LoadIconW(Some(instance.into()), PCWSTR(1 as _)).unwrap_or_default(),
            hIconSm: LoadImageW(Some(instance.into()), PCWSTR(1 as _), IMAGE_ICON, GetSystemMetrics(SM_CXSMICON), GetSystemMetrics(SM_CYSMICON), LR_DEFAULTCOLOR)
                .map(|h| HICON(h.0))
                .unwrap_or_default(),
            lpszClassName: CLASS,
            ..Default::default()
        };
        RegisterClassExW(&wc);
        let hwnd = CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP,
            CLASS,
            &HSTRING::from(tr("Totthodhara Settings")),
            WS_OVERLAPPEDWINDOW,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            START_W as i32,
            START_H as i32,
            None,
            None,
            Some(instance.into()),
            None,
        )?;
        crate::window::own_taskbar_button(hwnd, "Totthodhara.Settings");
        let scale = GetDpiForWindow(hwnd) as f32 / 96.0;
        let (w, h) = ((START_W * scale) as i32, (START_H * scale) as i32);
        let mut mi = windows::Win32::Graphics::Gdi::MONITORINFO { cbSize: size_of::<windows::Win32::Graphics::Gdi::MONITORINFO>() as u32, ..Default::default() };
        let mon = windows::Win32::Graphics::Gdi::MonitorFromWindow(hwnd, windows::Win32::Graphics::Gdi::MONITOR_DEFAULTTOPRIMARY);
        if windows::Win32::Graphics::Gdi::GetMonitorInfoW(mon, &mut mi).as_bool() {
            let wa = mi.rcWork;
            let work = crate::layout::RectI { left: wa.left, top: wa.top, right: wa.right, bottom: wa.bottom };
            let r = fit_in(work, w, h, (FIT_MARGIN * scale) as i32);
            let _ = SetWindowPos(hwnd, None, r.left, r.top, r.width(), r.height(), SWP_NOZORDER | SWP_NOACTIVATE);
        } else {
            let _ = SetWindowPos(hwnd, None, 0, 0, w, h, SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOMOVE);
        }
        glass(hwnd);
        let win = Win::new(hwnd, dev.clone(), scale)?;
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(Box::new(win)) as isize);
        OPEN.with(|o| o.set(hwnd.0 as isize));
        let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
        raise(hwnd);
        if let Some(w) = state(hwnd) {
            w.layout();
        }
    }
    Ok(())
}

/// Brings the window to the front. Windows may refuse focus to a process
/// the user isn't using, so it is also lifted in the z-order directly.
pub fn raise(h: HWND) {
    unsafe {
        let _ = SetWindowPos(h, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE);
        let _ = SetWindowPos(h, Some(HWND_NOTOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE);
        let _ = SetForegroundWindow(h);
    }
}

/// The title bar and its title: Windows' own, so the Mica behind the window
/// runs up through it as in Windows' Settings.
const CAPTION: u32 = 0xFFFF_FFFF;
const CAPTION_TEXT: u32 = 0xFFFF_FFFF;

/// The window's colour where Windows shows no Mica (transparency off).
const SOLID: Rgba = Rgba(0x20, 0x20, 0x20, 0xFF);
const SOLID_LIGHT: Rgba = Rgba(0xF3, 0xF3, 0xF3, 0xFF);

/// A theme whose words are dark is a light one: the window follows it.
fn is_light_theme(text: Rgba) -> bool {
    (text.0 as u32 * 299 + text.1 as u32 * 587 + text.2 as u32 * 114) / 1000 < 128
}

/// Windows' title bar and Mica, dark or light.
fn dark_frame(hwnd: HWND, dark: bool) {
    unsafe {
        let dark = BOOL(dark as i32);
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, (&dark as *const BOOL).cast(), size_of::<BOOL>() as u32);
    }
}

/// Dark title bar and Windows 11's Mica behind the whole window.
pub fn glass(hwnd: HWND) {
    unsafe {
        let dark = BOOL(1);
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, (&dark as *const BOOL).cast(), size_of::<BOOL>() as u32);
        // Older Windows 11 builds ignore these and keep the dark title bar.
        for (attr, color) in [(DWMWA_CAPTION_COLOR, CAPTION), (DWMWA_TEXT_COLOR, CAPTION_TEXT)] {
            let _ = DwmSetWindowAttribute(hwnd, attr, (&color as *const u32).cast(), size_of::<u32>() as u32);
        }
        let kind = DWMSBT_MAINWINDOW;
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_SYSTEMBACKDROP_TYPE, &kind as *const _ as *const std::ffi::c_void, size_of_val(&kind) as u32);
        let m = MARGINS { cxLeftWidth: -1, cxRightWidth: -1, cyTopHeight: -1, cyBottomHeight: -1 };
        let _ = DwmExtendFrameIntoClientArea(hwnd, &m);
    }
}

fn state(hwnd: HWND) -> Option<&'static mut Win> {
    let p = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut Win;
    // SAFETY: set from Box::into_raw in `create`, cleared in WM_NCDESTROY; only
    // this window's procedure (one UI thread) touches it.
    unsafe { p.as_mut() }
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_NCDESTROY {
        let p = unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) } as *mut Win;
        if !p.is_null() {
            drop(unsafe { Box::from_raw(p) });
        }
        OPEN.with(|o| o.set(0));
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    if msg == WM_GETMINMAXINFO {
        let scale = unsafe { GetDpiForWindow(hwnd) } as f32 / 96.0;
        let info = unsafe { &mut *(lparam.0 as *mut MINMAXINFO) };
        info.ptMinTrackSize.x = (MIN_W * scale) as i32;
        info.ptMinTrackSize.y = (MIN_H * scale) as i32;
        return LRESULT(0);
    }
    match state(hwnd) {
        Some(w) => w.handle(msg, wparam, lparam).unwrap_or_else(|| unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }),
        None => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

impl Win {
    fn new(hwnd: HWND, dev: RenderDevice, scale: f32) -> Result<Win> {
        let c = &dev.compositor;
        let interop: ICompositorDesktopInterop = c.cast()?;
        let target = unsafe { interop.CreateDesktopWindowTarget(hwnd, false)? };
        let root = c.CreateContainerVisual()?;
        root.SetRelativeSizeAdjustment(Vector2 { x: 1.0, y: 1.0 })?;
        target.SetRoot(&root)?;
        let content = c.CreateSpriteVisual()?;
        root.Children()?.InsertAtTop(&content)?;
        let surface = dev.create_surface(1.0, 1.0)?;
        let logo = unsafe {
            let instance = windows::Win32::System::LibraryLoader::GetModuleHandleW(None).ok();
            LoadImageW(instance.map(Into::into), PCWSTR(1 as _), IMAGE_ICON, 64, 64, LR_DEFAULTCOLOR).ok().and_then(|h| crate::render::image::icon_bitmap(&dev, HICON(h.0), 64).ok())
        };
        Ok(Win {
            hwnd,
            dev,
            _target: target,
            content,
            surface,
            text: TextCache::default(),
            view: View { logo, pages: pages(), page: 0, cfg: read_config(), scroll: 0.0, drag: None, provider: 0, apps_said: None, cleared_searches: false, cost: None, undo: Vec::new(), ptr: Pointer::default(), size: (0.0, 0.0), flip: None, flash: None },
            hits: Vec::new(),
            finger: None,
            tracking: false,
            scale,
            preview: None,
        })
    }

    fn handle(&mut self, msg: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
        match msg {
            WM_SIZE => self.layout(),
            WM_DPICHANGED => {
                self.scale = (wparam.0 & 0xFFFF) as f32 / 96.0;
                let r = unsafe { &*(lparam.0 as *const RECT) };
                unsafe {
                    let _ = SetWindowPos(self.hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
                }
                self.layout();
            }
            WM_ACTIVATE => {
                // Pick up edits made in the file or the island meanwhile.
                self.view.cfg = read_config();
                self.redraw();
                return None;
            }
            WM_LBUTTONDOWN => {
                let at = self.dip(lparam);
                // A finger lost on the way never lifted: start afresh.
                self.finger = None;
                self.view.ptr = Pointer { at: Some(at), down: true };
                // A finger may be scrolling: its tap counts when it lifts.
                if touch::from_finger() && !matches!(self.hit_at(at), Some(Hit::Slider(..))) {
                    self.finger = Some((at, at.1, false));
                    unsafe {
                        SetCapture(self.hwnd);
                    }
                    self.redraw();
                } else {
                    self.on_down(at);
                }
            }
            WM_MOUSEMOVE if self.finger.is_some() => {
                let (x, y) = self.dip(lparam);
                if let Some(((sx, sy), last, moved)) = self.finger.as_mut() {
                    *moved = *moved || touch::is_drag(x - *sx, y - *sy);
                    if *moved {
                        // The page follows the finger, and nothing stays pressed.
                        self.view.scroll -= y - *last;
                        *last = y;
                        self.view.ptr = Pointer::default();
                        self.redraw();
                    }
                }
            }
            WM_LBUTTONUP if self.finger.is_some() => {
                // Taken first: letting go of the mouse sends WM_CAPTURECHANGED
                // straight away, and that clears it.
                let finger = self.finger.take();
                unsafe {
                    let _ = ReleaseCapture();
                }
                self.view.ptr = Pointer::default();
                match finger {
                    Some((at, _, false)) => self.on_down(at),
                    _ => self.redraw(),
                }
            }
            // Taken away (Alt+Tab, a dialog): no button-up follows.
            WM_CAPTURECHANGED => {
                self.finger = None;
                if self.view.drag.is_some() {
                    self.on_drag_end();
                }
            }
            WM_MOUSEMOVE if self.view.drag.is_some() => self.on_drag(self.dip(lparam).0),
            WM_LBUTTONUP if self.view.drag.is_some() => self.on_drag_end(),
            WM_MOUSEMOVE => self.on_hover(self.dip(lparam), wparam.0 & MK_LBUTTON != 0),
            WM_LBUTTONUP => {
                if self.view.ptr.down {
                    self.view.ptr.down = false;
                    self.redraw();
                }
            }
            WM_MOUSELEAVE => self.on_leave(),
            // Typed into the Apps page's search box.
            0x0102 if apps::naming().is_some() => {
                if let Some(c) = char::from_u32(wparam.0 as u32) {
                    match apps::name_char(c) {
                        apps::Naming::Done(id, name) => self.save_clock_name(&id, &name),
                        _ => self.redraw(),
                    }
                }
            }
            0x0102 if char::from_u32(wparam.0 as u32).is_some_and(apps::type_char) => self.redraw(),
            WM_MOUSEWHEEL => {
                let delta = ((wparam.0 >> 16) & 0xFFFF) as i16 as f32;
                self.view.scroll -= delta / 120.0 * WHEEL_STEP;
                self.redraw();
            }
            WM_TIMER if wparam.0 == TIMER_THUMBS => {
                if !super::livegallery::waiting() {
                    unsafe {
                        let _ = KillTimer(Some(self.hwnd), TIMER_THUMBS);
                    }
                }
                self.redraw();
            }
            WM_TIMER if wparam.0 == TIMER_COST => {
                let now = crate::preview::cost::look();
                if !self.view.shows_cost() {
                    unsafe {
                        let _ = KillTimer(Some(self.hwnd), TIMER_COST);
                    }
                } else if now != self.view.cost {
                    self.redraw();
                }
            }
            WM_TIMER if wparam.0 == TIMER_EVERYTHING => {
                if crate::search::everything::have() != crate::search::everything::Have::Getting {
                    unsafe {
                        let _ = KillTimer(Some(self.hwnd), TIMER_EVERYTHING);
                    }
                }
                self.redraw();
            }
            WM_TIMER if wparam.0 == TIMER_APPS => {
                if !apps::looking() {
                    unsafe {
                        let _ = KillTimer(Some(self.hwnd), TIMER_APPS);
                    }
                }
                self.redraw();
            }
            WM_TIMER if wparam.0 == TIMER_FLASH => {
                if self.view.flash.is_none_or(|(_, at)| at.elapsed().as_millis() >= FLASH_MS) {
                    self.view.flash = None;
                    unsafe {
                        let _ = KillTimer(Some(self.hwnd), TIMER_FLASH);
                    }
                }
                self.redraw();
            }
            WM_TIMER if wparam.0 == TIMER_SLIDE => {
                let done = self.view.flip.is_none_or(|(.., at)| at.elapsed() >= Duration::from_millis(widgets::SWITCH_MS));
                if done {
                    self.view.flip = None;
                    unsafe {
                        let _ = KillTimer(Some(self.hwnd), TIMER_SLIDE);
                    }
                }
                self.redraw();
            }
            WM_TIMER if wparam.0 == TIMER_PREVIEW => {
                if !self.view.plays() {
                    unsafe {
                        let _ = KillTimer(Some(self.hwnd), TIMER_PREVIEW);
                    }
                }
                self.redraw();
            }
            WM_TIMER if wparam.0 == TIMER_CHECK => {
                if feeds::check() != Check::Checking {
                    unsafe {
                        let _ = KillTimer(Some(self.hwnd), TIMER_CHECK);
                    }
                }
                self.redraw();
            }
            WM_CLOSE => unsafe {
                let _ = DestroyWindow(self.hwnd);
            },
            _ => return None,
        }
        Some(LRESULT(0))
    }

    fn dip(&self, lparam: LPARAM) -> (f32, f32) {
        let x = (lparam.0 & 0xFFFF) as i16 as f32;
        let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
        (x / self.scale, y / self.scale)
    }

    /// The mouse moved: redraws only when it is over something else now.
    fn on_hover(&mut self, at: (f32, f32), down: bool) {
        if touch::from_finger() {
            return;
        }
        self.track_leave();
        let was = (under(&self.hits, self.view.ptr.at), self.view.ptr.down, self.view.about());
        self.view.ptr = Pointer { at: Some(at), down };
        if (under(&self.hits, self.view.ptr.at), down, self.view.about()) != was {
            self.redraw();
        }
        self.follow_preview(at);
    }

    /// Plays the gallery video under the pointer, and only that one.
    fn follow_preview(&mut self, at: (f32, f32)) {
        let over = self.hits.iter().rev().find(|(r, _)| r.contains(at.0, at.1)).and_then(|(r, h)| match h {
            Hit::LivePick(f) if super::livegallery::is_video(f) => Some((*r, f.clone())),
            _ => None,
        });
        match over {
            Some((_, f)) if self.preview.as_ref().is_some_and(|p| p.file == f) => {}
            Some((r, f)) => {
                self.preview = None;
                // The picture part of the tile, without its name below.
                let tile = RectF { h: r.w * 9.0 / 16.0, ..r };
                let started = self.content.Parent().and_then(|parent| super::livegallery::Preview::start(&self.dev, &parent, &f, tile, self.scale));
                match started {
                    Ok(p) => self.preview = Some(p),
                    Err(e) => log::debug(&format!("gallery preview failed: {e}")),
                }
            }
            None => self.preview = None,
        }
    }

    fn on_leave(&mut self) {
        self.tracking = false;
        self.preview = None;
        let was = under(&self.hits, self.view.ptr.at).is_some() || self.view.about().is_some();
        self.view.ptr = Pointer::default();
        if was {
            self.redraw();
        }
    }

    /// Asks Windows for WM_MOUSELEAVE, once each time the mouse comes in.
    fn track_leave(&mut self) {
        if self.tracking {
            return;
        }
        let mut t = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: self.hwnd, dwHoverTime: 0 };
        self.tracking = unsafe { TrackMouseEvent(&mut t).is_ok() };
    }

    /// Matches the drawing surface to the client area and redraws.
    fn layout(&mut self) {
        let mut r = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut r);
        }
        let (pw, ph) = ((r.right - r.left).max(1) as f32, (r.bottom - r.top).max(1) as f32);
        if (pw, ph) != (self.view.size.0 * self.scale, self.view.size.1 * self.scale) || self.view.size.0 == 0.0 {
            if let Err(e) = self.resize(pw, ph) {
                log::debug(&format!("settings resize failed: {e}"));
                return;
            }
            self.view.size = (pw / self.scale, ph / self.scale);
        }
        self.redraw();
    }

    fn resize(&mut self, pw: f32, ph: f32) -> Result<()> {
        self.surface = self.dev.create_surface(pw, ph)?;
        let brush = self.dev.compositor.CreateSurfaceBrushWithSurface(&self.surface)?;
        brush.SetStretch(CompositionStretch::None)?;
        brush.SetHorizontalAlignmentRatio(0.0)?;
        brush.SetVerticalAlignmentRatio(0.0)?;
        self.content.SetBrush(&brush)?;
        self.content.SetSize(Vector2 { x: pw, y: ph })
    }

    /// Slides the switch for `table`.`key` over to `on`.
    fn start_slide(&mut self, table: &'static str, key: &'static str, on: bool) {
        self.view.flip = Some((table, key, on, Instant::now()));
        unsafe {
            SetTimer(Some(self.hwnd), TIMER_SLIDE, SLIDE_FRAME_MS, None);
        }
    }

    fn redraw(&mut self) {
        if self.view.plays() {
            unsafe {
                SetTimer(Some(self.hwnd), TIMER_PREVIEW, PREVIEW_FRAME_MS, None);
            }
        }
        if self.view.shows_cost() {
            self.view.cost = crate::preview::cost::look();
            unsafe {
                SetTimer(Some(self.hwnd), TIMER_COST, COST_MS, None);
            }
        }
        let t = self.view.cfg.active_theme();
        let (accent, light) = (t.accent, is_light_theme(t.text));
        if light != widgets::is_light() {
            widgets::set_light(light);
            dark_frame(self.hwnd, !light);
        }
        let theme = Theme { text: ink(), subtext: faint(0x9E), accent: Rgba(accent.0, accent.1, accent.2, 0xFF), ..Theme::default() };
        let mut hits = Vec::new();
        let surface = self.surface.clone();
        let dwrite = self.dev.dwrite.clone();
        self.view.clamp_scroll();
        // Windows 10 has no Mica: paint the solid colour there.
        let blur = crate::render::transparency_enabled() && crate::support::windows_11();
        let view = &self.view;
        let res = draw_on(&surface, &dwrite, &self.text, &theme, self.scale, |p| view.draw(p, !blur, &mut hits));
        if let Err(e) = res {
            log::debug(&format!("settings draw failed: {e}"));
        }
        self.hits = hits;
        // The preview follows its tile as the page scrolls, and goes with it.
        if let Some(pv) = &self.preview {
            let tile = self.hits.iter().find(|(_, h)| matches!(h, Hit::LivePick(f) if *f == pv.file)).map(|(r, _)| *r);
            match tile {
                Some(r) => {
                    let _ = pv.place(RectF { h: r.w * 9.0 / 16.0, ..r }, self.scale);
                }
                None => self.preview = None,
            }
        }
        if super::livegallery::waiting() {
            unsafe {
                SetTimer(Some(self.hwnd), TIMER_THUMBS, 150, None);
            }
        }
    }

    /// Writes the short name of clock `id`.
    fn save_clock_name(&mut self, id: &str, name: &str) {
        let tags = apps::tags_after(&self.view.cfg.shelf_bar.clock_tags, id, name);
        if tags == self.view.cfg.shelf_bar.clock_tags {
            self.redraw();
        } else {
            self.write("shelf_bar", "clock_tags", &apps::tags_toml(&tags));
        }
    }

    /// Lists drawn by Settings (zones, languages) in its own light or dark.
    fn list_theme(&self) -> crate::config::Theme {
        let mut t = self.view.cfg.active_theme().clone();
        t.text = ink();
        t.subtext = faint(0xA0);
        t.tint = if widgets::is_light() { Rgba(0xF3, 0xF3, 0xF3, 0xE6) } else { Rgba(0x24, 0x24, 0x24, 0xE6) };
        t
    }

    /// Under box `b` (client DIP), in screen pixels, and the work area of
    /// the screen it is on: where a list for the box opens.
    fn below(&self, b: RectF) -> ((i32, i32), crate::layout::RectI) {
        let s = self.scale;
        let mut at = windows::Win32::Foundation::POINT { x: (b.x * s) as i32, y: ((b.y + b.h + 4.0) * s) as i32 };
        let mut mi = windows::Win32::Graphics::Gdi::MONITORINFO { cbSize: size_of::<windows::Win32::Graphics::Gdi::MONITORINFO>() as u32, ..Default::default() };
        let screen = unsafe {
            let _ = windows::Win32::Graphics::Gdi::ClientToScreen(self.hwnd, &mut at);
            let mon = windows::Win32::Graphics::Gdi::MonitorFromWindow(self.hwnd, windows::Win32::Graphics::Gdi::MONITOR_DEFAULTTONEAREST);
            let _ = windows::Win32::Graphics::Gdi::GetMonitorInfoW(mon, &mut mi);
            crate::layout::RectI { left: mi.rcWork.left, top: mi.rcWork.top, right: mi.rcWork.right, bottom: mi.rcWork.bottom }
        };
        ((at.x, at.y), screen)
    }

    /// Every zone Windows knows, as in its own list, with a search line;
    /// the one picked becomes a clock on the Clip Bar.
    fn pick_clock(&mut self, b: RectF) {
        use crate::clipbar::{clocks, finder};
        let zones = clocks::named_zones();
        let mut entries = vec![finder::Entry { label: format!("{} \u{2014} {}", tr(k!("Your time")), tr(k!("This PC's zone"))), words: format!("{} {} local", tr(k!("Your time")), tr(k!("This PC's zone"))) }];
        entries.extend(zones.iter().map(|z| finder::Entry { label: z.display.clone(), words: z.words() }));
        let id_of = |i: usize| if i == 0 { "Local".to_string() } else { zones[i - 1].id.clone() };
        let chosen = self.view.cfg.shelf_bar.clocks.clone();
        let marked: Vec<usize> = (0..entries.len()).filter(|&i| chosen.iter().any(|c| c.eq_ignore_ascii_case(&id_of(i)))).collect();
        // This PC's zone is selected first, as Windows' own list does.
        let here = clocks::local_id();
        let start = zones.iter().position(|z| z.id.eq_ignore_ascii_case(&here)).map_or(0, |i| i + 1);
        let (at, screen) = self.below(b);
        let theme = self.list_theme();
        let words = finder::Words { hint: tr(k!("Type a city, country or +6")), none: tr(k!("No zone has that name.")) };
        let pick = finder::pick(&self.dev, &self.text, &theme, &entries, &marked, start, words, at, b.w.max(380.0), screen, self.scale);
        match pick.map(id_of) {
            Some(id) if !chosen.iter().any(|c| c.eq_ignore_ascii_case(&id)) => {
                let now = apps::clocks_after(&chosen, &id);
                self.write("shelf_bar", "clocks", &crate::settings::edit::toml_array(&now));
            }
            _ => self.redraw(),
        }
    }

    /// The list of languages under their box; the one picked is written.
    fn pick_language(&mut self, b: RectF) {
        let list = languages();
        let chosen = chosen_language(&self.view.cfg.general.language);
        let lines: Vec<_> = list.iter().enumerate().map(|(i, (code, _))| crate::clipbar::menu::item(if *code == chosen { '\u{E73E}' } else { ' ' }, &language_label(code), i + 1)).collect();
        let s = self.scale;
        let ((ax, ay), screen) = self.below(b);
        let theme = self.list_theme();
        let id = crate::clipbar::menu::pick(&self.dev, &self.text, &theme, &lines, (ax, ay), screen, s);
        match list.get(id.wrapping_sub(1)) {
            Some((code, _)) if id > 0 => self.write("general", "language", &toml_string(code)),
            _ => self.redraw(),
        }
    }

    /// The themes that have no card of their own, under their box.
    fn pick_theme(&mut self, b: RectF) {
        let names: Vec<String> = self.view.cfg.theme_names().into_iter().filter(|n| !MAIN_THEMES.contains(n)).map(str::to_string).collect();
        let lines: Vec<_> = names.iter().enumerate().map(|(i, n)| crate::clipbar::menu::item(if *n == self.view.cfg.theme { '\u{E73E}' } else { ' ' }, &theme_name(n), i + 1)).collect();
        let (at, screen) = self.below(b);
        let theme = self.list_theme();
        let id = crate::clipbar::menu::pick(&self.dev, &self.text, &theme, &lines, at, screen, self.scale);
        match names.get(id.wrapping_sub(1)) {
            Some(n) => self.write("", "theme", &toml_string(n)),
            None => self.redraw(),
        }
    }

    /// What is under (`x`, `y`): the topmost hit.
    fn hit_at(&self, (x, y): (f32, f32)) -> Option<Hit> {
        self.hits.iter().rev().find(|(r, _)| x >= r.x && x <= r.x + r.w && y >= r.y && y <= r.y + r.h).map(|(_, h)| h.clone())
    }

    fn on_down(&mut self, (x, y): (f32, f32)) {
        let was_typing = apps::typing();
        apps::set_typing(false);
        // A click anywhere else keeps the clock's new name.
        let hit_now = self.hit_at((x, y));
        if let Some((id, name)) = apps::naming()
            && !matches!(&hit_now, Some(Hit::Apps(AppsHit::ClockName(n))) if *n == id)
        {
            apps::stop_naming();
            self.save_clock_name(&id, &name);
        }
        let Some(hit) = self.hit_at((x, y)) else {
            if was_typing {
                self.redraw();
            }
            return;
        };
        match hit {
            Hit::Nav(i) => {
                self.view.page = i;
                self.view.scroll = 0.0;
                self.view.apps_said = None;
                if self.view.pages[i].rows.iter().any(|r| matches!(r.control, Control::AiAdd)) {
                    // What was installed since is found too.
                    apps::look_again();
                    unsafe {
                        SetTimer(Some(self.hwnd), TIMER_APPS, CHECK_MS, None);
                    }
                }
            }
            Hit::Toggle(t, k, on) => {
                self.start_slide(t, k, on);
                self.write(t, k, &on.to_string());
            }
            Hit::Choice(t, k, v) => self.write(t, k, &toml_string(v)),
            Hit::Panel(name, on) => {
                let list = toggle_panel(&self.view.cfg.panels, name, on);
                if list.is_empty() {
                    // At least one tab stays.
                    self.redraw();
                    return;
                }
                self.start_slide("panels", name, on);
                self.write_all("", &[("panels", &toml_array(&list)), ("panels_version", &config::PANELS_VERSION.to_string())]);
            }
            Hit::Theme(name) => self.write("", "theme", &toml_string(&name)),
            Hit::MoreThemes(b) => self.pick_theme(b),
            Hit::Language(code) => self.write("general", "language", &toml_string(code)),
            Hit::LanguageMenu(b) => self.pick_language(b),
            Hit::ClearSearches => {
                crate::search::recent::Recent::load(crate::config::data_dir().join("search.json")).clear();
                self.view.cleared_searches = true;
                self.redraw();
            }
            Hit::Reset => {
                let undo = std::mem::take(&mut self.view.undo);
                let (new, back) = if undo.is_empty() { reset(&self.view.pages[self.view.page].rows, &self.view.cfg) } else { (undo, Vec::new()) };
                let mut tables: Vec<&str> = new.iter().map(|v| v.0).collect();
                tables.dedup();
                for t in tables {
                    let keys: Vec<(&str, &str)> = new.iter().filter(|v| v.0 == t).map(|v| (v.1, v.2.as_str())).collect();
                    self.write_all(t, &keys);
                }
                self.view.undo = back;
                self.redraw();
            }
            Hit::GetEverything => {
                crate::search::everything::get();
                // Says how it goes until it runs.
                unsafe {
                    SetTimer(Some(self.hwnd), TIMER_EVERYTHING, 1000, None);
                }
            }
            Hit::Unmute(app) => {
                let list: Vec<String> = self.view.cfg.notifications.muted_apps.iter().filter(|a| **a != app).cloned().collect();
                self.write("notifications", "muted_apps", &toml_array(&list));
            }
            Hit::Unskip(app) => {
                let list: Vec<String> = self.view.cfg.clipboard.skip_apps.iter().filter(|a| **a != app).cloned().collect();
                self.write("clipboard", "skip_apps", &toml_array(&list));
            }
            Hit::LiveChoose => {
                if let Some(path) = pick_file(self.hwnd, tr("Videos and pictures"), w!("*.mp4;*.m4v;*.mov;*.avi;*.wmv;*.webm;*.mkv;*.png;*.jpg;*.jpeg;*.bmp;*.gif;*.webp"), tr("Choose a live wallpaper")) {
                    self.write_all("live_wallpaper", &[("file", &toml_string(&path)), ("enabled", "true")]);
                }
            }
            Hit::LiveClear => self.write_all("live_wallpaper", &[("file", "\"\""), ("enabled", "false")]),
            Hit::LiveFolder => {
                if let Some(path) = super::livegallery::pick_folder(self.hwnd, tr("Choose a folder of wallpapers")) {
                    self.write("live_wallpaper", "folder", &toml_string(&path));
                }
            }
            Hit::LiveFolderClear => {
                self.preview = None;
                self.write("live_wallpaper", "folder", "\"\"");
            }
            Hit::LivePick(path) => {
                self.preview = None;
                self.write_all("live_wallpaper", &[("file", &toml_string(&path)), ("enabled", "true")]);
            }
            Hit::OpenData => shell_open(&config::data_dir().to_string_lossy()),
            Hit::OpenConfig => shell_open(&config::config_path().to_string_lossy()),
            Hit::Project => shell_open(crate::update::PAGE),
            Hit::CheckUpdate => crate::update::check_now(),
            Hit::InstallUpdate => crate::update::ask_install(),
            Hit::Slider(i, track) => {
                unsafe {
                    SetCapture(self.hwnd);
                }
                self.view.drag = Some((i, track, 0.0));
                self.on_drag(x);
                return;
            }
            Hit::Cal(h) => self.on_calendar(h),
            Hit::Apps(h) => self.on_apps(h),
        }
        self.redraw();
    }

    fn on_apps(&mut self, h: AppsHit) {
        let cfg = &self.view.cfg;
        let add = |w: &mut Self, new: config::AiApp| match apps::apps_after_adding(&w.view.cfg, new) {
            Some(list) => {
                w.write("ai", "apps", &crate::ai::apps_toml(&list));
                w.view.apps_said = None;
            }
            None => w.view.apps_said = Some(k!("It is in the AI tab already.")),
        };
        match h {
            AppsHit::Browse => {
                if let Some(path) = pick_program(self.hwnd) {
                    match crate::ai::from_paste(&path) {
                        Some(new) => add(self, new),
                        None => self.view.apps_said = Some(k!("That isn't a program Totthodhara can start.")),
                    }
                }
            }
            AppsHit::Remove(i) => {
                let list: Vec<config::AiApp> = cfg.ai.apps.iter().enumerate().filter(|(j, _)| *j != i).map(|(_, a)| a.clone()).collect();
                self.write("ai", "apps", &crate::ai::apps_toml(&list));
            }
            AppsHit::Add(new) => add(self, new),
            AppsHit::Paste => {
                // Only on a press: the clipboard is read once and not kept.
                let text = crate::clipboard::watch::read_text(self.hwnd).unwrap_or_default();
                match crate::ai::from_paste(&text) {
                    Some(new) => add(self, new),
                    None => self.view.apps_said = Some(k!("The clipboard has no link or program path.")),
                }
            }
            AppsHit::Player(id) => self.write("music", "player", &toml_string(&id)),
            AppsHit::Clock(id) => {
                let now = apps::clocks_after(&self.view.cfg.shelf_bar.clocks, &id);
                self.write("shelf_bar", "clocks", &crate::settings::edit::toml_array(&now));
            }
            AppsHit::ClockMenu(b) => self.pick_clock(b),
            AppsHit::ClockName(id) => {
                if apps::naming().is_none() {
                    let now = self.view.cfg.shelf_bar.clock_tags.get(&id).cloned().unwrap_or_else(|| crate::clipbar::clocks::tag_for(&id, false));
                    apps::start_naming(&id, &now);
                }
                self.redraw();
            }
            AppsHit::Search => {
                apps::set_typing(true);
                self.redraw();
            }
        }
    }

    fn on_calendar(&mut self, h: CalHit) {
        match h {
            CalHit::Provider(i) => self.view.provider = i,
            CalHit::Open(i) => shell_open(PROVIDERS[i.min(PROVIDERS.len() - 1)].page),
            CalHit::Paste => {
                // Only on a press: the clipboard is read once and not kept.
                let text = crate::clipboard::watch::read_text(self.hwnd).unwrap_or_default();
                feeds::add(&text);
                unsafe {
                    SetTimer(Some(self.hwnd), TIMER_CHECK, CHECK_MS, None);
                }
            }
            CalHit::Remove(i) => feeds::remove(i),
        }
    }

    fn on_drag(&mut self, x: f32) {
        let Some((i, track, _)) = self.view.drag else { return };
        let Some((table, key, min, max, step)) = self.view.slider_of(i) else { return };
        let v = slider_value((x - track.x) / track.w, min, max, step);
        // The real island follows, before anything is saved.
        if follows(table, key) && self.view.drag.is_some_and(|d| d.2 != v) {
            try_on(Some((key, v)));
        }
        self.view.drag = Some((i, track, v));
        self.redraw();
    }

    fn on_drag_end(&mut self) {
        // Taken before letting go, which runs WM_CAPTURECHANGED at once.
        let drag = self.view.drag.take();
        unsafe {
            let _ = ReleaseCapture();
        }
        // A finger leaves nothing under it to light up.
        self.view.ptr = if touch::from_finger() { Pointer::default() } else { Pointer { down: false, ..self.view.ptr } };
        let Some((i, _, v)) = drag else { return };
        if let Some((t, k, _, _, step)) = self.view.slider_of(i) {
            self.write(t, k, &slider_toml(v, step));
            if follows(t, k) {
                try_on(None);
            }
        }
        self.redraw();
    }

    /// Sets one key in config.toml (the island reloads it by itself).
    fn write(&mut self, table: &str, key: &str, value: &str) {
        self.write_all(table, &[(key, value)]);
    }

    /// The title bar, in the current language.
    fn retitle(&self) {
        unsafe {
            let _ = SetWindowTextW(self.hwnd, &HSTRING::from(tr("Totthodhara Settings")));
        }
    }

    fn write_all(&mut self, table: &str, keys: &[(&str, &str)]) {
        self.view.undo.clear();
        match super::edit::save_keys(table, keys) {
            Ok(c) => {
                // The words change at once; the island follows when it reads the file.
                if crate::i18n::apply(&c.general.language) {
                    self.retitle();
                }
                self.view.cfg = c;
            }
            Err(e) => log::debug(&format!("settings: {e}")),
        }
    }
}

impl View {
    /// The whole window; `backdrop` when Windows paints no glass behind it.
    fn draw(&self, p: &mut Painter, backdrop: bool, hits: &mut Vec<(RectF, Hit)>) {
        let (w, h) = self.size;
        if backdrop {
            p.round_rect(RectF { x: 0.0, y: 0.0, w, h }, 0.0, if widgets::is_light() { SOLID_LIGHT } else { SOLID });
        }
        self.draw_sidebar(p, h, hits);
        self.draw_page(p, RectF { x: SIDEBAR_W, y: 0.0, w: w - SIDEBAR_W, h }, hits);
    }

    fn draw_sidebar(&self, p: &mut Painter, h: f32, hits: &mut Vec<(RectF, Hit)>) {
        draw_brand(p, self.logo.as_ref());
        let here = self.pages[self.page].title;
        let listed: Vec<usize> = (0..self.pages.len()).filter(|&i| self.pages[i].title != BEHAVIOUR).collect();
        let step = nav_step(h, listed.len());
        for (k, &i) in listed.iter().enumerate() {
            let page = &self.pages[i];
            // The island's own pages stand a little in, under it.
            let inside = ISLAND_PAGES[1..].iter().any(|(t, _)| *t == page.title);
            let x = NAV_X + if inside { NAV_IN } else { 0.0 };
            let r = RectF { x, y: NAV_TOP + k as f32 * step, w: SIDEBAR_W - NAV_X - x, h: step - NAV_GAP };
            self.draw_nav(p, r, page, page.title == here || (here == BEHAVIOUR && page.title == ISLAND_PAGES[0].0));
            hits.push((r, Hit::Nav(i)));
        }
    }

    /// One page in the sidebar: its icon in its colour and its name, on a
    /// lighter layer with the accent's bar beside it when chosen.
    fn draw_nav(&self, p: &mut Painter, r: RectF, page: &Page, on: bool) {
        nav_item(p, r, self.ptr.look(r), on, page.colour, page.glyph, tr(page.title));
    }

    /// The page with what the file preview uses is on view.
    fn shows_cost(&self) -> bool {
        self.pages[self.page].rows.iter().any(|r| matches!(r.control, Control::Cost))
    }

    fn row_height(&self, r: &Row) -> f32 {
        row_height(r, self.content_w(), &self.cfg)
    }

    /// How wide the page's cards are.
    fn content_w(&self) -> f32 {
        (self.size.0 - SIDEBAR_W - 2.0 * PAD).min(CONTENT_MAX_W)
    }

    /// How tall each row of the page is. The tabs' switches are tiles side
    /// by side: the first of each line of tiles takes the line's height.
    fn row_heights(&self) -> Vec<f32> {
        let rows = &self.pages[self.page].rows;
        let mut h: Vec<f32> = rows.iter().map(|r| self.row_height(r)).collect();
        // Two on one line: the first has its height.
        for i in (1..rows.len()).filter(|&i| rows[i].beside) {
            h[i - 1] = HALF_H;
            h[i] = 0.0;
        }
        let n = tiles_in_row(self.content_w());
        for g in cards(rows).into_iter().filter(|g| is_tiles(rows, g)) {
            for i in g.clone() {
                let k = i - g.start;
                let last_line = k / n == (g.len() - 1) / n;
                h[i] = if k % n == 0 { TILE_H + if last_line { 0.0 } else { TILE_GAP } } else { 0.0 };
            }
        }
        h
    }

    /// A tab's switch as a tile: its name, and the switch at its right.
    fn draw_tile(&self, p: &mut Painter, r: RectF, row: &Row, hits: &mut Vec<(RectF, Hit)>) {
        let Control::Panel(name) = row.control else { return };
        widgets::card(p, r);
        let look = self.ptr.look(r);
        widgets::card_lit(p, r, look);
        let on = self.cfg.panels.iter().any(|p| p == name);
        let right = r.x + r.w - INSET;
        let cy = r.y + r.h / 2.0;
        widgets::switch_at(p, right, cy, self.slid("panels", name, on), look);
        let label = TextStyle { size: 14.0, color: ink(), ..TextStyle::default() };
        p.text(tr(row.label), RectF { x: r.x + INSET, y: cy - 10.0, w: r.w - 2.0 * INSET - widgets::SWITCH_W - 10.0, h: 20.0 }, &label);
        hits.push((r, Hit::Panel(name, !on)));
    }

    /// Keeps the page's scroll within its content.
    fn clamp_scroll(&mut self) {
        let page = &self.pages[self.page];
        let (_, rows) = stack(&self.row_heights(), &cards(&page.rows));
        let total = self.rolling_preview() + rows;
        let view_h = self.size.1 - self.top();
        self.scroll = self.scroll.clamp(0.0, (total - view_h + BOTTOM_ROOM).max(0.0));
    }

    /// Where each row of the page is, scrolled or not (DIP). Tiles and rows
    /// that share a line get their own part of it.
    fn row_rects(&self) -> Vec<RectF> {
        let rows = &self.pages[self.page].rows;
        let (x, w) = (SIDEBAR_W + PAD, self.content_w());
        let heights = self.row_heights();
        let groups = cards(rows);
        let (ys, _) = stack(&heights, &groups);
        let y0 = self.top() + self.rolling_preview() - self.scroll;
        let mut out: Vec<RectF> = ys.iter().zip(&heights).map(|(y, h)| RectF { x, y: y0 + y, w, h: *h }).collect();
        let n = tiles_in_row(w);
        let tw = (w - (n - 1) as f32 * TILE_GAP) / n as f32;
        for g in groups.into_iter().filter(|g| is_tiles(rows, g)) {
            for i in g.clone() {
                let k = i - g.start;
                out[i] = RectF { x: x + (k % n) as f32 * (tw + TILE_GAP), y: y0 + ys[g.start + k / n * n], w: tw, h: TILE_H };
            }
        }
        let half = (w - TILE_GAP) / 2.0;
        for i in (1..rows.len()).filter(|&i| rows[i].beside) {
            out[i - 1].w = half;
            out[i] = RectF { x: x + half + TILE_GAP, ..out[i - 1] };
        }
        out
    }

    /// Whether the row shares its line with another.
    fn shares(&self, i: usize) -> bool {
        let rows = &self.pages[self.page].rows;
        rows[i].beside || rows.get(i + 1).is_some_and(|r| r.beside)
    }

    /// The setting being dragged or under the pointer: the preview is about it.
    fn focus(&self) -> Option<&'static str> {
        let rows = &self.pages[self.page].rows;
        if let Some((i, ..)) = self.drag {
            return rows.get(i)?.key();
        }
        let (x, y) = self.ptr.at.filter(|at| at.1 >= self.top())?;
        let i = self.row_rects().iter().position(|r| r.contains(x, y))?;
        rows[i].key()
    }

    /// The same, where there is a preview to change.
    fn about(&self) -> Option<&'static str> {
        if self.has_preview() { self.focus() } else { None }
    }

    /// The settings with the slider being dragged where it is now.
    fn shown(&self) -> Config {
        match self.drag.and_then(|(i, _, v)| Some((self.slider_of(i)?.1, v))) {
            Some((key, v)) => with_island(&self.cfg, key, v),
            None => self.cfg.clone(),
        }
    }

    /// Where the cards start to show: under the title, the island's line of
    /// pages, and the preview where it stays put.
    fn top(&self) -> f32 {
        let page = &self.pages[self.page];
        TOP + if in_island(page) { FAMILY_H + (self.family().1.len() - 1) as f32 * FAMILY_STEP } else { 0.0 } + if self.pins_preview() { island_preview::HEIGHT + CARD_GAP } else { 0.0 }
    }

    /// How the island's pages share the lines at the top.
    fn family(&self) -> (f32, Vec<std::ops::Range<usize>>) {
        let words: Vec<f32> = ISLAND_PAGES.iter().map(|(_, l)| widgets::segment_words(tr(l))).collect();
        widgets::segment_lines(&words, self.content_w())
    }

    fn has_preview(&self) -> bool {
        [ISLAND_PAGES[0].0, BEHAVIOUR].contains(&self.pages[self.page].title)
    }

    /// The preview stays in sight while the settings scroll under it, unless
    /// that would leave too little room for them.
    fn pins_preview(&self) -> bool {
        self.has_preview() && self.size.1 >= PIN_FROM_H
    }

    /// The room the preview takes when it scrolls along.
    fn rolling_preview(&self) -> f32 {
        if self.has_preview() && !self.pins_preview() { island_preview::HEIGHT + CARD_GAP } else { 0.0 }
    }

    fn draw_page(&self, p: &mut Painter, area: RectF, hits: &mut Vec<(RectF, Hit)>) {
        let page = &self.pages[self.page];
        let (x, w) = (area.x + PAD, self.content_w());
        draw_head(p, page, x, w);
        let top = self.top();
        let view = RectF { x: area.x, y: top, w: area.w, h: area.h - top };
        if self.pins_preview() {
            island_preview::draw(p, RectF { x, y: top - CARD_GAP - island_preview::HEIGHT, w, h: island_preview::HEIGHT }, &self.shown(), self.focus());
        }
        if self.scroll > 0.0 {
            // A fine line where the cards slide under the title.
            widgets::hairline(p, area.x, top - 1.0, area.w);
        }
        p.push_clip(view);
        if self.rolling_preview() > 0.0 {
            island_preview::draw(p, RectF { x, y: top - self.scroll, w, h: island_preview::HEIGHT }, &self.shown(), self.focus());
        }
        let shows = |r: RectF| r.y + r.h > view.y && r.y < view.y + view.h;
        let rects = self.row_rects();
        for g in cards(&page.rows) {
            let tiles = is_tiles(&page.rows, &g);
            for i in g.clone().filter(|&i| shows(rects[i])) {
                let (r, row) = (rects[i], &page.rows[i]);
                if tiles {
                    self.draw_tile(p, r, row, hits);
                    continue;
                }
                // Each setting on a card of its own, a little apart.
                let last = i == g.end - 1 || (i == g.end - 2 && page.rows[g.end - 1].beside);
                let first = i == g.start || (i == g.start + 1 && row.beside);
                let c = row_card(r, first, last);
                widgets::card(p, c);
                if row.control.flips() {
                    widgets::card_lit(p, c, self.ptr.look(r));
                }
                if self.shares(i) {
                    self.draw_half(p, c, i, row, hits);
                } else {
                    self.draw_row(p, r, i, row, hits);
                }
                if let Some((fi, at)) = self.flash
                    && fi == i
                {
                    let k = flash_strength(at.elapsed().as_millis());
                    let a = p.theme.accent;
                    p.round_rect(c, 8.0, Rgba(a.0, a.1, a.2, (k * 60.0) as u8));
                    p.round_rect_stroke(c, 8.0, 1.5, Rgba(a.0, a.1, a.2, (k * 255.0) as u8));
                }
            }
        }
        p.pop_clip();
        // What is scrolled out of sight, or half under the preview, isn't pressed there.
        hits.retain(|(r, h)| matches!(h, Hit::Nav(_)) || shows(*r));
        for (r, _) in hits.iter_mut().filter(|(r, h)| !matches!(h, Hit::Nav(_) | Hit::Slider(..)) && r.y < view.y) {
            r.h -= view.y - r.y;
            r.y = view.y;
        }
        if in_island(page) {
            let names: Vec<&str> = ISLAND_PAGES.iter().map(|(_, l)| tr(l)).collect();
            let chosen = ISLAND_PAGES.iter().position(|(t, _)| *t == page.title);
            let (room, lines) = self.family();
            for (k, line) in lines.into_iter().enumerate() {
                let at = (x, TOP + 15.0 + k as f32 * FAMILY_STEP);
                let on = chosen.filter(|c| line.contains(c)).map(|c| c - line.start);
                let segs = widgets::segments_with(p, &self.ptr, at, &names[line.clone()], on, room);
                for (r, (title, _)) in segs.into_iter().zip(&ISLAND_PAGES[line]) {
                    if let Some(i) = self.pages.iter().position(|p| p.title == *title) {
                        hits.push((r, Hit::Nav(i)));
                    }
                }
            }
        }
    }

    /// A slider that shares its line: its name and value, the track under them.
    fn draw_half(&self, p: &mut Painter, c: RectF, i: usize, row: &Row, hits: &mut Vec<(RectF, Hit)>) {
        let label = TextStyle { size: 14.0, color: ink(), ..TextStyle::default() };
        let w = c.w - 2.0 * INSET;
        p.text(tr(row.label), RectF { x: c.x + INSET, y: c.y + 9.0, w: w - 58.0, h: 20.0 }, &label);
        let track = RectF { x: c.x + INSET, y: c.y + 33.0, w, h: 20.0 };
        self.draw_track(p, track, RectF { x: c.x + c.w - INSET - 80.0, y: c.y + 10.0, w: 80.0, h: 18.0 }, i, row, hits);
    }

    /// How wide a row's control is, so its words stop short of it.
    fn control_w(&self, p: &Painter, row: &Row) -> f32 {
        match &row.control {
            Control::Toggle { .. } | Control::Panel(_) => {
                let st = TextStyle { size: 14.0, ..TextStyle::default() };
                let words = p.text_width(tr("On"), &st).max(p.text_width(tr("Off"), &st)).ceil();
                widgets::SWITCH_W + widgets::SWITCH_WORDS_GAP + words
            }
            Control::Choice { options, .. } => widgets::segments_width(p, &labels(options)),
            Control::Slider { .. } => SLIDER_W + VALUE_W,
            _ => 0.0,
        }
    }

    /// How far on the switch for `table`.`key` is drawn, from 0 to 1: `on`,
    /// unless it was just flipped there and is still sliding.
    fn slid(&self, table: &str, key: &str, on: bool) -> f32 {
        let settled = if on { 1.0 } else { 0.0 };
        match self.flip {
            Some((t, k, to, at)) if t == table && k == key && to == on => {
                let s = widgets::slide(at.elapsed().as_millis() as u64);
                if on { s } else { 1.0 - s }
            }
            _ => settled,
        }
    }

    fn draw_row(&self, p: &mut Painter, r: RectF, i: usize, row: &Row, hits: &mut Vec<(RectF, Hit)>) {
        // A switch's whole card is pressed to flip it, so the whole card lights up.
        let look = if row.control.flips() { self.ptr.look(r) } else { Look::Idle };
        self.draw_label(p, r, row);
        let cy = r.y + r.h / 2.0;
        let right = r.x + r.w - INSET;
        match &row.control {
            Control::Toggle { table, key, get } => {
                let on = get(&self.cfg);
                widgets::switch_at(p, right, cy, self.slid(table, key, on), look);
                widgets::switch_words(p, right, cy, tr(if on { "On" } else { "Off" }));
                hits.push((r, Hit::Toggle(table, key, !on)));
            }
            Control::Panel(name) => {
                let on = self.cfg.panels.iter().any(|p| p == name);
                widgets::switch_at(p, right, cy, self.slid("panels", name, on), look);
                widgets::switch_words(p, right, cy, tr(if on { "On" } else { "Off" }));
                hits.push((r, Hit::Panel(name, !on)));
            }
            Control::Choice { table, key, options, get } => {
                let names = labels(options);
                let cur = get(&self.cfg);
                let chosen = options.iter().position(|(v, _)| *v == cur);
                let x = right - widgets::segments_width(p, &names);
                let segs = widgets::segments(p, &self.ptr, x, cy, &names, chosen);
                hits.extend(segs.into_iter().zip(options.iter()).map(|(s, (v, _))| (s, Hit::Choice(table, key, v))));
            }
            Control::Slider { .. } => self.draw_slider(p, right, cy, i, row, hits),
            Control::Themes => self.draw_themes(p, r, hits),
            Control::Muted => {
                let hint = tr("None. Use the bell-off button on a notification to mute its app.");
                self.draw_chips(p, r, &self.cfg.notifications.muted_apps, hint, Hit::Unmute, hits);
            }
            Control::Skipped => {
                let hint = tr("None. Use the button on a clipboard item to skip its app.");
                self.draw_chips(p, r, &self.cfg.clipboard.skip_apps, hint, Hit::Unskip, hits);
            }
            Control::DataFolder => draw_data(p, &self.ptr, r, hits),
            Control::Cost => draw_cost(p, r, self.cost.as_ref()),
            Control::LiveFile => draw_live_file(p, &self.ptr, r, &self.cfg.live_wallpaper.file, hits),
            Control::LiveFolder => draw_live_folder(p, &self.ptr, r, &self.cfg.live_wallpaper, hits),
            Control::Updates => draw_updates(p, &self.ptr, r, &crate::update::status(), hits),
            Control::Language => self.draw_language_box(p, right, cy, hits),
            Control::Everything => draw_everything(p, &self.ptr, right, cy, hits),
            Control::ClearSearches => {
                if self.cleared_searches {
                    widgets::switch_words(p, right, cy, tr("Cleared"));
                } else {
                    let st = TextStyle { size: 13.0, ..TextStyle::default() };
                    let w = p.text_width(tr("Clear"), &st).ceil() + 32.0;
                    let b = widgets::button(p, &self.ptr, right - w, cy - 15.0, tr("Clear"));
                    hits.push((b, Hit::ClearSearches));
                }
            }
            Control::Reset => {
                let changed = !reset(&self.pages[self.page].rows, &self.cfg).0.is_empty();
                if self.undo.is_empty() && !changed {
                    widgets::switch_words(p, right, cy, tr("Nothing changed"));
                } else {
                    let words = if self.undo.is_empty() { tr("Reset") } else { tr("Undo") };
                    let b = widgets::button(p, &self.ptr, right - widgets::button_w(p, words), cy - 15.0, words);
                    hits.push((b, Hit::Reset));
                }
            }
            Control::ClickStyles => self.draw_click_styles(p, r, hits),
            Control::Calendars => {
                let mut cal = Vec::new();
                calendars::draw(p, &self.ptr, r, self.provider, &mut cal);
                hits.extend(cal.into_iter().map(|(r, h)| (r, Hit::Cal(h))));
            }
            Control::AiAssistants | Control::AiAdd | Control::Player | Control::Clocks => {
                let mut got = Vec::new();
                match row.control {
                    Control::AiAssistants => apps::draw_assistants(p, &self.ptr, r, &self.cfg, &mut got),
                    Control::AiAdd => apps::draw_add(p, &self.ptr, r, &self.cfg, self.apps_said.map(tr), &mut got),
                    Control::Clocks => apps::draw_clocks(p, &self.ptr, r, &self.cfg, &mut got),
                    _ => apps::draw_player(p, &self.ptr, r, &self.cfg, &mut got),
                }
                hits.extend(got.into_iter().map(|(r, h)| (r, Hit::Apps(h))));
            }
        }
    }

    /// The row's name, and what it does under it; a block's sit at its top.
    fn draw_label(&self, p: &mut Painter, r: RectF, row: &Row) {
        let room = self.control_w(p, row);
        let w = r.w - 2.0 * INSET - if room > 0.0 { room + 16.0 } else { 0.0 };
        let has_desc = !row.desc.is_empty();
        let top = if row.control.is_block() || has_desc { r.y + 12.0 } else { r.y + (r.h - 20.0) / 2.0 };
        let label = TextStyle { size: 14.0, color: ink(), ..TextStyle::default() };
        p.text(tr(row.label), RectF { x: r.x + INSET, y: top, w, h: 20.0 }, &label);
        if has_desc {
            let d = TextStyle { size: 12.0, color: faint(0xA8), ..TextStyle::default() };
            p.text(tr(row.desc), RectF { x: r.x + INSET, y: top + 21.0, w, h: 18.0 }, &d);
        }
    }

    fn draw_slider(&self, p: &mut Painter, right: f32, cy: f32, i: usize, row: &Row, hits: &mut Vec<(RectF, Hit)>) {
        let track = RectF { x: right - SLIDER_W, y: cy - 10.0, w: SLIDER_W, h: 20.0 };
        self.draw_track(p, track, RectF { x: track.x - VALUE_W, y: cy - 9.0, w: VALUE_W - 16.0, h: 18.0 }, i, row, hits);
    }

    /// A slider's track, and its value at `words`.
    fn draw_track(&self, p: &mut Painter, track: RectF, words: RectF, i: usize, row: &Row, hits: &mut Vec<(RectF, Hit)>) {
        let Control::Slider { min, max, step, unit, get, .. } = &row.control else { return };
        let dragged = matches!(self.drag, Some((di, _, _)) if di == i);
        let v = match self.drag {
            Some((di, _, dv)) if di == i => dv,
            _ => get(&self.cfg),
        };
        let hit = RectF { x: track.x - 10.0, y: track.y - 4.0, w: track.w + 20.0, h: 28.0 };
        let look = if dragged { Look::Pressed } else { self.ptr.look(hit) };
        widgets::slider(p, track, (v - min) / (max - min), look);
        let st = TextStyle { size: 12.0, color: faint(0xC8), align: Align::Right, mono: true, ..TextStyle::default() };
        p.text(&format!("{}{unit}", slider_toml(v, *step)), words, &st);
        hits.push((hit, Hit::Slider(i, track)));
    }

    /// Whether the page on view has something moving, so it is drawn again
    /// and again.
    fn plays(&self) -> bool {
        self.pages.get(self.page).is_some_and(|p| p.rows.iter().any(|r| matches!(r.control, Control::ClickStyles)))
    }

    /// Each click mark in a tile, playing; the chosen one ringed.
    fn draw_click_styles(&self, p: &mut Painter, r: RectF, hits: &mut Vec<(RectF, Hit)>) {
        use crate::mouse::canvas::paint_click;
        thread_local!(static SINCE: Instant = Instant::now());
        let ms = SINCE.with(|s| s.elapsed().as_millis()) % CLICK_LOOP_MS;
        let k = ms as f32 / CLICK_PLAY_MS;
        let n = CLICK_STYLES.len() as f32;
        let w = ((r.w - 2.0 * INSET - (n - 1.0) * SWATCH_GAP) / n).min(130.0);
        let (a, colour) = (p.theme.accent, crate::mouse::LEFT_MARK);
        // Drawn at twice the size and shrunk: sharp at any scale.
        let px = (CLICK_MARK * 2.0) as i32;
        let mut pixels = vec![0u32; (px * px) as usize];
        for (i, &(value, name, style)) in CLICK_STYLES.iter().enumerate() {
            let tile = RectF { x: r.x + INSET + i as f32 * (w + SWATCH_GAP), y: r.y + 58.0, w, h: CLICK_TILE_H };
            let look = self.ptr.look(tile);
            let chosen = self.cfg.mouse.click == style;
            p.round_rect(tile, R_CARD, if look == Look::Idle { faint(0x0C) } else { lit(0x18, look) });
            if chosen {
                p.round_rect_stroke(tile, R_CARD, 2.0, a);
            } else {
                p.round_rect_stroke(tile, R_CARD, 1.0, faint(0x18));
            }
            let mark = RectF { x: tile.x + (tile.w - CLICK_MARK) / 2.0, y: tile.y + 4.0, w: CLICK_MARK, h: CLICK_MARK };
            if k < 1.0 {
                paint_click(&mut pixels, px, k, colour, 2.0, style);
                let bytes: Vec<u8> = pixels.iter().flat_map(|v| v.to_le_bytes()).collect();
                if let Some(bmp) = p.bitmap_from(px as u32, px as u32, &bytes) {
                    p.scaled_image(&bmp, mark);
                }
            }
            let st = TextStyle { size: 12.0, weight: if chosen { 600 } else { 400 }, color: ink(), align: Align::Center, ..TextStyle::default() };
            p.text(tr(name), RectF { y: tile.y + tile.h - 26.0, h: 18.0, ..tile }, &st);
            hits.push((tile, Hit::Choice("mouse", "click", value)));
        }
    }

    /// The three most used themes and a box for the rest, side by side.
    fn draw_themes(&self, p: &mut Painter, r: RectF, hits: &mut Vec<(RectF, Hit)>) {
        let n = MAIN_THEMES.len() as f32 + 1.0;
        let w = (r.w - 2.0 * INSET - (n - 1.0) * SWATCH_GAP) / n;
        let place = |i: usize| RectF { x: r.x + INSET + i as f32 * (w + SWATCH_GAP), y: r.y + 60.0, w, h: SWATCH_H };
        for (i, name) in MAIN_THEMES.into_iter().enumerate() {
            let card = place(i);
            self.draw_swatch(p, card, name, name == self.cfg.theme);
            hits.push((card, Hit::Theme(name.to_string())));
        }
        // The rest: the one chosen among them, or an invitation.
        let card = place(MAIN_THEMES.len());
        let other = !MAIN_THEMES.contains(&self.cfg.theme.as_str()) && self.cfg.themes.contains_key(&self.cfg.theme);
        let colour = if other {
            self.draw_swatch(p, card, &self.cfg.theme, true);
            self.cfg.active_theme().text
        } else {
            let look = self.ptr.look(card);
            p.round_rect(card, R_CARD, lit(0x0B, look));
            p.round_rect_stroke(card, R_CARD, 1.0, faint(if look == Look::Idle { 0x18 } else { 0x30 }));
            let st = TextStyle { size: 12.0, weight: 600, color: ink(), ..TextStyle::default() };
            p.text(tr("More themes"), RectF { x: card.x + 12.0, w: card.w - 36.0, ..card }, &st);
            ink()
        };
        p.icon('\u{E70D}', RectF { x: card.x + card.w - 26.0, w: 16.0, ..card }, 10.0, colour);
        hits.push((card, Hit::MoreThemes(card)));
    }

    /// A theme as a small card in its own colours.
    fn draw_swatch(&self, p: &mut Painter, card: RectF, name: &str, chosen: bool) {
        let Some(t) = self.cfg.themes.get(name) else { return };
        let look = self.ptr.look(card);
        let ring = RectF { x: card.x - 3.5, y: card.y - 3.5, w: card.w + 7.0, h: card.h + 7.0 };
        if chosen {
            p.round_rect_stroke(ring, R_CARD + 2.0, 2.0, p.theme.accent);
        } else if look != Look::Idle {
            p.round_rect_stroke(ring, R_CARD + 2.0, 1.5, lit(0x40, look));
        }
        let fill = Rgba(t.tint.0, t.tint.1, t.tint.2, t.tint.3.max(0xD0));
        p.round_rect(card, R_CARD - 1.0, fill);
        p.sheen(card, R_CARD - 1.0, WHITE, 0x14);
        p.round_rect_stroke(card, R_CARD - 1.0, 1.0, faint(0x18));
        p.circle(card.x + 17.0, card.y + card.h / 2.0, 5.0, t.accent);
        let st = TextStyle { size: 12.0, weight: 600, color: t.text, ..TextStyle::default() };
        p.text(&theme_name(name), RectF { x: card.x + 29.0, w: card.w - 33.0, ..card }, &st);
        if look == Look::Pressed {
            p.round_rect(card, R_CARD - 1.0, Rgba(0, 0, 0, 0x30));
        }
    }

    /// The chosen language in a box; a click opens the list.
    fn draw_language_box(&self, p: &mut Painter, right: f32, cy: f32, hits: &mut Vec<(RectF, Hit)>) {
        let b = RectF { x: right - LANG_BOX_W, y: cy - LANG_BOX_H / 2.0, w: LANG_BOX_W, h: LANG_BOX_H };
        let look = self.ptr.look(b);
        p.round_rect(b, R_CONTROL, lit(0x0B, look));
        p.round_rect_stroke(b, R_CONTROL, 1.0, faint(if look == Look::Idle { 0x14 } else { 0x24 }));
        let st = TextStyle { size: 13.0, color: ink(), ..TextStyle::default() };
        p.text(&language_label(chosen_language(&self.cfg.general.language)), RectF { x: b.x + 12.0, w: b.w - 44.0, ..b }, &st);
        p.icon('\u{E70D}', RectF { x: b.x + b.w - 32.0, w: 22.0, ..b }, 11.0, faint(0xB4));
        hits.push((b, Hit::LanguageMenu(b)));
    }

    /// A list of apps as chips, each with × to take it off; `hint` when empty.
    fn draw_chips(&self, p: &mut Painter, r: RectF, list: &[String], hint: &str, off: fn(String) -> Hit, hits: &mut Vec<(RectF, Hit)>) {
        let y = r.y + 58.0;
        if list.is_empty() {
            let st = TextStyle { size: 12.0, color: faint(0x80), ..TextStyle::default() };
            p.text(hint, RectF { x: r.x + INSET, y, w: r.w - 2.0 * INSET, h: 20.0 }, &st);
            return;
        }
        let st = TextStyle { size: 12.0, color: ink(), ..TextStyle::default() };
        let mut x = r.x + INSET;
        for app in list {
            let w = p.text_width(app, &st).ceil() + 40.0;
            let chip = RectF { x, y, w, h: 28.0 };
            p.round_rect(chip, R_CONTROL, faint(0x14));
            p.round_rect_stroke(chip, R_CONTROL, 1.0, faint(0x14));
            p.text(app, RectF { x: chip.x + 12.0, w: chip.w - 34.0, ..chip }, &st);
            let x_btn = RectF { x: chip.x + chip.w - 26.0, w: 24.0, ..chip };
            widgets::cross(p, &self.ptr, x_btn, 9.0);
            hits.push((x_btn, off(app.clone())));
            x += w + 8.0;
        }
    }

    fn slider_of(&self, i: usize) -> Option<(&'static str, &'static str, f32, f32, f32)> {
        match self.pages[self.page].rows.get(i)?.control {
            Control::Slider { table, key, min, max, step, .. } => Some((table, key, min, max, step)),
            _ => None,
        }
    }
}

/// How far apart the sidebar's lines are, so that all pages show
/// without scrolling.
fn nav_step(h: f32, pages: usize) -> f32 {
    ((h - NAV_FOOT + NAV_GAP - NAV_TOP) / pages.max(1) as f32).clamp(NAV_STEP_MIN, NAV_STEP)
}

/// A sidebar line, as Windows' navigation draws it: lit under the pointer;
/// when chosen, on a lighter layer with a short accent bar at its start.
fn nav_item(p: &mut Painter, r: RectF, look: Look, on: bool, colour: Rgba, glyph: char, name: &str) {
    let fill = match (on, look) {
        (true, Look::Pressed) | (false, Look::Hover) => 0x0A,
        (true, _) => 0x0F,
        (false, Look::Pressed) => 0x06,
        (false, Look::Idle) => 0x00,
    };
    if fill > 0 {
        p.round_rect(r, R_CONTROL, faint(fill));
    }
    if on {
        let bar = RectF { x: r.x, y: r.y + (r.h - NAV_BAR_H) / 2.0, w: NAV_BAR_W, h: NAV_BAR_H };
        p.round_rect(bar, NAV_BAR_W / 2.0, p.theme.accent);
    }
    // In the ink of the words: white on dark, black on light.
    let _ = colour;
    p.icon(glyph, RectF { x: r.x + 14.0, w: NAV_ICON, ..r }, NAV_ICON, ink());
    let st = TextStyle { size: 14.0, color: ink(), ..TextStyle::default() };
    p.text(name, RectF { x: r.x + 44.0, w: r.w - 50.0, ..r }, &st);
}

/// The app's name over "Settings", beside its icon.
fn draw_brand(p: &mut Painter, logo: Option<&windows::Win32::Graphics::Direct2D::ID2D1Bitmap1>) {
    match logo {
        Some(bmp) => p.image(bmp, RectF { x: 18.0, y: 22.0, w: 30.0, h: 30.0 }, 0.0),
        None => {
            let accent = p.theme.accent;
            p.round_rect(RectF { x: 20.0, y: 32.0, w: 26.0, h: 10.0 }, 5.0, Rgba(0, 0, 0, 0xFF));
            p.circle(41.0, 37.0, 2.0, accent);
        }
    }
    let title = TextStyle { size: 14.0, weight: 600, color: ink(), ..TextStyle::default() };
    p.text("Totthodhara", RectF { x: 56.0, y: 22.0, w: 160.0, h: 20.0 }, &title);
    let sub = TextStyle { size: 12.0, color: faint(0xA8), ..TextStyle::default() };
    p.text(tr("Settings"), RectF { x: 56.0, y: 41.0, w: 160.0, h: 16.0 }, &sub);
}

/// Whether the real island shows this slider's value while it is dragged.
fn follows(table: &str, key: &str) -> bool {
    table == "island" && !key.ends_with("_ms")
}

/// Whether the page is one of the island's.
fn in_island(page: &Page) -> bool {
    ISLAND_PAGES.iter().any(|(t, _)| *t == page.title)
}

fn draw_head(p: &mut Painter, page: &Page, x: f32, w: f32) {
    let title = TextStyle { size: 28.0, weight: 600, color: ink(), ..TextStyle::default() };
    // The island's pages keep its name: the line under it says which is on view.
    let name = if in_island(page) { ISLAND_PAGES[0].0 } else { page.title };
    p.text(tr(name), RectF { x, y: TITLE_Y, w, h: 38.0 }, &title);
    let sub = TextStyle { size: 13.0, color: faint(0xA8), ..TextStyle::default() };
    p.text(tr(page.subtitle), RectF { x, y: SUBTITLE_Y, w, h: 20.0 }, &sub);
}

/// Between two settings' cards in a group.
const ROW_GAP: f32 = 4.0;

/// A row's card: its rect, a little in from the next row on each side it has one.
/// The tabs' tiles: how tall, the room between them, and the least width.
const TILE_H: f32 = 50.0;
const TILE_GAP: f32 = 8.0;
const TILE_MIN_W: f32 = 210.0;

/// Two or three tiles side by side, as the page's width allows.
fn tiles_in_row(w: f32) -> usize {
    (((w + TILE_GAP) / (TILE_MIN_W + TILE_GAP)) as usize).clamp(2, 3)
}

/// The card of tabs switched on and off: shown as tiles.
fn is_tiles(rows: &[Row], g: &Range<usize>) -> bool {
    g.clone().all(|i| matches!(rows[i].control, Control::Panel(_)))
}

fn row_card(r: RectF, first: bool, last: bool) -> RectF {
    let top = if first { 0.0 } else { ROW_GAP / 2.0 };
    let bottom = if last { 0.0 } else { ROW_GAP / 2.0 };
    RectF { y: r.y + top, h: r.h - top - bottom, ..r }
}

/// A row: without a description, and with one.
const ROW_H: f32 = 50.0;
const ROW_DESC_H: f32 = 64.0;

/// A slider's track, and the room for its value to its left.
const SLIDER_W: f32 = 220.0;
const VALUE_W: f32 = 80.0;

/// Two sliders on one line: how tall.
const HALF_H: f32 = 66.0;

/// The themes with a card of their own; the rest are in the box beside them.
const MAIN_THEMES: [&str; 3] = ["black", "light", "glass"];
const SWATCH_GAP: f32 = 14.0;
const SWATCH_H: f32 = 44.0;

/// The language box.
const LANG_BOX_W: f32 = 240.0;
const LANG_BOX_H: f32 = 32.0;

/// A language's name; "Same as Windows" says which one that is.
fn language_label(code: &str) -> String {
    languages().into_iter().find(|(c, _)| *c == code).map_or_else(String::new, |(c, name)| {
        if c == crate::i18n::SYSTEM { format!("{} ({})", tr(name), crate::i18n::windows_lang().native_name()) } else { name.to_string() }
    })
}

fn row_height(r: &Row, w: f32, cfg: &Config) -> f32 {
    match r.control {
        Control::Themes => 60.0 + SWATCH_H + 18.0,
        Control::AiAssistants => apps::assistants_height(cfg, w),
        Control::AiAdd => apps::add_height(cfg, w),
        Control::Player => apps::player_height(cfg, w),
        Control::Clocks => apps::clocks_height(cfg, w),
        Control::Muted | Control::Skipped => 100.0,
        Control::DataFolder => 150.0,
        Control::Cost => 156.0,
        Control::LiveFile => 124.0,
        Control::LiveFolder => {
            let n = super::livegallery::files(&cfg.live_wallpaper.folder).len();
            124.0 + super::livegallery::height(n, w - 2.0 * INSET)
        }
        Control::Updates => 112.0,
        Control::Calendars => calendars::height(feeds::feeds().len()),
        Control::ClickStyles => 58.0 + CLICK_TILE_H + 14.0,
        _ if r.desc.is_empty() => ROW_H,
        _ => ROW_DESC_H,
    }
}

/// The words of a choice's options, in the current language.
fn labels(options: &[(&'static str, &'static str)]) -> Vec<&'static str> {
    options.iter().map(|(_, l)| tr(l)).collect()
}

/// With Windows' transparency off there is no acrylic: paint a deep
/// background with soft colour glows so the frosted cards still read as glass.
pub fn aurora(p: &mut Painter, w: f32, h: f32) {
    p.round_rect(RectF { x: 0.0, y: 0.0, w, h }, 0.0, Rgba(0x0E, 0x0E, 0x14, 0xFF));
    let a = p.theme.accent;
    for (cx, cy, r, c) in [
        (w * 0.85, h * 0.10, h * 0.70, Rgba(a.0, a.1, a.2, 0x40)),
        (w * 0.30, h * 1.00, h * 0.80, Rgba(0x8A, 0x3F, 0xFC, 0x55)),
        (w * 0.02, h * 0.15, h * 0.45, Rgba(0xFF, 0x3D, 0x9A, 0x38)),
    ] {
        p.glow(cx, cy, r, c);
    }
}

/// When it was counted, and memory, processor and graphics side by side.
fn draw_cost(p: &mut Painter, r: RectF, look: Option<&crate::preview::cost::Look>) {
    use crate::preview::cost::percent;
    let (x, w) = (r.x + INSET, r.w - 2.0 * INSET);
    let small = TextStyle { size: 12.0, color: faint(0x9E), ..TextStyle::default() };
    let Some(l) = look else {
        p.text(tr("Nothing yet: press Space on a file"), RectF { x, y: r.y + 74.0, w, h: 20.0 }, &small);
        return;
    };
    let size = crate::preview::content::size_text(l.memory);
    let third = (w - 2.0 * TILE_GAP) / 3.0;
    for (k, (name, value)) in [(tr("Memory, at most"), size), (tr("Processor"), percent(l.cpu)), (tr("Graphics"), percent(l.gpu))].into_iter().enumerate() {
        let c = RectF { x: x + k as f32 * (third + TILE_GAP), y: r.y + 58.0, w: third, h: 58.0 };
        p.round_rect(c, R_CONTROL, faint(0x0C));
        let inner = RectF { x: c.x + 12.0, w: c.w - 24.0, ..c };
        p.text(&value, RectF { y: c.y + 8.0, h: 24.0, ..inner }, &TextStyle { size: 18.0, weight: 600, color: ink(), ..TextStyle::default() });
        p.text(name, RectF { y: c.y + 33.0, h: 17.0, ..inner }, &small);
    }
    let mut when = if l.open { trf("Open now for {} s", &[&l.secs]) } else { trf("The last look, {} s", &[&l.secs]) };
    if l.browser > 0 {
        when = format!("{when}  ·  {}", trf("Edge drew the page with {} and is gone again", &[&crate::preview::content::size_text(l.browser)]));
    }
    p.text(&when, RectF { x, y: r.y + 124.0, w, h: 18.0 }, &small);
}

fn draw_data(p: &mut Painter, ptr: &Pointer, r: RectF, hits: &mut Vec<(RectF, Hit)>) {
    let mono = TextStyle { size: 12.0, color: faint(0xD8), mono: true, ..TextStyle::default() };
    let dir = config::data_dir();
    p.text(&dir.to_string_lossy(), RectF { x: r.x + INSET, y: r.y + 58.0, w: r.w - 2.0 * INSET, h: 18.0 }, &mono);
    draw_buttons(p, ptr, r.x + INSET, r.y + 86.0, [(tr("Open data folder"), Hit::OpenData), (tr("Open config file"), Hit::OpenConfig)], hits);
    let ident = if crate::notifications::listener::has_package_identity() { tr("Notifications: set up") } else { tr("Notifications: not set up yet: see the Notifications tab") };
    let st = TextStyle { size: 11.5, color: faint(0x88), ..TextStyle::default() };
    p.text(ident, RectF { x: r.x + INSET, y: r.y + 124.0, w: r.w - 2.0 * INSET, h: 18.0 }, &st);
}

fn draw_live_file(p: &mut Painter, ptr: &Pointer, r: RectF, file: &str, hits: &mut Vec<(RectF, Hit)>) {
    let mono = TextStyle { size: 12.0, color: faint(0xD8), mono: true, ..TextStyle::default() };
    let name = if file.is_empty() { tr("None chosen") } else { file };
    p.text(name, RectF { x: r.x + INSET, y: r.y + 58.0, w: r.w - 2.0 * INSET, h: 18.0 }, &mono);
    if file.is_empty() {
        draw_buttons(p, ptr, r.x + INSET, r.y + 84.0, [(tr("Choose…"), Hit::LiveChoose)], hits);
    } else {
        draw_buttons(p, ptr, r.x + INSET, r.y + 84.0, [(tr("Choose…"), Hit::LiveChoose), (tr("Take it away"), Hit::LiveClear)], hits);
    }
}

/// The folder, its buttons, and its files as tiles.
fn draw_live_folder(p: &mut Painter, ptr: &Pointer, r: RectF, cfg: &crate::config::LiveWallCfg, hits: &mut Vec<(RectF, Hit)>) {
    let mono = TextStyle { size: 12.0, color: faint(0xD8), mono: true, ..TextStyle::default() };
    let folder = cfg.folder.as_str();
    let name = if folder.is_empty() { tr("None chosen") } else { folder };
    p.text(name, RectF { x: r.x + INSET, y: r.y + 58.0, w: r.w - 2.0 * INSET, h: 18.0 }, &mono);
    if folder.is_empty() {
        draw_buttons(p, ptr, r.x + INSET, r.y + 84.0, [(tr("Choose a folder…"), Hit::LiveFolder)], hits);
        return;
    }
    draw_buttons(p, ptr, r.x + INSET, r.y + 84.0, [(tr("Choose a folder…"), Hit::LiveFolder), (tr("Take it away"), Hit::LiveFolderClear)], hits);
    let files = super::livegallery::files(folder);
    let mut tiles = Vec::new();
    super::livegallery::draw(p, &files, &cfg.file, r.x + INSET, r.y + 124.0, r.w - 2.0 * INSET, &mut tiles);
    hits.extend(tiles.into_iter().map(|(t, f)| (t, Hit::LivePick(f))));
}

fn draw_buttons<const N: usize>(p: &mut Painter, ptr: &Pointer, mut x: f32, y: f32, all: [(&str, Hit); N], hits: &mut Vec<(RectF, Hit)>) {
    for (label, hit) in all {
        let b = widgets::button(p, ptr, x, y, label);
        hits.push((b, hit));
        x += b.w + 10.0;
    }
}

/// Where things stand (if there is anything to say), and what the button is for.
fn update_words(s: &Status) -> (Option<String>, &'static str, Hit) {
    let check = |words: &str| ((!words.is_empty()).then(|| words.to_string()), tr("Check for updates"), Hit::CheckUpdate);
    match s {
        Status::Unknown if crate::update::OFF => check(tr("Updates are off: this copy is built on this PC")),
        Status::Unknown if crate::store::STORE => check(tr("Updates come from the Microsoft Store")),
        Status::Unknown => check(""),
        Status::Looking => check(tr("Looking…")),
        Status::Latest => check(tr("This is the newest")),
        Status::Trouble => check(tr("GitHub couldn't be asked")),
        Status::Ready(o) => (Some(trf("{} is ready", &[&o.version])), tr("Install and restart"), Hit::InstallUpdate),
    }
}

fn draw_updates(p: &mut Painter, ptr: &Pointer, r: RectF, status: &Status, hits: &mut Vec<(RectF, Hit)>) {
    let (words, label, hit) = update_words(status);
    let st = TextStyle { size: 12.0, color: faint(0xD8), ..TextStyle::default() };
    let version = trf("Version {}", &[&env!("CARGO_PKG_VERSION")]);
    let version = format!("{version} · {}", trf("by {}", &[&crate::update::MAKER]));
    let line = match words {
        Some(w) => format!("{version} · {w}"),
        None => version,
    };
    p.text(&line, RectF { x: r.x + INSET, y: r.y + 40.0, w: r.w - 2.0 * INSET, h: 18.0 }, &st);
    draw_buttons(p, ptr, r.x + INSET, r.y + 68.0, [(label, hit), (tr("Project page"), Hit::Project)], hits);
}

/// What a theme card says: the built-in ones in the current language,
/// one of the user's own as it is named.
fn theme_name(name: &str) -> String {
    let builtin = match name {
        config::WALLPAPER_THEME => k!("Wallpaper"),
        "glass" => k!("Glass"),
        "mono" => k!("Mono"),
        "black" => k!("Dark"),
        "graphite" => k!("Graphite"),
        "light" => k!("Light"),
        "ocean" => k!("Ocean"),
        "forest" => k!("Forest"),
        "sunset" => k!("Sunset"),
        "rose" => k!("Rose"),
        "violet" => k!("Violet"),
        _ => return capitalise(name),
    };
    tr(builtin).to_string()
}

fn capitalise(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

fn read_config() -> Config {
    let text = std::fs::read_to_string(config::config_path()).unwrap_or_default();
    config::parse(&text).unwrap_or_default()
}

/// Windows' Open dialog for a program or shortcut; its path, or None.
fn pick_program(owner: HWND) -> Option<String> {
    pick_file(owner, tr("Programs"), w!("*.exe;*.lnk"), tr("Add an app"))
}

fn pick_file(owner: HWND, kind: &str, spec: windows::core::PCWSTR, title: &str) -> Option<String> {
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
    use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
    use windows::Win32::UI::Shell::{FileOpenDialog, IFileOpenDialog, SIGDN_FILESYSPATH};
    unsafe {
        let dlg: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let name = HSTRING::from(kind);
        let spec = [COMDLG_FILTERSPEC { pszName: windows::core::PCWSTR(name.as_ptr()), pszSpec: spec }];
        let _ = dlg.SetFileTypes(&spec);
        let _ = dlg.SetTitle(&HSTRING::from(title));
        dlg.Show(Some(owner)).ok()?;
        let item = dlg.GetResult().ok()?;
        let p = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let s = p.to_string().ok();
        windows::Win32::System::Com::CoTaskMemFree(Some(p.0 as *const _));
        s
    }
}

/// Opens a folder or web page. On a thread of its own with COM set up for
/// the shell: on the window's thread, a web link silently did nothing.
/// Everything's state, with a button when it isn't running.
fn draw_everything(p: &mut Painter, ptr: &Pointer, right: f32, cy: f32, hits: &mut Vec<(RectF, Hit)>) {
    use crate::search::everything::Have;
    let label = match crate::search::everything::have() {
        Have::Running => return widgets::switch_words(p, right, cy, tr("Running")),
        Have::Getting => return widgets::switch_words(p, right, cy, tr("Getting Everything…")),
        Have::Installed => tr("Start"),
        Have::Missing => tr("Install"),
    };
    let st = TextStyle { size: 13.0, ..TextStyle::default() };
    let w = p.text_width(label, &st).ceil() + 32.0;
    let b = widgets::button(p, ptr, right - w, cy - 15.0, label);
    hits.push((b, Hit::GetEverything));
}

fn shell_open(path: &str) {
    let path = path.to_string();
    std::thread::spawn(move || unsafe {
        let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
        let done = ShellExecuteW(None, w!("open"), &HSTRING::from(path.as_str()), None, None, SW_SHOWNORMAL);
        // Anything above 32 is success.
        if done.0 as isize <= 32 {
            crate::log::debug(&format!("settings: couldn't open a link ({})", done.0 as isize));
        }
    });
}

/// Where each row starts below the top of the page's content, and how tall
/// it all is: the rows of a card touch, and cards stand `CARD_GAP` apart.
fn stack(heights: &[f32], cards: &[Range<usize>]) -> (Vec<f32>, f32) {
    let mut ys = vec![0.0; heights.len()];
    let mut y = 0.0;
    for (k, card) in cards.iter().enumerate() {
        if k > 0 {
            y += CARD_GAP;
        }
        for i in card.clone() {
            ys[i] = y;
            y += heights[i];
        }
    }
    (ys, y)
}

/// The place of the topmost thing under the pointer, if any.
fn under(hits: &[(RectF, Hit)], at: Option<(f32, f32)>) -> Option<RectF> {
    let (x, y) = at?;
    hits.iter().rev().map(|(r, _)| *r).find(|r| x >= r.x && x <= r.x + r.w && y >= r.y && y <= r.y + r.h)
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_big_window_shrinks_to_fit_above_the_bars() {
        let work = crate::layout::RectI { left: 0, top: 0, right: 1366, bottom: 664 };
        let r = super::fit_in(work, 880, 600, 16);
        assert_eq!((r.width(), r.height(), r.top, r.bottom), (880, 600, 32, 632));
        let r = super::fit_in(crate::layout::RectI { bottom: 500, ..work }, 880, 600, 16);
        assert_eq!((r.top, r.bottom), (16, 484));
    }

    use super::*;

    /// The window at its first size, less the title bar.
    const W: f32 = START_W;
    const H: f32 = START_H - 32.0;

    fn view(title: &str, ptr: Pointer) -> View {
        let pages = pages();
        let page = pages.iter().position(|p| p.title == title).expect("page");
        let mut v = View { logo: None, pages, page, cfg: Config::default(), scroll: 0.0, drag: None, provider: 0, apps_said: None, cleared_searches: false, cost: None, undo: Vec::new(), ptr, size: (W, H), flip: None, flash: None };
        v.clamp_scroll();
        v
    }

    fn drawn(name: &str, v: &View) -> Vec<(RectF, Hit)> {
        let mut hits = Vec::new();
        crate::ui::painter::shot::take(name, W as u32, H as u32, |p| v.draw(p, true, &mut hits));
        hits
    }

    #[test]
    fn every_page_is_listed_without_scrolling_even_in_the_lowest_window() {
        let n = pages().iter().filter(|p| p.title != BEHAVIOUR).count();
        assert_eq!(nav_step(H, n), NAV_STEP, "at their ease in the first size");
        let low = MIN_H - 32.0;
        assert!(NAV_TOP + n as f32 * nav_step(low, n) <= low);
    }

    #[test]
    fn every_page_draws_inside_the_window() {
        for page in pages() {
            let hits = drawn("settings-any", &view(page.title, Pointer::default()));
            assert!(hits.iter().any(|(_, h)| !matches!(h, Hit::Nav(_))), "{}", page.title);
            for (r, h) in &hits {
                assert!(r.x >= 0.0 && r.x + r.w <= W && r.y + r.h > 0.0, "{}: {h:?} at {r:?}", page.title);
            }
        }
    }

    #[test]
    fn sizes_share_a_line_and_the_preview_follows_the_drag() {
        let mut v = view("Island", Pointer::default());
        let at = |key| v.pages[v.page].rows.iter().position(|r| r.key() == Some(key)).expect("row");
        let (w, h) = (at("collapsed_w"), at("collapsed_h"));
        let rects = v.row_rects();
        assert_eq!(rects[w].y, rects[h].y);
        assert!(rects[w].x + rects[w].w < rects[h].x);
        v.ptr.at = Some((rects[h].x + 20.0, rects[h].y + 10.0));
        assert_eq!(v.focus(), Some("collapsed_h"), "under the pointer");
        v.drag = Some((w, RectF::default(), 300.0));
        assert_eq!((v.focus(), v.shown().island.collapsed_w), (Some("collapsed_w"), 300.0));
    }

    #[test]
    fn the_islands_pages_open_from_one_line_at_its_top() {
        let v = view("Island", Pointer::default());
        let hits = drawn("settings-any", &v);
        for (title, _) in ISLAND_PAGES {
            let i = v.pages.iter().position(|p| p.title == title).unwrap();
            assert!(hits.iter().any(|(r, h)| matches!(h, Hit::Nav(n) if *n == i) && r.x > SIDEBAR_W), "{title}");
        }
        for name in MAIN_THEMES {
            assert!(v.cfg.themes.contains_key(name), "{name}");
        }
    }

    #[test]
    fn the_islands_pages_take_two_lines_only_when_they_must() {
        let words = [40.0; 8];
        assert_eq!(widgets::segment_lines(&words, 700.0).1, [0..8]);
        let (tight, one) = widgets::segment_lines(&words, 470.0);
        assert!(tight < widgets::segment_lines(&words, 700.0).0 && one.len() == 1);
        let (_, two) = widgets::segment_lines(&words, 400.0);
        assert_eq!((two.len(), two[0].start, two[1].end, two[0].end), (2, 0, 8, two[1].start));
    }

    #[test]
    fn the_real_island_follows_its_sizes_but_not_its_times() {
        assert!(follows("island", "collapsed_w") && !follows("island", "hover_delay_ms") && !follows("shelf_bar", "height"));
    }

    #[test]
    fn a_flipped_switch_slides_from_its_old_side() {
        let mut v = view("General", Pointer::default());
        v.flip = Some(("general", "start_with_windows", true, Instant::now()));
        assert!(v.slid("general", "start_with_windows", true) < 0.2, "just flipped: still near off");
        assert_eq!(v.slid("general", "other", true), 1.0, "other switches stay put");
        assert_eq!(v.slid("general", "start_with_windows", false), 0.0, "the change did not take: no slide");
        v.flip = Some(("general", "start_with_windows", false, Instant::now() - Duration::from_secs(1)));
        assert_eq!(v.slid("general", "start_with_windows", false), 0.0, "settled off");
    }

    #[test]
    fn a_switch_flips_from_anywhere_on_its_row() {
        let hits = drawn("settings-general", &view("General", Pointer::default()));
        let (r, _) = hits.iter().find(|(_, h)| matches!(h, Hit::Toggle("general", "start_with_windows", _))).expect("switch row");
        assert!(r.w > W - SIDEBAR_W - 2.0 * PAD - 1.0 && r.h >= ROW_H, "{r:?}");
    }

    /// Run with NP_SHOTS set to look at them.
    /// Long and non-Latin text in the Settings window. Run alone with NP_SHOTS
    /// set: it changes the app's language while it draws.
    #[test]
    #[ignore]
    fn picture_settings_languages() {
        use crate::i18n::{Lang, set};
        for (lang, name) in [(Lang::Ja, "ja"), (Lang::Hi, "hi"), (Lang::De, "de"), (Lang::Ru, "ru"), (Lang::ZhCn, "zh"), (Lang::Ko, "ko")] {
            set(lang);
            drawn(&format!("settings-taskbar-{name}"), &view("Clip Bar", Pointer::default()));
        }
        set(Lang::En);
    }

    #[test]
    #[ignore = "pictures to look at"]
    fn picture_settings_mouse() {
        // Mid-way through a mark, as it plays.
        std::thread::sleep(std::time::Duration::from_millis(180));
        drawn("settings-mouse", &view("Mouse", Pointer::default()));
    }

    #[test]
    #[ignore = "pictures to look at"]
    fn picture_settings_tabs_and_clocks() {
        drawn("settings-tabs", &view("Tabs", Pointer::default()));
        let mut v = view("Clip Bar", Pointer::default());
        v.cfg.shelf_bar.clocks = vec!["Local".into(), "Nepal Standard Time".into()];
        v.scroll = f32::MAX;
        v.clamp_scroll();
        drawn("settings-clipbar-end", &v);
    }

    #[test]
    fn a_shown_row_glows_then_goes() {
        assert_eq!(flash_strength(0), 0.0);
        assert!(flash_strength(FLASH_MS / 4) > 0.5);
        assert_eq!(flash_strength(FLASH_MS), 0.0);
    }

    #[test]
    fn tabs_sit_two_or_three_to_a_line() {
        assert_eq!(tiles_in_row(400.0), 2);
        assert_eq!(tiles_in_row(560.0), 2);
        assert_eq!(tiles_in_row(800.0), 3);
        assert_eq!(tiles_in_row(1400.0), 3);
    }

    #[test]
    #[ignore = "pictures to look at"]
    fn picture_settings_preview() {
        let mut v = view("File preview", Pointer::default());
        drawn("settings-preview-first", &v);
        v.cost = Some(crate::preview::cost::Look { open: true, secs: 12, memory: 23_500_000, cpu: 0.42, gpu: 3.1, browser: 212_000_000 });
        drawn("settings-preview", &v);
        v.size = (MIN_W, MIN_H - 32.0);
        crate::ui::painter::shot::take("settings-preview-low", MIN_W as u32, (MIN_H - 32.0) as u32, |p| v.draw(p, true, &mut Vec::new()));
    }

    #[test]
    #[ignore = "only draws pictures"]
    fn picture_settings_about() {
        drawn("settings-about", &view("About & updates", Pointer::default()));
    }

    #[test]
    #[ignore = "pictures to look at"]
    fn picture_settings_ai() {
        let mut v = view("Apps", Pointer::default());
        v.cfg.ai.hidden = vec!["poe".into(), "kimi".into()];
        v.cfg.ai.apps = vec![
            config::AiApp { name: "Claude".into(), target: r"shell:AppsFolder\Claude_pzs8sxrjxfjjc!Claude".into() },
            config::AiApp { name: "Phind".into(), target: "https://www.phind.com/".into() },
        ];
        v.apps_said = Some("The clipboard has no link or program path.");
        drawn("settings-ai", &v);
        v.scroll = f32::MAX;
        v.clamp_scroll();
        drawn("settings-ai-end", &v);
        let mut m = view("Music", Pointer::default());
        m.cfg.music.player = "Spotify.exe".into();
        drawn("settings-music", &m);
    }

    #[test]
    #[ignore = "pictures to look at"]
    fn picture_settings() {
        let at = |x: f32, y: f32| Pointer { at: Some((x, y)), down: false };
        drawn("settings-general", &view("General", at(600.0, 140.0)));
        let mut language = view("General", at(560.0, 560.0));
        language.scroll = f32::MAX;
        language.clamp_scroll();
        drawn("settings-language", &language);
        drawn("settings-island", &view("Island", at(120.0, 98.0)));
        drawn("settings-behaviour", &view(BEHAVIOUR, at(500.0, 480.0)));
        let mut size = view("Island", Pointer::default());
        size.cfg.theme = "ocean".into();
        size.scroll = f32::MAX;
        size.clamp_scroll();
        let i = size.pages[size.page].rows.iter().position(|r| r.key() == Some("collapsed_w")).expect("row");
        size.drag = Some((i, RectF::default(), 280.0));
        drawn("settings-island-size", &size);
        drawn("settings-apps", &view("Apps", Pointer::default()));
        drawn("settings-notifications", &view("Notifications", Pointer::default()));
        let mut end = view("Island", Pointer::default());
        end.cfg.island.collapsed_w = 300.0;
        end.scroll = f32::MAX;
        end.clamp_scroll();
        drawn("settings-island-end", &end);
        let mut slim = view("Island", Pointer::default());
        slim.size = (MIN_W, MIN_H - 32.0);
        crate::ui::painter::shot::take("settings-island-narrow", MIN_W as u32, (MIN_H - 32.0) as u32, |p| slim.draw(p, true, &mut Vec::new()));
        drawn("settings-taskbar", &view("Clip Bar", Pointer { at: Some((697.0, 282.0)), down: true }));
        drawn("settings-tabs", &view("Tabs", at(780.0, 190.0)));
        drawn("settings-data", &view("About & updates", at(330.0, 205.0)));
        drawn("settings-calendar", &view("Calendar", Pointer::default()));
        let mut narrow = view("Clip Bar", at(330.0, 210.0));
        narrow.size = (MIN_W, MIN_H - 32.0);
        let mut hits = Vec::new();
        crate::ui::painter::shot::take("settings-narrow", MIN_W as u32, (MIN_H - 32.0) as u32, |p| narrow.draw(p, true, &mut hits));
    }

    #[test]
    fn rows_of_a_card_touch_and_cards_stand_apart() {
        let (ys, total) = stack(&[50.0, 64.0, 50.0, 120.0], &[0..2, 2..3, 3..4]);
        assert_eq!(ys, [0.0, 50.0, 114.0 + CARD_GAP, 164.0 + 2.0 * CARD_GAP]);
        assert_eq!(total, 284.0 + 2.0 * CARD_GAP);
        assert_eq!(stack(&[], &[]), (vec![], 0.0));
    }

    #[test]
    fn the_pointer_is_over_the_topmost_thing() {
        let a = RectF { x: 0.0, y: 0.0, w: 100.0, h: 40.0 };
        let b = RectF { x: 60.0, y: 10.0, w: 20.0, h: 20.0 };
        let hits = [(a, Hit::Nav(0)), (b, Hit::OpenData)];
        assert_eq!(under(&hits, Some((70.0, 20.0))), Some(b));
        assert_eq!(under(&hits, Some((10.0, 20.0))), Some(a));
        assert_eq!(under(&hits, Some((10.0, 50.0))), None);
        assert_eq!(under(&hits, None), None);
    }
}
