//! What a preview shows of a file, loaded away from the UI.

use std::fs::{File, Metadata};
use std::io::Read;
use std::os::windows::fs::MetadataExt;
use std::path::Path;

use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS, FILE_ATTRIBUTE_RECALL_ON_OPEN};

use super::packed;
use super::pages::{Sheets, Source};
use crate::calendar::dates::Day;
use crate::config::PreviewCfg;
use crate::log;
use crate::render::picture;
use crate::search::split_path;
use crate::taskbar::icons::{icon_pixels, thumbnail_pixels};
use crate::i18n::{tr, trf};

/// The longest side a picture is kept at (px), and an icon's.
const PICTURE_PX: u32 = 2048;
/// The same once it is enlarged beyond that: enough for a close look, and
/// still tens of megabytes, not hundreds.
pub const SHARP_PX: u32 = 4096;
const SHARP_SVG_PX: u32 = 3000;
const THUMB_PX: i32 = 1024;
const ICON_PX: i32 = 256;
/// The start of a text is enough for a look.
const TEXT_BYTES: u64 = 256 * 1024;

pub struct Pixels {
    pub size: (u32, u32),
    /// Premultiplied BGRA.
    pub data: Vec<u8>,
}

/// Millions of pixel values help nobody in a log.
impl std::fmt::Debug for Pixels {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Pixels {:?}", self.size)
    }
}

#[derive(Debug)]
pub enum Body {
    Picture(Pixels),
    Text(String),
    /// Pages to scroll through, drawn as they come on view.
    Pages(Sheets),
    /// Plays; before it does, its picture, or its icon.
    Media { video: bool, still: Option<Pixels> },
    /// Nothing to see inside: its icon.
    Icon(Option<Pixels>),
}

#[derive(Debug)]
pub struct Loaded {
    pub path: String,
    pub name: String,
    /// "1920 × 1080  ·  2.4 MB  ·  7 Dec 2026"
    pub facts: String,
    pub body: Body,
}

/// "2.4 MB", counting as Explorer does.
pub fn size_text(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if bytes < 1024 {
        return trf("{} bytes", &[&bytes]);
    }
    let mut v = bytes as f64 / 1024.0;
    let mut unit = 0;
    while v >= 1000.0 && unit + 1 < UNITS.len() {
        v /= 1024.0;
        unit += 1;
    }
    if v < 10.0 { format!("{v:.1} {}", UNITS[unit]) } else { format!("{v:.0} {}", UNITS[unit]) }
}

/// `bytes` as text, or `None` when they are no text. `cut`: there is more
/// in the file.
fn as_text(bytes: &[u8], cut: bool) -> Option<String> {
    let wide = |rest: &[u8], from: fn([u8; 2]) -> u16| Some(String::from_utf16_lossy(&rest.chunks_exact(2).map(|b| from([b[0], b[1]])).collect::<Vec<u16>>()));
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        return wide(rest, u16::from_le_bytes);
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        return wide(rest, u16::from_be_bytes);
    }
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    if bytes.contains(&0) {
        return None;
    }
    match std::str::from_utf8(bytes) {
        Ok(s) => Some(s.to_string()),
        // Cut in the middle of a letter at the very end.
        Err(e) if cut && e.error_len().is_none() => std::str::from_utf8(&bytes[..e.valid_up_to()]).ok().map(String::from),
        // A letter cut off at the very end is broken Unicode, not older text.
        Err(e) if e.error_len().is_none() => None,
        Err(_) => old_text(bytes),
    }
}

/// Text from before Unicode, in this PC's own code page. Nearly all of it
/// must be plain letters: anything else is no text.
fn old_text(bytes: &[u8]) -> Option<String> {
    use windows::Win32::Globalization::{CP_ACP, MULTI_BYTE_TO_WIDE_CHAR_FLAGS, MultiByteToWideChar};
    let odd = |b: &u8| *b < 0x20 && !matches!(*b, b'\t' | b'\r' | b'\n' | 0x0C);
    let high = bytes.iter().filter(|b| **b >= 0x80).count();
    if bytes.iter().any(odd) || high * 4 > bytes.len() {
        return None;
    }
    let mut out = vec![0u16; bytes.len() * 2];
    let n = unsafe { MultiByteToWideChar(CP_ACP, MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0), bytes, Some(&mut out)) };
    (n > 0).then(|| String::from_utf16_lossy(&out[..n as usize]))
}

/// The paper a see-through picture can be seen on: white under dark
/// drawings, dark under light ones. A solid picture needs none.
pub fn paper_for(p: &Pixels) -> Option<u32> {
    let (mut clear, mut light, mut weight) = (0usize, 0u64, 0u64);
    for c in p.data.chunks_exact(4) {
        clear += (c[3] < 0xF0) as usize;
        light += (c[0] as u64 * 114 + c[1] as u64 * 587 + c[2] as u64 * 299) / 1000;
        weight += c[3] as u64;
    }
    // Rounded corners alone need no paper.
    if clear * 25 < p.data.len() / 4 {
        return None;
    }
    Some(if light * 100 > weight * 72 { 0x2A } else { 0xFA })
}

fn on_paper(p: &mut Pixels) {
    let paper = paper_for(p);
    lay_on_paper(p, paper);
}

pub fn lay_on_paper(p: &mut Pixels, paper: Option<u32>) {
    let Some(paper) = paper else { return };
    for c in p.data.chunks_exact_mut(4) {
        let left = 255 - c[3] as u32;
        for v in &mut c[..3] {
            *v = (*v as u32 + paper * left / 255).min(255) as u8;
        }
        c[3] = 0xFF;
    }
}

/// Only in the cloud: reading it would download it.
fn elsewhere(attributes: u32) -> bool {
    attributes & (FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS | FILE_ATTRIBUTE_RECALL_ON_OPEN | FILE_ATTRIBUTE_OFFLINE).0 != 0
}

fn ending(path: &str) -> String {
    Path::new(path).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

fn picture_body(path: &str) -> Option<(Body, (u32, u32))> {
    let read = || -> windows::core::Result<_> {
        let wic = picture::factory()?;
        let p = picture::open(&wic, Path::new(path))?;
        let full = picture::size(&p)?;
        let (w, h, data) = picture::pixels(&wic, &p, PICTURE_PX)?;
        let mut px = Pixels { size: (w, h), data };
        on_paper(&mut px);
        Ok((Body::Picture(px), full))
    };
    read().inspect_err(|e| log::debug(&format!("preview: a picture can't be read: {e}"))).ok()
}

/// A GIF as it starts; its first frame may be a part of it only.
fn gif_body(path: &str) -> Option<(Body, (u32, u32))> {
    let read = || -> windows::core::Result<Pixels> {
        let mut g = super::gif::Gif::open(path)?;
        g.step()?;
        Ok(g.pixels())
    };
    let mut px = read().inspect_err(|e| log::debug(&format!("preview: a gif can't be read: {e}"))).ok()?;
    let size = px.size;
    on_paper(&mut px);
    Some((Body::Picture(px), size))
}

/// Whether the picture in `path`, shown at `size`, has more to show when it
/// is enlarged.
pub fn has_more(path: &str, size: (u32, u32)) -> bool {
    match ending(path).as_str() {
        "svg" | "svgz" => true,
        "gif" => false,
        e => picture::ENDINGS.contains(&e) && size.0.max(size.1) >= PICTURE_PX,
    }
}

/// The picture again, for a closer look.
pub fn sharper(path: &str) -> Option<Pixels> {
    let mut px = match ending(path).as_str() {
        "svg" | "svgz" => super::svg::load(path, Some(SHARP_SVG_PX)).ok()?.0,
        _ => {
            let wic = picture::factory().ok()?;
            let (w, h, data) = picture::pixels(&wic, &picture::open(&wic, Path::new(path)).ok()?, SHARP_PX).ok()?;
            Pixels { size: (w, h), data }
        }
    };
    on_paper(&mut px);
    Some(px)
}

pub fn is_gif(path: &str) -> bool {
    ending(path) == "gif"
}

fn svg_body(path: &str) -> Option<(Body, (u32, u32))> {
    let (mut px, own) = super::svg::load(path, None).inspect_err(|e| log::debug(&format!("preview: a drawing can't be read: {e}"))).ok()?;
    on_paper(&mut px);
    Some((Body::Picture(px), own))
}

/// A PDF's pages, and what to say about its length.
fn pdf_body(path: &str, source: &mut Option<Source>) -> Option<(Body, String)> {
    let (pdf, sheets, n) = Source::pdf(path).inspect_err(|e| log::debug(&format!("preview: a pdf can't be read: {e}"))).ok()?;
    *source = Some(pdf);
    Some((Body::Pages(sheets), if n == 1 { tr("1 page").into() } else { trf("{} pages", &[&n]) }))
}

fn web_body(path: &str, online: bool, source: &mut Option<Source>) -> Option<Body> {
    let (web, sheets) = Source::web(path, online).inspect_err(|e| log::debug(&format!("preview: a web page can't be drawn: {e}"))).ok()?;
    *source = Some(web);
    Some(Body::Pages(sheets))
}

/// Whether `path` is drawn as a web page, which takes a moment.
pub fn is_web(path: &str, how: &PreviewCfg) -> bool {
    how.web && super::web::ENDINGS.contains(&ending(path).as_str())
}

/// A video's frame or a song's cover; how it plays is the window's matter.
fn media_body(path: &str, video: bool) -> Body {
    let still = match other_body(path) {
        Body::Picture(p) | Body::Icon(Some(p)) => Some(p),
        _ => None,
    };
    Body::Media { video, still }
}

/// Until a web page is drawn: its icon.
pub fn waiting(path: &str) -> Loaded {
    Loaded { path: path.into(), name: name_of(path), facts: tr("Drawing the page…").into(), body: icon_body(path) }
}

fn name_of(path: &str) -> String {
    Some(split_path(path.trim_end_matches('\\')).0).filter(|n| !n.is_empty()).unwrap_or(path).to_string()
}

fn text_body(path: &str, len: u64) -> Option<Body> {
    let mut bytes = Vec::new();
    File::open(path).ok()?.take(TEXT_BYTES).read_to_end(&mut bytes).ok()?;
    if bytes.is_empty() {
        return None;
    }
    as_text(&bytes, len > TEXT_BYTES).map(Body::Text)
}

fn other_body(path: &str) -> Body {
    if let Ok((w, h, data)) = thumbnail_pixels(path, THUMB_PX) {
        return Body::Picture(Pixels { size: (w, h), data });
    }
    icon_body(path)
}

fn icon_body(path: &str) -> Body {
    let icon = icon_pixels(path, ICON_PX).map(|(w, h, data)| Pixels { size: (w, h), data });
    Body::Icon(icon.ok())
}

/// The day a file was last changed, in the user's language.
fn changed(m: &Metadata) -> Option<String> {
    Day::of_file_time(m.last_write_time()).map(|d| d.text("d MMM yyyy"))
}

fn folder_fact(path: &str) -> String {
    match std::fs::read_dir(path).map(|d| d.take(10_000).count()) {
        Ok(1) => tr("Folder with 1 item").into(),
        Ok(10_000) => tr("Folder with 10,000 items or more").into(),
        Ok(n) => trf("Folder with {} items", &[&n]),
        Err(_) => tr("Folder").into(),
    }
}

/// Reads what there is to show of `path`. Pages to scroll through leave
/// where they come from in `source`.
pub fn load(path: &str, how: &PreviewCfg, source: &mut Option<Source>) -> Loaded {
    let name = name_of(path);
    let Ok(m) = std::fs::metadata(path) else {
        return Loaded { path: path.into(), name, facts: tr("Can't be read").into(), body: other_body(path) };
    };
    let mut facts = Vec::new();
    let body = if m.is_dir() {
        facts.push(folder_fact(path));
        other_body(path)
    } else if elsewhere(m.file_attributes()) {
        facts.push(size_text(m.len()));
        facts.push(tr("not on this PC yet").into());
        // Asking for its thumbnail could download it.
        icon_body(path)
    } else {
        let kind = ending(path);
        let kind = kind.as_str();
        let seen = match kind {
            "svg" | "svgz" => svg_body(path),
            "gif" => gif_body(path).or_else(|| picture_body(path)),
            k if picture::ENDINGS.contains(&k) => picture_body(path),
            _ => None,
        };
        let body = match seen {
            Some((b, (w, h))) => {
                facts.push(format!("{w} × {h}"));
                Some(b)
            }
            None if kind == "pdf" => pdf_body(path, source).map(|(b, pages)| {
                facts.push(pages);
                b
            }),
            None if super::player::VIDEOS.contains(&kind) => Some(media_body(path, true)),
            None if super::player::SOUNDS.contains(&kind) => Some(media_body(path, false)),
            None if packed::PAPERS.contains(&kind) => packed::words(path, kind).map(Body::Text),
            None if packed::ZIPS.contains(&kind) => packed::list(path).map(|(text, n)| {
                facts.push(if n == 1 { tr("1 file").into() } else { trf("{} files", &[&n]) });
                Body::Text(text)
            }),
            // Its words when no browser can draw it.
            None if is_web(path, how) => web_body(path, how.online, source).or_else(|| text_body(path, m.len())),
            None => text_body(path, m.len()),
        };
        facts.push(size_text(m.len()));
        body.unwrap_or_else(|| other_body(path))
    };
    facts.extend(changed(&m));
    Loaded { path: path.into(), name, facts: facts.join("  ·  "), body }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_read_as_in_explorer() {
        assert_eq!(size_text(512), "512 bytes");
        assert_eq!(size_text(2_516_582), "2.4 MB");
        assert_eq!(size_text(50 * 1024 * 1024), "50 MB");
        assert_eq!(size_text(1_000 * 1024), "1.0 MB");
    }

    #[test]
    fn text_is_told_from_everything_else() {
        assert_eq!(as_text("héllo".as_bytes(), false).as_deref(), Some("héllo"));
        assert_eq!(as_text(b"\xEF\xBB\xBFhi", false).as_deref(), Some("hi"));
        assert_eq!(as_text(b"\xFF\xFEh\0i\0", false).as_deref(), Some("hi"));
        assert_eq!(as_text(b"PK\x03\x04\0\0", false), None);
        assert_eq!(as_text(b"\x89\xFF\xFE", false), None);
    }

    #[test]
    fn text_from_before_unicode_reads_too() {
        let t = as_text(b"caf\xE9 and more plain words", false).expect("text");
        assert!(t.starts_with("caf") && t.ends_with(" and more plain words"));
        assert_eq!(as_text(b"\xFE\xFF\0h\0i", false).as_deref(), Some("hi"));
    }

    #[test]
    fn only_pictures_that_were_shrunk_and_drawings_get_sharper() {
        assert!(has_more(r"C:\a\Photo.JPG", (2048, 1536)) && has_more("x.svg", (640, 640)));
        assert!(!has_more("small.png", (800, 600)) && !has_more("a.gif", (2100, 10)) && !has_more("a.docx", (2048, 10)));
    }

    #[test]
    fn see_through_pictures_get_paper_they_show_on() {
        let on = |ink: [u8; 4]| {
            let mut p = Pixels { size: (2, 1), data: [ink, [0; 4]].concat() };
            on_paper(&mut p);
            p.data
        };
        assert_eq!(on([0, 0, 0, 255]), [0, 0, 0, 255, 0xFA, 0xFA, 0xFA, 255], "black ink, white paper");
        assert_eq!(on([255, 255, 255, 255])[4..], [0x2A, 0x2A, 0x2A, 255], "white ink, dark paper");
        let mut solid = Pixels { size: (1, 1), data: vec![9, 9, 9, 255] };
        on_paper(&mut solid);
        assert_eq!(solid.data, [9, 9, 9, 255]);
    }

    #[test]
    fn a_text_cut_inside_a_letter_is_still_text() {
        let b = "abcé".as_bytes();
        assert_eq!(as_text(&b[..4], true).as_deref(), Some("abc"));
        assert_eq!(as_text(&b[..4], false), None);
    }

    #[test]
    fn files_only_in_the_cloud_are_not_read() {
        assert!(elsewhere(FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS.0 | 0x20));
        assert!(!elsewhere(0x20));
    }

    #[test]
    fn a_text_file_and_its_folder_load() {
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
        }
        let dir = std::env::temp_dir().join(format!("np-preview-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("note.txt");
        std::fs::write(&file, "one\ntwo").unwrap();
        let l = load(&file.to_string_lossy(), &PreviewCfg::default(), &mut None);
        assert_eq!(l.name, "note.txt");
        assert!(l.facts.starts_with("7 bytes  ·  "), "{}", l.facts);
        assert!(matches!(&l.body, Body::Text(t) if t == "one\ntwo"));
        assert!(load(&dir.to_string_lossy(), &PreviewCfg::default(), &mut None).facts.starts_with("Folder with 1 item"));
        let _ = std::fs::remove_file(&file);
        let _ = std::fs::remove_dir(&dir);
    }
}
