//! Meters or the network speed on Windows' own taskbar, at its left end or
//! just left of its tray icons: two lines in the taskbar's own colours,
//! with nothing behind. Each is our window laid over the taskbar, put back
//! on top each second; dragged along the taskbar it changes ends, dragged up
//! onto the shelf bar it goes back there.

use std::sync::Once;
use std::sync::atomic::{AtomicIsize, Ordering::SeqCst};

use windows::Foundation::Numerics::Vector2;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, FindWindowExW, FindWindowW, GetWindowRect, HWND_TOPMOST, IsWindowVisible, MA_NOACTIVATE,
    RegisterClassExW, SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_SHOWWINDOW, SendMessageW, SetWindowPos, WM_MOUSEACTIVATE, WNDCLASSEXW, WS_EX_NOACTIVATE,
    WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{PCWSTR, Result, w};

use crate::clipbar::Group;
use crate::config::{Rgba, Side, Theme};
use crate::layout::{RectF, RectI};
use crate::render::device::RenderDevice;
use crate::render::island::IslandVisual;
use crate::ui::painter::{Align, TextCache, TextStyle, draw_on};

const CLASS: PCWSTR = w!("TotthodharaTaskbarSpeed");

/// Width on the taskbar (DIP), and the room left before the tray icons.
const W: f32 = 90.0;
const GAP: f32 = 4.0;
const TEXT: f32 = 11.0;

static OWNER: AtomicIsize = AtomicIsize::new(0);

/// Windows' taskbar on the primary screen and its tray icons' part, if shown.
pub fn taskbar() -> Option<(RectI, Option<RectI>)> {
    unsafe {
        let bar = FindWindowW(w!("Shell_TrayWnd"), None).ok()?;
        if !IsWindowVisible(bar).as_bool() {
            return None;
        }
        let mut r = RECT::default();
        GetWindowRect(bar, &mut r).ok()?;
        let tray = FindWindowExW(Some(bar), None, w!("TrayNotifyWnd"), None).ok().and_then(|t| {
            let mut tr = RECT::default();
            GetWindowRect(t, &mut tr).ok()?;
            (tr.right > tr.left).then_some(RectI { left: tr.left, top: tr.top, right: tr.right, bottom: tr.bottom })
        });
        Some((RectI { left: r.left, top: r.top, right: r.right, bottom: r.bottom }, tray))
    }
}

/// Where the meter goes on a bottom or top taskbar: just left of the tray
/// icons, or, without them, a little in from the right end. None for a
/// taskbar at the side, or one moved off the screen (auto-hide).
pub fn place(bar: RectI, tray: Option<RectI>, screen: RectI, scale: f32, side: Side, slot: usize) -> Option<RectI> {
    if bar.width() < bar.height() || bar.top >= screen.bottom - 2 || bar.bottom <= screen.top + 2 {
        return None;
    }
    let w = (W * scale).round() as i32;
    let gap = (GAP * scale) as i32;
    let step = slot as i32 * (w + gap);
    match side {
        Side::Left => {
            let left = bar.left + (12.0 * scale) as i32 + step;
            Some(RectI { left, top: bar.top, right: left + w, bottom: bar.bottom })
        }
        Side::Right => {
            let right = tray.filter(|t| t.left > bar.left + w).map_or(bar.right - (300.0 * scale) as i32, |t| t.left) - gap - step;
            Some(RectI { left: right - w, top: bar.top, right, bottom: bar.bottom })
        }
    }
}

/// Whether Windows draws its taskbar light (dark words then).
pub fn light_taskbar() -> bool {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
    let mut v: u32 = 0;
    let mut n = size_of::<u32>() as u32;
    let ok = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
            w!("SystemUsesLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some((&mut v as *mut u32).cast()),
            Some(&mut n),
        )
    };
    ok.is_ok() && v == 1
}

pub struct TaskSpeed {
    pub group: Group,
    pub hwnd: HWND,
    visual: IslandVisual,
    pub rect: RectI,
    scale: f32,
}

fn register_class() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| unsafe {
        let Ok(instance) = GetModuleHandleW(None) else { return };
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: instance.into(),
            lpszClassName: CLASS,
            hCursor: windows::Win32::UI::WindowsAndMessaging::LoadCursorW(None, windows::Win32::UI::WindowsAndMessaging::IDC_HAND).unwrap_or_default(),
            ..Default::default()
        };
        RegisterClassExW(&wc);
    });
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_MOUSEACTIVATE {
        return LRESULT(MA_NOACTIVATE as isize);
    }
    let owner = OWNER.load(SeqCst);
    if owner != 0 && (0x0200..=0x0205).contains(&msg) {
        // Which group's window it is, above the message.
        let which = unsafe { windows::Win32::UI::WindowsAndMessaging::GetWindowLongPtrW(hwnd, windows::Win32::UI::WindowsAndMessaging::GWLP_USERDATA) } as usize;
        return unsafe { SendMessageW(HWND(owner as *mut _), crate::events::WM_APP_SPEED, Some(WPARAM(msg as usize | (which << 16))), Some(lp)) };
    }
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

impl TaskSpeed {
    pub fn open(dev: &RenderDevice, owner: HWND, group: Group, rect: RectI, scale: f32) -> Result<TaskSpeed> {
        register_class();
        OWNER.store(owner.0 as isize, SeqCst);
        let ex = WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP;
        let (w, h) = (rect.width(), rect.height());
        let hwnd = unsafe { CreateWindowExW(ex, CLASS, w!("Totthodhara speed"), WS_POPUP, rect.left, rect.top, w, h, None, None, Some(GetModuleHandleW(None)?.into()), None)? };
        let which = Group::ALL.iter().position(|g| *g == group).unwrap_or(0);
        unsafe {
            windows::Win32::UI::WindowsAndMessaging::SetWindowLongPtrW(hwnd, windows::Win32::UI::WindowsAndMessaging::GWLP_USERDATA, which as isize);
        }
        let built = (|| {
            let mut visual = IslandVisual::new(dev, hwnd)?;
            // Nothing behind the words: the taskbar shows through.
            visual.set_glass(false);
            visual.set_theme(&Theme::default())?;
            visual.resize_content(dev, w as f32, h as f32)?;
            visual.set_shape(Vector2 { x: w as f32, y: h as f32 }, Vector2 { x: 0.0, y: 0.0 }, 0.0, None, 0.0, false)?;
            unsafe { SetWindowPos(hwnd, Some(HWND_TOPMOST), rect.left, rect.top, w, h, SWP_SHOWWINDOW | SWP_NOACTIVATE)? };
            Ok(visual)
        })();
        match built {
            Ok(visual) => Ok(TaskSpeed { group, hwnd, visual, rect, scale }),
            Err(e) => {
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
                Err(e)
            }
        }
    }

    /// Back on top of the taskbar at `rect`, or hidden when there is none.
    pub fn keep_on_top(&mut self, dev: &RenderDevice, rect: Option<RectI>) {
        unsafe {
            match rect {
                Some(r) => {
                    if r != self.rect {
                        self.rect = r;
                        let _ = self.visual.resize_content(dev, r.width() as f32, r.height() as f32);
                        let _ = self.visual.set_shape(Vector2 { x: r.width() as f32, y: r.height() as f32 }, Vector2 { x: 0.0, y: 0.0 }, 0.0, None, 0.0, false);
                    }
                    let _ = SetWindowPos(self.hwnd, Some(HWND_TOPMOST), r.left, r.top, r.width(), r.height(), SWP_SHOWWINDOW | SWP_NOACTIVATE);
                }
                None => {
                    let _ = SetWindowPos(self.hwnd, None, 0, 0, 0, 0, SWP_HIDEWINDOW | SWP_NOACTIVATE);
                }
            }
        }
    }

    /// Two lines, right-aligned, at a fixed width so nothing moves.
    pub fn draw(&mut self, dev: &RenderDevice, cache: &TextCache, top_line: &str, bottom_line: &str) {
        let (w, h) = (self.rect.width() as f32 / self.scale, self.rect.height() as f32 / self.scale);
        let ink = if light_taskbar() { Rgba(0x1A, 0x1A, 0x1A, 0xFF) } else { Rgba(0xFF, 0xFF, 0xFF, 0xFF) };
        let theme = Theme { text: ink, ..Theme::default() };
        let res = draw_on(self.visual.content_surface(), &dev.dwrite, cache, &theme, self.scale, |p| {
            let st = TextStyle { size: TEXT, weight: 600, color: ink, mono: true, align: Align::Right, ..TextStyle::default() };
            // The two lines close together, with room above and below.
            let line = TEXT + 1.5;
            let top = (h - 2.0 * line) / 2.0;
            p.text(top_line, RectF { x: 0.0, y: top, w: w - 4.0, h: line }, &st);
            p.text(bottom_line, RectF { x: 0.0, y: top + line, w: w - 4.0, h: line }, &st);
        });
        if let Err(e) = res {
            crate::log::debug(&format!("taskbar speed draw failed: {e}"));
        }
    }
}

impl Drop for TaskSpeed {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: RectI = RectI { left: 0, top: 0, right: 1366, bottom: 768 };

    #[test]
    fn the_meter_sits_just_left_of_the_tray_icons() {
        let bar = RectI { left: 0, top: 720, right: 1366, bottom: 768 };
        let tray = RectI { left: 1100, top: 720, right: 1366, bottom: 768 };
        let r = place(bar, Some(tray), SCREEN, 1.0, Side::Right, 0).expect("placed");
        assert!(r.right <= tray.left && r.right >= tray.left - 10);
        assert_eq!((r.top, r.bottom), (bar.top, bar.bottom));
        let second = place(bar, Some(tray), SCREEN, 1.0, Side::Right, 1).expect("placed");
        assert!(second.right <= r.left, "a second one stands left of the first");
        let l = place(bar, Some(tray), SCREEN, 1.0, Side::Left, 0).expect("placed");
        assert!(l.left >= bar.left && l.left < bar.left + 20);
    }

    #[test]
    fn a_side_or_hidden_taskbar_gets_no_meter() {
        assert_eq!(place(RectI { left: 0, top: 0, right: 48, bottom: 768 }, None, SCREEN, 1.0, Side::Right, 0), None);
        assert_eq!(place(RectI { left: 0, top: 766, right: 1366, bottom: 814 }, None, SCREEN, 1.0, Side::Right, 0), None);
    }
}
