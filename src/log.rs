//! Debug logging to the debugger output (view with DebugView). Never to disk.

use windows::Win32::System::Diagnostics::Debug::OutputDebugStringW;
use windows::core::HSTRING;

pub fn debug(msg: &str) {
    // Debug builds also print it, for a terminal.
    #[cfg(debug_assertions)]
    eprintln!("[totthodhara] {msg}");
    unsafe { OutputDebugStringW(&HSTRING::from(format!("[totthodhara] {msg}\n"))) }
}
