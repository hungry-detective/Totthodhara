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
}

impl Clocks {
    pub fn new(ids: &[String]) -> Clocks {
        let known = if ids.iter().any(|i| i != "Local") { all_zones() } else { Vec::new() };
        let zones = ids
            .iter()
            .filter_map(|id| if id == "Local" { Some(local()) } else { known.iter().find(|z| z.id.eq_ignore_ascii_case(id)).cloned() })
            .collect();
        Clocks { zones }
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
