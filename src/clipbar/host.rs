//! The shelf bar's side of `App`: it lives as long as `[shelf_bar] enabled`
//! is on, takes its cards from the clipboard tab, and answers its window's
//! messages (forwarded as `WM_APP_SHELFBAR`). A child module of `app`, so
//! it reaches the app's own fields.

use windows::Win32::Foundation::{LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, TRACKMOUSEEVENT, TME_LEAVE, TrackMouseEvent, VK_CONTROL};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, GetCursorPos, GetForegroundWindow, KillTimer, MF_POPUP, MF_SEPARATOR, MF_STRING, SetForegroundWindow, SetTimer, TPM_NONOTIFY,
    TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu,
};
use windows::core::HSTRING;

use super::{App, Ctx};
use crate::clipbar::clocks::Clocks;
use crate::clipbar::meters::{Meters, Sample};
use crate::clipbar::transform::{self, Transform};
use crate::clipbar::{Hit, Scene, ShelfBar};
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
        let on_dock = crate::taskbar::enabled() && self.cfg.current.taskbar.net_speed && self.cfg.current.taskbar.network;
        let scene = Scene { cards, meters: self.shelf.sample, show_meters: cfg.meters, show_net: cfg.network && !on_dock, clocks: self.shelf.clocks.faces() };
        let theme = self.cfg.current.active_theme().clone();
        if let Some(b) = &mut self.shelf.bar {
            b.draw(&self.dev, &self.text, &theme, Some(scene));
        }
    }

    pub(super) fn on_meters(&mut self, s: Sample) {
        if self.shelf.sample != Some(s) {
            self.shelf.sample = Some(s);
            self.redraw_shelf_bar();
        }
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
            }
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
                    Some(Hit::Panel) => {
                        // Opened from afar, as from the dock: it waits for the pointer.
                        if self.show_tab(PanelId::Clipboard) {
                            self.held_until = Some(Self::now_ms() + super::DOCK_HOLD_MS);
                        }
                    }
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
    fn shelf_menu(&mut self, fill: impl FnOnce(windows::Win32::UI::WindowsAndMessaging::HMENU)) -> usize {
        let dark = crate::window::tray::wants_dark_menu(self.cfg.current.active_theme());
        crate::window::tray::theme_menus(dark);
        unsafe {
            let Ok(menu) = CreatePopupMenu() else { return 0 };
            fill(menu);
            let (x, y) = cursor();
            // The menu needs the foreground; the app being typed in gets it back.
            let before = GetForegroundWindow();
            let _ = SetForegroundWindow(self.hwnd());
            let cmd = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON, x, y, None, self.hwnd(), None);
            let _ = DestroyMenu(menu);
            if !before.is_invalid() && before != self.hwnd() {
                let _ = SetForegroundWindow(before);
            }
            cmd.0 as usize
        }
    }

    /// Right-click on the bar but not a card: the panel, clearing, Settings.
    fn bar_menu(&mut self) {
        let chosen = self.shelf_menu(|menu| unsafe {
            let _ = AppendMenuW(menu, MF_STRING, ID_PANEL, &HSTRING::from(tr("Open clipboard")));
            let _ = AppendMenuW(menu, MF_STRING, ID_CLEAR, &HSTRING::from(tr("Clear history (keeps pinned)")));
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
            let _ = AppendMenuW(menu, MF_STRING, ID_SETTINGS, &HSTRING::from(tr("Settings")));
        });
        match chosen {
            ID_PANEL => {
                if self.show_tab(PanelId::Clipboard) {
                    self.held_until = Some(Self::now_ms() + super::DOCK_HOLD_MS);
                }
            }
            ID_CLEAR => self.clip_action(ClipAction::ClearNow),
            ID_SETTINGS => self.open_settings(),
            _ => {}
        }
    }

    /// Right-click on a card: pin, copy, transform, delete.
    fn card_menu(&mut self, id: u64) {
        let Some(card) = self.shelf.bar.as_ref().and_then(|b| b.card(id)).cloned() else { return };
        let chosen = self.shelf_menu(|menu| unsafe {
            let _ = AppendMenuW(menu, MF_STRING, ID_PIN, &HSTRING::from(if card.pinned { tr("Unpin") } else { tr("Pin") }));
            let _ = AppendMenuW(menu, MF_STRING, ID_COPY, &HSTRING::from(tr("Copy without pasting")));
            if card.text.is_some()
                && let Ok(sub) = CreatePopupMenu()
            {
                for (i, (_, name)) in transform::ALL.iter().enumerate() {
                    let _ = AppendMenuW(sub, MF_STRING, ID_TRANSFORM + i, &HSTRING::from(tr(name)));
                }
                let _ = AppendMenuW(menu, MF_POPUP, sub.0 as usize, &HSTRING::from(tr("Transform and paste")));
            }
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
            let _ = AppendMenuW(menu, MF_STRING, ID_DELETE, &HSTRING::from(tr("Delete")));
        });
        match chosen {
            ID_PIN => self.clip_action(ClipAction::Pin(id, !card.pinned)),
            ID_DELETE => self.clip_action(ClipAction::Delete(id)),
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
