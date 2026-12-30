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
use crate::clipbar::{Ghost, Group, Hit, Scene, ShelfBar, menu};
use crate::config::{Side, SpeedOn};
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
/// Opens a closed line the pointer rests on, and closes it once it has left.
pub const TIMER_SLIM: usize = 44;
/// Watches the smart shelf, to let it go.
pub const TIMER_SMART: usize = 45;
/// Frames of the drop pill, while something is dragged over the bar.
pub const TIMER_DROP: usize = 46;
const DROP_FRAME_MS: u32 = 33;
/// Often, so a quick click elsewhere is seen; only while it shows.
const SMART_WATCH_MS: u32 = 40;
/// The pointer off it this long (ms), it goes.
const SMART_AWAY_MS: u64 = 3000;
/// How long the pointer rests on the line before it opens, and how often an
/// open one looks whether the pointer has gone (ms).
const SLIM_DWELL_MS: u32 = 160;
const SLIM_WATCH_MS: u32 = 300;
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
const ID_TO_TASKBAR: usize = 9;
const ID_HIDE: usize = 10;

/// Meters, clocks or speed being dragged: from the bar or Windows' taskbar.
#[derive(Clone, Copy)]
struct GroupDrag {
    group: Group,
    from_taskbar: bool,
    start: (i32, i32),
    moved: bool,
    /// How far into the group the pointer took hold (DIP).
    grab: f32,
}

#[derive(Default)]
pub struct ShelfState {
    bar: Option<ShelfBar>,
    meters: Option<Meters>,
    sample: Option<Sample>,
    clocks: Clocks,
    clock_ids: Vec<String>,
    clock_tags: std::collections::BTreeMap<String, String>,
    /// A card pressed: where (screen px) and which; set to `None` once dragged.
    press: Option<(i32, i32, u64)>,
    peek: Option<crate::clipbar::peek::Peek>,
    /// The drop zone, while something is dragged.
    zone: Option<crate::clipbar::zone::Zone>,
    shake: crate::clipbar::zone::Shake,
    /// The newest copies under the text cursor.
    smart: Option<crate::clipbar::smart::Smart>,
    /// The clipboard window stands in for the bar: the bar is a line at the
    /// right until the window's grid button brings it back.
    board_mode: bool,
    /// Shift twice, while the bar or the smart shelf is there.
    shifts: Option<crate::clipbar::shifts::Shifts>,
    /// Shift twice opened it: it stays until Shift twice again (the solid
    /// bar), or doesn't go just for the pointer being away (the smart shelf).
    pinned: bool,
    /// Where the left button last went down in another app, and its window.
    last_click: Option<(i32, i32, isize)>,
    /// The drop shelf at a side of the screen, while it holds or waits.
    dropshelf: Option<crate::clipbar::dropshelf::DropShelf>,
    /// Meters and speed on Windows' taskbar, when they are kept there.
    task: Vec<crate::clipbar::taskspeed::TaskSpeed>,
    /// A fullscreen app is in front: everything of the bar's hides.
    fullscreen: bool,
    /// Looks the open line has found the pointer away from it.
    slim_away: u8,
    /// Meters, clocks or speed being dragged.
    drag: Option<GroupDrag>,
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
            self.shelf.shifts = None;
            if self.shelf.bar.take().is_some() {
                unsafe {
                    let _ = KillTimer(Some(self.hwnd()), TIMER_SHELF);
                }
            }
            self.shelf.meters = None;
            self.shelf.sample = None;
            self.shelf.task.clear();
            return;
        }
        let theme = self.cfg.current.active_theme().clone();
        // The smart shelf brings the copies where the typing is: the bar
        // itself is not wanted then, but its meters on the taskbar are.
        if cfg.smart && self.shelf.bar.take().is_some() {
            unsafe {
                let _ = KillTimer(Some(self.hwnd()), TIMER_SHELF);
            }
        }
        match &mut self.shelf.bar {
            _ if cfg.smart => {}
            Some(b) => {
                b.set_theme(&theme, cfg.transparent);
                let mode = self.shelf.board_mode;
                b.set_line(&self.dev, self.cfg.current.island.collapsed_w, if mode { crate::config::CardsAlign::Right } else { cfg.line_align });
                b.set_slim(&self.dev, cfg.solid || mode);
                b.set_height(&self.dev, cfg.height_dip());
                b.set_rounded(cfg.rounded);
                b.align = cfg.align;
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
        // Shift twice brings the clipboard window, the solid bar or the
        // smart shelf, while one of them is on.
        if self.shelf.bar.is_none() && !cfg.smart {
            self.shelf.shifts = None;
        } else if self.shelf.shifts.is_none() {
            match crate::clipbar::shifts::Shifts::start(self.tx.clone()) {
                Ok(s) => self.shelf.shifts = Some(s),
                Err(e) => log::debug(&format!("shift keys: {e}")),
            }
        }
        self.sync_task_speed();
        let metered = cfg.meters || cfg.network;
        if metered && self.shelf.meters.is_none() {
            self.shelf.meters = Some(Meters::start(&self.tx));
        } else if !metered {
            self.shelf.meters = None;
            self.shelf.sample = None;
        }
        let ids: Vec<String> = if cfg.show_clocks { cfg.clocks.iter().take(crate::clipbar::clocks::MOST).cloned().collect() } else { Vec::new() };
        if self.shelf.clock_ids != ids || self.shelf.clock_tags != cfg.clock_tags {
            self.shelf.clocks = Clocks::new(&ids, &cfg.clock_tags);
            self.shelf.clock_ids = ids;
            self.shelf.clock_tags = cfg.clock_tags.clone();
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
        // What is on Windows' taskbar has moved there, not doubled.
        let shown = |g: &Group| match g {
            Group::Meters => cfg.meters && cfg.meters_on == SpeedOn::Shelf,
            Group::Net => cfg.network && cfg.speed_on == SpeedOn::Shelf,
            Group::Clocks => true,
        };
        let (left, right) = crate::clipbar::ends(&cfg.left, &cfg.right);
        let scene = Scene {
            cards,
            meters: self.shelf.sample,
            clocks: self.shelf.clocks.faces(),
            left: left.into_iter().filter(shown).collect(),
            right: right.into_iter().filter(shown).collect(),
            pills: cfg.pills,
            transparent: cfg.transparent,
        };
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

    /// Meters and speed on Windows' taskbar: there while they are wanted,
    /// on top of the taskbar and showing the newest numbers.
    pub(super) fn sync_task_speed(&mut self) {
        let cfg = &self.cfg.current.shelf_bar;
        let on_bar = self.shelf.bar.is_some();
        let want: Vec<Group> = [(Group::Meters, cfg.meters && cfg.meters_on == SpeedOn::Taskbar), (Group::Net, cfg.network && cfg.speed_on == SpeedOn::Taskbar)]
            .into_iter()
            .filter(|(_, on)| *on && on_bar)
            .map(|(g, _)| g)
            .collect();
        self.shelf.task.retain(|t| want.contains(&t.group));
        for g in want {
            if self.shelf.task.iter().any(|t| t.group == g) {
                continue;
            }
            let Some(rect) = self.task_rect(g) else { continue };
            let scale = self.shelf.bar.as_ref().map_or(1.0, |b| b.screen().1);
            match crate::clipbar::taskspeed::TaskSpeed::open(&self.dev, self.hwnd(), g, rect, scale) {
                Ok(t) => self.shelf.task.push(t),
                Err(e) => log::debug(&format!("taskbar meter failed: {e}")),
            }
        }
        self.draw_task_speed();
    }

    /// Where a group's window goes on Windows' taskbar: its end, and after
    /// the meters when both are at the same end.
    fn task_rect(&self, g: Group) -> Option<RectI> {
        let cfg = &self.cfg.current.shelf_bar;
        let (screen, scale) = self.shelf.bar.as_ref()?.screen();
        let (bar, tray) = crate::clipbar::taskspeed::taskbar()?;
        let side = if g == Group::Meters { cfg.meters_side } else { cfg.speed_side };
        let both = cfg.meters && cfg.meters_on == SpeedOn::Taskbar && cfg.network && cfg.speed_on == SpeedOn::Taskbar && cfg.meters_side == cfg.speed_side;
        // Meters first from the end, then the speed beside them.
        let slot = usize::from(both && ((g == Group::Net) == (side == Side::Left)));
        crate::clipbar::taskspeed::place(bar, tray, screen, scale, side, slot)
    }

    fn draw_task_speed(&mut self) {
        // Hidden over a fullscreen app, as Windows' taskbar itself is.
        let full = self.shelf.fullscreen;
        let rects: Vec<Option<RectI>> = self.shelf.task.iter().map(|t| if full { None } else { self.task_rect(t.group) }).collect();
        let m = self.shelf.sample.unwrap_or_default();
        for (t, rect) in self.shelf.task.iter_mut().zip(rects) {
            t.keep_on_top(&self.dev, rect);
            let (a, b) = match t.group {
                Group::Meters => (format!("CPU {}%", m.cpu), format!("RAM {}%", m.ram)),
                _ => {
                    let (up, down) = crate::clipbar::meters::format_pair(m.up, m.down);
                    (format!("\u{2191} {up}"), format!("\u{2193} {down}"))
                }
            };
            t.draw(&self.dev, &self.text, &a, &b);
        }
    }

    /// Saves where things stand after a drag, and shows it.
    fn save_shelf_keys(&mut self, keys: &[(&str, String)]) {
        let pairs: Vec<(&str, &str)> = keys.iter().map(|(k, v)| (*k, v.as_str())).collect();
        match crate::settings::edit::save_keys("shelf_bar", &pairs) {
            Ok(cfg) => {
                self.cfg.current = cfg;
                self.sync_task_speed();
                self.redraw_shelf_bar();
            }
            Err(e) => log::debug(&format!("shelf bar: not moved: {e}")),
        }
    }

    fn start_group_drag(&mut self, group: Group, from_taskbar: bool, capture: windows::Win32::Foundation::HWND) {
        let at = cursor();
        // How far into the group the pointer took hold, so it doesn't jump.
        let grab = match &self.shelf.bar {
            Some(b) if !from_taskbar => {
                let (left, s) = b.origin();
                b.group_start(group).map_or(10.0, |gx| (at.0 - left) as f32 / s - gx)
            }
            _ => 20.0,
        };
        self.shelf.drag = Some(GroupDrag { group, from_taskbar, start: at, moved: false, grab });
        unsafe {
            windows::Win32::UI::Input::KeyboardAndMouse::SetCapture(capture);
        }
    }

    /// The pointer moved during a drag: the ghost follows it, and the bar
    /// opens a gap where it would land.
    fn group_drag_move(&mut self) {
        let (x, y) = cursor();
        let Some(d) = &mut self.shelf.drag else { return };
        if !d.moved && ((x - d.start.0).pow(2) + (y - d.start.1).pow(2)) > 36 {
            d.moved = true;
        }
        if !d.moved {
            return;
        }
        let d = *d;
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::SetCursor(windows::Win32::UI::WindowsAndMessaging::LoadCursorW(None, windows::Win32::UI::WindowsAndMessaging::IDC_SIZEALL).ok());
        }
        let Some(b) = &mut self.shelf.bar else { return };
        // Over the bar, or a little above it: it lands on the bar.
        let r = b.rect;
        let near = x >= r.left && x < r.right && y >= r.top - r.height() && y < r.bottom;
        let (spot, xd) = b.spot_at(x, d.group);
        let ghost = Ghost { group: d.group, x: xd, grab: d.grab, spot: near.then_some(spot) };
        if b.ghost != Some(ghost) {
            b.ghost = Some(ghost);
            self.redraw_shelf_bar();
        }
    }

    /// A drag ends at the pointer: on the bar the group takes its new place;
    /// on Windows' taskbar meters and speed go to the end nearer the pointer.
    fn end_group_drag(&mut self) {
        let Some(d) = self.shelf.drag.take() else { return };
        unsafe {
            let _ = windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture();
        }
        let spot = self.shelf.bar.as_mut().and_then(|b| b.ghost.take()).and_then(|g| g.spot);
        if !d.moved {
            self.redraw_shelf_bar();
            return;
        }
        let (x, y) = cursor();
        let cfg = self.cfg.current.shelf_bar.clone();
        let on_key = if d.group == Group::Meters { "meters_on" } else { "speed_on" };
        let side_key = if d.group == Group::Meters { "meters_side" } else { "speed_side" };
        if let Some((side, at)) = spot {
            let (l, r) = crate::clipbar::ends(&cfg.left, &cfg.right);
            let (l, r) = crate::clipbar::moved(&l, &r, d.group, side, at);
            let names = |v: Vec<Group>| crate::settings::edit::toml_array(&v.into_iter().map(|g| g.name().to_string()).collect::<Vec<_>>());
            let mut keys = vec![("left", names(l)), ("right", names(r))];
            if d.group.travels() {
                keys.push((on_key, "\"shelf\"".into()));
            }
            self.save_shelf_keys(&keys);
        } else if d.group.travels()
            && let Some((bar, _)) = crate::clipbar::taskspeed::taskbar()
            && bar.contains(x, y)
        {
            let side = if x < bar.left + bar.width() / 2 { "\"left\"" } else { "\"right\"" };
            self.save_shelf_keys(&[(on_key, "\"taskbar\"".into()), (side_key, side.into())]);
        } else {
            self.redraw_shelf_bar();
        }
    }

    /// A mouse message from a meter on Windows' taskbar.
    pub(super) fn on_speed_message(&mut self, wp: WPARAM) -> LRESULT {
        let which = Group::ALL.get((wp.0 >> 16) & 0xFF).copied().unwrap_or(Group::Net);
        match (wp.0 & 0xFFFF) as u32 {
            WM_LBUTTONDOWN => {
                if let Some(t) = self.shelf.task.iter().find(|t| t.group == which) {
                    let h = t.hwnd;
                    self.start_group_drag(which, true, h);
                }
            }
            WM_MOUSEMOVE => self.group_drag_move(),
            WM_LBUTTONUP => self.end_group_drag(),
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
        if self.shelf.fullscreen != on {
            self.shelf.fullscreen = on;
            self.draw_task_speed();
        }
    }

    pub(super) fn shelf_theme(&mut self) {
        let theme = self.cfg.current.active_theme().clone();
        let transparent = self.cfg.current.shelf_bar.transparent;
        if let Some(b) = &mut self.shelf.bar {
            b.set_theme(&theme, transparent);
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
            ZoneNews::BarOver(on) => self.set_drop_pill(on),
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

    /// A pill to drop on among the bar's cards, while something that can
    /// be dropped is over the bar. A closed line opens for it.
    fn set_drop_pill(&mut self, on: bool) {
        let on = on && self.cfg.current.shelf_bar.drop_zone;
        let hwnd = self.hwnd();
        let Some(b) = &mut self.shelf.bar else { return };
        if on == b.drop_since.is_some() {
            return;
        }
        b.drop_since = on.then(std::time::Instant::now);
        if on && b.is_line() {
            b.set_open(&self.dev, true);
            self.shelf.slim_away = 0;
            unsafe {
                SetTimer(Some(hwnd), TIMER_SLIM, SLIM_WATCH_MS, None);
            }
        }
        unsafe {
            if on {
                SetTimer(Some(hwnd), TIMER_DROP, DROP_FRAME_MS, None);
            } else {
                let _ = KillTimer(Some(hwnd), TIMER_DROP);
            }
        }
        self.redraw_shelf_bar();
    }

    /// The pill's next frame; it goes if the drag ended without a word.
    pub(super) fn animate_drop_pill(&mut self) {
        use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
        let held = unsafe { GetAsyncKeyState(0x01) as u16 & 0x8000 != 0 || GetAsyncKeyState(0x02) as u16 & 0x8000 != 0 };
        let showing = self.shelf.bar.as_ref().is_some_and(|b| b.drop_since.is_some());
        if !held || !showing {
            self.set_drop_pill(false);
            unsafe {
                let _ = KillTimer(Some(self.hwnd()), TIMER_DROP);
            }
            return;
        }
        let theme = self.cfg.current.active_theme().clone();
        if let Some(b) = &mut self.shelf.bar {
            b.draw(&self.dev, &self.text, &theme, None);
        }
    }

    /// The zone goes once nothing is dragged over it and the button is up.
    pub(super) fn watch_drop_zone(&mut self) {
        let held = unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState(0x01) } as u16 & 0x8000 != 0;
        if self.shelf.zone.as_ref().is_none_or(|z| !z.over && !held) {
            self.close_drop_zone();
        }
    }

    /// Opens the line the pointer rests on; closes an open one the pointer
    /// has left, unless something on it is still pressed or dragged.
    pub(super) fn watch_slim(&mut self) {
        let (x, y) = cursor();
        let busy = self.shelf.press.is_some() || self.shelf.drag.is_some() || self.shelf.bar.as_ref().is_some_and(|b| b.drop_since.is_some() || !b.chosen.is_empty());
        let Some(b) = &mut self.shelf.bar else {
            unsafe {
                let _ = KillTimer(Some(self.hwnd()), TIMER_SLIM);
            }
            return;
        };
        let r = b.rect;
        // A little room around it, so the edge doesn't flicker.
        let near = x >= r.left - 2 && x < r.right + 2 && y >= r.top - 4 && y < r.bottom + 4;
        // The clipboard window stands in for the bar: resting on the line
        // brings the window back, open until its × or grid button.
        if self.shelf.board_mode && b.is_line() {
            unsafe {
                let _ = KillTimer(Some(self.hwnd()), TIMER_SLIM);
            }
            if near && self.shelf.board.is_none() {
                self.open_clip_window();
            }
            return;
        }
        let stop = if b.is_line() {
            if near {
                b.set_open(&self.dev, true);
                self.shelf.slim_away = 0;
                unsafe {
                    SetTimer(Some(self.hwnd()), TIMER_SLIM, SLIM_WATCH_MS, None);
                }
                self.redraw_shelf_bar();
                false
            } else {
                true
            }
        } else if !b.is_open() {
            true
        } else if near || busy || self.shelf.pinned {
            self.shelf.slim_away = 0;
            false
        } else {
            self.shelf.slim_away += 1;
            if self.shelf.slim_away >= 2 {
                b.set_open(&self.dev, false);
                self.hide_shelf_peek();
                self.redraw_shelf_bar();
                true
            } else {
                false
            }
        };
        if stop {
            unsafe {
                let _ = KillTimer(Some(self.hwnd()), TIMER_SLIM);
            }
        }
    }

    /// Shaking the mouse with its button held brings the drop shelf, or
    /// the drop zone above the bar when the shelf is off.
    pub(super) fn feel_for_shake(&mut self, pt: POINT) {
        let shelf_on = self.cfg.current.drop_shelf.enabled;
        let zone_on = self.cfg.current.shelf_bar.drop_zone && self.shelf.bar.is_some();
        let smart_on = self.cfg.current.shelf_bar.smart;
        if !shelf_on && !zone_on && !smart_on {
            return;
        }
        let held = unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState(0x01) } as u16 & 0x8000 != 0;
        let scale = screen_at(pt).map_or(1.0, |m| m.scale);
        if smart_on && held {
            let fg = unsafe { GetForegroundWindow() };
            if fg != self.hwnd() && self.shelf.smart.as_ref().is_none_or(|s| s.hwnd != fg) {
                self.shelf.last_click = Some((pt.x, pt.y, fg.0 as isize));
            }
        }
        // The smart shelf comes with Shift twice, not a shake: shaking
        // the mouse is for things being dragged.
        if !shelf_on && !zone_on {
            return;
        }
        // Shaken, but nothing was dropped on it: it goes with the button.
        if !held && self.shelf.dropshelf.as_ref().is_some_and(|s| s.held.is_empty() && !s.over) {
            self.close_drop_shelf();
        }
        // A window being moved by its title is no drag of something to drop.
        if self.shelf.shake.feed(pt.x as f32, held, Self::now_ms(), scale) && !window_moving() {
            if shelf_on {
                self.open_drop_shelf(pt);
            } else {
                self.open_drop_zone((pt.x, pt.y));
            }
        }
    }

    /// Shows the newest copies by the text cursor of the app in front, or
    /// by the pointer when it has none.
    fn open_smart(&mut self, pt: POINT) {
        let (fg, class) = watch::foreground();
        if fg.is_invalid() || fg == self.hwnd() || !watch::should_paste(true, class.as_deref(), false) {
            return;
        }
        let n = self.cfg.current.shelf_bar.smart_items.clamp(3, crate::clipbar::smart::MOST);
        let dev = self.dev.clone();
        let cards = self.panels.iter_mut().find_map(|p| p.shelf_cards(&dev, n)).unwrap_or_default();
        if cards.is_empty() {
            return;
        }
        let scale = screen_at(pt).map_or(1.0, |m| m.scale);
        // The gesture alone brings it: by the text cursor when there is
        // one, else where the pointer is.
        let half = (12.0 * scale) as i32;
        let at_pointer = RectI { left: pt.x, top: pt.y - half, right: pt.x + 1, bottom: pt.y + half };
        let anchor = match crate::clipbar::smart::caret((pt.x, pt.y), scale) {
            Some(caret) => {
                let click = self.shelf.last_click.filter(|c| c.2 == fg.0 as isize).map(|c| (c.0, c.1));
                crate::clipbar::smart::near_click(caret, click, scale)
            }
            None => at_pointer,
        };
        let Some(m) = screen_at(POINT { x: anchor.left, y: anchor.top }) else { return };
        let work = crate::monitors::work_area(m.rect).unwrap_or(m.rect);
        let rect = crate::clipbar::smart::place(anchor, work, cards.len(), m.scale);
        let theme = self.cfg.current.active_theme().clone();
        match crate::clipbar::smart::Smart::open(&self.dev, &theme, self.hwnd(), cards, rect, m.scale, fg, Self::now_ms()) {
            Ok(mut s) => {
                s.draw(&self.dev, &self.text, &theme);
                // Forget clicks from before it came.
                for k in [0x01, 0x02, 0x04, 0x1B] {
                    unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState(k) };
                }
                self.shelf.smart = Some(s);
                unsafe {
                    SetTimer(Some(self.hwnd()), TIMER_SMART, SMART_WATCH_MS, None);
                }
            }
            Err(e) => log::debug(&format!("smart shelf failed: {e}")),
        }
    }

    pub(super) fn close_smart(&mut self) {
        self.shelf.smart = None;
        self.shelf.pinned = false;
        unsafe {
            let _ = KillTimer(Some(self.hwnd()), TIMER_SMART);
        }
    }

    /// The smart shelf goes when the typing goes elsewhere, the pointer
    /// leaves it, or it was never wanted.
    pub(super) fn watch_smart(&mut self) {
        let Some(s) = &mut self.shelf.smart else {
            return self.close_smart();
        };
        // Its right-click menu is up: the list stays beside it.
        if s.menu {
            return;
        }
        let (x, y) = cursor();
        let (fg, _) = watch::foreground();
        let r = s.rect;
        let on_it = x >= r.left && x < r.right && y >= r.top && y < r.bottom;
        s.away = if on_it { 0 } else { s.away.saturating_add(1) };
        // A click anywhere else, or Escape, lets it go.
        // The low bit also catches a click quicker than one look.
        let down = |k: i32| unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState(k) } as u16 & 0x8001 != 0;
        let clicked_away = !on_it && (down(0x01) || down(0x02) || down(0x04));
        if clicked_away || down(0x1B) {
            return self.close_smart();
        }
        // The pointer off it for a few seconds: not wanted.
        let away = s.away as u64 * SMART_WATCH_MS as u64 >= SMART_AWAY_MS && !self.shelf.pinned;
        if fg != s.target || away {
            self.close_smart();
        }
    }

    pub(super) fn on_smart_message(&mut self, wp: WPARAM, lp: LPARAM) -> LRESULT {
        let msg = (wp.0 & 0xFFFF) as u32;
        let Some(s) = &mut self.shelf.smart else { return LRESULT(0) };
        let (x, y) = s.dip(lp);
        let row = crate::clipbar::smart::row_at(y, s.cards.len());
        match msg {
            WM_MOUSEMOVE => {
                s.visited = true;
                if !s.tracking {
                    let mut t = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: s.hwnd, dwHoverTime: 0 };
                    s.tracking = unsafe { TrackMouseEvent(&mut t).is_ok() };
                }
                if s.hover != row {
                    s.hover = row;
                    let theme = self.cfg.current.active_theme().clone();
                    s.draw(&self.dev, &self.text, &theme);
                }
            }
            WM_MOUSELEAVE => {
                s.tracking = false;
                s.hover = None;
                let theme = self.cfg.current.active_theme().clone();
                s.draw(&self.dev, &self.text, &theme);
            }
            WM_RBUTTONUP => {
                // The same menu as on the bar, with the list kept beside it;
                // it goes once something is chosen.
                let card = row.and_then(|i| s.cards.get(i)).cloned();
                s.menu = true;
                let chosen = match card {
                    Some(c) => self.menu_for_card(c),
                    None => {
                        self.bar_menu();
                        1
                    }
                };
                if chosen != 0 {
                    self.close_smart();
                } else if let Some(s) = &mut self.shelf.smart {
                    s.menu = false;
                    s.away = 0;
                    s.hover = None;
                    // The click that closed the menu is no click away.
                    for k in [0x01, 0x02, 0x04, 0x1B] {
                        unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState(k) };
                    }
                    let theme = self.cfg.current.active_theme().clone();
                    s.draw(&self.dev, &self.text, &theme);
                }
            }
            WM_LBUTTONUP => {
                let id = row.and_then(|i| s.cards.get(i)).map(|c| c.id);
                let (all, none) = s.bar.map_or((false, false), |(a, n)| (a.contains(x, y), n.contains(x, y)));
                if all {
                    let chosen = std::mem::take(&mut s.chosen);
                    self.close_smart();
                    self.clip_action(ClipAction::PasteAll(chosen));
                    return LRESULT(0);
                }
                // Shift and a click choose; the list stays for more.
                let choosing = id.filter(|_| crate::clipbar::shifts::held_to_choose());
                if none || choosing.is_some() || (id.is_none() && !s.chosen.is_empty()) {
                    match choosing {
                        Some(id) => crate::clipboard::panel::choose(&mut s.chosen, id),
                        None if none => s.chosen.clear(),
                        None => return LRESULT(0),
                    }
                    let theme = self.cfg.current.active_theme().clone();
                    s.draw(&self.dev, &self.text, &theme);
                    self.shelf.pinned = true;
                    return LRESULT(0);
                }
                self.close_smart();
                if let Some(id) = id {
                    // Pasted where the words go, whatever the click setting.
                    let paste = self.cfg.current.clipboard.paste_on_click;
                    self.cfg.current.clipboard.paste_on_click = true;
                    self.clip_action(ClipAction::Copy(id));
                    self.cfg.current.clipboard.paste_on_click = paste;
                }
            }
            _ => {}
        }
        LRESULT(0)
    }

    /// Opens the drop shelf at the chosen side of the screen under `pt`.
    fn open_drop_shelf(&mut self, pt: POINT) {
        if self.shelf.dropshelf.is_some() {
            return;
        }
        let Some(m) = screen_at(pt) else { return };
        let work = crate::monitors::work_area(m.rect).unwrap_or(m.rect);
        let right = self.cfg.current.drop_shelf.side == crate::config::Side::Right;
        let rect = crate::clipbar::dropshelf::place(work, right, m.scale);
        let theme = self.cfg.current.active_theme().clone();
        match crate::clipbar::dropshelf::DropShelf::open(&self.dev, &theme, self.hwnd(), self.tx.clone(), rect, m.scale) {
            Ok(mut s) => {
                s.draw(&self.dev, &self.text, &theme);
                self.shelf.dropshelf = Some(s);
            }
            Err(e) => log::debug(&format!("drop shelf failed: {e}")),
        }
    }

    pub(super) fn close_drop_shelf(&mut self) {
        self.shelf.dropshelf = None;
    }

    fn draw_drop_shelf(&mut self) {
        let theme = self.cfg.current.active_theme().clone();
        if let Some(s) = &mut self.shelf.dropshelf {
            s.draw(&self.dev, &self.text, &theme);
        }
    }

    pub(super) fn on_drop_shelf_over(&mut self, on: bool) {
        if let Some(s) = &mut self.shelf.dropshelf {
            s.over = on;
        }
        self.draw_drop_shelf();
    }

    pub(super) fn on_drop_shelf_drop(&mut self, files: Vec<String>, text: Option<String>) {
        if let Some(s) = &mut self.shelf.dropshelf {
            s.over = false;
            s.held.add(files, text);
        }
        self.draw_drop_shelf();
    }

    /// A mouse message from the drop shelf.
    pub(super) fn on_drop_shelf_message(&mut self, wp: WPARAM, lp: LPARAM) -> LRESULT {
        use crate::clipbar::dropshelf::{DRAG_DIP, close_rect};
        let msg = (wp.0 & 0xFFFF) as u32;
        let Some(s) = &mut self.shelf.dropshelf else { return LRESULT(0) };
        let (x, y) = s.dip(lp);
        let on_close = !s.held.is_empty() && close_rect().contains(x, y);
        match msg {
            WM_MOUSEMOVE => {
                if !s.tracking {
                    let mut t = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: s.hwnd, dwHoverTime: 0 };
                    s.tracking = unsafe { TrackMouseEvent(&mut t).is_ok() };
                }
                let redraw = on_close != s.over_close;
                s.over_close = on_close;
                if let Some((px, py)) = s.press
                    && ((x - px).powi(2) + (y - py).powi(2)).sqrt() > DRAG_DIP
                {
                    s.press = None;
                    self.drag_out_of_drop_shelf();
                    return LRESULT(0);
                }
                if redraw {
                    self.draw_drop_shelf();
                }
            }
            WM_MOUSELEAVE => {
                s.tracking = false;
                s.over_close = false;
                s.press = None;
                self.draw_drop_shelf();
            }
            WM_LBUTTONDOWN => {
                s.press = (!on_close && !s.held.is_empty()).then_some((x, y));
            }
            WM_LBUTTONUP => {
                s.press = None;
                if on_close {
                    self.close_drop_shelf();
                }
            }
            _ => {}
        }
        LRESULT(0)
    }

    /// Everything on the drop shelf goes out in one drag; once it has
    /// landed somewhere the shelf goes.
    fn drag_out_of_drop_shelf(&mut self) {
        use crate::clipboard::dragout::{self, DragPayload};
        use windows::Win32::System::Ole::DROPEFFECT_COPY;
        let Some(s) = &self.shelf.dropshelf else { return };
        let held = s.held.clone();
        let allowed = if self.cfg.current.drop_shelf.moves { dragout::MOVE } else { DROPEFFECT_COPY };
        let text = held.text_out();
        let done = if held.files.is_empty() { dragout::drag(DragPayload::Text(&text), DROPEFFECT_COPY) } else { dragout::drag(DragPayload::Files(&held.files), allowed) };
        let Some(s) = &mut self.shelf.dropshelf else { return };
        match done {
            Ok(Some(e)) if e.0 != 0 => {
                self.close_drop_shelf();
                return;
            }
            // Explorer moves files itself and says nothing was done.
            Ok(_) => s.held.forget_missing(|p| std::path::Path::new(p).exists()),
            Err(e) => log::debug(&format!("drop shelf drag failed: {e}")),
        }
        if s.held.is_empty() {
            self.close_drop_shelf();
        } else {
            self.draw_drop_shelf();
        }
    }

    /// Opens the clipboard window above the grid button, or closes it.
    pub(super) fn open_clip_window(&mut self) {
        if let Some(b) = &self.shelf.board {
            let was = b.which;
            self.close_clip_window();
            if was == PanelId::Clipboard {
                return;
            }
        }
        let Some(bar) = &self.shelf.bar else { return };
        let (screen, scale) = bar.screen();
        let anchor = bar.part_on_screen(Hit::Panel).unwrap_or(RectI { left: screen.right - 40, top: bar.rect.top, right: screen.right, bottom: bar.rect.bottom });
        let work = crate::monitors::work_area(screen).unwrap_or(screen);
        let rect = crate::clipbar::board::place(anchor, RectI { bottom: work.bottom.min(bar.rect.top), ..work }, scale);
        let theme = self.cfg.current.active_theme().clone();
        match crate::clipbar::board::Board::open(&self.dev, &theme, self.hwnd(), rect, scale, PanelId::Clipboard) {
            Ok(b) => {
                self.shelf.board = Some(b);
                self.set_board_mode(true);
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

    /// Shift twice: the clipboard window opens (standing in for the bar),
    /// or goes, leaving the line.
    /// Each setup has its own meaning: the smart shelf comes and goes;
    /// a solid line opens into the bar, which stays until Shift twice
    /// again; else the clipboard window comes and goes.
    pub(super) fn toggle_clip_window(&mut self) {
        if self.cfg.current.shelf_bar.smart {
            if self.shelf.smart.is_some() {
                self.close_smart();
            } else {
                let (x, y) = cursor();
                self.open_smart(POINT { x, y });
                self.shelf.pinned = self.shelf.smart.is_some();
            }
            return;
        }
        let board_open = self.shelf.board.as_ref().is_some_and(|b| b.which == PanelId::Clipboard);
        if self.cfg.current.shelf_bar.solid && !self.shelf.board_mode && !board_open
            && let Some(b) = &mut self.shelf.bar
        {
            let open = !b.is_open();
            b.set_open(&self.dev, open);
            self.shelf.pinned = open;
            if !open {
                self.hide_shelf_peek();
            }
            self.shelf.slim_away = 0;
            unsafe {
                if open {
                    SetTimer(Some(self.hwnd()), TIMER_SLIM, SLIM_WATCH_MS, None);
                } else {
                    let _ = KillTimer(Some(self.hwnd()), TIMER_SLIM);
                }
            }
            self.redraw_shelf_bar();
            return;
        }
        if board_open {
            self.close_clip_window();
        } else {
            self.open_clip_window();
        }
    }

    /// The clipboard window stands in for the bar, or the bar comes back.
    fn set_board_mode(&mut self, on: bool) {
        if self.shelf.board_mode == on {
            return;
        }
        self.shelf.board_mode = on;
        let cfg = self.cfg.current.shelf_bar.clone();
        let w = self.cfg.current.island.collapsed_w;
        if let Some(b) = &mut self.shelf.bar {
            b.set_line(&self.dev, w, if on { crate::config::CardsAlign::Right } else { cfg.line_align });
            b.set_slim(&self.dev, cfg.solid || on);
        }
        self.redraw_shelf_bar();
    }

    pub(super) fn close_clip_window(&mut self) {
        let Some(b) = self.shelf.board.take() else { return };
        if let Some(h) = b.before {
            unsafe {
                let _ = SetForegroundWindow(h);
            }
        }
        let which = b.which;
        drop(b);
        // The island may show the same tab: it keeps its state then.
        let island_has_it = self.size == crate::layout::SizeClass::Expanded && self.panels.get(self.active).is_some_and(|p| p.id() == which);
        if !island_has_it {
            let hwnd = self.tx.hwnd();
            for p in self.panels.iter_mut().filter(|p| p.id() == which) {
                let mut ctx = Ctx { cfg: &self.cfg.current, tx: &self.tx, hwnd, dev: &self.dev };
                p.on_close(&mut ctx);
            }
        }
    }

    /// Opens Search in a window of its own in the middle of the screen
    /// under the pointer, typing at once; pressed again, closes it.
    pub(super) fn open_search_window(&mut self) {
        if let Some(b) = &self.shelf.board {
            let was = b.which;
            self.close_clip_window();
            if was == PanelId::Search {
                return;
            }
        }
        if !self.panels.iter().any(|p| p.id() == PanelId::Search) {
            return;
        }
        let mut pt = windows::Win32::Foundation::POINT::default();
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut pt);
        }
        let Some(m) = screen_at(pt) else { return };
        let work = crate::monitors::work_area(m.rect).unwrap_or(m.rect);
        let rect = crate::clipbar::board::place_launcher(work, m.scale);
        let theme = self.cfg.current.active_theme().clone();
        // The island may have Search open: it lets go of it first.
        if self.panels.get(self.active).is_some_and(|p| p.id() == PanelId::Search) && self.size == crate::layout::SizeClass::Expanded {
            self.collapse();
        }
        match crate::clipbar::board::Board::open(&self.dev, &theme, self.hwnd(), rect, m.scale, PanelId::Search) {
            Ok(b) => {
                self.shelf.board = Some(b);
                self.with_clip_panel(|p, ctx| {
                    p.on_open(ctx);
                    p.on_action(&Action::Search(crate::search::panel::SearchAction::Focus), ctx)
                });
                self.board_keyboard();
                self.draw_board();
            }
            Err(e) => log::debug(&format!("search window failed: {e}")),
        }
    }

    /// What was picked in the search window has opened.
    pub(super) fn close_search_window(&mut self) {
        if self.shelf.board.as_ref().is_some_and(|b| b.which == PanelId::Search) {
            self.close_clip_window();
        }
    }

    /// Draws the clipboard window, if open: its title and the clipboard tab.
    pub(super) fn draw_board(&mut self) {
        let Some(b) = &mut self.shelf.board else { return };
        let theme = self.cfg.current.active_theme().clone();
        let (w, h) = b.size_dip();
        let over = b.over_close;
        let over_bar = b.over_bar;
        let which = b.which;
        let panels = &mut self.panels;
        let mut hits = Vec::new();
        let res = crate::ui::painter::draw_on(b.surface(), &self.dev.dwrite, &self.text, &theme, b.scale, |p| {
            let title = if which == PanelId::Search { tr("Search") } else { tr("Clipboard") };
            let bar_button = Some(over_bar);
            let glyph = if which == PanelId::Search { '\u{E713}' } else { '\u{F0E2}' };
            crate::clipbar::board::draw_head(p, w, &theme, title, over, bar_button, glyph);
            let title_w = p.text_width(title, &crate::ui::painter::TextStyle { size: 14.0, weight: 600, ..Default::default() }).ceil();
            if let Some(cp) = panels.iter_mut().find(|p| p.id() == which) {
                cp.draw_window(p, crate::clipbar::board::head_room(w, title_w, bar_button.is_some()), crate::clipbar::board::body(w, h), &mut hits);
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
        let which = self.shelf.board.as_ref().map_or(PanelId::Clipboard, |b| b.which);
        let mut ctx = Ctx { cfg: &self.cfg.current, tx: &self.tx, hwnd, dev: &self.dev };
        match self.panels.iter_mut().find(|p| p.id() == which) {
            Some(p) => f(p.as_mut(), &mut ctx),
            None => false,
        }
    }

    /// The clipboard window takes the keyboard while a search is typed,
    /// and gives it back to the app from before once it is done.
    fn board_keyboard(&mut self) {
        let which = self.shelf.board.as_ref().map_or(PanelId::Clipboard, |b| b.which);
        let wants = self.panels.iter().find(|p| p.id() == which).is_some_and(|p| p.holds_open());
        let Some(b) = &mut self.shelf.board else { return };
        unsafe {
            if wants && b.before.is_none() {
                b.before = Some(GetForegroundWindow());
                let _ = SetForegroundWindow(b.hwnd);
            } else if !wants && let Some(h) = b.before.take()
                // Search let go because something opened: that keeps the front.
                && b.which != PanelId::Search
            {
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
        let on_bar = crate::clipbar::board::bar_rect(w).contains(x, y);
        let on_close = on_close || on_bar;
        match msg {
            WM_MOUSEMOVE => {
                if !b.tracking_leave() {
                    let mut t = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: b.hwnd, dwHoverTime: 0 };
                    unsafe {
                        let _ = TrackMouseEvent(&mut t);
                    }
                }
                let close_only = on_close && !on_bar;
                let mut redraw = close_only != b.over_close || on_bar != b.over_bar;
                b.over_close = close_only;
                b.over_bar = on_bar;
                // Pressed on an item and moved: it is dragged out.
                if let Some((px, py, a)) = b.press.clone()
                    && ((x - px).powi(2) + (y - py).powi(2)).sqrt() > DRAG_DIP
                {
                    b.press = None;
                    self.with_clip_panel(|p, ctx| p.on_action(&a, ctx));
                    redraw = true;
                }
                if self.with_clip_panel(|p, _| p.on_pointer(x, y)) {
                    redraw = true;
                }
                if redraw {
                    self.draw_board();
                }
            }
            WM_MOUSELEAVE => {
                b.left();
                b.over_close = false;
                b.over_bar = false;
                b.press = None;
                self.with_clip_panel(|p, _| p.on_pointer(-1.0, -1.0));
                self.draw_board();
            }
            // The title row away from its buttons moves the window.
            WM_LBUTTONDOWN if !on_close && y < crate::clipbar::board::HEAD_H && crate::ui::hit::hit_test(&b.hits, x, y).is_none() => {
                b.press = None;
                let h = b.hwnd;
                unsafe {
                    let _ = windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture();
                    let _ = windows::Win32::UI::WindowsAndMessaging::PostMessageW(Some(h), 0x00A1, WPARAM(2), LPARAM(0));
                }
            }
            WM_LBUTTONDOWN => {
                b.press = (!on_close).then(|| crate::ui::hit::hit_test(&b.hits, x, y).and_then(|h| crate::ui::hit::drag_out(&h.action)).map(|a| (x, y, a))).flatten();
                if !on_close && self.with_clip_panel(|p, ctx| p.on_press(x, y, ctx)) {
                    self.draw_board();
                }
            }
            WM_LBUTTONUP => {
                // Search's gear: its page in Settings.
                if on_bar && b.which == PanelId::Search {
                    self.close_clip_window();
                    crate::settings::window::open_at(&self.dev, "Search", "");
                    crate::wallpaper::colours::look(false, self.tx.clone());
                    return LRESULT(0);
                }
                // The grid button: the Clip Bar again, the window gone.
                if on_bar {
                    self.close_clip_window();
                    self.set_board_mode(false);
                    return LRESULT(0);
                }
                if on_close {
                    self.close_clip_window();
                    return LRESULT(0);
                }
                b.press = None;
                let Some(hit) = crate::ui::hit::hit_test(&b.hits, x, y).cloned() else { return LRESULT(0) };
                // Pasting goes to the app worked in, not to this window.
                if matches!(hit.action, Action::Clip(ClipAction::Copy(_) | ClipAction::PasteAll(_)))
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
            // A launcher goes then, as launchers do.
            WM_ACTIVATE if high == 0 => {
                b.before = None;
                if b.which == PanelId::Search {
                    self.close_clip_window();
                }
            }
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
        // On a closed line the pointer only has to rest a moment.
        if self.shelf.bar.as_ref().is_some_and(|b| b.is_line()) {
            if msg == WM_MOUSEMOVE {
                unsafe {
                    SetTimer(Some(self.hwnd()), TIMER_SLIM, SLIM_DWELL_MS, None);
                }
            }
            if msg != crate::events::WM_APP_SHELFBAR_APPBAR {
                return LRESULT(0);
            }
        }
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
                        if b.show_hover(hit, &theme) {
                            b.draw(&self.dev, &self.text, &theme, None);
                        }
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
                if self.shelf.drag.is_some() {
                    self.group_drag_move();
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
                    if b.show_hover(None, &theme) {
                        b.draw(&self.dev, &self.text, &theme, None);
                    }
                }
                self.hide_shelf_peek();
            }
            WM_LBUTTONDOWN => {
                self.hide_shelf_peek();
                self.shelf.press = match hit {
                    Some(Hit::Card(id)) => Some((x, y, id)),
                    _ => None,
                };
                if let Some(Hit::Group(g)) = hit
                    && let Some(h) = self.shelf.bar.as_ref().map(|b| b.hwnd)
                {
                    self.start_group_drag(g, false, h);
                }
            }
            WM_LBUTTONUP if self.shelf.drag.is_some() => self.end_group_drag(),
            WM_LBUTTONUP => {
                let pressed = self.shelf.press.take();
                match hit {
                    // Shift: more than one, pasted together.
                    Some(Hit::Card(id)) if pressed.is_some_and(|p| p.2 == id) && crate::clipbar::shifts::held_to_choose() => {
                        self.hide_shelf_peek();
                        if let Some(b) = &mut self.shelf.bar {
                            crate::clipboard::panel::choose(&mut b.chosen, id);
                        }
                        self.redraw_shelf_bar();
                    }
                    Some(Hit::PasteAll | Hit::ChooseNone) => {
                        let ids = self.shelf.bar.as_mut().map(|b| std::mem::take(&mut b.chosen)).unwrap_or_default();
                        if hit == Some(Hit::PasteAll) {
                            self.clip_action(ClipAction::PasteAll(ids));
                        } else {
                            self.redraw_shelf_bar();
                        }
                    }
                    Some(Hit::Card(id)) if pressed.is_some_and(|p| p.2 == id) => {
                        if let Some(b) = &mut self.shelf.bar {
                            b.chosen.clear();
                        }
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
                    Some(Hit::Group(g)) => self.group_menu(g),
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
            if b.show_hover(hit, &theme) {
                b.draw(&self.dev, &self.text, &theme, None);
            }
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
        // From the bar, or the screen under the pointer when the smart
        // shelf stands in for it.
        let (x, y) = cursor();
        let Some((screen, scale)) = self.shelf.bar.as_ref().map(|b| b.screen()).or_else(|| screen_at(POINT { x, y }).map(|m| (m.rect, m.scale))) else { return 0 };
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
            menu::item('\u{E74D}', tr("Clear history"), ID_CLEAR),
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

    /// Right-click on meters, speed or clocks: what fits that group.
    fn group_menu(&mut self, g: Group) {
        let mut lines = Vec::new();
        if g.travels() {
            lines.push(menu::item('\u{E75B}', tr("Show on Windows' taskbar"), ID_TO_TASKBAR));
        }
        let (hide, key) = match g {
            Group::Meters => (tr("Hide meters"), "meters"),
            Group::Net => (tr("Hide network speed"), "network"),
            Group::Clocks => (tr("Hide clocks"), "show_clocks"),
        };
        lines.push(menu::item('\u{ED1A}', hide, ID_HIDE));
        lines.push(menu::Line::Rule);
        lines.push(menu::item('\u{E713}', if g == Group::Clocks { tr("Time zones") } else { tr("Settings") }, ID_SETTINGS));
        let on_key = if g == Group::Meters { "meters_on" } else { "speed_on" };
        match self.shelf_menu(&lines) {
            ID_TO_TASKBAR => self.save_shelf_keys(&[(on_key, "\"taskbar\"".into())]),
            ID_HIDE => self.save_shelf_keys(&[(key, "false".into())]),
            ID_SETTINGS => {
                let row = match g {
                    Group::Meters => "Processor and memory",
                    Group::Net => "Network speed",
                    Group::Clocks => "Time zones",
                };
                crate::settings::window::open_at(&self.dev, "Clip Bar", row);
                crate::wallpaper::colours::look(false, self.tx.clone());
            }
            _ => {}
        }
    }

    /// Right-click on a card: pin, copy, transform, delete.
    fn card_menu(&mut self, id: u64) {
        let Some(card) = self.shelf.bar.as_ref().and_then(|b| b.card(id)).cloned() else { return };
        self.menu_for_card(card);
    }

    /// Pin, copy, transform, delete, for a card of the bar or the smart shelf.
    fn menu_for_card(&mut self, card: crate::clipbar::Card) -> usize {
        let id = card.id;
        let mut lines = vec![
            menu::item(if card.pinned { '\u{E77A}' } else { '\u{E718}' }, if card.pinned { tr("Unpin") } else { tr("Pin") }, ID_PIN),
            menu::item('\u{E8C8}', tr("Copy"), ID_COPY),
        ];
        if card.text.is_some() {
            lines.push(menu::item('\u{E8AB}', tr("Transform and paste"), ID_TRANSFORM_MENU));
        }
        lines.push(menu::Line::Rule);
        lines.push(menu::item('\u{E74D}', tr("Delete"), ID_DELETE));
        lines.push(menu::item('\u{E894}', tr("Clear history"), ID_CLEAR));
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
        chosen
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

/// The screen under a point.
fn screen_at(pt: POINT) -> Option<crate::monitors::MonitorInfo> {
    use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromPoint};
    crate::monitors::info_for(unsafe { MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST) })
}

/// The window in front is being moved or sized by the pointer.
fn window_moving() -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{GUI_INMOVESIZE, GUITHREADINFO, GetGUIThreadInfo, GetWindowThreadProcessId};
    unsafe {
        let fg = GetForegroundWindow();
        let thread = GetWindowThreadProcessId(fg, None);
        let mut info = GUITHREADINFO { cbSize: size_of::<GUITHREADINFO>() as u32, ..Default::default() };
        GetGUIThreadInfo(thread, &mut info).is_ok() && info.flags.0 & GUI_INMOVESIZE.0 != 0
    }
}
