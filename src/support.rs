//! Features that some PCs or Windows builds don't offer: a control shows
//! greyed out with the reason instead of breaking.

#[derive(Clone, Debug, PartialEq)]
pub enum Support<T> {
    Available(T),
    Unsupported(String),
}

impl<T> Support<T> {
    pub fn ok(self) -> Option<T> {
        match self {
            Support::Available(v) => Some(v),
            Support::Unsupported(_) => None,
        }
    }
}

/// Runs an OS call; a failure becomes `Unsupported` (and is logged).
pub fn guard<T>(f: impl FnOnce() -> windows::core::Result<T>) -> Support<T> {
    match f() {
        Ok(v) => Support::Available(v),
        Err(e) => {
            crate::log::debug(&format!("unsupported: {:#010x} {}", e.code().0, e.message()));
            Support::Unsupported(crate::i18n::tr("Not supported on this Windows build").into())
        }
    }
}

/// Windows' build number (22000 and up is Windows 11).
pub fn os_build() -> u32 {
    use std::sync::OnceLock;
    static BUILD: OnceLock<u32> = OnceLock::new();
    *BUILD.get_or_init(|| {
        use windows::Wdk::System::SystemServices::RtlGetVersion;
        use windows::Win32::System::SystemInformation::OSVERSIONINFOW;
        let mut v = OSVERSIONINFOW { dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32, ..Default::default() };
        let _ = unsafe { RtlGetVersion(&mut v) };
        v.dwBuildNumber
    })
}

/// Windows 11 has Segoe Fluent Icons, Segoe UI Variable, Mica and rounded
/// corners; Windows 10 gets Segoe MDL2 Assets, Segoe UI and square ones.
pub fn windows_11() -> bool {
    os_build() >= 22000
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::E_NOTIMPL;

    #[test]
    fn guard_maps_error_to_unsupported_with_message() {
        let r: Support<u8> = guard(|| Err(windows::core::Error::from_hresult(E_NOTIMPL)));
        assert_eq!(r, Support::Unsupported("Not supported on this Windows build".into()));
        assert_eq!(guard(|| Ok(5u8)), Support::Available(5));
    }
}
