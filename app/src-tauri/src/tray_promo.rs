//! Windows: keep Autoheal's tray icon next to the clock instead of under the ^ overflow, when the user says yes in the
//! tour. Undocumented but community-documented: Explorer keeps one subkey per tray icon under
//! `HKCU\Control Panel\NotifyIconSettings\<id>`, with the owning `ExecutablePath`; `IsPromoted=1` is what dragging the
//! icon out of the overflow sets. Only Autoheal's own entry is touched. Runs in the user's session (the GUI process).

#[cfg(windows)]
use std::process::Command;

#[cfg(any(windows, test))]
const KEY: &str = r"HKCU\Control Panel\NotifyIconSettings";

/// `stored` is an `ExecutablePath` value: a full path, or a known folder GUID followed by the rest
/// (`{6D809377-6AF0-444B-8957-A3773F02200E}\Autoheal\autoheal-app.exe` for Program Files). The GUID part is not
/// resolved: the rest must be the tail of `exe`, from a path separator on. Case-insensitive like Windows paths.
#[cfg(any(windows, test))]
fn path_matches(stored: &str, exe: &str) -> bool {
    let norm = |s: &str| s.trim().replace('/', "\\").to_lowercase();
    let (stored, exe) = (norm(stored), norm(exe));
    match stored.strip_prefix('{').and_then(|s| s.split_once('}')) {
        Some((_, rest)) => rest.len() > 1 && rest.starts_with('\\') && exe.ends_with(&rest),
        None => !stored.is_empty() && stored == exe,
    }
}

/// The subkey name of `exe`'s entry in `reg query <KEY> /s /v ExecutablePath` output (the last one if Windows kept
/// several, e.g. after an update moved the exe).
#[cfg(any(windows, test))]
fn find_entry(reg_output: &str, exe: &str) -> Option<String> {
    let prefix = format!("{}\\", KEY.replacen("HKCU", "HKEY_CURRENT_USER", 1)).to_lowercase();
    let mut key: Option<&str> = None;
    let mut found = None;
    for line in reg_output.lines() {
        let l = line.trim();
        if l.to_lowercase().starts_with(&prefix) {
            key = Some(&l[prefix.len()..]);
        } else if let (Some(k), Some((name, value))) = (key, l.split_once("REG_SZ")) {
            if name.trim().eq_ignore_ascii_case("ExecutablePath") && path_matches(value, exe) && !k.contains('\\') {
                found = Some(k.to_string());
            }
        }
    }
    found
}

/// reg.exe by full path (a bare name would search the exe's own folder first), without a console window.
#[cfg(windows)]
pub(crate) fn reg(args: &[&str]) -> Option<String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    let out = Command::new(std::path::Path::new(&root).join(r"System32\reg.exe"))
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// A REG_DWORD value (`reg query` prints it as `0x1`).
#[cfg(windows)]
pub fn reg_dword(key: &str, name: &str) -> Option<u32> {
    let out = reg(&["query", key, "/v", name])?;
    let hex = out.lines().find(|l| l.contains("REG_DWORD"))?.split_whitespace().last()?;
    u32::from_str_radix(hex.trim_start_matches("0x"), 16).ok()
}

/// Our entry's subkey name. Explorer adds it when the icon first shows, so wait a moment for it.
#[cfg(windows)]
fn our_entry() -> Option<String> {
    let exe = std::env::current_exe().ok()?.to_string_lossy().into_owned();
    for _ in 0..10 {
        if let Some(id) = reg(&["query", KEY, "/s", "/v", "ExecutablePath"]).and_then(|o| find_entry(&o, &exe)) {
            return Some(id);
        }
        std::thread::sleep(std::time::Duration::from_millis(300));
    }
    None
}

/// Sets `IsPromoted=1` on our entry and reads it back. Ok(subkey name) only when the value is there.
#[cfg(windows)]
fn promote() -> Result<String, String> {
    let id = our_entry().ok_or("Autoheal's tray entry was not found")?;
    let key = format!(r"{KEY}\{id}");
    reg(&["add", &key, "/v", "IsPromoted", "/t", "REG_DWORD", "/d", "1", "/f"]).ok_or("the tray setting could not be written")?;
    match reg_dword(&key, "IsPromoted") {
        Some(1) => Ok(id),
        _ => Err("the tray setting did not stick".into()),
    }
}

/// The user's answer, kept in the app's config folder: `{"tray_promote": bool, "tray_entry": "<subkey>"}`.
fn settings_path(app: &tauri::AppHandle) -> Option<std::path::PathBuf> {
    use tauri::Manager;
    Some(app.path().app_config_dir().ok()?.join("settings.json"))
}

fn load(app: &tauri::AppHandle) -> serde_json::Value {
    settings_path(app)
        .and_then(|p| std::fs::read(p).ok())
        .and_then(|b| serde_json::from_slice(&b).ok())
        .filter(serde_json::Value::is_object)
        .unwrap_or_else(|| serde_json::json!({}))
}

fn store(app: &tauri::AppHandle, promote: bool, entry: Option<&str>) {
    let Some(path) = settings_path(app) else { return };
    let mut s = load(app);
    s["tray_promote"] = promote.into();
    s["tray_entry"] = entry.into();
    let _ = std::fs::create_dir_all(path.parent().unwrap_or(&path));
    let _ = std::fs::write(&path, s.to_string());
}

/// The tour's "Yes": promote now and remember it. Ok(false) on macOS/Linux, which have no such setting.
#[tauri::command]
pub async fn tray_promote(app: tauri::AppHandle) -> Result<bool, String> {
    #[cfg(windows)]
    {
        let id = tauri::async_runtime::spawn_blocking(promote).await.map_err(|e| e.to_string())?;
        store(&app, true, id.as_deref().ok());
        id.map(|_| true)
    }
    #[cfg(not(windows))]
    {
        let _ = app;
        Ok(false)
    }
}

/// The tour's "No": remembered, so an update never promotes the icon.
#[tauri::command]
pub fn tray_decline(app: tauri::AppHandle) {
    store(&app, false, None);
}

/// Linux tour: where the tray icon can show. `desktop` is XDG_CURRENT_DESKTOP (e.g. "ubuntu:GNOME", "KDE");
/// `watcher`: a StatusNotifierWatcher owns its name on the session bus (the tray host the icon registers with; GNOME
/// has one only with the AppIndicator extension), None when that could not be asked. None off Linux.
#[derive(serde::Serialize)]
pub struct TrayHost {
    desktop: String,
    watcher: Option<bool>,
}

#[tauri::command]
pub fn tray_host() -> Option<TrayHost> {
    #[cfg(target_os = "linux")]
    {
        // dbus-send ships with the D-Bus daemon on every desktop; no D-Bus crate for one call.
        let out = std::process::Command::new("dbus-send")
            .args(["--session", "--print-reply", "--dest=org.freedesktop.DBus", "/org/freedesktop/DBus",
                "org.freedesktop.DBus.NameHasOwner", "string:org.kde.StatusNotifierWatcher"])
            .output()
            .ok()
            .filter(|o| o.status.success());
        Some(TrayHost {
            desktop: std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default(),
            watcher: out.and_then(|o| has_owner(&String::from_utf8_lossy(&o.stdout))),
        })
    }
    #[cfg(not(target_os = "linux"))]
    None
}

/// `dbus-send --print-reply` of NameHasOwner: `   boolean true` after the method-return line.
#[cfg(any(target_os = "linux", test))]
fn has_owner(reply: &str) -> Option<bool> {
    match reply.split_whitespace().skip_while(|w| *w != "boolean").nth(1) {
        Some("true") => Some(true),
        Some("false") => Some(false),
        _ => None,
    }
}

/// At start: after an update Windows may make a new entry for the new exe, hidden again. Promote that one, only if the
/// user said yes and only when the entry is new: one the user has since dragged back into the overflow stays there.
pub fn reapply(app: &tauri::AppHandle) {
    let s = load(app);
    if s["tray_promote"] != true {
        return;
    }
    #[cfg(windows)]
    {
        let app = app.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(2)); // the tray icon is created by the page
            if our_entry().is_some_and(|id| Some(id.as_str()) != s["tray_entry"].as_str()) {
                if let Ok(id) = promote() {
                    store(&app, true, Some(&id));
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXE: &str = r"C:\Program Files\Autoheal\autoheal-app.exe";

    #[test]
    fn matches_only_our_exe() {
        assert!(path_matches(r"{6D809377-6AF0-444B-8957-A3773F02200E}\Autoheal\autoheal-app.exe", EXE));
        assert!(path_matches(r"{6d809377-6af0-444b-8957-a3773f02200e}\AUTOHEAL\Autoheal-App.exe", EXE), "case");
        assert!(path_matches(r"C:\Program Files\Autoheal\autoheal-app.exe", EXE));
        assert!(!path_matches(r"{6D809377-6AF0-444B-8957-A3773F02200E}\Other\autoheal-app.exe", EXE));
        assert!(!path_matches(r"{6D809377-6AF0-444B-8957-A3773F02200E}\NotAutoheal\autoheal-app.exe2", EXE));
        assert!(!path_matches(r"{6D809377-6AF0-444B-8957-A3773F02200E}x-app.exe", EXE), "rest must start at a separator");
        assert!(!path_matches(r"{6D809377-6AF0-444B-8957-A3773F02200E}\", EXE));
        assert!(!path_matches(r"{6D809377-6AF0-444B-8957-A3773F02200E}\autoheal-app.exe", r"C:\x\my-autoheal-app.exe"));
        assert!(!path_matches("", EXE));
    }

    #[test]
    fn reads_name_has_owner_reply() {
        let reply = "method return time=1.2 sender=org.freedesktop.DBus -> destination=:1.99 serial=3 reply_serial=2\n   boolean true\n";
        assert_eq!(has_owner(reply), Some(true));
        assert_eq!(has_owner(&reply.replace("true", "false")), Some(false));
        assert_eq!(has_owner(""), None);
    }

    #[test]
    fn finds_our_subkey_in_reg_output() {
        let out = "\r\nHKEY_CURRENT_USER\\Control Panel\\NotifyIconSettings\\1234567890\r\n    ExecutablePath    REG_SZ    {F38BF404-1D43-42F2-9305-67DE0B28FC23}\\explorer.exe\r\n\r\n\
HKEY_CURRENT_USER\\Control Panel\\NotifyIconSettings\\5555\r\n    ExecutablePath    REG_SZ    {6D809377-6AF0-444B-8957-A3773F02200E}\\Autoheal\\autoheal-app.exe\r\n\r\n\
HKEY_CURRENT_USER\\Control Panel\\NotifyIconSettings\\5555\\UIO\r\n    ExecutablePath    REG_SZ    {6D809377-6AF0-444B-8957-A3773F02200E}\\Autoheal\\autoheal-app.exe\r\n\r\n\
Fine della ricerca: 3 corrispondenze trovate.\r\n";
        assert_eq!(find_entry(out, EXE).as_deref(), Some("5555"), "the entry itself, never a nested key");
        assert_eq!(find_entry(out, r"D:\elsewhere\app.exe"), None);
        assert_eq!(find_entry("", EXE), None);
    }
}
