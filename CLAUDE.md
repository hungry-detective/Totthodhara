# Totthodhara: notes for coding agents and contributors

A Dynamic-Island-style notch and a taskbar replacement ("the dock") for
Windows 11. One Rust program of about 9 MB, no framework, no web view. The
[README](README.md) says what it does for people; this file says how it works
and what to watch out for. Keep it true: when you change something described
here, change it here too.

## Commands

```powershell
cargo test --quiet                      # all tests; about a second
cargo build --release                   # 1 to 4 minutes (LTO)
powershell -ExecutionPolicy Bypass -File scripts\install.ps1    # build, then install to .\app and start
# the README's pictures: run the picture_ tests with NP_SHOTS=.tmp\readme, then
python scripts\shots-to-png.py .tmp\readme
python scripts\readme-pictures.py .tmp\readme .tmp\readme-out   # laid out; docs\pictures holds them at 1600 px
# a release: see "Making a release" below
powershell -ExecutionPolicy Bypass -File scripts\store.ps1      # the Microsoft Store's package, into dist
```

- Rust 2024, `windows` crate 0.101, MSVC toolchain. `.cargo/config.toml` links
  the C runtime statically, so no redistributable is needed.
- `#[ignore]`d tests touch the real PC (they read windows, start Office or
  LibreOffice, play with the tray). Read one before running it. Those called
  `picture_...` only draw pictures and are safe.
- On the owner's PC, Rust is in `E:\Rust` and everything the build writes
  belongs on `E:`, never on `C:`. `install.ps1` sets this up.
  For cargo by hand, set:
  `RUSTUP_HOME=E:\Rust\rustup`, `CARGO_HOME=E:\Rust\cargo`,
  `TEMP` and `TMP` = `<repo>\.tmp`, and put `E:\Rust\cargo\bin` on `PATH`.
- `app\`, `.tmp\`, `dist\` and `target\` are not in git. `app\` is the owner's
  own installed copy, **with their settings and history in `app\data`**.

## How it is put together

**One UI thread, one `App`** (`src/app.rs`). It owns the config, graphics,
panels and tray icon, and reacts to window messages. Everything slow runs on a
thread from `net::spawn` (COM ready, multithreaded) and answers with an
`AppEvent` through `EventSender` (`src/events.rs`). Never block the UI thread.

**Drawing.** The glass, sizes and springs are Windows.UI.Composition visuals
(`src/render/island.rs`), animated by Windows itself: the app does no work per
frame. Content is drawn with Direct2D and DirectWrite through `Painter`
(`src/ui/painter.rs`), in DIPs, only when something changed. While drawing,
panels push `HitRegion`s; clicks are matched against those.

**Clicks while closed.** The island's window is always as large as the open
island, so closed it must let clicks through (`WS_EX_TRANSPARENT`).
`App::follow_clicks` decides this anew at every cursor check: only a music
button, or a notification that opens its app, takes a click. Switching it from
anywhere else left an unseen area that swallowed clicks on Explorer below.

**Panels.** Each tab implements `Panel` (`src/panels/mod.rs`): `draw`,
`on_open`, `on_close`, `on_action`, `on_event`, and more with defaults
(`on_press` and `on_press_move` for selecting text, `on_hover` for what the
wheel is over, `holds_open` while it has the keyboard). A tab costs nothing
while closed: what it needs starts in `on_open` and stops in `on_close`. Two
work from the start: reminders are waited for (only while there are any), and
screen time is counted. Both end when their tab is switched off (`Drop`).

To add a tab: a variant in `PanelId` (names, title, glyph), a line in
`make_panel` (`app.rs`), its `Action` variant (`ui/hit.rs`), its place in
`PANELS` (`config/mod.rs`), a `picture_` test, and the README. People who have a
`panels` list of their own don't get a new tab from `PANELS`: add it to
`LATER_PANELS` and raise `PANELS_VERSION`, and it is added to their list once.
Settings lists every tab by itself.

What a tab keeps goes through `kept.rs`: a JSON file written whole or not at
all, and put aside as `.bad` when it can't be read. Text is typed into a
`Field` (one line) or a `TextBox` (several, with selection and undo).

**Config.** `data\config.toml` next to the exe. Every key is optional, unknown
keys are reported, and edits take effect at once (`config/watch.rs`). The
Settings window only changes single keys in the text (`settings/edit.rs`), so
comments and order stay.

| Folder | What is in it |
|---|---|
| `app.rs`, `layout.rs`, `presence.rs`, `monitors.rs` | the island: sizes, when it hides, goes slim or opens, which screen |
| `window/` | the overlay window, tray icon, hotkeys, keyboard hooks, watching other windows |
| `render/`, `ui/` | compositor visuals, devices, pictures; painter, tabs, text field, logos |
| `music/`, `search/`, `ai/`, `calendar/` (with reminders), `todo/`, `notes/`, `widgets/`, `wallpaper/`, `tools/`, `shelf/`, `taskmgr/`, `screentime/`, `clipboard/`, `notifications/`, `controls/` | one per tab |
| `clipbar/` | the shelf bar above Windows' taskbar: cards, meters, its clipboard window (`board.rs`), drop zone (`zone.rs`), glass menu (`menu.rs`), a long list with a search line (`finder.rs`, Settings' time zones), the speed on Windows' taskbar (`taskspeed.rs`) |
| `livewall/` | a video or picture behind the desktop icons (after FeatherWall, MIT), paused while hidden; Settings shows a chosen folder's files as tiles (`settings/livegallery.rs`: thumbnails on a thread, the tile under the pointer plays muted in a visual of its own) |
| `search/` | the Search tab, with tabs for apps, folders, files and settings; the search key opens it in the clipboard window's frame as a launcher (`search.window`, `open_search_window`); files come from Everything (voidtools) through its `WM_COPYDATA` messages when it runs (`everything.rs`), else from Windows' index. Without it, Settings and the search window offer to install it: winget in a console of its own (the user sees and answers it), else voidtools' download page |
| `tools/picker.rs`, `tools/marks.rs` | the screenshot key, after Snipping Tool: a bar at the top (area, window or screen; Quick markup, `screenshots.mark`, Ctrl+E), then marking up from a bar under the part, which has handles of its own. Marks stay shapes (picked up, moved, resized, turned; undo keeps whole states) until Done, Save as or Copy only draws them into the pixels (`painter::offscreen`) |
| `mouse/` | mouse tools on a thread of their own: Ctrl twice finds the pointer, click marks, crosshairs, Mouse Jump, wrapping at the edges, hiding it while typing (`data\pointer-hidden.txt` brings it back after a crash) |
| `popups/` | volume, brightness, Caps Lock and so on, and keeping Windows' own popups away |
| `preview/` | Space on a file in Explorer: pictures through WIC, SVG through `resvg` (`svg.rs`; files it names are never read, they could be on a network), a PDF's pages and web pages to scroll through (`pages.rs`: only those near the view are drawn, asked for by `PreviewWindow::missing`), videos and sounds that play (`gif.rs`: a GIF's frames made one by one when due, never kept; `Turn`, `kept` and `whole` in `window.rs`: zoom around the pointer, with a sharper picture asked for once enlarged, `missing`; `cost.rs`: what the last look took, read only while one is open and shown on the Settings page; `player.rs`: Windows' `MediaPlayer`, a visual over the window, asked every 150 ms and never touched from its own events), ZIP lists and the words of Office files (`packed.rs`), text, else Windows' thumbnail. See-through pictures get light or dark paper (`on_paper`). HTML is drawn by the PC's own Edge or Chrome, started headless for that one look and spoken to over a pipe (`web.rs`): offline unless `preview.online`, files on other computers refused, no browser: its code |
| `taskbar/` | the dock |
| `settings/` | the Settings window. The island's pages (`ISLAND_PAGES`: Look, Behaviour, Tabs, Apps, Popups, Music, Calendar, Notifications) are one line of choices at their top (two when narrow) and stand in under Island in the sidebar; the preview there (`island_preview.rs`) keeps one scale and shows the setting being dragged or pointed at (`View::focus`). The real island follows a dragged size too (`AppEvent::Trial`, `App::on_trial`): nothing is written until the slider is let go. `Control::Reset` puts a page's own keys back to the defaults, and undoes it. `Row::beside` puts two sliders on one line. The sidebar never scrolls: its lines move together in a lower window (`nav_step`) |
| `setup/`, `update/` | installing, package identity, removing; updates |
| `kept.rs`, `net.rs`, `log.rs`, `support.rs`, `autostart.rs` | small files in `data\`, web requests, debug output (never to disk), "this PC doesn't have that", starting with Windows |

Every file starts with a `//!` comment saying what it is for. Read that first.

## The shelf bar

"Solid when closed" (`shelf_bar.solid`) keeps only a thin line in the theme's
solid colour, as wide as the closed island (`line_align`), and reserves no
room; resting on it opens the whole bar over the windows, and it closes again
once the pointer has left (`TIMER_SLIM`).

The **smart shelf** (`shelf_bar.smart`, `clipbar/smart.rs`) takes the bar's
place: Shift pressed twice (`clipbar/shifts.rs`) lists the newest copies under
the text cursor, or the pointer when nothing takes typing (UI Automation,
`takes_typing`); the place is Windows' caret, else UI Automation's, else
MSAA's, and the last click in that window when the cursor is far from it (a
spreadsheet's cell). A shake no longer brings it: shaking is for drags. Shift
twice again puts it away; a click pastes into the app in front, which keeps
the keyboard. A click elsewhere, Escape or another app in front lets it go.

People see it as the **Clip Bar** (Settings, texts); the code and the config
section keep `shelf_bar`, so nobody's settings break. It can be solid or
transparent (no glass, no pills, outlined cards in black or white after
Windows' own mode). Its meters on Windows' taskbar hide with a fullscreen app.

The **drop shelf** (`clipbar/dropshelf.rs`, `[drop_shelf]`) is a small glass
square at a side of the screen. Shaking the mouse with the button held brings
it (else the drop zone above the bar); it holds dropped paths and text until
they are dragged out in one go, then goes. An empty one goes when the button
is let go.

`[taskbar]` is forced off in `config::parse`: the dock is no longer offered.
The shelf bar stands on Windows' taskbar, read from `Shell_TrayWnd`'s own
rect (`ShelfBar::floor`), never from `ABM_QUERYPOS`: that answer sometimes
counts the bar's old strip as taken, and maximised windows then jumped up
and down. The `ai` tab is now "Apps": only programs and sites the user adds.

Meters, clocks and speed are `Group`s. `shelf_bar.left`/`right` keep their
order (`clipbar::ends`), and they are dragged along the bar with a lifted ghost
and a gap where they land (`Ghost`, `drop_spot`). Meters and speed can also go
to either end of Windows' taskbar (`taskspeed.rs`, one window per group).

The clipboard window stands in for the bar once opened (`board_mode` in
`host.rs`): the bar becomes a line at the right, resting on it brings the
window back, and the window's grid button brings the bar back. Shift pressed
twice opens or closes it (`clipbar/shifts.rs`, a hook on its own thread).
Clicking a copy pastes it and leaves it where it is in the list.

Shift and a click choose several copies (`ClipPanel::chosen`, the smart shelf's
`Smart::chosen`, the bar's `ShelfBar::chosen`; there "Paste all" takes free room
beside the cards, `lay_out_with`, so no card moves under the pointer). It pastes them one after another on a thread (`clipboard/together.rs`), as
the clipboard holds one thing at a time. `shifts::held_to_choose` keeps that
Shift from counting as a tap.

A drag over the bar itself doesn't open the drop zone window: a pill grows
among the cards (`drop_since`, `TIMER_DROP`, frames only while dragging) and
the bar takes the drop. The window is only for a shake away from the bar.

Timer ids of `app.rs` and `clipbar/host.rs` share one window: keep them
apart (the live wallpaper's once shared 44 with the slim line, and never ran).

The live wallpaper tells `MediaPlayer` the size to decode to
(`SetSurfaceSize`, `surface_size`): without it Windows decodes small and the
brush stretches it, which looks blurry.

## The dock

`src/taskbar/`. A thread-local `Host` on the UI thread owns a `Bar` per screen.

- **Speed** (`[taskbar] speed`): `IslandVisual::set_pace` scales its springs
  and fades; the bars get it from the config, popups from the thread-local
  `taskbar::pace()`, the zoom from `Lens::step(pace)`.

- **Hiding Windows' taskbar** (`explorer.rs`): it is set to auto-hide and its
  windows are hidden. What it was before goes into `data\taskbar-hidden.txt`
  *first*, so every way out can restore it: quitting, the next start, and the
  watchdog (`--watchdog <pid>`, a second copy of the exe that waits for the
  first to end). Never change this order. Explorer shows its bar again whenever
  it likes, so a hook (`Keeper`) hides it at once; it must end before `restore`.
- **Calling a tucked dock** (`tuck.rs`, `hide.rs`): its window is then a strip of
  2 px, at the bottom along the whole edge. The time runs from the first touch,
  never from the last move.
- **Space for maximised windows** (`workarea.rs`): set without announcing it.
  Explorer puts its own value back whenever it hears of a change, and the two
  would argue for ever.
- **Right-clicking the dock** (`buttons.rs`, `dock_lines`) also offers
  Settings, Pause notch, Restart and Quit, so the tray icon can be hidden
  (`general.show_tray_icon`, on by default; its menu stays while shown). It
  is visible whenever the dock is off, whatever the switch says: then it is
  the only way to Settings and Quit.
- **Tray icons** (`tray/`): our own `Shell_TrayWnd` window gets them first and
  passes everything on to Windows' taskbar. Icons of programs run as
  administrator never reach us, nor do those added while Windows' taskbar is in
  front of ours (at sign-in, when everything starts at once); `held.rs` adopts
  them. An adopted icon doesn't say where its clicks go, so until its app has
  answered `ask_silent` it is "silent": a click opens its program instead.
- **Apps that leave the taskbar and come back** (`tray/host.rs`): an app that
  goes to the tray calls `ITaskbarList::DeleteTab`, and later `AddTab`. Windows
  finds the taskbar for that through the `TaskbandHWND` property of the first
  `Shell_TrayWnd`, which is ours. Without Explorer's own value on it, `AddTab`
  fails, the window keeps its `ITaskList_Deleted` mark, and the app is missing
  from the dock until it is restarted. `AddTab` sends no message either, so the
  dock looks again half a second after a window has changed.
- **Re-entrancy**: menus and COM calls pump messages while `Host` is borrowed.
  Messages that come then are queued (`Deferred`). Keep to that pattern, or it
  panics, and a panic ends the app (`panic = "abort"`).
- **Pins** are imported from Windows once, then kept in the config.
- `[taskbar] preview = true` draws the dock over Windows' taskbar without
  hiding it. Use that to look at changes.

The island and dock must survive "minimise all" and "show desktop": while that
happens, the desktop briefly looks like a fullscreen window, so both look again
once the windows have settled (`window/foreground.rs`, `TIMER_SETTLE` in
`app.rs`, `taskbar/tuck.rs`).

## Setup, identity, updates

There is **one exe with several jobs** (`src/setup/mod.rs`):

| Started as | Does |
|---|---|
| a name containing "setup", no arguments | the install window |
| `--install-to <dir>` | installs silently, without setting up notifications |
| `--update <dir>` | takes the place of the app in `<dir>` and starts it |
| `--uninstall` | copies itself to the temp folder and continues there as `--uninstall-from <dir>` |
| `--trust`, `--untrust` | as administrator: the certificate, nothing else |
| `--settings`, `--watchdog <pid>` | opens Settings; see "The dock" |
| anything else | the app |

Installing is per user: no administrator, an entry in `HKCU\...\Uninstall`, a
Start menu shortcut, and the Run entry the app itself writes at its start.

**Package identity** (`setup/identity.rs`). Reading notifications needs one. A
small signed package (`package\totthodhara.msix`) with an "external location"
gives it to the exe in its folder.

- Windows ends every process of a package when the package is removed. So the
  setup must not belong to it: as built, the manifest names a package that
  doesn't exist (`Totthodhara.SetupApp`), and installing writes the same bytes
  with `Totthodhara.Personal`. Both names have the same length on purpose.
- A plain build (the portable zip, `app\`) names the setup's package too.
  "Set up" in the Notifications tab therefore makes the running exe the
  app's first (`install::become_app`: renamed aside, rewritten, `.old` goes
  at the next start), then restarts.
- `package\totthodhara.msix` must be built from `package\content` (its name,
  publisher and `totthodhara.exe`). Until 2026-12-15 it was another app's
  package, and Windows never gave our exe the identity. `make-package.ps1`
  also finds the tools in Microsoft's NuGet package
  Microsoft.Windows.SDK.BuildTools, unpacked into `.tmp\sdkbt`.
- A notification shows on the island as one line at the music pill's size
  (`SizeClass::Banner`): its app's icon, then "title: message".
- A click on a notification does what Windows' own banner does
  (`notifications/open.rs`): the listener doesn't give the toast's `launch`
  words, so they are read from Windows' `wpndatabase.db` (read-only) and given
  to the app's registered activator (package manifest, registry or Start menu
  shortcut). That opens the right chat, or the right browser profile. Only
  when that can't be done is the app just started. Apps like Electron ones
  that listen only in their own process say nothing there: they just open.
  Pressing such a notification in Windows' own centre was tried: nothing
  reaches the app from there, not even by the mouse. Claude's app is the
  exception: its group names the session, and `claude://` opens it.
- The certificate's key was destroyed after signing (`make-package.ps1`), so
  trusting it can't be abused. A new package therefore means a new certificate
  and one more administrator question for everybody. Avoid changing
  `package\content`.
- The setup runs in the downloads folder and asks for an administrator, so it
  loads DLLs only from System32 (`build.rs`, `setup::run`). Keep that.

**Updates** (`src/update/`). 20 seconds after the start and then every ten
minutes, the app asks GitHub's API for the latest release. The API allows 60
questions an hour per connection; when it says no, the website's
`releases/latest` is read instead, whose redirect names the tag
(`offer::from_page`), and the zip's size comes from the zip itself. A newer one must
carry `Totthodhara-windows-portable.zip` and `<zip>.sha256`, both under this
repository's releases; the zip is fetched, checked against that hash and its
size, and offered. It is installed only on a click: Windows' own `tar.exe`
unpacks `totthodhara.exe` into the temp folder, which runs as `--update <dir>`.
Totthodhara 2 (up to 2.0.4) looks for exactly the same two files, so its
copies are offered 3.x as well.

## Making a release

1. Everything committed, tests green, pushed to `main`.
2. Raise `version` in `Cargo.toml`; the tag is `v<version>`.
3. `cargo build --release`, then a zip with `Totthodhara.exe` and a short
   `README.txt` at its root, named exactly `Totthodhara-windows-portable.zip`,
   and `<zip>.sha256` holding `<lower-case hash>  Totthodhara-windows-portable.zip`
   (as `package.ps1` in v2.0.4 made them).
4. `gh release create vX.Y.Z <zip> <zip>.sha256 --repo hungry-detective/Totthodhara --latest`.
5. A release must always have both files, under exactly these names.

## The Microsoft Store's copy

Not listed yet: the Store has no Totthodhara (2026-12-16), and the ID once
linked here (9P2959VB9726) is PixelPerch's. Link the README to the Store only
once the owner gives Totthodhara's own address. A new version is then a
GitHub release and one upload there (Partner Center, **Start update**,
Packages), which only the owner can do.

`cargo --features store`, built and packed by `scripts\store.ps1` into
`dist\Totthodhara-Store-<version>.msix`. It is unsigned: the Store signs it. What
to fill in there is in `package\store\listing.md`; its pictures come from
`python scripts\pictures.py store`. `src/store.rs` is the only new module;
everywhere else, look for `STORE`. What is different, and why:

- **No setup, no updater, no certificate.** Windows installs, updates and
  removes it, and the package itself gives the identity. `build.rs` leaves the
  `<msix>` line out of the manifest.
- **Files** are in the package's local folder, as its own folder is read-only.
  Text is sealed for the Windows account (`kept.rs`): Store policy 10.5.4 asks
  for encryption. Copies from password managers are left out at first.
- **Starting with Windows** is the manifest's `startupTask`, not a Run entry.
- **Registry values are written by Windows' reg.exe** (`controls/registry.rs`).
  What a packaged app writes itself goes to a private registry that Windows
  never reads. A process from outside the package doesn't have that, but our own
  exe always belongs to the package, however it is started.
- **Quick Controls switch directly, as in the normal copy.** The owner decided
  so, knowing that policy 10.2.8 asks for official ways and that night light,
  nearby sharing, energy saver, airplane mode and mono audio have none. If
  Microsoft objects, let that tile open its page in Windows' Settings.
- **It is told before it is removed or updated**: `WM_ENDSESSION` with
  `ENDSESSION_CLOSEAPP`. Then it quits and gives Windows' taskbar back
  (`is_being_closed`). The watchdog can't: Windows ends it too. After an update
  Windows opens the app again (`come_back_after_updates`).

It has its own target folder, so it can't end up in a release. Run the tests in
both variants. When `PRIVACY.md` stops being true, change it: the Store links to
it.

## Decisions already made

- **Light above all.** No background polling beyond the cursor check of the
  closed island and, while screen time is on, one look every five seconds at
  which window is in front, with one in six also at what runs; no web view, few
  dependencies. `scripts\measure.ps1` measures; results go into
  `docs\footprint.md`.
- **All data next to the exe**, in `data\`, with limits on its size. Private
  clipboard text is sealed with DPAPI.
- **Nothing goes online unasked** except the look for updates, which has a
  switch. New services need a row in the README's "What goes online".
- **No features that drive other apps' windows.** A tab with mute and end
  buttons for calls was built and taken out again: it broke with every update
  of the apps. Snap zones and a colour picker were declined too.
- **The shelf never copies, moves or deletes files itself.** It keeps paths.
  The one exception: a picture dragged from a browser has no file, so it is
  saved in `data\dropped` (the newest 200 are kept, `clipbar/drop.rs`). What
  it is given is never taken as a move; dragged out, the target copies, or
  moves when the user has chosen that.
- **A copy is private** when a password manager's own format says so, or when
  an app kept it out of Windows' history *and* it looks like a password (one
  word, no spaces). That mark alone is set by many apps for plain words.
- **Screen time** knows apps by name and minutes only: no titles, no addresses.
  Background time counts only apps that were in front in the kept days (most of
  what runs is no app), never Windows' own, and only while someone is there.
- **Updates are never silent**, and always checked against the release's SHA-256.
- **Files are never overwritten** by the converter, and originals only read.
  Office is used in its own hidden process with macros off; an Office the user
  works in is left alone.
- **It has to work on every PC**: other drives, screens, scales, languages, no
  battery, no microphone, no Office. Missing things are greyed out or left out
  (`support.rs`).
- Don't take code or layouts from other notch apps; several have licences that
  forbid it.

## Style

- Comments and texts are short, plain English that says *why*. Test names are
  sentences about behaviour (`a_running_program_can_be_replaced`).
- Work out positions and decisions in pure functions and test those; keep the
  Win32 part thin.
- Errors are handled or logged with `log::debug`; user-facing ones are one
  short sentence without codes.
- Commits: `feat:`, `fix:`, `docs:`, `test:`, `chore:`, `refactor:`, `build:`.
- Some files have CRLF line endings, some LF. Keep what the file has.

## Looking at the result

`painter::shot` draws without a window. `shot::take` and `shot::clear` write
raw BGRA pictures into the folder named in `NP_SHOTS`; `shot::tab` draws a whole
tab, `shot::landscape` and `shot::app_icon` stand in for real pictures. This is
the safest way to check a change, and the README's pictures are made like this.
Never put real content of anybody's PC into pictures, tests or logs.

Draw a changed tab at the usual width and at the narrowest one (`NP_WIDTH=520`,
`layout::OPEN_WIDTH_MIN`), and with long values. A hanging island's contents are
narrower than `expanded_w`: its shoulders take 12 on each side.

When trying things in the running app on somebody's PC:

- Check first that no fullscreen game or call is going on.
- Put back the pointer, the clipboard and `config.toml`. Don't print the
  clipboard, window titles or network names.
- Don't switch the microphone, Wi-Fi, Bluetooth or display mode. Don't close or
  move windows that aren't ours.
- Don't turn the dock on or off for the user, and ask before restarting
  Explorer.

## Pitfalls that cost time before

- Setting a composition property plainly is ignored while a spring still runs on
  it (nearly a second), even after `StopAnimation`. Put things in place with
  `at_once2`/`at_once3` (`render/island.rs`), and set the plain value too: a
  spring started right after starts from the plain value, not the key frame.
  The ignored `live_highlight_*` and `live_shape_*` tests there show a small
  window and read its pixels.
- Bash heredocs here drop a backslash before `,`, `;` and `u` in some scripts:
  write code with backslashes through the editor, not `cat <<EOF` or `python -c`.
- A popup pushed while the island is open, hidden or paused is dropped. One that
  must be seen says so in `PopupKind::can_wait` and is shown afterwards.
- A character outside the basic plane (an emoji) comes as two `WM_CHAR`s;
  `app.rs` joins them.
- Explorer moves dragged files itself and then reports that nothing was done. It
  moves to another drive only when the preferred drop effect says so
  (`clipboard/dragout.rs`).
- Names in a program's version resource may come with a wrong length; they end at
  the first zero (`first_string` in `taskmgr/sys.rs`).
- `WM_CLOSE` to the app's windows is not "quit". `WM_APP_QUIT` is.
- At the end of `main::run` the process ends itself (`TerminateProcess`), after
  `App` was dropped: letting go of Direct2D while unloading crashed, and
  Windows' report of that kept the exe busy for half a minute.
- A running exe can be renamed but not deleted. Updating relies on that;
  `totthodhara.old` is removed at the next start.
- The text painter centres vertically in its rectangle. Give text only the
  height of the lines it needs.
- Text on a composition surface must sit at whole pixels, or it shakes from one
  redraw to the next (`place` in `painter.rs`).
- Windows' "Transparency effects" may be off. Then there is no blur, and a
  denser tint is used (`render::glass_tint`).
- `SHGetFileInfo`-style icon bitmaps may have plain instead of premultiplied
  alpha; `render/image.rs` fixes that.
- In PowerShell 5.1, `$null` for a string parameter of a P/Invoke becomes "".
  Use `[NullString]::Value`.
- `Remove-Item -DeleteKey` works only with a literal `Cert:\` path, not through
  the pipeline.
- **Windows answers late in Quick Controls.** It says yes to a radio before it
  has switched it, needs seconds for the Bluetooth list right after, and lets the
  first Wi-Fi list wait until the user answered its question about location. So
  lists are read on threads of their own, a switch is waited for (`until`), and
  the panel skips states from before its last click (`is_old`).

## Calendars by link

`calendar/ics.rs` reads iCalendar files (repeats by the `rrule` crate; zones by
chrono-tz, Outlook's Windows names through Windows' ICU); `calendar/feeds.rs`
keeps the links sealed with DPAPI in `data\calendars.json`, fetches every 30
minutes on its own thread and holds the events in memory only. The secret link
is never logged or shown. Settings' page is `settings/calendars.rs`.

## Where it stands

The owner's list of features is complete as of 1.1.3. They asked for no further
suggestions: fix what is reported, and build something new only when asked.

## Not proven yet

- An update of the Store's copy through the Store.
- Two screens with different scales have only been tested as logic.
- Converting while the user's own Office is open, and icons of administrator
  programs that identify themselves only by GUID.
- Windows on ARM: the x64 build should run emulated; nobody has tried.
