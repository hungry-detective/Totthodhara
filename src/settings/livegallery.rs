//! The live wallpaper page's gallery: the videos and pictures of a chosen
//! folder as tiles. Windows' thumbnails are read on a thread of their own;
//! the tile under the pointer plays its video, muted, in a small visual over
//! it; a click makes it the wallpaper.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows::Foundation::Numerics::{Vector2, Vector3};
use windows::Foundation::Uri;
use windows::Media::Core::MediaSource;
use windows::Media::Playback::{MediaPlayer, MediaPlayerSurface};
use windows::UI::Composition::{CompositionStretch, ContainerVisual, SpriteVisual};
use windows::Win32::Graphics::Direct2D::ID2D1Bitmap1;
use windows::core::{HSTRING, Result};

use crate::layout::RectF;
use crate::log;
use crate::render::device::RenderDevice;
use crate::ui::painter::Painter;

/// At most this many files show.
pub const MOST: usize = 60;
const TILE_MIN_W: f32 = 150.0;
pub const GAP: f32 = 10.0;
const NAME_H: f32 = 20.0;
/// Thumbnails are asked for at this size (px).
const THUMB_PX: i32 = 256;
/// The folder is read again after this long.
const STALE: Duration = Duration::from_secs(3);

const VIDEOS: [&str; 7] = ["mp4", "m4v", "mov", "avi", "wmv", "webm", "mkv"];
const PICTURES: [&str; 6] = ["png", "jpg", "jpeg", "bmp", "gif", "webp"];

pub fn is_video(path: &str) -> bool {
    ext_in(path, &VIDEOS)
}

fn ext_in(path: &str, list: &[&str]) -> bool {
    std::path::Path::new(path).extension().and_then(|e| e.to_str()).is_some_and(|e| list.iter().any(|x| x.eq_ignore_ascii_case(e)))
}

/// The files of `names` a live wallpaper can show, sorted by name.
pub fn usable(mut names: Vec<String>) -> Vec<String> {
    names.retain(|n| ext_in(n, &VIDEOS) || ext_in(n, &PICTURES));
    names.sort_by_key(|n| n.to_lowercase());
    names.truncate(MOST);
    names
}

thread_local! {
    /// The folder last read: its name, when, and its files (full paths).
    static LISTED: RefCell<Option<(String, Instant, Vec<String>)>> = const { RefCell::new(None) };
    static BITMAPS: RefCell<HashMap<String, ID2D1Bitmap1>> = RefCell::new(HashMap::new());
}

/// Thumbnails made on the thread, waiting to become bitmaps.
static MADE: Mutex<Vec<(String, Option<(u32, u32, Vec<u8>)>)>> = Mutex::new(Vec::new());
/// Asked for and not yet made.
static ASKED: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// The folder's files, read again when stale.
pub fn files(folder: &str) -> Vec<String> {
    if folder.is_empty() {
        return Vec::new();
    }
    LISTED.with(|l| {
        let mut l = l.borrow_mut();
        if let Some((f, at, list)) = &*l
            && f == folder
            && at.elapsed() < STALE
        {
            return list.clone();
        }
        let names: Vec<String> = std::fs::read_dir(folder)
            .map(|d| d.filter_map(|e| e.ok()).filter(|e| e.file_type().is_ok_and(|t| t.is_file())).map(|e| e.path().to_string_lossy().into_owned()).collect())
            .unwrap_or_default();
        let list = usable(names);
        *l = Some((folder.to_string(), Instant::now(), list.clone()));
        list
    })
}

/// Columns and tile size (DIP) for a gallery `w` wide.
pub fn layout(w: f32) -> (usize, f32, f32) {
    let cols = (((w + GAP) / (TILE_MIN_W + GAP)).floor() as usize).max(1);
    let tw = (w - GAP * (cols - 1) as f32) / cols as f32;
    (cols, tw, tw * 9.0 / 16.0)
}

/// How tall the gallery of `n` files is, `w` wide.
pub fn height(n: usize, w: f32) -> f32 {
    if n == 0 {
        return 0.0;
    }
    let (cols, _, th) = layout(w);
    let rows = n.div_ceil(cols);
    rows as f32 * (th + NAME_H + GAP)
}

/// Draws the tiles from (x, y), `w` wide; each tile's rect and file.
pub fn draw(p: &mut Painter, files: &[String], chosen: &str, x: f32, y: f32, w: f32, out: &mut Vec<(RectF, String)>) {
    let (cols, tw, th) = layout(w);
    take_made(p);
    let theme = p.theme.clone();
    let mut want = Vec::new();
    for (i, f) in files.iter().enumerate() {
        let (c, r) = (i % cols, i / cols);
        let tile = RectF { x: x + c as f32 * (tw + GAP), y: y + r as f32 * (th + NAME_H + GAP), w: tw, h: th };
        p.round_rect(tile, 10.0, crate::config::Rgba(theme.text.0, theme.text.1, theme.text.2, 0x14));
        match BITMAPS.with(|b| b.borrow().get(f).cloned()) {
            Some(bmp) => p.image(&bmp, tile, 10.0),
            None => {
                let glyph = if is_video(f) { '\u{E714}' } else { '\u{EB9F}' };
                p.icon(glyph, tile, 22.0, theme.subtext);
                want.push(f.clone());
            }
        }
        if f.eq_ignore_ascii_case(chosen) {
            p.round_rect_stroke(tile, 10.0, 2.5, theme.accent);
        }
        let name = std::path::Path::new(f).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let st = crate::ui::painter::TextStyle { size: 12.0, color: theme.subtext, ..Default::default() };
        p.text(&name, RectF { x: tile.x + 2.0, y: tile.y + th + 2.0, w: tw - 4.0, h: 16.0 }, &st);
        out.push((RectF { h: th + NAME_H, ..tile }, f.clone()));
    }
    ask(want);
}

/// Bitmaps from thumbnails the thread has made.
fn take_made(p: &Painter) {
    let made: Vec<_> = MADE.lock().map(|mut m| std::mem::take(&mut *m)).unwrap_or_default();
    for (f, px) in made {
        if let Some((w, h, px)) = px
            && let Some(bmp) = p.bitmap_from(w, h, &px)
        {
            BITMAPS.with(|b| b.borrow_mut().insert(f, bmp));
        }
    }
}

/// Thumbnails still to come: the window draws again until there are none.
pub fn waiting() -> bool {
    ASKED.lock().is_ok_and(|a| !a.is_empty()) || MADE.lock().is_ok_and(|m| !m.is_empty())
}

fn ask(files: Vec<String>) {
    let new: Vec<String> = {
        let Ok(mut asked) = ASKED.lock() else { return };
        let new: Vec<String> = files.into_iter().filter(|f| !asked.contains(f)).collect();
        asked.extend(new.iter().cloned());
        new
    };
    if new.is_empty() {
        return;
    }
    std::thread::spawn(move || {
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
        }
        for f in new {
            let px = crate::taskbar::icons::thumbnail_pixels(&f, THUMB_PX).ok();
            if let Ok(mut m) = MADE.lock() {
                m.push((f.clone(), px));
            }
            if let Ok(mut a) = ASKED.lock() {
                a.retain(|x| *x != f);
            }
        }
    });
}

/// Windows' folder picker.
pub fn pick_folder(owner: windows::Win32::Foundation::HWND, title: &str) -> Option<String> {
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree};
    use windows::Win32::UI::Shell::{FOS_PICKFOLDERS, FileOpenDialog, IFileOpenDialog, SIGDN_FILESYSPATH};
    unsafe {
        let dlg: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let opts = dlg.GetOptions().ok()?;
        let _ = dlg.SetOptions(opts | FOS_PICKFOLDERS);
        let _ = dlg.SetTitle(&HSTRING::from(title));
        dlg.Show(Some(owner)).ok()?;
        let item = dlg.GetResult().ok()?;
        let p = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s
    }
}

/// A video playing over its tile while the pointer is on it.
pub struct Preview {
    pub file: String,
    player: MediaPlayer,
    _surface: MediaPlayerSurface,
    sprite: SpriteVisual,
    parent: ContainerVisual,
}

impl Preview {
    /// Plays `file` over `tile` (DIP), muted, in a visual under `parent`.
    pub fn start(dev: &RenderDevice, parent: &ContainerVisual, file: &str, tile: RectF, scale: f32) -> Result<Preview> {
        let player = MediaPlayer::new()?;
        player.CommandManager()?.SetIsEnabled(false)?;
        player.SetIsLoopingEnabled(true)?;
        player.SetIsMuted(true)?;
        let uri = Uri::CreateUri(&HSTRING::from(format!("file:///{}", file.replace('\\', "/"))))?;
        player.SetSource(&MediaSource::CreateFromUri(&uri)?)?;
        let (w, h) = (tile.w * scale, tile.h * scale);
        player.SetSurfaceSize(windows::Foundation::Size { Width: w * 2.0, Height: h * 2.0 })?;
        let surface = player.GetSurface(&dev.compositor)?;
        let c = &dev.compositor;
        let brush = c.CreateSurfaceBrushWithSurface(&surface.CompositionSurface()?)?;
        brush.SetStretch(CompositionStretch::UniformToFill)?;
        brush.SetHorizontalAlignmentRatio(0.5)?;
        brush.SetVerticalAlignmentRatio(0.5)?;
        let sprite = c.CreateSpriteVisual()?;
        sprite.SetBrush(&brush)?;
        let geo = c.CreateRoundedRectangleGeometry()?;
        geo.SetCornerRadius(Vector2 { x: 10.0 * scale, y: 10.0 * scale })?;
        geo.SetSize(Vector2 { x: w, y: h })?;
        sprite.SetClip(&c.CreateGeometricClipWithGeometry(&geo)?)?;
        parent.Children()?.InsertAtTop(&sprite)?;
        let p = Preview { file: file.to_string(), player, _surface: surface, sprite, parent: parent.clone() };
        p.place(tile, scale)?;
        p.player.Play()?;
        Ok(p)
    }

    /// Follows its tile as the page scrolls.
    pub fn place(&self, tile: RectF, scale: f32) -> Result<()> {
        self.sprite.SetOffset(Vector3 { x: (tile.x * scale).round(), y: (tile.y * scale).round(), z: 0.0 })?;
        self.sprite.SetSize(Vector2 { x: tile.w * scale, y: tile.h * scale })
    }
}

impl Drop for Preview {
    fn drop(&mut self) {
        let _ = self.player.Pause();
        if let Ok(children) = self.parent.Children()
            && let Err(e) = children.Remove(&self.sprite)
        {
            log::debug(&format!("preview remove failed: {e}"));
        }
        let _ = self.player.Close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_videos_and_pictures_show_sorted_by_name() {
        let got = usable(vec!["b.MP4".into(), "notes.txt".into(), "A.jpg".into(), "c.webm".into(), "x".into()]);
        assert_eq!(got, vec!["A.jpg", "b.MP4", "c.webm"]);
        assert!(is_video("b.MP4") && !is_video("A.jpg"));
    }

    #[test]
    fn tiles_fill_the_width_at_sixteen_by_nine() {
        let (cols, tw, th) = layout(640.0);
        assert!(cols >= 3);
        assert!((cols as f32 * tw + (cols - 1) as f32 * GAP - 640.0).abs() < 0.01);
        assert!((th - tw * 9.0 / 16.0).abs() < 0.01);
        assert_eq!(height(0, 640.0), 0.0);
    }
}
