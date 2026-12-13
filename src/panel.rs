//! The clipboard panel: a big window that opens above the shelf, with
//! filter tabs, search, and large cards (pin, delete, coloured file tiles).
//!
//! Its layout and look follow the clipboard and file-shelf panels of
//! PixelPerch (MIT License, Copyright (c) 2026 Rover1218,
//! https://github.com/Rover1218/PixelPerch), redrawn here with egui.
//! See THIRD_PARTY_NOTICES.md.
use super::*;

const PANEL_W: f32 = 920.0;
const PANEL_H: f32 = 300.0;
const PANEL_R: f32 = 22.0;
const PAD: f32 = 18.0;
const HEAD_H: f32 = 32.0;
const CARD_W: f32 = 156.0;
const CARD_GAP: f32 = 12.0;
const CARD_R: f32 = 14.0;
const FOOT_H: f32 = 30.0;
const SEARCH_W: f32 = 210.0;
/// How long the bin waits for the confirming second click (seconds).
const CLEAR_CONFIRM: f64 = 3.0;

// Segoe Fluent Icons, as PixelPerch uses them.
const G_TEXT: char = '\u{E8A5}';
const G_LINK: char = '\u{E71B}';
const G_IMAGE: char = '\u{EB9F}';
const G_FILES: char = '\u{E8B7}';
const G_COLOR: char = '\u{E790}';
const G_PIN: char = '\u{E718}';
const G_PINNED: char = '\u{E840}';
const G_STAR: char = '\u{E735}';
const G_DELETE: char = '\u{E74D}';
const G_SEARCH: char = '\u{E721}';
const G_EMPTY: char = '\u{E77F}';
const G_FILE: char = '\u{E7C3}';
const G_DOC: char = '\u{E8A5}';
const G_SHEET: char = '\u{E80A}';
const G_MUSIC: char = '\u{E8D6}';
const G_VIDEO: char = '\u{E714}';
const G_PDF: char = '\u{EA90}';
const G_ZIP: char = '\u{F012}';
const G_CODE: char = '\u{E943}';
const G_SLIDES: char = '\u{E8A1}';

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Tab {
    All,
    Text,
    Links,
    Images,
    Files,
    Pinned,
}

const TABS: [(&str, Tab); 6] = [("All", Tab::All), ("Text", Tab::Text), ("Links", Tab::Links), ("Images", Tab::Images), ("Files", Tab::Files), ("Pinned", Tab::Pinned)];

impl Tab {
    fn takes(self, c: &Card) -> bool {
        match self {
            Tab::All => true,
            Tab::Text => matches!(c.kind, Kind::Text | Kind::Color),
            Tab::Links => c.kind == Kind::Url,
            Tab::Images => c.kind == Kind::Image,
            Tab::Files => c.kind == Kind::File,
            Tab::Pinned => c.it.is_pinned || c.it.is_snippet,
        }
    }
}

pub struct Panel {
    pub win: PopupWin,
    tab: Tab,
    search: String,
    focus_search: bool,
    scroll: f32,
    clear_armed: Option<f64>,
    /// The window that had focus before the panel; it gets it back for pastes.
    prev_fg: Hwnd,
    was_focused: bool,
}

/// Short "how long ago" for a card footer.
pub fn relative_time(now_ticks: i64, at_ticks: i64) -> String {
    let s = (now_ticks - at_ticks).max(0) / winsys::TICKS_PER_SEC;
    match s {
        0..60 => "now".into(),
        60..3600 => format!("{}m", s / 60),
        3600..86_400 => format!("{}h", s / 3600),
        _ => format!("{}d", s / 86_400),
    }
}

/// Keeps the strip's scroll offset between the first and last card.
pub fn clamp_scroll(offset: f32, count: usize, view: f32) -> f32 {
    let content = count as f32 * (CARD_W + CARD_GAP) - CARD_GAP;
    offset.clamp(0.0, (content - view).max(0.0))
}

/// A file's tile: glyph and colour by extension (PixelPerch's file shelf look).
pub fn file_tile(ext: &str) -> (char, Color32) {
    match ext {
        "DOC" | "DOCX" | "RTF" | "ODT" | "TXT" | "MD" => (G_DOC, theme::rgb(0x2B, 0x7C, 0xD3)),
        "XLS" | "XLSX" | "CSV" | "ODS" => (G_SHEET, theme::rgb(0x21, 0x8C, 0x5A)),
        "PPT" | "PPTX" | "ODP" | "KEY" => (G_SLIDES, theme::rgb(0xD2, 0x6B, 0x2B)),
        "MP3" | "WAV" | "WMA" | "M4A" | "OGG" | "FLAC" | "AAC" => (G_MUSIC, theme::rgb(0xE0, 0x5A, 0x8A)),
        "MP4" | "AVI" | "MKV" | "MOV" | "WMV" | "WEBM" => (G_VIDEO, theme::rgb(0x7C, 0x5C, 0xFF)),
        "PDF" => (G_PDF, theme::rgb(0xD2, 0x3B, 0x3B)),
        "ZIP" | "RAR" | "7Z" | "TAR" | "GZ" => (G_ZIP, theme::rgb(0x8A, 0x6A, 0x3E)),
        "" | "FOLDER" => (G_FILES, theme::rgb(0xE8, 0xA8, 0x38)),
        e if is_code_ext(e) => (G_CODE, theme::rgb(0x2E, 0x9C, 0xA6)),
        _ => (G_FILE, theme::rgb(0x6C, 0x74, 0x80)),
    }
}

fn is_code_ext(e: &str) -> bool {
    matches!(
        e,
        "JS" | "TS" | "PY" | "CS" | "CPP" | "H" | "C" | "JAVA" | "GO" | "RS" | "RB" | "PHP" | "SWIFT" | "KT" | "SQL" | "SH" | "PS1" | "BAT" | "CMD" | "JSON" | "XML" | "HTML" | "CSS" | "SCSS" | "YML" | "YAML" | "TOML"
    )
}

fn kind_glyph(k: Kind) -> char {
    match k {
        Kind::Text => G_TEXT,
        Kind::Url => G_LINK,
        Kind::Color => G_COLOR,
        Kind::Image => G_IMAGE,
        Kind::File => G_FILES,
    }
}

fn wrapped(ctx: &egui::Context, text: &str, font: FontId, color: Color32, w: f32, rows: usize) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::single_section(text.to_string(), egui::TextFormat::simple(font, color));
    job.wrap = egui::text::TextWrapping { max_width: w.max(1.0), max_rows: rows.max(1), break_anywhere: false, overflow_character: Some('…') };
    ctx.fonts_mut(|f| f.layout_job(job))
}

/// Draw `tex` into `r` cropped to fill it, with rounded corners.
fn cover_image(p: &egui::Painter, tex: &TextureHandle, r: Rect, radius: f32) {
    let ts = tex.size_vec2();
    let (ta, ra) = (ts.x / ts.y.max(1.0), r.width() / r.height().max(1.0));
    let uv = if ta > ra {
        let w = ra / ta;
        Rect::from_min_max(pos2(0.5 - w / 2.0, 0.0), pos2(0.5 + w / 2.0, 1.0))
    } else {
        let h = ta / ra;
        Rect::from_min_max(pos2(0.0, 0.5 - h / 2.0), pos2(1.0, 0.5 + h / 2.0))
    };
    p.add(egui::epaint::RectShape::filled(r, radius, Color32::WHITE).with_texture(tex.id(), uv));
}

impl App {
    pub(super) fn panel_open(&self) -> bool {
        self.panel.is_some()
    }

    pub(super) fn toggle_panel(&mut self, now: f64) {
        if self.panel.is_some() {
            self.close_panel(true);
        } else if now - self.panel_closed_at > 0.3 {
            // (A click on the shelf button first takes focus from the panel,
            // which closes it; that same click must not open it again.)
            self.open_panel(now);
        }
    }

    pub(super) fn open_panel(&mut self, now: f64) {
        if self.s.hide_clipboard || self.hwnd.is_null() {
            return;
        }
        if !self.shelf_visible {
            self.set_shelf_visible(true);
        }
        if self.search_open {
            self.close_search();
        }
        self.menu = None;
        self.preview = None;
        self.hover_card = None;
        let fg = winsys::foreground();
        let prev_fg = if fg == self.hwnd { Hwnd(0) } else { fg };
        self.panel = Some(Panel {
            win: PopupWin::new("panel", now, true),
            tab: Tab::All,
            search: String::new(),
            focus_search: true,
            scroll: 0.0,
            clear_armed: None,
            prev_fg,
            was_focused: false,
        });
    }

    /// `restore`: hand focus back to the window that had it before.
    pub(super) fn close_panel(&mut self, restore: bool) {
        let Some(p) = self.panel.take() else { return };
        self.panel_closed_at = self.last_frame;
        let ours = winsys::foreground() == p.win.hwnd();
        if !p.win.hwnd().is_null() {
            winsys::show_window(p.win.hwnd(), false);
        }
        if restore && ours && !p.prev_fg.is_null() {
            winsys::force_foreground(p.prev_fg);
        }
    }

    /// Screen rect (px) of the open panel, if it has been placed.
    pub(super) fn panel_rect(&self) -> Option<IRect> {
        self.panel.as_ref().and_then(|p| p.win.rect())
    }

    pub(super) fn show_panel(&mut self, ctx: &egui::Context, now: f64) {
        let Some(mut pn) = self.panel.take() else { return };
        let dpi = winsys::dpi_of_window(self.hwnd);
        let cx = (self.shelf_px.l + self.shelf_px.r) / 2;
        let (mon, _) = winsys::monitor_of_point(cx, self.shelf_px.t);
        let m16 = (16.0 * dpi) as i32;
        let w = PANEL_W.min(((mon.r - mon.l - 2 * m16) as f32 / dpi).max(320.0));
        let (wp, hp) = ((w * dpi).round() as i32, (PANEL_H * dpi).round() as i32);
        let x = (cx - wp / 2).clamp(mon.l + m16, (mon.r - wp - m16).max(mon.l));
        let y = self.popup_y(hp);
        let rect = IRect { l: x, t: y, r: x + wp, b: y + hp };

        let pal = self.pal.clone();
        let opened = pn.win.opened_at;
        let tnow = winsys::now_ticks();
        let shown: Vec<usize> = self.cards.iter().enumerate().filter(|(_, c)| c.removing.is_none() && pn.tab.takes(c) && c.matches(&pn.search)).map(|(i, _)| i).collect();
        let mut act: Vec<PanelAct> = Vec::new();

        pn.win.show(ctx, rect, dpi, true, |ui| {
            let ctx = ui.ctx().clone();
            let t = ease_out(((now - opened) / 0.14) as f32);
            ui.set_opacity(t);
            let full = ui.max_rect();
            let ink = pal.text;
            let sub = pal.muted;
            let face = |a: f32| theme::alpha(ink, a);
            // Opaque: a popup gets no DWM blur, so any alpha shows windows through.
            let bg = if pal.dark { theme::rgb(0x1F, 0x1F, 0x24) } else { theme::rgb(0xF8, 0xF8, 0xFA) };
            ui.painter().rect(full, PANEL_R, bg, Stroke::new(1.0, pal.card_border), StrokeKind::Inside);

            // ── head: tabs on the left; search and bin on the right ──
            let head = Rect::from_min_size(full.min + vec2(PAD, 16.0), vec2(full.width() - 2.0 * PAD, HEAD_H));
            let mut x = head.left();
            for (label, tab) in TABS {
                let tw = text_w(&ctx, label, fid(12.5, "semibold")) + 26.0;
                let r = Rect::from_min_size(pos2(x, head.top()), vec2(tw, HEAD_H));
                let resp = ui.interact(r, Id::new(("ptab", label)), Sense::click());
                let on = pn.tab == tab;
                let hov = ctx.animate_bool_with_time(Id::new(("ptab-h", label)), resp.hovered(), 0.1);
                ui.painter().rect_filled(r, HEAD_H / 2.0, face(if on { 0.13 } else { 0.06 * hov }));
                ui.painter().text(r.center(), Align2::CENTER_CENTER, label, fid(12.5, "semibold"), if on { ink } else { sub });
                if resp.clicked() {
                    act.push(PanelAct::Tab(tab));
                }
                x += tw + 4.0;
            }
            let armed = pn.clear_armed.map(|t0| now - t0 <= CLEAR_CONFIRM).unwrap_or(false);
            let bin = if armed {
                let bw = text_w(&ctx, "Clear unpinned?", fid(12.0, "semibold")) + 26.0;
                Rect::from_min_size(pos2(head.right() - bw, head.top()), vec2(bw, HEAD_H))
            } else {
                Rect::from_min_size(pos2(head.right() - HEAD_H, head.top()), vec2(HEAD_H, HEAD_H))
            };
            let resp = ui.interact(bin, Id::new("pbin"), Sense::click());
            if armed {
                ui.painter().rect_filled(bin, HEAD_H / 2.0, theme::alpha(theme::DANGER, 0.2));
                ui.painter().text(bin.center(), Align2::CENTER_CENTER, "Clear unpinned?", fid(12.0, "semibold"), theme::DANGER);
            } else {
                let hov = ctx.animate_bool_with_time(Id::new("pbin-h"), resp.hovered(), 0.1);
                ui.painter().rect_filled(bin, HEAD_H / 2.0, face(0.08 * hov));
                ui.painter().text(bin.center(), Align2::CENTER_CENTER, G_DELETE.to_string(), fid(14.0, "icons"), sub);
            }
            if resp.clicked() {
                act.push(PanelAct::Clear(armed));
            }
            let sr = Rect::from_min_size(pos2(bin.left() - 8.0 - SEARCH_W, head.top()), vec2(SEARCH_W, HEAD_H));
            let sid = Id::new(("psearch", opened.to_bits()));
            let focused = ctx.memory(|m| m.has_focus(sid));
            ui.painter().rect(sr, HEAD_H / 2.0, face(if focused { 0.12 } else { 0.07 }), Stroke::new(1.0, if focused { pal.accent } else { Color32::TRANSPARENT }), StrokeKind::Inside);
            ui.painter().text(pos2(sr.left() + 16.0, sr.center().y), Align2::CENTER_CENTER, G_SEARCH.to_string(), fid(12.0, "icons"), sub);
            let te = ui.put(
                Rect::from_min_max(pos2(sr.left() + 30.0, sr.top() + 2.0), pos2(sr.right() - 12.0, sr.bottom() - 2.0)),
                egui::TextEdit::singleline(&mut pn.search)
                    .id(sid)
                    .frame(egui::Frame::NONE)
                    .font(fid(12.5, ""))
                    .text_color(ink)
                    .hint_text(egui::RichText::new("Search").color(sub))
                    .vertical_align(egui::Align::Center),
            );
            if pn.focus_search {
                te.request_focus();
                pn.focus_search = false;
            }
            if te.changed() {
                act.push(PanelAct::Scroll(f32::NEG_INFINITY));
            }

            // ── strip of cards ──
            let strip = Rect::from_min_max(pos2(full.left() + PAD, head.bottom() + 14.0), pos2(full.right() - PAD, full.bottom() - PAD));
            if shown.is_empty() {
                let mid = strip.center().y;
                ui.painter().text(pos2(strip.center().x, mid - 30.0), Align2::CENTER_CENTER, G_EMPTY.to_string(), fid(26.0, "icons"), sub);
                let (title, line) = if pn.search.trim().is_empty() && pn.tab == Tab::All {
                    ("Nothing copied yet", "Copy text, links, pictures or files and they show up here")
                } else {
                    ("No matches", "Try another word, or another tab")
                };
                ui.painter().text(pos2(strip.center().x, mid + 4.0), Align2::CENTER_CENTER, title, fid(14.5, "bold"), ink);
                ui.painter().text(pos2(strip.center().x, mid + 26.0), Align2::CENTER_CENTER, line, fid(12.5, ""), sub);
                return;
            }
            if ui.rect_contains_pointer(strip) {
                let d = ui.input(|i| i.smooth_scroll_delta);
                let d = if d.x.abs() > d.y.abs() { d.x } else { d.y };
                if d != 0.0 {
                    act.push(PanelAct::Scroll(pn.scroll - d));
                }
            }
            let scroll = clamp_scroll(pn.scroll, shown.len(), strip.width());
            let p = ui.painter().with_clip_rect(strip);
            for (n, &i) in shown.iter().enumerate() {
                let x = strip.left() + n as f32 * (CARD_W + CARD_GAP) - scroll;
                if x + CARD_W < strip.left() || x > strip.right() {
                    continue;
                }
                let c = &self.cards[i];
                let id = c.it.id;
                let r = Rect::from_min_size(pos2(x, strip.top()), vec2(CARD_W, strip.height()));
                let hit = r.intersect(strip);
                let resp = ui.interact(hit, Id::new(("pcard", id)), Sense::click_and_drag());
                let hov = ctx.animate_bool_with_time(Id::new(("pcard-h", id)), resp.hovered(), 0.1);
                let border = if c.selected { Stroke::new(1.5, pal.accent) } else { Stroke::NONE };
                p.rect(r, CARD_R, face(0.07 + 0.05 * hov), border, StrokeKind::Inside);
                let body = Rect::from_min_max(r.min + vec2(12.0, 12.0), pos2(r.right() - 12.0, r.bottom() - FOOT_H - 6.0));
                self.paint_panel_card(&ctx, &p, c, r, body);

                // footer: kind + age (or a flash), then pin and delete
                let foot = Rect::from_min_max(pos2(r.left() + 12.0, r.bottom() - FOOT_H), pos2(r.right() - 8.0, r.bottom() - 4.0));
                let fy = foot.center().y;
                p.text(pos2(foot.left() + 6.0, fy), Align2::CENTER_CENTER, kind_glyph(c.kind).to_string(), fid(11.0, "icons"), sub);
                let (label, col) = match &c.flash {
                    Some((f, _)) => (f.clone(), pal.accent),
                    None => (relative_time(tnow, c.it.date_added), sub),
                };
                let lg = elide(&ctx, &label, fid(11.5, "semibold"), col, foot.width() - 70.0);
                p.galley(pos2(foot.left() + 18.0, fy - lg.size().y / 2.0), lg, col);
                let del = Rect::from_center_size(pos2(foot.right() - 12.0, fy), vec2(24.0, 24.0));
                let pin = Rect::from_center_size(pos2(del.center().x - 26.0, fy), vec2(24.0, 24.0));
                for (r2, glyph, col, key, a) in [
                    (del, G_DELETE, sub, "pdel", PanelAct::Delete(id)),
                    (pin, if c.it.is_pinned { G_PINNED } else { G_PIN }, if c.it.is_pinned { pal.accent } else { sub }, "ppin", PanelAct::Pin(id)),
                ] {
                    let b = ui.interact(r2.intersect(strip), Id::new((key, id)), Sense::click());
                    let bh = ctx.animate_bool_with_time(Id::new((key, "h", id)), b.hovered(), 0.1);
                    p.rect_filled(r2, 7.0, face(0.1 * bh));
                    p.text(r2.center(), Align2::CENTER_CENTER, glyph.to_string(), fid(12.0, "icons"), col);
                    if b.clicked() {
                        act.push(a);
                    }
                }
                if c.it.is_snippet {
                    p.text(pos2(pin.center().x - 24.0, fy), Align2::CENTER_CENTER, G_STAR.to_string(), fid(12.0, "icons"), pal.accent);
                }

                if resp.drag_started() {
                    act.push(PanelAct::Drag(id));
                } else if resp.secondary_clicked() {
                    act.push(PanelAct::Menu(id, resp.interact_pointer_pos().map(|q| q.x).unwrap_or(r.center().x)));
                } else if resp.clicked() {
                    let m = ui.input(|i| i.modifiers);
                    act.push(PanelAct::Click(id, m.shift, m.ctrl));
                }
            }
            if ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                if let Some(&i) = shown.first() {
                    act.push(PanelAct::Click(self.cards[i].it.id, false, false));
                }
            }
        });

        let focused = ctx.input_for(pn.win.id, |i| i.focused);
        let esc = ctx.input_for(pn.win.id, |i| i.key_pressed(egui::Key::Escape));
        if focused {
            pn.was_focused = true;
        }
        let lost = pn.was_focused && !focused && self.menu.is_none();
        let strip_w = (wp as f32 / dpi) - 2.0 * PAD;
        pn.scroll = clamp_scroll(pn.scroll, shown.len(), strip_w);
        self.panel = Some(pn);
        if esc {
            if self.panel.as_ref().map(|p| !p.search.is_empty()).unwrap_or(false) {
                if let Some(p) = &mut self.panel {
                    p.search.clear();
                }
            } else {
                self.close_panel(true);
                return;
            }
        } else if lost {
            self.close_panel(false);
            return;
        }
        for a in act {
            self.run_panel_act(ctx, a, now, strip_w, x as f32 / dpi);
        }
    }

    fn paint_panel_card(&self, ctx: &egui::Context, p: &egui::Painter, c: &Card, r: Rect, body: Rect) {
        let pal = &self.pal;
        let (ink, sub) = (pal.text, pal.muted);
        match c.kind {
            Kind::Image => {
                let pic = Rect::from_min_max(r.min + vec2(5.0, 5.0), pos2(r.right() - 5.0, r.bottom() - FOOT_H - 2.0));
                match self.thumbs.get(&c.it.id) {
                    Some(tex) => cover_image(p, tex, pic, CARD_R - 4.0),
                    None => {
                        p.text(pic.center(), Align2::CENTER_CENTER, G_IMAGE.to_string(), fid(24.0, "icons"), sub);
                    }
                }
            }
            Kind::Text => {
                let rows = ((body.height() / 17.0).floor() as usize).max(1);
                let g = wrapped(ctx, c.it.text_content.replace('\0', "").trim(), fid(12.5, ""), ink, body.width(), rows);
                p.galley(body.min, g, ink);
            }
            Kind::Url => {
                let icon = Rect::from_min_size(body.min, vec2(20.0, 20.0));
                match self.favicons.get(&c.host).and_then(|f| f.as_ref()) {
                    Some(tex) => {
                        p.image(tex.id(), icon.shrink(1.0), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                    }
                    None => {
                        p.text(icon.center(), Align2::CENTER_CENTER, G_LINK.to_string(), fid(15.0, "icons"), pal.accent);
                    }
                }
                let host = elide(ctx, &c.host, fid(14.0, "bold"), ink, body.width());
                p.galley(pos2(body.left(), body.top() + 28.0), host, ink);
                let top = body.top() + 52.0;
                let rows = (((body.bottom() - top) / 16.0).floor() as usize).max(1);
                let g = wrapped(ctx, c.it.text_content.trim(), fid(11.5, ""), pal.accent, body.width(), rows);
                p.galley(pos2(body.left(), top), g, pal.accent);
            }
            Kind::Color => {
                let col = theme::hex_color(&c.it.text_content).unwrap_or(Color32::GRAY);
                let sw = Rect::from_min_size(body.min, vec2(body.width(), (body.height() - 30.0).max(30.0)));
                p.rect(sw, 10.0, col, Stroke::new(1.0, pal.card_border), StrokeKind::Inside);
                p.text(pos2(body.left(), sw.bottom() + 16.0), Align2::LEFT_CENTER, c.it.text_content.trim().to_uppercase(), fid(14.0, "bold"), ink);
            }
            Kind::File => {
                let (glyph, col) = file_tile(&c.ext);
                let tile = Rect::from_min_size(body.min, vec2(46.0, 46.0));
                p.rect_filled(tile, 12.0, col);
                p.text(tile.center(), Align2::CENTER_CENTER, glyph.to_string(), fid(22.0, "icons"), Color32::WHITE);
                let missing = !std::path::Path::new(&c.it.file_path).exists();
                let top = tile.bottom() + 12.0;
                let rows = (((body.bottom() - top - 18.0) / 17.0).floor() as usize).clamp(1, 3);
                let g = wrapped(ctx, &c.title, fid(12.5, "semibold"), ink, body.width(), rows);
                let gh = g.size().y;
                p.galley(pos2(body.left(), top), g, ink);
                let note = if missing { "File is gone".to_string() } else { format!("{} file", if c.ext.is_empty() { "A" } else { &c.ext }) };
                p.text(pos2(body.left(), top + gh + 10.0), Align2::LEFT_CENTER, note, fid(11.5, ""), if missing { theme::DANGER } else { sub });
            }
        }
    }

    fn run_panel_act(&mut self, ctx: &egui::Context, a: PanelAct, now: f64, strip_w: f32, panel_x: f32) {
        match a {
            PanelAct::Tab(t) => {
                if let Some(p) = &mut self.panel {
                    p.tab = t;
                    p.scroll = 0.0;
                }
            }
            PanelAct::Scroll(to) => {
                if let Some(p) = &mut self.panel {
                    p.scroll = if to.is_finite() { to } else { 0.0 };
                }
            }
            PanelAct::Clear(armed) => {
                if armed {
                    if let Some(p) = &mut self.panel {
                        p.clear_armed = None;
                    }
                    self.run_menu(MenuKind::Gear, MenuId::ClearHistory, now);
                } else if let Some(p) = &mut self.panel {
                    p.clear_armed = Some(now);
                }
            }
            PanelAct::Pin(id) => self.run_clip_action(id, MenuId::Pin, now),
            PanelAct::Delete(id) => self.delete_card(id, now),
            PanelAct::Click(id, shift, ctrl) => {
                if !shift && !ctrl {
                    // The paste goes to the app that had focus before.
                    self.close_panel(true);
                }
                self.click_card(id, shift, ctrl, now);
            }
            PanelAct::Drag(id) => {
                self.close_panel(false);
                self.drag_out = Some(id);
            }
            PanelAct::Menu(id, x) => {
                if let Some(c) = self.card(id) {
                    let rows = self.clip_menu_rows(c);
                    let dpi = winsys::dpi_of_window(self.hwnd);
                    let ax = ((panel_x + x) * dpi).round() as i32;
                    self.open_menu(MenuKind::Clip(id), rows, 230.0, ax, now);
                }
            }
        }
        let _ = (ctx, strip_w);
    }
}

pub(super) enum PanelAct {
    Tab(Tab),
    Scroll(f32),
    Clear(bool),
    Pin(i64),
    Delete(i64),
    Click(i64, bool, bool),
    Drag(i64),
    Menu(i64, f32),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_times_read_naturally() {
        let s = winsys::TICKS_PER_SEC;
        let now = 1_000_000 * s;
        assert_eq!(relative_time(now, now - 5 * s), "now");
        assert_eq!(relative_time(now, now - 3 * 60 * s), "3m");
        assert_eq!(relative_time(now, now - 5 * 3600 * s), "5h");
        assert_eq!(relative_time(now, now - 3 * 86_400 * s), "3d");
        assert_eq!(relative_time(now, now + s), "now", "clock skew");
    }

    #[test]
    fn scroll_stays_within_the_strip() {
        let content = 5.0 * (CARD_W + CARD_GAP) - CARD_GAP;
        assert_eq!(clamp_scroll(-50.0, 5, 300.0), 0.0);
        assert_eq!(clamp_scroll(10_000.0, 5, 300.0), content - 300.0);
        assert_eq!(clamp_scroll(100.0, 1, 300.0), 0.0, "fits: no scroll");
    }

    #[test]
    fn file_tiles_by_type() {
        assert_eq!(file_tile("PDF").1, theme::rgb(0xD2, 0x3B, 0x3B));
        assert_eq!(file_tile("XLSX").0, G_SHEET);
        assert_eq!(file_tile("RS").0, G_CODE);
        assert_eq!(file_tile("WHATEVER").0, G_FILE);
    }
}
