//! Files or text dragged onto the shelf bar become a new card, as in
//! Totthodhara 2. The files stay where they are: only their paths are kept.
//! A picture from a browser has no file: it is saved in `data\dropped`,
//! as Explorer would save it, and that path is kept.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::Foundation::{HGLOBAL, HWND, POINTL};
use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_DIRECTORY;
use windows::Win32::System::Com::{DVASPECT_CONTENT, FORMATETC, IDataObject, IStream, STREAM_SEEK_SET, TYMED_HGLOBAL, TYMED_ISTREAM};
use windows::Win32::System::DataExchange::RegisterClipboardFormatW;
use windows::Win32::UI::Shell::{FD_FILESIZE, FILEDESCRIPTORW, FILEGROUPDESCRIPTORW};
use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::System::Ole::{CF_UNICODETEXT, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_NONE, IDropTarget, IDropTarget_Impl, RegisterDragDrop, ReleaseStgMedium};
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::core::{PCWSTR, Ref, Result, implement, w};

use crate::clipboard::dragout;
use crate::events::{AppEvent, EventSender, ZoneNews};
use crate::log;
use crate::taskbar::drop::dropped_files;

#[implement(IDropTarget)]
struct Target {
    tx: EventSender,
    good: AtomicBool,
    kind: Kind,
}

/// Whose drops these are.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Bar,
    Zone,
    Shelf,
}

fn text_format() -> FORMATETC {
    FORMATETC { cfFormat: CF_UNICODETEXT.0, ptd: std::ptr::null_mut(), dwAspect: DVASPECT_CONTENT.0, lindex: -1, tymed: TYMED_HGLOBAL.0 as u32 }
}

/// The dragged text, if any.
fn dropped_text(data: &IDataObject) -> Option<String> {
    unsafe {
        let mut m = data.GetData(&text_format()).ok()?;
        let h = HGLOBAL(m.u.hGlobal.0);
        let p = GlobalLock(h) as *const u16;
        let text = (!p.is_null()).then(|| {
            let max = GlobalSize(h) / 2;
            let s = std::slice::from_raw_parts(p, max);
            let end = s.iter().position(|&c| c == 0).unwrap_or(max);
            String::from_utf16_lossy(&s[..end])
        });
        let _ = GlobalUnlock(h);
        ReleaseStgMedium(&mut m);
        text.filter(|t| !t.trim().is_empty())
    }
}

fn named_format(name: PCWSTR, index: i32, tymed: u32) -> FORMATETC {
    let cf = unsafe { RegisterClipboardFormatW(name) } as u16;
    FORMATETC { cfFormat: cf, ptd: std::ptr::null_mut(), dwAspect: DVASPECT_CONTENT.0, lindex: index, tymed }
}

fn descriptor_format() -> FORMATETC {
    named_format(w!("FileGroupDescriptorW"), -1, TYMED_HGLOBAL.0 as u32)
}

/// The most saved from one drop, and the largest (bytes).
const MOST_VIRTUAL: usize = 20;
const MOST_BYTES: usize = 64 << 20;
/// How many saved pictures `data\dropped` keeps; the oldest go.
const MOST_KEPT: usize = 200;

/// Files without a path (a browser's picture): their index, name and size.
fn virtual_files(data: &IDataObject) -> Vec<(i32, String, Option<u64>)> {
    let mut out = Vec::new();
    unsafe {
        let Ok(mut m) = data.GetData(&descriptor_format()) else { return out };
        let h = HGLOBAL(m.u.hGlobal.0);
        let p = GlobalLock(h) as *const u8;
        if !p.is_null() {
            let size = GlobalSize(h);
            let n = std::ptr::read_unaligned(p as *const u32) as usize;
            let first = p.add(std::mem::offset_of!(FILEGROUPDESCRIPTORW, fgd)) as *const FILEDESCRIPTORW;
            let room = size.saturating_sub(std::mem::offset_of!(FILEGROUPDESCRIPTORW, fgd)) / size_of::<FILEDESCRIPTORW>();
            for i in 0..n.min(room).min(MOST_VIRTUAL) {
                let d = std::ptr::read_unaligned(first.add(i));
                let attrs = d.dwFileAttributes;
                if attrs & FILE_ATTRIBUTE_DIRECTORY.0 != 0 {
                    continue;
                }
                let name = d.cFileName;
                let end = name.iter().position(|&c| c == 0).unwrap_or(name.len());
                let flags = d.dwFlags;
                let bytes = (flags & FD_FILESIZE.0 as u32 != 0).then(|| ((d.nFileSizeHigh as u64) << 32) | d.nFileSizeLow as u64);
                out.push((i as i32, String::from_utf16_lossy(&name[..end]), bytes));
            }
        }
        let _ = GlobalUnlock(h);
        ReleaseStgMedium(&mut m);
    }
    out
}

/// Only what isn't a link: a dragged link stays a link.
fn worth_saving(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    !n.is_empty() && !n.ends_with(".url") && !n.ends_with(".website")
}

fn read_stream(s: &IStream) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut buf = vec![0u8; 64 << 10];
    unsafe {
        let _ = s.Seek(0, STREAM_SEEK_SET, None);
        loop {
            let mut got = 0u32;
            s.Read(buf.as_mut_ptr().cast(), buf.len() as u32, Some(&mut got)).ok().ok()?;
            if got == 0 {
                break;
            }
            out.extend_from_slice(&buf[..got as usize]);
            if out.len() > MOST_BYTES {
                return None;
            }
        }
    }
    Some(out)
}

/// The bytes of file `index` of the drop.
fn virtual_contents(data: &IDataObject, index: i32, size: Option<u64>) -> Option<Vec<u8>> {
    let f = named_format(w!("FileContents"), index, (TYMED_HGLOBAL.0 | TYMED_ISTREAM.0) as u32);
    unsafe {
        let mut m = data.GetData(&f).ok()?;
        let mut out = if m.tymed == TYMED_ISTREAM.0 as u32 {
            (*m.u.pstm).as_ref().and_then(read_stream)
        } else if m.tymed == TYMED_HGLOBAL.0 as u32 {
            let h = HGLOBAL(m.u.hGlobal.0);
            let p = GlobalLock(h) as *const u8;
            let got = (!p.is_null() && GlobalSize(h) <= MOST_BYTES).then(|| std::slice::from_raw_parts(p, GlobalSize(h)).to_vec());
            let _ = GlobalUnlock(h);
            got
        } else {
            None
        };
        ReleaseStgMedium(&mut m);
        // A block of memory may be larger than the file.
        if let (Some(v), Some(n)) = (out.as_mut(), size) {
            v.truncate(n as usize);
        }
        out.filter(|v| !v.is_empty())
    }
}

/// Pictures dragged from a browser, saved; their paths.
fn dropped_virtual(data: &IDataObject) -> Vec<String> {
    let files: Vec<_> = virtual_files(data).into_iter().filter(|f| worth_saving(&f.1)).collect();
    if files.is_empty() {
        return Vec::new();
    }
    let dir = crate::config::data_dir().join("dropped");
    if std::fs::create_dir_all(&dir).is_err() {
        return Vec::new();
    }
    let saved: Vec<String> = files
        .into_iter()
        .filter_map(|(i, name, size)| {
            let bytes = virtual_contents(data, i, size)?;
            let path = free_path(&dir, &safe_name(&name));
            std::fs::write(&path, bytes).inspect_err(|e| log::debug(&format!("shelf: not saved: {e}"))).ok()?;
            Some(path.to_string_lossy().into_owned())
        })
        .collect();
    trim(&dir, MOST_KEPT);
    saved
}

/// A name Windows takes for a file.
pub fn safe_name(name: &str) -> String {
    let base = name.rsplit(['\\', '/']).next().unwrap_or("");
    let clean: String = base.chars().map(|c| if c.is_control() || "<>:\"|?*".contains(c) { '_' } else { c }).collect();
    let clean = clean.trim_matches([' ', '.']).chars().take(120).collect::<String>();
    if clean.is_empty() { "picture.png".into() } else { clean }
}

/// `name` in `dir`, or "name (2)" and so on when it is taken.
fn free_path(dir: &Path, name: &str) -> PathBuf {
    let first = dir.join(name);
    if !first.exists() {
        return first;
    }
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i..]),
        _ => (name, ""),
    };
    (2..10_000).map(|n| dir.join(format!("{stem} ({n}){ext}"))).find(|p| !p.exists()).unwrap_or(first)
}

/// Keeps the newest `most` files of `dir`.
fn trim(dir: &Path, most: usize) {
    let Ok(list) = std::fs::read_dir(dir) else { return };
    let mut files: Vec<_> = list.flatten().filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path()))).collect();
    if files.len() <= most {
        return;
    }
    files.sort();
    for (_, p) in &files[..files.len() - most] {
        let _ = std::fs::remove_file(p);
    }
}

/// Copy, or a link when that is all the source allows: never a move.
fn taken(allowed: DROPEFFECT) -> DROPEFFECT {
    if allowed.0 & DROPEFFECT_COPY.0 != 0 { DROPEFFECT_COPY } else { DROPEFFECT(allowed.0 & DROPEFFECT_LINK.0) }
}

impl Target_Impl {
    fn set(&self, effect: *mut DROPEFFECT) {
        // SAFETY: OLE passes a valid effect for the call (checked anyway).
        if let Some(e) = unsafe { effect.as_mut() } {
            *e = if self.good.load(Ordering::Relaxed) { taken(*e) } else { DROPEFFECT_NONE };
        }
    }
}

impl IDropTarget_Impl for Target_Impl {
    fn DragEnter(&self, data: Ref<IDataObject>, _keys: MODIFIERKEYS_FLAGS, _pt: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        // A card of our own dragged out starts over the bar: not taken back.
        let good = !dragout::running() && data.as_ref().is_some_and(|d| !dropped_files(d).is_empty() || dropped_text(d).is_some() || unsafe { d.QueryGetData(&descriptor_format()) }.is_ok());
        self.good.store(good, Ordering::Relaxed);
        self.set(effect);
        if good {
            self.tx.send(match self.kind {
                Kind::Bar => AppEvent::DropZone(ZoneNews::BarOver(true)),
                Kind::Zone => AppEvent::DropZone(ZoneNews::Over(true)),
                Kind::Shelf => AppEvent::DropShelfOver(true),
            });
        }
        Ok(())
    }

    fn DragOver(&self, _keys: MODIFIERKEYS_FLAGS, _pt: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        self.set(effect);
        Ok(())
    }

    fn DragLeave(&self) -> Result<()> {
        match self.kind {
            Kind::Zone => self.tx.send(AppEvent::DropZone(ZoneNews::Over(false))),
            Kind::Shelf => self.tx.send(AppEvent::DropShelfOver(false)),
            Kind::Bar => self.tx.send(AppEvent::DropZone(ZoneNews::BarOver(false))),
        }
        Ok(())
    }

    fn Drop(&self, data: Ref<IDataObject>, _keys: MODIFIERKEYS_FLAGS, _pt: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        self.set(effect);
        if !self.good.load(Ordering::Relaxed) {
            return Ok(());
        }
        let Some(d) = data.as_ref() else { return Ok(()) };
        let mut files = dropped_files(d);
        if files.is_empty() {
            files = dropped_virtual(d);
        }
        let text = if files.is_empty() { dropped_text(d) } else { None };
        match self.kind {
            Kind::Shelf => self.tx.send(AppEvent::DropShelfDrop(files, text)),
            Kind::Zone => {
                self.tx.send(AppEvent::ShelfBarDrop(files, text));
                self.tx.send(AppEvent::DropZone(ZoneNews::Dropped));
            }
            Kind::Bar => {
                self.tx.send(AppEvent::ShelfBarDrop(files, text));
                self.tx.send(AppEvent::DropZone(ZoneNews::BarOver(false)));
            }
        }
        Ok(())
    }
}

/// Lets the bar's window take drops.
pub fn accept(hwnd: HWND, tx: EventSender) {
    register(hwnd, tx, Kind::Bar);
}

/// Lets the drop zone's window take drops.
pub fn accept_zone(hwnd: HWND, tx: EventSender) {
    register(hwnd, tx, Kind::Zone);
}

/// Lets the drop shelf take drops.
pub fn accept_shelf(hwnd: HWND, tx: EventSender) {
    register(hwnd, tx, Kind::Shelf);
}

fn register(hwnd: HWND, tx: EventSender, kind: Kind) {
    let target: IDropTarget = Target { tx, good: AtomicBool::new(false), kind }.into();
    if let Err(e) = unsafe { RegisterDragDrop(hwnd, &target) } {
        log::debug(&format!("shelf: no drops: {e}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dropped_pictures_name_is_made_safe() {
        assert_eq!(safe_name("cat photo.jpg"), "cat photo.jpg");
        assert_eq!(safe_name("a:b?c*.png"), "a_b_c_.png");
        assert_eq!(safe_name("..\\..\\evil.png"), "evil.png", "no way out of the folder");
        assert_eq!(safe_name(" . "), "picture.png");
    }

    #[test]
    fn a_dragged_link_stays_a_link() {
        assert!(worth_saving("photo.webp"));
        assert!(!worth_saving("Some page.url"));
    }

    #[test]
    fn a_taken_name_gets_a_number() {
        let dir = std::env::temp_dir().join(format!("np-drop-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.png"), b"x").unwrap();
        assert_eq!(free_path(&dir, "a.png"), dir.join("a (2).png"));
        assert_eq!(free_path(&dir, "b.png"), dir.join("b.png"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
