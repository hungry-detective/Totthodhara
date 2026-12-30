//! Opens what a notification is about, as a click on Windows' own banner
//! does: that chat, or that page in the browser profile it came from.
//!
//! The listener doesn't tell what a click should do. Windows keeps it in its
//! notification database (`launch`, `activationType`), which is only read.
//! The app then gets those words back through the object it has registered
//! for it (`INotificationActivationCallback`). For Claude's app,
//! which writes nothing there, the group it puts them in names the thread.
//! When all that fails, the app is just opened.
#![allow(non_snake_case)]

use std::path::Path;

use resvg::usvg::roxmltree::Document;
use rusqlite::{Connection, OpenFlags};
use windows::UI::Notifications::Management::UserNotificationListener;
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::System::Com::StructuredStorage::{PropVariantClear, PropVariantToGUID};
use windows::Win32::System::Com::{CLSCTX_LOCAL_SERVER, CoAllowSetForegroundWindow, CoCreateInstance};
use windows::Win32::System::Registry::{HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
use windows::Win32::UI::Shell::PropertiesSystem::{GPS_DEFAULT, IPropertyStore, SHGetPropertyStoreFromParsingName};
use windows::Win32::UI::Shell::{AO_NONE, ApplicationActivationManager, IApplicationActivationManager, ShellExecuteW};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{GUID, HRESULT, HSTRING, IUnknown, Interface, PCWSTR, interface, w};

use crate::log;

const APP_IDS: GUID = GUID::from_u128(0x9f4c2855_9f79_4b39_a8d0_e1d42de1d5f3);
/// `System.AppUserModel.ID` and `System.AppUserModel.ToastActivatorCLSID`.
const PKEY_ID: PROPERTYKEY = PROPERTYKEY { fmtid: APP_IDS, pid: 5 };
const PKEY_ACTIVATOR: PROPERTYKEY = PROPERTYKEY { fmtid: APP_IDS, pid: 26 };

#[interface("53e31837-6600-4a81-9395-75cffe746f94")]
unsafe trait INotificationActivationCallback: IUnknown {
    fn Activate(&self, aumid: PCWSTR, args: PCWSTR, data: *const core::ffi::c_void, count: u32) -> HRESULT;
}

/// What a notification says a click on it does.
#[derive(Debug, Clone, PartialEq, Default)]
struct Click {
    /// The app's own words for it (`launch`).
    launch: String,
    /// `activationType`: "foreground" when it says nothing.
    kind: String,
    /// The group the app put it in.
    group: String,
}

#[derive(Debug, PartialEq)]
enum Way<'a> {
    /// A link that Windows opens.
    Link(&'a str),
    /// The words go back to the app.
    Tell(&'a str),
    /// Nothing more is known than the app.
    App,
}

/// Opens notification `id` of the app `aumid`, on a thread of its own.
pub fn open(id: u32, aumid: &str) {
    let aumid = aumid.to_owned();
    crate::net::spawn("open notification", move || {
        if !activate(id, &aumid) {
            // Checked and opened as a shell item, never as a command line.
            crate::taskbar::pins::launch_app(&aumid);
        }
    });
}

fn activate(id: u32, aumid: &str) -> bool {
    let Some(click) = database().and_then(|db| read_click(&db, id, aumid)) else { return false };
    let thread = claude_thread(aumid, &click.group);
    let done = match way(&click) {
        Way::App if thread.is_some() => thread.is_some_and(|l| open_link(&l)),
        Way::Link(uri) => open_link(uri),
        Way::Tell(words) => tell(aumid, words),
        // Windows' own notification centre can't tell such an app more either:
        // pressed there, even by the mouse, nothing reaches it.
        Way::App => false,
    };
    if done {
        // As after a click on Windows' own: it is dealt with.
        let _ = UserNotificationListener::Current().and_then(|l| l.RemoveNotification(id));
    }
    done
}

fn way(c: &Click) -> Way<'_> {
    match c.kind.as_str() {
        "protocol" if is_link(&c.launch) => Way::Link(&c.launch),
        "" | "foreground" if !c.launch.is_empty() => Way::Tell(&c.launch),
        _ => Way::App,
    }
}

/// Claude's app says nothing in the notification itself, but groups them by
/// thread, and has a link for each.
fn claude_thread(aumid: &str, group: &str) -> Option<String> {
    let id = group.strip_prefix("session-").filter(|_| aumid.starts_with("Claude_"))?;
    let plain = id.len() < 100 && id.chars().all(|c| c.is_ascii_alphanumeric() || "_-".contains(c));
    match id.split_once('_') {
        Some(("local", rest)) if plain && !rest.is_empty() => Some(format!("claude://claude.ai/epitaxy/{id}")),
        Some(("session", rest)) if plain && !rest.is_empty() => Some(format!("claude://code/{id}")),
        _ => None,
    }
}

/// `scheme:something`, and not a file or program on a disk.
fn is_link(s: &str) -> bool {
    let Some((scheme, rest)) = s.split_once(':') else { return false };
    let named = scheme.len() > 1 && scheme.starts_with(|c: char| c.is_ascii_alphabetic()) && scheme.chars().all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c));
    named && !rest.is_empty() && !s.chars().any(char::is_control) && !["file", "shell"].contains(&scheme.to_ascii_lowercase().as_str())
}

fn database() -> Option<std::path::PathBuf> {
    let p = Path::new(&std::env::var_os("LOCALAPPDATA")?).join(r"Microsoft\Windows\Notifications\wpndatabase.db");
    p.exists().then_some(p)
}

/// What Windows keeps for notification `id`, when it is this app's.
fn read_click(db: &Path, id: u32, aumid: &str) -> Option<Click> {
    let read = || -> rusqlite::Result<(Vec<u8>, Option<String>)> {
        let c = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
        c.busy_timeout(std::time::Duration::from_millis(500))?;
        c.query_row(
            "SELECT CAST(n.Payload AS BLOB), n.[Group] FROM Notification n JOIN NotificationHandler h ON h.RecordId = n.HandlerId WHERE n.Id = ?1 AND n.Type = 'toast' AND h.PrimaryId = ?2",
            rusqlite::params![id, aumid],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
    };
    match read() {
        Ok((xml, group)) => click_of(&String::from_utf8_lossy(&xml)).map(|c| Click { group: group.unwrap_or_default(), ..c }),
        Err(e) => {
            log::debug(&format!("notification's click not read: {e}"));
            None
        }
    }
}

fn click_of(xml: &str) -> Option<Click> {
    let doc = Document::parse(xml.trim_start_matches('\u{FEFF}').trim_end_matches('\0')).ok()?;
    let toast = doc.root_element();
    let get = |n: &str| toast.attribute(n).unwrap_or_default().to_string();
    (toast.tag_name().name() == "toast").then(|| Click { launch: get("launch"), kind: get("activationType").to_lowercase(), group: String::new() })
}

fn open_link(uri: &str) -> bool {
    // Above 32 it worked.
    unsafe { ShellExecuteW(None, w!("open"), &HSTRING::from(uri), None, None, SW_SHOWNORMAL).0 as usize > 32 }
}

/// Gives the app its words back.
fn tell(aumid: &str, words: &str) -> bool {
    let (id, args) = (HSTRING::from(aumid), HSTRING::from(words));
    let told = match activator(aumid) {
        Some(class) => callback(&class).and_then(|c| unsafe {
            // The click was ours: the app may come to the front for it.
            let _ = CoAllowSetForegroundWindow(&c, None);
            c.Activate(PCWSTR(id.as_ptr()), PCWSTR(args.as_ptr()), std::ptr::null(), 0).ok()
        }),
        None if aumid.contains('!') => unsafe {
            CoCreateInstance::<_, IApplicationActivationManager>(&ApplicationActivationManager, None, CLSCTX_LOCAL_SERVER).and_then(|m| {
                let _ = CoAllowSetForegroundWindow(&m, None);
                m.ActivateApplication(&id, &args, AO_NONE).map(|_| ())
            })
        },
        None => return false,
    };
    if let Err(e) = &told {
        log::debug(&format!("notification not opened: {e}"));
    }
    told.is_ok()
}

fn callback(class: &GUID) -> windows::core::Result<INotificationActivationCallback> {
    unsafe { CoCreateInstance(class, None, CLSCTX_LOCAL_SERVER) }
}

/// The object an app has registered for clicks on its notifications: in its
/// package, else in the registry or on its Start menu shortcut.
fn activator(aumid: &str) -> Option<GUID> {
    if let Some((family, app)) = aumid.split_once('!') {
        return in_package(&manifest(family)?, app);
    }
    in_registry(aumid).or_else(|| on_shortcut(aumid))
}

fn manifest(family: &str) -> Option<String> {
    let all = windows::Management::Deployment::PackageManager::new().ok()?.FindPackagesByUserSecurityIdPackageFamilyName(&HSTRING::new(), &HSTRING::from(family)).ok()?;
    let dir = all.into_iter().find_map(|p| p.InstalledLocation().and_then(|l| l.Path()).ok())?;
    std::fs::read_to_string(Path::new(&dir.to_string_lossy()).join("AppxManifest.xml")).ok()
}

fn in_package(manifest: &str, app: &str) -> Option<GUID> {
    let doc = Document::parse(manifest.trim_start_matches('\u{FEFF}')).ok()?;
    let node = doc.descendants().find(|n| n.has_tag_name_local("Application") && n.attribute("Id") == Some(app))?;
    node.descendants().find_map(|n| n.attribute("ToastActivatorCLSID")).and_then(guid)
}

trait Local {
    /// The element's name, whatever its namespace.
    fn has_tag_name_local(&self, name: &str) -> bool;
}

impl Local for resvg::usvg::roxmltree::Node<'_, '_> {
    fn has_tag_name_local(&self, name: &str) -> bool {
        self.is_element() && self.tag_name().name() == name
    }
}

/// `{xxxxxxxx-xxxx-…}`, with or without its braces.
fn guid(s: &str) -> Option<GUID> {
    let hex: String = s.trim().trim_matches(['{', '}']).chars().filter(|c| *c != '-').collect();
    if hex.len() != 32 {
        return None;
    }
    u128::from_str_radix(&hex, 16).ok().map(GUID::from_u128)
}

fn in_registry(aumid: &str) -> Option<GUID> {
    // Keys can't have a backslash in their name: apps write "/" there.
    let key = HSTRING::from(format!(r"Software\Classes\AppUserModelId\{}", aumid.replace('\\', "/")));
    let read = |root: HKEY| {
        let mut buf = [0u16; 64];
        let mut len = size_of_val(&buf) as u32;
        let r = unsafe { RegGetValueW(root, &key, w!("CustomActivator"), RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr().cast()), Some(&mut len)) };
        r.is_ok().then(|| String::from_utf16_lossy(&buf[..(len as usize / 2).saturating_sub(1)]))
    };
    [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE].into_iter().find_map(read).as_deref().and_then(guid)
}

/// Looks through the Start menu's shortcuts for the app's.
fn on_shortcut(aumid: &str) -> Option<GUID> {
    let menus = ["APPDATA", "ProgramData"].into_iter().filter_map(std::env::var_os).map(|d| Path::new(&d).join(r"Microsoft\Windows\Start Menu"));
    let mut dirs: Vec<_> = menus.collect();
    while let Some(dir) = dirs.pop() {
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = e.path();
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                dirs.push(path);
            } else if path.extension().is_some_and(|x| x.eq_ignore_ascii_case("lnk"))
                && let Some(g) = shortcut_activator(&path, aumid)
            {
                return Some(g);
            }
        }
    }
    None
}

fn shortcut_activator(lnk: &Path, aumid: &str) -> Option<GUID> {
    unsafe {
        let store: IPropertyStore = SHGetPropertyStoreFromParsingName(&HSTRING::from(lnk), None, GPS_DEFAULT).ok()?;
        if !store.GetValue(&PKEY_ID).ok()?.to_string().eq_ignore_ascii_case(aumid) {
            return None;
        }
        let mut v = store.GetValue(&PKEY_ACTIVATOR).ok()?;
        let g = PropVariantToGUID(&v).ok();
        let _ = PropVariantClear(&mut v);
        g.filter(|g| *g != GUID::zeroed())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_click_gives_the_app_its_own_words_back() {
        let c = click_of(r#"<toast launch="action=chat&amp;id=7" displayTimestamp="x"><visual/></toast>"#).unwrap();
        assert_eq!(way(&c), Way::Tell("action=chat&id=7"));
        let link = click_of(r#"<toast activationType="Protocol" launch="https://example.org/a"/>"#).unwrap();
        assert_eq!(way(&link), Way::Link("https://example.org/a"));
        assert_eq!(way(&click_of("<toast/>").unwrap()), Way::App);
        assert_eq!(click_of("not xml"), None);
    }

    #[test]
    fn a_background_task_or_a_file_is_not_opened() {
        let c = |kind: &str, launch: &str| Click { launch: launch.into(), kind: kind.into(), ..Click::default() };
        assert_eq!(way(&c("background", "x")), Way::App);
        for no in [r"C:\Windows\notepad.exe", "file:///C:/a.exe", "shell:startup", r"\\pc\share", "plain", "x:", "a b:c"] {
            assert_eq!(way(&c("protocol", no)), Way::App, "{no}");
        }
        assert!(is_link("ms-settings:display"));
    }

    #[test]
    fn a_claude_notification_leads_to_its_thread() {
        let app = "Claude_x!Claude";
        assert_eq!(claude_thread(app, "session-local_0a-1b").as_deref(), Some("claude://claude.ai/epitaxy/local_0a-1b"));
        assert_eq!(claude_thread(app, "session-session_0a").as_deref(), Some("claude://code/session_0a"));
        for no in ["", "session-", "session-local_", "session-other_1", "session-local_a/../b?c", "local_1"] {
            assert_eq!(claude_thread(app, no), None, "{no}");
        }
        assert_eq!(claude_thread("Other!App", "session-local_0a"), None);
    }

    #[test]
    fn the_activator_is_the_one_of_that_app_in_the_package() {
        let m = r#"<Package xmlns="a" xmlns:d="b"><Applications>
            <Application Id="Other"><Extensions><d:Extension><d:ToastNotificationActivation ToastActivatorCLSID="11111111-1111-1111-1111-111111111111"/></d:Extension></Extensions></Application>
            <Application Id="App"><Extensions><d:Extension><d:ToastNotificationActivation ToastActivatorCLSID="{0000000a-000b-000c-000d-00000000000e}"/></d:Extension></Extensions></Application>
            <Application Id="None"/></Applications></Package>"#;
        assert_eq!(in_package(m, "App"), Some(GUID::from_u128(0x0000000a_000b_000c_000d_00000000000e)));
        assert_eq!(in_package(m, "None"), None);
        assert_eq!(guid("nonsense"), None);
    }

    #[test]
    fn only_the_apps_own_notification_is_read() {
        let db = std::env::temp_dir().join(format!("np-wpn-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&db);
        let c = Connection::open(&db).unwrap();
        c.execute_batch(
            r#"CREATE TABLE NotificationHandler(RecordId INTEGER PRIMARY KEY, PrimaryId TEXT COLLATE NOCASE);
            CREATE TABLE Notification(Id INTEGER, HandlerId INTEGER, Type TEXT, Payload BLOB, [Group] TEXT);
            INSERT INTO NotificationHandler VALUES(1,'Browser'),(2,'Chat');
            INSERT INTO Notification VALUES(5,1,'toast','<toast launch="0|Profile 2"/>','g'),(6,2,'toast','<toast launch="b"/>',NULL);"#,
        )
        .unwrap();
        drop(c);
        assert_eq!(read_click(&db, 5, "browser").map(|c| c.launch).as_deref(), Some("0|Profile 2"));
        assert_eq!(read_click(&db, 6, "Browser"), None);
        assert_eq!(read_click(&db, 9, "Chat"), None);
        let _ = std::fs::remove_file(&db);
    }

    /// For each app that has a notification now: what a click would do, and
    /// whether its object answers. Nothing is opened, no words are printed.
    #[test]
    #[ignore = "reads this PC's notifications and starts the apps' activators"]
    fn live_every_app_with_a_notification_has_a_way() {
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        let db = database().expect("Windows' database");
        let c = Connection::open_with_flags(&db, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        let mut st = c.prepare("SELECT max(n.Id), h.PrimaryId FROM Notification n JOIN NotificationHandler h ON h.RecordId = n.HandlerId WHERE n.Type = 'toast' GROUP BY h.PrimaryId").unwrap();
        let all: Vec<(u32, String)> = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().flatten().collect();
        for (id, app) in all {
            let click = read_click(&db, id, &app).expect("read");
            let kind = match way(&click) {
                Way::Link(_) => "link",
                Way::Tell(_) => "tell",
                Way::App => "app",
            };
            let class = activator(&app);
            println!("{app}: {kind}, activator {}, answers {:?}", class.is_some(), class.map(|c| callback(&c).map(|c| c.cast::<IUnknown>().is_ok())));
        }
    }
}
