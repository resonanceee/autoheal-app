//! macOS, installed from the DMG: no installer runs as root, so the app sets up its helper (the root launchd service,
//! `autoheal service install`) itself, and removes it with uninstall.sh, both after the standard macOS password prompt
//! (`do shell script … with administrator privileges`, which needs no Developer ID; SMAppService would). Other OSes and
//! dev builds: nothing to do (their installers set the service up).
//!
//! What root runs is checked first: /Applications is writable by the user, so the bundle's files could be swapped by
//! anything running as them. Root copies the file into a fresh root-only folder, compares the copy's SHA-256 with the
//! one compiled into this signed app (tools/build-macos.sh), and runs only the copy, so nothing can change it between
//! the check and the run. Left open: code running as the user can show its own password prompt anyway, or replace the
//! whole app before it starts; macOS code signing of the app itself is what covers that (Gatekeeper, and a Developer ID
//! once there is one).

use serde_json::json;
use tauri::{AppHandle, Manager};

/// SHA-256 of the signed service exe and of uninstall.sh in this bundle; set only by tools/build-macos.sh.
const HELPER_SUM: Option<&str> = option_env!("AUTOHEAL_HELPER_SHA256");
const UNINSTALL_SUM: Option<&str> = option_env!("AUTOHEAL_UNINSTALL_SHA256");
/// This app's build (tools/build-macos.sh; the bundled service has the same): a service of another build is set up again,
/// so an app dragged over an older one of the same version still updates its helper.
const BUILD: Option<&str> = option_env!("AUTOHEAL_BUILD");

/// Runs as root, as `sh -c ROOT_SCRIPT autoheal <temp root> <file> <sha256> <args>…`: the copy-check-run described
/// above. TEMP_ROOT is sticky, so nobody else can rename or replace the 0700 folder mktemp makes there (an argument, not
/// the environment, which root inherits from the app). `cp -X` drops the download's quarantine attribute (Gatekeeper
/// would stop a quarantined exe). `${1+"$@"}`: macOS's sh (bash 3.2) calls an empty "$@" unbound under `set -u`.
const ROOT_SCRIPT: &str = r#"set -eu
tmp=$1 src=$2 sum=$3
shift 3
d=$(/usr/bin/mktemp -d "$tmp/autoheal.XXXXXX")
trap '/bin/rm -rf "$d"' EXIT
/bin/cp -X "$src" "$d/f"
got=$(/usr/bin/shasum -a 256 "$d/f")
[ "${got%% *}" = "$sum" ] || { echo "$src is not the file this Autoheal app was built with." >&2; exit 1; }
"$d/f" ${1+"$@"}
"#;
const TEMP_ROOT: &str = "/private/var/tmp";

/// `osascript <this> <prompt> <sh -c args>…`: `quoted form of` quotes each argument for /bin/sh (Apple TN2065), so no
/// path or text can break out of it. Arguments, not text pasted into the script, so AppleScript quoting never matters.
const APPLESCRIPT: [&str; 7] = [
    "on run argv",
    "set cmd to \"/bin/sh -c\"",
    "repeat with a in rest of argv",
    "set cmd to cmd & \" \" & quoted form of (a as text)",
    "end repeat",
    "do shell script cmd with prompt (item 1 of argv) with administrator privileges",
    "end run",
];

/// The bundle's Contents folder (this exe is Contents/MacOS/autoheal-app).
fn contents() -> Result<std::path::PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    exe.parent().and_then(|p| p.parent()).map(|p| p.to_path_buf()).ok_or_else(|| "no app bundle".into())
}

/// Runs `file args…` as root behind the password prompt showing `prompt`. Err("cancelled") when the user cancels it.
async fn as_root(prompt: String, file: std::path::PathBuf, sum: Option<&'static str>, args: &'static [&'static str]) -> Result<(), String> {
    let sum = sum.ok_or("this build has no helper to set up")?;
    tauri::async_runtime::spawn_blocking(move || {
        let mut cmd = std::process::Command::new("/usr/bin/osascript");
        for line in APPLESCRIPT {
            cmd.args(["-e", line]);
        }
        let out = cmd.arg(prompt).args([ROOT_SCRIPT, "autoheal", TEMP_ROOT]).arg(file).arg(sum).args(args).output().map_err(|e| e.to_string())?;
        if out.status.success() {
            return Ok(());
        }
        let err = String::from_utf8_lossy(&out.stderr);
        // AppleScript's "User canceled." error number.
        Err(if err.contains("(-128)") { "cancelled".into() } else { err.trim().to_owned() })
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Whether the helper needs setting up: "missing" (no service answers), "outdated" (older than this app, or another build), or
/// None. Only for a built macOS app; a dev build or another OS never asks.
#[tauri::command]
pub async fn helper_needed(app: AppHandle) -> Option<&'static str> {
    if !cfg!(target_os = "macos") || HELPER_SUM.is_none() {
        return None;
    }
    // Installed but not answering yet (just started, or just set up): give it a few seconds.
    let installed = std::path::Path::new("/Library/LaunchDaemons/com.autoheal.service.plist").exists();
    for _ in 0..if installed { 6 } else { 1 } {
        if let Ok(s) = crate::pipe::request("status", json!({}), |_| {}).await {
            let v = &app.package_info().version;
            let other_build = BUILD.is_some_and(|b| s["build"].as_str() != Some(b));
            return (older(s["version"].as_str(), [v.major, v.minor, v.patch]) || other_build).then_some("outdated");
        }
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    }
    Some("missing")
}

/// A service without a version predates the field, so it is older too.
fn older(service: Option<&str>, app: [u64; 3]) -> bool {
    let parts = |v: &str| v.split(['.', '-', '+']).take(3).map(|p| p.parse::<u64>().unwrap_or(0)).collect::<Vec<_>>();
    service.is_none_or(|v| parts(v).as_slice() < app.as_slice())
}

/// Sets up (or updates) the helper: runs this bundle's `autoheal service install` as root.
#[tauri::command]
pub async fn helper_install(prompt: String) -> Result<(), String> {
    as_root(prompt, contents()?.join("MacOS/autoheal"), HELPER_SUM, &["service", "install"]).await
}

/// Removes Autoheal (uninstall.sh: the service, the app in /Applications; history is kept), then quits.
#[tauri::command]
pub async fn helper_uninstall(app: AppHandle, prompt: String) -> Result<(), String> {
    as_root(prompt, contents()?.join("Resources/uninstall.sh"), UNINSTALL_SUM, &[]).await?;
    app.exit(0);
    Ok(())
}

/// The "Uninstall Autoheal…" item of the macOS app menu (built macOS app only); `helper_menu` sets its text.
pub struct UninstallItem(tauri::menu::MenuItem<tauri::Wry>);

/// The default macOS menu with "Uninstall Autoheal…" above Quit; choosing it asks the page to confirm.
pub fn add_menu(app: &AppHandle) -> tauri::Result<()> {
    if !cfg!(target_os = "macos") || UNINSTALL_SUM.is_none() {
        return Ok(());
    }
    use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
    let menu = Menu::default(app)?;
    let item = MenuItem::with_id(app, "uninstall", "Uninstall Autoheal…", true, None::<&str>)?;
    if let Some(first) = menu.items()?.first().and_then(|m| m.as_submenu()) {
        // The app menu ends with: separator, Quit.
        let quit = first.items()?.len().saturating_sub(1);
        first.insert_items(&[&item, &PredefinedMenuItem::separator(app)?], quit)?;
    }
    app.set_menu(menu)?;
    app.on_menu_event(|app, e| {
        if e.id() == "uninstall" {
            if let Some(w) = app.get_webview_window("main") {
                let _ = (w.unminimize(), w.show(), w.set_focus());
            }
            let _ = tauri::Emitter::emit(app, "uninstall-request", ());
        }
    });
    app.manage(UninstallItem(item));
    Ok(())
}

/// The menu item's text in the user's language.
#[tauri::command]
pub fn helper_menu(app: AppHandle, label: String) {
    if let Some(i) = app.try_state::<UninstallItem>() {
        let _ = i.0.set_text(label);
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    #[test]
    fn an_older_or_unversioned_service_is_set_up_again() {
        let app = [0, 2, 0];
        assert!(super::older(None, app));
        assert!(super::older(Some("0.1.9"), app));
        assert!(super::older(Some("0.1"), app));
        assert!(!super::older(Some("0.2.0"), app));
        assert!(!super::older(Some("0.10.0"), app));
        assert!(!super::older(Some("1.0.0-beta"), app));
    }

    /// The root script (here as the user, in a temp folder of the test's own) runs the checked copy with its arguments,
    /// none included, and refuses a file whose SHA-256 isn't the expected one.
    #[test]
    fn root_script_runs_only_the_expected_file() {
        let dir = std::env::temp_dir().join(format!("autoheal-helper-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("it's \"odd\" $(x).sh");
        std::fs::write(&f, "#!/bin/sh\necho ran \"$#\" \"$@\"\n").unwrap();
        std::fs::set_permissions(&f, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        let sum = std::process::Command::new("/usr/bin/shasum").args(["-a", "256"]).arg(&f).output().unwrap();
        let sum = String::from_utf8(sum.stdout).unwrap().split(' ').next().unwrap().to_owned();
        let run = |s: &str, args: &[&str]| {
            std::process::Command::new("/bin/sh").args(["-c", super::ROOT_SCRIPT, "autoheal"]).arg(&dir).arg(&f).arg(s).args(args).output().unwrap()
        };
        let (two, none, bad) = (run(&sum, &["a b", "c"]), run(&sum, &[]), run(&"0".repeat(64), &[]));
        let left = std::fs::read_dir(&dir).unwrap().count();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(String::from_utf8_lossy(&two.stdout), "ran 2 a b c\n", "{}", String::from_utf8_lossy(&two.stderr));
        assert_eq!(String::from_utf8_lossy(&none.stdout), "ran 0\n", "{}", String::from_utf8_lossy(&none.stderr));
        assert!(!bad.status.success() && bad.stdout.is_empty());
        assert_eq!(left, 1, "only the file itself: every copy is removed");
    }
}
