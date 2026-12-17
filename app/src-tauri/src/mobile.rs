//! The phones: the same commands the desktop page calls, answered in the app (there is no service), with the rules
//! engine and texts in crates/android. Android reads the phone through the Kotlin plugin AutohealPlugin (gen/android,
//! registered here as the app-internal plugin "autoheal"); the iPhone and the iPad through Rust (`ios::measure`,
//! statvfs) and UIDevice for the battery and the model.

use autoheal_android::{Env, Phone};
use serde_json::{Value, json};
use std::sync::Mutex;
use tauri::ipc::Channel;
use tauri::{AppHandle, Manager};

#[cfg(target_os = "android")]
struct Device(tauri::plugin::PluginHandle<tauri::Wry>);

#[cfg(target_os = "android")]
impl Phone for Device {
    fn call(&self, cmd: &str, args: Value) -> Result<Value, String> {
        self.0.run_mobile_plugin::<Value>(cmd, args).map_err(|e| e.to_string())
    }
}

#[cfg(target_os = "android")]
fn device(app: &AppHandle) -> Device {
    Device(app.state::<Device>().0.clone())
}

#[cfg(target_os = "ios")]
struct Device(AppHandle);

#[cfg(target_os = "ios")]
fn device(app: &AppHandle) -> Device {
    Device(app.clone())
}

#[cfg(target_os = "ios")]
impl Phone for Device {
    fn call(&self, cmd: &str, _: Value) -> Result<Value, String> {
        match cmd {
            "snapshot" => serde_json::to_value(autoheal_android::ios::measure()).map_err(|e| e.to_string()),
            "storage" => {
                let (free, total) = autoheal_android::ios::disk(&autoheal_core::data_dir()).ok_or("statvfs failed")?;
                Ok(json!({ "free": free, "total": total }))
            }
            // Its battery level is -1 until monitoring is on.
            "battery" => self.ui_device(|d| {
                d.setBatteryMonitoringEnabled(true);
                json!({ "level": d.batteryLevel(), "state": d.batteryState().0 })
            }),
            // UIDevice's model: "iPhone" or "iPad" (issue #66: the iPad's texts name it), the same for the app's life.
            "device" => {
                static DEVICE: std::sync::OnceLock<Value> = std::sync::OnceLock::new();
                if let Some(d) = DEVICE.get() {
                    return Ok(d.clone());
                }
                let d = self.ui_device(|d| {
                    let model = d.model().to_string();
                    let os = if model.starts_with("iPad") { "iPadOS" } else { "iOS" };
                    json!({ "model": model, "os": os })
                })?;
                Ok(DEVICE.get_or_init(|| d).clone())
            }
            _ => Err(format!("{cmd}: not on iOS")),
        }
    }
}

#[cfg(target_os = "ios")]
impl Device {
    /// `f` on the current UIDevice, which is main-thread only.
    fn ui_device(&self, f: impl FnOnce(&objc2_ui_kit::UIDevice) -> Value + Send + 'static) -> Result<Value, String> {
        let (tx, rx) = std::sync::mpsc::channel();
        self.0
            .run_on_main_thread(move || {
                if let Some(mtm) = objc2::MainThreadMarker::new() {
                    let _ = tx.send(f(&objc2_ui_kit::UIDevice::currentDevice(mtm)));
                }
            })
            .map_err(|e| e.to_string())?;
        rx.recv_timeout(std::time::Duration::from_secs(3)).map_err(|e| e.to_string())
    }
}

static LOCALE: Mutex<&'static str> = Mutex::new("en");

fn locale() -> &'static str {
    *LOCALE.lock().unwrap_or_else(|e| e.into_inner())
}

fn api_url() -> String {
    std::env::var("AUTOHEAL_API_URL").unwrap_or_else(|_| "https://api.autoheal.app".into())
}

/// No settings on the phones: they send the beta nothing (the desktop's "share my conversations" has nothing to share
/// here: no conversation telemetry; a failed recipe stays in its result's details), so the page shows no such switch.
fn load_prefs() -> Value {
    json!({})
}

/// Runs `f` with the phone and the run's settings on a blocking thread: the phone's calls wait (Kotlin, the network).
async fn with_phone<T: Send + 'static>(app: &AppHandle, f: impl FnOnce(&Device, &Env) -> T + Send + 'static) -> Result<T, String> {
    let phone = device(app);
    tauri::async_runtime::spawn_blocking(move || {
        let api = api_url();
        f(&phone, &Env { locale: locale(), api_url: &api, share: false, ios: cfg!(target_os = "ios") })
    })
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn status(app: AppHandle) -> Result<Value, String> {
    with_phone(&app, |_, env| autoheal_android::status(env)).await
}

#[tauri::command]
async fn run(app: AppHandle, params: Value, on_progress: Channel<Value>) -> Result<Value, String> {
    with_phone(&app, move |phone, env| {
        let loc = env.locale;
        autoheal_android::run(phone, &params, env, &mut |step, pct| {
            let mut p = json!({ "step": step, "pct": pct });
            autoheal_core::i18n::localize(&mut p, loc);
            let _ = on_progress.send(p);
        })
    })
    .await
}

#[tauri::command]
fn set_locale(locale: String) {
    *LOCALE.lock().unwrap_or_else(|e| e.into_inner()) = autoheal_core::i18n::locale(&locale);
}

#[tauri::command]
async fn prefs() -> Value {
    load_prefs()
}

/// Sign-in in the system browser (Android), or in the app (the iPhone: auth_session, the emailed code), then polled
/// (SignIn.svelte); the session stays in the app's data folder.
async fn account(app: &AppHandle, method: &'static str, p: Value) -> Result<Value, String> {
    with_phone(app, move |_, env| autoheal_android::account(env, method, &p)).await
}

#[tauri::command]
async fn sign_in(app: AppHandle, lang: String) -> Result<Value, String> {
    account(&app, "sign_in", json!({ "lang": lang })).await
}

#[tauri::command]
async fn sign_in_poll(app: AppHandle, flow: String) -> Result<Value, String> {
    account(&app, "sign_in_poll", json!({ "flow": flow })).await
}

#[tauri::command]
async fn sign_in_email(app: AppHandle, flow: String, email: String) -> Result<Value, String> {
    account(&app, "sign_in_email", json!({ "flow": flow, "email": email })).await
}

#[tauri::command]
async fn sign_in_code(app: AppHandle, flow: String, code: String) -> Result<Value, String> {
    account(&app, "sign_in_code", json!({ "flow": flow, "code": code })).await
}

/// The iPhone's sign-in with Apple, Google or GitHub (SignIn.svelte, App Store guideline 4.8): the sign-in page `url` in
/// the app's own browser sheet (ASWebAuthenticationSession), not Safari. The page hands back by going to
/// autoheal://signed-in, which closes the sheet: that URL, or None when the user closed it. Then the page polls.
#[tauri::command]
async fn auth_session(app: AppHandle, url: String) -> Result<Option<String>, String> {
    // Only the proxy's own sign-in page.
    if !url.starts_with(&format!("{}/auth?", api_url())) {
        return Err("not a sign-in page".into());
    }
    #[cfg(target_os = "ios")]
    {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let w = app.get_webview_window("main").ok_or("no window")?;
        w.with_webview(move |wv| auth::start(wv.inner(), &url, tx)).map_err(|e| e.to_string())?;
        // No answer (the sheet couldn't open): as if closed.
        Ok(rx.await.unwrap_or(None))
    }
    #[cfg(not(target_os = "ios"))]
    {
        let _ = app;
        Err("iPhone only".into())
    }
}

#[cfg(target_os = "ios")]
mod auth {
    use block2::RcBlock;
    use objc2::rc::Retained;
    use objc2::runtime::{NSObject, NSObjectProtocol, ProtocolObject};
    use objc2::{AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
    use objc2_authentication_services::{ASWebAuthenticationPresentationContextProviding, ASWebAuthenticationSession};
    use objc2_foundation::{NSError, NSString, NSURL};
    use objc2_ui_kit::{UIView, UIWindow};
    use std::cell::{Cell, RefCell};
    use tokio::sync::oneshot::Sender;

    pub struct Ivars {
        window: Retained<UIWindow>,
    }

    define_class!(
        /// The window the sheet shows over (the session holds its provider weakly: kept in OPEN).
        #[unsafe(super(NSObject))]
        #[thread_kind = MainThreadOnly]
        #[name = "AutohealAuthAnchor"]
        #[ivars = Ivars]
        struct Anchor;

        unsafe impl NSObjectProtocol for Anchor {}

        unsafe impl ASWebAuthenticationPresentationContextProviding for Anchor {
            #[unsafe(method_id(presentationAnchorForWebAuthenticationSession:))]
            fn anchor(&self, _session: &ASWebAuthenticationSession) -> Retained<UIWindow> {
                self.ivars().window.clone()
            }
        }
    );

    thread_local! {
        /// The open sheet and its anchor: a session must stay alive while it shows. Replaced by the next one.
        static OPEN: RefCell<Option<(Retained<ASWebAuthenticationSession>, Retained<Anchor>)>> = const { RefCell::new(None) };
    }

    /// On the main thread (with_webview): opens `url` over the web view's window; `tx` gets the callback URL, or None
    /// when the user closed the sheet. Dropped unanswered when it can't open.
    pub fn start(webview: *mut std::ffi::c_void, url: &str, tx: Sender<Option<String>>) {
        let Some(mtm) = MainThreadMarker::new() else { return };
        // SAFETY: tauri hands over its live WKWebView (a UIView), on the main thread.
        let Some(window) = unsafe { &*(webview as *const UIView) }.window() else { return };
        let Some(url) = NSURL::URLWithString(&NSString::from_str(url)) else { return };
        let tx = Cell::new(Some(tx));
        let done = RcBlock::new(move |back: *mut NSURL, _: *mut NSError| {
            // SAFETY: the session passes a valid NSURL or nil.
            let back = unsafe { back.as_ref() }.and_then(|u| u.absoluteString()).map(|s| s.to_string());
            if let Some(tx) = tx.take() {
                let _ = tx.send(back);
            }
        });
        let anchor = mtm.alloc::<Anchor>().set_ivars(Ivars { window });
        // SAFETY: NSObject's init on a freshly allocated object.
        let anchor: Retained<Anchor> = unsafe { msg_send![super(anchor), init] };
        // SAFETY: the block is valid (the session copies it); the provider is set before start, both kept in OPEN.
        // The deprecated scheme initializer: the callback one needs iOS 17.4, the app runs from 16. Not ephemeral, so
        // a sign-in already in Safari (Apple, Google, GitHub) carries over.
        #[allow(deprecated)]
        unsafe {
            let session = ASWebAuthenticationSession::initWithURL_callbackURLScheme_completionHandler(
                ASWebAuthenticationSession::alloc(),
                &url,
                Some(&NSString::from_str("autoheal")),
                RcBlock::as_ptr(&done),
            );
            session.setPresentationContextProvider(Some(ProtocolObject::from_ref(&*anchor)));
            if session.start() {
                OPEN.with(|o| o.replace(Some((session, anchor))));
            }
        }
    }
}

/// The phone to computer link (issue #42): ask the account's computer to check this phone, then follow it.
#[tauri::command]
async fn link_start(app: AppHandle) -> Result<Value, String> {
    with_phone(&app, |phone, env| {
        let model = phone.call("device", json!({})).ok().and_then(|d| d["model"].as_str().map(String::from)).unwrap_or_default();
        let platform = if env.ios { "ios" } else { "android" };
        autoheal_android::session_call(env.api_url, "POST", "/v1/link", Some(&json!({ "kind": "phone_check", "platform": platform, "model": model })))
    })
    .await?
}

/// Only the id's own characters reach the URL.
fn link_path(id: &str) -> String {
    format!("/v1/link/{}", id.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').take(40).collect::<String>())
}

#[tauri::command]
async fn link_state(app: AppHandle, id: String) -> Result<Value, String> {
    with_phone(&app, move |_, env| autoheal_android::session_call(env.api_url, "GET", &link_path(&id), None)).await?
}

/// The phone gave up (sheet closed, no computer in time): the request closes on the proxy (the same report the
/// computer sends), so the computer's service drops it at its next poll and its view closes. "closed" if it already was.
#[tauri::command]
async fn link_cancel(app: AppHandle, id: String) -> Result<Value, String> {
    with_phone(&app, move |_, env| autoheal_android::session_call(env.api_url, "POST", &link_path(&id), Some(&json!({ "state": "failed" })))).await?
}

/// Android: whether a USB cable is in (USB_STATE). The iPhone can't tell an app: always null there.
#[tauri::command]
async fn usb_state(app: AppHandle) -> Result<Value, String> {
    if cfg!(target_os = "ios") {
        return Ok(json!({ "connected": null }));
    }
    with_phone(&app, |phone, _| phone.call("usb", json!({}))).await?
}

#[tauri::command]
async fn sign_out(app: AppHandle) -> Result<Value, String> {
    account(&app, "sign_out", json!({})).await
}

#[tauri::command]
async fn delete_account(app: AppHandle) -> Result<Value, String> {
    account(&app, "delete_account", json!({})).await
}

#[tauri::command]
async fn first_scan() -> Result<Value, String> {
    Ok(json!({ "skipped": true }))
}

#[tauri::command]
async fn forget_chats() {
    autoheal_android::chat::forget_all();
}

#[tauri::command]
async fn chat_event() -> Result<Value, String> {
    Ok(json!({}))
}

#[tauri::command]
fn cancel() {}

/// Undo of a run's change (a recipe switched back and read back): the updated result.
#[tauri::command]
async fn rollback(app: AppHandle, run_id: String) -> Result<Value, String> {
    with_phone(&app, move |phone, env| autoheal_android::rollback(phone, &run_id, env)).await?
}

#[tauri::command]
fn window_effect() -> &'static str {
    "none"
}

/// No tray on a phone.
#[tauri::command]
fn set_tray() {}

/// What the setup steps need: the phone (brand, Android version), whether the "do it for me" helper (the
/// accessibility service) and usage access are on, and whether this Android hides them behind "restricted settings".
#[tauri::command]
async fn phone_setup(app: AppHandle) -> Result<Value, String> {
    with_phone(&app, |phone, _| phone.call("device", json!({}))).await?
}

/// Opens one of Android's own screens (`target` as AutohealPlugin.open takes it: accessibility, usage_access,
/// app_info, wifi_panel...).
#[tauri::command]
async fn phone_open(app: AppHandle, target: String) -> Result<Value, String> {
    with_phone(&app, move |phone, _| phone.call("open", json!({ "target": target }))).await?
}

fn plugin() -> tauri::plugin::TauriPlugin<tauri::Wry> {
    tauri::plugin::Builder::new("autoheal")
        .setup(|_app, _api| {
            #[cfg(target_os = "android")]
            _app.manage(Device(_api.register_android_plugin("com.autoheal.app", "AutohealPlugin")?));
            Ok(())
        })
        .build()
}

/// Debug builds only, for screenshot QA in the iOS simulator (simctl has no taps): a script the Mac drops into the app's
/// data folder (`xcrun simctl get_app_container booted com.autoheal.app data`) runs once in the page, then goes.
#[cfg(debug_assertions)]
fn qa_hook(app: AppHandle, file: std::path::PathBuf) {
    // Proof the hook runs, for the Mac to read back before driving anything.
    let _ = std::fs::write(file.with_file_name("qa-ready.txt"), "ready");
    std::thread::spawn(move || loop {
        if let Ok(js) = std::fs::read_to_string(&file) {
            let _ = std::fs::remove_file(&file);
            if let Some(w) = app.get_webview_window("main") {
                // After the step, the page reports what it shows (qa_report): a step counts only from that readback.
                let _ = w.eval(format!("{js};\nsetTimeout(() => window.__TAURI_INTERNALS__.invoke('qa_report', {{ text: JSON.stringify({{ h1: [...document.querySelectorAll('h1,h2')].map(e => e.textContent.trim()).slice(0, 3), buttons: [...document.querySelectorAll('button')].filter(b => b.getClientRects().length).map(b => b.textContent.trim()).slice(0, 12), alert: document.querySelector('[role=alert]')?.textContent ?? '' }}) }}), 1500);"));
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(300));
    });
}

/// Debug builds only: the page's state after a QA step, written next to qa.js for the Mac to read back.
#[tauri::command]
fn qa_report(text: String) -> Result<(), String> {
    #[cfg(debug_assertions)]
    return std::fs::write(autoheal_core::data_dir().join("qa-out.txt"), text).map_err(|e| e.to_string());
    #[cfg(not(debug_assertions))]
    {
        let _ = text;
        Err("not in this build".into())
    }
}

pub fn start() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(plugin())
        .invoke_handler(tauri::generate_handler![
            status, run, set_locale, prefs, sign_in, sign_in_poll, sign_in_email, sign_in_code, auth_session, sign_out, delete_account, link_start, link_state, link_cancel, usb_state, qa_report, first_scan, forget_chats, chat_event, cancel, rollback, window_effect, set_tray,
            phone_setup, phone_open
        ])
        .setup(|app| {
            // The engine keeps its files (device pass, session, pending questions) in the app's own data folder.
            let dir = app.path().app_data_dir()?;
            std::fs::create_dir_all(&dir)?;
            // SAFETY: set once at start, before any command runs; nothing else reads or writes the environment now.
            unsafe { std::env::set_var("AUTOHEAL_DATA", &dir) };
            #[cfg(debug_assertions)]
            qa_hook(app.handle().clone(), dir.join("qa.js"));
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
