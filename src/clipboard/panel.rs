//! The clipboard panel: a scrolling strip of cards (text, links, pictures,
//! files) with tabs, search, pin, delete, copy back and drag out.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::ID2D1Bitmap1;
use windows::Win32::System::Ole::DROPEFFECT_COPY;
use windows::Win32::System::SystemInformation::GetTickCount64;

use super::dragout::{self, DragPayload};
use super::imaging;
use crate::i18n::{tr, trf};
use super::store::{ClipItem, ClipKind, ClipStore, MAX_IMAGE_BYTES, MAX_IMAGE_DIR_BYTES, accept_text, classify_text, prune_images};
use super::watch::{self, Captured, Payload};
use crate::config::Rgba;
use crate::events::AppEvent;
use crate::layout::RectF;
use crate::log;
use crate::panels::{Ctx, Panel, PanelId};
use crate::render::device::RenderDevice;
use crate::render::image::{decode_art, exe_icon};
use crate::ui::field::Field;
use crate::ui::hit::{Action, HitRegion};
use crate::ui::painter::{Align, Painter, TextStyle};

const HEAD_H: f32 = 26.0;
const CARD_W: f32 = 132.0;
const CARD_GAP: f32 = 10.0;
const CARD_R: f32 = 14.0;
const FOOT_H: f32 = 26.0;
const SEARCH_W: f32 = 150.0;
const THUMB_PX: u32 = 256;
/// Enough for every card of the shelf bar (30) and then some: fewer, and
/// thumbnails would be dropped and loaded again with every redraw.
const MAX_THUMBS: usize = 40;
const SAVE_EVERY_MS: u64 = 1000;
/// How long the bin waits for the confirming second click.
const CLEAR_CONFIRM_MS: u64 = 3000;
const DANGER: Rgba = Rgba(0xFF, 0x45, 0x3A, 0xFF);
const WHEEL_STEP: f32 = 60.0;

const GLYPH_TEXT: char = '\u{E8A5}';
const GLYPH_LINK: char = '\u{E71B}';
const GLYPH_IMAGE: char = '\u{EB9F}';
const GLYPH_FILES: char = '\u{E8B7}';
const GLYPH_PIN: char = '\u{E718}';
/// "Blocked": keep no more copies from this app.
const GLYPH_SKIP_APP: char = '\u{E733}';
const GLYPH_PINNED: char = '\u{E840}';
const GLYPH_DELETE: char = '\u{E74D}';
const GLYPH_SEARCH: char = '\u{E721}';
const GLYPH_PAUSE: char = '\u{E769}';
const GLYPH_RECORD: char = '\u{E768}';
const GLYPH_EMPTY: char = '\u{E77F}';
const GLYPH_LOCK: char = '\u{E72E}';

const TABS: [(&str, Option<ClipKind>); 5] = [
    (k!("All"), None),
    (k!("Text"), Some(ClipKind::Text)),
    (k!("Links"), Some(ClipKind::Link)),
    (k!("Images"), Some(ClipKind::Image)),
    (k!("Files"), Some(ClipKind::Files)),
];

#[derive(Clone, Debug, PartialEq)]
pub enum ClipAction {
    Tab(Option<ClipKind>),
    FocusSearch,
    Copy(u64),
    /// Lets go of the copies chosen with Shift and a click.
    ChooseNone,
    /// Paste these, one after another.
    PasteAll(Vec<u64>),
    Pin(u64, bool),
    Delete(u64),
    ClearUnpinned,
    TogglePause,
    /// Keep no more copies from the app item `0` came from (#22).
    SkipApp(u64),
    DragStart(u64),
    /// Files or text dropped onto the shelf bar: kept as a new item.
    Keep(Vec<String>, Option<String>),
    /// Clear what isn't pinned, already confirmed (the shelf bar's menu).
    ClearNow,
}

/// Chooses `id`, or lets go of it when it was chosen.
pub fn choose(chosen: &mut Vec<u64>, id: u64) {
    match chosen.iter().position(|c| *c == id) {
        Some(i) => {
            chosen.remove(i);
        }
        None => chosen.push(id),
    }
}

/// Words and signs on the accent colour.
pub fn on_accent(c: Rgba) -> Rgba {
    if c.0 as u32 * 299 + c.1 as u32 * 587 + c.2 as u32 * 114 > 150_000 { Rgba(0x10, 0x10, 0x12, 0xFF) } else { Rgba(0xFF, 0xFF, 0xFF, 0xFF) }
}

/// The mark of a chosen copy: a frame, and which one it is.
pub fn draw_chosen(p: &mut Painter, r: RectF, radius: f32, n: usize) {
    let accent = p.theme.accent;
    p.round_rect_stroke(r, radius, 2.0, accent);
    let dot = RectF { x: r.x + r.w - 23.0, y: r.y + 5.0, w: 18.0, h: 18.0 };
    p.round_rect(dot, 9.0, accent);
    p.text(&n.to_string(), dot, &TextStyle { size: 11.0, weight: 700, color: on_accent(accent), align: Align::Center, ..TextStyle::default() });
}

pub const PASTE_BAR_H: f32 = 30.0;

/// "Paste all (3)" and a way out of choosing, in the middle of `r`: where
/// the two are.
pub fn draw_paste_bar(p: &mut Painter, r: RectF, n: usize) -> (RectF, RectF) {
    let theme = p.theme.clone();
    let words = trf("Paste all ({})", &[&n]);
    let st = TextStyle { size: 12.5, weight: 700, color: on_accent(theme.accent), align: Align::Center, ..TextStyle::default() };
    let w = p.text_width(&words, &st).ceil() + 36.0;
    let all = RectF { x: (r.x + (r.w - w - 36.0) / 2.0).round(), y: r.y, w, h: PASTE_BAR_H };
    let none = RectF { x: all.x + w + 6.0, w: PASTE_BAR_H, ..all };
    p.round_rect(all, PASTE_BAR_H / 2.0, theme.accent);
    p.text(&words, all, &st);
    let t = theme.tint;
    p.round_rect(none, PASTE_BAR_H / 2.0, Rgba(t.0, t.1, t.2, 0xF0));
    p.round_rect(none, PASTE_BAR_H / 2.0, faint(theme.text, 0x24));
    p.icon('\u{E711}', none, 11.0, theme.text);
    (all, none)
}

/// Short "how long ago" for a card footer.
pub fn relative_time(now_ms: i64, at_ms: i64) -> String {
    let s = (now_ms - at_ms).max(0) / 1000;
    match s {
        0..60 => tr("now").into(),
        60..3600 => trf("{}m", &[&(s / 60)]),
        3600..86_400 => trf("{}h", &[&(s / 3600)]),
        _ => trf("{}d", &[&(s / 86_400)]),
    }
}

/// Keeps the strip's scroll offset between the first and last card.
/// Tiles in the clipboard window's gallery: three a row, a little wider
/// than tall, as the wallpapers are.
const TILE_GAP: f32 = 8.0;
/// A tile is at least this wide, and a row has at least three (DIP).
const TILE_MIN_W: f32 = 150.0;

/// `r` cut to the lines of text of `size` that fit in it whole, so none
/// shows only its top half.
fn whole_lines(r: RectF, size: f32) -> RectF {
    let line = (size * 1.33).ceil();
    RectF { h: (r.h / line).floor() * line + 2.0, ..r }
}

/// `n` tiles in rows across `w`, three or more as fit; their rectangles
/// and how tall it all is.
pub fn tiles(n: usize, w: f32, gap: f32) -> (Vec<RectF>, f32) {
    let cols = (((w + gap) / (TILE_MIN_W + gap)).floor() as usize).clamp(3, 8);
    let tw = ((w - gap * (cols - 1) as f32) / cols as f32).floor();
    let th = (tw * 0.8).round();
    let rects: Vec<RectF> = (0..n).map(|i| RectF { x: (i % cols) as f32 * (tw + gap), y: (i / cols) as f32 * (th + gap), w: tw, h: th }).collect();
    let rows = n.div_ceil(cols);
    (rects, (rows as f32 * (th + gap) - gap).max(0.0))
}

/// Narrower than this, the panel lays its cards out as a grid (DIP).
const GRID_UNDER: f32 = 600.0;

/// Cards of these (height, spans both) in two columns `w` wide: each goes
/// under the shorter column, a spanning one under both. Their rectangles
/// (from the top left), and how tall it all is.
pub fn grid(cards: &[(f32, bool)], w: f32, gap: f32) -> (Vec<RectF>, f32) {
    let col = ((w - gap) / 2.0).floor();
    let mut tops = [0.0f32; 2];
    let mut out = Vec::with_capacity(cards.len());
    for &(h, span) in cards {
        if span {
            let y = tops[0].max(tops[1]);
            out.push(RectF { x: 0.0, y, w, h });
            tops = [y + h + gap; 2];
        } else {
            let c = if tops[1] < tops[0] { 1 } else { 0 };
            out.push(RectF { x: c as f32 * (col + gap), y: tops[c], w: col, h });
            tops[c] += h + gap;
        }
    }
    (out, (tops[0].max(tops[1]) - gap).max(0.0))
}

pub fn clamp_scroll(offset: f32, count: usize, card: f32, gap: f32, view: f32) -> f32 {
    let content = count as f32 * (card + gap) - gap;
    offset.clamp(0.0, (content - view).max(0.0))
}

/// The bin clears only on a second click made soon after the first.
pub fn clear_confirmed(armed_at: Option<u64>, now: u64) -> bool {
    armed_at.is_some_and(|t| now.saturating_sub(t) <= CLEAR_CONFIRM_MS)
}

/// The host of a link, for the card's headline.
pub fn link_host(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let host = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    host.strip_prefix("www.").unwrap_or(host)
}

pub fn now_unix_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

pub fn tick_ms() -> u64 {
    unsafe { GetTickCount64() }
}

fn faint(c: Rgba, a: u8) -> Rgba {
    Rgba(c.0, c.1, c.2, a)
}

fn dir() -> PathBuf {
    let d = crate::config::data_dir().join("clipboard");
    let _ = std::fs::create_dir_all(d.join("images"));
    d
}

fn file_name(path: &str) -> &str {
    path.rsplit(['\\', '/']).next().unwrap_or(path)
}

pub struct ClipPanel {
    store: ClipStore,
    next_id: u64,
    tab: Option<ClipKind>,
    search: Field,
    paused: bool,
    scroll: f32,
    thumbs: HashMap<u64, ID2D1Bitmap1>,
    /// "960×640" per saved picture: read once, as the shelf asks every second.
    sizes: HashMap<u64, Option<String>>,
    dirty: bool,
    last_save: u64,
    max_items: usize,
    /// When the bin was clicked once; a second click soon after clears.
    clear_armed: Option<u64>,
    /// Chosen with Shift, in the order of the clicks.
    chosen: Vec<u64>,
}

impl ClipPanel {
    pub fn new() -> Self {
        let max = crate::config::ClipboardCfg::default().max_items;
        let path = dir().join("history.json");
        let mut store = ClipStore::load(&path, max);
        // The first start after Totthodhara 2: its history comes along.
        if !path.exists() {
            store.items = crate::clipbar::import::history(&crate::config::data_dir(), &dir().join("images"));
            if !store.items.is_empty() && let Err(e) = store.save(&path) {
                log::debug(&format!("imported history not saved: {e}"));
            }
        }
        let next_id = store.items.iter().map(|i| i.id).max().unwrap_or(0) + 1;
        ClipPanel {
            store,
            next_id,
            tab: None,
            search: Field::default(),
            paused: false,
            scroll: 0.0,
            thumbs: HashMap::new(),
            sizes: HashMap::new(),
            dirty: false,
            last_save: 0,
            max_items: max,
            clear_armed: None,
            chosen: Vec::new(),
        }
    }

    fn save(&mut self, force: bool) {
        if !self.dirty || (!force && tick_ms().saturating_sub(self.last_save) < SAVE_EVERY_MS) {
            return;
        }
        if let Err(e) = self.store.save(&dir().join("history.json")) {
            log::debug(&format!("clipboard save failed: {e}"));
            return;
        }
        self.dirty = false;
        self.last_save = tick_ms();
    }

    fn delete_files(&mut self, files: Vec<String>) {
        let images = dir().join("images");
        for f in files {
            let _ = std::fs::remove_file(images.join(&f));
        }
    }

    /// Keeps the picture folder under its size cap.
    fn prune_image_dir(&mut self) {
        let images = dir().join("images");
        let sizes: Vec<(String, u64, bool, i64)> = self
            .store
            .items
            .iter()
            .filter_map(|i| {
                let f = i.image_file.clone()?;
                let len = std::fs::metadata(images.join(&f)).map(|m| m.len()).unwrap_or(0);
                Some((f, len, i.pinned, i.at_ms))
            })
            .collect();
        for f in prune_images(&sizes, MAX_IMAGE_DIR_BYTES) {
            if let Some(i) = self.store.items.iter().find(|i| i.image_file.as_deref() == Some(f.as_str())) {
                let id = i.id;
                self.store.remove(id);
            }
            let _ = std::fs::remove_file(images.join(&f));
        }
    }

    fn item(&self, id: u64, kind: ClipKind) -> ClipItem {
        ClipItem { id, kind, text: None, files: vec![], image_file: None, pinned: false, at_ms: now_unix_ms(), private: false, app: None }
    }

    fn capture(&mut self, c: Captured, private: bool, app: Option<String>, dev: &RenderDevice) {
        let id = self.next_id;
        let item = match c {
            Captured::Files(files) => ClipItem { files, ..self.item(id, ClipKind::Files) },
            Captured::Text(t) if accept_text(&t) => ClipItem { kind: classify_text(&t), text: Some(t), ..self.item(id, ClipKind::Text) },
            Captured::Text(_) => return,
            Captured::Image(bytes) => {
                let png = match imaging::to_png(&bytes) {
                    Ok(p) if p.len() <= MAX_IMAGE_BYTES => p,
                    Ok(_) => return,
                    Err(e) => {
                        log::debug(&format!("clipboard image skipped: {e}"));
                        return;
                    }
                };
                let name = format!("{id}.png");
                if let Err(e) = std::fs::write(dir().join("images").join(&name), &png) {
                    log::debug(&format!("clipboard image save failed: {e}"));
                    return;
                }
                ClipItem { image_file: Some(name), ..self.item(id, ClipKind::Image) }
            }
        };
        self.next_id += 1;
        let dropped = self.store.add(ClipItem { private, app, ..item });
        self.delete_files(dropped);
        self.prune_image_dir();
        self.load_thumb(id, dev);
        self.scroll = 0.0;
        self.dirty = true;
        self.save(false);
    }

    fn load_thumb(&mut self, id: u64, dev: &RenderDevice) {
        if self.thumbs.contains_key(&id) {
            return;
        }
        let Some(item) = self.store.items.iter().find(|i| i.id == id) else { return };
        let bmp = match (&item.kind, &item.image_file, item.files.first()) {
            (ClipKind::Image, Some(f), _) => std::fs::read(dir().join("images").join(f))
                .ok()
                .and_then(|b| decode_art(dev, &b, THUMB_PX).ok())
                .map(|a| a.bitmap),
            (ClipKind::Files, _, Some(path)) => exe_icon(dev, path).ok(),
            _ => None,
        };
        if let Some(b) = bmp {
            if self.thumbs.len() >= MAX_THUMBS {
                let keep: Vec<u64> = self.store.items.iter().take(MAX_THUMBS / 2).map(|i| i.id).collect();
                self.thumbs.retain(|k, _| keep.contains(k));
            }
            self.thumbs.insert(id, b);
        }
    }

    /// Puts an item back on the clipboard; true when it worked.
    fn copy_back(&mut self, id: u64, hwnd: HWND) -> bool {
        let Some(item) = self.store.items.iter().find(|i| i.id == id).cloned() else { return false };
        let res = match item.kind {
            ClipKind::Text | ClipKind::Link => watch::write(hwnd, Payload::Text(item.text.as_deref().unwrap_or(""))),
            ClipKind::Files => watch::write(hwnd, Payload::Files(&item.files)),
            ClipKind::Image => {
                let Some(f) = &item.image_file else { return false };
                match std::fs::read(dir().join("images").join(f)) {
                    Ok(png) => match imaging::png_to_dib(&png) {
                        Ok(dib) => watch::write(hwnd, Payload::Image { png: &png, dib: &dib }),
                        Err(e) => Err(e),
                    },
                    Err(e) => {
                        log::debug(&format!("clipboard image missing: {e}"));
                        return false;
                    }
                }
            }
        };
        if let Err(e) = res {
            log::debug(&format!("copy back failed: {e}"));
            return false;
        }
        // It keeps its place: a list that moves under the pointer loses
        // what one was about to click next.
        true
    }

    fn drag_out(&mut self, id: u64) {
        let Some(item) = self.store.items.iter().find(|i| i.id == id).cloned() else { return };
        let image_path: Vec<String> =
            item.image_file.iter().map(|f| dir().join("images").join(f).to_string_lossy().into_owned()).collect();
        let res = match item.kind {
            ClipKind::Text | ClipKind::Link => dragout::drag(DragPayload::Text(item.text.as_deref().unwrap_or("")), DROPEFFECT_COPY),
            ClipKind::Files => dragout::drag(DragPayload::Files(&item.files), DROPEFFECT_COPY),
            ClipKind::Image => dragout::drag(DragPayload::Files(&image_path), DROPEFFECT_COPY),
        };
        if let Err(e) = res {
            log::debug(&format!("drag out failed: {e}"));
        }
    }

    fn draw_head(&self, p: &mut Painter, r: RectF, hits: &mut Vec<HitRegion>) {
        let x = self.draw_tabs(p, r, hits);
        let search_x = self.draw_tools(p, r, hits);
        if self.paused {
            let theme = p.theme.clone();
            let note = RectF { x: x + 6.0, w: search_x - x - 12.0, ..r };
            p.text(tr("Paused"), note, &TextStyle { size: 11.0, weight: 600, color: theme.accent, ..TextStyle::default() });
        }
    }

    /// The kinds to show, from the left of `r`; where they end.
    fn draw_tabs(&self, p: &mut Painter, r: RectF, hits: &mut Vec<HitRegion>) -> f32 {
        let theme = p.theme.clone();
        let mut x = r.x;
        for (label, kind) in TABS {
            let label = tr(label);
            let on = self.tab == kind;
            let st = TextStyle {
                size: 11.5,
                weight: 600,
                color: if on { theme.text } else { theme.subtext },
                align: Align::Center,
                ..TextStyle::default()
            };
            let w = 12.0 + p.text_width(label, &st).ceil();
            let pill = RectF { x, y: r.y, w, h: r.h };
            if on {
                p.round_rect(pill, r.h / 2.0, faint(theme.text, 0x1F));
            }
            p.text(label, pill, &st);
            hits.push(HitRegion { rect: pill, action: Action::Clip(ClipAction::Tab(kind)), drag: false });
            x += w + 2.0;
        }
        x
    }

    /// Search, pause and clear, from the right of `r`; where the search starts.
    fn draw_tools(&self, p: &mut Painter, r: RectF, hits: &mut Vec<HitRegion>) -> f32 {
        let theme = p.theme.clone();
        let right = r.x + r.w;
        let armed = clear_confirmed(self.clear_armed, tick_ms());
        let clear = if armed {
            let st = TextStyle { size: 11.0, weight: 600, color: DANGER, align: Align::Center, ..TextStyle::default() };
            let words = tr("Clear unpinned?");
            let w = (p.text_width(words, &st).ceil() + 20.0).max(104.0);
            let c = RectF { x: right - w, y: r.y, w, h: r.h };
            p.round_rect(c, r.h / 2.0, faint(DANGER, 0x33));
            p.text(words, c, &st);
            c
        } else {
            let c = RectF { x: right - 24.0, y: r.y, w: 24.0, h: r.h };
            p.icon(GLYPH_DELETE, c, 12.0, theme.subtext);
            c
        };
        hits.push(HitRegion { rect: clear, action: Action::Clip(ClipAction::ClearUnpinned), drag: false });
        let pause = RectF { x: clear.x - 26.0, w: 24.0, ..clear };
        let (g, c) = if self.paused { (GLYPH_RECORD, theme.accent) } else { (GLYPH_PAUSE, theme.subtext) };
        p.icon(g, pause, 12.0, c);
        hits.push(HitRegion { rect: pause, action: Action::Clip(ClipAction::TogglePause), drag: false });
        let sw = SEARCH_W.min(pause.x - 6.0 - r.x).max(60.0);
        let search = RectF { x: pause.x - 6.0 - sw, y: r.y, w: sw, h: r.h };
        p.round_rect(search, r.h / 2.0, faint(theme.text, if self.search.active() { 0x24 } else { 0x14 }));
        p.icon(GLYPH_SEARCH, RectF { x: search.x + 6.0, w: 18.0, ..search }, 11.0, theme.subtext);
        let field = RectF { x: search.x + 26.0, w: search.w - 32.0, ..search };
        self.search.draw(p, field, tr("Search"), 12.0);
        hits.push(HitRegion { rect: search, action: Action::Clip(ClipAction::FocusSearch), drag: false });
        search.x
    }

    /// A gallery of tiles, three to a row, scrolled up and down.
    fn draw_gallery(&mut self, p: &mut Painter, view: RectF, shown: &[ClipItem], hits: &mut Vec<HitRegion>) {
        let (rects, total) = tiles(shown.len(), view.w, TILE_GAP);
        // The last row can be scrolled clear of the button over it.
        let total = total + if self.chosen.is_empty() { 0.0 } else { PASTE_BAR_H + 16.0 };
        self.scroll = self.scroll.clamp(0.0, (total - view.h).max(0.0));
        let now = now_unix_ms();
        p.push_clip(view);
        for (it, r) in shown.iter().zip(&rects) {
            let r = RectF { x: view.x + r.x, y: view.y + r.y - self.scroll, ..*r };
            if r.y + r.h < view.y || r.y > view.y + view.h {
                continue;
            }
            self.draw_tile(p, r, it, now, hits);
            if let Some(n) = self.chosen.iter().position(|c| *c == it.id) {
                draw_chosen(p, r, 10.0, n + 1);
            }
        }
        p.pop_clip();
        hits.retain(|h| !matches!(h.action, Action::Clip(_)) || h.rect.y < view.y || overlaps(h.rect, view));
        if !self.chosen.is_empty() {
            let (all, none) = draw_paste_bar(p, RectF { y: view.y + view.h - PASTE_BAR_H - 6.0, ..view }, self.chosen.len());
            hits.push(HitRegion { rect: all, action: Action::Clip(ClipAction::PasteAll(self.chosen.clone())), drag: false });
            hits.push(HitRegion { rect: none, action: Action::Clip(ClipAction::ChooseNone), drag: false });
        }
    }

    /// One tile: a picture filling it with its age over it, or the words
    /// from the top; pin and delete at the bottom right.
    fn draw_tile(&self, p: &mut Painter, r: RectF, it: &ClipItem, now: i64, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        const R: f32 = 10.0;
        const FOOT: f32 = 22.0;
        let white = Rgba(0xFF, 0xFF, 0xFF, 0xFF);
        let picture = match (it.kind, self.thumbs.get(&it.id)) {
            (ClipKind::Image, Some(b)) => Some(b),
            _ => None,
        };
        p.round_rect(r, R, faint(theme.text, 0x12));
        hits.push(HitRegion { rect: RectF { h: r.h - FOOT, ..r }, action: Action::Clip(ClipAction::Copy(it.id)), drag: false });
        let body = RectF { x: r.x + 8.0, y: r.y + 7.0, w: r.w - 16.0, h: r.h - FOOT - 9.0 };
        match it.kind {
            ClipKind::Image => match picture {
                Some(b) => p.image(b, r, R),
                None => p.icon(GLYPH_IMAGE, body, 20.0, theme.subtext),
            },
            ClipKind::Text | ClipKind::Link if it.private => {
                p.icon(GLYPH_LOCK, RectF { w: 18.0, h: 18.0, ..body }, 13.0, theme.accent);
                let dots = TextStyle { size: 14.0, weight: 700, color: theme.text, ..TextStyle::default() };
                p.text(&"\u{2022}".repeat(8), RectF { y: body.y + 22.0, h: 20.0, ..body }, &dots);
            }
            ClipKind::Text => {
                let st = TextStyle { size: 11.5, color: theme.text, ellipsis: false, ..TextStyle::default() };
                let t: String = it.text.as_deref().unwrap_or("").chars().take(300).collect();
                if let Some(l) = p.lines(t.trim(), body.w, &st) {
                    p.push_clip(whole_lines(body, st.size));
                    p.draw_lines(&l, body.x, body.y, theme.text);
                    p.pop_clip();
                }
            }
            ClipKind::Link => {
                let url = it.text.as_deref().unwrap_or("").trim();
                p.icon(GLYPH_LINK, RectF { w: 16.0, h: 16.0, ..body }, 12.0, theme.accent);
                let host = TextStyle { size: 12.0, weight: 700, color: theme.text, ..TextStyle::default() };
                p.text(link_host(url), RectF { y: body.y + 20.0, h: 17.0, ..body }, &host);
                let st = TextStyle { size: 10.5, color: theme.accent, ellipsis: false, ..TextStyle::default() };
                if let Some(l) = p.lines(url, body.w, &st) {
                    let rest = RectF { y: body.y + 39.0, h: (body.h - 39.0).max(0.0), ..body };
                    p.push_clip(whole_lines(rest, st.size));
                    p.draw_lines(&l, rest.x, rest.y, theme.accent);
                    p.pop_clip();
                }
            }
            ClipKind::Files => {
                let icon = RectF { x: body.x, y: body.y, w: 28.0, h: 28.0 };
                match self.thumbs.get(&it.id) {
                    Some(b) => p.image(b, icon, 0.0),
                    None => p.icon(GLYPH_FILES, icon, 20.0, theme.accent),
                }
                let first = it.files.first().map_or("", |f| file_name(f));
                let name = TextStyle { size: 11.5, weight: 600, color: theme.text, ..TextStyle::default() };
                p.text(first, RectF { y: body.y + 32.0, h: 16.0, ..body }, &name);
                if it.files.len() > 1 {
                    let st = TextStyle { size: 10.5, color: theme.subtext, ..TextStyle::default() };
                    p.text(&trf("+{} more", &[&(it.files.len() - 1)]), RectF { y: body.y + 49.0, h: 14.0, ..body }, &st);
                }
            }
        }
        // The foot: age at the left, pin and delete at the right. Over a
        // picture: white, on a dark shade, as the wallpapers' names are.
        let foot = RectF { x: r.x + 8.0, y: r.y + r.h - FOOT, w: r.w - 12.0, h: FOOT - 2.0 };
        let on_pic = picture.is_some();
        if on_pic {
            p.push_clip(RectF { y: r.y + r.h - FOOT - 6.0, h: FOOT + 6.0, ..r });
            p.round_rect(r, R, Rgba(0, 0, 0, 0x70));
            p.pop_clip();
        }
        let ink = if on_pic { white } else { theme.subtext };
        let age = TextStyle { size: 10.5, weight: 600, color: if on_pic { white } else { theme.subtext }, ..TextStyle::default() };
        p.text(&relative_time(now, it.at_ms), RectF { w: 50.0, ..foot }, &age);
        let del = RectF { x: foot.x + foot.w - 20.0, w: 20.0, ..foot };
        p.icon(GLYPH_DELETE, del, 10.5, ink);
        hits.push(HitRegion { rect: del, action: Action::Clip(ClipAction::Delete(it.id)), drag: false });
        let pin = RectF { x: del.x - 21.0, ..del };
        let (g, c) = if it.pinned { (GLYPH_PINNED, theme.accent) } else { (GLYPH_PIN, ink) };
        p.icon(g, pin, 10.5, c);
        hits.push(HitRegion { rect: pin, action: Action::Clip(ClipAction::Pin(it.id, !it.pinned)), drag: false });
    }

    fn draw_card(&self, p: &mut Painter, r: RectF, it: &ClipItem, now: i64, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        p.round_rect(r, CARD_R, faint(theme.text, 0x12));
        let body = RectF { x: r.x + 10.0, y: r.y + 10.0, w: r.w - 20.0, h: r.h - FOOT_H - 12.0 };
        hits.push(HitRegion { rect: RectF { h: r.h - FOOT_H, ..r }, action: Action::Clip(ClipAction::Copy(it.id)), drag: false });
        match it.kind {
            ClipKind::Image => match self.thumbs.get(&it.id) {
                Some(b) => p.image(b, RectF { x: r.x + 4.0, y: r.y + 4.0, w: r.w - 8.0, h: r.h - FOOT_H - 6.0 }, CARD_R - 4.0),
                None => p.icon(GLYPH_IMAGE, body, 22.0, theme.subtext),
            },
            ClipKind::Text | ClipKind::Link if it.private => {
                p.icon(GLYPH_LOCK, RectF { w: 20.0, h: 20.0, ..body }, 14.0, theme.accent);
                let dots = TextStyle { size: 16.0, weight: 700, color: theme.text, ..TextStyle::default() };
                p.text(&"\u{2022}".repeat(8), RectF { y: body.y + 28.0, h: 22.0, ..body }, &dots);
                let st = TextStyle { size: 11.0, color: theme.subtext, ellipsis: false, ..TextStyle::default() };
                p.text(tr("Hidden (password). Click to copy it again."), RectF { y: body.y + 54.0, h: body.h - 54.0, ..body }, &st);
            }
            ClipKind::Text => {
                // From the top down, so a short text leaves no empty card above it.
                let st = TextStyle { size: 12.0, color: theme.text, ellipsis: false, ..TextStyle::default() };
                let t: String = it.text.as_deref().unwrap_or("").chars().take(400).collect();
                if let Some(l) = p.lines(t.trim(), body.w, &st) {
                    p.push_clip(body);
                    p.draw_lines(&l, body.x, body.y, theme.text);
                    p.pop_clip();
                }
            }
            ClipKind::Link => {
                let url = it.text.as_deref().unwrap_or("").trim();
                p.icon(GLYPH_LINK, RectF { w: 20.0, h: 20.0, ..body }, 14.0, theme.accent);
                let host = TextStyle { size: 13.0, weight: 700, color: theme.text, ..TextStyle::default() };
                p.text(link_host(url), RectF { y: body.y + 24.0, h: 20.0, ..body }, &host);
                let st = TextStyle { size: 11.0, color: theme.accent, ellipsis: false, ..TextStyle::default() };
                p.text(url, RectF { y: body.y + 46.0, h: body.h - 46.0, ..body }, &st);
            }
            ClipKind::Files => {
                let icon = RectF { x: body.x, y: body.y, w: 32.0, h: 32.0 };
                match self.thumbs.get(&it.id) {
                    Some(b) => p.image(b, icon, 0.0),
                    None => p.icon(GLYPH_FILES, icon, 22.0, theme.accent),
                }
                let first = it.files.first().map_or("", |f| file_name(f));
                let name = TextStyle { size: 12.0, weight: 600, color: theme.text, ellipsis: false, ..TextStyle::default() };
                p.text(first, RectF { y: body.y + 38.0, h: 34.0, ..body }, &name);
                if it.files.len() > 1 {
                    let more = trf("+{} more", &[&(it.files.len() - 1)]);
                    let st = TextStyle { size: 11.0, color: theme.subtext, ..TextStyle::default() };
                    p.text(&more, RectF { y: body.y + 74.0, h: 16.0, ..body }, &st);
                }
            }
        }
        // Footer: kind + age, pin and delete.
        let foot = RectF { x: r.x + 10.0, y: r.y + r.h - FOOT_H, w: r.w - 14.0, h: FOOT_H - 4.0 };
        let glyph = match it.kind {
            ClipKind::Text => GLYPH_TEXT,
            ClipKind::Link => GLYPH_LINK,
            ClipKind::Image => GLYPH_IMAGE,
            ClipKind::Files => GLYPH_FILES,
        };
        p.icon(glyph, RectF { w: 14.0, ..foot }, 10.0, theme.subtext);
        let age = TextStyle { size: 10.5, weight: 600, color: theme.subtext, ..TextStyle::default() };
        p.text(&relative_time(now, it.at_ms), RectF { x: foot.x + 18.0, w: 40.0, ..foot }, &age);
        let del = RectF { x: foot.x + foot.w - 22.0, w: 22.0, ..foot };
        p.icon(GLYPH_DELETE, del, 11.0, theme.subtext);
        hits.push(HitRegion { rect: del, action: Action::Clip(ClipAction::Delete(it.id)), drag: false });
        let pin = RectF { x: del.x - 24.0, ..del };
        let (g, c) = if it.pinned { (GLYPH_PINNED, theme.accent) } else { (GLYPH_PIN, theme.subtext) };
        p.icon(g, pin, 11.0, c);
        hits.push(HitRegion { rect: pin, action: Action::Clip(ClipAction::Pin(it.id, !it.pinned)), drag: false });
        if it.app.is_some() {
            let skip = RectF { x: pin.x - 24.0, ..pin };
            p.icon(GLYPH_SKIP_APP, skip, 11.0, theme.subtext);
            hits.push(HitRegion { rect: skip, action: Action::Clip(ClipAction::SkipApp(it.id)), drag: false });
        }
    }

    /// How tall a card `w` wide is in the window's grid, and whether it
    /// spans both columns (pictures, to be seen well).
    fn grid_card(&self, p: &Painter, it: &ClipItem, col: f32, full: f32) -> (f32, bool) {
        let text_h = |s: &str, w: f32, size: f32, max_lines: f32| -> f32 {
            let st = TextStyle { size, ellipsis: false, ..TextStyle::default() };
            let line = size * 1.34;
            let h = p
                .lines(s, w, &st)
                .and_then(|l| {
                    let mut m = windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_METRICS::default();
                    unsafe { l.GetMetrics(&mut m) }.ok().map(|_| m.height)
                })
                .unwrap_or(line);
            h.clamp(line, line * max_lines).ceil()
        };
        let inner = col - 20.0;
        let body = match it.kind {
            ClipKind::Image => {
                let aspect = self.thumbs.get(&it.id).map(|b| {
                    let s = unsafe { b.GetPixelSize() };
                    s.height as f32 / s.width.max(1) as f32
                });
                let h = ((full - 8.0) * aspect.unwrap_or(0.56)).clamp(90.0, 260.0);
                return (h + FOOT_H + 6.0, true);
            }
            _ if it.private => 80.0,
            ClipKind::Text => text_h(it.text.as_deref().unwrap_or("").chars().take(400).collect::<String>().trim(), inner, 12.0, 7.0),
            ClipKind::Link => 46.0 + text_h(it.text.as_deref().unwrap_or("").trim(), inner, 11.0, 2.0),
            ClipKind::Files => 74.0 + if it.files.len() > 1 { 18.0 } else { 0.0 },
        };
        (body + FOOT_H + 14.0, false)
    }

    fn draw_grid(&mut self, p: &mut Painter, view: RectF, shown: &[ClipItem], hits: &mut Vec<HitRegion>) {
        let col = ((view.w - CARD_GAP) / 2.0).floor();
        let sizes: Vec<(f32, bool)> = shown.iter().map(|it| self.grid_card(p, it, col, view.w)).collect();
        let (rects, total) = grid(&sizes, view.w, CARD_GAP);
        self.scroll = self.scroll.clamp(0.0, (total - view.h).max(0.0));
        let now = now_unix_ms();
        p.push_clip(view);
        for (it, r) in shown.iter().zip(&rects) {
            let r = RectF { x: view.x + r.x, y: view.y + r.y - self.scroll, ..*r };
            if r.y + r.h < view.y || r.y > view.y + view.h {
                continue;
            }
            self.draw_card(p, r, it, now, hits);
        }
        p.pop_clip();
        hits.retain(|h| !matches!(h.action, Action::Clip(_)) || h.rect.y < view.y || overlaps(h.rect, view));
    }

    fn draw_empty(&self, p: &mut Painter, r: RectF) {
        let theme = p.theme.clone();
        let mid = r.y + r.h / 2.0;
        p.icon(GLYPH_EMPTY, RectF { y: mid - 46.0, h: 30.0, ..r }, 22.0, theme.subtext);
        let (title, sub) = if self.search.text.is_empty() {
            (tr("Nothing copied yet"), tr("Copy text, links, pictures or files and they show up here"))
        } else {
            (tr("No matches"), tr("Try another word, or another tab"))
        };
        let t = TextStyle { size: 14.0, weight: 700, color: theme.text, align: Align::Center, ..TextStyle::default() };
        p.text(title, RectF { y: mid - 10.0, h: 20.0, ..r }, &t);
        let s = TextStyle { size: 12.0, color: theme.subtext, align: Align::Center, ..TextStyle::default() };
        p.text(sub, RectF { y: mid + 12.0, h: 18.0, ..r }, &s);
    }
}

impl Panel for ClipPanel {
    fn id(&self) -> PanelId {
        PanelId::Clipboard
    }

    fn on_open(&mut self, ctx: &mut Ctx) {
        let ids: Vec<u64> = self.store.items.iter().take(MAX_THUMBS).map(|i| i.id).collect();
        for id in ids {
            self.load_thumb(id, ctx.dev);
        }
    }

    fn on_close(&mut self, _ctx: &mut Ctx) {
        self.search.release();
        self.clear_armed = None;
        self.chosen.clear();
        self.save(true);
    }

    fn draw(&mut self, p: &mut Painter, area: RectF, hits: &mut Vec<HitRegion>) {
        let head = RectF { h: HEAD_H, ..area };
        self.draw_head(p, head, hits);
        let strip = RectF { y: area.y + HEAD_H + 10.0, h: area.h - HEAD_H - 12.0, ..area };
        let shown: Vec<ClipItem> = self.store.search(&self.search.text, self.tab).into_iter().cloned().collect();
        if shown.is_empty() {
            self.draw_empty(p, strip);
            return;
        }
        // Tiles, as in the clipboard window, scrolled up and down.
        self.draw_gallery(p, strip, &shown, hits);
    }

    fn draw_window(&mut self, p: &mut Painter, head: RectF, area: RectF, hits: &mut Vec<HitRegion>) {
        // Search, pause and clear in the title row; the kinds under it.
        self.draw_tools(p, head, hits);
        let tabs = RectF { h: HEAD_H, ..area };
        let x = self.draw_tabs(p, tabs, hits);
        if self.paused {
            let theme = p.theme.clone();
            p.text(tr("Paused"), RectF { x: x + 6.0, w: tabs.x + tabs.w - x - 6.0, ..tabs }, &TextStyle { size: 11.0, weight: 600, color: theme.accent, ..TextStyle::default() });
        }
        let view = RectF { y: area.y + HEAD_H + 8.0, h: area.h - HEAD_H - 8.0, ..area };
        let shown: Vec<ClipItem> = self.store.search(&self.search.text, self.tab).into_iter().cloned().collect();
        if shown.is_empty() {
            self.draw_empty(p, view);
            return;
        }
        self.draw_gallery(p, view, &shown, hits);
    }

    fn on_action(&mut self, a: &Action, ctx: &mut Ctx) -> bool {
        let Action::Clip(a) = a else { return false };
        match a {
            ClipAction::Tab(k) => {
                self.tab = *k;
                self.scroll = 0.0;
            }
            ClipAction::FocusSearch => self.search.focus(ctx.hwnd),
            ClipAction::ChooseNone => self.chosen.clear(),
            ClipAction::PasteAll(ids) => {
                self.search.release();
                self.chosen.clear();
                let items: Vec<ClipItem> = ids.iter().filter_map(|id| self.store.items.iter().find(|i| i.id == *id).cloned()).collect();
                super::together::paste(ctx.hwnd, items, dir().join("images"));
            }
            ClipAction::Copy(id) if crate::clipbar::shifts::held_to_choose() => choose(&mut self.chosen, *id),
            ClipAction::Copy(id) => {
                self.search.release();
                self.chosen.clear();
                if self.copy_back(*id, ctx.hwnd) {
                    let (fg, class) = watch::foreground();
                    if watch::should_paste(ctx.cfg.clipboard.paste_on_click, class.as_deref(), fg == ctx.hwnd) {
                        watch::send_paste();
                    }
                }
            }
            ClipAction::SkipApp(id) => {
                let Some(app) = self.store.items.iter().find(|i| i.id == *id).and_then(|i| i.app.clone()) else { return true };
                let mut skip = ctx.cfg.clipboard.skip_apps.clone();
                if !skip.contains(&app) {
                    skip.push(app.clone());
                }
                if let Err(e) = crate::settings::edit::save_key("clipboard", "skip_apps", &crate::settings::edit::toml_array(&skip)) {
                    log::debug(&format!("clipboard: {e}"));
                }
                // Its copies that aren't pinned go too.
                let gone: Vec<u64> = self.store.items.iter().filter(|i| !i.pinned && i.app.as_deref() == Some(&app)).map(|i| i.id).collect();
                for id in gone {
                    let f = self.store.remove(id);
                    self.delete_files(f.into_iter().collect());
                    self.thumbs.remove(&id);
                }
                self.dirty = true;
                self.save(false);
            }
            ClipAction::Pin(id, on) => {
                self.store.pin(*id, *on);
                self.dirty = true;
                self.save(false);
            }
            ClipAction::Delete(id) => {
                let f = self.store.remove(*id);
                self.delete_files(f.into_iter().collect());
                self.thumbs.remove(id);
                self.dirty = true;
                self.save(false);
            }
            ClipAction::Keep(files, text) => {
                let c = match (files.is_empty(), text) {
                    (false, _) => Captured::Files(files.clone()),
                    (true, Some(t)) => Captured::Text(t.clone()),
                    (true, None) => return false,
                };
                self.capture(c, false, None, ctx.dev);
            }
            ClipAction::ClearUnpinned | ClipAction::ClearNow => {
                if *a == ClipAction::ClearUnpinned && !clear_confirmed(self.clear_armed, tick_ms()) {
                    self.clear_armed = Some(tick_ms());
                    return true;
                }
                self.clear_armed = None;
                let files = self.store.clear_unpinned();
                self.delete_files(files);
                self.thumbs.retain(|_, _| false);
                self.dirty = true;
                self.save(true);
            }
            ClipAction::TogglePause => self.paused = !self.paused,
            ClipAction::DragStart(id) => self.drag_out(*id),
        }
        // One that is gone can't be pasted.
        let items = &self.store.items;
        self.chosen.retain(|c| items.iter().any(|i| i.id == *c));
        true
    }

    fn on_event(&mut self, e: &AppEvent, ctx: &mut Ctx) -> bool {
        if !matches!(e, AppEvent::ClipboardChanged) || !ctx.cfg.clipboard.enabled {
            return false;
        }
        if self.max_items != ctx.cfg.clipboard.max_items {
            self.max_items = ctx.cfg.clipboard.max_items;
            self.store.set_max(self.max_items);
        }
        match watch::read(ctx.hwnd, self.paused, ctx.cfg.clipboard.capture_private, &ctx.cfg.clipboard.skip_apps) {
            Some((c, private, app)) => {
                self.capture(c, private, app, ctx.dev);
                true
            }
            None => {
                self.save(false);
                false
            }
        }
    }

    fn on_char(&mut self, c: char, _ctx: &mut Ctx) -> bool {
        if !self.search.active() {
            return false;
        }
        if c == '\u{1b}' && self.search.text.is_empty() {
            self.search.release();
            return true;
        }
        self.search.type_char(c);
        self.scroll = 0.0;
        true
    }

    fn on_wheel(&mut self, delta: i32) -> bool {
        self.scroll -= delta as f32 / 120.0 * WHEEL_STEP;
        true
    }

    fn shelf_cards(&mut self, dev: &RenderDevice, max: usize) -> Option<Vec<crate::clipbar::Card>> {
        let ids: Vec<u64> = self.store.items.iter().take(max).filter(|i| matches!(i.kind, ClipKind::Image | ClipKind::Files)).map(|i| i.id).collect();
        for id in ids {
            self.load_thumb(id, dev);
        }
        for i in self.store.items.iter().take(max).filter(|i| i.kind == ClipKind::Image) {
            if !self.sizes.contains_key(&i.id) {
                let size = i.image_file.as_ref().and_then(|f| imaging_size(&dir().join("images").join(f)));
                self.sizes.insert(i.id, size);
            }
        }
        let sizes = &self.sizes;
        let cards = self
            .store
            .items
            .iter()
            .take(max)
            .map(|i| {
                let label = match i.kind {
                    _ if i.private => "\u{2022}".repeat(8),
                    ClipKind::Text => i.text.as_deref().unwrap_or("").split_whitespace().collect::<Vec<_>>().join(" ").chars().take(120).collect(),
                    ClipKind::Link => link_host(i.text.as_deref().unwrap_or("").trim()).to_string(),
                    ClipKind::Image => sizes.get(&i.id).cloned().flatten().unwrap_or_else(|| tr("Picture").into()),
                    ClipKind::Files if i.files.len() > 1 => trf("{} and {} more", &[&file_name(&i.files[0]), &(i.files.len() - 1)]),
                    ClipKind::Files => i.files.first().map_or("", |f| file_name(f)).to_string(),
                };
                let text = if i.private { None } else { i.text.clone() };
                crate::clipbar::Card {
                    id: i.id,
                    kind: i.kind,
                    label,
                    text,
                    pinned: i.pinned,
                    private: i.private,
                    thumb: self.thumbs.get(&i.id).cloned(),
                    image: i.image_file.as_ref().map(|f| dir().join("images").join(f)),
                    files: if i.private { Vec::new() } else { i.files.clone() },
                }
            })
            .collect();
        Some(cards)
    }
}

/// "960x640" for a saved picture, read from its PNG header.
fn imaging_size(path: &std::path::Path) -> Option<String> {
    use std::io::Read;
    let mut head = [0u8; 24];
    std::fs::File::open(path).ok()?.read_exact(&mut head).ok()?;
    if &head[1..4] != b"PNG" {
        return None;
    }
    let w = u32::from_be_bytes(head[16..20].try_into().ok()?);
    let h = u32::from_be_bytes(head[20..24].try_into().ok()?);
    Some(format!("{w}\u{00D7}{h}"))
}

impl Drop for ClipPanel {
    fn drop(&mut self) {
        self.save(true);
    }
}

fn overlaps(a: RectF, b: RectF) -> bool {
    a.x < b.x + b.w && a.x + a.w > b.x
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_gallery_puts_three_tiles_in_a_row() {
        let (r, total) = tiles(4, 380.0, 8.0);
        assert_eq!((r[0].x, r[1].x, r[2].x), (0.0, r[0].w + 8.0, 2.0 * (r[0].w + 8.0)));
        assert!(r[2].x + r[2].w <= 380.0);
        assert_eq!((r[3].x, r[3].y), (0.0, r[0].h + 8.0));
        assert_eq!(total, 2.0 * r[0].h + 8.0);
        assert_eq!(tiles(0, 380.0, 8.0).1, 0.0);
    }

    #[test]
    fn the_grid_fills_the_shorter_column_and_pictures_span_both() {
        let (r, total) = grid(&[(100.0, false), (40.0, false), (30.0, false), (80.0, true), (20.0, false)], 410.0, 10.0);
        assert_eq!((r[0].x, r[0].y), (0.0, 0.0));
        assert_eq!((r[1].x, r[1].y), (210.0, 0.0));
        assert_eq!((r[2].x, r[2].y), (210.0, 50.0), "under the shorter column");
        assert_eq!((r[3].x, r[3].y, r[3].w), (0.0, 110.0, 410.0), "a picture below both");
        assert_eq!(r[4].y, 200.0);
        assert_eq!(total, 220.0);
    }

    #[test]
    fn copies_are_chosen_in_order_and_a_second_click_lets_go() {
        let mut c = Vec::new();
        for id in [4, 7, 2, 7] {
            choose(&mut c, id);
        }
        assert_eq!(c, [4, 2]);
    }

    #[test]
    fn relative_times_read_naturally() {
        let now = 10_000_000;
        assert_eq!(relative_time(now, now - 5_000), "now");
        assert_eq!(relative_time(now, now - 3 * 60_000), "3m");
        assert_eq!(relative_time(now, now - 5 * 3_600_000), "5h");
        assert_eq!(relative_time(now + 3 * 86_400_000, now), "3d");
        assert_eq!(relative_time(now, now + 1_000), "now", "clock skew");
    }

    #[test]
    fn scroll_stays_within_the_strip() {
        // 5 cards of 100 + 10 gap = 540 wide content; 300 view.
        assert_eq!(clamp_scroll(-50.0, 5, 100.0, 10.0, 300.0), 0.0);
        assert_eq!(clamp_scroll(1000.0, 5, 100.0, 10.0, 300.0), 240.0);
        assert_eq!(clamp_scroll(100.0, 5, 100.0, 10.0, 300.0), 100.0);
        assert_eq!(clamp_scroll(100.0, 2, 100.0, 10.0, 300.0), 0.0, "fits: no scroll");
    }

    #[test]
    fn clear_needs_a_second_click_soon_after_the_first() {
        assert!(!clear_confirmed(None, 5_000));
        assert!(clear_confirmed(Some(5_000), 6_000));
        assert!(!clear_confirmed(Some(5_000), 5_000 + CLEAR_CONFIRM_MS + 1));
    }

    #[test]
    fn link_host_strips_scheme_path_and_www() {
        assert_eq!(link_host("https://www.example.com/a/b?c"), "example.com");
        assert_eq!(link_host("http://x.y:8080"), "x.y:8080");
        assert_eq!(link_host("https://sub.site.io"), "sub.site.io");
    }

    #[test]
    #[ignore = "a picture for the README"]
    fn picture_clipboard() {
        use crate::ui::painter::shot;
        let now = now_unix_ms();
        let item = |id: u64, kind, text: &str, ago: i64, pinned| ClipItem { id, kind, text: Some(text.into()), files: Vec::new(), image_file: None, pinned, at_ms: now - ago * 60_000, private: false , app: None};
        let mut c = ClipPanel::new();
        c.store = ClipStore::new(50);
        c.store.items = vec![
            item(1, ClipKind::Text, "Bread, olive oil, tomatoes and two lemons for Friday", 1, false),
            ClipItem { text: None, image_file: Some("x".into()), ..item(2, ClipKind::Image, "", 6, false) },
            item(3, ClipKind::Link, "https://github.com/hungry-detective/Totthodhara", 14, true),
            ClipItem { text: None, files: vec!["D:\\Trip\\Plan.pdf".into()], ..item(4, ClipKind::Files, "", 50, false) },
            item(5, ClipKind::Text, "The train leaves at 9:42 from platform 3", 200, false),
        ];
        shot::tab(PanelId::Clipboard, |p, area, hits| {
            c.thumbs.insert(2, shot::landscape(p, 320, 200, 1));
            c.draw(p, area, hits);
        });
    }

    #[test]
    #[ignore = "a picture to look at"]
    fn picture_clipboard_window() {
        use crate::clipbar::board;
        use crate::ui::painter::shot;
        let now = now_unix_ms();
        let item = |id: u64, kind, text: &str, ago: i64| ClipItem { id, kind, text: Some(text.into()), files: Vec::new(), image_file: None, pinned: false, at_ms: now - ago * 60_000, private: false, app: None };
        let mut c = ClipPanel::new();
        c.store = ClipStore::new(50);
        c.store.items = vec![
            ClipItem { text: None, image_file: Some("x".into()), ..item(1, ClipKind::Image, "", 1) },
            item(2, ClipKind::Text, "Bread, olive oil, tomatoes and two lemons for Friday", 3),
            item(3, ClipKind::Link, "https://github.com/hungry-detective/Totthodhara", 14),
            ClipItem { text: None, image_file: Some("y".into()), ..item(4, ClipKind::Image, "", 20) },
            ClipItem { text: None, files: vec!["D:\\Trip\\Plan.pdf".into()], ..item(5, ClipKind::Files, "", 50) },
            item(6, ClipKind::Text, "The train leaves at 9:42 from platform 3", 200),
        ];
        let theme = crate::config::Theme::default();
        shot::take("clipboard_window", board::W as u32, board::H as u32, |p| {
            c.thumbs.insert(1, shot::landscape(p, 320, 200, 1));
            c.thumbs.insert(4, shot::landscape(p, 320, 200, 2));
            let title = "Clipboard";
            board::draw_head(p, board::W, &theme, title, false, Some(false), '\u{F0E2}');
            let tw = p.text_width(title, &TextStyle { size: 14.0, weight: 600, ..TextStyle::default() }).ceil();
            let mut hits = Vec::new();
            c.draw_window(p, board::head_room(board::W, tw, true), board::body(board::W, board::H), &mut hits);
        });
        c.chosen = vec![2, 1, 5];
        shot::take("clipboard_choosing", board::W as u32, board::H as u32, |p| {
            c.thumbs.insert(1, shot::landscape(p, 320, 200, 1));
            c.thumbs.insert(4, shot::landscape(p, 320, 200, 2));
            c.draw_window(p, board::head_room(board::W, 70.0, true), board::body(board::W, board::H), &mut Vec::new());
        });
    }
}
