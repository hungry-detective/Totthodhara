//! CPU, memory and network use for the shelf bar, sampled once a second on
//! a thread of its own while the bar shows a meter (from Totthodhara 2).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::FILETIME;
use windows::Win32::NetworkManagement::IpHelper::{FreeMibTable, GetIfTable2, MIB_IF_TABLE2};
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::GetSystemTimes;

use crate::events::{AppEvent, EventSender};

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Sample {
    /// Percent.
    pub cpu: u8,
    pub ram: u8,
    /// KB per second.
    pub up: f64,
    pub down: f64,
}

/// Adapters that only pass on what a real one carries: counting them too
/// would count it twice.
const NOT_REAL: &[&str] = &["filter driver", "miniport", "lightweight filter", "wfp", "qos packet scheduler", "virtual wifi", "wi-fi direct", "tunnel"];

/// Ethernet (6) and Wi-Fi (71) adapters that are up.
const ETHERNET: u32 = 6;
const WIFI: u32 = 71;

fn wide(w: &[u16]) -> String {
    let end = w.iter().position(|&c| c == 0).unwrap_or(w.len());
    String::from_utf16_lossy(&w[..end])
}

/// Bytes received and sent by the real adapters so far.
fn net_totals() -> Option<(u64, u64)> {
    unsafe {
        let mut table: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
        if GetIfTable2(&mut table).is_err() || table.is_null() {
            return None;
        }
        let t = &*table;
        let rows = std::slice::from_raw_parts(t.Table.as_ptr(), t.NumEntries as usize);
        let (mut rx, mut tx) = (0u64, 0u64);
        for r in rows {
            if (r.Type != ETHERNET && r.Type != WIFI) || r.OperStatus.0 != 1 {
                continue;
            }
            // Bit 1: a filter interface.
            if r.InterfaceAndOperStatusFlags._bitfield & 0b10 != 0 {
                continue;
            }
            let name = format!("{} {}", wide(&r.Description), wide(&r.Alias)).to_lowercase();
            if NOT_REAL.iter().any(|k| name.contains(k)) {
                continue;
            }
            rx += r.InOctets;
            tx += r.OutOctets;
        }
        FreeMibTable(table as *const _);
        Some((rx, tx))
    }
}

fn ticks(f: FILETIME) -> u64 {
    ((f.dwHighDateTime as u64) << 32) | f.dwLowDateTime as u64
}

/// Idle, kernel (which includes idle) and user time so far.
fn system_times() -> (u64, u64, u64) {
    let (mut idle, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default());
    unsafe {
        let _ = GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user));
    }
    (ticks(idle), ticks(kernel), ticks(user))
}

fn memory_load() -> u8 {
    let mut m = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    unsafe {
        let _ = GlobalMemoryStatusEx(&mut m);
    }
    m.dwMemoryLoad.min(100) as u8
}

/// Percent of the processor used between two `system_times`.
pub fn cpu_percent(before: (u64, u64, u64), now: (u64, u64, u64)) -> u8 {
    let idle = now.0.saturating_sub(before.0) as f64;
    let total = (now.1.saturating_sub(before.1) + now.2.saturating_sub(before.2)) as f64;
    if total <= 0.0 { 0 } else { ((1.0 - idle / total) * 100.0).clamp(0.0, 100.0).round() as u8 }
}

/// Up and down speed in one unit, so neither jumps when the other changes.
pub fn format_pair(up_kb: f64, down_kb: f64) -> (String, String) {
    if up_kb.max(down_kb) >= 1024.0 {
        (format!("{:.1} MB/s", up_kb / 1024.0), format!("{:.1} MB/s", down_kb / 1024.0))
    } else {
        (format!("{:.1} KB/s", up_kb), format!("{:.1} KB/s", down_kb))
    }
}

/// The sampling thread; it ends when this is dropped.
pub struct Meters {
    run: Arc<AtomicBool>,
}

impl Meters {
    pub fn start(tx: &EventSender) -> Meters {
        let run = Arc::new(AtomicBool::new(true));
        let (going, tx) = (run.clone(), tx.clone());
        crate::net::spawn("meters", move || {
            let mut cpu_was = system_times();
            let mut net_was = net_totals().unwrap_or_default();
            let mut at = Instant::now();
            while going.load(SeqCst) {
                std::thread::sleep(Duration::from_secs(1));
                let cpu_now = system_times();
                let net_now = net_totals().unwrap_or(net_was);
                let secs = at.elapsed().as_secs_f64().max(0.001);
                at = Instant::now();
                let rate = |a: u64, b: u64| (a.saturating_sub(b) as f64 / 1024.0 / secs * 10.0).round() / 10.0;
                let s = Sample { cpu: cpu_percent(cpu_was, cpu_now), ram: memory_load(), up: rate(net_now.1, net_was.1), down: rate(net_now.0, net_was.0) };
                cpu_was = cpu_now;
                net_was = net_now;
                if going.load(SeqCst) {
                    tx.send(AppEvent::Meters(s));
                }
            }
        });
        Meters { run }
    }
}

impl Drop for Meters {
    fn drop(&mut self) {
        self.run.store(false, SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_processor_is_busy_for_the_time_it_was_not_idle() {
        // 100 ticks passed, 25 of them idle.
        assert_eq!(cpu_percent((0, 0, 0), (25, 60, 40)), 75);
        assert_eq!(cpu_percent((5, 5, 5), (5, 5, 5)), 0, "no time passed");
    }

    #[test]
    fn both_speeds_share_one_unit() {
        assert_eq!(format_pair(12.0, 2048.0), ("0.0 MB/s".into(), "2.0 MB/s".into()));
        assert_eq!(format_pair(12.0, 30.5), ("12.0 KB/s".into(), "30.5 KB/s".into()));
    }
}
