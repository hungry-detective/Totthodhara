//! What the Settings window shows: pages of rows, each bound to one config
//! key. Pure data plus the small maths the window needs.

use std::ops::Range;

use crate::config::{HideWhen, WrapWay, CardsAlign, LiveFit, SpeedOn, Backdrop, Rgba, Config, Dodge, FollowMode, Idle, PANELS, Shape, SortBy, with_panel};
use crate::i18n::Lang;
use crate::layout::{OPEN_WIDTH_MIN, SLIM_H_MAX, SLIM_H_MIN};
use crate::panels::PanelId;
use crate::window::hotkeys::Hotkey;

/// What to say about a tab besides its name.
fn panel_words(id: PanelId) -> &'static str {
    match id {
        PanelId::ScreenTime => k!("Off: nothing is counted. It never leaves your PC."),
        _ => "",
    }
}

const SEARCH_KEYS: &[(&str, &str)] = &[("alt+space", k!("Alt+Space")), ("ctrl+space", k!("Ctrl+Space")), ("off", k!("Off"))];
const HIGHLIGHT_KEYS: &[(&str, &str)] = &[("win+shift+h", k!("Win+Shift+H")), ("ctrl+alt+h", k!("Ctrl+Alt+H")), ("off", k!("Off"))];
const CROSS_KEYS: &[(&str, &str)] = &[("win+alt+p", k!("Win+Alt+P")), ("ctrl+alt+p", k!("Ctrl+Alt+P")), ("off", k!("Off"))];
const JUMP_KEYS: &[(&str, &str)] = &[("win+shift+d", k!("Win+Shift+D")), ("ctrl+alt+d", k!("Ctrl+Alt+D")), ("off", k!("Off"))];
const SHOT_KEYS: &[(&str, &str)] = &[("ctrl+printscreen", k!("Ctrl+Print Screen")), ("ctrl+shift+s", k!("Ctrl+Shift+S")), ("off", k!("Off"))];

/// Which of `options` is in use; none when config.toml has other keys.
fn chosen_key(options: &'static [(&'static str, &'static str)], key: Hotkey) -> &'static str {
    options.iter().find(|(v, _)| key.is(v)).map_or("", |(v, _)| v)
}

pub enum Control {
    Toggle { table: &'static str, key: &'static str, get: fn(&Config) -> bool },
    Choice { table: &'static str, key: &'static str, options: &'static [(&'static str, &'static str)], get: fn(&Config) -> &'static str },
    Slider { table: &'static str, key: &'static str, min: f32, max: f32, step: f32, unit: &'static str, get: fn(&Config) -> f32 },
    /// One tab on or off (the top-level `panels` list).
    Panel(&'static str),
    /// Theme cards with colour swatches (top-level `theme`).
    Themes,
    /// Apps whose copies the clipboard skips, as chips; × keeps them again.
    Skipped,
    /// Muted apps as chips; × unmutes.
    Muted,
    /// Data folder path and buttons.
    DataFolder,
    /// The live wallpaper's video or picture, and buttons to choose it.
    LiveFile,
    /// A folder's videos and pictures as tiles to pick from.
    LiveFolder,
    /// The version, whether there is a newer one, and a button.
    Updates,
    /// Calendars followed by their link, and how to add one.
    Calendars,
    /// The AI tab's assistants, each shown or hidden; the user's own with × (#27).
    AiAssistants,
    /// Assistants found on this PC, and Paste link.
    AiAdd,
    /// The music player the island follows.
    Player,
    /// The shelf bar's world clocks, as chips.
    Clocks,
    /// The languages as chips (`general.language`).
    Language,
    /// The click marks, each playing in a tile of its own (`mouse.click`).
    ClickStyles,
    /// Whether Everything runs, and a button to install or start it.
    Everything,
    /// A button that forgets what Search opened before.
    ClearSearches,
    /// What the file preview takes: memory, processor, graphics.
    Cost,
    /// A button that puts the page's settings back to the defaults.
    Reset,
}

/// The click marks: their value in the config, their name, and the style.
pub const CLICK_STYLES: [(&str, &str, crate::mouse::canvas::ClickStyle); 5] = {
    use crate::mouse::canvas::ClickStyle as S;
    [("ripple", k!("Ripple"), S::Ripple), ("sparkle", k!("Sparkle"), S::Sparkle), ("burst", k!("Burst"), S::Burst), ("waves", k!("Waves"), S::Waves), ("dot", k!("Dot"), S::Dot)]
};

pub struct Row {
    pub label: &'static str,
    pub desc: &'static str,
    pub control: Control,
    /// Starts a new card, apart from the rows above.
    pub apart: bool,
    /// Shares the line of the row above: a width and its height.
    pub beside: bool,
}

impl Row {
    /// The same row, at the top of a card of its own.
    fn apart(self) -> Row {
        Row { apart: true, ..self }
    }

    /// The same row, sharing the line of the one above.
    fn beside(self) -> Row {
        Row { beside: true, ..self }
    }

    /// The config key the row is about.
    pub fn key(&self) -> Option<&'static str> {
        match self.control {
            Control::Toggle { key, .. } | Control::Choice { key, .. } | Control::Slider { key, .. } => Some(key),
            _ => None,
        }
    }
}

impl Control {
    /// A switch: pressing anywhere on its row flips it.
    pub fn flips(&self) -> bool {
        matches!(self, Control::Toggle { .. } | Control::Panel(_))
    }

    /// Shows more than one line of things, so it has a card to itself.
    pub fn is_block(&self) -> bool {
        matches!(
            self,
            Control::Themes
                | Control::Muted
                | Control::Skipped
                | Control::DataFolder
                | Control::LiveFile
                | Control::LiveFolder
                | Control::Updates
                | Control::Calendars
                | Control::AiAssistants
                | Control::AiAdd
                | Control::Player
                | Control::Clocks
                | Control::ClickStyles
                | Control::Cost
        )
    }
}

pub struct Page {
    pub title: &'static str,
    pub glyph: char,
    /// One line under the page's title.
    pub subtitle: &'static str,
    /// Behind the page's icon in the sidebar.
    pub colour: Rgba,
    pub rows: Vec<Row>,
}

fn row(label: &'static str, desc: &'static str, control: Control) -> Row {
    Row { label, desc, control, apart: false, beside: false }
}

/// Which rows share a card: a block control has one to itself, the tabs
/// switched on and off share one, and a row marked apart starts a new one.
pub fn cards(rows: &[Row]) -> Vec<Range<usize>> {
    let mut out: Vec<Range<usize>> = Vec::new();
    for (i, r) in rows.iter().enumerate() {
        let joins = i > 0 && {
            let prev = &rows[i - 1];
            let tab = |c: &Control| matches!(c, Control::Panel(_));
            !r.apart && !r.control.is_block() && !prev.control.is_block() && tab(&r.control) == tab(&prev.control)
        };
        match out.last_mut() {
            Some(card) if joins => card.end = i + 1,
            _ => out.push(i..i + 1),
        }
    }
    out
}

fn toggle(table: &'static str, key: &'static str, get: fn(&Config) -> bool) -> Control {
    Control::Toggle { table, key, get }
}

#[allow(clippy::too_many_arguments)]
fn slider(table: &'static str, key: &'static str, min: f32, max: f32, step: f32, unit: &'static str, get: fn(&Config) -> f32) -> Control {
    Control::Slider { table, key, min, max, step, unit, get }
}

/// How the island behaves: a page of its own, reached from the island's.
pub const BEHAVIOUR: &str = k!("Behaviour");
/// The pages that are all about the island: a line at their top goes from
/// one to the other, and what that line calls them.
pub const ISLAND_PAGES: [(&str, &str); 8] = [
    ("Island", k!("Look")),
    (BEHAVIOUR, BEHAVIOUR),
    ("Tabs", k!("Tabs")),
    ("Apps", k!("Apps")),
    ("Popups", k!("Popups")),
    ("Music", k!("Music")),
    ("Calendar", k!("Calendar")),
    ("Notifications", k!("Notifications")),
];

/// What a page's switches, choices and sliders write for `cfg`: table, key
/// and value.
fn values(rows: &[Row], cfg: &Config) -> Vec<(&'static str, &'static str, String)> {
    let value = |r: &Row| match r.control {
        Control::Toggle { table, key, get } => Some((table, key, get(cfg).to_string())),
        Control::Choice { table, key, get, .. } => Some((table, key, super::edit::toml_string(get(cfg)))),
        Control::Slider { table, key, step, get, .. } => Some((table, key, slider_toml(get(cfg), step))),
        _ => None,
    };
    rows.iter().filter_map(value).collect()
}

/// Settings to write: table, key and value.
pub type Values = Vec<(&'static str, &'static str, String)>;

/// What puts a page back to the defaults, and what undoes that; both empty
/// when nothing on it was changed.
pub fn reset(rows: &[Row], cfg: &Config) -> (Values, Values) {
    values(rows, &Config::default()).into_iter().zip(values(rows, cfg)).filter(|(first, now)| first != now).unzip()
}

/// `cfg` with the island's `key` at `v`, to show it before it is written.
pub fn with_island(cfg: &Config, key: &str, v: f32) -> Config {
    let mut c = cfg.clone();
    let i = &mut c.island;
    match key {
        "collapsed_w" => i.collapsed_w = v,
        "collapsed_h" => i.collapsed_h = v,
        "expanded_w" => i.expanded_w = v,
        "expanded_h" => i.expanded_h = v,
        "radius_collapsed" => i.radius_collapsed = v,
        "radius_expanded" => i.radius_expanded = v,
        "top_offset" => i.top_offset = v,
        "slim_h" => i.slim_h = v,
        "hover_delay_ms" => i.hover_delay_ms = v as _,
        "collapse_delay_ms" => i.collapse_delay_ms = v as _,
        _ => {}
    }
    c
}

pub fn pages() -> Vec<Page> {
    vec![
        Page {
            title: k!("General"),
            glyph: '\u{E713}',
            subtitle: k!("Startup, updates and language"),
            colour: Rgba(0x8A, 0x8F, 0x98, 0xFF),
            rows: vec![
                row(k!("Start with Windows"), k!("Open Totthodhara when you sign in"), toggle("general", "start_with_windows", |c| c.general.start_with_windows)),
                row(k!("Look for updates"), k!("On GitHub, every 10 minutes; they are installed when you say so"), toggle("general", "updates", |c| c.general.updates)),
                row(
                    k!("Show tray icon"),
                    k!("Without it, right-click the island for Settings and Quit"),
                    toggle("general", "show_tray_icon", |c| c.general.show_tray_icon),
                ),
                row(k!("Language"), k!("Of the words in the island, the dock and Settings"), Control::Language).apart(),
            ],
        },
        Page {
            title: k!("Island"),
            glyph: '\u{E790}',
            subtitle: k!("The notch at the top: its colours, shape and size"),
            colour: Rgba(0xC9, 0x4F, 0xE0, 0xFF),
            rows: vec![
                row(k!("Theme"), k!("Colours of the island and the Clip Bar"), Control::Themes).apart(),
                row(k!("Closed width"), "", slider("island", "collapsed_w", 140.0, 320.0, 2.0, "", |c| c.island.collapsed_w)).apart(),
                row(k!("Closed height"), "", slider("island", "collapsed_h", 26.0, 44.0, 1.0, "", |c| c.island.collapsed_h)).beside(),
                row(k!("Open width"), "", slider("island", "expanded_w", OPEN_WIDTH_MIN, 800.0, 10.0, "", |c| c.island.expanded_w)),
                row(k!("Open height"), "", slider("island", "expanded_h", 200.0, 400.0, 10.0, "", |c| c.island.expanded_h)).beside(),
                row(k!("Closed corners"), "", slider("island", "radius_collapsed", 4.0, 22.0, 1.0, "", |c| c.island.radius_collapsed)),
                row(k!("Open corners"), "", slider("island", "radius_expanded", 12.0, 40.0, 1.0, "", |c| c.island.radius_expanded)).beside(),
                row(
                    k!("Shape"),
                    k!("Hanging joins the top edge like a laptop notch"),
                    Control::Choice {
                        table: "island",
                        key: "shape",
                        options: &[("hanging", k!("Hanging")), ("floating", k!("Floating"))],
                        get: |c| if c.island.shape == Shape::Hanging { "hanging" } else { "floating" },
                    },
                ).apart(),
                row(k!("Solid when closed"), k!("Windows behind don't show through; music colours still do"), toggle("island", "solid", |c| c.island.solid)),
                row(k!("Gap from top"), k!("Floating shape only"), slider("island", "top_offset", 0.0, 24.0, 1.0, "", |c| c.island.top_offset)),
                row(k!("Back to the defaults"), k!("Sizes, corners and shape as they first were; the theme stays"), Control::Reset).apart(),
            ],
        },
        Page {
            title: BEHAVIOUR,
            glyph: '\u{E790}',
            subtitle: k!("When the island opens and hides, and what it shows while closed"),
            colour: Rgba(0xB0, 0x5C, 0xD8, 0xFF),
            rows: vec![
                row(
                    k!("Screen"),
                    k!("Which monitor shows the island"),
                    Control::Choice {
                        table: "general",
                        key: "follow",
                        options: &[("follow", k!("Follow mouse")), ("primary", k!("Main screen"))],
                        get: |c| match c.general.follow {
                            FollowMode::Primary => "primary",
                            _ => "follow",
                        },
                    },
                ),
                row(k!("Hide in fullscreen"), k!("Games and videos get the whole screen"), toggle("island", "hide_in_fullscreen", |c| c.island.hide_in_fullscreen)),
                row(
                    k!("Over maximised windows"),
                    k!("Shrink to a thin line so it never covers tabs"),
                    Control::Choice {
                        table: "island",
                        key: "dodge",
                        options: &[("slim", k!("Thin line")), ("off", k!("Keep pill"))],
                        get: |c| if c.island.dodge == Dodge::Slim { "slim" } else { "off" },
                    },
                ),
                row(k!("Thin line thickness"), k!("How thick the line is over maximised windows"), slider("island", "slim_h", SLIM_H_MIN, SLIM_H_MAX, 1.0, "", |c| c.island.slim_h.clamp(SLIM_H_MIN, SLIM_H_MAX))),
                row(k!("Keep room for the island"), k!("Maximised and snapped windows stop below it"), toggle("island", "reserve", |c| c.island.reserve)),
                row(
                    k!("When nothing is playing"),
                    k!("What the closed island shows"),
                    Control::Choice {
                        table: "island",
                        key: "idle",
                        options: &[("clock", k!("Clock")), ("line", k!("Thin line")), ("pill", k!("Empty pill"))],
                        get: |c| match c.island.idle {
                            Idle::Clock => "clock",
                            Idle::Line => "line",
                            Idle::Pill => "pill",
                        },
                    },
                ).apart(),
                row(
                    k!("Thin line while music plays"),
                    k!("The closed island stays a thin line; hover it to see the music"),
                    toggle("island", "music_line", |c| c.island.music_line),
                ),
                row(
                    k!("Song title on the closed island"),
                    k!("Wider while music plays, with the title and artist beside the cover"),
                    toggle("island", "music_title", |c| c.island.music_title),
                ),
                row(
                    k!("Music buttons on the closed island"),
                    k!("Previous, play or pause, and next while music plays"),
                    toggle("island", "music_buttons", |c| c.island.music_buttons),
                ),
                row(k!("Open after hovering"), k!("How long the pointer rests before it opens"), slider("island", "hover_delay_ms", 0.0, 1000.0, 50.0, " ms", |c| c.island.hover_delay_ms as f32)).apart(),
                row(k!("Close after leaving"), "", slider("island", "collapse_delay_ms", 100.0, 1500.0, 50.0, " ms", |c| c.island.collapse_delay_ms as f32)).beside(),
                row(k!("Back to the defaults"), k!("Everything on this page as it first was"), Control::Reset).apart(),
            ],
        },
        Page {
            title: k!("Tabs"),
            glyph: '\u{E8A9}',
            subtitle: k!("Which tabs the open island has, and their keys"),
            colour: Rgba(0x13, 0xAF, 0xA8, 0xFF),
            rows: PANELS
                .iter()
                .filter_map(|name| PanelId::from_config_name(name).map(|id| row(id.title(), panel_words(id), Control::Panel(name))))
                .chain([
                    row(
                        k!("Screenshot key"),
                        k!("Pick an area or a window, from any app"),
                        Control::Choice {
                            table: "screenshots",
                            key: "key",
                            options: SHOT_KEYS,
                            get: |c| chosen_key(SHOT_KEYS, c.screenshots.key),
                        },
                    ).apart(),
                    row(k!("Mark up screenshots"), k!("A pen, highlighter, arrows, boxes and text under the area picked; Enter or Done keeps it"), toggle("screenshots", "mark", |c| c.screenshots.mark)),
                    row(k!("Copy screenshots"), k!("Ready to paste; each one is saved in your Screenshots folder too"), toggle("screenshots", "copy", |c| c.screenshots.copy)),
                    row(k!("New wallpaper every day"), k!("From the section you switch \"Daily\" on for in the Wallpapers tab"), toggle("wallpapers", "daily", |c| c.wallpapers.daily)).apart(),
                    row(
                        k!("Temperature"),
                        k!("For the weather in the Widgets tab"),
                        Control::Choice {
                            table: "widgets",
                            key: "units",
                            options: &[("auto", k!("Auto")), ("celsius", "°C"), ("fahrenheit", "°F")],
                            get: |c| c.widgets.units.name(),
                        },
                    ),
                    row(k!("Task Manager rows"), k!("Apps listed in the Task Manager tab"), slider("taskmgr", "rows", 4.0, 12.0, 1.0, "", |c| c.taskmgr.rows as f32)).apart(),
                    row(
                        k!("Task Manager order"),
                        "",
                        Control::Choice {
                            table: "taskmgr",
                            key: "sort",
                            options: &[("cpu", k!("CPU")), ("memory", k!("Memory"))],
                            get: |c| if c.taskmgr.sort == SortBy::Memory { "memory" } else { "cpu" },
                        },
                    ),
                ])
                .collect(),
        },
        Page {
            title: k!("Apps"),
            glyph: '\u{E71D}',
            subtitle: k!("The apps the island's Apps tab starts"),
            colour: Rgba(0x6E, 0x5B, 0xF0, 0xFF),
            rows: vec![
                row(k!("Your apps"), k!("× takes one away"), Control::AiAssistants),
                row(k!("Add apps"), k!("Any app on this PC, a program you pick, or a website"), Control::AiAdd),
            ],
        },
        Page {
            title: k!("Popups"),
            glyph: '\u{E7E7}',
            subtitle: k!("What drops down from the island"),
            colour: Rgba(0x7C, 0x5C, 0xF5, 0xFF),
            rows: vec![
                row(k!("Volume"), "", toggle("popups", "volume", |c| c.popups.volume)),
                row(k!("Microphone mute"), "", toggle("popups", "mic", |c| c.popups.mic)),
                row(k!("Caps Lock"), "", toggle("popups", "caps_lock", |c| c.popups.caps_lock)),
                row(k!("Brightness"), "", toggle("popups", "brightness", |c| c.popups.brightness)),
                row(k!("Bluetooth devices"), "", toggle("popups", "bluetooth", |c| c.popups.bluetooth)),
                row(k!("Notifications"), k!("New notifications drop down from the island"), toggle("popups", "notifications", |c| c.popups.notifications)),
                row(k!("Popup time"), k!("How long volume, caps lock… popups stay"), slider("popups", "duration_ms", 800.0, 5000.0, 100.0, " ms", |c| c.popups.duration_ms as f32)).apart(),
            ],
        },
        Page {
            title: k!("Music"),
            glyph: '\u{E8D6}',
            subtitle: k!("Lyrics and colours while something plays"),
            colour: Rgba(0xF0, 0x48, 0x7F, 0xFF),
            rows: vec![
                row(
                    k!("Synced lyrics"),
                    k!("Fetched from LRCLIB using only the song title and artist"),
                    toggle("music", "lyrics", |c| c.music.lyrics),
                ),
                row(k!("Island in the music's colour"), k!("While something plays"), toggle("music", "tint", |c| c.music.tint)),
                row(k!("Only icons on the buttons"), k!("Under the record: the apps' icons, without their names"), toggle("music", "icons_only", |c| c.music.icons_only)),
                row(k!("Player to follow"), k!("When several apps have music, the island shows this one"), Control::Player),
            ],
        },
        Page {
            title: k!("Calendar"),
            glyph: '\u{E787}',
            subtitle: k!("Events from the calendars you use"),
            colour: Rgba(0xE8, 0x45, 0x45, 0xFF),
            rows: vec![
                row(k!("Your calendars"), k!("Google Calendar, Outlook or Todoist, by their secret link"), Control::Calendars),
                row(k!("A note before events"), k!("On the island, 10 minutes before each one starts"), toggle("calendar", "notes", |c| c.calendar.notes)),
            ],
        },
        Page {
            title: k!("Notifications"),
            glyph: '\u{EA8F}',
            subtitle: k!("Windows notifications in the island"),
            colour: Rgba(0x2E, 0xAD, 0x5B, 0xFF),
            rows: vec![
                row(k!("Show notifications"), k!("Mirror Windows notifications in the island"), toggle("notifications", "enabled", |c| c.notifications.enabled)),
                row(
                    k!("Pop up when Windows' banners are off"),
                    k!("Turn off an app's banners in Windows to see it only here"),
                    toggle("notifications", "without_banners", |c| c.notifications.without_banners),
                ),
                row(k!("Time on the island"), k!("How long a new notification stays"), slider("notifications", "island_seconds", 2.0, 30.0, 1.0, "s", |c| c.notifications.island_seconds)).apart(),
                row(k!("Lines on the island"), k!("A longer message is cut after these"), slider("notifications", "island_lines", 1.0, 20.0, 1.0, "", |c| c.notifications.island_lines)),
                row(k!("Muted apps"), k!("These never pop up"), Control::Muted).apart(),
            ],
        },
        Page {
            title: k!("Clip Bar"),
            glyph: '\u{E8A1}',
            subtitle: k!("The bar above Windows' taskbar: what you copied, meters and clocks"),
            colour: Rgba(0x2F, 0x7F, 0xEA, 0xFF),
            rows: vec![
                row(k!("Show the Clip Bar"), k!("Above Windows' taskbar; maximised windows stop at it"), toggle("shelf_bar", "enabled", |c| c.shelf_bar.enabled)),
                row(k!("Smart shelf"), k!("Shift twice: your newest copies show by the text cursor, or the pointer, in place of the bar"), toggle("shelf_bar", "smart", |c| c.shelf_bar.smart)),
                row(k!("Copies it shows"), "", slider("shelf_bar", "smart_items", 3.0, 8.0, 1.0, "", |c| c.shelf_bar.smart_items.clamp(3, 8) as f32)),
                row(k!("Drop zone while dragging"), k!("Drag files, pictures or text over the bar and a place to drop them opens in it"), toggle("shelf_bar", "drop_zone", |c| c.shelf_bar.drop_zone)).apart(),
                row(k!("Solid when closed"), k!("A thin line until you point at it, like the island; windows reach the taskbar"), toggle("shelf_bar", "solid", |c| c.shelf_bar.solid)).apart(),
                row(
                    k!("Closed line sits"),
                    k!("As wide as the closed island"),
                    Control::Choice {
                        table: "shelf_bar",
                        key: "line_align",
                        options: &[("left", k!("Left")), ("center", k!("Centre")), ("right", k!("Right"))],
                        get: |c| match c.shelf_bar.line_align {
                            CardsAlign::Left => "left",
                            CardsAlign::Center => "center",
                            CardsAlign::Right => "right",
                        },
                    },
                ),
                row(k!("Height"), k!("How tall the bar is"), slider("shelf_bar", "height", 24.0, 64.0, 2.0, "", |c| c.shelf_bar.height_dip())),
                row(k!("Rounded ends"), "", toggle("shelf_bar", "rounded", |c| c.shelf_bar.rounded)),
                row(k!("Items on the bar"), k!("The newest copies; the clipboard window has them all"), slider("shelf_bar", "cards", 5.0, 100.0, 5.0, "", |c| c.shelf_bar.cards.clamp(5, 100) as f32)).apart(),
                row(
                    k!("Copies line up"),
                    k!("While they don't fill the bar"),
                    Control::Choice {
                        table: "shelf_bar",
                        key: "align",
                        options: &[("left", k!("Left")), ("center", k!("Centre")), ("right", k!("Right"))],
                        get: |c| match c.shelf_bar.align {
                            CardsAlign::Left => "left",
                            CardsAlign::Center => "center",
                            CardsAlign::Right => "right",
                        },
                    },
                ),
                row(k!("Processor and memory"), k!("How busy the PC is; drag it anywhere on the bar"), toggle("shelf_bar", "meters", |c| c.shelf_bar.meters)).apart(),
                row(
                    k!("Processor and memory show on"),
                    k!("Or drag it from one to the other"),
                    Control::Choice {
                        table: "shelf_bar",
                        key: "meters_on",
                        options: &[("shelf", k!("The Clip Bar")), ("taskbar", k!("Windows' taskbar"))],
                        get: |c| match c.shelf_bar.meters_on {
                            SpeedOn::Shelf => "shelf",
                            SpeedOn::Taskbar => "taskbar",
                        },
                    },
                ),
                row(k!("Clocks"), k!("Off hides them and keeps the ones you picked"), toggle("shelf_bar", "show_clocks", |c| c.shelf_bar.show_clocks)).apart(),
                row(k!("Time zones"), k!("Pick up to three; the oldest goes for a fourth"), Control::Clocks),
                row(k!("Network speed"), k!("Download and upload, every second"), toggle("shelf_bar", "network", |c| c.shelf_bar.network)).apart(),
                row(
                    k!("Network speed shows on"),
                    k!("Or drag it from one to the other"),
                    Control::Choice {
                        table: "shelf_bar",
                        key: "speed_on",
                        options: &[("shelf", k!("The Clip Bar")), ("taskbar", k!("Windows' taskbar"))],
                        get: |c| match c.shelf_bar.speed_on {
                            SpeedOn::Shelf => "shelf",
                            SpeedOn::Taskbar => "taskbar",
                        },
                    },
                ),
                row(k!("Pills behind meters, clocks and speed"), k!("The copied items always have one"), toggle("shelf_bar", "pills", |c| c.shelf_bar.pills)).apart(),
                row(k!("Transparent"), k!("No glass and no pills; copied items get an outline"), toggle("shelf_bar", "transparent", |c| c.shelf_bar.transparent)),
            ],
        },
        Page {
            title: k!("Search"),
            glyph: '\u{E721}',
            subtitle: k!("Apps, folders, files and settings, from one key"),
            colour: Rgba(0x5B, 0x6C, 0xF0, 0xFF),
            rows: vec![
                row(
                    k!("Search key"),
                    k!("Opens Search from any app"),
                    Control::Choice { table: "search", key: "key", options: SEARCH_KEYS, get: |c| chosen_key(SEARCH_KEYS, c.search.key) },
                ),
                row(k!("Floating window"), k!("In the middle of the screen, like a launcher; off opens it in the island"), toggle("search", "window", |c| c.search.window)),
                row(k!("Show recent searches"), k!("What you opened shows while nothing is typed; off keeps none"), toggle("search", "recent", |c| c.search.recent)),
                row(k!("Search history"), k!("Forgets everything opened from Search"), Control::ClearSearches),
                row(k!("Files from Everything"), k!("Much faster when Everything (voidtools) runs; else Windows' own index"), toggle("search", "everything", |c| c.search.everything)).apart(),
                row(k!("Get Everything"), k!("Free, from voidtools; installed by winget, Windows' own installer"), Control::Everything),
            ],
        },
        Page {
            title: k!("File preview"),
            glyph: '\u{E890}',
            subtitle: k!("Space on a file in Explorer shows what is in it"),
            colour: Rgba(0x1F, 0xA3, 0xC4, 0xFF),
            rows: vec![
                row(k!("Preview files with Space"), k!("In Explorer and on the desktop; arrow keys go on, Space or Esc closes"), toggle("preview", "enabled", |c| c.preview.enabled)),
                row(k!("Web pages as they look"), k!("HTML files drawn by Edge, out of sight; off shows their code"), toggle("preview", "web", |c| c.preview.web)).apart(),
                row(k!("Web pages may go online"), k!("For their pictures and fonts on the internet; off keeps them on this PC"), toggle("preview", "online", |c| c.preview.online)),
                row(k!("What it uses"), k!("Counted while a preview is open; closed, it only waits for Space"), Control::Cost).apart(),
            ],
        },
        Page {
            title: k!("Drop shelf"),
            glyph: '\u{E896}',
            subtitle: k!("Shake the mouse while dragging: a shelf comes to hold it"),
            colour: Rgba(0x13, 0xA1, 0x8E, 0xFF),
            rows: vec![
                row(k!("Drop shelf"), k!("Drop files or text on it; drag them all out later in one go"), toggle("drop_shelf", "enabled", |c| c.drop_shelf.enabled)),
                row(
                    k!("Side of the screen"),
                    "",
                    Control::Choice {
                        table: "drop_shelf",
                        key: "side",
                        options: &[("right", k!("Right")), ("left", k!("Left"))],
                        get: |c| if c.drop_shelf.side == crate::config::Side::Left { "left" } else { "right" },
                    },
                ),
                row(k!("Move files when dragged out"), k!("Otherwise they are copied; the shelf itself never moves or deletes anything"), toggle("drop_shelf", "moves", |c| c.drop_shelf.moves)),
            ],
        },
        Page {
            title: k!("Live wallpaper"),
            glyph: '\u{E714}',
            subtitle: k!("A video or picture behind the desktop icons"),
            colour: Rgba(0x8A, 0x3F, 0xFC, 0xFF),
            rows: vec![
                row(k!("Live wallpaper"), k!("Plays behind the icons; quitting brings your wallpaper back"), toggle("live_wallpaper", "enabled", |c| c.live_wallpaper.enabled)),
                row(k!("Video or picture"), k!("MP4, MOV, WebM, AVI, WMV, or a picture or GIF"), Control::LiveFile),
                row(k!("From a folder"), k!("Its videos and pictures show here: point at one to play it, click to use it"), Control::LiveFolder),
                row(
                    k!("Fit"),
                    "",
                    Control::Choice {
                        table: "live_wallpaper",
                        key: "fit",
                        options: &[("fill", k!("Fill")), ("fit", k!("Fit")), ("stretch", k!("Stretch"))],
                        get: |c| match c.live_wallpaper.fit {
                            LiveFit::Fill => "fill",
                            LiveFit::Fit => "fit",
                            LiveFit::Stretch => "stretch",
                        },
                    },
                ),
                row(k!("Mute"), k!("A video's sound"), toggle("live_wallpaper", "mute", |c| c.live_wallpaper.mute)).apart(),
                row(k!("Volume"), "", slider("live_wallpaper", "volume", 0.0, 100.0, 5.0, "%", |c| c.live_wallpaper.volume)),
                row(k!("Pause behind full windows"), k!("While a fullscreen or maximised window covers it"), toggle("live_wallpaper", "pause_fullscreen", |c| c.live_wallpaper.pause_fullscreen)).apart(),
                row(k!("Pause on battery saver"), "", toggle("live_wallpaper", "pause_battery_saver", |c| c.live_wallpaper.pause_battery_saver)),
            ],
        },
        Page {
            title: k!("Clipboard"),
            glyph: '\u{E77F}',
            subtitle: k!("What you copy, kept for later"),
            colour: Rgba(0xE3, 0x9D, 0x12, 0xFF),
            rows: vec![
                row(k!("Clipboard history"), k!("Keep what you copy"), toggle("clipboard", "enabled", |c| c.clipboard.enabled)),
                row(k!("Paste on click"), k!("Clicking an item also pastes it where you were typing"), toggle("clipboard", "paste_on_click", |c| c.clipboard.paste_on_click)),
                row(k!("Keep password copies"), k!("Hidden on screen and encrypted for your Windows account"), toggle("clipboard", "capture_private", |c| c.clipboard.capture_private)),
                row(k!("Items to keep"), k!("Pinned items are always kept"), slider("clipboard", "max_items", 20.0, 500.0, 10.0, "", |c| c.clipboard.max_items as f32)),
                row(k!("Apps not kept"), k!("Their copies stay out of the history"), Control::Skipped),
            ],
        },
        Page {
            title: k!("Mouse"),
            glyph: '\u{E962}',
            subtitle: k!("Find, mark and move the pointer"),
            colour: Rgba(0x3B, 0x8E, 0xEA, 0xFF),
            rows: vec![
                row(k!("Find the pointer"), k!("Press Ctrl twice: the screen dims around it"), toggle("mouse", "find", |c| c.mouse.find)),
                row(
                    k!("Mark clicks"),
                    k!("This key turns marks where you click on and off"),
                    Control::Choice { table: "mouse", key: "highlight_key", options: HIGHLIGHT_KEYS, get: |c| chosen_key(HIGHLIGHT_KEYS, c.mouse.highlight_key) },
                ).apart(),
                row(k!("Click animation"), k!("What a marked click looks like"), Control::ClickStyles),
                row(
                    k!("Crosshairs"),
                    k!("This key turns lines through the pointer on and off"),
                    Control::Choice { table: "mouse", key: "crosshairs_key", options: CROSS_KEYS, get: |c| chosen_key(CROSS_KEYS, c.mouse.crosshairs_key) },
                ),
                row(
                    k!("Mouse jump"),
                    k!("This key shows your screens small: click where the pointer should go"),
                    Control::Choice { table: "mouse", key: "jump_key", options: JUMP_KEYS, get: |c| chosen_key(JUMP_KEYS, c.mouse.jump_key) },
                ),
                row(
                    k!("Wrap at the edges"),
                    k!("Out at one edge, in at the other"),
                    Control::Choice {
                        table: "mouse",
                        key: "wrap",
                        options: &[("off", k!("Off")), ("sides", k!("Left and right")), ("ends", k!("Top and bottom")), ("both", k!("All edges"))],
                        get: |c| match c.mouse.wrap {
                            WrapWay::Off => "off",
                            WrapWay::Sides => "sides",
                            WrapWay::Ends => "ends",
                            WrapWay::Both => "both",
                        },
                    },
                ).apart(),
                row(
                    k!("Hide the pointer"),
                    k!("It comes back as soon as the mouse moves"),
                    Control::Choice {
                        table: "mouse",
                        key: "hide",
                        options: &[("off", k!("Off")), ("typing", k!("While typing")), ("still", k!("When still")), ("both", k!("Both"))],
                        get: |c| match c.mouse.hide {
                            HideWhen::Off => "off",
                            HideWhen::Typing => "typing",
                            HideWhen::Still => "still",
                            HideWhen::Both => "both",
                        },
                    },
                ),
                row(k!("Still for"), k!("Before it hides when still"), slider("mouse", "hide_after", 1.0, 30.0, 1.0, "s", |c| c.mouse.hide_after)),
            ],
        },
        Page { title: k!("About & updates"), glyph: '\u{E946}', subtitle: k!("The version, updates, and where things are kept"), colour: Rgba(0xA0, 0x71, 0x4F, 0xFF), rows: vec![row(k!("Updates"), "", Control::Updates), row(k!("Data folder"), k!("Settings and clipboard history live here"), Control::DataFolder)] },
    ]
}

/// The `panels` list after switching `name` on or off; switched-on tabs go
/// back to their usual place relative to the others.
pub fn toggle_panel(current: &[String], name: &str, on: bool) -> Vec<String> {
    if on { with_panel(current, name) } else { current.iter().filter(|p| p.as_str() != name).cloned().collect() }
}

/// The slider value under `frac` (0..=1 along the track), snapped to `step`.
pub fn slider_value(frac: f32, min: f32, max: f32, step: f32) -> f32 {
    let v = min + frac.clamp(0.0, 1.0) * (max - min);
    ((v - min) / step).round() * step + min
}

/// A slider value as TOML: whole numbers without a decimal point where the
/// config field is an integer.
pub fn slider_toml(v: f32, step: f32) -> String {
    if step >= 1.0 && v.fract() == 0.0 { format!("{}", v as i64) } else { format!("{v:.1}") }
}

/// The choices of `general.language`: its value and what the chip says,
/// following Windows first. Each language's name is in its own words.
pub fn languages() -> Vec<(&'static str, &'static str)> {
    std::iter::once((crate::i18n::SYSTEM, k!("Same as Windows"))).chain(Lang::ALL.into_iter().map(|l| (l.code(), l.native_name()))).collect()
}

/// Which of `languages` is chosen: an unknown value follows Windows.
pub fn chosen_language(value: &str) -> &'static str {
    Lang::from_code(value).map_or(crate::i18n::SYSTEM, Lang::code)
}

/// Is this theme a glass (see-through) one, for its preview card.
pub fn is_glass(b: Backdrop) -> bool {
    b == Backdrop::Glass
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::edit::{set_value, toml_string};

    #[test]
    fn every_row_writes_a_key_the_config_accepts() {
        let c = Config::default();
        for page in pages() {
            for r in page.rows {
                let (table, key, value) = match r.control {
                    Control::Toggle { table, key, get } => (table, key, get(&c).to_string()),
                    Control::Choice { table, key, get, .. } => (table, key, toml_string(get(&c))),
                    Control::Slider { table, key, step, get, .. } => (table, key, slider_toml(get(&c), step)),
                    _ => continue,
                };
                let text = set_value("", table, key, &value);
                let parsed = crate::config::parse(&text);
                assert!(parsed.is_ok(), "{table}.{key} = {value}: {:?}", parsed.err());
                assert_eq!(parsed.unwrap(), c, "{table}.{key} default must round-trip");
            }
        }
    }

    #[test]
    fn shelf_bar_page_edits_the_shelf_bar_section() {
        let page = pages().into_iter().find(|p| p.title == "Clip Bar").expect("Clip Bar page");
        let keys: Vec<&str> = page
            .rows
            .iter()
            .filter_map(|r| match r.control {
                Control::Toggle { table: "shelf_bar", key, .. }
                | Control::Choice { table: "shelf_bar", key, .. }
                | Control::Slider { table: "shelf_bar", key, .. } => Some(key),
                _ => None,
            })
            .collect();
        assert_eq!(keys, ["enabled", "smart", "smart_items", "drop_zone", "solid", "line_align", "height", "rounded", "cards", "align", "meters", "meters_on", "show_clocks", "network", "speed_on", "pills", "transparent"]);
        assert!(pages().iter().all(|p| p.title != "Taskbar"), "the dock was taken out");
    }

    #[test]
    fn choice_options_are_valid_values() {
        for page in pages() {
            for r in page.rows {
                if let Control::Choice { table, key, options, .. } = r.control {
                    for (v, _) in options {
                        assert!(crate::config::parse(&set_value("", table, key, &toml_string(v))).is_ok(), "{table}.{key} = {v}");
                    }
                }
            }
        }
    }

    #[test]
    fn panels_switch_back_on_in_their_usual_place() {
        let cur = ["music", "clipboard"].map(String::from);
        assert_eq!(toggle_panel(&cur, "taskmgr", true), ["music", "taskmgr", "clipboard"]);
        assert_eq!(toggle_panel(&cur, "music", false), ["clipboard"]);
        assert_eq!(toggle_panel(&cur, "music", true), ["music", "clipboard"]);
    }

    fn cards_of(title: &str) -> Vec<std::ops::Range<usize>> {
        cards(&pages().into_iter().find(|p| p.title == title).expect("page").rows)
    }

    #[test]
    fn rows_are_grouped_into_cards() {
        assert_eq!(cards_of("General"), [0..3, 3..4]);
        // The theme card stands alone; sizes and corners each have their own card.
        assert_eq!(cards_of("Island"), [0..1, 1..7, 7..10, 10..11]);
        assert_eq!(cards_of(BEHAVIOUR), [0..5, 5..9, 9..11, 11..12]);
        assert_eq!(cards_of("About & updates"), [0..1, 1..2]);
        let tabs = cards_of("Tabs");
        assert_eq!(tabs[0], 0..PANELS.len(), "tabs on and off share the first card");
    }

    #[test]
    fn every_island_slider_shows_in_the_preview_while_it_is_dragged() {
        let c = Config::default();
        for page in pages() {
            for r in page.rows {
                if let Control::Slider { table: "island", key, min, max, get, .. } = r.control {
                    assert_eq!((get(&with_island(&c, key, min)), get(&with_island(&c, key, max))), (min, max), "{key}");
                }
            }
        }
    }

    #[test]
    fn the_islands_pages_exist_and_only_sliders_share_a_line() {
        let all = pages();
        assert!(ISLAND_PAGES.iter().all(|(t, _)| all.iter().any(|p| p.title == *t)));
        for page in &all {
            for (i, r) in page.rows.iter().enumerate().filter(|(_, r)| r.beside) {
                let slides = |r: &Row| matches!(r.control, Control::Slider { .. });
                assert!(slides(r) && slides(&page.rows[i - 1]) && !page.rows[i - 1].beside, "{}", r.label);
            }
        }
    }

    #[test]
    fn a_reset_writes_only_what_was_changed_and_can_be_undone() {
        let page = pages().into_iter().find(|p| p.title == "Island").unwrap();
        let mut c = Config { theme: "ocean".into(), ..Config::default() };
        assert_eq!(reset(&page.rows, &c), (vec![], vec![]), "the theme stays");
        c.island.collapsed_w += 20.0;
        let (first, now) = reset(&page.rows, &c);
        assert_eq!((first.len(), first[0].1), (1, "collapsed_w"));
        let apply = |v: &Values| v.iter().fold(String::new(), |t, (table, key, value)| set_value(&t, table, key, value));
        assert_eq!(crate::config::parse(&apply(&first)).unwrap(), Config::default());
        assert_eq!(crate::config::parse(&apply(&now)).unwrap().island, c.island);
    }

    #[test]
    fn every_row_is_in_exactly_one_card() {
        for page in pages() {
            let all: Vec<usize> = cards(&page.rows).into_iter().flatten().collect();
            assert_eq!(all, (0..page.rows.len()).collect::<Vec<_>>(), "{}", page.title);
        }
    }

    #[test]
    fn each_page_has_its_own_colour_and_a_subtitle() {
        let all = pages();
        for (i, a) in all.iter().enumerate() {
            assert!(!a.subtitle.is_empty(), "{}", a.title);
            assert_eq!(a.colour.3, 0xFF, "{}", a.title);
            for b in &all[i + 1..] {
                assert_ne!(a.colour, b.colour, "{} and {}", a.title, b.title);
            }
        }
    }

    #[test]
    fn every_language_is_offered_after_following_windows() {
        let all = languages();
        assert_eq!(all.len(), 13);
        assert_eq!(all[0], ("system", "Same as Windows"));
        assert!(all.iter().any(|&(v, name)| v == "zh-CN" && name == "简体中文"));
        for (v, _) in &all {
            let text = set_value("", "general", "language", &toml_string(v));
            assert_eq!(crate::config::parse(&text).expect("language parses").general.language, *v);
            assert_eq!(chosen_language(v), *v);
        }
        assert_eq!(chosen_language("tlh"), "system");
        assert_eq!(chosen_language("PT-br"), "pt-BR");
    }

    #[test]
    fn slider_snaps_to_its_step() {
        assert_eq!(slider_value(0.0, 0.0, 1000.0, 50.0), 0.0);
        assert_eq!(slider_value(0.26, 0.0, 1000.0, 50.0), 250.0);
        assert_eq!(slider_value(2.0, 4.0, 12.0, 1.0), 12.0);
        assert_eq!(slider_toml(250.0, 50.0), "250");
    }
}
