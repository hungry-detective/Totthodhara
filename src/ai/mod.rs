//! The Apps tab (it was the AI tab, and keeps its config name `ai`): the
//! programs and websites the user added, a click away. A tile only starts
//! the app or opens the page; Totthodhara itself sends them nothing.

pub mod panel;

use crate::config::{AiApp, AiCfg};
use crate::settings::edit::toml_string;
use crate::taskbar::pins::valid_app_id;

/// The most tiles the tab has room for: three rows of seven.
pub const MAX_TILES: usize = 21;

/// The longest name an added tile keeps.
const MAX_NAME: usize = 24;

/// What a tile shows above its name.
#[derive(Clone, Debug, PartialEq)]
pub enum Face {
    /// The app's own icon, read from this.
    App(String),
    /// A website the user added.
    Site,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Tile {
    pub name: String,
    pub target: String,
    pub face: Face,
}

/// The tiles the Apps tab shows: the user's own that can be opened, as
/// many as there is room for.
pub fn tiles(cfg: &AiCfg) -> Vec<Tile> {
    let own = cfg.apps.iter().filter(|a| opens(&a.target)).map(|a| Tile {
        name: a.name.chars().take(MAX_NAME).collect(),
        target: a.target.clone(),
        face: if is_site(&a.target) { Face::Site } else { Face::App(a.target.clone()) },
    });
    own.take(MAX_TILES).collect()
}

/// Whether the tab has room for one more.
pub fn has_room(cfg: &AiCfg) -> bool {
    tiles(cfg).len() < MAX_TILES
}

pub fn is_site(target: &str) -> bool {
    let t = target.to_ascii_lowercase();
    (t.starts_with("https://") || t.starts_with("http://")) && site_host(target).is_some()
}

/// Whether `target` is something a tile may open: a web page, a Start app
/// or a program file. Anything else in the config is left out.
pub fn opens(target: &str) -> bool {
    if is_site(target) {
        return true;
    }
    if let Some(id) = target.strip_prefix(APPS_FOLDER) {
        return valid_app_id(id);
    }
    is_program_path(target)
}

pub const APPS_FOLDER: &str = r"shell:AppsFolder\";

/// A full path (`C:\…`) to a program or a shortcut.
fn is_program_path(t: &str) -> bool {
    let b = t.as_bytes();
    let lower = t.to_ascii_lowercase();
    b.len() > 3 && b[0].is_ascii_alphabetic() && &t[1..3] == ":\\" && (lower.ends_with(".exe") || lower.ends_with(".lnk")) && !t.contains('"')
}

/// The host of an `http(s)://` link, when it looks like one.
fn site_host(url: &str) -> Option<&str> {
    let rest = url.split_once("://")?.1;
    let host = rest.split(['/', '?', '#']).next()?;
    let host = host.rsplit('@').next()?.split(':').next()?;
    let ok = host.contains('.') && !host.starts_with('.') && host.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-');
    ok.then_some(host)
}

/// A site's name from its host: "chat.mistral.ai" is "Mistral".
fn site_name(host: &str) -> String {
    let labels: Vec<&str> = host.split('.').collect();
    let main = labels.len().checked_sub(2).map_or(labels[0], |i| labels[i]);
    let mut c = main.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

/// What "Paste link" adds: a web page's link, or the path of a program or
/// shortcut on this PC (Explorer's "Copy as path" puts quotes around it).
pub fn from_paste(text: &str) -> Option<AiApp> {
    let t = text.trim().trim_matches('"').trim();
    if t.contains(['\r', '\n']) {
        return None;
    }
    if is_site(t) {
        return Some(AiApp { name: site_name(site_host(t)?), target: t.to_string() });
    }
    if !is_program_path(t) || !std::path::Path::new(t).is_file() {
        return None;
    }
    let name = std::path::Path::new(t).file_stem()?.to_string_lossy().chars().take(MAX_NAME).collect();
    Some(AiApp { name, target: t.to_string() })
}

/// The apps Windows lists (name, AppUserModelID) that the tab doesn't
/// have yet, by name.
pub fn found(apps: &[(String, String)], cfg: &AiCfg) -> Vec<AiApp> {
    let mut out: Vec<AiApp> = apps
        .iter()
        .filter(|(_, id)| valid_app_id(id))
        .map(|(name, id)| AiApp { name: name.chars().take(MAX_NAME).collect(), target: format!("{APPS_FOLDER}{id}") })
        .filter(|a| !cfg.apps.iter().any(|b| b.target.eq_ignore_ascii_case(&a.target)))
        .collect();
    out.sort_by_key(|a| a.name.to_lowercase());
    out.dedup_by(|a, b| a.name.eq_ignore_ascii_case(&b.name));
    out
}

/// `ai.apps` as a one-line TOML array of tables.
pub fn apps_toml(list: &[AiApp]) -> String {
    let items: Vec<String> = list.iter().map(|a| format!("{{ name = {}, target = {} }}", toml_string(&a.name), toml_string(&a.target))).collect();
    format!("[{}]", items.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(name: &str, target: &str) -> AiApp {
        AiApp { name: name.into(), target: target.into() }
    }

    #[test]
    fn by_default_the_tab_is_empty_and_added_ones_show_in_order() {
        assert!(tiles(&AiCfg::default()).is_empty());
        let cfg = AiCfg { hidden: vec![], apps: vec![app("Claude", r"shell:AppsFolder\Claude_pzs8sxrjxfjjc!Claude"), app("Phind", "https://www.phind.com/")] };
        let t = tiles(&cfg);
        assert_eq!(t[0].face, Face::App(r"shell:AppsFolder\Claude_pzs8sxrjxfjjc!Claude".into()));
        assert_eq!(t[1].face, Face::Site);
    }

    #[test]
    fn targets_that_are_not_a_page_an_app_or_a_program_are_left_out() {
        for bad in ["javascript:alert(1)", "file:///C:/x.exe", "cmd /c del", r"C:\x.bat", "https://", "notepad.exe", r#"C:\a".exe"#] {
            assert!(!opens(bad), "{bad}");
        }
        for good in ["https://claude.ai/", "http://localhost.test:8080/x", r"shell:AppsFolder\Microsoft.Copilot_8wekyb3d8bbwe!App", r"C:\Apps\LM Studio\LM Studio.exe", r"D:\x\Jan.lnk"] {
            assert!(opens(good), "{good}");
        }
    }

    #[test]
    fn the_tab_never_has_more_tiles_than_it_has_room_for() {
        let cfg = AiCfg { hidden: vec![], apps: (0..30).map(|i| app(&format!("S{i}"), &format!("https://s{i}.example.com/"))).collect() };
        assert_eq!(tiles(&cfg).len(), MAX_TILES);
        assert!(!has_room(&cfg));
        assert!(has_room(&AiCfg::default()));
    }

    #[test]
    fn a_pasted_link_is_named_after_its_site() {
        assert_eq!(from_paste("  https://chat.mistral.ai/chat \n"), Some(app("Mistral", "https://chat.mistral.ai/chat")));
        assert_eq!(from_paste("https://www.phind.com").map(|a| a.name), Some("Phind".into()));
        assert_eq!(from_paste("https://claude.ai/new").map(|a| a.name), Some("Claude".into()));
        assert_eq!(from_paste("just some words"), None);
        assert_eq!(from_paste("javascript:alert(1)"), None);
        assert_eq!(from_paste("https://a.com/\nhttps://b.com/"), None);
    }

    #[test]
    fn a_pasted_program_path_is_kept_only_when_the_file_is_there() {
        let exe = std::env::current_exe().unwrap().to_string_lossy().to_string();
        let got = from_paste(&format!("\"{exe}\"")).expect("this test's own program");
        assert_eq!(got.target, exe);
        assert!(!got.name.is_empty());
        assert_eq!(from_paste(r"C:\nowhere\none.exe"), None);
    }

    #[test]
    fn found_lists_apps_not_added_yet_once_each() {
        let apps = vec![
            ("Notepad".to_string(), "Microsoft.WindowsNotepad_8wekyb3d8bbwe!App".to_string()),
            ("Claude".to_string(), "Claude_pzs8sxrjxfjjc!Claude".to_string()),
            ("ChatGPT".to_string(), "OpenAI.ChatGPT-Desktop_2p2nqsd0c76g0!ChatGPT".to_string()),
            ("ChatGPT".to_string(), "OpenAI.ChatGPT_other!App".to_string()),
        ];
        let cfg = AiCfg { hidden: vec![], apps: vec![app("Claude", r"shell:AppsFolder\Claude_pzs8sxrjxfjjc!Claude")] };
        let f = found(&apps, &cfg);
        assert_eq!(f.len(), 2);
        assert_eq!((f[0].name.as_str(), f[1].name.as_str()), ("ChatGPT", "Notepad"));
        assert!(f[0].target.starts_with(APPS_FOLDER));
    }

    #[test]
    fn added_ones_are_written_so_the_config_reads_them_back() {
        let list = vec![app("Say \"hi\"", r"C:\Apps\x.exe"), app("Phind", "https://www.phind.com/")];
        let text = crate::settings::edit::set_value("", "ai", "apps", &apps_toml(&list));
        let cfg = crate::config::parse(&text).expect("parses");
        assert_eq!(cfg.ai.apps, list);
        assert_eq!(apps_toml(&[]), "[]");
    }
}
