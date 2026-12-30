//! A look at the file selected in Explorer or on the desktop: Space opens
//! it, the arrow keys go on to the next file, Space or Esc closes it.
//! Explorer keeps the keyboard all the while.

pub mod content;
pub mod cost;
pub mod gif;
pub mod keys;
pub mod packed;
pub mod pages;
pub mod player;
pub mod selection;
pub mod svg;
pub mod web;
pub mod window;

use std::sync::mpsc::{Receiver, Sender, channel};

use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::System::SystemInformation::GetTickCount;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, KillTimer, SetTimer};

use crate::config::{PreviewCfg, Theme};
use crate::events::{AppEvent, EventSender};
use crate::log;
use crate::render::device::RenderDevice;
use crate::ui::painter::TextCache;
use content::{Loaded, Pixels};
use keys::Keys;
use window::{Move, PreviewWindow, Turn};

/// How often the selection is looked at while a preview is up.
const FOLLOW_MS: u32 = 150;
/// Nobody touching the PC for this long: the selection stays as it is, and
/// Explorer isn't asked again and again.
const STILL_MS: u32 = 700;

/// How long ago the last key, click or move was (ms).
fn still_for() -> u32 {
    let mut l = LASTINPUTINFO { cbSize: size_of::<LASTINPUTINFO>() as u32, ..Default::default() };
    if unsafe { GetLastInputInfo(&mut l) }.as_bool() { unsafe { GetTickCount() }.wrapping_sub(l.dwTime) } else { 0 }
}

#[derive(Debug)]
pub struct News {
    /// Which opening it answers.
    session: u64,
    /// The file to show; `None`: still the same one, or none is selected.
    file: Option<Box<Loaded>>,
    /// The rest of `file` is still being made.
    more: bool,
    /// A page's picture: of which file, and which page. For a picture: a
    /// sharper one, or a GIF's next frame.
    page: Option<(String, usize, Option<Pixels>)>,
}

enum Ask {
    Look {
        session: u64,
        explorer: isize,
        /// The file on view, not worth loading again.
        shown: Option<String>,
        how: PreviewCfg,
    },
    /// A page that came on view.
    Page { session: u64, path: String, page: usize, wide: u32 },
    /// The preview closed: the file is let go of.
    Forget,
}

/// Answers what the preview asks, away from the UI.
fn work(asked: Receiver<Ask>, answer: EventSender) {
    let mut source: Option<(String, pages::Source)> = None;
    let say = |session, file, more, page| answer.send(AppEvent::Preview(News { session, file, more, page }));
    while let Ok(first) = asked.recv() {
        let mut all = vec![first];
        all.extend(asked.try_iter());
        let last = all.iter().rposition(|a| matches!(a, Ask::Look { .. }));
        for (i, a) in all.into_iter().enumerate() {
            match a {
                Ask::Forget => source = None,
                Ask::Page { session, path, page, wide } => {
                    let made = match &source {
                        Some((p, s)) if *p == path => s.picture(page, wide),
                        Some(_) => None,
                        None => content::sharper(&path),
                    };
                    say(session, None, false, Some((path, page, made)));
                }
                Ask::Look { session, explorer, shown, how } if Some(i) == last => {
                    let Some(path) = selection::selected(HWND(explorer as *mut _)).filter(|p| shown.as_ref() != Some(p)) else {
                        say(session, None, false, None);
                        continue;
                    };
                    if content::is_web(&path, &how) {
                        say(session, Some(Box::new(content::waiting(&path))), true, None);
                    }
                    let mut new = None;
                    let file = content::load(&path, &how, &mut new);
                    source = new.map(|s| (path.clone(), s));
                    say(session, Some(Box::new(file)), false, None);
                }
                Ask::Look { .. } => {}
            }
        }
    }
}

/// Switched off: nothing of it stays.
impl Drop for Preview {
    fn drop(&mut self) {
        self.close();
    }
}

/// What reaches the island's window from the keys and the preview's window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Signal {
    Toggle = 1,
    Close = 2,
    Open = 3,
    /// The wheel: its place (DIP), its turn and how (see `Turn`), packed.
    Wheel = 4,
    /// Page Up or Down, Home or End (their key).
    Scroll = 5,
    /// The button went down under the title, at this place (DIP, packed).
    Press = 6,
    /// It moved, still held.
    Drag = 7,
    /// Pressed twice there.
    Double = 8,
    /// Larger and smaller, by the keys or the buttons.
    Closer = 9,
    Farther = 10,
}

impl Signal {
    pub fn from_id(id: usize) -> Option<Signal> {
        [Signal::Toggle, Signal::Close, Signal::Open, Signal::Wheel, Signal::Scroll, Signal::Press, Signal::Drag, Signal::Double, Signal::Closer, Signal::Farther].into_iter().find(|s| *s as usize == id)
    }
}

pub struct Preview {
    tx: EventSender,
    timer: usize,
    ask: Sender<Ask>,
    _keys: Option<Keys>,
    /// The Explorer window looked at, while a preview is up or on its way.
    explorer: Option<isize>,
    session: u64,
    waiting: bool,
    window: Option<PreviewWindow>,
    /// The GIF on view, while it moves.
    moving: Option<gif::Moving>,
    /// Counts what this look costs.
    meter: Option<cost::Meter>,
    text: TextCache,
    how: PreviewCfg,
}

impl Preview {
    pub fn start(tx: EventSender, timer: usize, how: PreviewCfg) -> Preview {
        let (ask, asked) = channel::<Ask>();
        let answer = tx.clone();
        let spawned = std::thread::Builder::new().name("preview".into()).stack_size(16 << 20).spawn(move || {
            unsafe {
                let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            }
            work(asked, answer);
        });
        if let Err(e) = spawned {
            log::debug(&format!("preview thread failed: {e}"));
        }
        let keys = Keys::start(tx.hwnd()).inspect_err(|e| log::debug(e)).ok();
        Preview { tx, timer, ask, _keys: keys, explorer: None, session: 0, waiting: false, window: None, moving: None, meter: None, text: TextCache::default(), how }
    }

    /// The settings, as they are now.
    pub fn set(&mut self, how: PreviewCfg) {
        self.how = how;
    }

    pub fn on_signal(&mut self, s: Signal, lp: LPARAM, dev: &RenderDevice, theme: &Theme) {
        match s {
            Signal::Toggle if self.explorer.is_some() => self.close(),
            Signal::Toggle => self.open(dev),
            Signal::Close => self.close(),
            Signal::Open => {
                let path = self.window.as_ref().map(|w| w.file().path.clone());
                self.close();
                if let Some(p) = path {
                    crate::taskbar::pins::launch(&p);
                }
            }
            _ => {
                let text = &self.text;
                if let Some(w) = &mut self.window {
                    let at = (lp.0 as i16 as f32, (lp.0 >> 16) as i16 as f32);
                    match s {
                        Signal::Wheel => w.wheel(Turn::from_packed(lp.0), at, dev, text, theme),
                        Signal::Scroll => w.scroll(Move::Key(lp.0 as u16), dev, text, theme),
                        Signal::Double => w.twice(at, dev, text, theme),
                        Signal::Closer | Signal::Farther => w.step(s == Signal::Closer, dev, text, theme),
                        _ => w.pointer(at, s == Signal::Press, dev, text, theme),
                    }
                }
                self.fetch();
            }
        }
    }

    fn open(&mut self, dev: &RenderDevice) {
        let explorer = unsafe { GetForegroundWindow() };
        if !keys::shows_files(explorer) {
            return;
        }
        self.explorer = Some(explorer.0 as isize);
        self.session += 1;
        self.meter = Some(cost::Meter::start(dev));
        self.look();
        unsafe {
            SetTimer(Some(self.tx.hwnd()), self.timer, FOLLOW_MS, None);
        }
    }

    /// Asks for the pages that came on view.
    fn fetch(&mut self) {
        let Some(w) = &mut self.window else { return };
        let path = w.file().path.clone();
        for (page, wide) in w.missing() {
            let _ = self.ask.send(Ask::Page { session: self.session, path: path.clone(), page, wide });
        }
    }

    fn look(&mut self) {
        let Some(explorer) = self.explorer else { return };
        self.waiting = true;
        let shown = self.window.as_ref().map(|w| w.file().path.clone());
        if self.ask.send(Ask::Look { session: self.session, explorer, shown, how: self.how.clone() }).is_err() {
            self.close();
        }
    }

    fn close(&mut self) {
        keys::set_open(false);
        self.window = None;
        self.moving = None;
        self.meter = None;
        let _ = self.ask.send(Ask::Forget);
        self.explorer = None;
        self.waiting = false;
        self.session += 1;
        unsafe {
            let _ = KillTimer(Some(self.tx.hwnd()), self.timer);
        }
    }

    /// Follows the selection; another window in front ends the preview.
    pub fn on_timer(&mut self, dev: &RenderDevice, theme: &Theme) {
        if self.explorer != Some(unsafe { GetForegroundWindow() }.0 as isize) {
            self.close();
            return;
        }
        if let Some(w) = &mut self.window {
            w.tick(dev, &self.text, theme);
        }
        if let Some(m) = &mut self.meter {
            m.tick();
        }
        if !self.waiting && still_for() < STILL_MS {
            self.look();
        }
    }

    pub fn on_news(&mut self, n: News, dev: &RenderDevice, theme: &Theme) {
        if n.session != self.session || self.explorer.is_none() {
            return;
        }
        if let Some((path, page, px)) = n.page {
            if let (Some(w), Some(px)) = (&mut self.window, px)
                && w.file().path == path
            {
                w.add_page(page, &px, dev, &self.text, theme);
            }
            if let Some(m) = &self.moving {
                m.drawn();
            }
            return;
        }
        self.waiting = n.more;
        let Some(file) = n.file else {
            // Space with nothing selected.
            if self.window.is_none() {
                self.close();
            }
            return;
        };
        let gif = content::is_gif(&file.path).then(|| file.path.clone());
        self.moving = None;
        let explorer = HWND(self.explorer.unwrap_or_default() as *mut _);
        let shown = match &mut self.window {
            Some(w) => w.show(*file, explorer, dev, &self.text, theme),
            None => PreviewWindow::open(*file, explorer, self.tx.hwnd(), dev, &self.text, theme).map(|w| self.window = Some(w)),
        };
        match shown {
            Ok(()) => {
                keys::set_open(true);
                self.fetch();
                if let Some(path) = gif {
                    let (tx, session) = (self.tx.clone(), self.session);
                    self.moving = Some(gif::Moving::start(path.clone(), move |px| tx.send(AppEvent::Preview(News { session, file: None, more: false, page: Some((path.clone(), 0, Some(px))) }))));
                }
                if let Some(m) = &mut self.meter {
                    m.note(true);
                }
            }
            Err(e) => {
                log::debug(&format!("preview failed: {e}"));
                self.close();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signals_come_back_from_their_numbers() {
        for s in [Signal::Toggle, Signal::Close, Signal::Open, Signal::Wheel, Signal::Scroll, Signal::Press, Signal::Drag, Signal::Double, Signal::Closer, Signal::Farther] {
            assert_eq!(Signal::from_id(s as usize), Some(s));
        }
        assert_eq!(Signal::from_id(0), None);
    }
}
