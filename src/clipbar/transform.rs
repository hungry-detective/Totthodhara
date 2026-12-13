//! Text transforms from Totthodhara 2's card menu: the card's text changed
//! and pasted, the original kept.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transform {
    Upper,
    Lower,
    Title,
    Trim,
    Sort,
    Unique,
    Join,
    Json,
    UrlEncode,
    UrlDecode,
}

pub const ALL: [(Transform, &str); 10] = [
    (Transform::Upper, k!("UPPER CASE")),
    (Transform::Lower, k!("lower case")),
    (Transform::Title, k!("Title Case")),
    (Transform::Trim, k!("Trim spaces")),
    (Transform::Sort, k!("Sort lines")),
    (Transform::Unique, k!("Remove duplicate lines")),
    (Transform::Join, k!("Join lines")),
    (Transform::Json, k!("Format JSON")),
    (Transform::UrlEncode, k!("URL encode")),
    (Transform::UrlDecode, k!("URL decode")),
];

/// `s` with every byte outside the unreserved set as %XX.
fn url_encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// %XX and + back to what they stand for; anything malformed stays.
fn url_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |c: u8| (c as char).to_digit(16);
        match b[i] {
            b'%' => match (b.get(i + 1).and_then(|c| hex(*c)), b.get(i + 2).and_then(|c| hex(*c))) {
                (Some(h), Some(l)) => {
                    out.push((h * 16 + l) as u8);
                    i += 3;
                    continue;
                }
                _ => out.push(b'%'),
            },
            b'+' => out.push(b' '),
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn title(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut start = true;
    for c in s.chars() {
        if c.is_alphanumeric() {
            if start {
                out.extend(c.to_uppercase());
            } else {
                out.extend(c.to_lowercase());
            }
            start = false;
        } else {
            out.push(c);
            start = c.is_whitespace() || c == '-' || c == '_';
        }
    }
    out
}

pub fn apply(t: Transform, s: &str) -> String {
    match t {
        Transform::Upper => s.to_uppercase(),
        Transform::Lower => s.to_lowercase(),
        Transform::Title => title(s),
        Transform::Trim => s.lines().map(str::trim).collect::<Vec<_>>().join("\n").trim().to_string(),
        Transform::Sort => {
            let mut v: Vec<&str> = s.lines().collect();
            v.sort_by_key(|l| l.to_lowercase());
            v.join("\n")
        }
        Transform::Unique => {
            let mut seen = std::collections::HashSet::new();
            s.lines().filter(|l| seen.insert(*l)).collect::<Vec<_>>().join("\n")
        }
        Transform::Join => s.lines().map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>().join(" "),
        // Not JSON: left as it was.
        Transform::Json => serde_json::from_str::<serde_json::Value>(s).ok().and_then(|v| serde_json::to_string_pretty(&v).ok()).unwrap_or_else(|| s.to_string()),
        Transform::UrlEncode => url_encode(s),
        Transform::UrlDecode => url_decode(s),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_transform_does_what_it_says() {
        assert_eq!(apply(Transform::Upper, "abc"), "ABC");
        assert_eq!(apply(Transform::Title, "hello wORLD-wide"), "Hello World-Wide");
        assert_eq!(apply(Transform::Trim, "  a \n b  "), "a\nb");
        assert_eq!(apply(Transform::Sort, "b\nA\nc"), "A\nb\nc");
        assert_eq!(apply(Transform::Unique, "a\nb\na"), "a\nb");
        assert_eq!(apply(Transform::Join, "a\n\n b \nc"), "a b c");
        assert_eq!(apply(Transform::Json, r#"{"a":1}"#), "{\n  \"a\": 1\n}");
        assert_eq!(apply(Transform::Json, "not json"), "not json");
        assert_eq!(apply(Transform::UrlEncode, "a b&c"), "a%20b%26c");
        assert_eq!(apply(Transform::UrlDecode, "a%20b+c%2"), "a b c%2");
    }
}
