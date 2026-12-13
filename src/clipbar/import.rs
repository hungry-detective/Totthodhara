//! Brings Totthodhara 2's clipboard history (data\metadata.db, SQLite) and
//! its world clock into this version, once: when there is no history of
//! this version yet beside an old one. The old files are only read.

use std::path::Path;

use rusqlite::{Connection, OpenFlags};

use crate::clipboard::store::{ClipItem, ClipKind, MAX_IMAGE_BYTES, classify_text};
use crate::log;

/// .NET ticks (100 ns since year 1) at the Unix epoch.
const TICKS_AT_EPOCH: i64 = 621_355_968_000_000_000;
const WELCOME_TITLE: &str = "Welcome to Totthodhara";

/// Unix ms for Totthodhara 2's `DateAdded` (local .NET ticks).
pub fn unix_ms(ticks: i64, local_minus_utc_s: i64) -> i64 {
    (ticks - TICKS_AT_EPOCH) / 10_000 - local_minus_utc_s * 1000
}

struct Row {
    file_path: String,
    text: String,
    is_file: bool,
    keep: bool,
    ticks: i64,
    title: String,
}

fn rows(db: &Path) -> rusqlite::Result<Vec<Row>> {
    let c = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
    let mut st = c.prepare("SELECT FilePath, TextContent, IsFile, IsPinned, IsSnippet, DateAdded, DisplayTitle FROM ClipboardItem ORDER BY DateAdded DESC")?;
    let it = st.query_map([], |r| {
        Ok(Row {
            file_path: r.get::<_, Option<String>>(0)?.unwrap_or_default(),
            text: r.get::<_, Option<String>>(1)?.unwrap_or_default(),
            is_file: r.get::<_, Option<i64>>(2)?.unwrap_or(0) != 0,
            // Snippets were kept for good, like pins.
            keep: r.get::<_, Option<i64>>(3)?.unwrap_or(0) != 0 || r.get::<_, Option<i64>>(4)?.unwrap_or(0) != 0,
            ticks: r.get::<_, Option<i64>>(5)?.unwrap_or(0),
            title: r.get::<_, Option<String>>(6)?.unwrap_or_default(),
        })
    })?;
    Ok(it.flatten().collect())
}

/// The old history as items of this version, newest first; pictures are
/// copied into `images` (as `<id>.png`).
pub fn history(data: &Path, images: &Path) -> Vec<ClipItem> {
    let db = data.join("metadata.db");
    if !db.exists() {
        return Vec::new();
    }
    let rows = match rows(&db) {
        Ok(r) => r,
        Err(e) => {
            log::debug(&format!("old history not read: {e}"));
            return Vec::new();
        }
    };
    let offset = chrono::Local::now().offset().local_minus_utc() as i64;
    let mut out = Vec::new();
    for (n, r) in rows.into_iter().filter(|r| r.title != WELCOME_TITLE).enumerate() {
        let id = (n + 1) as u64;
        let base = ClipItem { id, kind: ClipKind::Text, text: None, files: vec![], image_file: None, pinned: r.keep, at_ms: unix_ms(r.ticks, offset), private: false, app: None };
        let item = if r.is_file {
            if r.file_path.is_empty() || !Path::new(&r.file_path).exists() {
                continue;
            }
            let png = r.file_path.to_ascii_lowercase().ends_with(".png");
            let size = std::fs::metadata(&r.file_path).map(|m| m.len()).unwrap_or(u64::MAX);
            if png && size as usize <= MAX_IMAGE_BYTES && std::fs::copy(&r.file_path, images.join(format!("{id}.png"))).is_ok() {
                ClipItem { kind: ClipKind::Image, image_file: Some(format!("{id}.png")), ..base }
            } else {
                // Other pictures and files stay where they are, by path.
                ClipItem { kind: ClipKind::Files, files: vec![r.file_path], ..base }
            }
        } else if r.text.trim().is_empty() {
            continue;
        } else {
            ClipItem { kind: classify_text(&r.text), text: Some(r.text), ..base }
        };
        out.push(item);
    }
    log::debug(&format!("imported {} items from Totthodhara 2", out.len()));
    out
}

/// Totthodhara 2's first world clock, for `[shelf_bar] clocks`.
pub fn clocks(data: &Path) -> Option<Vec<String>> {
    let text = std::fs::read_to_string(data.join("settings.json")).ok()?;
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    let on = |k: &str| v.get(k).and_then(|b| b.as_bool()).unwrap_or(false);
    if !on("ShowWorldClock") {
        return Some(Vec::new());
    }
    let mut zones = Vec::new();
    for (show, zone) in [("ShowClock1", "ZoneA"), ("ShowClock2", "ZoneB")] {
        if on(show)
            && let Some(z) = v.get(zone).and_then(|z| z.as_str())
        {
            zones.push(z.to_string());
        }
    }
    Some(zones)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dotnet_ticks_become_unix_time() {
        assert_eq!(unix_ms(TICKS_AT_EPOCH, 0), 0);
        // One hour ahead of UTC: an hour earlier in UTC.
        assert_eq!(unix_ms(TICKS_AT_EPOCH + 36_000_000_000, 3600), 0);
    }
}
