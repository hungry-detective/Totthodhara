//! Space on a selected file, and Esc while a preview is up. A low-level
//! keyboard hook on its own thread looks at those two keys; every other
//! key only counts as "typing a name" in Explorer. Nothing typed is kept.

use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, AtomicU64, Ordering};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VIRTUAL_KEY, VK_CONTROL, VK_END, VK_ADD, VK_ESCAPE, VK_HOME, VK_LWIN, VK_MENU, VK_NEXT, VK_OEM_MINUS, VK_OEM_PLUS, VK_PRIOR, VK_SUBTRACT, VK_RWIN, VK_SHIFT, VK_SPACE};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GUITHREADINFO, GetClassNameW, GetForegroundWindow, GetGUIThreadInfo, GetWindowThreadProcessId, HC_ACTION, KBDLLHOOKSTRUCT, LLKHF_UP,
    PostMessageW,
};

use super::Signal;
use crate::events::WM_APP_PREVIEW;
use crate::window::keyhook::KeyHook;

/// A space this soon after a letter belongs to the name being typed (ms).
const NAME_MS: u64 = 1200;

static TARGET: AtomicIsize = AtomicIsize::new(0);
static OPEN: AtomicBool = AtomicBool::new(false);
/// It has more than fits: Page Up and Down, Home and End move it.
static SCROLLS: AtomicBool = AtomicBool::new(false);
/// It can be enlarged: + and − do that.
static ZOOMS: AtomicBool = AtomicBool::new(false);
/// When a letter or digit last went to a window with files.
static TYPED_AT: AtomicU64 = AtomicU64::new(0);
/// The key held down, whose repeats don't count.
static HELD: AtomicU32 = AtomicU32::new(0);

pub struct Keys {
    _hook: KeyHook,
}

impl Keys {
    pub fn start(target: HWND) -> Result<Keys, String> {
        TARGET.store(target.0 as isize, Ordering::Relaxed);
        Ok(Keys { _hook: KeyHook::start("preview-keys", hook_proc)? })
    }
}

/// Whether a preview is up (Esc is only ours then).
pub fn set_open(on: bool) {
    OPEN.store(on, Ordering::Relaxed);
}

pub fn set_scrolls(on: bool) {
    SCROLLS.store(on, Ordering::Relaxed);
}

pub fn set_zooms(on: bool) {
    ZOOMS.store(on, Ordering::Relaxed);
}

/// + and −, beside the letters or the numbers.
fn zooms(vk: u32) -> Option<Signal> {
    match VIRTUAL_KEY(vk as u16) {
        VK_OEM_PLUS | VK_ADD => Some(Signal::Closer),
        VK_OEM_MINUS | VK_SUBTRACT => Some(Signal::Farther),
        _ => None,
    }
}

fn scrolls(vk: u32) -> bool {
    [VK_PRIOR, VK_NEXT, VK_HOME, VK_END].iter().any(|k| u32::from(k.0) == vk)
}

fn class_of(h: HWND) -> String {
    let mut buf = [0u16; 64];
    let n = unsafe { GetClassNameW(h, &mut buf) }.max(0) as usize;
    String::from_utf16_lossy(&buf[..n])
}

fn is_file_window(class: &str) -> bool {
    matches!(class, "CabinetWClass" | "Progman" | "WorkerW")
}

/// Explorer's list of files; not its address, its search or a name being
/// changed.
fn is_file_list(class: &str) -> bool {
    matches!(class, "DirectUIHWND" | "SysListView32" | "SHELLDLL_DefView")
}

pub fn shows_files(h: HWND) -> bool {
    is_file_window(&class_of(h))
}

/// The keyboard is in a list of files.
fn in_file_list() -> bool {
    unsafe {
        let front = GetForegroundWindow();
        if !shows_files(front) {
            return false;
        }
        let mut info = GUITHREADINFO { cbSize: size_of::<GUITHREADINFO>() as u32, ..Default::default() };
        let thread = GetWindowThreadProcessId(front, None);
        GetGUIThreadInfo(thread, &mut info).is_ok() && is_file_list(&class_of(info.hwndFocus))
    }
}

/// What a key pressed in a list of files asks for.
fn meaning(vk: u32, modified: bool, open: bool, since_letter: u64) -> Option<Signal> {
    match VIRTUAL_KEY(vk as u16) {
        _ if modified => None,
        VK_SPACE if open || since_letter >= NAME_MS => Some(Signal::Toggle),
        VK_ESCAPE if open => Some(Signal::Close),
        _ if open && scrolls(vk) => Some(Signal::Scroll),
        _ if open => zooms(vk),
        _ => None,
    }
}

fn modified() -> bool {
    [VK_CONTROL, VK_MENU, VK_SHIFT, VK_LWIN, VK_RWIN].iter().any(|k| unsafe { GetAsyncKeyState(i32::from(k.0)) } < 0)
}

unsafe extern "system" fn hook_proc(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        // SAFETY: for HC_ACTION, lParam points to the key's KBDLLHOOKSTRUCT.
        let k = unsafe { &*(lp.0 as *const KBDLLHOOKSTRUCT) };
        if k.flags.0 & LLKHF_UP.0 != 0 {
            HELD.store(0, Ordering::Relaxed);
        // Held down, only Page Up and Down, + and − go on.
        } else if (HELD.swap(k.vkCode, Ordering::Relaxed) != k.vkCode || scrolls(k.vkCode) || zooms(k.vkCode).is_some()) && pressed(k.vkCode) {
            return LRESULT(1);
        }
    }
    unsafe { CallNextHookEx(None, code, wp, lp) }
}

/// A key went down. True when it is ours and Explorer shouldn't see it
/// (the Space that opens goes on to it: it selects the file in focus).
fn pressed(vk: u32) -> bool {
    let now = unsafe { GetTickCount64() };
    let names = (0x30..=0x5A).contains(&vk);
    let up = OPEN.load(Ordering::Relaxed);
    let ours = vk == u32::from(VK_SPACE.0) || (up && (vk == u32::from(VK_ESCAPE.0) || (scrolls(vk) && SCROLLS.load(Ordering::Relaxed)) || (zooms(vk).is_some() && ZOOMS.load(Ordering::Relaxed))));
    if !(names || ours) || !in_file_list() {
        return false;
    }
    if names {
        TYPED_AT.store(now, Ordering::Relaxed);
        return false;
    }
    let since = now.saturating_sub(TYPED_AT.load(Ordering::Relaxed));
    let open = OPEN.load(Ordering::Relaxed);
    let Some(s) = meaning(vk, modified(), open, since) else { return false };
    unsafe {
        let _ = PostMessageW(Some(HWND(TARGET.load(Ordering::Relaxed) as *mut _)), WM_APP_PREVIEW, WPARAM(s as usize), LPARAM(vk as isize));
    }
    open
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPACE: u32 = VK_SPACE.0 as u32;
    const ESC: u32 = VK_ESCAPE.0 as u32;

    #[test]
    fn space_looks_at_the_file_unless_a_name_is_being_typed() {
        assert_eq!(meaning(SPACE, false, false, 5_000), Some(Signal::Toggle));
        assert_eq!(meaning(SPACE, false, false, 300), None);
        // With a preview up nobody is typing a name.
        assert_eq!(meaning(SPACE, false, true, 300), Some(Signal::Toggle));
        assert_eq!(meaning(SPACE, true, false, 5_000), None);
    }

    #[test]
    fn esc_is_ours_only_while_a_preview_is_up() {
        assert_eq!(meaning(ESC, false, true, 0), Some(Signal::Close));
        assert_eq!(meaning(ESC, false, false, 5_000), None);
        assert_eq!(meaning(0x41, false, true, 5_000), None);
        let down = u32::from(VK_NEXT.0);
        assert_eq!((meaning(down, false, true, 0), meaning(down, false, false, 0)), (Some(Signal::Scroll), None));
        let plus = u32::from(VK_ADD.0);
        assert_eq!((meaning(plus, false, true, 0), meaning(plus, false, false, 5_000), meaning(plus, true, true, 0)), (Some(Signal::Closer), None, None));
    }

    #[test]
    fn only_lists_of_files_count() {
        assert!(is_file_window("CabinetWClass") && is_file_window("Progman"));
        assert!(!is_file_window("Chrome_WidgetWin_1"));
        assert!(is_file_list("DirectUIHWND") && is_file_list("SysListView32"));
        // Changing a name, the folder tree and the address bar.
        assert!(!is_file_list("Edit") && !is_file_list("SysTreeView32") && !is_file_list("Microsoft.UI.Content.DesktopChildSiteBridge"));
    }
}
