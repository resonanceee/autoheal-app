//! Updates: the "Update available" notice and the "Update required" screen (autoheal.app/version.json) both have
//! "Update now", which installs the newest version from autoheal.app, checked against the release key (updater.pub),
//! and starts the app again. Only when the user clicks it, never in the background.
//! - Windows, macOS: Tauri's updater, with latest.json (tools/latest-json.sh). Windows runs the new NSIS setup in passive
//!   mode (one UAC prompt; its hooks set the service up as any install does) and the setup starts the app again. macOS
//!   swaps the .app's Contents in place (`swap_contents`); on its next start the helper is older than the app and HelperSetup updates it (helper.rs,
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
        let update = update.ok_or("no_update")?;
        // Windows: installing ends this process; the setup starts the new app.
        #[cfg(windows)]
        update.download_and_install(|_, _| {}, || {}).await.map_err(s)?;
        // The plugin replaces the whole Autoheal.app, a new file identity, and the Dock's kept icon then no longer matches
        // the app (a second icon, #38): swap only its Contents. A bundle this user can't write goes through the plugin's
        // install, which asks for an admin password.
        #[cfg(target_os = "macos")]
        {
            let bytes = update.download(|_, _| {}, || {}).await.map_err(s)?;
            let bundle = std::env::current_exe().ok().and_then(|e| crate::a11y::app_bundle(&e));
            match bundle.ok_or(std::io::ErrorKind::Unsupported.into()).and_then(|b| swap_contents(&b, &bytes)) {
                Err(e) if matches!(e.kind(), std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::Unsupported) => {
                    update.install(&bytes).map_err(s)?
                }
                r => r.map_err(|e| e.to_string())?,
            }
        }
        crate::a11y::relaunch(app);
        Ok(())
    }
}

/// Installs the signed `.app.tar.gz` (`<Name>.app/Contents/...`, the layout the updater plugin expects) into the bundle
/// at `app` by exchanging only `app/Contents`: the bundle directory keeps its file identity, which the Dock's kept icon
/// refers to. The new Contents is extracted on the app's volume (so renames work) and the previous one is deleted with
/// the temp dir. PermissionDenied or Unsupported: nothing changed, the plugin's own install can take over.
#[cfg(target_os = "macos")]
fn swap_contents(app: &std::path::Path, archive: &[u8]) -> std::io::Result<()> {
    use std::io::{Error, ErrorKind};
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    use std::path::{Component, Path, PathBuf};

    // The renames go through `app`, so a symlink there would be followed: left to the plugin, which acts on the link.
    let meta = std::fs::symlink_metadata(app)?;
    let contents = app.join("Contents");
    if !meta.is_dir() || !std::fs::symlink_metadata(&contents)?.is_dir() {
        return Err(Error::new(ErrorKind::Unsupported, "the app is not a plain bundle directory"));
    }
    let root = [Some(std::env::temp_dir()), app.parent().map(Path::to_path_buf)]
        .into_iter()
        .flatten()
        .find(|d| d.metadata().is_ok_and(|m| m.dev() == meta.dev()))
        .ok_or_else(|| Error::new(ErrorKind::Unsupported, "no temp dir on the app's volume"))?;
    let tmp = tempfile::Builder::new().prefix("autoheal_update").tempdir_in(root)?;

    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(archive));
    for entry in tar.entries()? {
        let mut entry = entry?;
        let path: PathBuf = entry.path()?.components().skip(1).collect();
        if !path.components().all(|c| matches!(c, Component::Normal(_))) {
            return Err(Error::new(ErrorKind::InvalidData, format!("unexpected path in the update: {}", path.display())));
        }
        let dst = tmp.path().join(&path);
        if let Some(p) = dst.parent() {
            std::fs::create_dir_all(p)?;
        }
        entry.unpack(&dst)?;
    }
    let new = tmp.path().join("Contents");
    if !std::fs::symlink_metadata(&new).is_ok_and(|m| m.is_dir()) {
        return Err(Error::new(ErrorKind::InvalidData, "the update has no Contents"));
    }
    std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o755))?;

    // One atomic exchange on APFS; other file systems refuse it (ENOTSUP, EINVAL...) and get two renames instead.
    match rename_swap(&new, &contents) {
        Err(e) if e.kind() != ErrorKind::PermissionDenied => {
            if let Err(e) = replace(&contents, &new, &tmp.path().join("previous")) {
                if std::fs::symlink_metadata(&contents).is_err() {
                    // The previous Contents is the only copy left: keep it rather than delete it with the temp dir.
                    let kept = tmp.keep();
                    return Err(Error::other(format!("{e}; the previous version is in {}", kept.display())));
                }
                return Err(e);
            }
        }
        r => r?,
    }
    // Launch Services notices the new Info.plist sooner (the plugin does the same).
    let _ = std::process::Command::new("/usr/bin/touch").arg(app).status();
    Ok(())
}

#[cfg(target_os = "macos")]
fn rename_swap(a: &std::path::Path, b: &std::path::Path) -> std::io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let a = std::ffi::CString::new(a.as_os_str().as_bytes())?;
    let b = std::ffi::CString::new(b.as_os_str().as_bytes())?;
    // SAFETY: both are NUL-terminated strings that outlive the call, which only reads them.
    if unsafe { libc::renamex_np(a.as_ptr(), b.as_ptr(), libc::RENAME_SWAP) } == 0 { Ok(()) } else { Err(std::io::Error::last_os_error()) }
}

/// Moves `staged` to `target`, keeping the old `target` at `backup`; if the second rename fails, the first is undone.
#[cfg(target_os = "macos")]
fn replace(target: &std::path::Path, staged: &std::path::Path, backup: &std::path::Path) -> std::io::Result<()> {
    std::fs::rename(target, backup)?;
    std::fs::rename(staged, target).inspect_err(|_| {
        let _ = std::fs::rename(backup, target);
    })
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    use std::path::{Path, PathBuf};

    fn bundle(dir: &Path) -> PathBuf {
        let app = dir.join("Fake.app");
        fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
        fs::write(app.join("Contents/MacOS/fake"), "old").unwrap();
        fs::write(app.join("Contents/Info.plist"), "old").unwrap();
        app
    }

    fn archive(files: &[(&str, &str, u32)]) -> Vec<u8> {
        let mut b = tar::Builder::new(flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast()));
        for (path, data, mode) in files {
            let mut h = tar::Header::new_gnu();
            h.set_size(data.len() as u64);
            h.set_mode(*mode);
            h.set_entry_type(if path.ends_with('/') { tar::EntryType::Directory } else { tar::EntryType::Regular });
            // Raw name: append_data would refuse the `..` test path.
            h.as_gnu_mut().unwrap().name[..path.len()].copy_from_slice(path.as_bytes());
            h.set_cksum();
            b.append(&h, data.as_bytes()).unwrap();
        }
        b.into_inner().unwrap().finish().unwrap()
    }

    #[test]
    fn swaps_only_contents() {
        let dir = tempfile::tempdir().unwrap();
        let app = bundle(dir.path());
        let ino = fs::metadata(&app).unwrap().ino();
        let tgz = archive(&[
            ("Fake.app/", "", 0o755),
            ("Fake.app/Contents/", "", 0o700),
            ("Fake.app/Contents/MacOS/", "", 0o755),
            ("Fake.app/Contents/MacOS/fake", "new", 0o755),
            ("Fake.app/Contents/Info.plist", "new", 0o644),
        ]);
        swap_contents(&app, &tgz).unwrap();
        assert_eq!(fs::metadata(&app).unwrap().ino(), ino, "the bundle directory itself must stay");
        assert_eq!(fs::read_to_string(app.join("Contents/MacOS/fake")).unwrap(), "new");
        assert_eq!(fs::read_to_string(app.join("Contents/Info.plist")).unwrap(), "new");
        assert_eq!(fs::metadata(app.join("Contents/MacOS/fake")).unwrap().permissions().mode() & 0o777, 0o755);
        assert_eq!(fs::metadata(app.join("Contents")).unwrap().permissions().mode() & 0o777, 0o755);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1, "nothing left next to the app");
    }

    #[test]
    fn bad_update_leaves_the_app_alone() {
        let dir = tempfile::tempdir().unwrap();
        let app = bundle(dir.path());
        let no_contents = archive(&[("Fake.app/Other", "x", 0o644)]);
        assert_eq!(swap_contents(&app, &no_contents).unwrap_err().kind(), std::io::ErrorKind::InvalidData);
        let escape = archive(&[("Fake.app/../../evil", "x", 0o644)]);
        assert_eq!(swap_contents(&app, &escape).unwrap_err().kind(), std::io::ErrorKind::InvalidData);
        assert!(!dir.path().parent().unwrap().join("evil").exists());
        assert_eq!(fs::read_to_string(app.join("Contents/MacOS/fake")).unwrap(), "old");
    }

    #[test]
    fn symlinked_app_is_left_to_the_plugin() {
        let dir = tempfile::tempdir().unwrap();
        let real = bundle(dir.path());
        let link = dir.path().join("Link.app");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let tgz = archive(&[("Fake.app/Contents/MacOS/fake", "new", 0o755)]);
        assert_eq!(swap_contents(&link, &tgz).unwrap_err().kind(), std::io::ErrorKind::Unsupported);
        assert_eq!(fs::read_to_string(real.join("Contents/MacOS/fake")).unwrap(), "old");
    }

    #[test]
    fn replace_restores_on_failure() {
        let dir = tempfile::tempdir().unwrap();
        let app = bundle(dir.path());
        let (contents, backup) = (app.join("Contents"), dir.path().join("backup"));
        // The staged Contents doesn't exist: the second rename fails and the first is undone.
        assert!(replace(&contents, &dir.path().join("missing"), &backup).is_err());
        assert_eq!(fs::read_to_string(contents.join("MacOS/fake")).unwrap(), "old");
        assert!(!backup.exists());
        let staged = dir.path().join("staged");
        fs::create_dir(&staged).unwrap();
        fs::write(staged.join("x"), "new").unwrap();
        replace(&contents, &staged, &backup).unwrap();
        assert_eq!(fs::read_to_string(contents.join("x")).unwrap(), "new");
        assert_eq!(fs::read_to_string(backup.join("MacOS/fake")).unwrap(), "old");
    }
}
