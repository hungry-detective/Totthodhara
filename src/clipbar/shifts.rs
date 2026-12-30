//! Shift pressed twice, alone and quickly, opens the clipboard window, or
//! puts it away again. A low-level keyboard hook on a thread of its own
//! watches only for that; nothing typed is kept.

use std::sync::Mutex;

use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::UI::WindowsAndMessaging::{CallNextHookEx, HC_ACTION, KBDLLHOOKSTRUCT, LLKHF_UP};

use crate::events::{AppEvent, EventSender};
use crate::mouse::logic::Taps;
use crate::window::keyhook::KeyHook;

static TAPS: Mutex<Option<Taps>> = Mutex::new(None);
static TX: Mutex<Option<EventSender>> = Mutex::new(None);

/// The hook; dropping it ends it.
pub struct Shifts {
    _hook: KeyHook,
}

impl Shifts {
    pub fn start(tx: EventSender) -> Result<Shifts, String> {
        if let Ok(mut t) = TX.lock() {
            *t = Some(tx);
        }
        Ok(Shifts { _hook: KeyHook::start("clip-shifts", hook_proc)? })
    }
}

/// Whether Shift is held, for choosing several copies. Holding it for that
/// is then no tap of Shift.
pub fn held_to_choose() -> bool {
    let held = unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState(0x10) } < 0;
    if held && let Ok(mut t) = TAPS.lock() {
        t.get_or_insert_with(Taps::default).spoil();
    }
    held
}

/// Left Shift, right Shift, or Shift as Windows names it.
pub fn is_shift(vk: u32) -> bool {
    matches!(vk, 0x10 | 0xA0 | 0xA1)
}

unsafe extern "system" fn hook_proc(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        // SAFETY: Windows passes a KBDLLHOOKSTRUCT with HC_ACTION.
        let k = unsafe { &*(lp.0 as *const KBDLLHOOKSTRUCT) };
        let down = k.flags.0 & LLKHF_UP.0 == 0;
        let now = unsafe { GetTickCount64() };
        let twice = TAPS.lock().ok().is_some_and(|mut t| t.get_or_insert_with(Taps::default).key(is_shift(k.vkCode), down, now));
        if twice && let Ok(tx) = TX.lock() && let Some(tx) = tx.as_ref() {
            tx.send(AppEvent::ToggleClipWindow);
        }
    }
    unsafe { CallNextHookEx(None, code, wp, lp) }
}
