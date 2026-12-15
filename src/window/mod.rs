pub mod foreground;
pub mod overlay;
pub mod tray;
pub mod hotkeys;
pub mod keyhook;

use windows::Win32::Foundation::{HWND, PROPERTYKEY};
use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;

/// `PKEY_AppUserModel_ID` (propkey.h).
const PKEY_APP_ID: PROPERTYKEY = PROPERTYKEY { fmtid: windows::core::GUID::from_u128(0x9f4c2855_9f79_4b39_a8d0_e1d42de1d5f3), pid: 5 };

/// Gives a window with a taskbar button an app ID of its own. With the
/// package's identity Windows would group it under the package and look
/// for the package's logo beside the exe, where there is none: the button
/// was a grey square. With its own ID the window's own icon is shown.
pub fn own_taskbar_button(hwnd: HWND, id: &str) {
    let set = || -> windows::core::Result<()> {
        let store: IPropertyStore = unsafe { SHGetPropertyStoreForWindow(hwnd) }?;
        unsafe { store.SetValue(&PKEY_APP_ID, &PROPVARIANT::from(id)) }?;
        unsafe { store.Commit() }
    };
    if let Err(e) = set() {
        crate::log::debug(&format!("taskbar button id: {e}"));
    }
}
