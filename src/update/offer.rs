//! What the newest GitHub release offers, and whether a fetched file is
//! it: the portable zip, as Totthodhara 2 has always published it, checked
//! against the SHA-256 the release gives beside it.

use windows::Win32::Security::Cryptography::{BCRYPT_ALG_HANDLE, BCRYPT_SHA256_ALG_HANDLE, BCryptHash};

/// The file the releases carry; Totthodhara 2 looks for exactly this name.
pub const ZIP: &str = "Totthodhara-windows-portable.zip";
/// The zip is a few MB; nothing near this is one.
pub const MAX_SIZE: u64 = 30 * 1024 * 1024;

pub type Version = [u32; 3];

/// "1.2.3" or "v1.2.3"; anything else isn't a release's number.
pub fn version_of(s: &str) -> Option<Version> {
    let s = s.trim().trim_start_matches(['v', 'V']);
    let parts: Vec<u32> = s.split('.').map(|p| p.parse().ok()).collect::<Option<_>>()?;
    parts.try_into().ok()
}

/// This program's own.
pub fn current() -> Version {
    version_of(env!("CARGO_PKG_VERSION")).unwrap_or_default()
}

/// A newer version, and where its zip and hash are.
#[derive(Clone, Debug, PartialEq)]
pub struct Offer {
    pub version: String,
    pub size: u64,
    pub zip_url: String,
    pub sha_url: String,
    /// Filled in once the hash has been read.
    pub sha256: String,
}

/// What became of a look at the newest release.
#[derive(Debug, PartialEq)]
pub enum Found {
    Newer(Offer),
    Latest,
    /// Not a release with the zip and its hash.
    Refused,
}

/// Reads GitHub's answer about the latest release.
pub fn read(json: &serde_json::Value, now: Version) -> Found {
    let Some(tag) = json["tag_name"].as_str() else { return Found::Refused };
    let Some(v) = version_of(tag) else { return Found::Refused };
    if v <= now {
        return Found::Latest;
    }
    let empty = Vec::new();
    let assets = json["assets"].as_array().unwrap_or(&empty);
    let find = |name: &str| assets.iter().find(|a| a["name"].as_str() == Some(name));
    let (Some(zip), Some(sha)) = (find(ZIP), find(&format!("{ZIP}.sha256"))) else { return Found::Refused };
    let size = zip["size"].as_u64().unwrap_or(0);
    let url = |a: &serde_json::Value| a["browser_download_url"].as_str().unwrap_or("").to_string();
    // Only from the project's own releases.
    let ours = |u: &str| u.starts_with("https://github.com/hungry-detective/Totthodhara/releases/download/");
    let (zip_url, sha_url) = (url(zip), url(sha));
    if size == 0 || size > MAX_SIZE || !ours(&zip_url) || !ours(&sha_url) {
        return Found::Refused;
    }
    Found::Newer(Offer { version: format!("{}.{}.{}", v[0], v[1], v[2]), size, zip_url, sha_url, sha256: String::new() })
}

/// Where the project's page for its latest release leads: GitHub sends
/// ".../releases/latest" on to ".../releases/tag/v1.2.3". Read when the API
/// says no (it allows 60 questions an hour per connection); the page has no
/// such limit. The zip's size isn't known then: it is taken from the zip,
/// which must still match the release's hash.
pub fn from_page(url: &str, now: Version) -> Found {
    const TAG: &str = "https://github.com/hungry-detective/Totthodhara/releases/tag/";
    let Some(tag) = url.strip_prefix(TAG).map(|t| t.trim_end_matches('/')) else { return Found::Refused };
    let Some(v) = version_of(tag) else { return Found::Refused };
    if v <= now {
        return Found::Latest;
    }
    let base = format!("https://github.com/hungry-detective/Totthodhara/releases/download/{tag}/");
    Found::Newer(Offer { version: format!("{}.{}.{}", v[0], v[1], v[2]), size: 0, zip_url: format!("{base}{ZIP}"), sha_url: format!("{base}{ZIP}.sha256"), sha256: String::new() })
}

/// The hash in a `.sha256` file: "<64 hex>  name", or the hex alone.
pub fn hash_in(text: &str) -> Option<String> {
    let h = text.split_whitespace().next()?.to_ascii_lowercase();
    (h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit())).then_some(h)
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    let s = s.trim().as_bytes();
    (s.len() % 2 == 0).then_some(())?;
    s.chunks(2).map(|c| u8::from_str_radix(std::str::from_utf8(c).ok()?, 16).ok()).collect()
}

fn sha256(data: &[u8]) -> Option<[u8; 32]> {
    let mut out = [0u8; 32];
    unsafe { BCryptHash(BCRYPT_ALG_HANDLE(BCRYPT_SHA256_ALG_HANDLE.0), None, data, &mut out) }.is_ok().then_some(out)
}

impl Offer {
    /// `file` is the very zip the release speaks of.
    pub fn matches(&self, file: &[u8]) -> bool {
        file.len() as u64 == self.size && sha256(file).is_some_and(|h| unhex(&self.sha256).as_deref() == Some(&h[..]))
    }
}

/// A release as GitHub describes it, for tests.
#[cfg(test)]
pub fn release(tag: &str, size: u64) -> serde_json::Value {
    let base = format!("https://github.com/hungry-detective/Totthodhara/releases/download/{tag}/");
    serde_json::json!({
        "tag_name": tag,
        "assets": [
            { "name": ZIP, "size": size, "browser_download_url": format!("{base}{ZIP}") },
            { "name": format!("{ZIP}.sha256"), "size": 98, "browser_download_url": format!("{base}{ZIP}.sha256") },
        ]
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_release_page_gives_the_version_when_the_api_says_no() {
        let page = "https://github.com/hungry-detective/Totthodhara/releases/tag/v9.2.1";
        let Found::Newer(o) = from_page(page, [3, 0, 0]) else { panic!("refused") };
        assert_eq!((o.version.as_str(), o.size), ("9.2.1", 0));
        assert!(o.zip_url.ends_with("/download/v9.2.1/Totthodhara-windows-portable.zip") && o.sha_url.ends_with(".zip.sha256"));
        assert_eq!(from_page(page, [9, 2, 1]), Found::Latest);
        assert_eq!(from_page("https://github.com/someone-else/Totthodhara/releases/tag/v9.0.0", [0, 0, 0]), Found::Refused);
        assert_eq!(from_page("https://github.com/hungry-detective/Totthodhara/releases", [0, 0, 0]), Found::Refused);
    }

    #[test]
    fn versions_compare_by_number() {
        assert!(version_of("1.10.0") > version_of("1.9.9"));
        assert_eq!(version_of("v2.0.4"), Some([2, 0, 4]));
        assert!(version_of("1.0").is_none() && version_of("1.0.0-beta").is_none() && version_of("").is_none());
        assert_ne!(current(), [0, 0, 0]);
    }

    #[test]
    fn a_release_is_taken_only_when_it_is_newer() {
        let Found::Newer(o) = read(&release("v9.1.0", 13), [3, 0, 0]) else { panic!("refused") };
        assert_eq!((o.version.as_str(), o.size), ("9.1.0", 13));
        assert!(o.zip_url.ends_with(ZIP) && o.sha_url.ends_with(".sha256"));
        assert_eq!(read(&release("v3.0.0", 13), [3, 0, 0]), Found::Latest);
        assert_eq!(read(&release("v2.0.4", 13), [3, 0, 0]), Found::Latest);
    }

    #[test]
    fn a_release_without_its_files_or_from_elsewhere_is_refused() {
        let mut r = release("v9.0.0", 13);
        r["assets"].as_array_mut().unwrap().pop();
        assert_eq!(read(&r, [0, 0, 0]), Found::Refused);
        let elsewhere = serde_json::to_string(&release("v9.0.0", 13)).unwrap().replace("hungry-detective", "someone-else");
        assert_eq!(read(&serde_json::from_str(&elsewhere).unwrap(), [0, 0, 0]), Found::Refused);
        assert_eq!(read(&release("v9.0.0", MAX_SIZE + 1), [0, 0, 0]), Found::Refused);
        assert_eq!(read(&serde_json::json!([]), [0, 0, 0]), Found::Refused);
    }

    #[test]
    fn the_zip_must_be_the_one_the_hash_names() {
        let text = "677c93aa613cf4ca6ad3b1083a7bbec27e691668a5eecb02e08a93ff55049589  Totthodhara-windows-portable.zip";
        let Found::Newer(mut o) = read(&release("v9.0.0", 13), [0, 0, 0]) else { panic!() };
        o.sha256 = hash_in(text).unwrap();
        assert!(o.matches(b"not a program"));
        assert!(!o.matches(b"not a programm") && !o.matches(b"not a prograM"));
        assert_eq!(hash_in("XYZ  file"), None);
    }
}
