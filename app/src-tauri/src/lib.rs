// The phones have no service, tray or menus: mobile.rs answers the same commands; the desktop ones stay unused there.
#![cfg_attr(mobile, allow(dead_code, unused_imports, unreachable_code))]

#[cfg(desktop)]
mod a11y;
#[cfg(mobile)]
#[path = "a11y_none.rs"]
mod a11y;
#[cfg(mobile)]
mod mobile;
#[cfg(desktop)]
mod helper;
mod pipe;
mod report;
#[cfg(desktop)]
mod stt;
#[cfg(desktop)]
mod tray_promo;
#[cfg(desktop)]
mod update;

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use serde_json::{Value, json};
use tauri::image::Image;
use tauri::ipc::Channel;
#[cfg(desktop)]
use tauri::menu::{Menu, MenuItem};
#[cfg(desktop)]
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize, WindowEvent};

// All engine calls go through the service (Windows: named pipe, Linux and macOS: Unix socket); a dev build falls back
// to the frontend's mock when they fail.

/// Health of the service + whether the machine is online: `{"online": bool}`.
#[tauri::command]
async fn status() -> Result<Value, String> {
    pipe::request("status", json!({}), |_| {}).await
}

/// Diagnose + fix. `params` = `{category, text?, answer?, escalate?, run_id?, conversation_id?}` (passed through as is);
/// progress streams through `on_progress`.
#[tauri::command]
async fn run(app: AppHandle, mut params: Value, on_progress: Channel<Value>) -> Result<Value, String> {
    if let Some(id) = params["conversation_id"].as_str() {
        CHATS.lock().unwrap_or_else(|e| e.into_inner()).insert(id.to_owned());
    }
    // This window can operate Settings for the assistant (a11y.rs): the service may then offer it the `ui` tool.
    if let Some(o) = params.as_object_mut().filter(|_| a11y::supported()) {
        o.insert("ui".into(), json!(true));
    }
    let r = pipe::request("fix", params, |p| {
        let _ = on_progress.send(p);
    })
    .await;
    // Once the run is over, never in the middle of what it does: the user must see its question or its end.
    back(&app, a11y::end(), &r);
    r
}

/// After a run or an Undo: Autoheal's window comes back in front (`bring_back`), except while macOS's authorization
/// prompt waits in System Settings (macOS 26 may cancel it when that window loses focus): then the Dock icon bounces
/// once and the question waits in Autoheal's window.
fn back(app: &AppHandle, e: a11y::End, r: &Result<Value, String>) {
    #[cfg(mobile)]
    return;
    if bring_back(&e, r) {
        front(app);
    } else if e.auth
        && let Some(w) = app.get_webview_window("main")
    {
        #[cfg(desktop)]
        let _ = w.request_user_attention(Some(tauri::UserAttentionType::Informational));
    }
}

/// Whether Autoheal's window comes back in front after a run: it took control (the windows it drove may cover it,
/// and the user would think it stuck), or the answer asks the user something (a Yes/No, a choice, a question). Not
/// for a plain result without control taken: "open Spotify" leaves Spotify in front, as asked. Never while macOS's
/// authorization prompt is up (`back`).
#[cfg(mobile)]
fn front(_: &AppHandle) {}

fn bring_back(e: &a11y::End, r: &Result<Value, String>) -> bool {
    !e.auth && (e.took || r.as_ref().is_ok_and(|v| v["needs_user"].is_object()))
}

/// Shows the main window in front of the others, without leaving it there: unminimized, shown, focused; above the
/// other windows until the user comes to it (or a minute passes), because macOS 14+ may refuse to activate an app
/// that isn't frontmost and Windows a process that isn't in the foreground; the Dock icon bounces or the taskbar
/// button flashes once when focus didn't come.
#[cfg(desktop)]
fn front(app: &AppHandle) {
    let Some(w) = app.get_webview_window("main") else { return };
    if w.is_focused().unwrap_or(false) && !w.is_minimized().unwrap_or(false) {
        return;
    }
    let minimized = w.is_minimized().unwrap_or(false);
    let _ = w.unminimize();
    let _ = w.show();
    tauri::async_runtime::spawn(async move {
        // macOS and Linux drop a focus asked for while the window is still coming back from the Dock or taskbar.
        if minimized {
            tokio::time::sleep(std::time::Duration::from_millis(350)).await;
        }
        let _ = w.set_always_on_top(true);
        let _ = w.set_focus();
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        if !w.is_focused().unwrap_or(true) {
            let _ = w.request_user_attention(Some(tauri::UserAttentionType::Informational));
        }
        for _ in 0..240 {
            if w.is_focused().unwrap_or(true) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        }
        let _ = w.set_always_on_top(false);
    });
}

/// The user's language (BCP 47, e.g. "it-IT"): every later request and the event subscription carry it, so the
/// service answers in it. The frontend calls this at start and whenever the user picks another language.
#[tauri::command]
fn set_locale(locale: String) {
    pipe::set_locale(locale);
}

/// The user's preferences kept by the service (`{"auto_brightness": bool}`); `set` changes the given fields.
#[tauri::command]
async fn prefs(set: Option<Value>) -> Result<Value, String> {
    pipe::request("prefs", set.map_or_else(|| json!({}), |s| json!({ "set": s })), |_| {}).await
}

/// Beta: a click in Ask Autoheal only the app sees (Details, Done...), for the shared conversation; best effort.
#[tauri::command]
async fn chat_event(conversation_id: String, action: String, label: Option<String>) -> Result<Value, String> {
    pipe::request("telemetry", json!({ "conversation_id": conversation_id, "action": action, "label": label }), |_| {}).await
}

/// "Report a problem": with `send` false the exact JSON it would send (shown to the user first); true sends it:
/// `{"id"}` or `{"error": "rate_limited" | "unreachable"}`.
#[tauri::command]
async fn report_problem(run_ids: Vec<String>, conversation_id: Option<String>, messages: Vec<String>, comment: String, send: bool) -> Result<Value, String> {
    pipe::request("report_problem", json!({ "run_ids": run_ids, "conversation_id": conversation_id, "messages": messages, "comment": comment, "send": send }), |_| {}).await
}

/// Accounts: `{flow, url}` (the page opens the url in the browser) or `{"error": "unreachable"}`.
#[tauri::command]
async fn sign_in(lang: String) -> Result<Value, String> {
    pipe::request("sign_in", json!({ "lang": lang }), |_| {}).await
}

/// `{"status": "pending" | "done" | "expired"}` or `{"error": …}`; the session itself stays in the service.
#[tauri::command]
async fn sign_in_poll(flow: String) -> Result<Value, String> {
    pipe::request("sign_in_poll", json!({ "flow": flow }), |_| {}).await
}

#[tauri::command]
async fn sign_out() -> Result<Value, String> {
    pipe::request("sign_out", json!({}), |_| {}).await
}

/// The phone view and Phone tile: the service's phone check (a result with `phone`: none | seen | read).
#[tauri::command]
async fn phone_check() -> Result<Value, String> {
    pipe::request("phone_check", json!({}), |_| {}).await
}

/// The phone view's state for the phone that asked (`{id, state, summary?, findings?}`): `{"ok": true}` or `{"error": …}`.
#[tauri::command]
async fn link_report(report: Value) -> Result<Value, String> {
    pipe::request("link_report", report, |_| {}).await
}

/// Deletes the signed-in account (its email, sessions and sign-in methods) on the proxy: `{"ok": true}` or `{"error": …}`.
#[tauri::command]
async fn delete_account() -> Result<Value, String> {
    pipe::request("delete_account", json!({}), |_| {}).await
}

/// Hides a background flag from this user (`again`: shows it again); answers their prefs.
#[tauri::command]
async fn dismiss(category: String, root_cause: String, again: bool) -> Result<Value, String> {
    pipe::request(if again { "undismiss" } else { "dismiss" }, json!({ "category": category, "root_cause": root_cause }), |_| {}).await
}

/// Records the user's answer for a possibly deliberate state (issue #53): keep, fixed or reset; answers their prefs.
#[tauri::command]
async fn choose(category: String, root_cause: String, decision: String) -> Result<Value, String> {
    pipe::request("choose", json!({ "category": category, "root_cause": root_cause, "decision": decision }), |_| {}).await
}

/// Ends the connection watch (issue #45) now: `{"stopped": bool}`.
#[tauri::command]
async fn watch_stop() -> Result<Value, String> {
    pipe::request("watch_stop", json!({}), |_| {}).await
}

/// Ask Autoheal conversations this app session started; the service forgets them when the chat is cleared or the app
/// quits (the chat never outlives the app).
static CHATS: std::sync::Mutex<std::collections::BTreeSet<String>> = std::sync::Mutex::new(std::collections::BTreeSet::new());

/// "New chat", or the window closed: the service drops every conversation of this session. Best effort: one the
/// service doesn't reach is forgotten there after 30 idle minutes anyway.
#[tauri::command]
async fn forget_chats() {
    let ids = std::mem::take(&mut *CHATS.lock().unwrap_or_else(|e| e.into_inner()));
    for id in ids {
        let _ = pipe::request("forget", json!({ "conversation_id": id }), |_| {}).await;
    }
}

#[tauri::command]
fn cancel() {
    pipe::cancel();
}

/// Undo of a run; a setting it changed through the `ui` tool goes back through this window (a11y.rs).
#[tauri::command]
async fn rollback(app: AppHandle, run_id: String, language: Option<String>) -> Result<Value, String> {
    let r = pipe::request("rollback", json!({ "run_id": run_id, "ui": a11y::supported(), "language": language }), |_| {}).await;
    // Settings opened to put a change back may cover the window that shows the undo's result; not while macOS asks
    // for the user's approval to put it back.
    back(&app, a11y::end(), &Ok(Value::Null));
    r
}

/// Past runs, newest first.
#[tauri::command]
async fn history() -> Result<Value, String> {
    pipe::request("report", json!({}), |_| {}).await
}

/// Once per machine, read-only: the first scan's report, or `{"skipped": true}`.
#[tauri::command]
async fn first_scan() -> Result<Value, String> {
    pipe::request("first_scan", json!({}), |_| {}).await
}

/// Looks for a deleted file by part of its name (Windows: Recycle Bin, restore points, File History; macOS: Trash, Time
/// Machine; Linux: Trash, snapshots; and the Dropbox cache).
/// `folder` = desktop | documents | downloads | pictures; none = the whole user profile. `cancel` stops it.
#[tauri::command]
async fn recover_search(query: String, folder: Option<String>) -> Result<Value, String> {
    let mut params = json!({ "query": query });
    if let Some(f) = folder {
        params["folder"] = json!(f);
    }
    pipe::request("recover_search", params, |_| {}).await
}

/// Copies one found file or folder (`id` from `recover_search` / `recover_missing`) to Desktop/Recovered by Autoheal:
/// `{path, run_id}`. A folder streams `{step, pct}` through `on_progress`; `cancel` stops it and the service removes
/// the partial copy.
#[tauri::command]
async fn recover_restore(id: String, on_progress: Channel<Value>) -> Result<Value, String> {
    pipe::request("recover_restore", json!({ "id": id }), |p| {
        let _ = on_progress.send(p);
    })
    .await
}

/// A preview of one find (`id` from `recover_search` / `recover_missing`, or the chat's finds), read-only: a folder's
/// first items, an image, a text's first lines, a PDF (Windows), or `{"kind": "none"}`.
#[tauri::command]
async fn recover_preview(id: String) -> Result<Value, String> {
    pipe::request("recover_preview", json!({ "id": id }), |_| {}).await
}

/// The restore points and File History (macOS: Time Machine; Linux: snapshots) that hold an earlier copy of `folder`
/// (none = the user profile).
#[tauri::command]
async fn recover_points(folder: Option<String>) -> Result<Value, String> {
    pipe::request("recover_points", json!({ "folder": folder }), |_| {}).await
}

/// What `folder` had in one of those copies (`source`, `when` as `recover_points` gave them) that is gone now.
#[tauri::command]
async fn recover_missing(folder: Option<String>, source: String, when: Option<String>) -> Result<Value, String> {
    pipe::request("recover_missing", json!({ "folder": folder, "source": source, "when": when }), |_| {}).await
}

/// Windows: the File History control panel, where the user turns it on (asked first in the page, never automatic).
#[tauri::command]
fn open_file_history() -> Result<(), String> {
    // Full path, like `restart`: a bare name could run a planted copy from the exe's folder.
    #[cfg(windows)]
    return std::process::Command::new(
        std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into()))
            .join(r"System32\control.exe"),
    )
    .args(["/name", "Microsoft.FileHistory"])
    .spawn()
    .map(|_| ())
    .map_err(|e| e.to_string());
    #[cfg(not(windows))]
    Err("File History is only on Windows".into())
}

/// macOS: Time Machine settings, where the user turns it on (asked first in the page, never automatic).
#[tauri::command]
fn open_time_machine() -> Result<(), String> {
    open_mac_settings("x-apple.systempreferences:com.apple.Time-Machine-Settings.extension")
}

/// macOS: Privacy & Security › Full Disk Access (System Settings, 13+) or Security & Privacy › Privacy › Full Disk
/// Access (System Preferences, 10.15 to 12), where the user adds the service so Recover can see their files.
#[tauri::command]
fn open_full_disk_access() -> Result<(), String> {
    open_mac_settings(match a11y::macos_major() {
        Some(m) if m < 13 => "x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles",
        _ => "x-apple.systempreferences:com.apple.settings.PrivacySecurity.extension?Privacy_AllFiles",
    })
}

fn open_mac_settings(url: &str) -> Result<(), String> {
    // Full path, like `restart`: a bare name could run a planted copy.
    #[cfg(target_os = "macos")]
    return std::process::Command::new("/usr/bin/open").arg(url).spawn().map(|_| ()).map_err(|e| e.to_string());
    #[cfg(not(target_os = "macos"))]
    Err(format!("{url} is only on macOS"))
}

#[tauri::command]
fn restart() -> Result<(), String> {
    // Full path: Command::new searches the exe's own folder first, so a bare name could run a planted copy.
    #[cfg(windows)]
    return std::process::Command::new(
        std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into()))
            .join(r"System32\shutdown.exe"),
    )
    .args(["/r", "/t", "0"])
    .spawn()
    .map(|_| ())
    .map_err(|e| e.to_string());
    #[cfg(not(windows))]
    Err("restart is only supported on Windows".into())
}

/// Writes the report as a PDF into Downloads, with the raw result `json` next to it under the same name for support;
/// returns the PDF's full path.
#[tauri::command]
fn save_report(app: AppHandle, name: String, doc: report::Doc, json: String) -> Result<String, String> {
    // Only the file name part is used so the webview can't write outside Downloads.
    let file = std::path::Path::new(&name).file_name().ok_or("bad file name")?;
    let dir = app.path().download_dir().map_err(|e| e.to_string())?;
    let bytes = report::pdf(&doc, report::device())?;
    let pdf = write_new(&dir, &std::path::Path::new(file).with_extension("pdf"), &bytes).map_err(|e| e.to_string())?;
    let json_name = pdf.with_extension("json");
    write_new(&dir, json_name.file_name().ok_or("bad file name")?.as_ref(), json.as_bytes()).map_err(|e| e.to_string())?;
    Ok(pdf.display().to_string())
}

/// Writes `bytes` to `dir/name`, or `name (1).ext`, `name (2).ext`, ... if taken. Never overwrites:
/// create_new fails atomically on an existing file, so there is no check-then-write race.
fn write_new(dir: &std::path::Path, name: &std::path::Path, bytes: &[u8]) -> std::io::Result<std::path::PathBuf> {
    use std::io::Write;
    let stem = name.file_stem().unwrap_or(name.as_os_str()).to_string_lossy();
    let ext = name.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    for n in 0u32.. {
        let path = match n {
            0 => dir.join(name),
            _ => dir.join(format!("{stem} ({n}){ext}")),
        };
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut f) => return f.write_all(bytes).map(|_| path),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    unreachable!()
}

/// Creates the tray on first call (labels and tooltip come from the frontend's strings, in the user's language), then
/// updates it; the menu is rebuilt each time so a new language shows at once.
/// `state` = ok | fixing | problem (something is flagged right now: amber, never red). `still`: the user asked for
/// reduced motion (the page's prefers-reduced-motion), so "fixing" shows its ring without pulsing.
/// `update`: the "Update Autoheal" label when a newer version is out, else empty (no entry); it opens the window, which
/// shows "Update required" or the "Update available" notice with its Update now (issue #60).
#[cfg(desktop)]
#[tauri::command]
fn set_tray(app: AppHandle,state: String, tooltip: String, labels: [String; 3], update: String, still: bool) -> Result<(), String> {
    let pulsing = state == "fixing" && !still;
    FIXING.store(pulsing, Relaxed);
    if pulsing {
        let app = app.clone();
        PULSE.get_or_init(|| std::thread::spawn(move || pulse(app)).thread().clone()).unpark();
    }
    let icon = tray_icon(&app, &state, 0).map_err(|e| e.to_string())?;
    let [open, fix, quit] = labels;
    let menu = Menu::with_items(
        &app,
        &[
            &MenuItem::with_id(&app, "open", open, true, None::<&str>).map_err(|e| e.to_string())?,
            &MenuItem::with_id(&app, "fix", fix, true, None::<&str>).map_err(|e| e.to_string())?,
            &MenuItem::with_id(&app, "quit", quit, true, None::<&str>).map_err(|e| e.to_string())?,
        ],
    )
    .map_err(|e| e.to_string())?;
    if !update.is_empty() {
        menu.prepend(&MenuItem::with_id(&app, "update", update, true, None::<&str>).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    }
    if let Some(tray) = app.tray_by_id("main") {
        tray.set_icon(Some(icon)).map_err(|e| e.to_string())?;
        tray.set_menu(Some(menu)).map_err(|e| e.to_string())?;
        return tray.set_tooltip(Some(tooltip)).map_err(|e| e.to_string());
    }
    TrayIconBuilder::with_id("main")
        .icon(icon)
        .tooltip(tooltip)
        .menu(&menu)
        // Left click opens the window (the frontend then shows the first flagged problem); the menu is right click only.
        .show_menu_on_left_click(false)
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
                show(tray.app_handle());
                let _ = tray.app_handle().emit("tray-open", ());
            }
        })
        .on_menu_event(|app, event| match event.id.as_ref() {
            "open" | "update" => show(app),
            "fix" => {
                show(app);
                let _ = app.emit("tray-fix", "internet");
            }
            "quit" => app.exit(0),
            _ => {}
        })
        .build(&app)
        .map_err(|e| e.to_string())?;
    tray_promo::reapply(&app);
    Ok(())
}

#[cfg(desktop)]
fn show(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
}

/// Shrinks the window to the monitor's work area (taskbar/dock excluded) and centers it there:
/// 1040x720 at 150% scaling is taller than a 1080p screen. The configured minimum size still applies.
#[cfg(desktop)]
fn fit_to_work_area(w: &tauri::WebviewWindow) -> tauri::Result<()> {
    let Some(m) = w.current_monitor()? else { return Ok(()) };
    let area = m.work_area();
    let inner = w.inner_size()?;
    // Linux (tao 0.37): before the window is first mapped, outer_size is not the frame size yet (it starts from the
    // window's origin, often 0x0), so the centre landed past the middle and the window manager pushed the window into
    // the bottom-right corner. The frame is never smaller than the content: take the inner size then.
    let outer = w.outer_size()?;
    let outer = PhysicalSize::new(outer.width.max(inner.width), outer.height.max(inner.height));
    let (ow, oh) = (outer.width.min(area.size.width), outer.height.min(area.size.height));
    // set_size takes the inner size, so subtract only what the outer frame must lose.
    w.set_size(PhysicalSize::new(inner.width - (outer.width - ow), inner.height - (outer.height - oh)))?;
    w.set_position(PhysicalPosition::new(
        area.position.x + ((area.size.width - ow) / 2) as i32,
        area.position.y + ((area.size.height - oh) / 2) as i32,
    ))
}

/// The material behind the page, for its `data-effect`: only Mica and vibrancy may show through the page;
/// Acrylic (Windows 10) is too see-through and "none" needs the page's own solid base.
struct Effect(&'static str);

#[tauri::command]
fn window_effect(effect: tauri::State<'_, Effect>) -> &'static str {
    effect.0
}

/// Mica on Windows 11, Acrylic on 10, nothing when "Transparency effects" is off.
#[cfg(windows)]
fn apply_material(w: &tauri::WebviewWindow) -> &'static str {
    if !transparency_on() {
        return "none";
    }
    if window_vibrancy::apply_mica(w, None).is_ok() {
        "mica"
    } else if window_vibrancy::apply_acrylic(w, None).is_ok() {
        "acrylic"
    } else {
        "none"
    }
}

/// HKCU ...\Themes\Personalize EnableTransparency (Settings > Personalization > Colors). Missing = on.
#[cfg(windows)]
fn transparency_on() -> bool {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let key = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";
    std::process::Command::new("reg")
        .args(["query", key, "/v", "EnableTransparency"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).split_whitespace().last() != Some("0x0"))
        .unwrap_or(true)
}

/// macOS: tauri.macos.conf.json sets Liquid Glass with a vibrancy fallback. With "Reduce transparency" on, the page
/// goes solid too: WebKit has no `prefers-reduced-transparency`, so AppKit's own setting decides.
/// shortcut: read once at start, a change applies on the next launch; observe the workspace notification if needed.
#[cfg(target_os = "macos")]
fn apply_material(_: &tauri::WebviewWindow) -> &'static str {
    if objc2_app_kit::NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceTransparency() { "none" } else { "vibrancy" }
}

#[cfg(not(any(windows, target_os = "macos")))]
fn apply_material(_: &tauri::WebviewWindow) -> &'static str {
    "none"
}

/// The tray is a plain coloured dot (branding "ah.", 2026-11-29): fine = blue, fixing = the same dot with a lighter ring
/// (frames 0-2, strongest first; 0 is the still one), look = amber. `light` = for a light taskbar or menu bar, `dark` =
/// for a dark one; 16/20/24/32 px for 100/125/150/200% scaling, 36 px for the macOS menu bar (shown 18 pt tall). Coloured,
/// so never a macOS template image; a darker rim of the same hue keeps it readable on any bar.
macro_rules! dots {
    ($($state:literal)*) => { &[$(
        dot!($state, "light", "16"), dot!($state, "light", "20"), dot!($state, "light", "24"), dot!($state, "light", "32"), dot!($state, "light", "36"),
        dot!($state, "dark", "16"), dot!($state, "dark", "20"), dot!($state, "dark", "24"), dot!($state, "dark", "32"), dot!($state, "dark", "36"),
    )*] };
}
macro_rules! dot {
    ($state:literal, $theme:literal, $px:literal) => {
        (concat!($state, "-", $theme, "-", $px), include_bytes!(concat!("../icons/tray/dot-", $state, "-", $theme, "-", $px, ".png")))
    };
}
const DOTS: &[(&str, &[u8])] = dots!("fine" "look" "fixing0" "fixing1" "fixing2");

/// Whether the tray shows a pulsing "fixing"; the pulse thread (started on the first one) parks while it is false.
static FIXING: AtomicBool = AtomicBool::new(false);
static PULSE: OnceLock<std::thread::Thread> = OnceLock::new();

/// Steps the "fixing" ring through its frames (0 1 2 1, 0.3 s each) while FIXING is set. Each frame is set on the main
/// thread, where set_tray runs too, and only if FIXING still holds there: a frame never lands after the next state.
#[cfg(desktop)]
fn pulse(app: AppHandle) {
    for frame in [1, 2, 1, 0].into_iter().cycle() {
        while !FIXING.load(Relaxed) {
            std::thread::park();
        }
        std::thread::sleep(std::time::Duration::from_millis(300));
        let a = app.clone();
        let _ = app.run_on_main_thread(move || {
            if let (true, Some(tray), Ok(icon)) = (FIXING.load(Relaxed), a.tray_by_id("main"), tray_icon(&a, "fixing", frame)) {
                let _ = tray.set_icon(Some(icon));
            }
        });
    }
}

/// `state` = ok | fixing | problem; `frame` = the fixing ring's pulse frame. The bar's theme picks the variant (re-read
/// on every state change).
fn tray_icon(app: &AppHandle, state: &str, frame: u8) -> tauri::Result<Image<'static>> {
    let shape = match state {
        "fixing" => format!("fixing{frame}"),
        "problem" => "look".into(),
        _ => "fine".into(),
    };
    let scale = app.get_webview_window("main").and_then(|w| w.scale_factor().ok()).unwrap_or(1.0);
    let px = match scale {
        _ if cfg!(target_os = "macos") => 36,
        s if s < 1.2 => 16,
        s if s < 1.4 => 20,
        s if s < 1.75 => 24,
        _ => 32,
    };
    let name = format!("{shape}-{}-{px}", if light_taskbar(app) { "light" } else { "dark" });
    let png = DOTS.iter().find(|(n, _)| *n == name).map_or(DOTS[0].1, |(_, b)| *b);
    Image::from_bytes(png).map(|i| i.to_owned())
}

/// Windows: the taskbar's own theme (SystemUsesLightTheme; missing = dark, Windows 11's default). macOS: the system
/// appearance, which the menu bar follows (the window never overrides it). Linux: GNOME's top bar is dark.
fn light_taskbar(app: &AppHandle) -> bool {
    #[cfg(windows)]
    {
        let _ = app;
        tray_promo::reg_dword(r"HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize", "SystemUsesLightTheme") == Some(1)
    }
    #[cfg(target_os = "macos")]
    {
        app.get_webview_window("main").and_then(|w| w.theme().ok()) == Some(tauri::Theme::Light)
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = app;
        false
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run_app() {
    #[cfg(mobile)]
    mobile::start();
    #[cfg(desktop)]
    run_desktop();
}

#[cfg(desktop)]
fn run_desktop() {
    // Release test (docs/signing.md): the permission state, then exit; before the single-instance plugin, a window or the tray.
    if std::env::args_os().any(|a| a == "--a11y-status") {
        println!("{}", a11y::status_line());
        return;
    }
    tauri::Builder::default()
        // First plugin, as its docs require: opening Autoheal again while it runs (window hidden to the tray, or no tray
        // at all) brings this window back instead of starting a second app.
        .plugin(tauri_plugin_single_instance::init(|app, _, _| show(app)))
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        // Used from Rust only (update.rs): no updater permission for the page.
        .plugin(tauri_plugin_updater::Builder::new().build())
        .invoke_handler(tauri::generate_handler![status, run, set_locale, prefs, chat_event, report_problem, sign_in, sign_in_poll, sign_out, delete_account, phone_check, link_report, dismiss, choose, watch_stop, forget_chats, cancel, rollback, history, first_scan, restart, save_report,
            stt::stt_available, stt::stt_model, stt::stt_start, stt::stt_stop,
            recover_search, recover_restore, recover_preview, recover_points, recover_missing, open_file_history, open_time_machine, open_full_disk_access, set_tray, window_effect,
            tray_promo::tray_promote, tray_promo::tray_decline, tray_promo::tray_host,
            helper::helper_needed, helper::helper_install, helper::helper_uninstall, helper::helper_menu,
            a11y::a11y_status, a11y::a11y_open_privacy, a11y::relaunch, a11y::router_login,
            update::version_info, update::update_now
        ])
        .on_window_event(|window, event| {
            // Closing hides to tray so background auto-fix toasts keep working. The page clears the chat (it counts
            // as closing the app for that). Only the main window: the takeover banner (a11y.rs) is no app window, and
            // its close cleared the chat on every Undo (Windows test of 0.8.5).
            if let WindowEvent::CloseRequested { api, .. } = event
                && window.label() == "main"
            {
                let _ = window.hide();
                api.prevent_close();
                let _ = window.emit("window-closed", ());
            }
        })
        .setup(|_app| {
            let mut effect = "none";
            if let Some(w) = _app.get_webview_window("main") {
                let _ = fit_to_work_area(&w);
                effect = apply_material(&w);
            }
            _app.manage(Effect(effect));
            a11y::init(_app.handle());
            helper::add_menu(_app.handle())?;
            let app = _app.handle().clone();
            tauri::async_runtime::spawn(pipe::subscribe(move |msg| {
                // A phone asks for a check (service/link.rs): the window comes up on its view.
                if msg["event"] == "phone_link" {
                    front(&app);
                }
                let _ = app.emit("service-event", msg);
            }));
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while running tauri application")
        .run(|_app, event| match event {
            // Quitting (tray "Quit", sign-out): the service forgets this session's chats too.
            tauri::RunEvent::Exit => tauri::async_runtime::block_on(forget_chats()),
            // macOS: a click on the Dock icon brings back the window closed to the menu bar.
            #[cfg(target_os = "macos")]
            tauri::RunEvent::Reopen { has_visible_windows: false, .. } => show(_app),
            _ => {}
        });
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_window_comes_back_for_questions_and_after_taking_control() {
        use serde_json::json;
        let q = Ok(json!({"status": "needs_user", "needs_user": {"kind": "confirm_ui", "prompt": "May Autoheal open meet.google.com in Chrome and look at its settings?"}}));
        let done = Ok(json!({"status": "fixed", "summary": "Autoheal opened Spotify.", "needs_user": null}));
        use crate::a11y::End;
        let (took, not) = (End { took: true, auth: false }, End::default());
        assert!(super::bring_back(&not, &q), "a question while another window may be in front");
        assert!(super::bring_back(&took, &done) && super::bring_back(&took, &Err("stopped".into())), "control was taken: the end shows");
        assert!(!super::bring_back(&not, &done), "\"open Spotify\" leaves Spotify in front");
        assert!(!super::bring_back(&not, &Err("cancelled".into())));
        // macOS's authorization prompt waits in System Settings: Autoheal never takes the focus from it (macOS 26 may
        // cancel it), even with its question to answer.
        let auth = End { took: true, auth: true };
        let ask = Ok(json!({"status": "needs_user", "needs_user": {"kind": "confirm_ui", "prompt": "Your Mac asks for Touch ID or your password to save this change. Approve it there, then may Autoheal check it?"}}));
        assert!(!super::bring_back(&auth, &ask));
    }

    #[test]
    fn every_tray_dot_decodes_at_its_size() {
        for (name, png) in super::DOTS {
            let px: u32 = name.rsplit('-').next().unwrap().parse().unwrap();
            let img = tauri::image::Image::from_bytes(png).unwrap();
            assert_eq!((img.width(), img.height()), (px, px), "{name}");
        }
    }

    /// Linux and macOS: tauri-codegen makes the first .png in `bundle.icon` the window icon (on X11 the _NET_WM_ICON
    /// GNOME's dock and Alt+Tab draw from, when no .desktop file names the app). A 32 px one there is upscaled and blurry.
    #[test]
    fn default_window_icon_is_large() {
        let conf: serde_json::Value = serde_json::from_slice(&std::fs::read("tauri.conf.json").unwrap()).unwrap();
        let icons = conf["bundle"]["icon"].as_array().unwrap();
        let first = icons.iter().filter_map(|i| i.as_str()).find(|i| i.ends_with(".png")).unwrap();
        let img = tauri::image::Image::from_bytes(&std::fs::read(first).unwrap()).unwrap();
        assert!(img.width() >= 256, "{first}: {}px", img.width());
    }

    /// NSIS takes 24-bit BMPs: the header 150x57, the Welcome/Finish sidebar 164x314 (tauri.installer.conf.json).
    #[test]
    fn installer_bitmaps_have_nsis_sizes() {
        for (file, w, h) in [("windows/header.bmp", 150, 57), ("windows/sidebar.bmp", 164, 314)] {
            let b = std::fs::read(file).unwrap();
            let le = |i: usize| u32::from_le_bytes(b[i..i + 4].try_into().unwrap());
            assert_eq!((&b[..2], le(18), le(22), b[28]), (&b"BM"[..], w, h, 24), "{file}");
        }
    }

    #[test]
    fn write_new_never_overwrites() {
        let dir = std::env::temp_dir().join(format!("autoheal-write-new-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let name = std::path::Path::new("report.txt");
        let paths: Vec<_> = ["a", "b", "c"].iter().map(|t| super::write_new(&dir, name, t.as_bytes()).unwrap()).collect();
        let names: Vec<_> = paths.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
        let first = std::fs::read_to_string(&paths[0]).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(names, ["report.txt", "report (1).txt", "report (2).txt"]);
        assert_eq!(first, "a");
    }
}
