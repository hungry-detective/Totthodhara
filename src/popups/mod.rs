//! Short popups (volume, mic, caps lock, brightness, Bluetooth, errors,
//! notifications), one at a time: levels and single words in a small pill,
//! the rest at `SizeClass::Popup`.

pub mod osd;
pub mod sources;
pub mod volume_keys;

use std::collections::VecDeque;
use std::mem::discriminant;

use crate::i18n::{tr, trf};
use crate::config::Rgba;
use crate::layout::{RectF, SizeClass};
use crate::ui::painter::{Align, Painter, TextStyle};

#[derive(Clone, Debug, PartialEq)]
pub enum PopupKind {
    Volume { level: f32, muted: bool },
    Mic(bool),
    Caps(bool),
    Brightness(u8),
    Bluetooth { name: String, battery: Option<u8> },
    Error(String),
    /// The Widgets tab's timer ran out.
    Timer { minutes: u32 },
    /// A reminder from the Calendar tab.
    Reminder { what: String, when: String },
    /// `aumid`: the app it came from, opened by a click (empty: unknown).
    /// `text`: its title and message; `pieces` the same two lines at a
    /// time, shown one after another. `ms`: how long it shows in all.
    Notification { id: u32, app: String, text: String, aumid: String, pieces: Vec<Piece>, ms: u64 },
    /// Something the Tools tab has done (or couldn't do).
    Note { glyph: char, title: String, detail: String },
}

const ERROR_MS: u64 = 5000;
const TIMER_MS: u64 = 8000;
const REMINDER_MS: u64 = 12_000;
const LONG_MS: u64 = 3000;

impl PopupKind {
    /// How long this kind shows; `configured` is `popups.duration_ms`.
    fn duration(&self, configured: u64) -> u64 {
        match self {
            PopupKind::Error(_) => ERROR_MS,
            PopupKind::Timer { .. } => TIMER_MS,
            PopupKind::Reminder { .. } => REMINDER_MS,
            PopupKind::Notification { ms, .. } => *ms,
            PopupKind::Bluetooth { .. } | PopupKind::Note { .. } => LONG_MS,
            _ => configured,
        }
    }

    /// The island's size for it `elapsed` ms after it came: a notification
    /// is as wide as the sentence it has come to.
    pub fn size_at(&self, elapsed: u64) -> SizeClass {
        match self {
            PopupKind::Notification { pieces, .. } => pieces.get(piece_at(pieces, elapsed).0).map_or(SizeClass::Banner(0, 1), |p| SizeClass::Banner(p.w, p.lines)),
            _ => self.size(),
        }
    }

    /// The island's size for it.
    pub fn size(&self) -> SizeClass {
        match self {
            PopupKind::Volume { .. } | PopupKind::Brightness(_) | PopupKind::Mic(_) | PopupKind::Caps(_) => SizeClass::Level,
            PopupKind::Notification { pieces, .. } => pieces.first().map_or(SizeClass::Banner(0, 1), |p| SizeClass::Banner(p.w, p.lines)),
            PopupKind::Bluetooth { .. } | PopupKind::Error(_) | PopupKind::Timer { .. } | PopupKind::Reminder { .. } | PopupKind::Note { .. } => SizeClass::Popup,
        }
    }

    /// Windows has a popup of its own for it.
    pub fn doubles_windows(&self) -> bool {
        matches!(self, PopupKind::Volume { .. } | PopupKind::Brightness(_))
    }

    /// Waits until it can be seen, when the island is hidden or open.
    pub fn can_wait(&self) -> bool {
        matches!(self, PopupKind::Reminder { .. })
    }

    /// `other` takes its place; two reminders both show.
    fn same_variant(&self, other: &PopupKind) -> bool {
        discriminant(self) == discriminant(other) && (!self.can_wait() || self == other)
    }
}

/// One popup at a time. A popup of the same kind replaces the showing one
/// (or a waiting one) and restarts its timer; other kinds wait in order. A
/// waiting popup's time starts when the one before it ends.
#[derive(Default)]
pub struct PopupQueue {
    /// The popup showing, when it ends and when it began (ms).
    showing: Option<(PopupKind, u64, u64)>,
    waiting: VecDeque<(PopupKind, u64)>,
}

impl PopupQueue {
    pub fn push(&mut self, k: PopupKind, now_ms: u64, duration_ms: u64) {
        let dur = k.duration(duration_ms);
        if let Some((cur, deadline, began)) = &mut self.showing {
            if cur.same_variant(&k) {
                *cur = k;
                *deadline = now_ms + dur;
                *began = now_ms;
                return;
            }
        } else {
            self.showing = Some((k, now_ms + dur, now_ms));
            return;
        }
        if let Some(slot) = self.waiting.iter_mut().find(|(w, _)| w.same_variant(&k)) {
            *slot = (k, dur);
        } else {
            self.waiting.push_back((k, dur));
        }
    }

    /// The popup to show at `now_ms`, advancing past expired ones.
    pub fn current(&mut self, now_ms: u64) -> Option<&PopupKind> {
        while let Some((_, deadline, _)) = self.showing {
            if now_ms < deadline {
                break;
            }
            self.showing = self.waiting.pop_front().map(|(k, d)| (k, deadline + d, deadline));
        }
        self.showing.as_ref().map(|(k, _, _)| k)
    }

    /// When the showing popup ends (for arming a one-shot timer).
    pub fn deadline(&self) -> Option<u64> {
        self.showing.as_ref().map(|(_, d, _)| *d)
    }

    /// How long the showing popup has been up (ms).
    pub fn elapsed(&self, now_ms: u64) -> u64 {
        self.showing.as_ref().map_or(0, |(_, _, b)| now_ms.saturating_sub(*b))
    }

    /// Empties it; those that hadn't shown yet and must be seen come back.
    pub fn clear(&mut self) -> Vec<PopupKind> {
        self.showing = None;
        self.waiting.drain(..).map(|(k, _)| k).filter(PopupKind::can_wait).collect()
    }
}

/// What a popup shows: an icon, a title, a detail line and optionally a level bar.
#[derive(Clone, Debug, PartialEq)]
pub struct PopupContent {
    pub glyph: char,
    pub title: String,
    pub detail: String,
    /// 0..=1 for level popups (volume, brightness).
    pub level: Option<f32>,
    /// Muted: its level bar is dimmed.
    pub muted: bool,
}

fn on_off(b: bool) -> String {
    if b { tr("On").into() } else { tr("Off").into() }
}

pub fn popup_content(k: &PopupKind) -> PopupContent {
    let (glyph, title, detail, level) = match k {
        PopupKind::Volume { level, muted } => {
            let glyph = match (*muted, *level) {
                (true, _) => '\u{E74F}',
                (_, l) if l < 0.01 => '\u{E992}',
                (_, l) if l < 0.34 => '\u{E993}',
                (_, l) if l < 0.67 => '\u{E994}',
                _ => '\u{E995}',
            };
            let detail = if *muted { tr("Muted").into() } else { format!("{}%", (level * 100.0).round() as u32) };
            (glyph, tr("Volume").into(), detail, Some(*level))
        }
        PopupKind::Mic(muted) => {
            let glyph = if *muted { '\u{EC54}' } else { '\u{E720}' };
            (glyph, tr("Microphone").into(), if *muted { tr("Muted").into() } else { tr("On").into() }, None)
        }
        PopupKind::Caps(on) => ('\u{E765}', tr("Caps Lock").into(), on_off(*on), None),
        PopupKind::Brightness(b) => ('\u{E706}', tr("Brightness").into(), format!("{b}%"), Some(*b as f32 / 100.0)),
        PopupKind::Bluetooth { name, battery } => {
            let detail = match battery {
                Some(b) => format!("{} · {b}%", tr("Connected")),
                None => tr("Connected").into(),
            };
            ('\u{E702}', name.clone(), detail, None)
        }
        PopupKind::Error(msg) => ('\u{E783}', tr("Settings error").into(), msg.clone(), None),
        PopupKind::Timer { minutes } => ('\u{E916}', tr("Time's up").into(), trf("Your {} minute timer", &[minutes]), None),
        PopupKind::Reminder { what, when } => ('\u{E787}', what.clone(), when.clone(), None),
        PopupKind::Notification { app, text, .. } => ('\u{EA8F}', app.clone(), text.clone(), None),
        PopupKind::Note { glyph, title, detail } => (*glyph, title.clone(), detail.clone(), None),
    };
    let muted = matches!(k, PopupKind::Volume { muted: true, .. });
    PopupContent { glyph, title, detail, level, muted }
}

/// The small pill: an icon, then a bar and its number, or a name and a word.
fn draw_small(p: &mut Painter, r: RectF, c: &PopupContent) {
    let theme = p.theme.clone();
    let icon = RectF { x: r.x + 12.0, y: r.y, w: 20.0, h: r.h };
    p.icon(c.glyph, icon, 15.0, theme.text);
    let word = TextStyle { size: 12.5, weight: 600, color: theme.text, align: Align::Right, ..TextStyle::default() };
    let (left, right) = (icon.x + icon.w + 10.0, r.x + r.w - 16.0);
    // Room for the word, however long it is in this language.
    let word_w = (p.text_width(&c.detail, &word).ceil() + 2.0).clamp(46.0, (right - left) / 2.0);
    p.text(&c.detail, RectF { x: right - word_w, y: r.y, w: word_w, h: r.h }, &word);
    let rest = RectF { x: left, y: r.y, w: right - word_w - 8.0 - left, h: r.h };
    match c.level {
        Some(level) => {
            let color = if c.muted { theme.subtext } else { theme.accent };
            p.progress(RectF { y: r.y + (r.h - 5.0) / 2.0, h: 5.0, ..rest }, level, color);
        }
        None => p.text(&c.title, rest, &TextStyle { align: Align::Left, ..word }),
    }
}

/// A notification as the music pill shows a song: its app's icon, then the
/// message on one line, cut at the end when long.
/// A notification's text on the island (DIP).
const BANNER_TEXT: f32 = 12.5;
const BANNER_WEIGHT: u16 = 600;
const BANNER_ICON: f32 = 24.0;

/// Room in the pill besides its words (DIP): the icon and the space
/// around it, and the "2/5" count.
const BANNER_CHROME: f32 = 12.0 + BANNER_ICON + 10.0 + 16.0;
const BANNER_COUNT_W: f32 = 34.0;

/// Two lines of a notification (or one): its words, a line break
/// between them, the pill's width for them (DIP), its lines and how long
/// it shows (ms).
#[derive(Clone, Debug, PartialEq)]
pub struct Piece {
    pub text: String,
    pub w: u16,
    pub lines: u8,
    pub ms: u64,
}

/// How long `chars` characters stay to be read (ms).
pub fn reading_ms(chars: usize) -> u64 {
    (1000 + chars as u64 * 50).clamp(2000, 9000)
}

/// The pieces of `text`: wrapped (`wrap`) to the open island's width,
/// two lines at a time, each pill as wide as its longer line (`width`).
/// At most `most` lines, the last cut with "…"; together at least
/// `chosen_ms` long.
pub fn pieces(text: &str, most_text: f32, most: usize, chosen_ms: u64, width: &dyn Fn(&str) -> f32, wrap: &dyn Fn(&str) -> Vec<String>) -> Vec<Piece> {
    let mut lines: Vec<String> = wrap(text).into_iter().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect();
    if lines.is_empty() {
        lines.push(String::new());
    }
    let most = most.max(1);
    if lines.len() > most {
        lines.truncate(most);
        if let Some(last) = lines.last_mut() {
            *last = format!("{}…", last.trim_end());
        }
    }
    let count = if lines.len() > 2 { BANNER_COUNT_W } else { 0.0 };
    let mut out: Vec<Piece> = lines
        .chunks(2)
        .map(|two| {
            let widest = two.iter().map(|l| width(l)).fold(0.0, f32::max).min(most_text);
            let chars = two.iter().map(|l| l.chars().count()).sum();
            Piece { text: two.join("\n"), w: (widest + BANNER_CHROME + count).ceil() as u16, lines: two.len() as u8, ms: reading_ms(chars) }
        })
        .collect();
    let sum: u64 = out.iter().map(|p| p.ms).sum();
    if let Some(last) = out.last_mut() {
        last.ms += chosen_ms.saturating_sub(sum);
    }
    out
}

/// Which piece shows `elapsed` ms in, and how long until the next one
/// (none for the last).
pub fn piece_at(pieces: &[Piece], elapsed: u64) -> (usize, Option<u64>) {
    let mut end = 0;
    for (i, p) in pieces.iter().enumerate() {
        end += p.ms;
        if elapsed < end {
            return (i, (i + 1 < pieces.len()).then(|| end - elapsed));
        }
    }
    (pieces.len().saturating_sub(1), None)
}

/// A notification for the island, two lines at a time.
pub fn notification(id: u32, app: String, text: &str, aumid: String, cfg: &crate::config::Config) -> PopupKind {
    let shoulders = 2.0 * crate::layout::shoulder_dip(&cfg.island, SizeClass::Banner(0, 1));
    let most_text = crate::layout::banner_w_most(&cfg.island) - shoulders - BANNER_CHROME - BANNER_COUNT_W;
    let width = |s: &str| crate::ui::painter::line_width(s, BANNER_TEXT, BANNER_WEIGHT);
    let wrap = |s: &str| crate::ui::painter::wrap_lines(s, most_text, BANNER_TEXT, BANNER_WEIGHT);
    let mut pieces = pieces(text, most_text, cfg.notifications.island_lines() as usize, cfg.notifications.island_ms(), &width, &wrap);
    for p in &mut pieces {
        p.w = p.w.saturating_add(shoulders.ceil() as u16);
    }
    let ms = pieces.iter().map(|p| p.ms).sum();
    PopupKind::Notification { id, app, text: text.to_string(), aumid, pieces, ms }
}

/// For a showing notification, how long until its next sentence (ms).
pub fn next_line_in(k: &PopupKind, elapsed: u64) -> Option<u64> {
    match k {
        PopupKind::Notification { pieces, .. } => piece_at(pieces, elapsed).1,
        _ => None,
    }
}

fn draw_banner(p: &mut Painter, r: RectF, c: &PopupContent, aumid: &str, words: &str, at: (usize, usize)) {
    let theme = p.theme.clone();
    let side = (r.h - 10.0).clamp(14.0, BANNER_ICON);
    let icon = RectF { x: r.x + 12.0, y: r.y + (r.h - side) / 2.0, w: side, h: side };
    match crate::ui::app_icons::get(aumid) {
        Some(bmp) => p.scaled_image(&bmp, icon),
        None => p.icon(c.glyph, icon, side * 0.7, theme.accent),
    }
    let x = r.x + 12.0 + BANNER_ICON.max(side) + 10.0;
    // A long one says which part of how many it is at.
    let (i, n) = at;
    let count = if n > 1 { format!("{}/{}", i + 1, n) } else { String::new() };
    let small = TextStyle { size: 10.5, weight: 600, color: theme.subtext, align: Align::Right, mono: true, ..TextStyle::default() };
    let count_w = if count.is_empty() { 0.0 } else { p.text_width(&count, &small).ceil() + 8.0 };
    let w = r.x + r.w - 16.0 - x - count_w;
    let st = TextStyle { size: BANNER_TEXT, weight: BANNER_WEIGHT, color: theme.text, ..TextStyle::default() };
    let lines: Vec<&str> = words.split('\n').collect();
    if lines.len() <= 1 {
        p.text(words, RectF { x, y: r.y, w, h: r.h }, &st);
    } else {
        let lh = crate::layout::BANNER_LINE_H;
        let top = r.y + (r.h - lh * lines.len() as f32) / 2.0;
        for (k, l) in lines.iter().enumerate() {
            p.text(l, RectF { x, y: top + k as f32 * lh, w, h: lh }, &st);
        }
    }
    if !count.is_empty() {
        p.text(&count, RectF { x: x + w, y: r.y, w: count_w, h: r.h }, &small);
    }
}

/// Draws a popup filling `r` (the island at the popup's size).
pub fn draw(p: &mut Painter, r: RectF, k: &PopupKind) {
    draw_at(p, r, k, 0)
}

/// Draws a popup that has been up `elapsed` ms: a notification shows the
/// line it has come to.
pub fn draw_at(p: &mut Painter, r: RectF, k: &PopupKind, elapsed: u64) {
    let c = popup_content(k);
    if k.size() == SizeClass::Level {
        return draw_small(p, r, &c);
    }
    if let PopupKind::Notification { aumid, pieces, .. } = k {
        let i = piece_at(pieces, elapsed).0;
        let line = pieces.get(i).map_or(c.detail.as_str(), |p| p.text.as_str());
        return draw_banner(p, r, &c, aumid, line, (i, pieces.len()));
    }
    let theme = p.theme.clone();
    let accent = if matches!(k, PopupKind::Error(_)) { Rgba(0xFF, 0x6B, 0x6B, 0xFF) } else { theme.accent };
    let tile = RectF { x: r.x + 12.0, y: r.y + (r.h - 40.0) / 2.0, w: 40.0, h: 40.0 };
    // A notification shows its app's own picture once it is ready (#24).
    let app = match k {
        PopupKind::Notification { aumid, .. } => crate::ui::app_icons::get(aumid),
        _ => None,
    };
    match app {
        Some(bmp) => p.scaled_image(&bmp, RectF { x: tile.x + 4.0, y: tile.y + 4.0, w: 32.0, h: 32.0 }),
        None => {
            p.round_rect(tile, 12.0, Rgba(accent.0, accent.1, accent.2, 0x2E));
            p.icon(c.glyph, tile, 18.0, accent);
        }
    }

    let text_x = tile.x + tile.w + 12.0;
    let text_w = r.x + r.w - 16.0 - text_x;
    let title = TextStyle { size: 13.0, weight: 600, color: theme.text, ..TextStyle::default() };
    let sub = TextStyle { size: 12.0, weight: 400, color: theme.subtext, ..TextStyle::default() };
    p.text(&c.title, RectF { x: text_x, y: r.y + 10.0, w: text_w, h: 20.0 }, &title);
    p.text(&c.detail, RectF { x: text_x, y: r.y + 30.0, w: text_w, h: 18.0 }, &sub);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volume_content_shows_percent_and_mute_glyph() {
        let c = popup_content(&PopupKind::Volume { level: 0.42, muted: false });
        assert_eq!((c.title.as_str(), c.detail.as_str(), c.level), ("Volume", "42%", Some(0.42)));
        let m = popup_content(&PopupKind::Volume { level: 0.42, muted: true });
        assert_eq!((m.glyph, m.detail.as_str()), ('\u{E74F}', "Muted"));
    }

    #[test]
    fn bluetooth_content_shows_battery_when_known() {
        let c = popup_content(&PopupKind::Bluetooth { name: "Buds".into(), battery: Some(80) });
        assert_eq!((c.title.as_str(), c.detail.as_str(), c.level), ("Buds", "Connected · 80%", None));
        let n = popup_content(&PopupKind::Bluetooth { name: "Mouse".into(), battery: None });
        assert_eq!(n.detail, "Connected");
    }

    #[test]
    fn caps_and_mic_content() {
        assert_eq!(popup_content(&PopupKind::Caps(true)).detail, "On");
        assert_eq!(popup_content(&PopupKind::Mic(true)).glyph, '\u{EC54}');
        assert_eq!(popup_content(&PopupKind::Brightness(70)).level, Some(0.7));
    }

    #[test]
    fn same_kind_replaces_and_extends() {
        let mut q = PopupQueue::default();
        q.push(PopupKind::Volume { level: 0.2, muted: false }, 0, 1500);
        q.push(PopupKind::Volume { level: 0.4, muted: false }, 1000, 1500);
        assert_eq!(q.current(2400), Some(&PopupKind::Volume { level: 0.4, muted: false }));
        assert_eq!(q.current(2600), None);
    }

    #[test]
    fn different_kind_queues_fifo() {
        let mut q = PopupQueue::default();
        q.push(PopupKind::Caps(true), 0, 1500);
        q.push(PopupKind::Mic(true), 100, 1500);
        assert_eq!(q.current(200), Some(&PopupKind::Caps(true)));
        assert_eq!(q.current(1600), Some(&PopupKind::Mic(true)));
        assert_eq!(q.current(3200), None);
    }

    #[test]
    fn two_reminders_for_the_same_time_both_show() {
        let r = |what: &str| PopupKind::Reminder { what: what.into(), when: "Today, 18:00".into() };
        let mut q = PopupQueue::default();
        q.push(r("a"), 0, 1000);
        q.push(r("b"), 0, 1000);
        q.push(r("c"), 0, 1000);
        assert_eq!(q.current(REMINDER_MS - 1), Some(&r("a")));
        assert_eq!(q.current(REMINDER_MS + 1), Some(&r("b")));
        assert_eq!(q.current(2 * REMINDER_MS + 1), Some(&r("c")));
    }

    #[test]
    fn opening_the_island_keeps_the_reminders_not_shown_yet() {
        let r = |what: &str| PopupKind::Reminder { what: what.into(), when: "Today, 18:00".into() };
        let mut q = PopupQueue::default();
        q.push(r("seen"), 0, 1000);
        q.push(PopupKind::Timer { minutes: 5 }, 0, 1000);
        q.push(r("next"), 0, 1000);
        assert_eq!(q.clear(), [r("next")]);
        assert_eq!(q.current(0), None);
    }

    #[test]
    fn expired_popup_advances() {
        let mut q = PopupQueue::default();
        q.push(PopupKind::Brightness(50), 0, 1000);
        q.push(PopupKind::Caps(false), 0, 1000);
        assert_eq!(q.current(1001), Some(&PopupKind::Caps(false)));
        assert!(q.deadline().is_some());
    }

    #[test]
    fn error_uses_5000ms() {
        let mut q = PopupQueue::default();
        q.push(PopupKind::Error("bad".into()), 0, 1500);
        assert!(q.current(4999).is_some());
        assert!(q.current(5001).is_none());
    }

    #[test]
    fn bluetooth_and_notification_use_3000ms() {
        let mut q = PopupQueue::default();
        q.push(PopupKind::Bluetooth { name: "Buds".into(), battery: Some(80) }, 0, 1500);
        assert!(q.current(2999).is_some());
        assert!(q.current(3001).is_none());
    }

    #[test]
    fn same_kind_waiting_in_queue_is_updated_in_place() {
        let mut q = PopupQueue::default();
        q.push(PopupKind::Caps(true), 0, 1000);
        q.push(PopupKind::Volume { level: 0.1, muted: false }, 0, 1000);
        q.push(PopupKind::Volume { level: 0.9, muted: false }, 10, 1000);
        assert_eq!(q.current(1001), Some(&PopupKind::Volume { level: 0.9, muted: false }));
    }

    #[test]
    #[ignore = "a picture to look at"]
    fn picture_notification_banner() {
        let cfg = crate::config::Config::default();
        let long = "Ana: The train is late. See you at the station around six instead, and bring the blue umbrella from the hall because it will rain all evening. The bus is full too, so maybe take a taxi if you can find one near the square. Ok?";
        for (name, text, at) in [("banner", "Ana: running late", 0), ("banner-long-1", long, 0), ("banner-long-2", long, 3000)] {
            let k = notification(1, "Chat".into(), text, String::new(), &cfg);
            let (w, h) = crate::layout::island_size_dip(&cfg.island, k.size_at(at));
            crate::ui::painter::shot::take(name, w as u32, h as u32, |p| {
                p.round_rect(RectF { x: 0.0, y: 0.0, w, h }, cfg.island.radius_collapsed, Rgba(0x10, 0x10, 0x12, 0xFF));
                draw_at(p, RectF { x: 0.0, y: 0.0, w, h }, &k, at);
            });
        }
    }

    #[test]
    fn a_long_message_comes_two_lines_at_a_time() {
        // Five DIP a letter; lines of the wrap are ten letters.
        let width = |s: &str| s.chars().count() as f32 * 5.0;
        let wrap = |s: &str| s.chars().collect::<Vec<_>>().chunks(10).map(|c| c.iter().collect()).collect::<Vec<String>>();
        let p = pieces(&"x".repeat(45), 1000.0, 20, 0, &width, &wrap);
        assert_eq!(p.iter().map(|p| p.lines).collect::<Vec<_>>(), [2, 2, 1]);
        assert_eq!(p[0].text, format!("{}\n{}", "x".repeat(10), "x".repeat(10)));
        assert!(p[0].w > p[2].w, "as wide as its longer line");
        let p = pieces("short", 1000.0, 20, 6000, &width, &wrap);
        assert_eq!((p.len(), p[0].lines, p[0].ms), (1, 1, 6000), "one line, for the time chosen");
        let p = pieces(&"x".repeat(100), 1000.0, 3, 0, &width, &wrap);
        assert_eq!(p.len(), 2);
        assert!(p[1].text.ends_with('…'), "cut after the lines allowed");
        assert!(reading_ms(150) > reading_ms(20), "more words, more time");
    }

    #[test]
    fn the_sentences_come_one_after_another() {
        let p = |ms| Piece { text: String::new(), w: 0, lines: 1, ms };
        let v = [p(2000), p(3000), p(1000)];
        assert_eq!(piece_at(&v, 0), (0, Some(2000)));
        assert_eq!(piece_at(&v, 2500), (1, Some(2500)));
        assert_eq!(piece_at(&v, 5500), (2, None));
        assert_eq!(piece_at(&v, 99_000), (2, None));
    }

    #[test]
    fn a_notification_is_as_wide_and_high_as_its_words() {
        let pc = |w, lines, ms| Piece { text: "t".into(), w, lines, ms };
        let k = PopupKind::Notification { id: 1, app: "A".into(), text: "t".into(), aumid: String::new(), pieces: vec![pc(300, 2, 2000), pc(500, 1, 3000)], ms: 5000 };
        assert_eq!(k.duration(1500), 5000);
        assert_eq!(k.size_at(100), SizeClass::Banner(300, 2));
        assert_eq!(k.size_at(2100), SizeClass::Banner(500, 1));
        let cfg = crate::config::IslandCfg::default();
        let music = crate::layout::island_size_dip(&cfg, SizeClass::Music);
        assert_eq!(crate::layout::island_size_dip(&cfg, SizeClass::Banner(10, 1)), music, "one short line: the music pill");
        assert!(crate::layout::island_size_dip(&cfg, SizeClass::Banner(10, 2)).1 > music.1, "two lines are taller");
        assert_eq!(crate::layout::island_size_dip(&cfg, SizeClass::Banner(u16::MAX, 1)).0, crate::layout::banner_w_most(&cfg), "never wider than the open island");
    }

    #[test]
    fn the_queue_knows_how_long_a_popup_has_been_up() {
        let mut q = PopupQueue::default();
        q.push(PopupKind::Caps(true), 100, 1000);
        assert_eq!(q.elapsed(400), 300);
        q.current(1200);
        assert_eq!(q.elapsed(1200), 0, "nothing showing");
    }
}
