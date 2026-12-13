use semver::Version;
use serde::{Deserialize, Serialize};
use std::time::Duration;
use tauri::AppHandle;
use tauri_plugin_updater::UpdaterExt;

const LATEST: &str =
    "https://api.github.com/repos/finch-xu/remote-computer-use-for-agent/releases/latest";
const RELEASES: &str = "https://github.com/finch-xu/remote-computer-use-for-agent/releases";

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    prerelease: bool,
    draft: bool,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
}

#[derive(Serialize)]
pub struct Available {
    version: String,
    installable: bool,
}

impl Release {
    fn available(self, current: &Version, signed: bool) -> Result<Option<Available>, String> {
        let tag = self.tag_name.strip_prefix('v').unwrap_or(&self.tag_name);
        let version = Version::parse(tag).map_err(|e| e.to_string())?;
        if self.draft
            || self.prerelease
            || !version.pre.is_empty()
            || !version.cmp_precedence(current).is_gt()
        {
            return Ok(None);
        }
        Ok(Some(Available {
            version: version.to_string(),
            installable: signed && self.assets.iter().any(|a| a.name == "latest.json"),
        }))
    }
}

fn signed_build(app: &AppHandle) -> bool {
    cfg!(all(windows, target_arch = "x86_64"))
        && app
            .config()
            .plugins
            .0
            .get("updater")
            .and_then(|v| v["pubkey"].as_str())
            .is_some_and(|key| !key.is_empty())
}

#[tauri::command]
pub async fn check_update(app: AppHandle) -> Result<Option<Available>, String> {
    let release = reqwest::Client::new()
        .get(LATEST)
        .header("User-Agent", concat!("rcua/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(15))
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|e| e.to_string())?
        .json::<Release>()
        .await
        .map_err(|e| e.to_string())?;
    release.available(&app.package_info().version, signed_build(&app))
}

#[tauri::command]
pub fn open_releases() -> Result<(), String> {
    open::that(RELEASES).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn install_update(app: AppHandle, version: String) -> Result<(), String> {
    static INSTALL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _guard = INSTALL
        .try_lock()
        .map_err(|_| "Update already in progress")?;
    if !signed_build(&app) {
        return Err("Updater unavailable".into());
    }
    let updater = app
        .updater_builder()
        .endpoints(vec![format!("{RELEASES}/latest/download/latest.json")
            .parse()
            .unwrap()])
        .map_err(|e| e.to_string())?
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(|e| e.to_string())?;
    let mut update = updater
        .check()
        .await
        .map_err(|e| e.to_string())?
        .ok_or("No update available")?;
    // Never install a different release if GitHub's latest tag changed during confirmation.
    if update.version != version
        || !update
            .download_url
            .as_str()
            .starts_with(&format!("{RELEASES}/download/v{version}/"))
    {
        return Err("Release changed. Check for updates again.".into());
    }
    update.timeout = Some(Duration::from_secs(600));
    update
        .download_and_install(|_, _| {}, || {})
        .await
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(tag: &str) -> Release {
        Release {
            tag_name: tag.into(),
            prerelease: false,
            draft: false,
            assets: vec![Asset {
                name: "latest.json".into(),
            }],
        }
    }

    #[test]
    fn only_newer_stable_versions() {
        let current = Version::new(0, 1, 9);
        for tag in ["v0.1.8", "0.1.9", "v0.1.9+build", "v0.2.0-beta.1"] {
            assert!(release(tag).available(&current, true).unwrap().is_none());
        }
        assert!(release("latest").available(&current, true).is_err());
        for hidden in [
            Release {
                draft: true,
                ..release("v1.0.0")
            },
            Release {
                prerelease: true,
                ..release("v1.0.0")
            },
        ] {
            assert!(hidden.available(&current, true).unwrap().is_none());
        }
        let update = release("v0.1.10")
            .available(&current, true)
            .unwrap()
            .unwrap();
        assert_eq!(update.version, "0.1.10");
        assert!(update.installable);
    }

    #[test]
    fn manual_download_without_key_or_manifest() {
        let current = Version::new(0, 1, 3);
        let mut newer = release("v0.1.4");
        assert!(
            !release("v0.1.4")
                .available(&current, false)
                .unwrap()
                .unwrap()
                .installable
        );
        newer.assets.clear();
        assert!(
            !newer
                .available(&current, true)
                .unwrap()
                .unwrap()
                .installable
        );
    }
}
