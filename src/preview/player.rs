//! A video or a sound that plays in the preview, by Windows' own player.
//!
//! The picture is a visual over the window's content; the controls under it
//! are drawn by the window. The player is only asked, from the UI thread:
//! its events come on threads of its own, and touching it there froze the
//! app once (see `livewall`).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use windows::Foundation::Numerics::{Vector2, Vector3};
use windows::Foundation::{Size, TimeSpan, TypedEventHandler, Uri};
use windows::Media::Core::MediaSource;
use windows::Media::Playback::{MediaPlaybackState, MediaPlayer, MediaPlayerSurface};
use windows::UI::Composition::{CompositionStretch, ContainerVisual, SpriteVisual};
use windows::core::{HSTRING, Result};

use crate::config::Rgba;
use crate::layout::RectF;
use crate::render::device::RenderDevice;
use crate::ui::painter::{Align, Painter, TextStyle};

pub const VIDEOS: [&str; 12] = ["mp4", "m4v", "mov", "mkv", "avi", "wmv", "webm", "mpg", "mpeg", "3gp", "mts", "m2ts"];
pub const SOUNDS: [&str; 9] = ["mp3", "m4a", "wav", "flac", "wma", "aac", "ogg", "opus", "aiff"];

/// The controls under the picture (DIP).
pub const BAR_H: f32 = 40.0;
const BUTTON: f32 = 32.0;
const TIME_W: f32 = 100.0;
const RADIUS: f32 = 10.0;

const GLYPH_PLAY: char = '\u{E768}';
const GLYPH_PAUSE: char = '\u{E769}';
const GLYPH_SOUND: char = '\u{E767}';
const GLYPH_MUTED: char = '\u{E74F}';

/// What there is to show of it now.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct State {
    /// Seconds.
    pub at: f32,
    pub len: f32,
    pub playing: bool,
    pub muted: bool,
    /// Windows can't play it.
    pub failed: bool,
}

pub struct Player {
    player: MediaPlayer,
    /// The picture, and what it hangs in; a sound has none.
    picture: Option<(MediaPlayerSurface, SpriteVisual, ContainerVisual)>,
    failed: Arc<AtomicBool>,
}

fn seconds(t: TimeSpan) -> f32 {
    (t.duration as f64 / 1e7) as f32
}

impl Player {
    /// Plays `path`; a video shows in `at` (DIP) of `parent`.
    pub fn start(dev: &RenderDevice, parent: &ContainerVisual, path: &str, at: Option<RectF>, scale: f32) -> Result<Player> {
        let url = super::web::address(path).ok_or_else(windows::core::Error::empty)?;
        let player = MediaPlayer::new()?;
        // A look at a file isn't music: it stays off the island.
        player.CommandManager()?.SetIsEnabled(false)?;
        let failed = Arc::new(AtomicBool::new(false));
        let mark = failed.clone();
        player.MediaFailed(&TypedEventHandler::new(move |_, _| {
            mark.store(true, Ordering::Relaxed);
            Ok(())
        }))?;
        player.SetSource(&MediaSource::CreateFromUri(&Uri::CreateUri(&HSTRING::from(url))?)?)?;
        let mut p = Player { player, picture: None, failed };
        if let Some(r) = at {
            let (w, h) = (r.w * scale, r.h * scale);
            // Without a size Windows decodes small, which looks blurry.
            p.player.SetSurfaceSize(Size { Width: w, Height: h })?;
            let surface = p.player.GetSurface(&dev.compositor)?;
            let c = &dev.compositor;
            let brush = c.CreateSurfaceBrushWithSurface(&surface.CompositionSurface()?)?;
            brush.SetStretch(CompositionStretch::Uniform)?;
            let sprite = c.CreateSpriteVisual()?;
            sprite.SetBrush(&brush)?;
            let geo = c.CreateRoundedRectangleGeometry()?;
            geo.SetCornerRadius(Vector2 { x: RADIUS * scale, y: RADIUS * scale })?;
            geo.SetSize(Vector2 { x: w, y: h })?;
            sprite.SetClip(&c.CreateGeometricClipWithGeometry(&geo)?)?;
            sprite.SetOffset(Vector3 { x: (r.x * scale).round(), y: (r.y * scale).round(), z: 0.0 })?;
            sprite.SetSize(Vector2 { x: w, y: h })?;
            parent.Children()?.InsertAtTop(&sprite)?;
            p.picture = Some((surface, sprite, parent.clone()));
        }
        p.player.Play()?;
        Ok(p)
    }

    pub fn state(&self) -> State {
        let read = || -> Result<State> {
            let s = self.player.PlaybackSession()?;
            Ok(State {
                at: seconds(s.Position()?),
                len: seconds(s.NaturalDuration()?),
                playing: matches!(s.PlaybackState()?, MediaPlaybackState::Playing | MediaPlaybackState::Opening | MediaPlaybackState::Buffering),
                muted: self.player.IsMuted()?,
                failed: self.failed.load(Ordering::Relaxed),
            })
        };
        read().unwrap_or_default()
    }

    /// Plays or pauses; at its end, from the start again.
    pub fn toggle(&self) {
        let s = self.state();
        let _ = if s.playing {
            self.player.Pause()
        } else {
            if s.len > 0.0 && s.at >= s.len - 0.2 {
                self.seek(0.0);
            }
            self.player.Play()
        };
    }

    pub fn mute(&self) {
        let _ = self.player.SetIsMuted(!self.state().muted);
    }

    /// Goes to a part of its length, 0 to 1.
    pub fn seek(&self, part: f32) {
        let to = (self.state().len * part.clamp(0.0, 1.0)) as f64 * 1e7;
        let _ = self.player.PlaybackSession().and_then(|s| s.SetPosition(TimeSpan { duration: to as i64 }));
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        let _ = self.player.Pause();
        if let Some((_, sprite, parent)) = &self.picture {
            let _ = parent.Children().and_then(|c| c.Remove(sprite));
        }
        // Lets go of the file too.
        let _ = self.player.Close();
    }
}

/// Play, the line, and the sound's button in the controls `bar`.
pub fn parts(bar: RectF) -> (RectF, RectF, RectF) {
    let y = bar.y + (bar.h - BUTTON) / 2.0;
    let play = RectF { x: bar.x, y, w: BUTTON, h: BUTTON };
    let sound = RectF { x: bar.x + bar.w - BUTTON, ..play };
    let x = play.x + BUTTON + 10.0;
    (play, RectF { x, y, w: (sound.x - TIME_W - x).max(20.0), h: BUTTON }, sound)
}

/// How far along the line `x` is, 0 to 1.
pub fn part_at(line: RectF, x: f32) -> f32 {
    ((x - line.x) / line.w).clamp(0.0, 1.0)
}

/// "1:05", or "1:01:05" for a long one.
fn clock(s: f32) -> String {
    let s = s.max(0.0) as u32;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

pub fn draw(p: &mut Painter, bar: RectF, s: State) {
    let theme = p.theme.clone();
    if s.failed {
        let st = TextStyle { size: 12.5, color: theme.subtext, align: Align::Center, ..TextStyle::default() };
        p.text(crate::i18n::tr("Windows can't play this file here; it may open in another app"), bar, &st);
        return;
    }
    let (play, line, sound) = parts(bar);
    let faint = |a| Rgba(theme.text.0, theme.text.1, theme.text.2, a);
    p.round_rect(play, BUTTON / 2.0, faint(0x18));
    p.icon(if s.playing { GLYPH_PAUSE } else { GLYPH_PLAY }, play, 13.0, theme.text);
    let track = RectF { y: line.y + line.h / 2.0 - 2.0, h: 4.0, ..line };
    p.round_rect(track, 2.0, faint(0x30));
    let done = if s.len > 0.0 { (s.at / s.len).clamp(0.0, 1.0) } else { 0.0 };
    p.round_rect(RectF { w: (track.w * done).max(4.0), ..track }, 2.0, theme.accent);
    p.round_rect(RectF { x: line.x + line.w * done - 6.0, y: line.y + line.h / 2.0 - 6.0, w: 12.0, h: 12.0 }, 6.0, theme.accent);
    let st = TextStyle { size: 11.5, color: theme.subtext, align: Align::Center, ..TextStyle::default() };
    p.text(&format!("{} / {}", clock(s.at), clock(s.len)), RectF { x: line.x + line.w + 4.0, w: TIME_W - 4.0, ..line }, &st);
    p.icon(if s.muted { GLYPH_MUTED } else { GLYPH_SOUND }, sound, 14.0, theme.text);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_controls_stand_beside_each_other() {
        let (play, line, sound) = parts(RectF { x: 12.0, y: 100.0, w: 400.0, h: BAR_H });
        assert!(play.x + play.w < line.x && line.x + line.w + TIME_W <= sound.x && sound.x + sound.w <= 412.0);
        assert_eq!((part_at(line, line.x - 50.0), part_at(line, line.x + line.w / 2.0), part_at(line, 9999.0)), (0.0, 0.5, 1.0));
    }

    #[test]
    fn times_read_as_on_a_player() {
        assert_eq!((clock(0.4).as_str(), clock(65.9).as_str(), clock(3665.0).as_str()), ("0:00", "1:05", "1:01:05"));
    }
}
