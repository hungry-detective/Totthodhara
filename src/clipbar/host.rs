//! The shelf bar's side of `App`: it lives as long as `[shelf_bar] enabled`
//! is on, takes its cards from the clipboard tab, and answers its window's
//! messages (forwarded as `WM_APP_SHELFBAR`). A child module of `app`, so
//! it reaches the app's own fields.

use windows::Win32::Foundation::{LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, TRACKMOUSEEVENT, TME_LEAVE, TrackMouseEvent, VK_CONTROL};
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetForegroundWindow, KillTimer, SetForegroundWindow, SetTimer,
};
use crate::layout::RectI;

use super::{App, Ctx};
use crate::clipbar::clocks::Clocks;
use crate::clipbar::meters::{Meters, Sample};
use crate::clipbar::transform::{self, Transform};
use crate::clipbar::{Hit, Scene, ShelfBar, menu};
use crate::clipboard::panel::ClipAction;
use crate::clipboard::store::ClipKind;
use crate::clipboard::watch::{self, Payload};
use crate::i18n::tr;
use crate::log;
use crate::panels::PanelId;
use crate::ui::hit::Action;

/// The clocks move on (ms).
pub const TIMER_SHELF: usize = 40;
/// The pointer has rested on a card: its preview shows.
pub const TIMER_PEEK: usize = 41;
/// While a preview shows: is the pointer still on its card?
pub const TIMER_PEEK_WATCH: usize = 42;
/// Looks whether the drop zone can go: the drag has left it, the button is up.
pub const TIMER_ZONE: usize = 43;
const ZONE_WATCH_MS: u32 = 300;
const PEEK_WATCH_MS: u32 = 80;
/// Pictures decoded for previews, kept for the next look.
const PEEK_KEEP: usize = 12;
const SHELF_TICK_MS: u32 = 10_000;
/// Pointer travel (DIP) with the button down that drags a card out.
const DRAG_DIP: f32 = 6.0;
const WHEEL_STEP: f32 = 80.0;

const WM_MOUSEMOVE: u32 = 0x0200;
const WM_LBUTTONDOWN: u32 = 0x0201;
const WM_LBUTTONUP: u32 = 0x0202;
const WM_RBUTTONUP: u32 = 0x0205;
const WM_MBUTTONUP: u32 = 0x0208;
const WM_MOUSEWHEEL: u32 = 0x020A;
const WM_MOUSEHWHEEL: u32 = 0x020E;
const WM_MOUSELEAVE: u32 = 0x02A3;
const WM_CHAR: u32 = 0x0102;
const WM_KEYDOWN: u32 = 0x0100;
const WM_ACTIVATE: u32 = 0x0006;
/// The app bar's news (`ABN_*`).
const ABN_POSCHANGED: usize = 1;
const ABN_FULLSCREENAPP: usize = 2;

const ID_PIN: usize = 1;
const ID_DELETE: usize = 2;
const ID_COPY: usize = 3;
const ID_TRANSFORM: usize = 100;
const ID_PANEL: usize = 4;
const ID_CLEAR: usize = 5;
const ID_SETTINGS: usize = 6;
const ID_EXIT: usize = 7;
const ID_TRANSFORM_MENU: usize = 8;

#[derive(Default)]
pub struct ShelfState {
    bar: Option<ShelfBar>,
    meters: Option<Meters>,
    sample: Option<Sample>,
    clocks: Clocks,
    clock_ids: Vec<String>,
    /// A card pressed: where (screen px) and which; set to `None` once dragged.
    press: Option<(i32, i32, u64)>,
    peek: Option<crate::clipbar::peek::Peek>,
    /// The drop zone, while something is dragged.
    zone: Option<crate::clipbar::zone::Zone>,
    shake: crate::clipbar::zone::Shake,
    /// The network speed on Windows' taskbar, when it is kept there.
    speed: Option<crate::clipbar::taskspeed::TaskSpeed>,
    /// The speed being dragged: from the taskbar (true) or the bar, and
    /// whether it has moved yet.
    net_drag: Option<(bool, (i32, i32), bool)>,
    /// The clipboard window, while open.
    board: Option<crate::clipbar::board::Board>,
    /// Decoded preview pictures by card, newest last.
    peek_pics: Vec<(u64, windows::Win32::Graphics::Direct2D::ID2D1Bitmap1)>,
}

fn cursor() -> (i32, i32) {
    let mut pt = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut pt);
    }
    (pt.x, pt.y)
}

impl App {
    /// The first start after Totthodhara 2: its world clocks come along.
    pub(super) fn import_v2_settings(&mut self) {
        let data = crate::config::data_dir();
        let text = std::fs::read_to_string(crate::config::config_path()).unwrap_or_default();
        if text.contains("[shelf_bar]") || !data.join("metadata.db").exists() {
            return;
        }
        if let Some(zones) = crate::clipbar::import::clocks(&data) {
            match crate::settings::edit::save_key("shelf_bar", "clocks", &crate::settings::edit::toml_array(&zones)) {
                Ok(cfg) => self.cfg.current = cfg,
                Err(e) => log::debug(&format!("old clocks not kept: {e}")),
            }
        }
    }

    /// Starts, changes or stops the shelf bar to match the config.
    pub(super) fn sync_shelf_bar(&mut self) {
        let cfg = self.cfg.current.shelf_bar.clone();
        let want = cfg.enabled && self.cfg.current.clipboard.enabled;
        if !want {
            if self.shelf.bar.take().is_some() {
                unsafe {
                    let _ = KillTimer(Some(self.hwnd()), TIMER_SHELF);
                }
            }
            self.shelf.meters = None;
            self.shelf.sample = None;
            self.shelf.speed = None;
            return;
        }
        let theme = self.cfg.current.active_theme().clone();
        match &mut self.shelf.bar {
            Some(b) => {
                b.set_theme(&theme);
                b.set_height(&self.dev, cfg.height_dip());
            }
            None => match ShelfBar::new(&self.dev, self.hwnd(), &cfg, &theme) {
                Ok(b) => {
                    crate::clipbar::drop::accept(b.hwnd, self.tx.clone());
                    self.shelf.bar = Some(b);
                    unsafe {
                        SetTimer(Some(self.hwnd()), TIMER_SHELF, SHELF_TICK_MS, None);
                    }
                }
                Err(e) => log::debug(&format!("shelf bar failed: {e}")),
            },
        }
        self.sync_task_speed();
        let metered = cfg.meters || cfg.network;
        if metered && self.shelf.meters.is_none() {
            self.shelf.meters = Some(Meters::start(&self.tx));
        } else if !metered {
            self.shelf.meters = None;
            self.shelf.sample = None;
        }
        if self.shelf.clock_ids != cfg.clocks {
            self.shelf.clocks = Clocks::new(&cfg.clocks);
            self.shelf.clock_ids = cfg.clocks.clone();
        }
        self.redraw_shelf_bar();
    }

    /// Draws the bar again with the clipboard's newest cards.
    pub(super) fn redraw_shelf_bar(&mut self) {
        if self.shelf.bar.is_none() {
            return;
        }
        let cfg = &self.cfg.current.shelf_bar;
        let max = cfg.cards.clamp(1, 200);
        let dev = self.dev.clone();
        let cards = self.panels.iter_mut().find_map(|p| p.shelf_cards(&dev, max)).unwrap_or_default();
        // The dock shows the network speed: it has moved there, not doubled.
        let on_dock = cfg.speed_on == crate::config::SpeedOn::Taskbar;
        let scene = Scene { cards, meters: self.shelf.sample, show_meters: cfg.meters, show_net: cfg.network && !on_dock, clocks: self.shelf.clocks.faces() };
        let theme = self.cfg.current.active_theme().clone();
        if let Some(b) = &mut self.shelf.bar {
            b.draw(&self.dev, &self.text, &theme, Some(scene));
        }
        self.draw_board();
    }

    pub(super) fn on_meters(&mut self, s: Sample) {
        if self.shelf.sample != Some(s) {
            self.shelf.sample = Some(s);
            self.redraw_shelf_bar();
        }
        self.draw_task_speed();
    }

    /// The taskbar's speed meter: there while it is wanted, on top of the
    /// taskbar and showing the newest numbers.
    pub(super) fn sync_task_speed(&mut self) {
        let cfg = &self.cfg.current.shelf_bar;
        let want = self.shelf.bar.is_some() && cfg.network && cfg.speed_on == crate::config::SpeedOn::Taskbar;
        if !want {
            self.shelf.speed = None;
            return;
        }
        if self.shelf.speed.is_none()
            && let Some(rect) = self.task_speed_rect()
        {
            let scale = self.shelf.bar.as_ref().map_or(1.0, |b| b.screen().1);
            match crate::clipbar::taskspeed::TaskSpeed::open(&self.dev, self.hwnd(), rect, scale) {
                Ok(t) => self.shelf.speed = Some(t),
                Err(e) => log::debug(&format!("taskbar speed failed: {e}")),
            }
        }
        self.draw_task_speed();
    }

    fn task_speed_rect(&self) -> Option<RectI> {
        let (screen, scale) = self.shelf.bar.as_ref()?.screen();
        let (bar, tray) = crate::clipbar::taskspeed::taskbar()?;
        crate::clipbar::taskspeed::place(bar, tray, screen, scale)
    }

    fn draw_task_speed(&mut self) {
        let rect = self.task_speed_rect();
        let Some(t) = &mut self.shelf.speed else { return };
        t.keep_on_top(&self.dev, rect);
        let (up, down) = match self.shelf.sample {
            Some(m) => crate::clipbar::meters::format_pair(m.up, m.down),
            None => ("0.0 KB/s".into(), "0.0 KB/s".into()),
        };
        t.draw(&self.dev, &self.text, &up, &down);
    }

    /// Puts the speed on the taskbar (true) or the shelf bar.
    fn move_speed(&mut self, to_taskbar: bool) {
        let value = if to_taskbar { "\"taskbar\"" } else { "\"shelf\"" };
        match crate::settings::edit::save_key("shelf_bar", "speed_on", value) {
            Ok(cfg) => {
                self.cfg.current = cfg;
                self.sync_task_speed();
                self.redraw_shelf_bar();
            }
            Err(e) => log::debug(&format!("speed not moved: {e}")),
        }
    }

    /// A drag of the speed ends at the pointer: on the other place, it moves.
    fn end_net_drag(&mut self) {
        let Some((from_taskbar, _, moved)) = self.shelf.net_drag.take() else { return };
        unsafe {
            let _ = windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture();
        }
        if !moved {
            return;
        }
        let (x, y) = cursor();
        if from_taskbar {
            let on_bar = self.shelf.bar.as_ref().is_some_and(|b| b.rect.contains(x, y));
            if on_bar {
                self.move_speed(false);
            }
        } else if crate::clipbar::taskspeed::taskbar().is_some_and(|(bar, _)| bar.contains(x, y)) {
            self.move_speed(true);
        }
    }

    fn net_drag_move(&mut self) {
        let (x, y) = cursor();
        if let Some((_, from, moved)) = &mut self.shelf.net_drag
            && !*moved
            && ((x - from.0).pow(2) + (y - from.1).pow(2)) > 64
        {
            *moved = true;
        }
        if self.shelf.net_drag.is_some_and(|d| d.2) {
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::SetCursor(windows::Win32::UI::WindowsAndMessaging::LoadCursorW(None, windows::Win32::UI::WindowsAndMessaging::IDC_SIZEALL).ok());
            }
        }
    }

    /// A mouse message from the taskbar's speed meter.
    pub(super) fn on_speed_message(&mut self, wp: WPARAM) -> LRESULT {
        match wp.0 as u32 {
            WM_LBUTTONDOWN => {
                if let Some(t) = &self.shelf.speed {
                    self.shelf.net_drag = Some((true, cursor(), false));
                    unsafe {
                        windows::Win32::UI::Input::KeyboardAndMouse::SetCapture(t.hwnd);
                    }
                }
            }
            WM_MOUSEMOVE => self.net_drag_move(),
            WM_LBUTTONUP => self.end_net_drag(),
            _ => {}
        }
        LRESULT(0)
    }

    /// The screen's layout changed: the bar asks for its strip again.
    pub(super) fn place_shelf_bar(&mut self) {
        if let Some(b) = &mut self.shelf.bar {
            b.place(&self.dev);
        }
        self.redraw_shelf_bar();
    }

    /// Hidden while a fullscreen app (a game, a video) is in front.
    pub(super) fn shelf_fullscreen(&mut self, on: bool) {
        if let Some(b) = &mut self.shelf.bar {
            b.set_fullscreen(on);
        }
    }

    pub(super) fn shelf_theme(&mut self) {
        let theme = self.cfg.current.active_theme().clone();
        if let Some(b) = &mut self.shelf.bar {
            b.set_theme(&theme);
        }
    }

    /// Runs a clipboard action on the clipboard tab, then shows the result.
    pub(super) fn clip_action(&mut self, a: ClipAction) {
        let hwnd = self.tx.hwnd();
        let action = Action::Clip(a);
        for p in self.panels.iter_mut().filter(|p| p.id() == PanelId::Clipboard) {
            let mut ctx = Ctx { cfg: &self.cfg.current, tx: &self.tx, hwnd, dev: &self.dev };
            p.on_action(&action, &mut ctx);
        }
        self.redraw();
        self.redraw_shelf_bar();
    }

    /// Shows the drop zone above the bar near `pointer` (screen px).
    fn open_drop_zone(&mut self, pointer: (i32, i32)) {
        if self.shelf.zone.is_some() || !self.cfg.current.shelf_bar.drop_zone {
            return;
        }
        let Some(bar) = &self.shelf.bar else { return };
        let (screen, scale) = bar.screen();
        let rect = crate::clipbar::zone::place(Some(bar.rect), pointer, screen, scale);
        let theme = self.cfg.current.active_theme().clone();
        match crate::clipbar::zone::Zone::open(&self.dev, &self.text, &theme, self.tx.clone(), rect, scale) {
            Ok(z) => {
                self.shelf.zone = Some(z);
                unsafe {
                    SetTimer(Some(self.hwnd()), TIMER_ZONE, ZONE_WATCH_MS, None);
                }
            }
            Err(e) => log::debug(&format!("drop zone failed: {e}")),
        }
    }

    fn close_drop_zone(&mut self) {
        self.shelf.zone = None;
        unsafe {
            let _ = KillTimer(Some(self.hwnd()), TIMER_ZONE);
        }
    }

    pub(super) fn on_zone_news(&mut self, news: crate::events::ZoneNews) {
        use crate::events::ZoneNews;
        match news {
            ZoneNews::Touched => self.open_drop_zone(cursor()),
            ZoneNews::Over(on) => {
                let theme = self.cfg.current.active_theme().clone();
                if let Some(z) = &mut self.shelf.zone {
                    z.over = on;
                    z.draw(&self.dev, &self.text, &theme);
                }
            }
            ZoneNews::Dropped => self.close_drop_zone(),
        }
    }

    /// The zone goes once nothing is dragged over it and the button is up.
    pub(super) fn watch_drop_zone(&mut self) {
        let held = unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState(0x01) } as u16 & 0x8000 != 0;
        if self.shelf.zone.as_ref().is_none_or(|z| !z.over && !held) {
            self.close_drop_zone();
        }
    }

    /// Shaking the mouse with its button held brings the drop zone.
    pub(super) fn feel_for_shake(&mut self, pt: POINT) {
        if !self.cfg.current.shelf_bar.drop_zone || self.shelf.bar.is_none() {
            return;
        }
        let held = unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState(0x01) } as u16 & 0x8000 != 0;
        let scale = self.shelf.bar.as_ref().map_or(1.0, |b| b.screen().1);
        if self.shelf.shake.feed(pt.x as f32, held, Self::now_ms(), scale) {
            self.open_drop_zone((pt.x, pt.y));
        }
    }

    /// Opens the clipboard window above the grid button, or closes it.
    pub(super) fn open_clip_window(&mut self) {
        if self.shelf.board.is_some() {
            self.close_clip_window();
            return;
        }
        let Some(bar) = &self.shelf.bar else { return };
        let (screen, scale) = bar.screen();
        let anchor = bar.part_on_screen(Hit::Panel).unwrap_or(RectI { left: screen.right - 40, top: bar.rect.top, right: screen.right, bottom: bar.rect.bottom });
        let work = crate::monitors::work_area(screen).unwrap_or(screen);
        let rect = crate::clipbar::board::place(anchor, RectI { bottom: work.bottom.min(bar.rect.top), ..work }, scale);
        let theme = self.cfg.current.active_theme().clone();
        match crate::clipbar::board::Board::open(&self.dev, &theme, self.hwnd(), rect, scale) {
            Ok(b) => {
                self.shelf.board = Some(b);
                let hwnd = self.tx.hwnd();
                for p in self.panels.iter_mut().filter(|p| p.id() == PanelId::Clipboard) {
                    let mut ctx = Ctx { cfg: &self.cfg.current, tx: &self.tx, hwnd, dev: &self.dev };
                    p.on_open(&mut ctx);
                }
                self.draw_board();
            }
            Err(e) => log::debug(&format!("clipboard window failed: {e}")),
        }
    }

    pub(super) fn close_clip_window(&mut self) {
        let Some(b) = self.shelf.board.take() else { return };
        if let Some(h) = b.before {
            unsafe {
                let _ = SetForegroundWindow(h);
            }
        }
        drop(b);
        // The island may show the same tab: it keeps its state then.
        let island_has_it = self.size == crate::layout::SizeClass::Expanded && self.panels.get(self.active).is_some_and(|p| p.id() == PanelId::Clipboard);
        if !island_has_it {
            let hwnd = self.tx.hwnd();
            for p in self.panels.iter_mut().filter(|p| p.id() == PanelId::Clipboard) {
                let mut ctx = Ctx { cfg: &self.cfg.current, tx: &self.tx, hwnd, dev: &self.dev };
                p.on_close(&mut ctx);
            }
        }
    }

    /// Draws the clipboard window, if open: its title and the clipboard tab.
    pub(super) fn draw_board(&mut self) {
        let Some(b) = &mut self.shelf.board else { return };
        let theme = self.cfg.current.active_theme().clone();
        let (w, h) = b.size_dip();
        let over = b.over_close;
        let panels = &mut self.panels;
        let mut hits = Vec::new();
        let res = crate::ui::painter::draw_on(b.surface(), &self.dev.dwrite, &self.text, &theme, b.scale, |p| {
            crate::clipbar::board::draw_head(p, w, &theme, tr("Clipboard"), over);
            if let Some(cp) = panels.iter_mut().find(|p| p.id() == PanelId::Clipboard) {
                cp.draw(p, crate::clipbar::board::body(w, h), &mut hits);
            }
        });
        if let Err(e) = res {
            log::debug(&format!("clipboard window draw failed: {e}"));
        }
        b.hits = hits;
    }

    /// Runs `f` on the clipboard tab; whether it wants a redraw.
    fn with_clip_panel(&mut self, f: impl FnOnce(&mut dyn crate::panels::Panel, &mut Ctx) -> bool) -> bool {
        let hwnd = self.tx.hwnd();
        let mut ctx = Ctx { cfg: &self.cfg.current, tx: &self.tx, hwnd, dev: &self.dev };
        match self.panels.iter_mut().find(|p| p.id() == PanelId::Clipboard) {
            Some(p) => f(p.as_mut(), &mut ctx),
            None => false,
        }
    }

    /// The clipboard window takes the keyboard while a search is typed,
    /// and gives it back to the app from before once it is done.
    fn board_keyboard(&mut self) {
        let wants = self.panels.iter().find(|p| p.id() == PanelId::Clipboard).is_some_and(|p| p.holds_open());
        let Some(b) = &mut self.shelf.board else { return };
        unsafe {
            if wants && b.before.is_none() {
                b.before = Some(GetForegroundWindow());
                let _ = SetForegroundWindow(b.hwnd);
            } else if !wants && let Some(h) = b.before.take() {
                let _ = SetForegroundWindow(h);
            }
        }
    }

    /// A message from the clipboard window.
    pub(super) fn on_board_message(&mut self, wp: WPARAM, lp: LPARAM) -> LRESULT {
        let msg = (wp.0 & 0xFFFF) as u32;
        let high = (wp.0 >> 16) & 0xFFFF;
        let Some(b) = &mut self.shelf.board else { return LRESULT(0) };
        let (x, y) = b.dip(lp);
        let (w, _) = b.size_dip();
        let on_close = crate::clipbar::board::close_rect(w).contains(x, y);
        match msg {
            WM_MOUSEMOVE => {
                if !b.tracking_leave() {
                    let mut t = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: b.hwnd, dwHoverTime: 0 };
                    unsafe {
                        let _ = TrackMouseEvent(&mut t);
                    }
                }
                let mut redraw = on_close != b.over_close;
                b.over_close = on_close;
                // Pressed on an item and moved: it is dragged out.
                if let Some((px, py, a)) = b.press.clone()
                    && ((x - px).powi(2) + (y - py).powi(2)).sqrt() > DRAG_DIP
                {
                    b.press = None;
                    self.with_clip_panel(|p, ctx| p.on_action(&a, ctx));
                    redraw = true;
                }
                self.with_clip_panel(|p, _| {
                    p.on_hover(x, y);
                    false
                });
                if redraw {
                    self.draw_board();
                }
            }
            WM_MOUSELEAVE => {
                b.left();
                b.over_close = false;
                b.press = None;
                self.draw_board();
            }
            WM_LBUTTONDOWN => {
                b.press = (!on_close).then(|| crate::ui::hit::hit_test(&b.hits, x, y).and_then(|h| crate::ui::hit::drag_out(&h.action)).map(|a| (x, y, a))).flatten();
                if !on_close && self.with_clip_panel(|p, ctx| p.on_press(x, y, ctx)) {
                    self.draw_board();
                }
            }
            WM_LBUTTONUP => {
                if on_close {
                    self.close_clip_window();
                    return LRESULT(0);
                }
                b.press = None;
                let Some(hit) = crate::ui::hit::hit_test(&b.hits, x, y).cloned() else { return LRESULT(0) };
                // Pasting goes to the app worked in, not to this window.
                if matches!(hit.action, Action::Clip(ClipAction::Copy(_)))
                    && let Some(h) = b.before.take()
                {
                    unsafe {
                        let _ = SetForegroundWindow(h);
                    }
                }
                self.with_clip_panel(|p, ctx| p.on_action(&hit.action, ctx));
                self.board_keyboard();
                self.redraw();
                self.redraw_shelf_bar();
            }
            WM_MOUSEWHEEL => {
                let delta = high as u16 as i16 as i32;
                if self.with_clip_panel(|p, _| p.on_wheel(delta)) {
                    self.draw_board();
                }
            }
            WM_CHAR => {
                if let Some(c) = char::from_u32(high as u32)
                    && self.with_clip_panel(|p, ctx| p.on_char(c, ctx))
                {
                    self.board_keyboard();
                    self.draw_board();
                }
            }
            WM_KEYDOWN => {
                let key = windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY(high as u16);
                if self.with_clip_panel(|p, ctx| p.on_key(key, ctx)) {
                    self.board_keyboard();
                    self.draw_board();
                }
            }
            // Another window came to the front: the keyboard is not ours.
            WM_ACTIVATE if high == 0 => b.before = None,
            _ => {}
        }
        LRESULT(0)
    }

    /// A message from the bar's window.
    pub(super) fn on_shelf_message(&mut self, wp: WPARAM, _lp: LPARAM) -> LRESULT {
        let msg = (wp.0 & 0xFFFF) as u32;
        let high = (wp.0 >> 16) & 0xFFFF;
        if self.shelf.bar.is_none() {
            return LRESULT(0);
        }
        let (x, y) = cursor();
        let hit = self.shelf.bar.as_ref().and_then(|b| b.hit(x, y));
        let theme = self.cfg.current.active_theme().clone();
        match msg {
            m if m == crate::events::WM_APP_SHELFBAR_APPBAR => match high {
                // Not the echo of the bar's own question, or the two go
                // round for ever, ten times a second.
                ABN_POSCHANGED if !self.shelf.bar.as_ref().is_some_and(|b| b.is_echo()) => self.place_shelf_bar(),
                // Windows says it per app bar and not always when the app
                // ends (the lock screen): the island's own look decides.
                ABN_FULLSCREENAPP => {}
                _ => {}
            },
            WM_MOUSEMOVE => {
                let hwnd = self.shelf.bar.as_ref().map(|b| b.hwnd);
                if let Some(b) = &mut self.shelf.bar {
                    if let Some(h) = hwnd {
                        let mut t = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: h, dwHoverTime: 0 };
                        b.tracking = unsafe { TrackMouseEvent(&mut t).is_ok() };
                    }
                    if b.hovered() != hit {
                        b.show_hover(hit, &theme);
                        self.shelf.peek = None;
                        unsafe {
                            if matches!(hit, Some(Hit::Card(_))) && self.shelf.press.is_none() {
                                SetTimer(Some(self.hwnd()), TIMER_PEEK, crate::clipbar::peek::DWELL_MS, None);
                            } else {
                                let _ = KillTimer(Some(self.hwnd()), TIMER_PEEK);
                            }
                        }
                    }
                }
                if self.shelf.net_drag.is_some() {
                    self.net_drag_move();
                }
                if let Some((px, py, id)) = self.shelf.press {
                    let s = self.monitor.scale.max(1.0);
                    if (((x - px).pow(2) + (y - py).pow(2)) as f32).sqrt() > DRAG_DIP * s {
                        self.shelf.press = None;
                        self.clip_action(ClipAction::DragStart(id));
                    }
                }
            }
            WM_MOUSELEAVE => {
                if let Some(b) = &mut self.shelf.bar {
                    b.tracking = false;
                    b.show_hover(None, &theme);
                }
                self.hide_shelf_peek();
            }
            WM_LBUTTONDOWN => {
                self.hide_shelf_peek();
                self.shelf.press = match hit {
                    Some(Hit::Card(id)) => Some((x, y, id)),
                    _ => None,
                };
                if hit == Some(Hit::Net)
                    && let Some(b) = &self.shelf.bar
                {
                    self.shelf.net_drag = Some((false, (x, y), false));
                    unsafe {
                        windows::Win32::UI::Input::KeyboardAndMouse::SetCapture(b.hwnd);
                    }
                }
            }
            WM_LBUTTONUP if self.shelf.net_drag.is_some() => self.end_net_drag(),
            WM_LBUTTONUP => {
                let pressed = self.shelf.press.take();
                match hit {
                    Some(Hit::Card(id)) if pressed.is_some_and(|p| p.2 == id) => {
                        let ctrl = unsafe { GetKeyState(VK_CONTROL.0 as i32) } < 0;
                        self.clip_action(if ctrl { ClipAction::Delete(id) } else { ClipAction::Copy(id) });
                    }
                    Some(Hit::Prev | Hit::Next) => {
                        let back = hit == Some(Hit::Prev);
                        if let Some(b) = &mut self.shelf.bar {
                            let page = b.page();
                            b.scroll_by(if back { -page } else { page });
                        }
                        self.redraw_shelf_bar();
                    }
                    Some(Hit::Panel) => self.open_clip_window(),
                    Some(Hit::Settings) => self.open_settings(),
                    _ => {}
                }
            }
            WM_MBUTTONUP => {
                if let Some(Hit::Card(id)) = hit {
                    self.clip_action(ClipAction::Delete(id));
                }
            }
            WM_RBUTTONUP => {
                self.hide_shelf_peek();
                match hit {
                    Some(Hit::Card(id)) => self.card_menu(id),
                    _ => self.bar_menu(),
                }
            }
            WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
                self.hide_shelf_peek();
                let delta = high as u16 as i16 as f32 / 120.0;
                let delta = if msg == WM_MOUSEWHEEL { -delta } else { delta };
                if let Some(b) = &mut self.shelf.bar {
                    b.scroll_by(delta * WHEEL_STEP);
                }
                self.redraw_shelf_bar();
            }
            _ => {}
        }
        LRESULT(0)
    }

    pub(super) fn hide_shelf_peek(&mut self) {
        self.shelf.peek = None;
        unsafe {
            let _ = KillTimer(Some(self.hwnd()), TIMER_PEEK);
            let _ = KillTimer(Some(self.hwnd()), TIMER_PEEK_WATCH);
        }
    }

    /// The pointer left the card (Windows doesn't always say so when it
    /// leaves fast): the preview and the highlight go.
    pub(super) fn watch_shelf_peek(&mut self) {
        let (x, y) = cursor();
        let Some(b) = &mut self.shelf.bar else { return self.hide_shelf_peek() };
        let on = b.hovered().and_then(|h| b.part_on_screen(h)).is_some_and(|r| x >= r.left && x < r.right && y >= r.top && y < r.bottom);
        if !on {
            let theme = self.cfg.current.active_theme().clone();
            let hit = b.hit(x, y);
            b.show_hover(hit, &theme);
            self.hide_shelf_peek();
        }
    }

    /// A card's picture for its preview, decoded once.
    fn peek_picture(&mut self, id: u64, path: &std::path::Path) -> Option<windows::Win32::Graphics::Direct2D::ID2D1Bitmap1> {
        if let Some(i) = self.shelf.peek_pics.iter().position(|(k, _)| *k == id) {
            let hit = self.shelf.peek_pics.remove(i);
            let b = hit.1.clone();
            self.shelf.peek_pics.push(hit);
            return Some(b);
        }
        let bytes = std::fs::read(path).ok()?;
        let b = crate::render::image::decode_art(&self.dev, &bytes, crate::clipbar::peek::PIC_PX).ok()?.bitmap;
        if self.shelf.peek_pics.len() >= PEEK_KEEP {
            self.shelf.peek_pics.remove(0);
        }
        self.shelf.peek_pics.push((id, b.clone()));
        Some(b)
    }

    /// The pointer rested on a card: a larger picture, the whole text, or
    /// the files' names above it. Private items show nothing.
    pub(super) fn show_shelf_peek(&mut self) {
        use crate::clipbar::peek::{Look, Peek, shown_text};
        unsafe {
            let _ = KillTimer(Some(self.hwnd()), TIMER_PEEK);
        }
        let Some(b) = &self.shelf.bar else { return };
        let Some(Hit::Card(id)) = b.hovered() else { return };
        let (Some(card), Some(anchor)) = (b.card(id).cloned(), b.part_on_screen(Hit::Card(id))) else { return };
        let (screen, scale) = b.screen();
        if card.private {
            return;
        }
        let look = match card.kind {
            ClipKind::Image => card.image.as_ref().and_then(|p| self.peek_picture(card.id, p)).map(|b| Look::Picture(b, card.label.clone())),
            ClipKind::Files => Some(Look::Text(shown_text(&card.files.join("\n")))),
            _ => card.text.as_deref().map(|t| Look::Text(shown_text(t))),
        };
        let Some(look) = look else { return };
        let theme = self.cfg.current.active_theme().clone();
        match Peek::open(&self.dev, &self.text, &theme, &look, anchor, screen, scale) {
            Ok(p) => {
                self.shelf.peek = Some(p);
                unsafe {
                    SetTimer(Some(self.hwnd()), TIMER_PEEK_WATCH, PEEK_WATCH_MS, None);
                }
            }
            Err(e) => log::debug(&format!("shelf preview failed: {e}")),
        }
    }

    /// Shows a menu built by `fill` at the pointer; the chosen id (0: none).
    /// The shelf's own menu at the pointer; the chosen line's id, or 0.
    fn shelf_menu(&mut self, lines: &[menu::Line]) -> usize {
        let theme = self.cfg.current.active_theme().clone();
        let Some((screen, scale)) = self.shelf.bar.as_ref().map(|b| b.screen()) else { return 0 };
        // The menu takes the foreground; the app being typed in gets it back.
        let before = unsafe { GetForegroundWindow() };
        let id = menu::pick(&self.dev, &self.text, &theme, lines, cursor(), screen, scale);
        unsafe {
            if !before.is_invalid() && before != self.hwnd() {
                let _ = SetForegroundWindow(before);
            }
        }
        id
    }

    /// Right-click on the bar but not a card: the clipboard window, clearing,
    /// Settings and Exit.
    fn bar_menu(&mut self) {
        let chosen = self.shelf_menu(&[
            menu::item('\u{E77F}', tr("Open clipboard"), ID_PANEL),
            menu::item('\u{E74D}', tr("Clear history (keeps pinned)"), ID_CLEAR),
            menu::Line::Rule,
            menu::item('\u{E713}', tr("Settings"), ID_SETTINGS),
            menu::item('\u{E8BB}', tr("Exit"), ID_EXIT),
        ]);
        match chosen {
            ID_PANEL => self.open_clip_window(),
            ID_CLEAR => self.clip_action(ClipAction::ClearNow),
            ID_SETTINGS => self.open_settings(),
            ID_EXIT => unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::PostMessageW(Some(self.hwnd()), crate::events::WM_APP_QUIT, WPARAM(0), LPARAM(0));
            },
            _ => {}
        }
    }

    /// Right-click on a card: pin, copy, transform, delete.
    fn card_menu(&mut self, id: u64) {
        let Some(card) = self.shelf.bar.as_ref().and_then(|b| b.card(id)).cloned() else { return };
        let mut lines = vec![
            menu::item(if card.pinned { '\u{E77A}' } else { '\u{E718}' }, if card.pinned { tr("Unpin") } else { tr("Pin") }, ID_PIN),
            menu::item('\u{E8C8}', tr("Copy without pasting"), ID_COPY),
        ];
        if card.text.is_some() {
            lines.push(menu::item('\u{E8AB}', tr("Transform and paste"), ID_TRANSFORM_MENU));
        }
        lines.push(menu::Line::Rule);
        lines.push(menu::item('\u{E74D}', tr("Delete"), ID_DELETE));
        lines.push(menu::item('\u{E894}', tr("Clear history (keeps pinned)"), ID_CLEAR));
        let mut chosen = self.shelf_menu(&lines);
        if chosen == ID_TRANSFORM_MENU {
            let subs: Vec<menu::Line> = transform::ALL.iter().enumerate().map(|(i, (_, name))| menu::item('\u{E8AB}', tr(name), ID_TRANSFORM + i)).collect();
            chosen = self.shelf_menu(&subs);
        }
        match chosen {
            ID_PIN => self.clip_action(ClipAction::Pin(id, !card.pinned)),
            ID_DELETE => self.clip_action(ClipAction::Delete(id)),
            ID_CLEAR => self.clip_action(ClipAction::ClearNow),
            ID_COPY => {
                // Copy back without the paste: put it on the clipboard only.
                if let Some(t) = &card.text {
                    if let Err(e) = watch::write(self.hwnd(), Payload::Text(t)) {
                        log::debug(&format!("shelf copy failed: {e}"));
                    }
                } else {
                    let paste = self.cfg.current.clipboard.paste_on_click;
                    self.cfg.current.clipboard.paste_on_click = false;
                    self.clip_action(ClipAction::Copy(id));
                    self.cfg.current.clipboard.paste_on_click = paste;
                }
            }
            n if (ID_TRANSFORM..ID_TRANSFORM + transform::ALL.len()).contains(&n) => {
                let t: Transform = transform::ALL[n - ID_TRANSFORM].0;
                if let Some(text) = &card.text {
                    self.paste_text(&transform::apply(t, text));
                }
            }
            _ => {}
        }
    }

    /// Puts `text` on the clipboard and pastes it where the user is typing.
    fn paste_text(&mut self, text: &str) {
        if let Err(e) = watch::write(self.hwnd(), Payload::Text(text)) {
            log::debug(&format!("shelf paste failed: {e}"));
            return;
        }
        let (fg, class) = watch::foreground();
        if watch::should_paste(self.cfg.current.clipboard.paste_on_click, class.as_deref(), fg == self.hwnd()) {
            watch::send_paste();
        }
    }
}
