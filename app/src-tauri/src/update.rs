//! Updates: the "Update available" notice and the "Update required" screen (autoheal.app/version.json) both have
//! "Update now", which installs the newest version from autoheal.app, checked against the release key (updater.pub),
//! and starts the app again. Only when the user clicks it, never in the background.
//! - Windows, macOS: Tauri's updater, with latest.json (tools/latest-json.sh). Windows runs the new NSIS setup in passive
//!   mode (one UAC prompt; its hooks set the service up as any install does) and the setup starts the app again. macOS
//!   swaps the .app in place; on its next start the helper is older than the app and HelperSetup updates it (helper.rs,
//!   one password prompt).
//! - Linux (.deb, which Tauri's updater installs only behind a password prompt): the root service downloads, checks and
//!   installs it (`update`, crates/cli/src/update.rs); the app starts again once the new service answers.

use serde_json::Value;
#[cfg(target_os = "linux")]
use serde_json::json;
use tauri::AppHandle;

/// Where updates come from; a test build (AUTOHEAL_UPDATE_BASE at build time) points at its own server.
const BASE: &str = match option_env!("AUTOHEAL_UPDATE_BASE") {
    Some(b) => b,
    None => "https://autoheal.app",
};
/// The release key (tools/updater-key.sh); a test build is signed with a key of its own.
#[cfg(not(target_os = "linux"))]
const PUBKEY: &str = match option_env!("AUTOHEAL_UPDATE_PUBKEY") {
    Some(k) => k,
    None => include_str!("../updater.pub"),
};

/// version.json: `{os: {version, min, url}}`, what the notice shows. A plain GET: nothing about this computer.
#[tauri::command]
pub async fn version_info() -> Result<Value, String> {
    tauri::async_runtime::spawn_blocking(|| {
        let mut r = ureq::get(format!("{BASE}/version.json")).call().map_err(|e| e.to_string())?;
        serde_json::from_str(&r.body_mut().read_to_string().map_err(|e| e.to_string())?).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// "Update now". Comes back only when it failed ("no_update": nothing newer than this version is published yet).
#[tauri::command]
pub async fn update_now(app: AppHandle) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        // The new package replaces this exe: resolve its path for the restart while it still exists.
        let _ = tauri::process::current_binary(&tauri::Manager::env(&app));
        let running = app.package_info().version.to_string();
        let version = async || crate::pipe::request("status", json!({}), |_| {}).await.map(|s| s["version"].as_str().unwrap_or("").to_owned());
        match crate::pipe::request("update", json!({}), |_| {}).await {
            Ok(r) if r["installing"].is_string() => {}
            Ok(_) => return Err("no_update".into()),
            // The service failed, unless the package's postinst restarted it before it answered.
            Err(e) if version().await.is_ok_and(|v| v == running) => return Err(e),
            Err(_) => {}
        }
        for _ in 0..90 {
            if version().await.is_ok_and(|v| !v.is_empty() && v != running) {
                app.restart();
            }
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        }
        Err("the new version didn't start".into())
    }
    #[cfg(not(target_os = "linux"))]
    {
        use tauri_plugin_updater::UpdaterExt;
        let key = PUBKEY.trim();
        if key.is_empty() {
            return Err("this build has no update key".into());
        }
        let s = |e: tauri_plugin_updater::Error| e.to_string();
        let url = tauri::Url::parse(&format!("{BASE}/latest.json")).map_err(|e| e.to_string())?;
        let update = app.updater_builder().pubkey(key).endpoints(vec![url]).map_err(s)?.build().map_err(s)?.check().await.map_err(s)?;
        // Windows: installing ends this process; the setup starts the new app.
        update.ok_or("no_update")?.download_and_install(|_, _| {}, || {}).await.map_err(s)?;
        crate::a11y::relaunch(app);
        Ok(())
    }
}
