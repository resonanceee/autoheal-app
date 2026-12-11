//! The GUI side of the agent's `ui` tool: the service sends `{"ui": …}` requests on a `fix` run's connection
//! (pipe.rs) and this process, in the user's session, answers them through `autoheal_a11y::Driver` (UI Automation on
//! Windows, Accessibility on macOS). While Autoheal has control a click-through banner stays on top, and moving the
//! mouse or pressing Esc takes control back at once: the driver refuses every later request of that run.
//!
//! macOS: the app needs the Accessibility permission; the frontend checks it (`a11y_status`) before it says yes to the
//! assistant's question and shows its guide when it is missing (`a11y_open_privacy`, `relaunch`).

use serde_json::{Value, json};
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
    let run = g.get_or_insert_with(|| Run { driver: autoheal_a11y::Driver::new(autoheal_a11y::platform(), OS), watching: None });
    // Opening a window or changing something is taking control: say so, and watch for the user taking it back.
    if run.watching.is_none() && matches!(req["op"].as_str(), Some("open" | "act" | "undo" | "apply" | "grant" | "bluetooth_on")) && run.driver.p.trusted() {
        let alive = Arc::new(AtomicBool::new(true));
        let (a, stop) = (alive.clone(), run.driver.stop.clone());
        let _ = std::thread::Builder::new().name("a11y-watch".into()).spawn(move || watch(&a, &stop));
        show_overlay();
        run.watching = Some(alive);
    }
    run.driver.handle(req)
}

/// The run ended: control goes back to the user, the next run starts fresh. True when Autoheal had taken control
/// (opened or operated another app's window), which may now cover Autoheal's own.
pub fn end() -> bool {
    let mut took = false;
    if let Some(r) = RUN.lock().unwrap_or_else(|e| e.into_inner()).take() {
        if let Some(a) = r.watching {
            a.store(false, Ordering::SeqCst);
            took = true;
        }
    }
    hide_overlay();
    took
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
            let _ = w.close();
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
            let _ = w.close();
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

/// `{needed, trusted, macos_major}`: `needed` this OS asks for a permission first (macOS), `trusted` it is granted.
#[tauri::command]
pub fn a11y_status() -> Value {
    #[cfg(target_os = "macos")]
    let trusted = autoheal_a11y::platform().trusted();
    #[cfg(not(target_os = "macos"))]
    let trusted = true;
    json!({"needed": cfg!(target_os = "macos"), "trusted": trusted, "macos_major": macos_major()})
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

/// Starts Autoheal again: some macOS versions apply a new Accessibility permission only to a new process.
#[tauri::command]
pub fn relaunch(app: AppHandle) {
    app.restart();
}
