//! Mouse tools, written for this app after the ones PowerToys has: Ctrl
//! twice dims the screen around the pointer, clicks can be marked,
//! crosshairs follow it, Mouse Jump moves it across screens from a small
//! picture of them, it can wrap at the screens' sides, and hide while one
//! types.
//!
//! Everything runs on a thread of its own, with its own hooks and windows,
//! so a busy UI never makes the pointer lag. A hook is set only while some
//! tool needs it.

pub mod logic;

use std::cell::{Cell, RefCell};
use std::sync::Mutex;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CAPTUREBLT, CombineRgn, CreateCompatibleBitmap, CreateCompatibleDC, CreateEllipticRgn, CreateRectRgn, CreateSolidBrush, DeleteDC,
    DeleteObject, EndPaint, FillRect, FrameRect, GetDC, HALFTONE, HBITMAP, HDC, HGDIOBJ, PAINTSTRUCT, RGN_DIFF, ReleaseDC, SRCCOPY, SelectObject,
    SetStretchBltMode, SetWindowRgn, StretchBlt,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_CONTROL, VK_ESCAPE, VK_LBUTTON, VK_LCONTROL, VK_LWIN, VK_MENU, VK_RBUTTON, VK_RCONTROL, VK_RWIN, VK_SHIFT};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

use crate::layout::RectI;
use crate::log;
use logic::{SPOT_IN, SPOT_OUT, SPOT_STILL, Taps, Wrap};

/// What the settings ask of the tools.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    pub find: bool,
    pub wrap: Wrap,
    pub hide_typing: bool,
    pub hide_still: bool,
    pub hide_after: Duration,
}

/// The tools a key turns on and off.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Highlight = 1,
    Crosshairs = 2,
    Jump = 3,
}

static WANTED: Mutex<Option<Settings>> = Mutex::new(None);

const MSG_SETTINGS: u32 = WM_APP + 1;
const MSG_TOGGLE: u32 = WM_APP + 2;
const MSG_MOVED: u32 = WM_APP + 3;
const MSG_HIDE: u32 = WM_APP + 4;
const MSG_WRAP: u32 = WM_APP + 5;
const MSG_CLICK: u32 = WM_APP + 6;
const MSG_FIND: u32 = WM_APP + 7;
const MSG_KEY: u32 = WM_APP + 8;

/// The tools' thread; dropping it ends it, and puts the pointer back.
pub struct MouseTools {
    thread_id: u32,
    handle: Option<JoinHandle<()>>,
}

impl MouseTools {
    pub fn start(s: Settings) -> Result<MouseTools, String> {
        if let Ok(mut w) = WANTED.lock() {
            *w = Some(s);
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let handle = std::thread::Builder::new()
            .name("mouse-tools".into())
            .spawn(move || {
                let mut msg = MSG::default();
                let id = unsafe {
                    let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
                    GetCurrentThreadId()
                };
                let _ = tx.send(id);
                run();
            })
            .map_err(|e| format!("mouse tools: {e}"))?;
        let thread_id = rx.recv().map_err(|_| "mouse tools ended early".to_string())?;
        let me = MouseTools { thread_id, handle: Some(handle) };
        me.post(MSG_SETTINGS, 0);
        Ok(me)
    }

    pub fn set(&self, s: Settings) {
        if let Ok(mut w) = WANTED.lock() {
            *w = Some(s);
        }
        self.post(MSG_SETTINGS, 0);
    }

    pub fn toggle(&self, t: Tool) {
        self.post(MSG_TOGGLE, t as usize);
    }

    fn post(&self, msg: u32, wp: usize) {
        unsafe {
            let _ = PostThreadMessageW(self.thread_id, msg, WPARAM(wp), LPARAM(0));
        }
    }
}

impl Drop for MouseTools {
    fn drop(&mut self) {
        self.post(WM_QUIT, 0);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

// --- What the hooks see -------------------------------------------------

/// Read and written by the hooks, which must be quick: they only note
/// things and post them to the thread.
struct Hooked {
    thread: Cell<u32>,
    find: Cell<bool>,
    hide_typing: Cell<bool>,
    spot: Cell<bool>,
    wrap: Cell<Option<Wrap>>,
    taps: RefCell<Taps>,
    prev: Cell<(i32, i32)>,
    pt: Cell<(i32, i32)>,
    target: Cell<(i32, i32)>,
    moved_posted: Cell<bool>,
    screens: RefCell<Vec<RectI>>,
}

thread_local! {
    static HOOKED: Hooked = Hooked {
        thread: Cell::new(0),
        find: Cell::new(false),
        hide_typing: Cell::new(false),
        spot: Cell::new(false),
        wrap: Cell::new(None),
        taps: RefCell::new(Taps::default()),
        prev: Cell::new((0, 0)),
        pt: Cell::new((0, 0)),
        target: Cell::new((0, 0)),
        moved_posted: Cell::new(false),
        screens: RefCell::new(Vec::new()),
    };
    static STATE: RefCell<State> = RefCell::new(State::default());
    static JUMP: RefCell<Option<Jump>> = const { RefCell::new(None) };
}

fn post_self(msg: u32, wp: usize, lp: isize) {
    HOOKED.with(|h| unsafe {
        let _ = PostThreadMessageW(h.thread.get(), msg, WPARAM(wp), LPARAM(lp));
    });
}

fn since_start_ms() -> u64 {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64
}

fn held(vk: u16) -> bool {
    unsafe { GetAsyncKeyState(i32::from(vk)) as u16 & 0x8000 != 0 }
}

unsafe extern "system" fn key_proc(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code >= 0 {
        let k = unsafe { &*(lp.0 as *const KBDLLHOOKSTRUCT) };
        if k.flags.0 & LLKHF_INJECTED.0 == 0 {
            let msg = wp.0 as u32;
            let down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
            let vk = k.vkCode as u16;
            let ctrl = vk == VK_LCONTROL.0 || vk == VK_RCONTROL.0 || vk == VK_CONTROL.0;
            HOOKED.with(|h| {
                if h.find.get()
                    && let Ok(mut t) = h.taps.try_borrow_mut()
                    && t.key(ctrl, down, since_start_ms())
                {
                    post_self(MSG_FIND, 0, 0);
                }
                if down && !ctrl && h.spot.get() {
                    post_self(MSG_KEY, 0, 0);
                }
                // Typing hides the pointer; shortcuts don't.
                let modifier = [VK_SHIFT, VK_CONTROL, VK_MENU, VK_LWIN, VK_RWIN].iter().any(|m| held(m.0)) || (0xA0..=0xA5).contains(&vk) || vk == VK_LWIN.0 || vk == VK_RWIN.0;
                if down && h.hide_typing.get() && !modifier && !ctrl {
                    post_self(MSG_HIDE, 0, 0);
                }
            });
        }
    }
    unsafe { CallNextHookEx(None, code, wp, lp) }
}

unsafe extern "system" fn mouse_proc(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code >= 0 {
        let m = unsafe { &*(lp.0 as *const MSLLHOOKSTRUCT) };
        let pt = (m.pt.x, m.pt.y);
        let injected = m.flags & LLMHF_INJECTED != 0;
        let msg = wp.0 as u32;
        let eat = HOOKED.with(|h| {
            match msg {
                WM_MOUSEMOVE => {
                    let prev = h.prev.replace(pt);
                    if !injected
                        && let Some(way) = h.wrap.get()
                        && !held(VK_LBUTTON.0)
                        && !held(VK_RBUTTON.0)
                        && !clipped()
                        && let Ok(screens) = h.screens.try_borrow()
                        && let Some(to) = logic::wrapped(pt, prev, &screens, way)
                    {
                        h.prev.set(to);
                        h.target.set(to);
                        post_self(MSG_WRAP, 0, 0);
                        return true;
                    }
                    h.pt.set(pt);
                    if !h.moved_posted.replace(true) {
                        post_self(MSG_MOVED, 0, 0);
                    }
                }
                WM_LBUTTONDOWN | WM_LBUTTONUP | WM_RBUTTONDOWN | WM_RBUTTONUP => {
                    let right = matches!(msg, WM_RBUTTONDOWN | WM_RBUTTONUP);
                    let down = matches!(msg, WM_LBUTTONDOWN | WM_RBUTTONDOWN);
                    h.pt.set(pt);
                    post_self(MSG_CLICK, usize::from(right) | usize::from(down) << 1, 0);
                }
                _ => {}
            }
            false
        });
        if eat {
            return LRESULT(1);
        }
    }
    unsafe { CallNextHookEx(None, code, wp, lp) }
}

/// A game or app that holds the pointer in a part of the screen: it
/// must not wrap out of that.
fn clipped() -> bool {
    let mut r = RECT::default();
    unsafe {
        if GetClipCursor(&mut r).is_err() {
            return false;
        }
        let (vx, vy) = (GetSystemMetrics(SM_XVIRTUALSCREEN), GetSystemMetrics(SM_YVIRTUALSCREEN));
        let (vw, vh) = (GetSystemMetrics(SM_CXVIRTUALSCREEN), GetSystemMetrics(SM_CYVIRTUALSCREEN));
        r.left > vx || r.top > vy || r.right < vx + vw || r.bottom < vy + vh
    }
}

// --- The thread ---------------------------------------------------------

#[derive(Default)]
struct State {
    s: Option<Settings>,
    key_hook: Option<HHOOK>,
    mouse_hook: Option<HHOOK>,
    highlight: bool,
    cross: Option<[HWND; 4]>,
    spot: Option<Spot>,
    marks: Vec<Mark>,
    tick: usize,
    still_timer: usize,
    hidden: Option<(i32, i32)>,
    last_move: Option<Instant>,
    screens_at: Option<Instant>,
}

struct Spot {
    hwnd: HWND,
    began: Instant,
    out: Option<Instant>,
    origin: (i32, i32),
    size: (i32, i32),
    small: f32,
}

struct Mark {
    hwnd: HWND,
    right: bool,
    up: Option<Instant>,
    size: i32,
}

struct Jump {
    hwnd: HWND,
    dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    all: RectI,
    pic: RectI,
}

const LAYER: PCWSTR = w!("TotthodharaMouseLayer");
const JUMP_CLASS: PCWSTR = w!("TotthodharaMouseJump");
/// Yellow for the left button, blue for the right, as COLORREF (BGR).
const LEFT_MARK: u32 = 0x0000_D2FF;
const RIGHT_MARK: u32 = 0x00FF_9A1E;
const CROSS: u32 = 0x004D_4DFF;
const MARK_ALPHA: u8 = 150;
const MARK_FADE: f32 = 320.0;

fn run() {
    HOOKED.with(|h| h.thread.set(unsafe { GetCurrentThreadId() }));
    register_classes();
    let mut msg = MSG::default();
    while unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 > 0 {
        if msg.hwnd.is_invalid() {
            on_thread_message(msg.message, msg.wParam.0);
            continue;
        }
        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    // Ending: everything back as it was.
    STATE.with(|st| {
        let mut st = st.borrow_mut();
        show_pointer(&mut st);
        end_spot(&mut st);
        for m in st.marks.drain(..) {
            unsafe {
                let _ = DestroyWindow(m.hwnd);
            }
        }
        set_cross(&mut st, false);
        st.s = None;
        st.highlight = false;
        sync_hooks(&mut st);
    });
    close_jump();
}

fn on_thread_message(msg: u32, wp: usize) {
    if msg == WM_TIMER {
        STATE.with(|st| on_timer(&mut st.borrow_mut(), wp));
        return;
    }
    STATE.with(|st| {
        let mut st = st.borrow_mut();
        match msg {
            MSG_SETTINGS => {
                st.s = WANTED.lock().ok().and_then(|w| *w);
                if st.s.is_some_and(|s| !s.hide_typing && !s.hide_still) {
                    show_pointer(&mut st);
                }
                sync_hooks(&mut st);
            }
            MSG_TOGGLE => match wp {
                1 => {
                    st.highlight = !st.highlight;
                    sync_hooks(&mut st);
                }
                2 => {
                    let on = st.cross.is_none();
                    set_cross(&mut st, on);
                    sync_hooks(&mut st);
                }
                3 => {
                    drop(st);
                    toggle_jump();
                }
                _ => {}
            },
            MSG_MOVED => {
                HOOKED.with(|h| h.moved_posted.set(false));
                on_moved(&mut st);
            }
            MSG_WRAP => {
                let (x, y) = HOOKED.with(|h| h.target.get());
                unsafe {
                    let _ = SetCursorPos(x, y);
                }
                HOOKED.with(|h| h.pt.set((x, y)));
                on_moved(&mut st);
            }
            MSG_HIDE => hide_pointer(&mut st),
            MSG_CLICK => on_click(&mut st, wp & 1 == 1, wp & 2 == 2),
            MSG_FIND => start_spot(&mut st),
            MSG_KEY => leave_spot(&mut st),
            _ => {}
        }
    });
}

/// Hooks only while a tool needs them.
fn sync_hooks(st: &mut State) {
    let s = st.s;
    let hide = s.is_some_and(|s| s.hide_typing || s.hide_still);
    let wrap = s.and_then(|s| (s.wrap.sides || s.wrap.ends).then_some(s.wrap));
    let wants_key = s.is_some_and(|s| s.find || s.hide_typing) || st.spot.is_some();
    let wants_mouse = wrap.is_some() || hide || st.highlight || st.cross.is_some() || st.spot.is_some();
    HOOKED.with(|h| {
        h.find.set(s.is_some_and(|s| s.find));
        h.hide_typing.set(s.is_some_and(|s| s.hide_typing));
        h.wrap.set(wrap);
        h.spot.set(st.spot.is_some());
    });
    if wrap.is_some() {
        refresh_screens(st);
    }
    set_hook(&mut st.key_hook, wants_key, WH_KEYBOARD_LL, key_proc);
    set_hook(&mut st.mouse_hook, wants_mouse, WH_MOUSE_LL, mouse_proc);
    // Waiting for the pointer to be still.
    let still = s.is_some_and(|s| s.hide_still);
    if still && st.still_timer == 0 {
        st.still_timer = unsafe { SetTimer(None, 0, 500, None) };
        st.last_move = Some(Instant::now());
    } else if !still && st.still_timer != 0 {
        unsafe {
            let _ = KillTimer(None, st.still_timer);
        }
        st.still_timer = 0;
    }
}

fn set_hook(slot: &mut Option<HHOOK>, want: bool, kind: WINDOWS_HOOK_ID, proc: unsafe extern "system" fn(i32, WPARAM, LPARAM) -> LRESULT) {
    match (slot.is_some(), want) {
        (false, true) => {
            let made = unsafe { GetModuleHandleW(None).and_then(|m| SetWindowsHookExW(kind, Some(proc), Some(m.into()), 0)) };
            match made {
                Ok(h) => *slot = Some(h),
                Err(e) => log::debug(&format!("mouse tools hook: {e}")),
            }
        }
        (true, false) => {
            if let Some(h) = slot.take() {
                unsafe {
                    let _ = UnhookWindowsHookEx(h);
                }
            }
        }
        _ => {}
    }
}

fn refresh_screens(st: &mut State) {
    if st.screens_at.is_some_and(|t| t.elapsed() < Duration::from_secs(2)) {
        return;
    }
    st.screens_at = Some(Instant::now());
    let list: Vec<RectI> = crate::monitors::enumerate().into_iter().map(|m| m.rect).collect();
    HOOKED.with(|h| {
        if let Ok(mut s) = h.screens.try_borrow_mut() {
            *s = list;
        }
    });
}

fn screen_of(pt: (i32, i32)) -> (RectI, f32) {
    let list = crate::monitors::enumerate();
    list.iter()
        .find(|m| pt.0 >= m.rect.left && pt.0 < m.rect.right && pt.1 >= m.rect.top && pt.1 < m.rect.bottom)
        .or(list.first())
        .map_or((RectI { left: 0, top: 0, right: 1920, bottom: 1080 }, 1.0), |m| (m.rect, m.scale))
}

fn pointer() -> (i32, i32) {
    let mut p = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut p);
    }
    (p.x, p.y)
}

fn on_moved(st: &mut State) {
    let pt = HOOKED.with(|h| h.pt.get());
    st.last_move = Some(Instant::now());
    if st.s.is_some_and(|s| s.wrap.sides || s.wrap.ends) {
        refresh_screens(st);
    }
    if let Some((x, y)) = st.hidden
        && ((pt.0 - x).abs() > 2 || (pt.1 - y).abs() > 2)
    {
        show_pointer(st);
    }
    if let Some(sp) = &mut st.spot {
        if sp.out.is_none() {
            shape_spot(sp, pt);
        }
    }
    if let Some(lines) = st.cross {
        place_cross(&lines, pt);
    }
    for m in st.marks.iter().filter(|m| m.up.is_none()) {
        unsafe {
            let _ = SetWindowPos(m.hwnd, Some(HWND_TOPMOST), pt.0 - m.size / 2, pt.1 - m.size / 2, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE);
        }
    }
}

fn on_click(st: &mut State, right: bool, down: bool) {
    let pt = HOOKED.with(|h| h.pt.get());
    if down {
        leave_spot(st);
        show_pointer(st);
    }
    if !st.highlight {
        return;
    }
    if down {
        let (_, scale) = screen_of(pt);
        let size = (36.0 * scale).round() as i32;
        if let Some(hwnd) = layer(if right { RIGHT_MARK } else { LEFT_MARK }, (pt.0 - size / 2, pt.1 - size / 2, size, size), MARK_ALPHA) {
            unsafe {
                let rgn = CreateEllipticRgn(0, 0, size + 1, size + 1);
                SetWindowRgn(hwnd, Some(rgn), true);
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            }
            st.marks.push(Mark { hwnd, right, up: None, size });
        }
    } else {
        for m in st.marks.iter_mut().filter(|m| m.right == right && m.up.is_none()) {
            m.up = Some(Instant::now());
        }
        start_tick(st);
    }
}

fn start_tick(st: &mut State) {
    if st.tick == 0 {
        st.tick = unsafe { SetTimer(None, 0, 15, None) };
    }
}

fn on_timer(st: &mut State, id: usize) {
    if id == st.still_timer && id != 0 {
        if let (Some(s), Some(t)) = (st.s, st.last_move)
            && s.hide_still
            && st.hidden.is_none()
            && t.elapsed() >= s.hide_after
            && !held(VK_LBUTTON.0)
            && !held(VK_RBUTTON.0)
        {
            hide_pointer(st);
        }
        return;
    }
    if id != st.tick || id == 0 {
        // A timer of a thread that ended long ago; nothing to do.
        unsafe {
            let _ = KillTimer(None, id);
        }
        return;
    }
    // Marks let go fade out.
    st.marks.retain(|m| match m.up {
        Some(t) => {
            let k = t.elapsed().as_millis() as f32 / MARK_FADE;
            unsafe {
                if k >= 1.0 {
                    let _ = DestroyWindow(m.hwnd);
                    false
                } else {
                    let _ = SetLayeredWindowAttributes(m.hwnd, COLORREF(0), (f32::from(MARK_ALPHA) * (1.0 - k)) as u8, LWA_ALPHA);
                    true
                }
            }
        }
        None => true,
    });
    // The spotlight closes in, stays while the pointer moves, then goes.
    let mut ended = false;
    if let Some(sp) = &mut st.spot {
        let t = sp.began.elapsed().as_millis() as u64;
        let still = st.last_move.map_or(0, |m| m.elapsed().as_millis() as u64);
        if sp.out.is_none() && t > SPOT_IN && still > SPOT_STILL {
            sp.out = Some(Instant::now());
        }
        match sp.out {
            Some(o) => {
                let k = o.elapsed().as_millis() as f32 / SPOT_OUT as f32;
                if k >= 1.0 {
                    ended = true;
                } else {
                    unsafe {
                        let _ = SetLayeredWindowAttributes(sp.hwnd, COLORREF(0), (170.0 * (1.0 - k)) as u8, LWA_ALPHA);
                    }
                }
            }
            None if t <= SPOT_IN + 30 => {
                let pt = HOOKED.with(|h| h.pt.get());
                shape_spot(sp, pt);
            }
            None => {}
        }
    }
    if ended {
        end_spot(st);
        sync_hooks(st);
    }
    let busy = st.spot.is_some() || st.marks.iter().any(|m| m.up.is_some());
    if !busy {
        unsafe {
            let _ = KillTimer(None, st.tick);
        }
        st.tick = 0;
    }
}

// --- Windows of one colour ----------------------------------------------

fn register_classes() {
    unsafe {
        let inst: HINSTANCE = GetModuleHandleW(None).map(Into::into).unwrap_or_default();
        let wc = WNDCLASSW { lpfnWndProc: Some(layer_proc), hInstance: inst, lpszClassName: LAYER, ..Default::default() };
        RegisterClassW(&wc);
        let wc = WNDCLASSW {
            lpfnWndProc: Some(jump_proc),
            hInstance: inst,
            lpszClassName: JUMP_CLASS,
            hCursor: LoadCursorW(None, IDC_CROSS).unwrap_or_default(),
            ..Default::default()
        };
        RegisterClassW(&wc);
    }
}

/// A click-through window filled with `colour`, not shown yet.
fn layer(colour: u32, (x, y, w, h): (i32, i32, i32, i32), alpha: u8) -> Option<HWND> {
    let ex = WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
    unsafe {
        let inst: HINSTANCE = GetModuleHandleW(None).ok()?.into();
        let hwnd = CreateWindowExW(ex, LAYER, w!(""), WS_POPUP, x, y, w.max(1), h.max(1), None, None, Some(inst), None).ok()?;
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, colour as isize);
        let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), alpha, LWA_ALPHA);
        Some(hwnd)
    }
}

unsafe extern "system" fn layer_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_ERASEBKGND => {
                let dc = HDC(wp.0 as *mut _);
                let mut r = RECT::default();
                let _ = GetClientRect(hwnd, &mut r);
                let brush = CreateSolidBrush(COLORREF(GetWindowLongPtrW(hwnd, GWLP_USERDATA) as u32));
                FillRect(dc, &r, brush);
                let _ = DeleteObject(brush.into());
                LRESULT(1)
            }
            WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

// --- Find my mouse --------------------------------------------------------

fn start_spot(st: &mut State) {
    if st.spot.is_some() {
        return;
    }
    let pt = pointer();
    HOOKED.with(|h| h.pt.set(pt));
    let (_, scale) = screen_of(pt);
    let (vx, vy, vw, vh) = unsafe {
        (GetSystemMetrics(SM_XVIRTUALSCREEN), GetSystemMetrics(SM_YVIRTUALSCREEN), GetSystemMetrics(SM_CXVIRTUALSCREEN), GetSystemMetrics(SM_CYVIRTUALSCREEN))
    };
    let Some(hwnd) = layer(0, (vx, vy, vw, vh), 0) else { return };
    let mut sp = Spot { hwnd, began: Instant::now(), out: None, origin: (vx, vy), size: (vw, vh), small: 80.0 * scale };
    shape_spot(&mut sp, pt);
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    }
    st.spot = Some(sp);
    st.last_move = Some(Instant::now());
    start_tick(st);
    sync_hooks(st);
}

/// The shade with a round hole where the pointer is.
fn shape_spot(sp: &mut Spot, pt: (i32, i32)) {
    let t = sp.began.elapsed().as_millis() as u64;
    let (r, shade) = logic::spot_at(t, sp.small);
    let (cx, cy) = (pt.0 - sp.origin.0, pt.1 - sp.origin.1);
    let r = r.round() as i32;
    unsafe {
        let all = CreateRectRgn(0, 0, sp.size.0, sp.size.1);
        let hole = CreateEllipticRgn(cx - r, cy - r, cx + r, cy + r);
        CombineRgn(Some(all), Some(all), Some(hole), RGN_DIFF);
        let _ = DeleteObject(hole.into());
        // The window owns the region from here on.
        SetWindowRgn(sp.hwnd, Some(all), true);
        let _ = SetLayeredWindowAttributes(sp.hwnd, COLORREF(0), shade, LWA_ALPHA);
    }
}

fn leave_spot(st: &mut State) {
    if let Some(sp) = &mut st.spot
        && sp.out.is_none()
    {
        sp.out = Some(Instant::now());
        start_tick(st);
    }
}

fn end_spot(st: &mut State) {
    if let Some(sp) = st.spot.take() {
        unsafe {
            let _ = DestroyWindow(sp.hwnd);
        }
    }
}

// --- Crosshairs -----------------------------------------------------------

fn set_cross(st: &mut State, on: bool) {
    match (st.cross, on) {
        (None, true) => {
            let mut made = Vec::new();
            for _ in 0..4 {
                if let Some(h) = layer(CROSS, (0, 0, 1, 1), 200) {
                    made.push(h);
                }
            }
            if let Ok(lines) = <[HWND; 4]>::try_from(made.as_slice()) {
                place_cross(&lines, pointer());
                st.cross = Some(lines);
            } else {
                for h in made {
                    unsafe {
                        let _ = DestroyWindow(h);
                    }
                }
            }
        }
        (Some(lines), false) => {
            for h in lines {
                unsafe {
                    let _ = DestroyWindow(h);
                }
            }
            st.cross = None;
        }
        _ => {}
    }
}

fn place_cross(lines: &[HWND; 4], pt: (i32, i32)) {
    let (screen, scale) = screen_of(pt);
    let parts = logic::cross_lines(pt, screen, (18.0 * scale) as i32, ((3.0 * scale).round() as i32).max(2));
    for (h, r) in lines.iter().zip(parts) {
        let (w, ht) = (r.right - r.left, r.bottom - r.top);
        unsafe {
            if w <= 0 || ht <= 0 {
                let _ = ShowWindow(*h, SW_HIDE);
            } else {
                let _ = SetWindowPos(*h, Some(HWND_TOPMOST), r.left, r.top, w, ht, SWP_NOACTIVATE | SWP_SHOWWINDOW);
            }
        }
    }
}

// --- Hiding the pointer ---------------------------------------------------

/// Where a note is kept while the pointer is hidden: if the app ends
/// then, the next start brings the pointer back.
fn hidden_note() -> std::path::PathBuf {
    crate::config::data_dir().join("pointer-hidden.txt")
}

/// The pointer shapes Windows has (OCR_NORMAL and its kin).
const SHAPES: [u32; 16] = [32512, 32513, 32514, 32515, 32516, 32642, 32643, 32644, 32645, 32646, 32648, 32649, 32650, 32651, 32671, 32672];

fn hide_pointer(st: &mut State) {
    if st.hidden.is_some() || st.spot.is_some() {
        return;
    }
    let _ = std::fs::write(hidden_note(), "1");
    unsafe {
        let and = [0xFFu8; 128];
        let xor = [0u8; 128];
        let inst: HINSTANCE = GetModuleHandleW(None).map(Into::into).unwrap_or_default();
        let Ok(blank) = CreateCursor(Some(inst), 0, 0, 32, 32, and.as_ptr().cast(), xor.as_ptr().cast()) else { return };
        for id in SHAPES {
            if let Ok(copy) = CopyIcon(HICON(blank.0)) {
                let _ = SetSystemCursor(HCURSOR(copy.0), SYSTEM_CURSOR_ID(id));
            }
        }
        let _ = DestroyCursor(blank);
    }
    st.hidden = Some(pointer());
}

fn show_pointer(st: &mut State) {
    if st.hidden.take().is_some() {
        restore_pointer();
    }
}

/// Windows' own pointers again, from the user's scheme.
fn restore_pointer() {
    unsafe {
        let _ = SystemParametersInfoW(SPI_SETCURSORS, 0, None, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
    }
    let _ = std::fs::remove_file(hidden_note());
}

/// At the start: the app ended while the pointer was hidden.
pub fn bring_back_pointer() {
    if hidden_note().exists() {
        restore_pointer();
    }
}

// --- Mouse jump -----------------------------------------------------------

fn toggle_jump() {
    if JUMP.with(|j| j.borrow().is_some()) {
        close_jump();
        return;
    }
    let (vx, vy, vw, vh) = unsafe {
        (GetSystemMetrics(SM_XVIRTUALSCREEN), GetSystemMetrics(SM_YVIRTUALSCREEN), GetSystemMetrics(SM_CXVIRTUALSCREEN), GetSystemMetrics(SM_CYVIRTUALSCREEN))
    };
    let all = RectI { left: vx, top: vy, right: vx + vw, bottom: vy + vh };
    let (screen, _) = screen_of(pointer());
    let area = crate::monitors::work_area(screen).unwrap_or(screen);
    let pic = logic::jump_rect(all, area);
    unsafe {
        // A picture of every screen, as it is now.
        let screen_dc = GetDC(None);
        let dc = CreateCompatibleDC(Some(screen_dc));
        let bmp = CreateCompatibleBitmap(screen_dc, vw, vh);
        let old = SelectObject(dc, bmp.into());
        let _ = BitBlt(dc, 0, 0, vw, vh, Some(screen_dc), vx, vy, SRCCOPY | CAPTUREBLT);
        ReleaseDC(None, screen_dc);
        let inst: HINSTANCE = GetModuleHandleW(None).map(Into::into).unwrap_or_default();
        let made = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            JUMP_CLASS,
            w!("Mouse jump"),
            WS_POPUP,
            pic.left,
            pic.top,
            pic.right - pic.left,
            pic.bottom - pic.top,
            None,
            None,
            Some(inst),
            None,
        );
        let Ok(hwnd) = made else {
            SelectObject(dc, old);
            let _ = DeleteObject(bmp.into());
            let _ = DeleteDC(dc);
            return;
        };
        JUMP.with(|j| *j.borrow_mut() = Some(Jump { hwnd, dc, bmp, old, all, pic }));
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
    }
}

fn close_jump() {
    let hwnd = JUMP.with(|j| j.borrow().as_ref().map(|j| j.hwnd));
    if let Some(h) = hwnd {
        unsafe {
            let _ = DestroyWindow(h);
        }
    }
}

unsafe extern "system" fn jump_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(hwnd, &mut ps);
                JUMP.with(|j| {
                    if let Ok(j) = j.try_borrow()
                        && let Some(j) = j.as_ref()
                    {
                        let (w, h) = (j.pic.right - j.pic.left, j.pic.bottom - j.pic.top);
                        SetStretchBltMode(dc, HALFTONE);
                        let _ = StretchBlt(dc, 0, 0, w, h, Some(j.dc), 0, 0, j.all.right - j.all.left, j.all.bottom - j.all.top, SRCCOPY);
                        let brush = CreateSolidBrush(COLORREF(0x00FF_9A1E));
                        let r = RECT { left: 0, top: 0, right: w, bottom: h };
                        FrameRect(dc, &r, brush);
                        let inner = RECT { left: 1, top: 1, right: w - 1, bottom: h - 1 };
                        FrameRect(dc, &inner, brush);
                        let _ = DeleteObject(brush.into());
                    }
                });
                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            WM_LBUTTONDOWN => {
                let at = ((lp.0 & 0xFFFF) as i16 as i32, ((lp.0 >> 16) & 0xFFFF) as i16 as i32);
                let to = JUMP.with(|j| {
                    j.try_borrow().ok().and_then(|j| {
                        j.as_ref().map(|j| {
                            let pic = RectI { left: 0, top: 0, right: j.pic.right - j.pic.left, bottom: j.pic.bottom - j.pic.top };
                            logic::jump_target(at, pic, j.all)
                        })
                    })
                });
                let _ = DestroyWindow(hwnd);
                if let Some((x, y)) = to {
                    let _ = SetCursorPos(x, y);
                }
                LRESULT(0)
            }
            WM_RBUTTONDOWN => {
                let _ = DestroyWindow(hwnd);
                LRESULT(0)
            }
            WM_KEYDOWN if wp.0 as u16 == VK_ESCAPE.0 => {
                let _ = DestroyWindow(hwnd);
                LRESULT(0)
            }
            WM_ACTIVATE if wp.0 & 0xFFFF == 0 => {
                let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
                LRESULT(0)
            }
            WM_DESTROY => {
                let gone = JUMP.with(|j| j.try_borrow_mut().ok().and_then(|mut j| j.take()));
                if let Some(j) = gone {
                    SelectObject(j.dc, j.old);
                    let _ = DeleteObject(j.bmp.into());
                    let _ = DeleteDC(j.dc);
                }
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}
