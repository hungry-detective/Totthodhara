//! Files or text dragged onto the shelf bar become a new card, as in
//! Totthodhara 2. The files stay where they are: only their paths are kept.

use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::Foundation::{HGLOBAL, HWND, POINTL};
use windows::Win32::System::Com::{DVASPECT_CONTENT, FORMATETC, IDataObject, TYMED_HGLOBAL};
use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::System::Ole::{CF_UNICODETEXT, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_NONE, IDropTarget, IDropTarget_Impl, RegisterDragDrop, ReleaseStgMedium};
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::core::{Ref, Result, implement};

use crate::clipboard::dragout;
use crate::events::{AppEvent, EventSender, ZoneNews};
use crate::log;
use crate::taskbar::drop::dropped_files;

#[implement(IDropTarget)]
struct Target {
    tx: EventSender,
    good: AtomicBool,
    /// The drop zone's, not the bar's.
    zone: bool,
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
        let good = !dragout::running() && data.as_ref().is_some_and(|d| !dropped_files(d).is_empty() || dropped_text(d).is_some());
        self.good.store(good, Ordering::Relaxed);
        self.set(effect);
        if good {
            self.tx.send(AppEvent::DropZone(if self.zone { ZoneNews::Over(true) } else { ZoneNews::Touched }));
        }
        Ok(())
    }

    fn DragOver(&self, _keys: MODIFIERKEYS_FLAGS, _pt: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        self.set(effect);
        Ok(())
    }

    fn DragLeave(&self) -> Result<()> {
        if self.zone {
            self.tx.send(AppEvent::DropZone(ZoneNews::Over(false)));
        }
        Ok(())
    }

    fn Drop(&self, data: Ref<IDataObject>, _keys: MODIFIERKEYS_FLAGS, _pt: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        self.set(effect);
        if !self.good.load(Ordering::Relaxed) {
            return Ok(());
        }
        let Some(d) = data.as_ref() else { return Ok(()) };
        let files = dropped_files(d);
        let text = if files.is_empty() { dropped_text(d) } else { None };
        self.tx.send(AppEvent::ShelfBarDrop(files, text));
        if self.zone {
            self.tx.send(AppEvent::DropZone(ZoneNews::Dropped));
        }
        Ok(())
    }
}

/// Lets the bar's window take drops.
pub fn accept(hwnd: HWND, tx: EventSender) {
    register(hwnd, tx, false);
}

/// Lets the drop zone's window take drops.
pub fn accept_zone(hwnd: HWND, tx: EventSender) {
    register(hwnd, tx, true);
}

fn register(hwnd: HWND, tx: EventSender, zone: bool) {
    let target: IDropTarget = Target { tx, good: AtomicBool::new(false), zone }.into();
    if let Err(e) = unsafe { RegisterDragDrop(hwnd, &target) } {
        log::debug(&format!("shelf: no drops: {e}"));
    }
}
