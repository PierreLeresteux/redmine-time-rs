//! Looks for a newer release of the app on GitHub, as the Kotlin app did for its own releases.

use serde::Deserialize;

use crate::http::{Method, Request, Transport, TransportError};

const LATEST_RELEASE_URL: &str =
    "https://api.github.com/repos/rcapraro/redmine-time-rs/releases/latest";

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateInfo {
    pub version: String,
    /// The installer for this platform, when the release has one.
    pub download_url: Option<String>,
    pub release_page: String,
    pub notes: String,
}

#[derive(Debug)]
pub enum CheckError {
    Transport(TransportError),
    Status(u16),
    Body(String),
}

impl std::fmt::Display for CheckError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CheckError::Transport(error) => write!(f, "{error}"),
            CheckError::Status(status) => write!(f, "GitHub releases API returned {status}"),
            CheckError::Body(error) => write!(f, "unreadable release: {error}"),
        }
    }
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    html_url: String,
    body: Option<String>,
    #[serde(default)]
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
}

/// The latest release when it is newer than `current`. Pre-releases are not "latest" on GitHub, so they are never
/// offered.
pub fn check(transport: &dyn Transport, current: &str) -> Result<Option<UpdateInfo>, CheckError> {
    let request = Request::new(Method::Get, LATEST_RELEASE_URL)
        .header("Accept", "application/vnd.github+json")
        .header("User-Agent", format!("RedmineTime/{current}"));
    let response = transport.send(request).map_err(CheckError::Transport)?;
    // A repository without any release answers 404, as a private one does to an anonymous reader.
    if response.status == 404 {
        return Ok(None);
    }
    // A failed check must not read as "up to date": a rate limit answers 403.
    if !response.is_success() {
        return Err(CheckError::Status(response.status));
    }
    let release: Release = serde_json::from_str(&response.body)
        .map_err(|error| CheckError::Body(error.to_string()))?;
    let latest = release.tag_name.trim_start_matches('v');
    if !is_newer(current, latest) {
        return Ok(None);
    }
    Ok(Some(UpdateInfo {
        version: latest.to_owned(),
        download_url: platform_asset(&release.assets, std::env::consts::OS)
            .map(|asset| asset.browser_download_url.clone()),
        release_page: release.html_url,
        notes: release.body.unwrap_or_default().trim().to_owned(),
    }))
}

// Semantic versions with an optional pre-release suffix: "2.0.0-beta" is older than "2.0.0", so a beta user is
// offered the stable release.
fn is_newer(current: &str, latest: &str) -> bool {
    let (current_core, current_pre) = current.split_once('-').unwrap_or((current, ""));
    let (latest_core, latest_pre) = latest.split_once('-').unwrap_or((latest, ""));
    let parts = |core: &str| -> Vec<u32> {
        core.split('.')
            .map(|part| part.parse().unwrap_or(0))
            .collect()
    };
    let (current_parts, latest_parts) = (parts(current_core), parts(latest_core));
    for index in 0..current_parts.len().max(latest_parts.len()) {
        let current_part = current_parts.get(index).copied().unwrap_or(0);
        let latest_part = latest_parts.get(index).copied().unwrap_or(0);
        if latest_part != current_part {
            return latest_part > current_part;
        }
    }
    match (current_pre.is_empty(), latest_pre.is_empty()) {
        (false, true) => true,
        (true, _) => false,
        (false, false) => latest_pre > current_pre,
    }
}

fn platform_asset<'a>(assets: &'a [Asset], os: &str) -> Option<&'a Asset> {
    let suffixes: &[&str] = match os {
        "macos" => &[".dmg"],
        "windows" => &[".msi", ".exe"],
        "linux" => &[".deb"],
        _ => &[],
    };
    assets
        .iter()
        .find(|asset| suffixes.iter().any(|suffix| asset.name.ends_with(suffix)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::fake::{FakeTransport, ok, status};

    const RELEASE: &str = r#"{
        "tag_name": "v1.2.0",
        "html_url": "https://github.com/rcapraro/redmine-time-rs/releases/tag/v1.2.0",
        "body": "  Saisie groupée\n",
        "assets": [
            {"name": "RedmineTime-1.2.0.msi", "browser_download_url": "https://example.test/app.msi"},
            {"name": "RedmineTime-1.2.0.dmg", "browser_download_url": "https://example.test/app.dmg"}
        ]
    }"#;

    #[test]
    fn versions_compare_part_by_part_and_a_release_beats_its_pre_release() {
        assert!(is_newer("1.0.0", "1.0.1"));
        assert!(is_newer("1.9.0", "1.10.0"));
        assert!(is_newer("1.0", "1.0.1"));
        assert!(is_newer("2.0.0-beta", "2.0.0"));
        assert!(is_newer("2.0.0-alpha", "2.0.0-beta"));
        assert!(!is_newer("2.0.0", "2.0.0-beta"));
        assert!(!is_newer("1.2.0", "1.2.0"));
        assert!(!is_newer("1.10.0", "1.9.0"));
    }

    #[test]
    fn a_newer_release_brings_its_notes_page_and_installer() {
        let transport = FakeTransport::new(|request| {
            assert_eq!(
                Some("RedmineTime/1.0.0"),
                request.header_value("User-Agent")
            );
            ok(RELEASE)
        });
        let update = check(&transport, "1.0.0").unwrap().unwrap();
        assert_eq!("1.2.0", update.version);
        assert_eq!("Saisie groupée", update.notes);
        assert!(update.release_page.ends_with("/v1.2.0"));
        let installer = if cfg!(target_os = "macos") {
            Some("https://example.test/app.dmg".to_owned())
        } else if cfg!(target_os = "windows") {
            Some("https://example.test/app.msi".to_owned())
        } else {
            None
        };
        assert_eq!(installer, update.download_url);
    }

    #[test]
    fn the_running_version_or_a_repository_without_release_offers_nothing() {
        let transport = FakeTransport::new(|_| ok(RELEASE));
        assert_eq!(None, check(&transport, "1.2.0").unwrap());
        let transport = FakeTransport::new(|_| status(404, r#"{"message":"Not Found"}"#));
        assert_eq!(None, check(&transport, "1.0.0").unwrap());
    }

    #[test]
    fn a_refused_check_is_an_error_rather_than_up_to_date() {
        let transport = FakeTransport::new(|_| status(403, "rate limited"));
        assert!(matches!(
            check(&transport, "1.0.0"),
            Err(CheckError::Status(403))
        ));
    }
}
