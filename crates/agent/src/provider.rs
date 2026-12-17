//! LLM provider: OpenRouter with a local key (development, self-hosting), else Autoheal's hosted proxy (a separate program, not in this repository:
//! the key stays on the server, which limits each device's questions). Both implement the same trait.

use serde_json::Value;
use std::time::Duration;

pub trait Provider {
    /// OpenAI-style chat completion (`/chat/completions`); returns the raw response.
    fn chat(&self, body: &Value) -> Result<Value, String>;
    /// Typed decisions with probabilities (`/api/alpha/decisions`, used by the Jev judge).
    fn decide(&self, body: &Value) -> Result<Value, String>;
    /// A/B: this device gets the `ui` tool (the proxy's per-device `ui_tool`; a local key: `AUTOHEAL_UI_TOOL=1`).
    fn ui_tool(&self) -> bool {
        false
    }
    /// Rule-driven GUI actions only (the proxy's `ui_fixed`, `UI_TOOL` "fixed"; a local key: `AUTOHEAL_UI_TOOL=fixed`):
    /// Autoheal's own offers and their yes operate apps, the model gets no `ui` tool of its own (`Config::ui_fixed`).
    fn ui_fixed(&self) -> bool {
        false
    }
}

/// One model call's limit, then a retry. Gate calls (8361, 2026-11/12) answered within 22 s; the rest stalled until
/// the old 90 s limit and mostly answered at once on the retry. Three stalls (40 + 2 + 40 + 6 + 40 s) stay well
/// inside a question's 300 s.
const CALL_TIMEOUT: Duration = if cfg!(test) { Duration::from_millis(1500) } else { Duration::from_secs(40) };

/// Request field naming the model a call's last attempt goes to (`Run::turn`: another configured model): the route
/// that stalls or is rate-limited twice in a row gets one more try elsewhere. Never sent.
pub const FALLBACK: &str = "fallback";

/// The body for attempt `attempt` (0..3): the last one to the `FALLBACK` model when the body names one.
fn attempt_body(body: &Value, attempt: u32) -> Value {
    let mut b = body.clone();
    if let Some(f) = b.as_object_mut().and_then(|o| o.remove(FALLBACK)).filter(|_| attempt == 2) {
        b["model"] = f;
    }
    b
}

/// USD charged for one response (OpenRouter reports it in `usage.cost` on every call).
pub fn cost(resp: &Value) -> f64 {
    resp["usage"]["cost"].as_f64().unwrap_or(0.0)
}

/// Zero data retention: every chat request goes only to hosts that keep no prompts and never train on them
/// (OpenRouter provider routing: `zdr` restricts to ZDR endpoints, `data_collection: deny` to hosts that collect
/// nothing). Decisions pass as they are: that (alpha) API documents no routing preferences, and the Jev judge's one
/// host (TypeSafe, `typesafe/zdr`) is on OpenRouter's ZDR list.
pub struct Zdr<'a>(pub &'a dyn Provider);

impl Provider for Zdr<'_> {
    fn chat(&self, body: &Value) -> Result<Value, String> {
        let mut b = body.clone();
        b["provider"] = serde_json::json!({"zdr": true, "data_collection": "deny"});
        self.0.chat(&b)
    }
    fn decide(&self, body: &Value) -> Result<Value, String> {
        self.0.decide(body)
    }
}

pub struct OpenRouter {
    key: String,
    base: String,
    http: ureq::Agent,
}

const BASE: &str = "https://openrouter.ai";

impl OpenRouter {
    /// Key from `OPENROUTER_API_KEY`, else from `KEY=VALUE` file `AUTOHEAL_KEY_FILE`
    /// (default `<data_dir>\openrouter.env`), else the key baked into a UX-test build. Never logged.
    pub fn from_env() -> Result<Self, String> {
        let key = match std::env::var("OPENROUTER_API_KEY") {
            Ok(k) if !k.trim().is_empty() => k.trim().to_string(),
            _ => {
                let path = std::env::var_os("AUTOHEAL_KEY_FILE").map(std::path::PathBuf::from).unwrap_or_else(|| autoheal_core::data_dir().join("openrouter.env"));
                match std::fs::read_to_string(&path) {
                    Ok(text) => key_from_env_file(&text).ok_or_else(|| format!("{} has no OPENROUTER_API_KEY line.", path.display()))?,
                    Err(_) => baked_key().ok_or_else(|| format!("No OpenRouter key: set OPENROUTER_API_KEY or create {}.", path.display()))?,
                }
            }
        };
        let http = ureq::Agent::config_builder().timeout_global(Some(CALL_TIMEOUT)).http_status_as_error(false).build().into();
        Ok(OpenRouter { key, base: BASE.into(), http })
    }

    fn post(&self, path: &str, body: &Value) -> Result<Value, String> {
        let mut last = String::new();
        // Two retries, 2 s then 6 s apart: transient 429/5xx, stalls and dropped connections are common on shared
        // routes (gate 8245ec7: one 429 outlasted a single 2 s retry; gate 6e4d620: a body stalled 90 s, no retry).
        for attempt in 0..3 {
            if attempt > 0 {
                std::thread::sleep(Duration::from_secs(if attempt == 1 { 2 } else { 6 }));
            }
            let res = self.http.post(format!("{}{path}", self.base)).header("Authorization", format!("Bearer {}", self.key)).send_json(attempt_body(body, attempt));
            match res {
                Ok(mut r) => {
                    let status = r.status().as_u16();
                    let text = match r.body_mut().read_to_string() {
                        Ok(t) => t,
                        Err(e) => {
                            last = e.to_string();
                            continue;
                        }
                    };
                    if status == 200 {
                        let v: Value = serde_json::from_str(&text).map_err(|e| format!("bad JSON from provider: {e}"))?;
                        if let Some(err) = v.get("error") {
                            return Err(format!("provider error: {err}"));
                        }
                        return Ok(v);
                    }
                    last = format!("HTTP {status}: {}", text.chars().take(300).collect::<String>());
                    if status != 429 && status < 500 {
                        break;
                    }
                }
                Err(e) => last = e.to_string(),
            }
        }
        Err(last)
    }

    /// `GET /api/v1/key`: credits used so far (for budget checks).
    pub fn key_usage(&self) -> Result<f64, String> {
        let mut r = self.http.get(format!("{}/api/v1/key", self.base)).header("Authorization", format!("Bearer {}", self.key)).call().map_err(|e| e.to_string())?;
        let v: Value = r.body_mut().read_json().map_err(|e| e.to_string())?;
        v["data"]["usage"].as_f64().ok_or_else(|| "no usage in key response".into())
    }
}

impl Provider for OpenRouter {
    fn chat(&self, body: &Value) -> Result<Value, String> {
        self.post("/api/v1/chat/completions", body)
    }
    fn decide(&self, body: &Value) -> Result<Value, String> {
        self.post("/api/alpha/decisions", body)
    }
    fn ui_tool(&self) -> bool {
        std::env::var("AUTOHEAL_UI_TOOL").is_ok_and(|v| v.trim() == "1")
    }
    fn ui_fixed(&self) -> bool {
        std::env::var("AUTOHEAL_UI_TOOL").is_ok_and(|v| v.trim() == "fixed")
    }
}

/// What `Hosted` returns when this device used up its questions: `"limit_reached <limit> <reset date>"`
/// (`agent::limit_message` makes the user's sentence of it).
pub const LIMIT_REACHED: &str = "limit_reached";

/// The proxy's answer when this app is older than its `MIN_VERSION` (426, or `update_required` in `/v1/usage`).
pub const UPDATE_REQUIRED: &str = "update_required";

/// Beta: the proxy serves Ask Autoheal only to a device with an active invite code (403, or `invite` in `/v1/usage`).
pub const INVITE_REQUIRED: &str = "invite_required";
pub const CODE_DISABLED: &str = "code_disabled";
/** Accounts: this app must sign in to ask (`invite` in `/v1/usage`, or 403). */
pub const SIGN_IN_REQUIRED: &str = "sign_in_required";
/// The proxy no longer knows this session (signed out elsewhere, expired, account deleted): the app forgets it.
pub const SIGNED_OUT: &str = "signed_out";
/// Ask Autoheal is paused for everyone (`paused` in `/v1/usage`, 503 on asking): the proxy's daily budget is spent
/// (back at 00:00 UTC), or the model API refused its key or credits (back after a while). 503 is never retried.
pub const DAILY_CAP: &str = "daily_cap";
pub const PAUSED: &str = "paused";
/// The model API failed through every retry (the proxy's 502: a rate limit or a provider down).
pub const UPSTREAM: &str = "upstream";

/// The signed-in account's session token, next to the device pass (same folder, same protection). Sent in place of the
/// pass when there; the proxy may hand out a rotated one in `/v1/usage`.
fn session_file() -> std::path::PathBuf {
    autoheal_core::data_dir().join("account-session.env")
}
fn read_env(path: &std::path::Path, key: &str) -> Option<String> {
    std::fs::read_to_string(path).ok().and_then(|t| env_value(&t, key))
}

/// Autoheal's hosted proxy (a separate program, not in this repository). Registers once for an anonymous device pass, kept in
/// `<data_dir>/device-pass.env` (the service's data dir: SYSTEM or root only, like the key file; the `.env` name also
/// keeps it out of the command filters' reach). One `Hosted` serves one user question: all its model calls carry the
/// same random `X-Autoheal-Question`, so the proxy counts it once.
pub struct Hosted {
    base: String,
    pass: String,
    question: String,
    http: ureq::Agent,
    /// `GET /v1/usage` when connecting: `{used, limit, resets}`.
    pub usage: Value,
}

impl Hosted {
    /// Reads this device's usage, registering first when it has no pass yet (or the proxy no longer knows it).
    pub fn connect(base: &str) -> Result<Self, String> {
        Self::open(base, &autoheal_core::data_dir().join("device-pass.env"), &session_file())
    }

    /// Signed in (`session` holds a token): that session, rotated when the proxy says so; one the proxy no longer knows
    /// is forgotten and the device pass is used again.
    fn open(base: &str, path: &std::path::Path, session: &std::path::Path) -> Result<Self, String> {
        let http = ureq::Agent::config_builder().timeout_global(Some(CALL_TIMEOUT)).http_status_as_error(false).build().into();
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let mut h = Hosted { base: base.trim_end_matches('/').into(), pass: String::new(), question: format!("{nanos:x}-{:x}", std::process::id()), http, usage: Value::Null };
        if let Some(s) = read_env(session, "AUTOHEAL_SESSION") {
            h.pass = s;
            match h.call("GET", "/v1/usage", None) {
                Err(e) if e == SIGNED_OUT => {
                    let _ = std::fs::remove_file(session);
                }
                r => {
                    h.usage = r?;
                    if let Some(new) = h.usage["session"].as_str().filter(|t| !t.is_empty()) {
                        save_env(session, "AUTOHEAL_SESSION", new)?;
                        h.pass = new.into();
                    }
                    return Ok(h);
                }
            }
        }
        if let Some(p) = read_env(path, "AUTOHEAL_DEVICE_PASS") {
            h.pass = p;
            match h.call("GET", "/v1/usage", None) {
                Err(e) if e == "bad_pass" => {}
                r => {
                    h.usage = r?;
                    return Ok(h);
                }
            }
        }
        let reg = h.call("POST", "/v1/register", Some(&serde_json::json!({})))?;
        h.pass = reg["pass"].as_str().filter(|p| !p.is_empty()).ok_or("no pass in the register answer")?.into();
        save_env(path, "AUTOHEAL_DEVICE_PASS", &h.pass)?;
        h.usage = h.call("GET", "/v1/usage", None)?;
        Ok(h)
    }

    /// `Some((limit, reset date))` when this device has no questions left this month.
    pub fn limit_reached(&self) -> Option<(u64, String)> {
        let (used, limit) = (self.usage["used"].as_u64()?, self.usage["limit"].as_u64()?);
        (used >= limit).then(|| (limit, self.usage["resets"].as_str().unwrap_or("").into()))
    }

    /// `SIGN_IN_REQUIRED`, `INVITE_REQUIRED` or `CODE_DISABLED` while this device can't ask, else None.
    pub fn invite_blocked(&self) -> Option<&'static str> {
        [SIGN_IN_REQUIRED, INVITE_REQUIRED, CODE_DISABLED].into_iter().find(|c| self.usage["invite"] == *c)
    }

    /// The signed-in account for the GUI: `{email, plan, used, limit, resets, computer_used?, upgrade_url?}`, or Null when
    /// not signed in. `used`: the account's own count; `computer_used`: this computer's, only when it is the larger one
    /// (it limits every account on this computer).
    pub fn account(&self) -> Value {
        let u = &self.usage;
        if !u["account"].is_object() {
            return Value::Null;
        }
        // A proxy from before `account.used` sends only the larger count.
        let own = if u["account"]["used"].is_u64() { &u["account"]["used"] } else { &u["used"] };
        let mut a = serde_json::json!({"email": u["account"]["email"], "plan": u["account"]["plan"], "used": own, "limit": u["limit"], "resets": u["resets"]});
        if u["used"].as_u64() > own.as_u64() {
            a["computer_used"] = u["used"].clone();
        }
        if let Some(url) = u["upgrade_url"].as_str() {
            a["upgrade_url"] = url.into();
        }
        a
    }

    /// `DAILY_CAP` or `PAUSED` while Ask Autoheal is paused for everyone, else None.
    pub fn paused(&self) -> Option<&'static str> {
        [DAILY_CAP, PAUSED].into_iter().find(|c| self.usage["paused"] == *c)
    }

    /// The proxy serves no questions to this version (the proxy's `MIN_VERSION`).
    pub fn update_required(&self) -> bool {
        self.usage[UPDATE_REQUIRED] == true
    }

    /// Err: the proxy's `error` code ("bad_pass", "daily_cap"...), `LIMIT_REACHED` with its numbers, or a transport error.
    fn call(&self, method: &str, path: &str, body: Option<&Value>) -> Result<Value, String> {
        let url = format!("{}{path}", self.base);
        let mut last = String::new();
        // Two retries, 2 s then 6 s apart: a dropped connection, a stall or an upstream hiccup (502, a provider's 429
        // behind it) is common on shared routes.
        for attempt in 0..3 {
            if attempt > 0 {
                std::thread::sleep(Duration::from_secs(if attempt == 1 { 2 } else { 6 }));
            }
            // X-Autoheal-Version: the proxy refuses questions to versions below its MIN_VERSION. X-Autoheal-OS (windows,
            // macos, linux, android or ios): the admin page's devices by OS.
            let (auth, version, os) = (format!("Bearer {}", self.pass), env!("CARGO_PKG_VERSION"), std::env::consts::OS);
            let res = match body {
                Some(b) => self.http.post(&url).header("Authorization", auth).header("X-Autoheal-Question", &self.question).header("X-Autoheal-Version", version).header("X-Autoheal-OS", os).send_json(attempt_body(b, attempt)),
                None if method == "GET" => self.http.get(&url).header("Authorization", auth).header("X-Autoheal-Version", version).header("X-Autoheal-OS", os).config().timeout_global(Some(Duration::from_secs(10))).build().call(),
                None => return Err(format!("{method} without a body")),
            };
            let mut r = match res {
                Ok(r) => r,
                Err(e) => {
                    last = e.to_string();
                    continue;
                }
            };
            let status = r.status().as_u16();
            let text = match r.body_mut().read_to_string() {
                Ok(t) => t,
                Err(e) => {
                    last = e.to_string();
                    continue;
                }
            };
            let v: Value = serde_json::from_str(&text).map_err(|_| format!("HTTP {status} from the Autoheal proxy"))?;
            if status == 200 {
                return match v.get("error") {
                    Some(err) => Err(format!("provider error: {err}")),
                    None => Ok(v),
                };
            }
            let code = v["error"].as_str().unwrap_or("").to_string();
            if code == LIMIT_REACHED {
                return Err(format!("{LIMIT_REACHED} {} {}", v["limit"].as_u64().unwrap_or(0), v["resets"].as_str().unwrap_or("")));
            }
            last = if code.is_empty() { format!("HTTP {status}") } else { code };
            if status != 502 {
                break;
            }
        }
        Err(last)
    }
}

/// POSTs `body` to the proxy's `path` with this device's session when signed in, else its saved pass, without
/// registering (beta telemetry, sign-in). Err: no pass yet, or the proxy or the network said no.
pub fn post_with_pass(base: &str, path: &str, body: &Value) -> Result<Value, String> {
    let pass = read_env(&session_file(), "AUTOHEAL_SESSION")
        .or_else(|| read_env(&autoheal_core::data_dir().join("device-pass.env"), "AUTOHEAL_DEVICE_PASS"))
        .ok_or("no device pass")?;
    let http = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(20))).http_status_as_error(false).build().into();
    Hosted { base: base.trim_end_matches('/').into(), pass, question: String::new(), http, usage: Value::Null }.call("POST", path, Some(body))
}

/// An account session is saved here (the service's link polling runs only then).
pub fn signed_in() -> bool {
    read_env(&session_file(), "AUTOHEAL_SESSION").is_some()
}

/// `method` `path` with the signed-in account's session (never the bare device pass): the phone to computer link.
/// Err("signed_out") when this device has no session.
pub fn session_call(base: &str, method: &str, path: &str, body: Option<&Value>) -> Result<Value, String> {
    let pass = read_env(&session_file(), "AUTOHEAL_SESSION").ok_or(SIGNED_OUT)?;
    let http = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(15))).http_status_as_error(false).build().into();
    Hosted { base: base.trim_end_matches('/').into(), pass, question: String::new(), http, usage: Value::Null }.call(method, path, body)
}

impl Provider for Hosted {
    fn chat(&self, body: &Value) -> Result<Value, String> {
        self.call("POST", "/v1/chat", Some(body))
    }
    fn decide(&self, body: &Value) -> Result<Value, String> {
        self.call("POST", "/v1/decide", Some(body))
    }
    fn ui_tool(&self) -> bool {
        self.usage["ui_tool"] == true
    }
    fn ui_fixed(&self) -> bool {
        self.usage["ui_fixed"] == true
    }
}

/// POSTs `body` to the proxy's `path` like `post_with_pass`, registering a device pass first when there is none (a
/// problem report from a computer that never asked the assistant).
pub fn post_registered(base: &str, path: &str, body: &Value) -> Result<Value, String> {
    Hosted::connect(base)?.call("POST", path, Some(body))
}

/// `{status: "pending"}`, or `{status: "done", account}` with the session saved; Err("expired") when it timed out.
pub fn sign_in_poll(base: &str, flow: &str) -> Result<Value, String> {
    let mut v = post_with_pass(base, "/v1/auth/poll", &serde_json::json!({ "flow": flow }))?;
    if let Some(s) = v.get("session").and_then(Value::as_str).filter(|s| !s.is_empty()) {
        save_env(&session_file(), "AUTOHEAL_SESSION", s)?;
    }
    if let Some(o) = v.as_object_mut() {
        o.remove("session"); // stays in the service: the GUI never sees the token
    }
    Ok(v)
}

/// Ends this computer's session (on the proxy when reachable) and forgets it here either way.
pub fn sign_out(base: &str) {
    if read_env(&session_file(), "AUTOHEAL_SESSION").is_some() {
        let _ = post_with_pass(base, "/v1/auth/logout", &serde_json::json!({}));
    }
    let _ = std::fs::remove_file(session_file());
}

/// Deletes the signed-in account on the proxy, then forgets the session. Err: not signed in, or the proxy said no.
pub fn delete_account(base: &str) -> Result<(), String> {
    read_env(&session_file(), "AUTOHEAL_SESSION").ok_or(SIGNED_OUT)?;
    match post_with_pass(base, "/v1/account/delete", &serde_json::json!({})) {
        Ok(_) => {}
        Err(e) if e == SIGNED_OUT => {}
        Err(e) => return Err(e),
    }
    let _ = std::fs::remove_file(session_file());
    Ok(())
}

/// The GUI's account commands, as the desktop service and the phone app answer them: `sign_in {lang}` -> `{flow, url}`;
/// `sign_in_poll {flow}` -> `{status: "pending" | "done" | "expired"}`; `sign_out` -> `{ok}`; `delete_account` -> `{ok}`.
/// In the app instead of the browser (the iPhone): `sign_in_email {flow, email}` -> `{ok}`; `sign_in_code {flow, code}`
/// -> `{status: "done"}` with the session saved. A failure the user can't fix here is `{"error": "unreachable"}` (or
/// the proxy's own code: bad_code, code_expired...). The token never leaves.
pub fn account_call(base: &str, method: &str, p: &Value) -> Value {
    let err = |e: String| serde_json::json!({"error": if e.contains(' ') || e.is_empty() { "unreachable".into() } else { e }});
    match method {
        "sign_in" => {
            let lang: String = p["lang"].as_str().unwrap_or("en").chars().take(8).collect();
            // Registers a device pass first when there is none.
            let start = Hosted::connect(base).and_then(|h| h.call("POST", "/v1/auth/start", Some(&serde_json::json!({ "lang": lang }))));
            start.map(|v| serde_json::json!({"flow": v["flow"], "url": v["url"]})).unwrap_or_else(err)
        }
        "sign_in_email" | "sign_in_code" => {
            let flow: String = p["flow"].as_str().unwrap_or("").chars().take(128).collect();
            let (path, body) = match method {
                "sign_in_email" => ("/v1/auth/email", serde_json::json!({ "flow": flow, "email": p["email"].as_str().unwrap_or("") })),
                _ => ("/v1/auth/code", serde_json::json!({ "flow": flow, "code": p["code"].as_str().unwrap_or("") })),
            };
            match post_with_pass(base, path, &body) {
                Ok(_) if method == "sign_in_email" => serde_json::json!({"ok": true}),
                // Signed in: the poll hands over the session and saves it.
                Ok(_) => account_call(base, "sign_in_poll", &serde_json::json!({ "flow": flow })),
                Err(e) => err(e),
            }
        }
        "sign_in_poll" => {
            let flow: String = p["flow"].as_str().unwrap_or("").chars().take(128).collect();
            match sign_in_poll(base, &flow) {
                Ok(v) => serde_json::json!({"status": v["status"]}),
                Err(e) if e == "expired" => serde_json::json!({"status": "expired"}),
                Err(e) => err(e),
            }
        }
        "sign_out" => {
            sign_out(base);
            serde_json::json!({"ok": true})
        }
        _ => match delete_account(base) {
            Ok(()) => serde_json::json!({"ok": true}),
            Err(e) => err(e),
        },
    }
}

fn save_env(path: &std::path::Path, key: &str, value: &str) -> Result<(), String> {
    use std::io::Write;
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let mut f = o.open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    writeln!(f, "{key}={value}").map_err(|e| format!("{}: {e}", path.display()))
}

/// UX-test builds only (`baked-key` feature, tools/build-installer.ps1 -BakeKeyFrom): a key compiled into the exe.
/// `#[cfg]`, not `cfg!`: without the feature the macro must not expand, so a stray env var never lands in the binary.
fn baked_key() -> Option<String> {
    #[cfg(feature = "baked-key")]
    return option_env!("AUTOHEAL_BAKED_OPENROUTER_KEY").map(str::trim).filter(|k| !k.is_empty()).map(String::from);
    #[cfg(not(feature = "baked-key"))]
    None
}

fn key_from_env_file(text: &str) -> Option<String> {
    env_value(text, "OPENROUTER_API_KEY")
}

fn env_value(text: &str, name: &str) -> Option<String> {
    text.lines().find_map(|l| {
        let (k, v) = l.trim().trim_start_matches("export ").split_once('=')?;
        (k.trim() == name).then(|| v.trim().trim_matches(['"', '\'']).to_string()).filter(|v| !v.is_empty())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};

    /// A one-thread HTTP server answering each request with the next `(status, body)`; returns its URL and, per
    /// request, the request line, headers and body. Status 0: headers, then a body that never comes (a stall).
    fn mock(answers: Vec<(u16, &'static str)>) -> (String, std::sync::mpsc::Receiver<String>) {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", l.local_addr().unwrap());
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for (status, body) in answers {
                let (s, _) = l.accept().unwrap();
                let mut r = BufReader::new(s.try_clone().unwrap());
                let (mut head, mut len) = (String::new(), 0);
                loop {
                    let mut line = String::new();
                    r.read_line(&mut line).unwrap();
                    if line == "\r\n" {
                        break;
                    }
                    if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                        len = v.trim().parse().unwrap();
                    }
                    head += &line;
                }
                let mut req = vec![0; len];
                r.read_exact(&mut req).unwrap();
                tx.send(format!("{head}\r\n{}", String::from_utf8_lossy(&req))).unwrap();
                if status == 0 {
                    write!(&s, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 100\r\n\r\n ").unwrap();
                    std::thread::sleep(CALL_TIMEOUT + Duration::from_millis(500));
                    continue;
                }
                write!(&s, "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            }
        });
        (url, rx)
    }

    #[test]
    fn hosted_registers_once_counts_one_question_and_maps_the_limit() {
        let dir = std::env::temp_dir().join(format!("autoheal-hosted-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (url, rx) = mock(vec![
            (200, r#"{"pass":"p1","limit":50}"#),
            (200, r#"{"used":0,"limit":50,"resets":"2026-12-01"}"#),
            (200, r#"{"choices":[]}"#),
            (200, r#"{"choices":[]}"#),
            (200, r#"{"used":50,"limit":50,"resets":"2026-12-01"}"#),
            (429, r#"{"error":"limit_reached","limit":50,"resets":"2026-12-01"}"#),
        ]);
        let h = Hosted::open(&url, &dir.join("device-pass.env"), &dir.join("account-session.env")).unwrap();
        assert_eq!(h.limit_reached(), None);
        h.chat(&serde_json::json!({"model": "m"})).unwrap();
        h.chat(&serde_json::json!({"model": "m"})).unwrap();
        let heads: Vec<String> = rx.try_iter().collect();
        assert!(heads[0].starts_with("POST /v1/register") && heads[1].starts_with("GET /v1/usage"));
        let q = |h: &str| h.lines().find(|l| l.to_ascii_lowercase().starts_with("x-autoheal-question")).map(String::from);
        assert!(q(&heads[2]).is_some() && q(&heads[2]) == q(&heads[3]), "one question id for every call of a question");
        assert!(heads[2].contains("Bearer p1"));
        assert_eq!(std::fs::read_to_string(dir.join("device-pass.env")).unwrap(), "AUTOHEAL_DEVICE_PASS=p1\n");

        let h = Hosted::open(&url, &dir.join("device-pass.env"), &dir.join("account-session.env")).unwrap(); // the saved pass: no second registration
        assert_eq!(h.limit_reached(), Some((50, "2026-12-01".into())));
        assert_eq!(h.chat(&serde_json::json!({})).unwrap_err(), "limit_reached 50 2026-12-01");
        assert!(rx.try_iter().next().unwrap().starts_with("GET /v1/usage"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn hosted_sends_its_version_and_reads_update_required() {
        let dir = std::env::temp_dir().join(format!("autoheal-hosted-v-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("device-pass.env"), "AUTOHEAL_DEVICE_PASS=p1\n").unwrap();
        let (url, rx) = mock(vec![
            (200, r#"{"used":0,"limit":50,"resets":"2026-12-01","update_required":true,"invite":"code_disabled","ui_tool":true}"#),
            (426, r#"{"error":"update_required"}"#),
        ]);
        let h = Hosted::open(&url, &dir.join("device-pass.env"), &dir.join("account-session.env")).unwrap();
        assert!(h.update_required());
        assert_eq!(h.invite_blocked(), Some(CODE_DISABLED));
        assert!(h.ui_tool() && !h.ui_fixed(), "the A/B flag from /v1/usage");
        assert_eq!(h.chat(&serde_json::json!({})).unwrap_err(), UPDATE_REQUIRED, "426 is final: no retry");
        let (version, os) = (format!("x-autoheal-version: {}", env!("CARGO_PKG_VERSION")), format!("x-autoheal-os: {}", std::env::consts::OS));
        assert!(rx.try_iter().all(|head| head.to_ascii_lowercase().contains(&version) && head.to_ascii_lowercase().contains(&os)));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// `UI_TOOL` "fixed": `ui_tool` false (what apps before 0.8.5 read: off) and `ui_fixed` true.
    #[test]
    fn hosted_reads_ui_fixed() {
        let dir = std::env::temp_dir().join(format!("autoheal-hosted-fixed-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("device-pass.env"), "AUTOHEAL_DEVICE_PASS=p1\n").unwrap();
        let (url, _rx) = mock(vec![(200, r#"{"used":0,"limit":50,"resets":"2026-12-01","ui_tool":false,"ui_fixed":true}"#)]);
        let h = Hosted::open(&url, &dir.join("device-pass.env"), &dir.join("account-session.env")).unwrap();
        assert!(!h.ui_tool() && h.ui_fixed());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Paused for everyone: read from /v1/usage before asking; a 503 (daily cap, refused credits) is never retried,
    /// while a 502 (the model API down) gets its retries.
    #[test]
    fn hosted_reads_paused_and_never_retries_a_503() {
        let dir = std::env::temp_dir().join(format!("autoheal-hosted-p-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("device-pass.env"), "AUTOHEAL_DEVICE_PASS=p1\n").unwrap();
        let (url, rx) = mock(vec![
            (200, r#"{"used":0,"limit":50,"resets":"2026-12-01","paused":"daily_cap"}"#),
            (503, r#"{"error":"daily_cap","resets":"2026-12-12"}"#),
            (503, r#"{"error":"paused"}"#),
            (502, r#"{"error":"upstream","status":429}"#),
            (502, r#"{"error":"upstream","status":429}"#),
            (502, r#"{"error":"upstream","status":429}"#),
        ]);
        let h = Hosted::open(&url, &dir.join("device-pass.env"), &dir.join("account-session.env")).unwrap();
        assert_eq!(h.paused(), Some(DAILY_CAP));
        assert_eq!(h.chat(&serde_json::json!({})).unwrap_err(), DAILY_CAP);
        assert_eq!(h.chat(&serde_json::json!({})).unwrap_err(), PAUSED);
        assert_eq!(rx.try_iter().count(), 3, "one call each for the 503s");
        assert_eq!(h.chat(&serde_json::json!({})).unwrap_err(), UPSTREAM);
        assert_eq!(rx.try_iter().count(), 3, "three tries for the 502");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A fresh install (no pass yet) must know a code is needed before the user asks: `status` maps this to
    /// "invite_required", which shows the tour's invite step and hides the question box.
    #[test]
    fn a_new_device_registers_and_knows_it_needs_an_invite() {
        let dir = std::env::temp_dir().join(format!("autoheal-hosted-i-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (url, rx) = mock(vec![
            (200, r#"{"pass":"p1","limit":50}"#),
            (200, r#"{"used":0,"limit":50,"resets":"2026-12-01","invite":"invite_required"}"#),
        ]);
        let h = Hosted::open(&url, &dir.join("device-pass.env"), &dir.join("account-session.env")).unwrap();
        assert_eq!(h.invite_blocked(), Some(INVITE_REQUIRED));
        let heads: Vec<String> = rx.try_iter().collect();
        assert!(heads[0].starts_with("POST /v1/register") && heads[1].starts_with("GET /v1/usage") && heads[1].contains("Bearer p1"));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Signed in: the session goes in place of the pass, a rotated one is saved, and one the proxy no longer knows is
    /// forgotten (the pass is used again: never a new registration).
    #[test]
    fn a_session_is_used_rotated_and_forgotten_when_signed_out() {
        let dir = std::env::temp_dir().join(format!("autoheal-hosted-s-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("device-pass.env"), "AUTOHEAL_DEVICE_PASS=p1\n").unwrap();
        std::fs::write(dir.join("account-session.env"), "AUTOHEAL_SESSION=ahs_old\n").unwrap();
        let (url, rx) = mock(vec![
            (200, r#"{"used":12,"limit":50,"resets":"2027-01-06","account":{"email":"ada@example.com","plan":"free"},"session":"ahs_new","upgrade_url":"https://autoheal.app/upgrade/"}"#),
            (200, r#"{"choices":[]}"#),
            (401, r#"{"error":"signed_out"}"#),
            (200, r#"{"used":0,"limit":50,"resets":"2027-01-06","invite":"sign_in_required"}"#),
        ]);
        let open = || Hosted::open(&url, &dir.join("device-pass.env"), &dir.join("account-session.env")).unwrap();
        let h = open();
        assert_eq!(h.account(), serde_json::json!({"email": "ada@example.com", "plan": "free", "used": 12, "limit": 50, "resets": "2027-01-06", "upgrade_url": "https://autoheal.app/upgrade/"}));
        assert_eq!(std::fs::read_to_string(dir.join("account-session.env")).unwrap(), "AUTOHEAL_SESSION=ahs_new\n");
        h.chat(&serde_json::json!({})).unwrap();
        let h = open();
        assert_eq!((h.invite_blocked(), h.account()), (Some(SIGN_IN_REQUIRED), Value::Null));
        assert!(!dir.join("account-session.env").exists());
        let heads: Vec<String> = rx.try_iter().collect();
        assert!(heads[0].contains("Bearer ahs_old") && heads[1].contains("Bearer ahs_new") && heads[2].contains("Bearer ahs_new"));
        assert!(heads[3].starts_with("GET /v1/usage") && heads[3].contains("Bearer p1"));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Each account shows its own count; this computer's shows too only when it is the larger (binding) one.
    #[test]
    fn the_account_shows_its_own_count_and_the_computer_count_only_when_larger() {
        let h = |usage: &str| Hosted { base: String::new(), pass: String::new(), question: String::new(), http: ureq::Agent::config_builder().build().into(), usage: serde_json::from_str(usage).unwrap() };
        let a = |used: u64, own: u64| h(&format!(r#"{{"used":{used},"limit":50,"resets":"2027-01-06","account":{{"email":"b@example.com","plan":"free","used":{own}}}}}"#)).account();
        assert_eq!(a(5, 0), serde_json::json!({"email": "b@example.com", "plan": "free", "used": 0, "limit": 50, "resets": "2027-01-06", "computer_used": 5}));
        assert_eq!(a(7, 7)["computer_used"], Value::Null);
    }

    /// Gate 6e4d620: a body that never came held the question 90 s and ended it with no retry.
    #[test]
    fn a_stalled_call_gives_up_retries_and_its_last_attempt_goes_to_the_fallback_model() {
        let (url, rx) = mock(vec![(0, ""), (429, r#"{"error":{"code":429}}"#), (200, r#"{"choices":[]}"#)]);
        let http = ureq::Agent::config_builder().timeout_global(Some(CALL_TIMEOUT)).http_status_as_error(false).build().into();
        let or = OpenRouter { key: "k".into(), base: url, http };
        let t = std::time::Instant::now();
        or.chat(&serde_json::json!({"model": "m1", FALLBACK: "m2"})).unwrap();
        assert!(t.elapsed() < CALL_TIMEOUT + Duration::from_secs(10), "{:?}", t.elapsed());
        let sent: Vec<Value> = rx.try_iter().map(|r| serde_json::from_str(&r[r.find("\r\n\r\n").unwrap() + 4..]).unwrap()).collect();
        let models: Vec<&str> = sent.iter().map(|b| b["model"].as_str().unwrap()).collect();
        assert_eq!(models, ["m1", "m1", "m2"]);
        assert!(sent.iter().all(|b| b.get(FALLBACK).is_none()), "never sent");
    }

    #[test]
    fn the_proxy_route_retries_a_stalled_call_too() {
        let dir = std::env::temp_dir().join(format!("autoheal-hosted-stall-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("device-pass.env"), "AUTOHEAL_DEVICE_PASS=p1\n").unwrap();
        let (url, rx) = mock(vec![(200, r#"{"used":0,"limit":50}"#), (0, ""), (200, r#"{"choices":[]}"#)]);
        let h = Hosted::open(&url, &dir.join("device-pass.env"), &dir.join("account-session.env")).unwrap();
        assert_eq!(h.chat(&serde_json::json!({"model": "m1", FALLBACK: "m2"})).unwrap(), serde_json::json!({"choices": []}));
        let heads: Vec<String> = rx.try_iter().collect();
        assert_eq!(heads.len(), 3);
        let retry: Value = serde_json::from_str(&heads[2][heads[2].find("\r\n\r\n").unwrap() + 4..]).unwrap();
        assert_eq!(retry, serde_json::json!({"model": "m1"}), "the second attempt: same model, no fallback field");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn env_file_parsing() {
        assert_eq!(super::key_from_env_file("# c\nexport OPENROUTER_API_KEY=\"sk-or-x\"\n").as_deref(), Some("sk-or-x"));
        assert_eq!(super::key_from_env_file("OTHER=1\nOPENROUTER_API_KEY= sk \n").as_deref(), Some("sk"));
        assert_eq!(super::key_from_env_file("OPENROUTER_API_KEY=\n"), None);
    }
}
