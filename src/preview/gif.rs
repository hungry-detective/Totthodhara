//! A GIF that moves. Its frames are made one at a time on a thread of its
//! own, each when it is due: a long one kept whole would take hundreds of
//! megabytes. The thread ends with the preview.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::GENERIC_READ;
use windows::Win32::Graphics::Imaging::{IWICBitmapDecoder, IWICBitmapSource, IWICImagingFactory, IWICMetadataQueryReader, WICDecodeMetadataCacheOnDemand};
use windows::Win32::System::Com::StructuredStorage::{PROPVARIANT, PropVariantToUInt16};
use windows::core::{HSTRING, Interface, PCWSTR, Result, w};

use super::content::{Pixels, lay_on_paper, paper_for};
use crate::log;
use crate::render::picture;

/// Larger ones stand still.
const MOST_PX: u32 = 4096 * 2304;
/// A frame in no time at all is meant to be shown this long, as browsers do.
const HURRY: Duration = Duration::from_millis(20);
const USUAL: Duration = Duration::from_millis(100);

/// A part of the picture (px).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Part {
    x: u32,
    y: u32,
    w: u32,
    h: u32,
}

/// What a frame leaves for the next one.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Leaves {
    Itself,
    /// Its part empty.
    Nothing,
    /// What was there before it.
    Before,
}

pub struct Gif {
    wic: IWICImagingFactory,
    decoder: IWICBitmapDecoder,
    pub frames: u32,
    size: (u32, u32),
    canvas: Vec<u8>,
    before: Vec<u8>,
    last: (Leaves, Part),
    next: u32,
}

fn number(meta: &Result<IWICMetadataQueryReader>, name: PCWSTR) -> Option<u32> {
    let mut v = PROPVARIANT::default();
    unsafe {
        meta.as_ref().ok()?.GetMetadataByName(name, &mut v).ok()?;
        PropVariantToUInt16(&v).ok().map(u32::from)
    }
}

/// How long a frame shows, from the hundredths its file says.
fn lasts(hundredths: u32) -> Duration {
    let d = Duration::from_millis(hundredths as u64 * 10);
    if d < HURRY { USUAL } else { d }
}

/// Calls `each` with the rows of `at` that are inside a picture of `size`:
/// where the row starts in it, where in the part, and how many bytes.
fn rows(size: (u32, u32), at: Part, mut each: impl FnMut(usize, usize, usize)) {
    let w = at.w.min(size.0.saturating_sub(at.x)) as usize * 4;
    for r in 0..at.h.min(size.1.saturating_sub(at.y)) {
        each(((at.y + r) * size.0 + at.x) as usize * 4, (r * at.w) as usize * 4, w);
    }
}

/// Puts a frame's pixels over the picture; see-through ones leave it.
fn lay(canvas: &mut [u8], size: (u32, u32), px: &[u8], at: Part) {
    rows(size, at, |to, from, n| {
        for (c, p) in canvas[to..to + n].chunks_exact_mut(4).zip(px[from..from + n].chunks_exact(4)) {
            if p[3] != 0 {
                c.copy_from_slice(p);
            }
        }
    });
}

impl Gif {
    pub fn open(path: &str) -> Result<Gif> {
        let wic = picture::factory()?;
        unsafe {
            let decoder = wic.CreateDecoderFromFilename(&HSTRING::from(Path::new(path)), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand)?;
            let frames = decoder.GetFrameCount()?;
            let meta = decoder.GetMetadataQueryReader();
            let own = |n| number(&meta, n).filter(|v| *v > 0);
            let size = match (own(w!("/logscrdesc/Width")), own(w!("/logscrdesc/Height"))) {
                (Some(w), Some(h)) => (w, h),
                _ => picture::size(&decoder.GetFrame(0)?.cast()?)?,
            };
            if size.0 * size.1 > MOST_PX {
                return Err(windows::core::Error::new(windows::Win32::Foundation::E_OUTOFMEMORY, "too large to play"));
            }
            let canvas = vec![0; (size.0 * size.1 * 4) as usize];
            Ok(Gif { wic, decoder, frames, size, canvas, before: Vec::new(), last: (Leaves::Itself, Part::default()), next: 0 })
        }
    }

    /// Makes the next frame, and says how long it shows. After the last one
    /// it starts again.
    pub fn step(&mut self) -> Result<Duration> {
        if self.next == 0 {
            self.canvas.fill(0);
        } else {
            match self.last {
                (Leaves::Itself, _) => {}
                (Leaves::Nothing, at) => rows(self.size, at, |to, _, n| self.canvas[to..to + n].fill(0)),
                (Leaves::Before, _) => self.canvas.copy_from_slice(&self.before),
            }
        }
        let frame = unsafe { self.decoder.GetFrame(self.next)? };
        let meta = unsafe { frame.GetMetadataQueryReader() };
        let source: IWICBitmapSource = frame.cast()?;
        let (w, h, px) = picture::pixels(&self.wic, &source, u32::MAX)?;
        let at = Part { x: number(&meta, w!("/imgdesc/Left")).unwrap_or(0), y: number(&meta, w!("/imgdesc/Top")).unwrap_or(0), w, h };
        let leaves = match number(&meta, w!("/grctlext/Disposal")) {
            Some(2) => Leaves::Nothing,
            Some(3) => Leaves::Before,
            _ => Leaves::Itself,
        };
        if leaves == Leaves::Before {
            self.before.clone_from(&self.canvas);
        }
        lay(&mut self.canvas, self.size, &px, at);
        self.last = (leaves, at);
        self.next = (self.next + 1) % self.frames.max(1);
        Ok(lasts(number(&meta, w!("/grctlext/Delay")).unwrap_or(0)))
    }

    pub fn pixels(&self) -> Pixels {
        Pixels { size: self.size, data: self.canvas.clone() }
    }
}

/// A GIF playing; it stops when this goes.
pub struct Moving {
    stop: Arc<AtomicBool>,
    /// A frame is on its way and hasn't been drawn: the next isn't sent.
    under_way: Arc<AtomicBool>,
}

impl Moving {
    /// Plays the GIF in `path`, giving each frame to `show`. Nothing comes
    /// from one that has a single frame.
    pub fn start(path: String, show: impl Fn(Pixels) + Send + 'static) -> Moving {
        let m = Moving { stop: Arc::default(), under_way: Arc::default() };
        let (stop, under_way) = (m.stop.clone(), m.under_way.clone());
        crate::net::spawn("preview-gif", move || {
            if let Err(e) = play(&path, &stop, &under_way, show) {
                log::debug(&format!("preview: a gif stopped: {e}"));
            }
        });
        m
    }

    pub fn drawn(&self) {
        self.under_way.store(false, Ordering::Relaxed);
    }
}

impl Drop for Moving {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn play(path: &str, stop: &AtomicBool, under_way: &AtomicBool, show: impl Fn(Pixels)) -> Result<()> {
    let mut gif = Gif::open(path)?;
    if gif.frames < 2 {
        return Ok(());
    }
    let mut due = Instant::now();
    // The first one is up already.
    due += gif.step()?;
    let paper = paper_for(&gif.pixels());
    loop {
        let lasts = gif.step()?;
        while let Some(left) = due.checked_duration_since(Instant::now()).filter(|d| !d.is_zero()) {
            if stop.load(Ordering::Relaxed) {
                return Ok(());
            }
            std::thread::sleep(left.min(Duration::from_millis(100)));
        }
        if stop.load(Ordering::Relaxed) {
            return Ok(());
        }
        if !under_way.swap(true, Ordering::Relaxed) {
            let mut px = gif.pixels();
            lay_on_paper(&mut px, paper);
            show(px);
        }
        // Too slow for its own pace: go on from here, don't race after it.
        due = due.max(Instant::now() - HURRY) + lasts;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2 × 1: red; then blue on the right only, for 50 ms, which leaves nothing.
    const TWO: &[u8] = &[
        b'G', b'I', b'F', b'8', b'9', b'a', 2, 0, 1, 0, 0x91, 0, 0, // screen, 4 colours
        255, 0, 0, 0, 0, 255, 0, 255, 0, 0, 0, 0, // red, blue, green, black
        0x21, 0xF9, 4, 0, 0, 0, 0, 0, // no delay
        0x2C, 0, 0, 0, 0, 2, 0, 1, 0, 0, 2, 2, 0x04, 0x0A, 0, // red red
        0x21, 0xF9, 4, 0x08, 5, 0, 0, 0, // 50 ms, leaves nothing
        0x2C, 1, 0, 0, 0, 1, 0, 1, 0, 0, 2, 2, 0x4C, 0x01, 0, // blue
        0x3B,
    ];

    #[test]
    fn frames_go_over_each_other_and_leave_what_they_say() {
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        let file = std::env::temp_dir().join(format!("np-two-{}.gif", std::process::id()));
        std::fs::write(&file, TWO).unwrap();
        let mut g = Gif::open(&file.to_string_lossy()).expect("a gif");
        assert_eq!((g.frames, g.size), (2, (2, 1)));
        let (red, blue) = ([0, 0, 255, 255], [255, 0, 0, 255]);
        assert_eq!(g.step().unwrap(), USUAL, "no time said");
        assert_eq!(g.canvas, [red, red].concat());
        assert_eq!(g.step().unwrap(), Duration::from_millis(50));
        assert_eq!(g.canvas, [red, blue].concat(), "only its own part");
        g.step().unwrap();
        assert_eq!(g.canvas, [red, red].concat(), "from the start again");
        drop(g);
        let _ = std::fs::remove_file(&file);
    }

    #[test]
    fn a_part_that_reaches_outside_is_cut() {
        let mut canvas = vec![0; 2 * 2 * 4];
        lay(&mut canvas, (2, 2), &[9; 3 * 3 * 4], Part { x: 1, y: 1, w: 3, h: 3 });
        assert_eq!(canvas[..12], [0; 12]);
        assert_eq!(canvas[12..], [9; 4]);
    }

    #[test]
    fn see_through_pixels_leave_what_is_there() {
        let mut canvas = vec![7; 8];
        lay(&mut canvas, (2, 1), &[0, 0, 0, 0, 1, 2, 3, 255], Part { x: 0, y: 0, w: 2, h: 1 });
        assert_eq!(canvas, [7, 7, 7, 7, 1, 2, 3, 255]);
    }
}
