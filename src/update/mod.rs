//! Updates from the project's releases on GitHub: looked for every ten
//! minutes, fetched, and put in place when the user says so. A release
//! carries the portable zip and its SHA-256, as Totthodhara 2's always did;
//! nothing is run that doesn't match it. The copy from the Microsoft Store
//! does none of this: the Store updates it.

pub mod offer;

use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::Duration;

use crate::i18n::tr;
use crate::config::data_dir;
use crate::setup::install;
use crate::events::{AppEvent, EventSender};
use crate::log;
use crate::net::{self, Net};
use crate::store::STORE;
use crate::window::tray::TrayCommand;
use offer::{Found, Offer};

/// Kept for builds that must never look online.
pub const OFF: bool = false;

pub const PAGE: &str = "https://github.com/hungry-detective/Totthodhara";
/// Who makes it, as shown in About and Windows' list of apps.
pub const MAKER: &str = "hungry-detective";
/// What GitHub says about the newest release.
const LATEST: &str = "https://api.github.com/repos/hungry-detective/Totthodhara/releases/latest";
/// The same on the website, which leads to the release's own page.
const LATEST_PAGE: &str = "https://github.com/hungry-detective/Totthodhara/releases/latest";
/// The fetched zip, and the exe taken out of it to put in place.
const ZIP: &str = offer::ZIP;
const UNPACKED: &str = "totthodhara-update";
const EVERY: Duration = Duration::from_secs(10 * 60);
/// After signing in, the network takes a moment.
const FIRST: Duration = Duration::from_secs(20);

#[derive(Clone, Debug, PartialEq, Default)]
pub enum Status {
    #[default]
    Unknown,
    Looking,
    Latest,
    /// Fetched; it can be put in place.
    Ready(Offer),
    Trouble,
}

thread_local! {
    /// The looking thread, and whether it looks by itself.
    static THREAD: RefCell<Option<(bool, Sender<()>)>> = const { RefCell::new(None) };
    static TO_APP: RefCell<Option<EventSender>> = const { RefCell::new(None) };
    static STATUS: RefCell<Status> = const { RefCell::new(Status::Unknown) };
}

fn folder() -> PathBuf {
    data_dir().join("update")
}

/// UI thread: starts looking, or only when asked to (`by_itself` off).
pub fn sync(by_itself: bool, tx: &EventSender) {
    if STORE || OFF {
        return;
    }
    TO_APP.set(Some(tx.clone()));
    THREAD.with_borrow_mut(|t| {
        if t.as_ref().is_some_and(|(b, _)| *b == by_itself) {
            return;
        }
        let (ask, asked) = channel();
        let tx = tx.clone();
        net::spawn("update", move || run(&tx, &asked, by_itself));
        // The one before ends as its sender goes.
        *t = Some((by_itself, ask));
    });
}

/// Where things stand, for the Settings window.
pub fn status() -> Status {
    STATUS.with_borrow(Clone::clone)
}

/// The user wants to know now.
pub fn check_now() {
    if OFF {
        return;
    }
    if STORE {
        return crate::controls::system::open("ms-windows-store://downloadsandupdates");
    }
    let sent = THREAD.with_borrow(|t| t.as_ref().is_some_and(|(_, ask)| ask.send(()).is_ok()));
    if sent && !matches!(status(), Status::Ready(_)) {
        STATUS.set(Status::Looking);
    }
}

/// From the Settings window: the app is to do it.
pub fn ask_install() {
    TO_APP.with_borrow(|t| {
        if let Some(tx) = t {
            tx.send(AppEvent::Run(TrayCommand::Update));
        }
    });
}

/// News from the thread. True: an update has just become ready.
pub fn note(now: Status) -> bool {
    let was = STATUS.replace(now.clone());
    matches!(now, Status::Ready(_)) && was != now
}

/// What to say after looking: a fetched update stays there without a network.
fn after(found: Option<Status>, ready: &Option<Offer>) -> Status {
    match (found, ready) {
        (Some(s @ Status::Ready(_)), _) => s,
        (_, Some(o)) => Status::Ready(o.clone()),
        (Some(s), None) => s,
        (None, None) => Status::Trouble,
    }
}

fn run(tx: &EventSender, asked: &Receiver<()>, by_itself: bool) {
    let mut ready: Option<Offer> = None;
    let mut wait = FIRST;
    loop {
        let next = if by_itself { asked.recv_timeout(wait) } else { asked.recv().map_err(|_| RecvTimeoutError::Disconnected) };
        if next == Err(RecvTimeoutError::Disconnected) {
            return;
        }
        wait = EVERY;
        let found = look(&ready).inspect_err(|e| log::debug(&format!("update: {e}"))).ok();
        let now = after(found, &ready);
        if let Status::Ready(o) = &now {
            ready = Some(o.clone());
        }
        tx.send(AppEvent::Update(now));
    }
}

/// The zip that lies there, if it is still the one of `offer`.
fn fetched(offer: &Offer) -> Option<Vec<u8>> {
    std::fs::read(folder().join(ZIP)).ok().filter(|f| offer.matches(f))
}

/// Looks at the newest release, and fetches its zip if it is newer.
fn look(ready: &Option<Offer>) -> Result<Status, String> {
    let net = Net::new().map_err(|e| e.to_string())?;
    // The API allows 60 questions an hour per connection; when it says no,
    // the release page still says which is the newest.
    let found = match net.json(LATEST).ok().flatten() {
        Some(json) => offer::read(&json, offer::current()),
        None => {
            let page = net.final_url(LATEST_PAGE).map_err(|e| e.to_string())?.ok_or("no release to be found")?;
            offer::from_page(&page, offer::current())
        }
    };
    let mut offer = match found {
        Found::Latest => return Ok(Status::Latest),
        Found::Refused => return Err("the release has no portable zip with its hash".into()),
        Found::Newer(o) => o,
    };
    if let Some(r) = ready
        && r.version == offer.version
        && fetched(r).is_some()
    {
        return Ok(Status::Ready(r.clone()));
    }
    let text = net.bytes_up_to(&offer.sha_url, 4096).map_err(|e| e.to_string())?.ok_or("the release has no hash")?;
    offer.sha256 = offer::hash_in(&String::from_utf8_lossy(&text)).ok_or("the release's hash can't be read")?;
    let file = net.bytes(&offer.zip_url).map_err(|e| e.to_string())?.ok_or("the release has no zip")?;
    // Found from the page: the size is the zip's own, the hash still decides.
    if offer.size == 0 && (file.len() as u64) <= offer::MAX_SIZE {
        offer.size = file.len() as u64;
    }
    if !offer.matches(&file) {
        return Err("the zip isn't the one the release's hash names".into());
    }
    std::fs::create_dir_all(folder()).and_then(|_| std::fs::write(folder().join(ZIP), file)).map_err(|e| e.to_string())?;
    Ok(Status::Ready(offer))
}

/// Takes the program out of the zip, with Windows' own tar; where it is.
fn unpack(zip: &std::path::Path) -> Result<PathBuf, String> {
    use std::os::windows::process::CommandExt;
    let dir = std::env::temp_dir().join(UNPACKED);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let windows = std::env::var_os("SystemRoot").map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from);
    let tar = windows.join("System32").join("tar.exe");
    // No console window flashing up.
    let done = std::process::Command::new(tar).arg("-xf").arg(zip).arg("-C").arg(&dir).creation_flags(0x0800_0000).status().map_err(|e| e.to_string())?;
    if !done.success() {
        return Err(tr("The update could not be unpacked").into());
    }
    // At the zip's root, or one folder down.
    let at = |d: &std::path::Path| d.join(install::EXE);
    if at(&dir).is_file() {
        return Ok(at(&dir));
    }
    std::fs::read_dir(&dir)
        .map_err(|e| e.to_string())?
        .flatten()
        .map(|e| at(&e.path()))
        .find(|p| p.is_file())
        .ok_or_else(|| tr("The update has no Totthodhara in it").into())
}

/// Starts the fetched setup; it waits for this program to end, takes its
/// place and starts it again.
pub fn install() -> Result<(), String> {
    let Status::Ready(offer) = status() else { return Err(tr("There is no update").into()) };
    // Once more: it has been lying there.
    if fetched(&offer).is_none() {
        check_now();
        return Err(tr("The update is being fetched again").into());
    }
    // Outside our folder, which it works on.
    let setup = unpack(&folder().join(ZIP))?;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let dir = exe.parent().ok_or("no folder")?;
    let from = folder().join("from.txt");
    let _ = std::fs::write(&from, env!("CARGO_PKG_VERSION"));
    install::start_setup(&setup, crate::setup::UPDATE, dir).inspect_err(|_| {
        // Nothing was tried, so the next start has nothing to report.
        let _ = std::fs::remove_file(&from);
    })
}

#[derive(Debug, PartialEq)]
pub enum Finished {
    /// This is the new version.
    New,
    /// The old one had to be started again.
    Not,
}

fn how_it_went(from: &str) -> Finished {
    if from.trim() == env!("CARGO_PKG_VERSION") { Finished::Not } else { Finished::New }
}

/// At the start: tidies up after an update; None: there was none.
pub fn finish() -> Option<Finished> {
    if STORE || OFF {
        return None;
    }
    if let Some(app) = data_dir().parent() {
        install::tidy(app);
    }
    let dir = folder();
    let from = std::fs::read_to_string(dir.join("from.txt")).ok()?;
    net::spawn("update-tidy", move || {
        // The setup that started us is about to end.
        for _ in 0..20 {
            let setup = std::env::temp_dir().join(UNPACKED);
            if (!setup.exists() || std::fs::remove_dir_all(&setup).is_ok()) && std::fs::remove_dir_all(&dir).is_ok() {
                return;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        log::debug("update: its folder is still in use");
    });
    Some(how_it_went(&from))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Asks GitHub itself.
    #[test]
    #[ignore]
    fn live_the_release_page_leads_to_the_newest_tag() {
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        let page = Net::new().unwrap().final_url(LATEST_PAGE).unwrap().unwrap();
        println!("{page}");
        assert!(matches!(offer::from_page(&page, [0, 0, 0]), offer::Found::Newer(_)));
    }

    fn offer() -> Offer {
        let Found::Newer(o) = offer::read(&offer::release("v9.0.0", 13), [0, 0, 0]) else { panic!() };
        o
    }

    #[test]
    fn a_fetched_update_stays_without_a_network() {
        let o = offer();
        assert_eq!(after(None, &None), Status::Trouble);
        assert_eq!(after(None, &Some(o.clone())), Status::Ready(o.clone()));
        assert_eq!(after(Some(Status::Latest), &None), Status::Latest);
        assert_eq!(after(Some(Status::Ready(o.clone())), &None), Status::Ready(o));
    }

    #[test]
    fn the_same_version_again_means_it_didnt_work() {
        assert_eq!(how_it_went(concat!(env!("CARGO_PKG_VERSION"), "\r\n")), Finished::Not);
        assert_eq!(how_it_went("0.0.1"), Finished::New);
    }

    #[test]
    fn an_update_is_news_once() {
        let o = offer();
        assert!(!note(Status::Latest));
        assert!(note(Status::Ready(o.clone())));
        assert!(!note(Status::Ready(o)));
    }
}
