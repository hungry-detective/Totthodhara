//! Settings' app pickers: the apps the Apps tab starts, adding more, and
//! the music player the island follows.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};

use super::widgets::{self, INSET, Pointer, faint};
use crate::ai;
use crate::config::{AiApp, Config};
use crate::i18n::tr;
use crate::layout::RectF;
use crate::log;
use crate::ui::painter::{Painter, TextStyle};

/// What a press does here.
#[derive(Clone, Debug, PartialEq)]
pub enum AppsHit {
    /// Takes app number `n` away.
    Remove(usize),
    Add(AiApp),
    Paste,
    /// Picks a program with Windows' file dialog.
    Browse,
    /// The player to follow; "" = the one playing.
    Player(String),
    /// The box to type a part of an app's name into.
    Search,
    /// Puts a clock for this zone on the shelf bar, or takes it away.
    Clock(String),
    /// The box that opens every zone Windows knows, to add a clock.
    ClockMenu(RectF),
    /// Gives this clock a short name of one's own.
    ClockName(String),
}

// --- Searching and icons -----------------------------------------------

thread_local! {
    /// What is typed into the search box, and whether it has the keyboard.
    static QUERY: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
    static TYPING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Icons as drawn, by what they open.
    static BITMAPS: std::cell::RefCell<std::collections::HashMap<String, Option<windows::Win32::Graphics::Direct2D::ID2D1Bitmap1>>> = std::cell::RefCell::new(std::collections::HashMap::new());
}

/// Icons' pixels by what the app opens, read on the finding thread.
static PIXELS: Mutex<Option<std::collections::HashMap<String, (u32, u32, Vec<u8>)>>> = Mutex::new(None);

thread_local! {
    /// The clock being named, and the name so far.
    static NAMING: std::cell::RefCell<Option<(String, String)>> = const { std::cell::RefCell::new(None) };
}

/// What a key did to a clock's name being typed.
#[derive(Debug, PartialEq)]
pub enum Naming {
    /// No name is being typed.
    Not,
    Typed,
    /// Enter: this clock now has this name ("" = its own again).
    Done(String, String),
    Cancelled,
}

/// Starts typing a short name for clock `id`, from `now`.
pub fn start_naming(id: &str, now: &str) {
    set_typing(false);
    NAMING.with(|n| *n.borrow_mut() = Some((id.to_string(), now.to_string())));
}

pub fn naming() -> Option<(String, String)> {
    NAMING.with(|n| n.borrow().clone())
}

/// Ends the typing, giving what was typed.
pub fn stop_naming() -> Option<(String, String)> {
    NAMING.with(|n| n.borrow_mut().take())
}

/// A key typed while a clock is named.
pub fn name_char(c: char) -> Naming {
    let Some((id, mut text)) = naming() else { return Naming::Not };
    match c {
        '\u{8}' => {
            text.pop();
        }
        '\u{1b}' => {
            stop_naming();
            return Naming::Cancelled;
        }
        '\r' | '\t' => {
            stop_naming();
            return Naming::Done(id, text.trim().to_string());
        }
        c if !c.is_control() && text.chars().count() < crate::clipbar::clocks::TAG_MOST => text.push(c),
        _ => {}
    }
    NAMING.with(|n| *n.borrow_mut() = Some((id, text)));
    Naming::Typed
}

/// The short names after clock `id` is given `name` ("" takes it away).
pub fn tags_after(tags: &std::collections::BTreeMap<String, String>, id: &str, name: &str) -> std::collections::BTreeMap<String, String> {
    let mut t = tags.clone();
    if name.trim().is_empty() {
        t.remove(id);
    } else {
        t.insert(id.to_string(), name.trim().to_string());
    }
    t
}

/// A TOML inline table of short names.
pub fn tags_toml(tags: &std::collections::BTreeMap<String, String>) -> String {
    let parts: Vec<String> = tags.iter().map(|(k, v)| format!("{} = {}", super::edit::toml_string(k), super::edit::toml_string(v))).collect();
    format!("{{ {} }}", parts.join(", "))
}

pub fn typing() -> bool {
    TYPING.with(|t| t.get())
}

pub fn set_typing(on: bool) {
    TYPING.with(|t| t.set(on));
}

/// A key typed while the search box has the keyboard; whether it was taken.
pub fn type_char(c: char) -> bool {
    if !typing() {
        return false;
    }
    QUERY.with(|q| {
        let mut q = q.borrow_mut();
        match c {
            '\u{8}' => {
                q.pop();
            }
            '\u{1b}' => {
                q.clear();
                set_typing(false);
            }
            '\r' | '\t' => set_typing(false),
            c if !c.is_control() && q.chars().count() < 40 => q.push(c),
            _ => {}
        }
    });
    true
}

/// Whether `name` has every word typed, in any order and case.
pub fn matches(name: &str, query: &str) -> bool {
    let name = name.to_lowercase();
    query.to_lowercase().split_whitespace().all(|w| name.contains(w))
}

/// The icon of what `target` opens: from the finding thread, or read now
/// for a program the user picked. None for a website.
fn icon(p: &Painter, target: &str) -> Option<windows::Win32::Graphics::Direct2D::ID2D1Bitmap1> {
    if let Some(b) = BITMAPS.with(|m| m.borrow().get(target).cloned()) {
        return b;
    }
    let found = PIXELS.lock().ok().and_then(|m| m.as_ref().and_then(|m| m.get(target).cloned()));
    let px = match found {
        Some(px) => Some(px),
        None if ai::is_site(target) => None,
        // Not one Windows lists (a program the user picked): read it now, once.
        None if !target.starts_with("shell:") => crate::taskbar::icons::icon_pixels(target, 32).ok(),
        // Still being read.
        None => return None,
    };
    let b = px.and_then(|(w, h, px)| p.bitmap_from(w, h, &px));
    BITMAPS.with(|m| m.borrow_mut().insert(target.to_string(), b.clone()));
    b
}

/// From the row's top to the first chip; chips' least width, height and gap.
const TOP: f32 = 60.0;
const CHIP_W: f32 = 150.0;
const CHIP_H: f32 = 42.0;
const GAP: f32 = 10.0;
const LINE_H: f32 = 20.0;
const BUTTON_H: f32 = 30.0;
/// Under the last thing in a row.
const BOTTOM: f32 = 20.0;

fn in_row(w: f32) -> usize {
    ((w - 2.0 * INSET + GAP) / (CHIP_W + GAP)).max(1.0) as usize
}

/// Chip number `i`, the chips sharing the card's width.
fn chip_at(r: RectF, top: f32, i: usize) -> RectF {
    let n = in_row(r.w);
    let w = (r.w - 2.0 * INSET - (n - 1) as f32 * GAP) / n as f32;
    RectF { x: r.x + INSET + (i % n) as f32 * (w + GAP), y: top + (i / n) as f32 * (CHIP_H + GAP), w, h: CHIP_H }
}

fn grid_h(count: usize, w: f32) -> f32 {
    if count == 0 { 0.0 } else { count.div_ceil(in_row(w)) as f32 * (CHIP_H + GAP) - GAP }
}

fn note(p: &mut Painter, r: RectF, y: f32, words: &str) {
    let st = TextStyle { size: 12.0, color: faint(0x80), ..TextStyle::default() };
    p.text(words, RectF { x: r.x + INSET, y, w: r.w - 2.0 * INSET, h: LINE_H }, &st);
}

// --- The apps the Apps tab has ------------------------------------------

pub fn assistants_height(cfg: &Config, w: f32) -> f32 {
    TOP + grid_h(cfg.ai.apps.len().max(1), w) + BOTTOM
}

/// The user's apps, each with ×; a line when there are none.
pub fn draw_assistants(p: &mut Painter, ptr: &Pointer, r: RectF, cfg: &Config, hits: &mut Vec<(RectF, AppsHit)>) {
    let top = r.y + TOP;
    if cfg.ai.apps.is_empty() {
        note(p, r, top, tr("None yet: add some below."));
    }
    for (j, a) in cfg.ai.apps.iter().enumerate() {
        let chip = chip_at(r, top, j);
        let kind = if ai::is_site(&a.target) { tr("Website") } else { tr("App") };
        let ic = icon(p, &a.target);
        widgets::icon_chip(p, ptr, chip, ic.as_ref(), &a.name, Some(kind), true);
        let x = RectF { x: chip.x + chip.w - 30.0, w: 26.0, ..chip };
        widgets::cross(p, ptr, x, 9.0);
        hits.push((x, AppsHit::Remove(j)));
    }
}

// --- Adding one's own ---------------------------------------------------

/// The apps Windows lists (name, AppUserModelID), once read.
static APPS: Mutex<Option<Vec<(String, String)>>> = Mutex::new(None);
static LOOKING: AtomicBool = AtomicBool::new(false);

/// Reads the apps on this PC again, on a thread of its own.
pub fn look_again() {
    if LOOKING.swap(true, Ordering::SeqCst) {
        return;
    }
    if let Ok(mut a) = APPS.lock() {
        *a = None;
    }
    let spawned = std::thread::Builder::new().name("settings-apps".into()).spawn(|| {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        let list = crate::search::shell::app_list();
        if let Ok(mut a) = APPS.lock() {
            *a = Some(list.clone());
        }
        // Then their icons, a few at a time, so they show as they come.
        let mut icons = std::collections::HashMap::new();
        for (i, (_, id)) in list.iter().enumerate() {
            let target = format!("{}{id}", ai::APPS_FOLDER);
            if let Ok(px) = crate::taskbar::icons::icon_pixels(&target, 32) {
                icons.insert(target, px);
            }
            if i % 16 == 15 || i + 1 == list.len() {
                if let Ok(mut m) = PIXELS.lock() {
                    *m = Some(icons.clone());
                }
            }
        }
        LOOKING.store(false, Ordering::SeqCst);
    });
    if let Err(e) = spawned {
        log::debug(&format!("settings apps: {e}"));
        LOOKING.store(false, Ordering::SeqCst);
    }
}

/// Whether the apps are still being read.
pub fn looking() -> bool {
    LOOKING.load(Ordering::SeqCst)
}

/// The assistants on this PC not added yet; None while still looking.
fn found(cfg: &Config) -> Option<Vec<AiApp>> {
    APPS.lock().ok()?.as_ref().map(|list| ai::found(list, &cfg.ai))
}

/// What shows in the found part: the apps, or a line saying why none.
enum Found {
    Apps(Vec<AiApp>),
    Words(&'static str),
}

fn found_part(cfg: &Config) -> Found {
    if !ai::has_room(&cfg.ai) {
        return Found::Words(k!("The Apps tab is full: take one away to add another."));
    }
    let query = QUERY.with(|q| q.borrow().clone());
    match found(cfg) {
        None => Found::Words(k!("Looking for apps on this PC\u{2026}")),
        Some(list) if list.is_empty() => Found::Words(k!("No more apps found on this PC.")),
        Some(list) => {
            let list: Vec<AiApp> = list.into_iter().filter(|a| matches(&a.name, &query)).collect();
            if list.is_empty() { Found::Words(k!("No app has that name.")) } else { Found::Apps(list) }
        }
    }
}

pub fn add_height(cfg: &Config, w: f32) -> f32 {
    let part = match found_part(cfg) {
        Found::Apps(list) => grid_h(list.len(), w),
        Found::Words(_) => LINE_H,
    };
    TOP + LINE_H + 8.0 + SEARCH_H + GAP + part + BOTTOM
}

/// The assistants found on this PC, then Paste link; `said` is what the
/// last paste found wrong.
pub fn draw_add(p: &mut Painter, ptr: &Pointer, r: RectF, cfg: &Config, said: Option<&str>, hits: &mut Vec<(RectF, AppsHit)>) {
    // One row: the search box, then picking or pasting at its right; what
    // was found on this PC under it. What the last paste found wrong takes
    // the hint's place.
    let mut y = r.y + TOP;
    match said {
        Some(said) => {
            let st = TextStyle { size: 12.0, color: faint(0xB0), ..TextStyle::default() };
            p.text(said, RectF { x: r.x + INSET, y, w: r.w - 2.0 * INSET, h: LINE_H }, &st);
        }
        None => note(p, r, y, tr("Pick a program, or copy a website's link and press Paste link.")),
    }
    y += LINE_H + 8.0;
    let mut right = r.x + r.w - INSET;
    if ai::has_room(&cfg.ai) {
        let by = y + (SEARCH_H - BUTTON_H) / 2.0;
        let paste = widgets::button(p, ptr, right - widgets::button_w(p, tr("Paste link")), by, tr("Paste link"));
        hits.push((paste, AppsHit::Paste));
        let browse = widgets::button(p, ptr, paste.x - 10.0 - widgets::button_w(p, tr("Browse\u{2026}")), by, tr("Browse\u{2026}"));
        hits.push((browse, AppsHit::Browse));
        right = browse.x - 12.0;
    }
    let field = RectF { x: r.x + INSET, y, w: (right - r.x - INSET).max(120.0), h: SEARCH_H };
    draw_search(p, ptr, field);
    hits.push((field, AppsHit::Search));
    y += SEARCH_H + GAP;
    match found_part(cfg) {
        Found::Apps(list) => {
            for (i, a) in list.iter().enumerate() {
                let chip = chip_at(r, y, i);
                let ic = icon(p, &a.target);
                widgets::icon_chip(p, ptr, chip, ic.as_ref(), &a.name, Some(tr("Click to add")), false);
                hits.push((chip, AppsHit::Add(a.clone())));
            }
        }
        Found::Words(w) => note(p, r, y, tr(w)),
    }
}

const SEARCH_H: f32 = 32.0;

fn draw_search(p: &mut Painter, ptr: &Pointer, r: RectF) {
    let on = typing();
    let look = ptr.look(r);
    p.round_rect(r, r.h / 2.0, faint(if on { 0x22 } else if look == widgets::Look::Idle { 0x10 } else { 0x18 }));
    if on {
        p.round_rect_stroke(r, r.h / 2.0, 1.2, p.theme.accent);
    }
    p.icon('\u{E721}', RectF { x: r.x + 8.0, w: 20.0, ..r }, 12.0, faint(0xA0));
    let words = RectF { x: r.x + 32.0, w: r.w - 44.0, ..r };
    let q = QUERY.with(|q| q.borrow().clone());
    if q.is_empty() && !on {
        p.text(tr("Search apps"), words, &TextStyle { size: 12.5, color: faint(0x80), ..TextStyle::default() });
    } else {
        let st = TextStyle { size: 12.5, color: widgets::ink(), ..TextStyle::default() };
        p.text(&q, words, &st);
        if on {
            // A caret after the words.
            let x = (words.x + p.text_width(&q, &st) + 1.0).min(words.x + words.w);
            p.round_rect(RectF { x, y: r.y + 8.0, w: 1.5, h: r.h - 16.0 }, 0.5, widgets::ink());
        }
    }
}

/// `ai.apps` with `new` added at the end, unless it is there already or
/// the tab is full.
pub fn apps_after_adding(cfg: &Config, new: AiApp) -> Option<Vec<AiApp>> {
    let there = cfg.ai.apps.iter().any(|a| a.target.eq_ignore_ascii_case(&new.target));
    (!there && ai::has_room(&cfg.ai) && ai::opens(&new.target)).then(|| cfg.ai.apps.iter().cloned().chain([new]).collect())
}

// --- The music player to follow -----------------------------------------

/// The players to pick from: those seen with music, and the chosen one.
fn players(cfg: &Config) -> Vec<String> {
    let mut list = crate::music::session::players_seen();
    let chosen = &cfg.music.player;
    if !chosen.is_empty() && !list.iter().any(|p| p.eq_ignore_ascii_case(chosen)) {
        list.push(chosen.clone());
    }
    list
}

pub fn player_height(cfg: &Config, w: f32) -> f32 {
    let n = players(cfg).len();
    TOP + grid_h(n + 1, w) + if n == 0 { GAP + LINE_H } else { 0.0 } + BOTTOM
}

pub fn draw_player(p: &mut Painter, ptr: &Pointer, r: RectF, cfg: &Config, hits: &mut Vec<(RectF, AppsHit)>) {
    let top = r.y + TOP;
    let chosen = &cfg.music.player;
    let auto = chip_at(r, top, 0);
    widgets::chip(p, ptr, auto, tr("Automatic"), Some(tr("The one playing")), chosen.is_empty());
    hits.push((auto, AppsHit::Player(String::new())));
    let list = players(cfg);
    for (i, id) in list.iter().enumerate() {
        let chip = chip_at(r, top, i + 1);
        let name = crate::music::panel::app_name(id);
        widgets::chip(p, ptr, chip, &name, None, id.eq_ignore_ascii_case(chosen));
        hits.push((chip, AppsHit::Player(id.clone())));
    }
    if list.is_empty() {
        note(p, r, top + CHIP_H + GAP, tr("Apps show up here once they play something."));
    }
}

// --- The shelf bar's clocks --------------------------------------------

const CLOCK_BOX_W: f32 = 360.0;
const CLOCK_BOX_H: f32 = 34.0;

pub fn clocks_height(cfg: &Config, w: f32) -> f32 {
    let n = cfg.shelf_bar.clocks.len();
    TOP + if n > 0 { grid_h(n, w) + GAP + LINE_H } else { 0.0 } + CLOCK_BOX_H + BOTTOM
}

/// The clocks chosen, each taken away by a click; under them a box that
/// lists every zone Windows knows. Up to three.
pub fn draw_clocks(p: &mut Painter, ptr: &Pointer, r: RectF, cfg: &Config, hits: &mut Vec<(RectF, AppsHit)>) {
    let mut y = r.y + TOP;
    let chosen = &cfg.shelf_bar.clocks;
    let named = naming();
    for (i, id) in chosen.iter().enumerate() {
        let chip = chip_at(r, y, i);
        let (name, place) = if id.eq_ignore_ascii_case("Local") {
            (tr(k!("Your time")).to_string(), tr(k!("This PC's zone")).to_string())
        } else {
            crate::clipbar::clocks::shown_as(id)
        };
        // Its short name on the bar comes first under it: a click changes it.
        let tag = cfg.shelf_bar.clock_tags.get(id).cloned().unwrap_or_else(|| crate::clipbar::clocks::tag_for(id, false));
        let cross = RectF { x: chip.x + chip.w - 28.0, w: 24.0, ..chip };
        match &named {
            Some((nid, text)) if nid == id => {
                widgets::chip_chosen(p, ptr, chip, &name, Some(""));
                let field = RectF { x: chip.x + 10.0, y: chip.y + chip.h / 2.0 + 1.0, w: chip.w - 44.0, h: 17.0 };
                p.round_rect(RectF { x: field.x - 3.0, y: field.y - 1.0, w: field.w + 6.0, h: field.h + 2.0 }, 4.0, faint(0x22));
                let st = TextStyle { size: 11.5, weight: 600, color: widgets::ink(), mono: true, ..TextStyle::default() };
                p.text(text, field, &st);
                let x = (field.x + p.text_width(text, &st) + 1.0).min(field.x + field.w);
                p.round_rect(RectF { x, y: field.y + 2.0, w: 1.5, h: field.h - 4.0 }, 0.5, p.theme.accent);
                hits.push((chip, AppsHit::ClockName(id.clone())));
            }
            _ => {
                let sub = format!("{tag}  \u{00B7}  {place}");
                widgets::chip_chosen(p, ptr, chip, &name, Some(&sub));
                hits.push((chip, AppsHit::ClockName(id.clone())));
            }
        }
        // The × takes it away.
        widgets::cross(p, ptr, cross, 9.0);
        hits.push((cross, AppsHit::Clock(id.clone())));
    }
    if !chosen.is_empty() {
        let hint = if named.is_some() { tr(k!("Type a short name, then Enter; empty brings back its own")) } else { tr(k!("Click a clock to give it a short name")) };
        note(p, r, y + grid_h(chosen.len(), r.w) + 4.0, hint);
        y += LINE_H;
    }
    if !chosen.is_empty() {
        y += grid_h(chosen.len(), r.w) + GAP;
    }
    let b = RectF { x: r.x + INSET, y, w: CLOCK_BOX_W.min(r.w - 2.0 * INSET), h: CLOCK_BOX_H };
    let look = ptr.look(b);
    p.round_rect(b, 6.0, faint(if look == widgets::Look::Idle { 0x0B } else { 0x12 }));
    p.round_rect_stroke(b, 6.0, 1.0, faint(if look == widgets::Look::Idle { 0x14 } else { 0x24 }));
    let words = if chosen.len() >= crate::clipbar::clocks::MOST { tr(k!("Add a clock (the oldest goes)")) } else { tr(k!("Add a clock")) };
    p.icon('\u{E823}', RectF { x: b.x + 8.0, w: 22.0, ..b }, 12.0, faint(0xA0));
    p.text(words, RectF { x: b.x + 36.0, w: b.w - 70.0, ..b }, &TextStyle { size: 13.0, color: widgets::ink(), ..TextStyle::default() });
    p.icon('\u{E70D}', RectF { x: b.x + b.w - 32.0, w: 22.0, ..b }, 11.0, faint(0xB4));
    hits.push((b, AppsHit::ClockMenu(b)));
}

/// The clocks after a click on `id`: added at the end, or taken away; the
/// oldest goes when there would be more than three.
pub fn clocks_after(chosen: &[String], id: &str) -> Vec<String> {
    let mut v: Vec<String> = chosen.to_vec();
    if let Some(i) = v.iter().position(|c| c.eq_ignore_ascii_case(id)) {
        v.remove(i);
    } else {
        v.push(id.to_string());
        while v.len() > crate::clipbar::clocks::MOST {
            v.remove(0);
        }
    }
    v
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_clock_is_added_taken_away_and_never_more_than_three() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert_eq!(super::clocks_after(&s(&["Local"]), "UTC"), s(&["Local", "UTC"]));
        assert_eq!(super::clocks_after(&s(&["Local", "UTC"]), "utc"), s(&["Local"]));
        assert_eq!(super::clocks_after(&s(&["A", "B", "C"]), "D"), s(&["B", "C", "D"]));
    }

    use super::*;

    #[test]
    fn a_search_finds_apps_by_any_part_of_their_name() {
        assert!(matches("Visual Studio Code", "code"));
        assert!(matches("Visual Studio Code", "STUDIO vis"));
        assert!(matches("Paint", ""));
        assert!(!matches("Paint", "photo"));
    }

    #[test]
    fn an_assistant_is_added_once_and_only_while_there_is_room() {
        let mut cfg = Config::default();
        let jan = AiApp { name: "Jan".into(), target: r"shell:AppsFolder\Jan.ai!App".into() };
        let list = apps_after_adding(&cfg, jan.clone()).expect("added");
        cfg.ai.apps = list;
        assert_eq!(apps_after_adding(&cfg, jan), None, "already there");
        cfg.ai.apps = (0..crate::ai::MAX_TILES).map(|i| AiApp { name: format!("S{i}"), target: format!("https://s{i}.example.com/") }).collect();
        assert_eq!(apps_after_adding(&cfg, AiApp { name: "X".into(), target: "https://x.example.com/".into() }), None, "full");
        assert_eq!(apps_after_adding(&Config::default(), AiApp { name: "X".into(), target: "cmd /c x".into() }), None, "not openable");
    }

    #[test]
    fn chips_stay_inside_the_card_and_heights_grow_with_them() {
        let r = RectF { x: 0.0, y: 0.0, w: 600.0, h: 400.0 };
        for i in 0..20 {
            let c = chip_at(r, TOP, i);
            assert!(c.x >= INSET - 0.01 && c.x + c.w <= r.w - INSET + 0.01);
        }
        let mut cfg = Config::default();
        let before = assistants_height(&cfg, r.w);
        cfg.ai.apps = (0..4).map(|i| AiApp { name: format!("S{i}"), target: format!("https://s{i}.example.com/") }).collect();
        assert!(assistants_height(&cfg, r.w) > before);
    }
}
