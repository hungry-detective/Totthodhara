<p align="center"><img src="docs/pictures/hero.png" alt="Totthodhara: the island open on music at the top of the screen, the clipboard window, the smart shelf, the drop shelf and the Clip Bar above Windows' taskbar"></p>

<p align="center">
  <a href="https://github.com/hungry-detective/Totthodhara/releases/latest"><img src="https://img.shields.io/github/v/release/hungry-detective/Totthodhara?label=download&style=for-the-badge&color=60cdff&labelColor=1e1f26" alt="Download the latest release"></a>
  <a href="https://github.com/hungry-detective/Totthodhara/releases/latest"><img src="https://img.shields.io/github/downloads/hungry-detective/Totthodhara/total?style=for-the-badge&color=7c5cff&labelColor=1e1f26" alt="Downloads"></a>
</p>

<h3 align="center">A Dynamic Island and a clipboard bar for Windows.</h3>
<p align="center">A small island hangs from the top of your screen: music, calendar, quick controls,<br>notifications and more, one click away. Above the taskbar, the Clip Bar keeps everything you copy.<br>One Rust program of a few MB. No web view, no account, nothing sent anywhere unasked.</p>

---

## ⬇️ Download

- **Portable zip:** download **[`Totthodhara-windows-portable.zip`](https://github.com/hungry-detective/Totthodhara/releases/latest/download/Totthodhara-windows-portable.zip)**, extract it anywhere and run `Totthodhara.exe`.

The portable copy keeps all it knows in the `data` folder next to the exe: settings, clipboard history, notes and the rest. It looks for updates on GitHub; when one is out it is downloaded, checked against the release's SHA-256, and installed **only when you click Update**. Only the program is replaced: your `data` folder stays as it is.

## 🏝️ The island

<p align="center"><img src="docs/pictures/island-tabs.png" alt="The island's tabs: music, calendar, quick controls, screen time, widgets, notifications, to-do, notes, task manager, tools, file shelf and clipboard"></p>

Closed, it is a small pill at the top of the screen that shows what is playing, the time, or a timer. Point at it and it opens; every tab is one click or a scroll away, and a tab you switch off costs nothing.

| Tab | What it does |
|---|---|
| **Music** | Whatever plays (Spotify, a browser, any player Windows knows): cover, buttons, a wavy seek bar and lyrics |
| **Calendar** | Your month, today's events and reminders; Google, Outlook or any calendar by its link |
| **Quick Controls** | Volume, brightness, Wi-Fi, Bluetooth, night light, energy saver and more, without opening Settings |
| **Screen time** | How long each app was in front today and this week, by name only |
| **Notifications** | Windows' notifications, grouped, read in full; also shown on the island, two lines at a time |
| **Widgets** | Weather, free space on your drives, timers |
| **To-do and Notes** | Tasks with times, and notes that save as you type |
| **Task Manager** | Processor, memory, graphics, disk and network at a glance, and the busiest apps |
| **Tools** | Screenshots of an area, a window or a whole screen, marked up first if you like (Quick markup, Ctrl+E): pen, highlighter, eraser, arrows, lines, boxes and ellipses you can move, resize, turn and fill, text, ten colours, three sizes, undo; then saved, saved where you say, or only copied. And converting documents and pictures (PDF, text, RTF, JPG, PNG) |
| **File shelf** | Drop files on it now, drag them all out later |
| **Search** | Apps, Windows settings and files by name (<kbd>Alt</kbd>+<kbd>Space</kbd>); much faster with [Everything](https://www.voidtools.com) |
| **Clipboard, Apps, Wallpapers** | Your copies, your own apps and sites, and wallpapers |

<p align="center"><img src="docs/pictures/notification.png" alt="A notification on the island, two lines at a time"></p>

Volume, brightness, Caps Lock and the like show as small popups on the island instead of Windows' own.

## 📋 The Clip Bar

<p align="center"><img src="docs/pictures/clip-bar.png" alt="The Clip Bar above Windows' taskbar: processor, memory, a world clock, copies and network speed"></p>

Every text, link, colour, picture and file you copy becomes a card on a thin bar above Windows' taskbar. **Click a card to paste it** into the app you were in, drag it out into any app, or right-click it to pin it, change it (UPPER, lower, trim…) or delete it. Processor, memory, world clocks and network speed sit at either end; drag them where you like, even onto Windows' own taskbar.

- **Solid when closed:** only a thin line, as wide as the island, until you point at it.
- **Private copies stay private:** what a password manager copies is never kept, and history text is sealed with Windows' own encryption (DPAPI).

<table>
<tr>
<td width="50%"><img src="docs/pictures/smart-shelf.png" alt="The smart shelf: the newest copies by the text cursor"></td>
<td width="50%"><img src="docs/pictures/clipboard-window.png" alt="The clipboard window with tabs for text, links, pictures and files"></td>
</tr>
<tr>
<td><b>Smart shelf.</b> Press <kbd>Shift</kbd> twice and your newest copies show by the text cursor (or the pointer). Click one to paste it; <kbd>Shift</kbd> twice again, a click elsewhere or <kbd>Esc</kbd> puts it away.</td>
<td><b>Clipboard window.</b> Your whole history as cards, with search and tabs for text, links, pictures and files. Hold <kbd>Shift</kbd> and click to choose several, then <b>Paste all</b> pastes them in that order (on the bar and in the smart shelf too).</td>
</tr>
</table>

<p align="center"><img src="docs/pictures/drop-shelf.png" width="300" alt="The drop shelf holding three files"></p>

**Drop shelf.** Shake the mouse while dragging and a small shelf comes to the side of the screen. Drop files, text or pictures from a browser on it, go wherever you need, and drag them all out in one go. The shelf keeps paths: it never moves or deletes your files.

## 🎞️ Live wallpaper, light enough for a low-end laptop

A video or picture behind your desktop icons, made to cost as little as possible:

- **Windows' own player decodes the video**, on the graphics chip where it can. No codecs or engine of its own, nothing to install.
- **Nothing is drawn per frame by the app.** Each frame goes straight onto the desktop through Windows' compositor.
- **Decoded at your screen's size**, so it stays sharp without wasting work on a bigger picture.
- **Paused whenever it can't be seen:** a maximised or fullscreen window in front, a game or a presentation, the lock screen, or battery saver.
- **Quitting puts your old wallpaper back.**

## 🖱️ And more

- **Mouse tools:** press <kbd>Ctrl</kbd> twice to find the pointer, click marks, crosshairs, jump across screens, hide the pointer while typing.
- **Space to preview:** press <kbd>Space</kbd> on a file in Explorer to see what is in it: pictures and SVG drawings, every page of a PDF, web pages (HTML) as they look, videos and music that play right there, text and code, the words of Word, Excel, PowerPoint and OpenDocument files, and what a ZIP holds. Scroll with the wheel, the scrollbar, <kbd>Page Up</kbd>/<kbd>Page Down</kbd>, <kbd>Home</kbd>/<kbd>End</kbd>. Zoom a picture with the wheel (<kbd>Ctrl</kbd> and the wheel for pages and text), <kbd>+</kbd>/<kbd>-</kbd>, or a double click, and drag to move it; GIFs move. Its page in Settings, **File preview**, also shows the memory, processor and graphics it uses.
- **12 languages,** themes from glass to solid colours, and it follows Windows' light and dark mode.

## ⚙️ Settings

<p align="center"><img src="docs/pictures/settings-general.png" alt="Settings: General page"></p>

<table>
<tr>
<td width="50%"><img src="docs/pictures/settings-clipbar.png" alt="Settings: Clip Bar page"></td>
<td width="50%"><img src="docs/pictures/settings-mouse.png" alt="Settings: Mouse page"></td>
</tr>
</table>

Everything is in one Settings window, opened from the tray icon or by right-clicking the island. Changes take effect at once. The settings are also a plain `config.toml` in the `data` folder, comments and all.

## 🌐 What goes online

Nothing is sent anywhere unless you use the feature that needs it.

| When | Where |
|---|---|
| Looking for updates (can be switched off) | GitHub's API and releases of this repository |
| Weather in Widgets | Open-Meteo |
| Lyrics in Music | LRCLIB |
| Wallpapers tab | Bing, Wallhaven, Picsum |
| Calendars you add by link | The address you gave |
| "Install Everything" in Search | winget, Windows' own installer, which downloads it from voidtools |
| Web pages (HTML files) previewed with Space, only after you switch "Web pages may go online" on | Whatever addresses the page names |
| Apps and sites you add | Only opened when you click them |

## Build from source

Windows 10 or 11, Rust (stable, MSVC or GNU).

```powershell
cargo test --quiet
cargo build --release                                       # target\release\totthodhara.exe
powershell -ExecutionPolicy Bypass -File scripts\package.ps1 # dist\Totthodhara-windows-portable.zip and .sha256
```

[CLAUDE.md](CLAUDE.md) explains how the program is put together. The pictures on this page are drawn by the app's own code from made-up content (`cargo test picture_ -- --ignored` with `NP_SHOTS` set), then laid out by `scripts\readme-pictures.py`.

## Licences

Code under other licences is listed in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
