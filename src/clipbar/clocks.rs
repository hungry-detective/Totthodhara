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

/// The short tag for a zone, as Totthodhara 2 showed it.
pub fn tag_for(id: &str) -> String {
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
                (tag_for(&z.id), h_mm(l.wHour, l.wMinute))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_read_as_twelve_hours() {
        assert_eq!(h_mm(0, 5), "12:05 AM");
        assert_eq!(h_mm(13, 30), "1:30 PM");
        assert_eq!(h_mm(12, 0), "12:00 PM");
    }

    #[test]
    fn known_zones_have_city_tags_and_others_their_first_letters() {
        assert_eq!(tag_for("Pacific Standard Time"), "LA");
        assert_eq!(tag_for("Local"), "LOC");
        assert_eq!(tag_for("Nepal Standard Time"), "NEP");
    }
}
