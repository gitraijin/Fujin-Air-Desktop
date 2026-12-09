//! New versions come from raijinhub.com: a small JSON file next to the
//! download page says what the newest version is and where to get it.
//!
//! ```json
//! { "version": "0.2.0", "date": "2026-12-20", "notes": "…",
//!   "downloads": { "linux-x86_64": "https://raijinhub.com/downloads/…", "windows-x86_64": "…" },
//!   "sha256": { "linux-x86_64": "…", "windows-x86_64": "…" } }
//! ```
//!
//! The website's build (raijinhub-site, scripts/build.mjs) writes it from the
//! release manifest.

use std::collections::HashMap;

use serde::Deserialize;

pub const LATEST_URL: &str = "https://raijinhub.com/fujin-desktop/latest.json";
pub const PAGE_URL: &str = "https://raijinhub.com/fujin/#desktop";
/// The app looks by itself at most once a day.
pub const EVERY_SECS: u64 = 24 * 3600;

#[derive(Debug, Clone, Deserialize)]
pub struct Latest {
    pub version: String,
    #[serde(default)]
    pub date: String,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub downloads: HashMap<String, String>,
    #[serde(default)]
    pub sha256: HashMap<String, String>,
}

impl Latest {
    /// Is this newer than the running app?
    pub fn is_newer(&self) -> bool {
        newer(&self.version, env!("CARGO_PKG_VERSION"))
    }

    /// The download for this computer, if there is one.
    pub fn download(&self) -> Option<&String> {
        self.downloads.get(platform())
    }
}

/// "linux-x86_64", "windows-x86_64", …
pub fn platform() -> &'static str {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => "linux-x86_64",
        ("linux", "aarch64") => "linux-aarch64",
        ("windows", "x86_64") => "windows-x86_64",
        ("macos", "aarch64") => "macos-aarch64",
        ("macos", _) => "macos-x86_64",
        _ => "other",
    }
}

/// Compares "1.2.10" with "1.2.9" number by number ("-beta" parts ignored).
pub fn newer(a: &str, b: &str) -> bool {
    let parts = |v: &str| -> Vec<u64> { v.trim_start_matches('v').split(['.', '-', '+']).take(3).map(|p| p.parse().unwrap_or(0)).collect() };
    parts(a) > parts(b)
}

/// Asks raijinhub.com for the newest version.
pub async fn check() -> Result<Latest, String> {
    let res = crate::media::http().get(LATEST_URL).send().await.map_err(|e| e.to_string())?;
    if !res.status().is_success() {
        return Err(format!("HTTP {}", res.status().as_u16()));
    }
    let body = res.text().await.map_err(|e| e.to_string())?;
    serde_json::from_str(&body).map_err(|e| format!("latest.json: {e}"))
}

#[cfg(test)]
mod tests {
    use super::newer;

    #[test]
    fn versions() {
        assert!(newer("0.2.0", "0.1.9"));
        assert!(newer("0.1.10", "0.1.9"));
        assert!(newer("v1.0.0", "0.9.9"));
        assert!(!newer("0.1.0", "0.1.0"));
        assert!(!newer("0.1.0-beta", "0.1.0"));
    }
}
