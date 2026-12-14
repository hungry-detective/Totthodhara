//! When the live wallpaper holds still: it can't be seen, or the PC should
//! save power. Looked at once a second on the UI thread; the deciding is a
//! pure function.

use windows::Win32::Foundation::RECT;
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::StationsAndDesktops::{CloseDesktop, DESKTOP_ACCESS_FLAGS, DESKTOP_CONTROL_FLAGS, OpenInputDesktop};
use windows::Win32::UI::Shell::{QUNS_BUSY, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState};
use windows::Win32::UI::WindowsAndMessaging::{GetClassNameW, GetForegroundWindow, GetWindowRect, IsIconic, IsZoomed};

use crate::config::LiveWallCfg;
use crate::layout::RectI;

/// What is going on that may pause it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Seen {
    /// A fullscreen app, game or presentation.
    pub fullscreen: bool,
    /// The window in front is maximised, or covers nearly all of its screen.
    pub covered: bool,
    pub battery_saver: bool,
    pub locked: bool,
}

pub fn paused(s: Seen, cfg: &LiveWallCfg) -> bool {
    s.locked || (cfg.pause_fullscreen && (s.fullscreen || s.covered)) || (cfg.pause_battery_saver && s.battery_saver)
}

/// Whether `window` covers at least 95 % of `screen`.
pub fn covers(window: RectI, screen: RectI) -> bool {
    let w = (window.right.min(screen.right) - window.left.max(screen.left)).max(0) as i64;
    let h = (window.bottom.min(screen.bottom) - window.top.max(screen.top)).max(0) as i64;
    let area = (screen.width() as i64 * screen.height() as i64).max(1);
    w * h * 100 >= area * 95
}

/// Looks at the PC now.
pub fn look(screens: &[RectI]) -> Seen {
    let mut s = Seen::default();
    unsafe {
        s.fullscreen = SHQueryUserNotificationState().is_ok_and(|q| q == QUNS_BUSY || q == QUNS_RUNNING_D3D_FULL_SCREEN || q == QUNS_PRESENTATION_MODE);
        let fg = GetForegroundWindow();
        if !fg.is_invalid() && !IsIconic(fg).as_bool() {
            let mut name = [0u16; 64];
            let n = GetClassNameW(fg, &mut name) as usize;
            let class = String::from_utf16_lossy(&name[..n]);
            if !crate::monitors::is_desktop(&class) {
                let mut r = RECT::default();
                let _ = GetWindowRect(fg, &mut r);
                let win = RectI { left: r.left, top: r.top, right: r.right, bottom: r.bottom };
                s.covered = IsZoomed(fg).as_bool() || screens.iter().any(|&m| covers(win, crate::monitors::work_area(m).unwrap_or(m)));
            }
        }
        let mut p = SYSTEM_POWER_STATUS::default();
        if GetSystemPowerStatus(&mut p).is_ok() {
            s.battery_saver = p.SystemStatusFlag == 1;
        }
        // The input desktop can't be opened while the lock screen is up.
        match OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_ACCESS_FLAGS(0x0100)) {
            Ok(d) => {
                let _ = CloseDesktop(d);
            }
            Err(_) => s.locked = true,
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_pauses_when_hidden_or_saving_power_as_chosen() {
        let cfg = LiveWallCfg::default();
        assert!(!paused(Seen::default(), &cfg));
        assert!(paused(Seen { covered: true, ..Seen::default() }, &cfg));
        assert!(paused(Seen { battery_saver: true, ..Seen::default() }, &cfg));
        let keep = LiveWallCfg { pause_fullscreen: false, pause_battery_saver: false, ..LiveWallCfg::default() };
        assert!(!paused(Seen { fullscreen: true, battery_saver: true, ..Seen::default() }, &keep));
        assert!(paused(Seen { locked: true, ..Seen::default() }, &keep), "never behind the lock screen");
    }

    #[test]
    fn a_window_covers_its_screen_from_95_percent() {
        let screen = RectI { left: 0, top: 0, right: 1000, bottom: 1000 };
        assert!(covers(RectI { left: -8, top: -8, right: 1008, bottom: 1008 }, screen));
        assert!(covers(RectI { left: 0, top: 0, right: 1000, bottom: 960 }, screen));
        assert!(!covers(RectI { left: 0, top: 0, right: 800, bottom: 1000 }, screen));
        assert!(!covers(RectI { left: 1000, top: 0, right: 2000, bottom: 1000 }, screen));
    }
}
