//! Several copies pasted with one click, in the order they were chosen.
//!
//! The clipboard holds one thing at a time, so they go one after another:
//! texts next to each other as one, files next to each other as one, and
//! each picture by itself.

use std::path::{Path, PathBuf};
use std::time::Duration;

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput, VK_LSHIFT, VK_RSHIFT, VK_SHIFT};

use super::imaging;
use super::store::{ClipItem, ClipKind};
use super::watch::{self, Payload};
use crate::log;

/// Until the app has read one thing off the clipboard and the next may
/// take its place; pictures take apps longer.
const NEXT_MS: u64 = 400;
const NEXT_PICTURE_MS: u64 = 900;
/// Shift, held for choosing, would turn Ctrl+V into something else.
const LET_GO_MS: u64 = 1500;
/// Windows that take files, but neither text nor pictures.
const FOLDERS: [&str; 3] = ["CabinetWClass", "Progman", "WorkerW"];

#[derive(Debug, Clone, PartialEq)]
enum Step {
    Text(String),
    Files(Vec<String>),
    Picture(PathBuf),
}

/// What is pasted, one after another. `files`: pictures go as files.
fn steps(items: &[ClipItem], images: &Path, files: bool) -> Vec<Step> {
    let mut out: Vec<Step> = Vec::new();
    for i in items {
        let next = match (i.kind, &i.image_file) {
            (ClipKind::Text | ClipKind::Link, _) => Step::Text(i.text.clone().unwrap_or_default()),
            (ClipKind::Files, _) => Step::Files(i.files.clone()),
            (ClipKind::Image, Some(f)) if files => Step::Files(vec![images.join(f).to_string_lossy().into_owned()]),
            (ClipKind::Image, Some(f)) => Step::Picture(images.join(f)),
            (ClipKind::Image, None) => continue,
        };
        match (out.last_mut(), next) {
            (Some(Step::Text(t)), Step::Text(more)) => {
                if !t.ends_with('\n') {
                    t.push_str("\r\n");
                }
                t.push_str(&more);
            }
            (Some(Step::Files(all)), Step::Files(more)) => all.extend(more),
            (_, next) => out.push(next),
        }
    }
    out
}

fn put(hwnd: HWND, s: &Step) -> windows::core::Result<()> {
    match s {
        Step::Text(t) => watch::write(hwnd, Payload::Text(t)),
        Step::Files(f) => watch::write(hwnd, Payload::Files(f)),
        Step::Picture(p) => {
            let png = std::fs::read(p)?;
            watch::write(hwnd, Payload::Image { png: &png, dib: &imaging::png_to_dib(&png)? })
        }
    }
}

/// Waits until Shift is up; held on, it is let go of for the app.
fn without_shift() {
    let held = |k: u16| unsafe { GetAsyncKeyState(k as i32) } < 0;
    let mut waited = 0;
    while held(VK_SHIFT.0) && waited < LET_GO_MS {
        std::thread::sleep(Duration::from_millis(20));
        waited += 20;
    }
    for k in [VK_LSHIFT, VK_RSHIFT].into_iter().filter(|k| held(k.0)) {
        let up = INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: k, dwFlags: KEYEVENTF_KEYUP, ..Default::default() } } };
        unsafe {
            SendInput(&[up], size_of::<INPUT>() as i32);
        }
    }
}

/// Pastes `items` into the app in front, on a thread of its own. It stops
/// when another window comes to the front meanwhile.
pub fn paste(hwnd: HWND, items: Vec<ClipItem>, images: PathBuf) {
    let owner = hwnd.0 as isize;
    crate::net::spawn("paste together", move || {
        let hwnd = HWND(owner as *mut _);
        without_shift();
        let (target, class) = watch::foreground();
        let folder = class.as_deref().is_some_and(|c| FOLDERS.contains(&c));
        let paste = folder || watch::should_paste(true, class.as_deref(), target == hwnd);
        let steps = steps(&items, &images, folder);
        // With nowhere to paste, the first is at least on the clipboard.
        for (i, s) in steps.iter().take(if paste { steps.len() } else { 1 }).enumerate() {
            if i > 0 && watch::foreground().0 != target {
                return;
            }
            if let Err(e) = put(hwnd, s) {
                log::debug(&format!("paste together: {e}"));
                continue;
            }
            if paste {
                watch::send_paste();
                std::thread::sleep(Duration::from_millis(if matches!(s, Step::Picture(_)) { NEXT_PICTURE_MS } else { NEXT_MS }));
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(kind: ClipKind, text: Option<&str>, files: &[&str], image: Option<&str>) -> ClipItem {
        ClipItem {
            id: 1,
            kind,
            text: text.map(String::from),
            files: files.iter().map(|f| f.to_string()).collect(),
            image_file: image.map(String::from),
            pinned: false,
            at_ms: 0,
            private: false,
            app: None,
        }
    }

    #[test]
    fn neighbours_go_together_and_the_order_stays() {
        let all = [
            item(ClipKind::Text, Some("one"), &[], None),
            item(ClipKind::Link, Some("https://example.org"), &[], None),
            item(ClipKind::Image, None, &[], Some("7.png")),
            item(ClipKind::Files, None, &["a", "b"], None),
            item(ClipKind::Files, None, &["c"], None),
            item(ClipKind::Text, Some("last"), &[], None),
        ];
        let files = |f: &[&str]| Step::Files(f.iter().map(|f| f.to_string()).collect());
        let dir = Path::new("p");
        let picture = dir.join("7.png");
        assert_eq!(steps(&all, dir, false), [Step::Text("one\r\nhttps://example.org".into()), Step::Picture(picture.clone()), files(&["a", "b", "c"]), Step::Text("last".into())]);
        // A folder takes a picture only as a file.
        assert_eq!(steps(&all, dir, true)[1], files(&[&picture.to_string_lossy(), "a", "b", "c"]));
    }

    /// Pastes two texts, a picture (NP_FILE, a PNG) and a text into the
    /// window in front, which a script put there.
    #[test]
    #[ignore = "writes on the clipboard and pastes into the window in front"]
    fn live_paste_together() {
        use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, WINDOW_EX_STYLE, WS_POPUP};
        let png = PathBuf::from(std::env::var("NP_FILE").expect("NP_FILE"));
        let hwnd = unsafe { CreateWindowExW(WINDOW_EX_STYLE(0), windows::core::w!("STATIC"), None, WS_POPUP, 0, 0, 1, 1, None, None, None, None) }.unwrap();
        let name = png.file_name().unwrap().to_string_lossy().into_owned();
        let all = vec![item(ClipKind::Text, Some("one"), &[], None), item(ClipKind::Text, Some("two"), &[], None), item(ClipKind::Image, None, &[], Some(&name)), item(ClipKind::Text, Some("three"), &[], None)];
        paste(hwnd, all, png.parent().unwrap().to_path_buf());
        // Windows asks this window to let go of the clipboard each time.
        let end = std::time::Instant::now() + Duration::from_secs(4);
        let mut m = Default::default();
        while std::time::Instant::now() < end {
            unsafe {
                while windows::Win32::UI::WindowsAndMessaging::PeekMessageW(&mut m, None, 0, 0, windows::Win32::UI::WindowsAndMessaging::PM_REMOVE).as_bool() {
                    windows::Win32::UI::WindowsAndMessaging::DispatchMessageW(&m);
                }
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}
