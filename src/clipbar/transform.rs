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
}

pub const ALL: [(Transform, &str); 7] = [
    (Transform::Upper, k!("UPPER CASE")),
    (Transform::Lower, k!("lower case")),
    (Transform::Title, k!("Title Case")),
    (Transform::Trim, k!("Trim spaces")),
    (Transform::Sort, k!("Sort lines")),
    (Transform::Unique, k!("Remove duplicate lines")),
    (Transform::Join, k!("Join lines")),
];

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
    }
}
