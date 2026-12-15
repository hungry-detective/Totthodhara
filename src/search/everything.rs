//! Files by name from Everything (voidtools), when it runs: it knows every
//! file on the PC's NTFS drives at once, much faster than Windows' index.
//! Asked through the messages Everything offers other programs, so no DLL
//! is loaded; without it, Windows' index answers. When the user asks,
//! it is installed by winget, Windows' own installer, from voidtools.

use std::cell::RefCell;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WAIT_TIMEOUT, WPARAM};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::w;

/// "Query, version 2" and what it asks for: full paths, newest first.
const COPYDATA_QUERY2: usize = 18;
const REQUEST_FULL_PATH: u32 = 0x0000_0004;
const SORT_DATE_MODIFIED_DESC: u32 = 14;
/// How long Everything may take before Windows' index is asked instead.
const WAIT: Duration = Duration::from_millis(1500);

/// Settings may say not to ask it.
static ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

pub fn set_on(on: bool) {
    ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Whether Settings lets it be asked.
pub fn wanted() -> bool {
    ON.load(std::sync::atomic::Ordering::Relaxed)
}

/// Where its downloads are, when winget can't install it.
const DOWNLOADS: &str = "https://www.voidtools.com/downloads/";

/// What this PC has of Everything.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Have {
    Running,
    /// Being installed or started, on the user's word.
    Getting,
    /// Installed but not running.
    Installed,
    Missing,
}

static GETTING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn running() -> bool {
    unsafe { FindWindowW(w!("EVERYTHING_TASKBAR_NOTIFICATION"), None) }.is_ok()
}

/// Everything's program, where its installer puts it.
pub fn installed() -> Option<std::path::PathBuf> {
    let mut dirs: Vec<std::path::PathBuf> = ["ProgramW6432", "ProgramFiles", "ProgramFiles(x86)"].iter().filter_map(std::env::var_os).map(|d| std::path::PathBuf::from(d).join("Everything")).collect();
    if let Some(d) = std::env::var_os("LOCALAPPDATA") {
        dirs.push(std::path::PathBuf::from(d).join("Programs").join("Everything"));
    }
    dirs.into_iter().map(|d| d.join("Everything.exe")).find(|p| p.is_file())
}

pub fn have() -> Have {
    if running() {
        Have::Running
    } else if GETTING.load(std::sync::atomic::Ordering::Relaxed) {
        Have::Getting
    } else if installed().is_some() {
        Have::Installed
    } else {
        Have::Missing
    }
}

/// On the user's click: installs Everything with winget in a window of its
/// own (where winget asks its questions), then starts it. Without winget,
/// or when that fails, voidtools' download page opens instead.
pub fn get() {
    if GETTING.swap(true, std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    std::thread::spawn(|| {
        if let Err(e) = get_it() {
            crate::log::debug(&format!("everything: {e}"));
            open_downloads();
        }
        GETTING.store(false, std::sync::atomic::Ordering::Relaxed);
    });
}

fn get_it() -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    if installed().is_none() {
        // A console of its own, so the user sees it work and answers it.
        const CREATE_NEW_CONSOLE: u32 = 0x10;
        std::process::Command::new("winget.exe")
            .args(["install", "--id", "voidtools.Everything", "--exact", "--source", "winget"])
            .creation_flags(CREATE_NEW_CONSOLE)
            .status()
            .map_err(|e| format!("no winget: {e}"))?;
    }
    let exe = installed().ok_or("not installed")?;
    if !running() {
        // In the background, as at Windows' start.
        std::process::Command::new(exe).arg("-startup").spawn().map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn open_downloads() {
    unsafe {
        let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
        windows::Win32::UI::Shell::ShellExecuteW(None, w!("open"), &windows::core::HSTRING::from(DOWNLOADS), None, None, SW_SHOWNORMAL);
    }
}

thread_local! {
    /// The answer Everything sent, and to which question.
    static REPLY: RefCell<Option<(usize, Vec<String>)>> = const { RefCell::new(None) };
}

/// A window of the search thread's own, for Everything's answers.
pub struct Everything {
    hwnd: HWND,
    asked: usize,
}

impl Everything {
    pub fn new() -> Option<Everything> {
        unsafe {
            let inst = GetModuleHandleW(None).ok()?;
            let class = w!("TotthodharaEverythingReply");
            let wc = WNDCLASSW { lpfnWndProc: Some(reply_proc), hInstance: inst.into(), lpszClassName: class, ..Default::default() };
            RegisterClassW(&wc);
            let hwnd = CreateWindowExW(WINDOW_EX_STYLE(0), class, w!(""), WINDOW_STYLE(0), 0, 0, 0, 0, Some(HWND_MESSAGE), None, Some(inst.into()), None).ok()?;
            // Everything may run as administrator; its answer must still get in.
            let _ = ChangeWindowMessageFilterEx(hwnd, WM_COPYDATA, MSGFLT_ALLOW, None);
            Some(Everything { hwnd, asked: 0 })
        }
    }

    /// Up to `max` paths whose names hold all `words`, newest first; `None`
    /// when Everything isn't running or didn't answer.
    pub fn find(&mut self, words: &[String], max: u32) -> Option<Vec<String>> {
        if !ON.load(std::sync::atomic::Ordering::Relaxed) {
            return None;
        }
        let target = unsafe { FindWindowW(w!("EVERYTHING_TASKBAR_NOTIFICATION"), None).ok()? };
        self.asked += 1;
        let id = 0x7474_0000 + (self.asked & 0xFFFF);
        let data = query(self.hwnd.0 as usize as u32, id as u32, max, &words.join(" "));
        let cds = COPYDATASTRUCT { dwData: COPYDATA_QUERY2, cbData: data.len() as u32, lpData: data.as_ptr() as *mut _ };
        REPLY.with(|r| *r.borrow_mut() = None);
        let mut result = 0usize;
        let sent = unsafe {
            SendMessageTimeoutW(target, WM_COPYDATA, WPARAM(self.hwnd.0 as usize), LPARAM(&cds as *const _ as isize), SMTO_ABORTIFHUNG, WAIT.as_millis() as u32, Some(&mut result))
        };
        if sent.0 == 0 || result == 0 {
            return None;
        }
        // The answer comes as a message of its own, often while still sending.
        let until = Instant::now() + WAIT;
        loop {
            if let Some(found) = REPLY.with(|r| r.borrow_mut().take_if(|(got, _)| *got == id).map(|(_, v)| v)) {
                return Some(found);
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return None;
            }
            unsafe {
                if MsgWaitForMultipleObjects(None, false, left.as_millis() as u32, QS_ALLINPUT) == WAIT_TIMEOUT {
                    continue;
                }
                let mut msg = MSG::default();
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        }
    }
}

impl Drop for Everything {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

unsafe extern "system" fn reply_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        if msg == WM_COPYDATA && lp.0 != 0 {
            let cds = &*(lp.0 as *const COPYDATASTRUCT);
            if !cds.lpData.is_null() && (cds.dwData & 0xFFFF_0000) == 0x7474_0000 {
                // Only good while this message is handled: read it now.
                let bytes = std::slice::from_raw_parts(cds.lpData as *const u8, cds.cbData as usize);
                let paths = parse(bytes).unwrap_or_default();
                REPLY.with(|r| *r.borrow_mut() = Some((cds.dwData, paths)));
                return LRESULT(1);
            }
        }
        DefWindowProcW(hwnd, msg, wp, lp)
    }
}

/// The question as Everything reads it: who answers, the answer's mark, then
/// the search text.
pub fn query(reply_hwnd: u32, id: u32, max: u32, text: &str) -> Vec<u8> {
    let mut v = Vec::new();
    for n in [reply_hwnd, id, 0, 0, max, REQUEST_FULL_PATH, SORT_DATE_MODIFIED_DESC] {
        v.extend_from_slice(&n.to_le_bytes());
    }
    for u in text.encode_utf16().chain([0]) {
        v.extend_from_slice(&u.to_le_bytes());
    }
    v
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// The paths in Everything's answer: a count, then per item its flags and
/// where its path is; there the path's length and its letters.
pub fn parse(b: &[u8]) -> Option<Vec<String>> {
    let count = u32_at(b, 4)? as usize;
    let mut out = Vec::with_capacity(count.min(1000));
    for i in 0..count {
        let item = 20 + i * 8;
        let at = u32_at(b, item + 4)? as usize;
        let len = u32_at(b, at)? as usize;
        let text = b.get(at + 4..at + 4 + len * 2)?;
        let units: Vec<u16> = text.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        out.push(String::from_utf16_lossy(&units));
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An answer as Everything builds it.
    fn answer(paths: &[&str]) -> Vec<u8> {
        let head = 20 + paths.len() * 8;
        let mut items = Vec::new();
        let mut data = Vec::new();
        for p in paths {
            let units: Vec<u16> = p.encode_utf16().collect();
            items.extend_from_slice(&0u32.to_le_bytes());
            items.extend_from_slice(&((head + data.len()) as u32).to_le_bytes());
            data.extend_from_slice(&(units.len() as u32).to_le_bytes());
            for u in units.iter().chain(&[0]) {
                data.extend_from_slice(&u.to_le_bytes());
            }
        }
        let mut v = Vec::new();
        for n in [paths.len() as u32, paths.len() as u32, 0, REQUEST_FULL_PATH, SORT_DATE_MODIFIED_DESC] {
            v.extend_from_slice(&n.to_le_bytes());
        }
        v.extend(items);
        v.extend(data);
        v
    }

    #[test]
    fn everythings_answer_gives_whole_paths() {
        let got = parse(&answer(&[r"C:\a\report.pdf", r"D:\photos\ছবি.jpg"])).unwrap();
        assert_eq!(got, [r"C:\a\report.pdf", r"D:\photos\ছবি.jpg"]);
    }

    #[test]
    fn a_cut_answer_is_no_answer() {
        let a = answer(&[r"C:\a\report.pdf"]);
        assert_eq!(parse(&a[..a.len() - 6]), None);
        assert_eq!(parse(&[]), None);
    }

    #[test]
    fn the_question_ends_with_the_text_and_a_zero() {
        let q = query(1, 2, 50, "ab");
        assert_eq!(q.len(), 7 * 4 + 3 * 2);
        assert_eq!(&q[28..], &[b'a', 0, b'b', 0, 0, 0]);
        assert_eq!(u32_at(&q, 16), Some(50));
    }

    /// Asks the real Everything; prints only how many it found.
    #[test]
    #[ignore = "needs Everything running"]
    fn live_everything_answers() {
        let mut e = Everything::new().expect("window");
        let t = Instant::now();
        let found = e.find(&["exe".into()], 50);
        println!("everything: {:?} in {:?}", found.as_ref().map(Vec::len), t.elapsed());
        let found = found.expect("an answer");
        assert!(!found.is_empty());
        assert!(found.iter().all(|p| p.get(1..3) == Some(":\\") || p.starts_with("\\\\")), "whole paths");
        assert!(found.iter().all(|p| p.to_lowercase().contains("exe")));
    }
}
