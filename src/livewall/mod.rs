//! Live wallpaper, after FeatherWall (MIT, Ritvik Dayal), in Rust: a video
//! or picture behind the desktop icons. Windows' own player decodes the
//! video (no codecs of our own, nothing to install) straight onto a
//! composition surface, so the app draws nothing per frame. It is paused
//! while it can't be seen: a fullscreen or maximised window in front, the
//! battery saver, the lock screen. Quitting puts the old wallpaper back.
//!
//! Behind the icons: Windows is asked (message 0x052C to Progman) to make
//! the desktop's own layer. On Windows 11 24H2 and later that layer lives in
//! Progman, which then has `WS_EX_NOREDIRECTIONBITMAP`: our window becomes
//! Progman's child just under the icons. Before, the layer is a `WorkerW`
//! after the one holding the icons, and our window goes into it.

use std::path::Path;
use std::sync::Once;

use windows::Foundation::Numerics::Vector2;
use windows::Foundation::Uri;
use windows::Media::Core::MediaSource;
use windows::Media::Playback::{MediaPlayer, MediaPlayerSurface};
use windows::UI::Composition::{CompositionStretch, ContainerVisual, Desktop::DesktopWindowTarget, SpriteVisual};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::WinRT::Composition::ICompositorDesktopInterop;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, EnumWindows, FindWindowExW, FindWindowW, GWL_EXSTYLE, GWL_STYLE, GetWindowLongPtrW, GetWindowRect,
    HWND_BOTTOM, RegisterClassExW, SMTO_NORMAL, SPI_GETDESKWALLPAPER, SPI_SETDESKWALLPAPER, SPIF_SENDCHANGE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SWP_SHOWWINDOW, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SendMessageTimeoutW, SetParent, SetWindowLongPtrW, SetWindowPos, SystemParametersInfoW,
    WNDCLASSEXW, WS_CHILD, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_POPUP, WS_VISIBLE,
};
use windows::core::{BOOL, HSTRING, Interface, PCWSTR, Result, w};

use crate::config::{LiveFit, LiveWallCfg};
use crate::layout::RectI;
use crate::log;
use crate::render::device::RenderDevice;

pub mod pause;

const CLASS: PCWSTR = w!("TotthodharaLiveWallpaper");

/// What a file is played as, by its extension.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Video,
    Picture,
}

pub fn kind_of(path: &str) -> Option<Kind> {
    let ext = Path::new(path).extension()?.to_string_lossy().to_ascii_lowercase();
    match ext.as_str() {
        "mp4" | "m4v" | "mov" | "avi" | "wmv" | "webm" | "mkv" => Some(Kind::Video),
        "png" | "jpg" | "jpeg" | "bmp" | "tif" | "tiff" | "gif" | "webp" => Some(Kind::Picture),
        _ => None,
    }
}

/// How a picture of `src` size goes on a screen of `dst` size: (x, y, w, h)
/// in the screen's pixels.
pub fn fitted(src: (f32, f32), dst: (f32, f32), fit: LiveFit) -> (f32, f32, f32, f32) {
    let (sw, sh) = (src.0.max(1.0), src.1.max(1.0));
    let (dw, dh) = dst;
    let k = match fit {
        LiveFit::Stretch => return (0.0, 0.0, dw, dh),
        LiveFit::Fill => (dw / sw).max(dh / sh),
        LiveFit::Fit => (dw / sw).min(dh / sh),
    };
    let (w, h) = (sw * k, sh * k);
    ((dw - w) / 2.0, (dh - h) / 2.0, w, h)
}

/// The size Windows should decode the video to: as many pixels as it takes
/// on the biggest screen, so it is neither stretched up from a small surface
/// nor squeezed from a big one. Never above twice the video's own size.
pub fn surface_size(video: (u32, u32), screen: (f32, f32), fit: LiveFit) -> (f32, f32) {
    let (vw, vh) = (video.0.max(1) as f32, video.1.max(1) as f32);
    let (_, _, w, h) = fitted((vw, vh), screen, fit);
    let (w, h) = if fit == LiveFit::Stretch { (w, h) } else { (w.min(vw * 2.0), h.min(vh * 2.0)) };
    (w.round().max(1.0), h.round().max(1.0))
}

fn register_class() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| unsafe {
        let Ok(instance) = GetModuleHandleW(None) else { return };
        let wc = WNDCLASSEXW { cbSize: size_of::<WNDCLASSEXW>() as u32, lpfnWndProc: Some(wndproc), hInstance: instance.into(), lpszClassName: CLASS, ..Default::default() };
        RegisterClassExW(&wc);
    });
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

/// The desktop's layer our window goes into: Progman (24H2 and later) with
/// the icons' window, or the classic `WorkerW`.
enum Layer {
    Raised { progman: HWND, icons: HWND },
    Classic(HWND),
}

fn find_layer() -> Option<Layer> {
    unsafe {
        let progman = FindWindowW(w!("Progman"), None).ok()?;
        // Asks Explorer to make the layer behind the icons.
        let _ = SendMessageTimeoutW(progman, 0x052C, WPARAM(0xD), LPARAM(0x1), SMTO_NORMAL, 1000, None);
        let _ = SendMessageTimeoutW(progman, 0x052C, WPARAM(0), LPARAM(0), SMTO_NORMAL, 1000, None);
        let ex = GetWindowLongPtrW(progman, GWL_EXSTYLE) as u32;
        if ex & WS_EX_NOREDIRECTIONBITMAP.0 != 0
            && let Ok(icons) = FindWindowExW(Some(progman), None, w!("SHELLDLL_DefView"), None)
        {
            return Some(Layer::Raised { progman, icons });
        }
        // Classic: the WorkerW after the top-level window holding the icons.
        let mut found = HWND::default();
        unsafe extern "system" fn each(h: HWND, lp: LPARAM) -> BOOL {
            unsafe {
                if FindWindowExW(Some(h), None, w!("SHELLDLL_DefView"), None).is_ok()
                    && let Ok(worker) = FindWindowExW(None, Some(h), w!("WorkerW"), None)
                {
                    *(lp.0 as *mut HWND) = worker;
                    return BOOL(0);
                }
            }
            BOOL(1)
        }
        let _ = EnumWindows(Some(each), LPARAM(&mut found as *mut HWND as isize));
        (!found.is_invalid()).then_some(Layer::Classic(found))
    }
}

fn rect_of(h: HWND) -> RectI {
    let mut r = RECT::default();
    unsafe {
        let _ = GetWindowRect(h, &mut r);
    }
    RectI { left: r.left, top: r.top, right: r.right, bottom: r.bottom }
}

/// The wallpaper Windows had, to put back.
fn current_wallpaper() -> Vec<u16> {
    let mut buf = vec![0u16; 1024];
    unsafe {
        let _ = SystemParametersInfoW(SPI_GETDESKWALLPAPER, buf.len() as u32, Some(buf.as_mut_ptr().cast()), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
    }
    buf
}

pub struct LiveWall {
    hwnd: HWND,
    _target: DesktopWindowTarget,
    root: ContainerVisual,
    sprites: Vec<SpriteVisual>,
    player: Option<MediaPlayer>,
    _surface: Option<MediaPlayerSurface>,
    /// What plays, and how it fits: a change starts over.
    pub file: String,
    pub fit: LiveFit,
    paused: bool,
    old_wallpaper: Vec<u16>,
    /// The biggest screen (px), and whether the video's size is set yet.
    screen: (f32, f32),
    sized: bool,
}

impl LiveWall {
    /// Puts `cfg.file` behind the icons on every screen.
    pub fn start(dev: &RenderDevice, cfg: &LiveWallCfg) -> Result<LiveWall> {
        register_class();
        let kind = kind_of(&cfg.file).ok_or_else(|| windows::core::Error::new(windows::Win32::Foundation::E_INVALIDARG, "not a video or picture"))?;
        if !Path::new(&cfg.file).is_file() {
            return Err(windows::core::Error::new(windows::Win32::Foundation::E_INVALIDARG, "the file is gone"));
        }
        let layer = find_layer().ok_or_else(|| windows::core::Error::new(windows::Win32::Foundation::E_FAIL, "no desktop layer"))?;
        let old_wallpaper = current_wallpaper();
        let parent = match layer {
            Layer::Raised { progman, .. } => progman,
            Layer::Classic(w) => w,
        };
        let area = rect_of(parent);
        let hwnd = unsafe {
            CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_NOREDIRECTIONBITMAP, CLASS, w!("Totthodhara live wallpaper"), WS_POPUP, 0, 0, area.width(), area.height(), None, None, Some(GetModuleHandleW(None)?.into()), None)?
        };
        unsafe {
            SetWindowLongPtrW(hwnd, GWL_STYLE, (WS_CHILD.0 | WS_VISIBLE.0) as isize);
            SetParent(hwnd, Some(parent))?;
            match layer {
                // Just under the icons, and the shell's own layer under us.
                Layer::Raised { progman, icons } => {
                    SetWindowPos(hwnd, Some(icons), 0, 0, area.width(), area.height(), SWP_NOACTIVATE | SWP_SHOWWINDOW)?;
                    if let Ok(worker) = FindWindowExW(Some(progman), None, w!("WorkerW"), None) {
                        let _ = SetWindowPos(worker, Some(HWND_BOTTOM), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
                    }
                }
                Layer::Classic(_) => SetWindowPos(hwnd, None, 0, 0, area.width(), area.height(), SWP_NOACTIVATE | SWP_SHOWWINDOW)?,
            }
        }
        let built = (|| -> Result<LiveWall> {
            let c = &dev.compositor;
            let interop: ICompositorDesktopInterop = c.cast()?;
            let target = unsafe { interop.CreateDesktopWindowTarget(hwnd, false)? };
            let root = c.CreateContainerVisual()?;
            target.SetRoot(&root)?;
            let screens: Vec<RectI> = crate::monitors::enumerate().into_iter().map(|m| m.rect).collect();
            let mut wall = LiveWall { hwnd, _target: target, root, sprites: Vec::new(), player: None, _surface: None, file: cfg.file.clone(), fit: cfg.fit, paused: false, old_wallpaper, screen: (1920.0, 1080.0), sized: false };
            match kind {
                Kind::Video => wall.play_video(dev, cfg, &screens, area)?,
                Kind::Picture => wall.show_picture(dev, cfg, &screens, area)?,
            }
            Ok(wall)
        })();
        if built.is_err() {
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
        }
        built
    }

    fn sprite_for(&mut self, dev: &RenderDevice, screen: RectI, area: RectI) -> Result<SpriteVisual> {
        let s = dev.compositor.CreateSpriteVisual()?;
        s.SetOffset(windows::Foundation::Numerics::Vector3 { x: (screen.left - area.left) as f32, y: (screen.top - area.top) as f32, z: 0.0 })?;
        s.SetSize(Vector2 { x: screen.width() as f32, y: screen.height() as f32 })?;
        self.root.Children()?.InsertAtTop(&s)?;
        Ok(s)
    }

    fn play_video(&mut self, dev: &RenderDevice, cfg: &LiveWallCfg, screens: &[RectI], area: RectI) -> Result<()> {
        let player = MediaPlayer::new()?;
        // Not music: it stays out of Windows' media controls and the island.
        player.CommandManager()?.SetIsEnabled(false)?;
        player.SetIsLoopingEnabled(true)?;
        player.SetIsMuted(cfg.mute)?;
        player.SetVolume((cfg.volume / 100.0).clamp(0.0, 1.0) as f64)?;
        let uri = Uri::CreateUri(&HSTRING::from(format!("file:///{}", cfg.file.replace('\\', "/"))))?;
        player.SetSource(&MediaSource::CreateFromUri(&uri)?)?;
        // Without a size, Windows draws the video small and the brush
        // stretches it up: blurry. Until it is open, the screen's size.
        let biggest = screens.iter().copied().max_by_key(|s| s.width() as i64 * s.height() as i64).unwrap_or(area);
        let screen = (biggest.width().max(1) as f32, biggest.height().max(1) as f32);
        player.SetSurfaceSize(windows::Foundation::Size { Width: screen.0, Height: screen.1 })?;
        // Once open, `fit_video` sets the video's own size. Not from the
        // player's MediaOpened: that runs on another thread, and touching
        // the player there while this thread pauses it froze the app.
        self.screen = screen;
        let surface = player.GetSurface(&dev.compositor)?;
        let stretch = match cfg.fit {
            LiveFit::Fill => CompositionStretch::UniformToFill,
            LiveFit::Fit => CompositionStretch::Uniform,
            LiveFit::Stretch => CompositionStretch::Fill,
        };
        for &screen in screens {
            let brush = dev.compositor.CreateSurfaceBrushWithSurface(&surface.CompositionSurface()?)?;
            brush.SetStretch(stretch)?;
            brush.SetHorizontalAlignmentRatio(0.5)?;
            brush.SetVerticalAlignmentRatio(0.5)?;
            let sprite = self.sprite_for(dev, screen, area)?;
            sprite.SetBrush(&brush)?;
            self.sprites.push(sprite);
        }
        player.Play()?;
        self.player = Some(player);
        self._surface = Some(surface);
        Ok(())
    }

    fn show_picture(&mut self, dev: &RenderDevice, cfg: &LiveWallCfg, screens: &[RectI], area: RectI) -> Result<()> {
        let bytes = std::fs::read(&cfg.file).map_err(|e| windows::core::Error::new(windows::Win32::Foundation::E_FAIL, e.to_string()))?;
        let biggest = screens.iter().map(|s| s.width().max(s.height())).max().unwrap_or(1920).max(1) as u32;
        let art = crate::render::image::decode_art(dev, &bytes, biggest * 2)?;
        for &screen in screens {
            let (w, h) = (screen.width() as f32, screen.height() as f32);
            let surface = dev.create_surface(w, h)?;
            let size = unsafe { art.bitmap.GetPixelSize() };
            let (x, y, fw, fh) = fitted((size.width as f32, size.height as f32), (w, h), cfg.fit);
            let theme = crate::config::Theme::default();
            crate::ui::painter::draw_on(&surface, &dev.dwrite, &crate::ui::painter::TextCache::default(), &theme, 1.0, |p| {
                p.round_rect(crate::layout::RectF { x: 0.0, y: 0.0, w, h }, 0.0, crate::config::Rgba(0, 0, 0, 0xFF));
                p.scaled_image(&art.bitmap, crate::layout::RectF { x, y, w: fw, h: fh });
            })?;
            let brush = dev.compositor.CreateSurfaceBrushWithSurface(&surface)?;
            let sprite = self.sprite_for(dev, screen, area)?;
            sprite.SetBrush(&brush)?;
            self.sprites.push(sprite);
        }
        Ok(())
    }

    /// Plays, or holds the video still while it can't be seen.
    pub fn set_paused(&mut self, paused: bool) {
        if paused == self.paused {
            return;
        }
        self.paused = paused;
        if let Some(p) = &self.player {
            let res = if paused { p.Pause() } else { p.Play() };
            if let Err(e) = res {
                log::debug(&format!("live wallpaper: {e}"));
            }
        }
    }

    /// Once the video is open, has Windows decode it at the size it takes
    /// on screen. Called on the app's own thread.
    pub fn fit_video(&mut self) {
        if self.sized {
            return;
        }
        let Some(p) = &self.player else {
            self.sized = true;
            return;
        };
        let natural = p.PlaybackSession().and_then(|s| Ok((s.NaturalVideoWidth()?, s.NaturalVideoHeight()?)));
        if let Ok((w, h)) = natural
            && w > 0
            && h > 0
        {
            let (sw, sh) = surface_size((w, h), self.screen, self.fit);
            if let Err(e) = p.SetSurfaceSize(windows::Foundation::Size { Width: sw, Height: sh }) {
                log::debug(&format!("live wallpaper size: {e}"));
            }
            self.sized = true;
        }
    }

    pub fn set_sound(&self, mute: bool, volume: f32) {
        if let Some(p) = &self.player {
            let _ = p.SetIsMuted(mute);
            let _ = p.SetVolume((volume / 100.0).clamp(0.0, 1.0) as f64);
        }
    }

    /// Our window still sits in the desktop: Explorer didn't restart.
    pub fn attached(&self) -> bool {
        unsafe { windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(self.hwnd)).as_bool() }
    }
}

impl Drop for LiveWall {
    fn drop(&mut self) {
        if let Some(p) = self.player.take() {
            let _ = p.Pause();
            let _ = p.Close();
        }
        unsafe {
            let _ = DestroyWindow(self.hwnd);
            // Windows draws the old wallpaper again.
            let _ = SystemParametersInfoW(SPI_SETDESKWALLPAPER, 0, Some(self.old_wallpaper.as_mut_ptr().cast()), SPIF_SENDCHANGE);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_video_is_decoded_at_the_size_it_takes_on_screen() {
        assert_eq!(surface_size((1920, 1080), (2560.0, 1440.0), LiveFit::Fill), (2560.0, 1440.0));
        assert_eq!(surface_size((3840, 2160), (1920.0, 1080.0), LiveFit::Fill), (1920.0, 1080.0));
        // A small video is not blown up past twice its size.
        assert_eq!(surface_size((640, 360), (3840.0, 2160.0), LiveFit::Fit), (1280.0, 720.0));
        assert_eq!(surface_size((1080, 1920), (1920.0, 1080.0), LiveFit::Stretch), (1920.0, 1080.0));
        assert_eq!(surface_size((0, 0), (1920.0, 1080.0), LiveFit::Fill).0 >= 1.0, true);
    }

    #[test]
    fn files_are_told_by_their_extension() {
        assert_eq!(kind_of(r"C:\v\Sea.MP4"), Some(Kind::Video));
        assert_eq!(kind_of(r"C:\v\a.webm"), Some(Kind::Video));
        assert_eq!(kind_of(r"C:\p\b.jpeg"), Some(Kind::Picture));
        assert_eq!(kind_of(r"C:\p\notes.txt"), None);
        assert_eq!(kind_of(r"C:\p\noext"), None);
    }

    #[test]
    fn fill_covers_fit_shows_all_and_stretch_takes_the_screen() {
        let (x, y, w, h) = fitted((1000.0, 500.0), (1920.0, 1080.0), LiveFit::Fill);
        assert!(w >= 1920.0 && h >= 1080.0 && x <= 0.0 && y <= 0.0);
        let (x, y, w, h) = fitted((1000.0, 500.0), (1920.0, 1080.0), LiveFit::Fit);
        assert!(w <= 1920.0 && h <= 1080.0 && x >= 0.0 && y >= 0.0);
        assert!((w / h - 2.0).abs() < 1e-3);
        assert_eq!(fitted((10.0, 10.0), (1920.0, 1080.0), LiveFit::Stretch), (0.0, 0.0, 1920.0, 1080.0));
    }
}
