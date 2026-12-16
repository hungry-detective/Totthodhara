//! World clocks for the shelf bar, on Windows' own time zones (from
//! Totthodhara 2): a short tag such as "LA" and the time there.

use windows::Win32::System::Time::{
    DYNAMIC_TIME_ZONE_INFORMATION, EnumDynamicTimeZoneInformation, GetDynamicTimeZoneInformation, SystemTimeToTzSpecificLocalTimeEx,
};
use windows::Win32::System::SystemInformation::{GetLocalTime, GetSystemTime};
use windows::Win32::Foundation::SYSTEMTIME;

/// A Windows time zone, by its key name ("Pacific Standard Time").
#[derive(Clone)]
pub struct Zone {
    pub id: String,
    tz: DYNAMIC_TIME_ZONE_INFORMATION,
}

fn wide(w: &[u16]) -> String {
    let end = w.iter().position(|&c| c == 0).unwrap_or(w.len());
    String::from_utf16_lossy(&w[..end])
}

/// Every zone Windows knows.
pub fn all_zones() -> Vec<Zone> {
    let mut v = Vec::new();
    for i in 0.. {
        let mut d = DYNAMIC_TIME_ZONE_INFORMATION::default();
        if unsafe { EnumDynamicTimeZoneInformation(i, &mut d) } != 0 {
            break;
        }
        v.push(Zone { id: wide(&d.TimeZoneKeyName), tz: d });
    }
    v
}

/// A zone as Windows' own list shows it: "(UTC+06:00) Dhaka".
pub struct Named {
    pub id: String,
    pub display: String,
    /// Minutes ahead of UTC, without daylight saving time.
    pub offset: i32,
}

impl Named {
    /// What a search looks in: the name, Windows' key and the offset as
    /// people type it ("+6", "+06:00", "utc+6").
    pub fn words(&self) -> String {
        format!("{} {} {}", self.display, self.id, offset_words(self.offset))
    }
}

/// "+06:00", "-03:30", "+00:00".
pub fn offset_text(min: i32) -> String {
    let sign = if min < 0 { '-' } else { '+' };
    format!("{sign}{:02}:{:02}", min.abs() / 60, min.abs() % 60)
}

/// The offset in the ways it is typed: "+6 +06:00 utc+6", "+5:45 ...".
pub fn offset_words(min: i32) -> String {
    let sign = if min < 0 { '-' } else { '+' };
    let short = if min % 60 == 0 { format!("{sign}{}", min.abs() / 60) } else { format!("{sign}{}:{:02}", min.abs() / 60, min.abs() % 60) };
    format!("{short} {} utc{short} gmt{short}", offset_text(min))
}

/// Windows' name for a zone in the PC's language, else the English one.
fn display_of(id: &str) -> Option<String> {
    use windows::Win32::System::Registry::{HKEY, HKEY_LOCAL_MACHINE, KEY_READ, RRF_RT_REG_SZ, RegCloseKey, RegGetValueW, RegLoadMUIStringW, RegOpenKeyExW};
    use windows::core::{HSTRING, PWSTR, w};
    let path = HSTRING::from(format!(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Time Zones\{id}"));
    let mut key = HKEY::default();
    if unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, &path, None, KEY_READ, &mut key) }.is_err() {
        return None;
    }
    let mut buf = [0u16; 256];
    let mut got = 0u32;
    let mui = unsafe { RegLoadMUIStringW(key, w!("MUI_Display"), Some(PWSTR(buf.as_mut_ptr())), (buf.len() * 2) as u32, Some(&mut got), 0, None) };
    let mut name = if mui.is_ok() { wide(&buf) } else { String::new() };
    if name.is_empty() {
        let mut len = (buf.len() * 2) as u32;
        if unsafe { RegGetValueW(key, None, w!("Display"), RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr().cast()), Some(&mut len)) }.is_ok() {
            name = wide(&buf);
        }
    }
    unsafe {
        let _ = RegCloseKey(key);
    }
    (!name.is_empty()).then_some(name)
}

/// Every zone Windows knows, named and ordered as in its own list: by
/// offset, then by name. Read once.
pub fn named_zones() -> &'static [Named] {
    static NAMED: std::sync::OnceLock<Vec<Named>> = std::sync::OnceLock::new();
    NAMED.get_or_init(|| {
        let mut v: Vec<Named> = all_zones()
            .into_iter()
            .map(|z| {
                let offset = -z.tz.Bias;
                let display = display_of(&z.id).unwrap_or_else(|| format!("(UTC{}) {}", offset_text(offset), z.id));
                Named { id: z.id, display, offset }
            })
            .collect();
        v.sort_by(|a, b| a.offset.cmp(&b.offset).then_with(|| a.display.cmp(&b.display)));
        v
    })
}

/// The key name of this PC's own zone.
pub fn local_id() -> String {
    wide(&local().tz.TimeZoneKeyName)
}

/// A chosen clock as Settings shows it: the place, and the offset under it.
pub fn shown_as(id: &str) -> (String, String) {
    if let Some((_, name, sub)) = OFFERED.iter().find(|(z, _, _)| z.eq_ignore_ascii_case(id)) {
        return (name.to_string(), sub.to_string());
    }
    match named_zones().iter().find(|z| z.id.eq_ignore_ascii_case(id)) {
        Some(z) => {
            let place = z.display.split_once(") ").map_or(z.display.as_str(), |(_, p)| p);
            (place.split(',').next().unwrap_or(place).trim().to_string(), format!("UTC{}", offset_text(z.offset)))
        }
        None => (id.to_string(), String::new()),
    }
}

fn local() -> Zone {
    let mut d = DYNAMIC_TIME_ZONE_INFORMATION::default();
    unsafe { GetDynamicTimeZoneInformation(&mut d) };
    Zone { id: "Local".into(), tz: d }
}

/// The zones offered in Settings: Windows' name, what people call it,
/// and the letters or city under it.
pub const OFFERED: &[(&str, &str, &str)] = &[
    ("Local", "Your time", "This PC's zone"),
    ("Pacific Standard Time", "Pacific", "PST, Los Angeles"),
    ("Mountain Standard Time", "Mountain", "MST, Denver"),
    ("US Mountain Standard Time", "Arizona", "MST, Phoenix"),
    ("Central Standard Time", "Central", "CST, Chicago"),
    ("Eastern Standard Time", "Eastern", "EST, New York"),
    ("Atlantic Standard Time", "Atlantic", "AST, Halifax"),
    ("Alaskan Standard Time", "Alaska", "AKST, Anchorage"),
    ("Hawaiian Standard Time", "Hawaii", "HST, Honolulu"),
    ("UTC", "UTC", "Universal time"),
    ("GMT Standard Time", "London", "GMT"),
    ("W. Europe Standard Time", "Berlin", "CET"),
    ("Romance Standard Time", "Paris", "CET"),
    ("Russian Standard Time", "Moscow", "MSK"),
    ("Egypt Standard Time", "Cairo", "EET"),
    ("Arabian Standard Time", "Dubai", "GST"),
    ("Pakistan Standard Time", "Karachi", "PKT"),
    ("India Standard Time", "India", "IST"),
    ("Bangladesh Standard Time", "Dhaka", "BST"),
    ("SE Asia Standard Time", "Bangkok", "ICT"),
    ("Singapore Standard Time", "Singapore", "SGT"),
    ("China Standard Time", "Beijing", "CST"),
    ("Tokyo Standard Time", "Tokyo", "JST"),
    ("AUS Eastern Standard Time", "Sydney", "AEST"),
    ("New Zealand Standard Time", "Auckland", "NZST"),
    ("E. South America Standard Time", "Sao Paulo", "BRT"),
    ("Central Standard Time (Mexico)", "Mexico City", "CST"),
];

/// Most clocks the bar shows.
pub const MOST: usize = 3;

/// The short tag for a zone; American zones by their letters, which change
/// while daylight saving time is on.
pub fn tag_for(id: &str, daylight: bool) -> String {
    let us = match id {
        "Pacific Standard Time" => Some(("PST", "PDT")),
        "Mountain Standard Time" => Some(("MST", "MDT")),
        "US Mountain Standard Time" => Some(("MST", "MST")),
        "Central Standard Time" => Some(("CST", "CDT")),
        "Eastern Standard Time" => Some(("EST", "EDT")),
        "Atlantic Standard Time" => Some(("AST", "ADT")),
        "Alaskan Standard Time" => Some(("AKST", "AKDT")),
        "Hawaiian Standard Time" => Some(("HST", "HST")),
        _ => None,
    };
    if let Some((std, day)) = us {
        return (if daylight { day } else { std }).to_string();
    }
    let t = match id {
        "" | "Local" => "LOC",
        "UTC" => "UTC",
        "Pacific Standard Time" => "LA",
        "US Mountain Standard Time" => "PHX",
        "Mountain Standard Time" => "DEN",
        "Central Standard Time" => "CHI",
        "Eastern Standard Time" => "NYC",
        "E. South America Standard Time" => "SAO",
        "Alaskan Standard Time" => "ANC",
        "Central Standard Time (Mexico)" => "MEX",
        "Hawaiian Standard Time" => "HNL",
        "GMT Standard Time" => "LON",
        "Romance Standard Time" => "PAR",
        "W. Europe Standard Time" => "BER",
        "Russian Standard Time" => "MSK",
        "Egypt Standard Time" => "CAI",
        "Arabian Standard Time" => "DXB",
        "India Standard Time" => "IND",
        "Pakistan Standard Time" => "KHI",
        "Bangladesh Standard Time" => "DHK",
        "SE Asia Standard Time" => "BKK",
        "Singapore Standard Time" => "SIN",
        "China Standard Time" => "BJS",
        "Tokyo Standard Time" => "TYO",
        "AUS Eastern Standard Time" => "SYD",
        "New Zealand Standard Time" => "AKL",
        _ => return id.chars().filter(|c| c.is_alphabetic()).take(3).collect::<String>().to_uppercase(),
    };
    t.to_string()
}

/// Whether the zone is on daylight saving time now: its time is not
/// its standard distance from UTC.
fn in_daylight(tz: &DYNAMIC_TIME_ZONE_INFORMATION, utc_min: i32, utc_day: u16, l: &SYSTEMTIME) -> bool {
    let local_min = i32::from(l.wHour) * 60 + i32::from(l.wMinute);
    offset_is_daylight(local_min - utc_min, l.wDay != utc_day, -(tz.Bias + tz.StandardBias))
}

/// `diff` is local minus UTC within the day; `other_day` when they are on
/// different dates; `standard` the zone's usual offset (minutes).
fn offset_is_daylight(diff: i32, other_day: bool, standard: i32) -> bool {
    let off = match (other_day, diff) {
        (true, d) if d < 0 => d + 1440,
        (true, d) => d - 1440,
        (false, d) => d,
    };
    off != standard
}

/// "8:06 AM".
pub fn h_mm(h: u16, m: u16) -> String {
    let ap = if h < 12 { "AM" } else { "PM" };
    let h12 = match h % 12 {
        0 => 12,
        x => x,
    };
    format!("{h12}:{m:02} {ap}")
}

/// The clocks the config asks for, resolved once.
#[derive(Clone, Default)]
pub struct Clocks {
    zones: Vec<Zone>,
    /// A name given to each, if any.
    tags: Vec<Option<String>>,
}

/// The longest short name a clock takes.
pub const TAG_MOST: usize = 8;

impl Clocks {
    pub fn new(ids: &[String], names: &std::collections::BTreeMap<String, String>) -> Clocks {
        let known = if ids.iter().any(|i| i != "Local") { all_zones() } else { Vec::new() };
        let (mut zones, mut tags) = (Vec::new(), Vec::new());
        for id in ids {
            let z = if id == "Local" { Some(local()) } else { known.iter().find(|z| z.id.eq_ignore_ascii_case(id)).cloned() };
            if let Some(z) = z {
                zones.push(z);
                tags.push(names.get(id).map(|t| t.trim().to_string()).filter(|t| !t.is_empty()));
            }
        }
        Clocks { zones, tags }
    }

    /// Tag and time of each clock, now.
    pub fn faces(&self) -> Vec<(String, String)> {
        self.zones
            .iter()
            .map(|z| unsafe {
                let utc = GetSystemTime();
                let mut l = SYSTEMTIME::default();
                if SystemTimeToTzSpecificLocalTimeEx(Some(&z.tz), &utc, &mut l).is_err() {
                    l = GetLocalTime();
                }
                let utc_min = i32::from(utc.wHour) * 60 + i32::from(utc.wMinute);
                (tag_for(&z.id, in_daylight(&z.tz, utc_min, utc.wDay, &l)), h_mm(l.wHour, l.wMinute))
            })
            .zip(&self.tags)
            .map(|((tag, time), given)| (given.clone().unwrap_or(tag), time))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn american_zones_show_their_letters_and_summer_time() {
        assert_eq!(tag_for("Pacific Standard Time", false), "PST");
        assert_eq!(tag_for("Pacific Standard Time", true), "PDT");
        assert_eq!(tag_for("US Mountain Standard Time", true), "MST");
        assert_eq!(tag_for("Atlantic Standard Time", false), "AST");
        assert_eq!(tag_for("Tokyo Standard Time", false), "TYO");
        // Los Angeles in summer: 7 hours behind, standard is 8.
        assert!(offset_is_daylight(-420, false, -480));
        assert!(!offset_is_daylight(-480, false, -480));
        // 23:30 in LA is 07:30 UTC the next day.
        assert!(!offset_is_daylight(23 * 60 + 30 - (7 * 60 + 30), true, -480));
        // Dhaka, 6 hours ahead, past midnight there.
        assert!(!offset_is_daylight(60 - 19 * 60, true, 360));
    }

    #[test]
    fn times_read_as_twelve_hours() {
        assert_eq!(h_mm(0, 5), "12:05 AM");
        assert_eq!(h_mm(13, 30), "1:30 PM");
        assert_eq!(h_mm(12, 0), "12:00 PM");
    }

    #[test]
    fn known_zones_have_city_tags_and_others_their_first_letters() {
        assert_eq!(tag_for("Pacific Standard Time", false), "PST");
        assert_eq!(tag_for("Local", false), "LOC");
        assert_eq!(tag_for("Nepal Standard Time", false), "NEP");
    }
}
