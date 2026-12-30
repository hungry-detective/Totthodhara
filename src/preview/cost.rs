//! What a look at a file costs: memory, processor and graphics, for the page
//! in Settings. Only read while a preview is up, twice a second; the numbers
//! come straight from Windows and take no time themselves.
//!
//! The app has one process, so this is what the whole app uses more (memory)
//! or uses at all (processor, graphics) while the preview is up: never less
//! than the truth.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use windows::Wdk::Graphics::Direct3D::{D3DKMT_QUERYSTATISTICS, D3DKMT_QUERYSTATISTICS_0, D3DKMT_QUERYSTATISTICS_ADAPTER, D3DKMT_QUERYSTATISTICS_PROCESS_NODE, D3DKMT_QUERYSTATISTICS_QUERY_NODE, D3DKMTQueryStatistics};
use windows::Win32::Foundation::{FILETIME, LUID};
use windows::Win32::Graphics::Dxgi::{DXGI_MEMORY_SEGMENT_GROUP_LOCAL, DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL, DXGI_QUERY_VIDEO_MEMORY_INFO, IDXGIAdapter3, IDXGIDevice};
use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX};
use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
use windows::core::Interface;

use crate::render::device::RenderDevice;

const EVERY: Duration = Duration::from_millis(500);

/// The look that is open, or the last one.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Look {
    pub open: bool,
    pub secs: u32,
    /// The most memory it took (bytes), pictures on the graphics card too.
    pub memory: u64,
    /// Of the whole processor, and of the graphics' busiest part, on average.
    pub cpu: f32,
    pub gpu: f32,
    /// What the browser took that drew a web page and is gone again.
    pub browser: u64,
}

static LOOK: Mutex<Option<Look>> = Mutex::new(None);
/// Left by a browser: its memory (bytes) and processor time (100 ns).
static BROWSER: (AtomicU64, AtomicU64) = (AtomicU64::new(0), AtomicU64::new(0));

pub fn look() -> Option<Look> {
    LOOK.lock().ok().and_then(|l| *l)
}

/// A browser that drew a page has ended.
pub fn browser_took(memory: u64, cpu: u64) {
    BROWSER.0.fetch_max(memory, Ordering::Relaxed);
    BROWSER.1.fetch_add(cpu, Ordering::Relaxed);
}

/// The graphics card the app draws on.
struct Card {
    adapter: IDXGIAdapter3,
    luid: LUID,
    /// Its parts: drawing, copying, video.
    parts: u32,
}

impl Card {
    fn of(dev: &RenderDevice) -> Option<Card> {
        let adapter: IDXGIAdapter3 = unsafe { dev.d3d.cast::<IDXGIDevice>().ok()?.GetAdapter().ok()?.cast().ok()? };
        let luid = unsafe { adapter.GetDesc1().ok()?.AdapterLuid };
        let mut q = D3DKMT_QUERYSTATISTICS { Type: D3DKMT_QUERYSTATISTICS_ADAPTER, AdapterLuid: luid, ..unsafe { std::mem::zeroed() } };
        // SAFETY: for this question the answer is the adapter's; it only holds numbers.
        let parts = unsafe { D3DKMTQueryStatistics(&raw mut q).is_ok().then(|| q.QueryResult.AdapterInformation.NodeCount)? };
        Some(Card { adapter, luid, parts: parts.min(64) })
    }

    fn memory(&self) -> u64 {
        [DXGI_MEMORY_SEGMENT_GROUP_LOCAL, DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL]
            .into_iter()
            .map(|g| {
                let mut i = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
                unsafe { self.adapter.QueryVideoMemoryInfo(0, g, &mut i) }.map_or(0, |_| i.CurrentUsage)
            })
            .sum()
    }

    /// How long each part has worked for this process (100 ns).
    fn busy(&self) -> Vec<u64> {
        (0..self.parts)
            .map(|n| {
                let mut q = D3DKMT_QUERYSTATISTICS { Type: D3DKMT_QUERYSTATISTICS_PROCESS_NODE, AdapterLuid: self.luid, hProcess: unsafe { GetCurrentProcess() }, ..unsafe { std::mem::zeroed() } };
                q.Anonymous = D3DKMT_QUERYSTATISTICS_0 { QueryProcessNode: D3DKMT_QUERYSTATISTICS_QUERY_NODE { NodeId: n } };
                // SAFETY: as above, for a process and one part.
                unsafe { D3DKMTQueryStatistics(&raw mut q).is_ok().then(|| q.QueryResult.ProcessNodeInformation.RunningTime.max(0) as u64) }.unwrap_or(0)
            })
            .collect()
    }
}

fn own_memory() -> u64 {
    let mut m = PROCESS_MEMORY_COUNTERS_EX::default();
    let size = size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
    unsafe { GetProcessMemoryInfo(GetCurrentProcess(), (&raw mut m).cast(), size) }.map_or(0, |_| m.PrivateUsage as u64)
}

/// The processor time this process has had (100 ns).
fn own_cpu() -> u64 {
    let mut t = [FILETIME::default(); 4];
    let [a, b, kernel, user] = &mut t;
    let _ = unsafe { GetProcessTimes(GetCurrentProcess(), a, b, kernel, user) };
    let n = |t: &FILETIME| ((t.dwHighDateTime as u64) << 32) | t.dwLowDateTime as u64;
    n(kernel) + n(user)
}

/// `took` of `whole` as a percentage.
fn share(took: u64, whole: Duration, lanes: usize) -> f32 {
    let all = whole.as_nanos() as f32 / 100.0 * lanes.max(1) as f32;
    if all > 0.0 { (took as f32 / all * 100.0).clamp(0.0, 100.0) } else { 0.0 }
}

/// Counts one look, from before its file is read until it closes.
pub struct Meter {
    card: Option<Card>,
    started: Instant,
    read: Instant,
    memory: u64,
    cpu: u64,
    busy: Vec<u64>,
    most: u64,
}

impl Meter {
    pub fn start(dev: &RenderDevice) -> Meter {
        BROWSER.0.store(0, Ordering::Relaxed);
        BROWSER.1.store(0, Ordering::Relaxed);
        let card = Card::of(dev);
        let now = Instant::now();
        let m = Meter { memory: own_memory() + card.as_ref().map_or(0, Card::memory), cpu: own_cpu(), busy: card.as_ref().map(Card::busy).unwrap_or_default(), card, started: now, read: now, most: 0 };
        if let Ok(mut l) = LOOK.lock() {
            *l = Some(Look { open: true, ..Look::default() });
        }
        m
    }

    /// Reads again when it is time to.
    pub fn tick(&mut self) {
        if self.read.elapsed() >= EVERY {
            self.note(true);
        }
    }

    /// Reads now: a file has just come up, or the look is over.
    pub fn note(&mut self, open: bool) {
        self.read = Instant::now();
        let now = own_memory() + self.card.as_ref().map_or(0, Card::memory);
        self.most = self.most.max(now.saturating_sub(self.memory));
        let time = self.started.elapsed();
        let cpus = std::thread::available_parallelism().map_or(1, |n| n.get());
        let cpu = own_cpu().saturating_sub(self.cpu) + BROWSER.1.load(Ordering::Relaxed);
        let busy = self.card.as_ref().map(Card::busy).unwrap_or_default();
        let busiest = busy.iter().zip(&self.busy).map(|(n, b)| n.saturating_sub(*b)).max().unwrap_or(0);
        if let Ok(mut l) = LOOK.lock() {
            *l = Some(Look { open, secs: time.as_secs() as u32, memory: self.most, cpu: share(cpu, time, cpus), gpu: share(busiest, time, 1), browser: BROWSER.0.load(Ordering::Relaxed) });
        }
    }
}

impl Drop for Meter {
    fn drop(&mut self) {
        self.note(false);
    }
}

/// "0.4%", and never "0.0%" for something that did work.
pub fn percent(v: f32) -> String {
    match v {
        v if v <= 0.0 => "0%".into(),
        v if v < 0.1 => "< 0.1%".into(),
        v if v < 10.0 => format!("{v:.1}%"),
        v => format!("{v:.0}%"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_share_is_of_all_the_time_there_was() {
        // A second of work in two seconds on four processors.
        assert_eq!(share(10_000_000, Duration::from_secs(2), 4), 12.5);
        assert_eq!(share(5, Duration::ZERO, 4), 0.0);
    }

    #[test]
    fn small_shares_are_not_called_nothing() {
        assert_eq!([0.0, 0.03, 0.42, 9.96, 42.4].map(percent), ["0%", "< 0.1%", "0.4%", "10.0%", "42%"]);
    }

    #[test]
    fn this_process_has_memory_and_time() {
        assert!(own_memory() > 100_000);
        let before = own_cpu();
        let t = Instant::now();
        while t.elapsed() < Duration::from_millis(60) {}
        assert!(own_cpu() > before);
    }
}
