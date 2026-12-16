//! The GUI side of the agent's `ui` tool: the service sends `{"ui": …}` requests on a `fix` run's connection
//! (pipe.rs) and this process, in the user's session, answers them through `autoheal_a11y::Driver` (UI Automation on
//! Windows, Accessibility on macOS). While Autoheal has control a click-through banner stays on top, and moving the
//! mouse or pressing Esc takes control back at once: the driver refuses every later request of that run.
//!
//! macOS: the app needs the Accessibility permission; the frontend checks it (`a11y_status`) before it says yes to the
//! assistant's question and shows its guide when it is missing (`a11y_open_privacy`, `relaunch`).

use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindowBuilder};

const OS: &str = if cfg!(windows) { "windows" } else if cfg!(target_os = "macos") { "macos" } else { "linux" };
const OVERLAY: &str = "overlay";
/// The pointer moving more than this (screen pixels) is the user taking back control.
const MOVED: f64 = 4.0;
/// The click on "Yes" may still be settling when control starts: the pointer is watched from then on.
const GRACE: Duration = Duration::from_millis(500);

/// This run's driver, and the flag that keeps its watcher going.
struct Run {
    driver: autoheal_a11y::Driver<dyn autoheal_a11y::Platform + Send>,
    watching: Option<Arc<AtomicBool>>,
    /// The driver met macOS's authorization prompt (`needs_auth`): it is the user's to answer.
    auth: bool,
}

static RUN: Mutex<Option<Run>> = Mutex::new(None);
static APP: OnceLock<AppHandle> = OnceLock::new();

pub fn init(app: &AppHandle) {
    let _ = APP.set(app.clone());
}

/// Whether this OS can operate apps at all (the service offers the tool only then).
pub fn supported() -> bool {
    cfg!(any(windows, target_os = "macos"))
}

/// One request from the service; the answer goes back on the same connection.
pub async fn handle(req: Value) -> Value {
    tauri::async_runtime::spawn_blocking(move || handle_now(&req))
        .await
        .unwrap_or_else(|e| json!({"ok": false, "error": "failed", "message": e.to_string()}))
}

fn handle_now(req: &Value) -> Value {
    let mut g = RUN.lock().unwrap_or_else(|e| e.into_inner());
    let run = g.get_or_insert_with(|| Run { driver: autoheal_a11y::Driver::new(autoheal_a11y::platform(), OS), watching: None, auth: false });
    // Opening a window or changing something is taking control: say so, and watch for the user taking it back.
    if run.watching.is_none() && matches!(req["op"].as_str(), Some("open" | "act" | "undo" | "apply" | "check" | "grant" | "bluetooth_on")) && run.driver.p.trusted() {
        let alive = Arc::new(AtomicBool::new(true));
        let (a, stop) = (alive.clone(), run.driver.stop.clone());
        let _ = std::thread::Builder::new().name("a11y-watch".into()).spawn(move || watch(&a, &stop));
        show_overlay();
        run.watching = Some(alive);
    }
    let r = run.driver.handle(req);
    run.auth |= r["error"] == "needs_auth";
    r
}

/// The run ended: control goes back to the user, the next run starts fresh. `took`: Autoheal had taken control
/// (opened or operated another app's window), which may now cover Autoheal's own; `auth`: macOS's authorization
/// prompt came up, which Autoheal must not take the focus from.
pub fn end() -> End {
    let mut e = End::default();
    if let Some(mut r) = RUN.lock().unwrap_or_else(|e| e.into_inner()).take() {
        e.auth = r.auth;
        // A classic dialog the run changed and applied is closed with its OK (the driver's `finish`).
        let _ = r.driver.handle(&json!({"op": "finish"}));
        if let Some(a) = r.watching {
            a.store(false, Ordering::SeqCst);
            e.took = true;
        }
    }
    hide_overlay();
    e
}

#[derive(Default)]
pub struct End {
    pub took: bool,
    pub auth: bool,
}

/// Stops the driver when the pointer moves or Esc goes down, until the run ends.
fn watch(alive: &AtomicBool, stop: &AtomicBool) {
    // shortcut: its own platform instance for two cheap reads (on Windows an idle UIA worker thread per run); share
    // the driver's once pointer/esc move out of the trait.
    let p = autoheal_a11y::platform();
    std::thread::sleep(GRACE);
    let start = p.pointer();
    while alive.load(Ordering::SeqCst) && !stop.load(Ordering::SeqCst) {
        std::thread::sleep(Duration::from_millis(50));
        let moved = matches!((start, p.pointer()), (Some(a), Some(b)) if (a.0 - b.0).abs() + (a.1 - b.1).abs() > MOVED);
        if moved || p.esc_down() {
            stop.store(true, Ordering::SeqCst);
            hide_overlay();
            return;
        }
    }
}

/// The banner's words in the user's language (pipe.rs keeps the app's locale).
fn banner() -> &'static str {
    match crate::pipe::locale().get(..2).unwrap_or("") {
        "it" => "Autoheal sta lavorando. Muovi il mouse o premi Esc per riprendere il controllo.",
        "de" => "Autoheal arbeitet. Bewegen Sie die Maus oder drücken Sie Esc, um die Steuerung zurückzunehmen.",
        "ru" => "Autoheal работает. Пошевелите мышью или нажмите Esc, чтобы вернуть управление.",
        _ => "Autoheal is working. Move the mouse or press Esc to take back control.",
    }
}

fn show_overlay() {
    let Some(app) = APP.get().cloned() else { return };
    let text = banner();
    let _ = app.clone().run_on_main_thread(move || {
        if let Some(w) = app.get_webview_window(OVERLAY) {
            // destroy, not close: a close request goes through lib.rs's handler, which hid the banner (a second
            // one with the same label then never showed) and told the page the app was closed.
            let _ = w.destroy();
        }
        let (w, h) = (620.0, 76.0);
        let x = app.primary_monitor().ok().flatten().map_or(200.0, |m| (m.size().width as f64 / m.scale_factor() - w) / 2.0);
        let built = WebviewWindowBuilder::new(&app, OVERLAY, WebviewUrl::App("overlay.html".into()))
            .title("Autoheal")
            .initialization_script(format!("window.__AUTOHEAL_OVERLAY = {};", serde_json::to_string(text).unwrap_or_default()))
            .inner_size(w, h)
            .position(x.max(0.0), 28.0)
            .decorations(false)
            .transparent(true)
            .shadow(false)
            .resizable(false)
            .always_on_top(true)
            .visible_on_all_workspaces(true)
            .skip_taskbar(true)
            .focused(false)
            .focusable(false)
            .build();
        if let Ok(w) = built {
            // Click-through: the user's clicks reach what is under it (and moving the mouse is what stops Autoheal).
            let _ = w.set_ignore_cursor_events(true);
        }
    });
}

fn hide_overlay() {
    let Some(app) = APP.get().cloned() else { return };
    let _ = app.clone().run_on_main_thread(move || {
        if let Some(w) = app.get_webview_window(OVERLAY) {
            let _ = w.destroy();
        }
    });
}

/// macOS's major version (13 = Ventura, the first with System Settings); None elsewhere.
pub(crate) fn macos_major() -> Option<u32> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let out = std::process::Command::new("/usr/bin/sw_vers").arg("-productVersion").output().ok()?;
    String::from_utf8_lossy(&out.stdout).trim().split('.').next()?.parse().ok()
}

/// The permission is granted (macOS: AXIsProcessTrusted, never the prompting variant); nothing to grant elsewhere.
fn trusted() -> bool {
    #[cfg(target_os = "macos")]
    return autoheal_a11y::platform().trusted();
    #[cfg(not(target_os = "macos"))]
    true
}

/// The running app: the `.app` around this exe (macOS), else the exe itself (Windows, Linux, a dev build).
pub(crate) fn own_path() -> PathBuf {
    let exe = std::env::current_exe().unwrap_or_default();
    let exe = std::fs::canonicalize(&exe).unwrap_or(exe);
    bundle_of(&exe).to_path_buf()
}

fn bundle_of(exe: &Path) -> &Path {
    exe.ancestors().find(|p| p.extension().is_some_and(|e| e == "app")).unwrap_or(exe)
}

/// `autoheal-app --a11y-status` (release test, docs/signing.md): `{"trusted", "path"}`.
pub fn status_line() -> String {
    json!({"trusted": trusted(), "path": own_path().display().to_string()}).to_string()
}

/// Autoheal bundles other than `own` that System Settings' + could pick instead (issue #37), from `found` (the
/// existing ones among the usual places): `outside` this app is not the one in /Applications, `volumes` the mounted
/// disk images holding one (by name, as Finder shows them), `copies` the others.
fn copies(own: &Path, found: &[PathBuf]) -> Value {
    let (vols, rest): (Vec<&PathBuf>, Vec<&PathBuf>) = found.iter().filter(|p| p.as_path() != own).partition(|p| p.starts_with("/Volumes"));
    json!({
        "outside": own.parent() != Some(Path::new("/Applications")),
        "volumes": vols.iter().filter_map(|p| p.components().nth(2)).map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>(),
        "copies": rest.iter().map(|p| p.display().to_string()).collect::<Vec<_>>(),
    })
}

/// The Autoheal.app bundles that exist on mounted volumes, in ~/Applications and in ~/Downloads.
fn found() -> Vec<PathBuf> {
    // shortcut: only volumes named Autoheal* (the DMG's name; macOS adds " 1", " 2"), so a hung network volume is never
    // touched; a renamed one is missed. Look into every volume if that ever matters.
    let mut c: Vec<PathBuf> = std::fs::read_dir("/Volumes").into_iter().flatten().flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("Autoheal"))
        .map(|e| e.path().join("Autoheal.app"))
        .collect();
    if let Some(h) = std::env::var_os("HOME") {
        c.extend(["Applications", "Downloads"].map(|d| Path::new(&h).join(d).join("Autoheal.app")));
    }
    c.retain(|p| p.exists());
    c
}

/// `{needed, trusted, macos_major, path, outside, volumes, copies}`: `needed` this OS asks for a permission first
/// (macOS), `trusted` it is granted, `path` this app; the rest is `copies` on macOS (nothing found elsewhere).
#[tauri::command]
pub fn a11y_status() -> Value {
    let mac = cfg!(target_os = "macos");
    let own = own_path();
    let mut v = if mac { copies(&own, &found()) } else { json!({"outside": false, "volumes": [], "copies": []}) };
    v["needed"] = mac.into();
    v["trusted"] = trusted().into();
    v["macos_major"] = json!(macos_major());
    v["path"] = own.display().to_string().into();
    v
}

/// Opens Privacy & Security > Accessibility (System Settings, macOS 13+) or Security & Privacy > Privacy >
/// Accessibility (System Preferences, 10.15 to 12). Nothing elsewhere.
#[tauri::command]
pub fn a11y_open_privacy() -> Result<(), String> {
    let url = match macos_major() {
        None => return Ok(()),
        Some(m) if m >= 13 => "x-apple.systempreferences:com.apple.settings.PrivacySecurity.extension?Privacy_Accessibility",
        Some(_) => "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility",
    };
    std::process::Command::new("/usr/bin/open").arg(url).status().map_err(|e| e.to_string()).map(|_| ())
}

/// Logs into the home router's page with the password the user typed in Autoheal's window (issue #41): it goes only
/// to the accessibility driver here, never to the service, the model or a log. Answers whether it worked, nothing else.
#[tauri::command]
pub async fn router_login(app: String, page: String, secret: String) -> Value {
    if !page.starts_with("router:") {
        return json!({"ok": false, "error": "not_allowed"});
    }
    tauri::async_runtime::spawn_blocking(move || {
        let o = handle_now(&json!({"op": "open", "app": app, "page": page}));
        let r = if o["ok"] == true { handle_now(&json!({"op": "login", "secret": secret})) } else { o };
        end();
        json!({"ok": r["ok"] == true, "logged_in": r["logged_in"] == true, "error": r["error"]})
    })
    .await
    .unwrap_or_else(|_| json!({"ok": false, "error": "failed"}))
}

/// Starts Autoheal again: some macOS versions apply a new Accessibility permission only to a new process.
#[tauri::command]
pub fn relaunch(app: AppHandle) {
    // macOS: open the bundle through Launch Services once this process is gone, so the Dock matches the new process to
    // a kept Dock icon (a direct exec, as app.restart() does, shows a second icon) and the permission sees a normal launch.
    #[cfg(target_os = "macos")]
    if let Some(bundle) = std::env::current_exe().ok().and_then(|e| app_bundle(&e)) {
        let wait = format!("while kill -0 {} 2>/dev/null; do sleep 0.2; done; exec /usr/bin/open \"$0\"", std::process::id());
        if std::process::Command::new("/bin/sh").args(["-c", &wait]).arg(&bundle).spawn().is_ok() {
            app.exit(0);
            return;
        }
    }
    app.restart();
}

/// The .app bundle an executable runs from (`X.app/Contents/MacOS/exe` gives `X.app`).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn app_bundle(exe: &Path) -> Option<PathBuf> {
    let b = exe.parent()?.parent()?.parent()?;
    (b.extension()? == "app").then(|| b.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundle_of_the_running_exe() {
        assert_eq!(app_bundle(Path::new("/Applications/Autoheal.app/Contents/MacOS/autoheal-app")), Some(PathBuf::from("/Applications/Autoheal.app")));
        assert_eq!(app_bundle(Path::new("/home/a/target/release/autoheal-app")), None);
    }

    #[test]
    fn other_autoheal_copies_the_plus_could_pick() {
        let own = Path::new("/Applications/Autoheal.app");
        let found = ["/Volumes/Autoheal/Autoheal.app", "/Volumes/Autoheal 1/Autoheal.app", "/Users/a/Downloads/Autoheal.app"].map(PathBuf::from);
        assert_eq!(copies(own, &found), json!({"outside": false, "volumes": ["Autoheal", "Autoheal 1"], "copies": ["/Users/a/Downloads/Autoheal.app"]}));
        assert_eq!(copies(own, &[]), json!({"outside": false, "volumes": [], "copies": []}));
        // Started from a disk image: that one is this app, not a copy to eject; the one in /Applications is no copy either.
        let dmg = Path::new("/Volumes/Autoheal/Autoheal.app");
        assert_eq!(copies(dmg, &found[..1]), json!({"outside": true, "volumes": [], "copies": []}));
        assert_eq!(copies(Path::new("/Users/a/Applications/Autoheal.app"), &[])["outside"], true);
    }

    #[test]
    fn the_bundle_around_the_exe() {
        assert_eq!(bundle_of(Path::new("/Applications/Autoheal.app/Contents/MacOS/autoheal-app")), Path::new("/Applications/Autoheal.app"));
        assert_eq!(bundle_of(Path::new("/x/target/debug/autoheal-app")), Path::new("/x/target/debug/autoheal-app"));
    }
}
