//! Client for the Autoheal service on `\\.\pipe\autoheal`, or on Linux and macOS its Unix socket
//! (`/run/autoheal/autoheal.sock`, macOS `/var/run/autoheal/autoheal.sock`; the same JSON lines, see docs/DESIGN.md).

use serde_json::{Value, json};

/// The user's language, as the frontend last set it (`set_locale`): sent as `locale` with every request and with the
/// event subscription, so the service answers in it (DESIGN.md "IPC details"). Empty: not set yet (English).
static LOCALE: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

pub(crate) fn locale() -> String {
    LOCALE.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// A new language: later requests carry it, and the event subscription reconnects with it.
pub fn set_locale(l: String) {
    *LOCALE.lock().unwrap_or_else(|e| e.into_inner()) = l;
    imp::RESUBSCRIBE.notify_one(); // keeps a permit if the subscriber is between connections
}

/// `params` with the user's `locale` added, unless the caller set one.
fn with_locale(mut params: Value) -> Value {
    let l = locale();
    if let Some(o) = params.as_object_mut().filter(|_| !l.is_empty()) {
        o.entry("locale").or_insert(json!(l));
    }
    params
}

mod imp {
    use serde_json::{Value, json};
    use std::time::Duration;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    #[cfg(windows)]
    use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeClient};

    #[cfg(windows)]
    const PIPE: &str = r"\\.\pipe\autoheal";
    #[cfg(windows)]
    const ERROR_PIPE_BUSY: i32 = 231;

    /// The root service's socket (`autoheal service install`; macOS: the installer); any local user may connect.
    #[cfg(target_os = "linux")]
    const SOCKET: &str = "/run/autoheal/autoheal.sock";
    #[cfg(target_os = "macos")]
    const SOCKET: &str = "/var/run/autoheal/autoheal.sock";
    /// The phones have no service (mobile.rs answers in the app): never connected.
    #[cfg(mobile)]
    const SOCKET: &str = "";

    #[cfg(unix)]
    async fn connect() -> std::io::Result<tokio::net::UnixStream> {
        tokio::net::UnixStream::connect(SOCKET).await
    }

    #[cfg(windows)]
    async fn connect() -> std::io::Result<NamedPipeClient> {
        let mut tries = 0;
        loop {
            // Debug builds only: `AUTOHEAL_PIPE=<name>` talks to a lab build's dev pipe next to the installed service.
            #[cfg(debug_assertions)]
            let pipe = std::env::var("AUTOHEAL_PIPE").ok().filter(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')).map_or(PIPE.into(), |n| format!(r"\\.\pipe\{n}"));
            #[cfg(not(debug_assertions))]
            let pipe = PIPE;
            match ClientOptions::new().open(&pipe) {
                // Busy = server exists but is between connections; retry ~2s.
                Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY) && tries < 40 => {
                    tries += 1;
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                r => return r,
            }
        }
    }

    pub static CANCEL: tokio::sync::Notify = tokio::sync::Notify::const_new();
    /// The language changed: drop the event connection and subscribe again with the new one.
    pub static RESUBSCRIBE: tokio::sync::Notify = tokio::sync::Notify::const_new();

    /// One connection per request, so the request id is always 1.
    /// `CANCEL.notify_waiters()` drops in-flight connections; the service treats a dropped client as cancel.
    pub async fn request(method: &str, params: Value, mut on_progress: impl FnMut(Value)) -> Result<Value, String> {
        let pipe = connect().await.map_err(|e| e.to_string())?;
        let (r, mut w) = tokio::io::split(pipe);
        let line = json!({ "id": 1, "method": method, "params": params }).to_string() + "\n";
        w.write_all(line.as_bytes()).await.map_err(|e| e.to_string())?;
        let read = async {
            let mut lines = BufReader::new(r).lines();
            while let Some(l) = lines.next_line().await.map_err(|e| e.to_string())? {
                let msg: Value = serde_json::from_str(&l).map_err(|e| e.to_string())?;
                if let Some(p) = msg.get("progress") {
                    on_progress(p.clone());
                } else if let Some(u) = msg.get("ui") {
                    // The agent's `ui` tool: this process operates Settings and answers on the same connection.
                    let answer = json!({ "ui_result": crate::a11y::handle(u.clone()).await }).to_string() + "\n";
                    w.write_all(answer.as_bytes()).await.map_err(|e| e.to_string())?;
                } else if let Some(r) = msg.get("result") {
                    return Ok(r.clone());
                } else if let Some(e) = msg.get("error") {
                    return Err(e.as_str().map_or_else(|| e.to_string(), str::to_owned));
                }
            }
            Err("service closed the connection".into())
        };
        tokio::select! {
            r = read => r,
            _ = CANCEL.notified() => Err("cancelled".into()),
        }
    }

    /// Long-lived connection for unsolicited service events, e.g.
    /// `{"event":"auto_fixed","result":{...}}`. Reconnects forever.
    pub async fn subscribe(on_event: impl Fn(Value)) {
        loop {
            if let Ok(pipe) = connect().await {
                let (r, mut w) = tokio::io::split(pipe);
                let req = json!({ "id": 0, "method": "subscribe", "params": super::with_locale(json!({})) }).to_string() + "\n";
                if w.write_all(req.as_bytes()).await.is_ok() {
                    let mut lines = BufReader::new(r).lines();
                    loop {
                        tokio::select! {
                            l = lines.next_line() => match l {
                                Ok(Some(l)) => {
                                    if let Ok(msg) = serde_json::from_str::<Value>(&l) {
                                        if msg.get("event").is_some() {
                                            on_event(msg);
                                        }
                                    }
                                }
                                _ => break,
                            },
                            _ = RESUBSCRIBE.notified() => break,
                        }
                    }
                }
            }
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(5)) => {}
                _ = RESUBSCRIBE.notified() => {}
            }
        }
    }
}

pub use imp::subscribe;

/// Abandons the running request (Cancel on the progress screen).
pub fn cancel() {
    imp::CANCEL.notify_waiters();
}

pub async fn request(method: &str, params: Value, on_progress: impl FnMut(Value)) -> Result<Value, String> {
    imp::request(method, with_locale(params), on_progress).await
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    #[test]
    fn requests_carry_the_users_locale() {
        assert_eq!(super::with_locale(json!({"category": "audio"})), json!({"category": "audio"}), "not set yet");
        super::set_locale("it-IT".into());
        assert_eq!(super::with_locale(json!({"category": "audio"})), json!({"category": "audio", "locale": "it-IT"}));
        assert_eq!(super::with_locale(json!({"locale": "de"}))["locale"], "de", "an explicit one wins");
        super::set_locale(String::new());
    }
}
