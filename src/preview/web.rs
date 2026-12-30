//! A web page as it looks: Edge, which comes with Windows, draws it out of
//! sight, and is gone again before the preview shows. No web view of our own.
//!
//! The page's scripts run, as many pages are empty without them, in the
//! browser's own sandbox. Unless the user allows it, it reaches no network at
//! all: every connection goes to a proxy that isn't there, and files on other
//! computers (which no proxy sees) are refused.

use std::collections::VecDeque;
use std::io::{PipeReader, PipeWriter, Read, Write};
use std::os::windows::io::{AsRawHandle, OwnedHandle};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use windows::Win32::Foundation::{HANDLE, HANDLE_FLAG_INHERIT, SetHandleInformation};
use windows::Win32::System::Threading::CREATE_NO_WINDOW;

use crate::log;
use crate::tools::libre::Job;

pub const ENDINGS: [&str; 3] = ["html", "htm", "xhtml"];
/// The page's width, its window's height, and one strip of it (CSS px).
pub const WIDE: f32 = 1200.0;
const TALL: f32 = 800.0;
const STRIP: f32 = 1000.0;
const SHARP: f32 = 1.25;
/// A page without an end stops here.
const MOST: usize = 30;
/// For everything together, and for the page alone to load.
const LIMIT: Duration = Duration::from_secs(15);
const LOAD: Duration = Duration::from_secs(5);
/// After loading: what scripts still put in place.
const SETTLE: Duration = Duration::from_millis(300);

#[cfg(test)]
static REFUSED: AtomicU32 = AtomicU32::new(0);

/// A strip of the page: its height (CSS px) and its picture.
pub type Strip = (f32, Vec<u8>);

fn browser() -> Option<PathBuf> {
    let programs = ["ProgramFiles(x86)", "ProgramFiles", "LOCALAPPDATA"].into_iter().filter_map(std::env::var_os);
    let all: Vec<PathBuf> = programs.map(PathBuf::from).collect();
    [r"Microsoft\Edge\Application\msedge.exe", r"Google\Chrome\Application\chrome.exe"].into_iter().flat_map(|exe| all.iter().map(move |p| p.join(exe))).find(|p| p.exists())
}

fn arguments(profile: &Path, pipes: (isize, isize), online: bool) -> Vec<String> {
    let mut all: Vec<String> = [
        "--headless=new",
        "--remote-debugging-pipe",
        "--no-first-run",
        "--no-default-browser-check",
        "--disable-extensions",
        "--disable-background-networking",
        "--disable-component-update",
        "--disable-sync",
        "--hide-scrollbars",
        "--mute-audio",
    ]
    .map(String::from)
    .into();
    all.push(format!("--remote-debugging-io-pipes={},{}", pipes.0, pipes.1));
    all.push(format!("--user-data-dir={}", profile.display()));
    if !online {
        all.extend(["--proxy-server=127.0.0.1:9", "--proxy-bypass-list=<-loopback>", "--force-webrtc-ip-handling-policy=disable_non_proxied_udp"].map(String::from));
    }
    all.push("about:blank".into());
    all
}

/// The page as strips from its top to its end.
pub fn shoot(path: &str, online: bool) -> Result<Vec<Strip>, String> {
    let url = address(path).ok_or("not a full path")?;
    let mut b = Browser::start(online)?;
    let targets = b.call("Target.getTargets", json!({}))?;
    let page = targets["targetInfos"].as_array().and_then(|t| t.iter().find(|t| t["type"] == "page")).ok_or("no page")?;
    let target = page["targetId"].clone();
    b.session = b.call("Target.attachToTarget", json!({ "targetId": target, "flatten": true }))?["sessionId"].as_str().map(String::from);
    b.host = address_host(&url).to_string();
    let session = b.session.clone();
    b.guard(session)?;
    b.call("Page.enable", json!({}))?;
    b.call("Emulation.setDeviceMetricsOverride", json!({ "width": WIDE, "height": TALL, "deviceScaleFactor": SHARP, "mobile": false }))?;
    // Pages that move things in while scrolling show them at once.
    b.call("Emulation.setEmulatedMedia", json!({ "features": [{ "name": "prefers-reduced-motion", "value": "reduce" }] }))?;
    b.call("Page.navigate", json!({ "url": url }))?;
    b.wait_loaded(LOAD);
    std::thread::sleep(SETTLE);
    let size = b.call("Page.getLayoutMetrics", json!({}))?;
    let height = size["cssContentSize"]["height"].as_f64().unwrap_or(TALL as f64) as f32;
    let mut out = Vec::new();
    for (y, h) in strips(height) {
        let clip = json!({ "x": 0, "y": y, "width": WIDE, "height": h, "scale": 1 });
        let shot = b.call("Page.captureScreenshot", json!({ "format": "jpeg", "quality": 90, "captureBeyondViewport": true, "clip": clip }))?;
        out.push((h, shot["data"].as_str().and_then(from_base64).ok_or("no picture")?));
    }
    Ok(out)
}

/// Where each strip starts, and how tall it is.
fn strips(height: f32) -> Vec<(f32, f32)> {
    let height = height.ceil().max(1.0);
    (0..MOST).map(|i| i as f32 * STRIP).take_while(|y| *y < height).map(|y| (y, STRIP.min(height - y))).collect()
}

/// `C:\a b\ü.html` as an address.
pub(super) fn address(path: &str) -> Option<String> {
    let path = path.strip_prefix(r"\\?\").unwrap_or(path);
    let (host, rest) = match path.strip_prefix(r"\\") {
        Some(net) => ("", net),
        None if path.as_bytes().get(1) == Some(&b':') => ("/", path),
        None => return None,
    };
    let mut out = format!("file://{host}");
    for b in rest.bytes() {
        match b {
            b'\\' => out.push('/'),
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'/' | b':' | b'.' | b'-' | b'_' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    Some(out)
}

/// The computer a file's address names; empty for this one.
fn address_host(url: &str) -> &str {
    url.strip_prefix("file://").and_then(|r| r.split('/').next()).unwrap_or_default()
}

fn from_base64(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() / 4 * 3);
    let (mut bits, mut n) = (0u32, 0);
    for c in s.bytes().filter(|c| *c != b'=') {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        bits = bits << 6 | v as u32;
        n += 6;
        if n >= 8 {
            n -= 8;
            out.push((bits >> n) as u8);
        }
    }
    Some(out)
}

/// The browser, out of sight, with an empty profile of its own. All of it
/// is gone when this is.
struct Browser {
    child: Child,
    job: Option<Job>,
    profile: PathBuf,
    to: PipeWriter,
    from: Receiver<Value>,
    session: Option<String>,
    /// The computer the page itself is on; empty for this one.
    host: String,
    last: u64,
    until: Instant,
    /// What came while waiting for something else.
    loaded: bool,
}

impl Browser {
    fn start(online: bool) -> Result<Browser, String> {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let says = |e: &dyn std::fmt::Display| e.to_string();
        let exe = browser().ok_or("no browser")?;
        let profile = std::env::temp_dir().join(format!("totthodhara-web-{}-{}", std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed)));
        let (its_in, to) = std::io::pipe().map_err(|e| says(&e))?;
        let (from, its_out) = std::io::pipe().map_err(|e| says(&e))?;
        let (its_in, its_out) = (OwnedHandle::from(its_in), OwnedHandle::from(its_out));
        for h in [&its_in, &its_out] {
            unsafe { SetHandleInformation(HANDLE(h.as_raw_handle()), HANDLE_FLAG_INHERIT.0, HANDLE_FLAG_INHERIT) }.map_err(|e| says(&e))?;
        }
        let job = Job::new().map_err(|e| says(&e))?;
        let child = Command::new(exe)
            .args(arguments(&profile, (its_in.as_raw_handle() as isize, its_out.as_raw_handle() as isize), online))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW.0)
            .spawn()
            .map_err(|e| says(&e))?;
        let _ = job.add(&child);
        let (tx, heard) = channel();
        std::thread::Builder::new().name("preview-web".into()).spawn(move || listen(from, |m| tx.send(m).is_ok())).map_err(|e| says(&e))?;
        Ok(Browser { child, job: Some(job), profile, to, from: heard, session: None, host: String::new(), last: 0, until: Instant::now() + LIMIT, loaded: false })
    }

    fn send(&mut self, method: &str, params: Value) -> Result<u64, String> {
        self.send_to(self.session.clone(), method, params)
    }

    /// Asks about every file a page or a frame in it wants, before it may run.
    fn guard(&mut self, session: Option<String>) -> Result<(), String> {
        self.send_to(session.clone(), "Fetch.enable", json!({ "patterns": [{ "urlPattern": "file:*" }] }))?;
        self.send_to(session.clone(), "Target.setAutoAttach", json!({ "autoAttach": true, "waitForDebuggerOnStart": true, "flatten": true }))?;
        self.send_to(session, "Runtime.runIfWaitingForDebugger", json!({}))?;
        Ok(())
    }

    fn send_to(&mut self, session: Option<String>, method: &str, params: Value) -> Result<u64, String> {
        self.last += 1;
        let mut m = json!({ "id": self.last, "method": method, "params": params });
        if let Some(s) = &session {
            m["sessionId"] = json!(s);
        }
        let mut bytes = m.to_string().into_bytes();
        bytes.push(0);
        self.to.write_all(&bytes).map_err(|e| e.to_string())?;
        Ok(self.last)
    }

    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let id = self.send(method, params)?;
        loop {
            let mut m = self.next(self.until)?;
            if m["id"] == id {
                return if m["error"].is_null() { Ok(m["result"].take()) } else { Err(format!("{method}: {}", m["error"]["message"])) };
            }
        }
    }

    /// The next message; events are seen to here.
    fn next(&mut self, until: Instant) -> Result<Value, String> {
        let m = self.from.recv_timeout(until.saturating_duration_since(Instant::now())).map_err(|e| format!("the browser: {e}"))?;
        match m["method"].as_str() {
            Some("Page.loadEventFired") => self.loaded = true,
            // A message box would hold the page up for ever.
            Some("Page.javascriptDialogOpening") => {
                self.send("Page.handleJavaScriptDialog", json!({ "accept": false }))?;
            }
            Some("Target.attachedToTarget") if self.session.is_some() => {
                self.guard(m["params"]["sessionId"].as_str().map(String::from))?;
            }
            Some("Fetch.requestPaused") => {
                let id = &m["params"]["requestId"];
                let ours = address_host(m["params"]["request"]["url"].as_str().unwrap_or_default()).eq_ignore_ascii_case(&self.host);
                let (what, how) = if ours { ("Fetch.continueRequest", json!({ "requestId": id })) } else { ("Fetch.failRequest", json!({ "requestId": id, "errorReason": "AccessDenied" })) };
                if !ours {
                    log::debug("preview: a page wanted a file from another computer");
                    #[cfg(test)]
                    REFUSED.fetch_add(1, Ordering::Relaxed);
                }
                self.send_to(m["sessionId"].as_str().map(String::from), what, how)?;
            }
            _ => {}
        }
        Ok(m)
    }

    /// A page that never finishes is shown as far as it got.
    fn wait_loaded(&mut self, most: Duration) {
        let until = self.until.min(Instant::now() + most);
        while !self.loaded && self.next(until).is_ok() {}
    }
}

impl Drop for Browser {
    fn drop(&mut self) {
        let _ = self.child.kill();
        if let Some(j) = &self.job {
            let (memory, cpu) = j.used();
            super::cost::browser_took(memory, cpu);
        }
        // Its helpers too, before their files can go.
        self.job = None;
        let _ = self.child.wait();
        let profile = std::mem::take(&mut self.profile);
        std::thread::spawn(move || {
            for _ in 0..20 {
                if std::fs::remove_dir_all(&profile).is_ok() || !profile.exists() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(250));
            }
        });
    }
}

/// Messages end with a zero.
fn listen(mut from: PipeReader, mut tell: impl FnMut(Value) -> bool) {
    let mut buf = vec![0u8; 1 << 16];
    let mut open: Vec<u8> = Vec::new();
    while let Ok(n @ 1..) = from.read(&mut buf) {
        let mut parts: VecDeque<&[u8]> = buf[..n].split(|b| *b == 0).collect();
        let rest = parts.pop_back().unwrap_or_default();
        for p in parts {
            open.extend_from_slice(p);
            let whole = std::mem::take(&mut open);
            if serde_json::from_slice(&whole).is_ok_and(|m| !tell(m)) {
                return;
            }
        }
        open.extend_from_slice(rest);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_becomes_an_address() {
        assert_eq!(address(r"C:\My files\a#1 ü.html").as_deref(), Some("file:///C:/My%20files/a%231%20%C3%BC.html"));
        assert_eq!(address(r"\\pc\share\a.html").as_deref(), Some("file://pc/share/a.html"));
        assert_eq!(address("a.html"), None);
        assert_eq!((address_host("file://pc/share/a.html"), address_host("file:///C:/a")), ("pc", ""));
    }

    #[test]
    fn strips_cover_the_page_and_an_endless_one_stops() {
        assert_eq!(strips(2300.4), [(0.0, 1000.0), (1000.0, 1000.0), (2000.0, 301.0)]);
        assert_eq!(strips(0.0).len(), 1);
        assert_eq!(strips(1e9).len(), MOST);
    }

    #[test]
    fn pictures_come_out_of_base64() {
        assert_eq!(from_base64("TWFueQ==").as_deref(), Some(&b"Many"[..]));
        assert_eq!(from_base64("+/8=").as_deref(), Some(&[0xFB, 0xFF][..]));
        assert_eq!(from_base64("!"), None);
    }

    #[test]
    fn nothing_is_reached_unless_allowed() {
        let has = |online| arguments(Path::new("p"), (1, 2), online).iter().any(|a| a.starts_with("--proxy-server"));
        assert!(has(false) && !has(true));
    }

    /// A page asks for a file on another computer (this one, by its network
    /// name) and for one beside it; only the second may be read.
    #[test]
    #[ignore = "starts Edge out of sight"]
    fn live_files_elsewhere_are_refused() {
        let dir = std::env::temp_dir().join("np-web-guard");
        std::fs::create_dir_all(&dir).unwrap();
        let svg = |c| format!("<svg xmlns='http://www.w3.org/2000/svg' width='40' height='40'><rect width='40' height='40' fill='{c}'/></svg>");
        std::fs::write(dir.join("a.svg"), svg("lime")).unwrap();
        let there = address(&dir.join("a.svg").to_string_lossy()).unwrap().replace("file:///", "file://localhost/").replace("C:", "C$");
        let far = there.replace("localhost", "127.0.0.1");
        let frame = format!("<img src='{far}' onload='document.body.style.background=`red`'>");
        std::fs::write(dir.join("frame.html"), &frame).unwrap();
        let page = format!("<style>body{{margin:0;background:blue}}iframe{{border:0}}</style><img src='a.svg' style='display:block'>{frame}<iframe src='frame.html'></iframe>");
        std::fs::write(dir.join("p.html"), page).unwrap();
        let all = shoot(&dir.join("p.html").to_string_lossy(), false).expect("drawn");
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        let (w, _, px) = crate::render::image::decode_pixels(&all[0].1, 4096).unwrap();
        let at = |x: usize, y: usize| px[(y * w as usize + x) * 4..][..3].to_vec();
        let red = px.chunks_exact(4).filter(|c| c[2] > 200 && c[0] < 60 && c[1] < 60).count();
        println!("beside {:?}, page {:?}, red {red}", at(10, 10), at(900, 700));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(at(10, 10)[1] > 200, "the file beside it shows");
        assert!(at(900, 700)[0] > 200 && red == 0, "nothing came from elsewhere");
        assert_eq!(REFUSED.load(Ordering::Relaxed), 2, "asked for by the page and by the frame in it");
    }

    /// Give a page in NP_FILE; its strips land beside it.
    #[test]
    #[ignore = "starts Edge out of sight"]
    fn live_a_page_is_drawn() {
        let file = std::env::var("NP_FILE").expect("NP_FILE");
        let start = Instant::now();
        let all = shoot(&file, false).expect("drawn");
        println!("{} strips, last {} tall, in {:?}", all.len(), all.last().unwrap().0, start.elapsed());
        for (i, (_, jpg)) in all.iter().enumerate() {
            std::fs::write(format!("{file}.{i}.jpg"), jpg).unwrap();
        }
    }
}
