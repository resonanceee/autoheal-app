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
        let http = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(90))).http_status_as_error(false).build().into();
        Ok(OpenRouter { key, http })
    }

    fn post(&self, path: &str, body: &Value) -> Result<Value, String> {
        let mut last = String::new();
        // One retry: transient 429/5xx and dropped connections are common on shared routes.
        for attempt in 0..2 {
            if attempt > 0 {
                std::thread::sleep(Duration::from_secs(2));
            }
            let res = self.http.post(format!("{BASE}{path}")).header("Authorization", format!("Bearer {}", self.key)).send_json(body);
            match res {
                Ok(mut r) => {
                    let status = r.status().as_u16();
                    let text = r.body_mut().read_to_string().map_err(|e| e.to_string())?;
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
        let mut r = self.http.get(format!("{BASE}/api/v1/key")).header("Authorization", format!("Bearer {}", self.key)).call().map_err(|e| e.to_string())?;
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
}

/// What `Hosted` returns when this device used up its questions: `"limit_reached <limit> <reset date>"`
/// (`agent::limit_message` makes the user's sentence of it).
pub const LIMIT_REACHED: &str = "limit_reached";

/// The proxy's answer when this app is older than its `MIN_VERSION` (426, or `update_required` in `/v1/usage`).
pub const UPDATE_REQUIRED: &str = "update_required";

/// Beta: the proxy serves Ask Autoheal only to a device with an active invite code (403, or `invite` in `/v1/usage`).
pub const INVITE_REQUIRED: &str = "invite_required";
pub const CODE_DISABLED: &str = "code_disabled";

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
        Self::open(base, &autoheal_core::data_dir().join("device-pass.env"))
    }

    fn open(base: &str, path: &std::path::Path) -> Result<Self, String> {
        let http = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(90))).http_status_as_error(false).build().into();
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let mut h = Hosted { base: base.trim_end_matches('/').into(), pass: String::new(), question: format!("{nanos:x}-{:x}", std::process::id()), http, usage: Value::Null };
        if let Some(p) = std::fs::read_to_string(path).ok().and_then(|t| env_value(&t, "AUTOHEAL_DEVICE_PASS")) {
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
        save_pass(path, &h.pass)?;
        h.usage = h.call("GET", "/v1/usage", None)?;
        Ok(h)
    }

    /// `Some((limit, reset date))` when this device has no questions left this month.
    pub fn limit_reached(&self) -> Option<(u64, String)> {
        let (used, limit) = (self.usage["used"].as_u64()?, self.usage["limit"].as_u64()?);
        (used >= limit).then(|| (limit, self.usage["resets"].as_str().unwrap_or("").into()))
    }

    /// `INVITE_REQUIRED` or `CODE_DISABLED` while this device can't ask (beta invite codes), else None.
    pub fn invite_blocked(&self) -> Option<&'static str> {
        [INVITE_REQUIRED, CODE_DISABLED].into_iter().find(|c| self.usage["invite"] == *c)
    }

    /// The proxy serves no questions to this version (the proxy's `MIN_VERSION`).
    pub fn update_required(&self) -> bool {
        self.usage[UPDATE_REQUIRED] == true
    }

    /// Err: the proxy's `error` code ("bad_pass", "daily_cap"...), `LIMIT_REACHED` with its numbers, or a transport error.
    fn call(&self, method: &str, path: &str, body: Option<&Value>) -> Result<Value, String> {
        let url = format!("{}{path}", self.base);
        let mut last = String::new();
        // One retry: a dropped connection or an upstream hiccup (502) is common on shared routes.
        for attempt in 0..2 {
            if attempt > 0 {
                std::thread::sleep(Duration::from_secs(2));
            }
            // X-Autoheal-Version: the proxy refuses questions to versions below its MIN_VERSION.
            let (auth, version) = (format!("Bearer {}", self.pass), env!("CARGO_PKG_VERSION"));
            let res = match body {
                Some(b) => self.http.post(&url).header("Authorization", auth).header("X-Autoheal-Question", &self.question).header("X-Autoheal-Version", version).send_json(b),
                None if method == "GET" => self.http.get(&url).header("Authorization", auth).header("X-Autoheal-Version", version).config().timeout_global(Some(Duration::from_secs(10))).build().call(),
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
            let text = r.body_mut().read_to_string().map_err(|e| e.to_string())?;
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

/// POSTs `body` to the proxy's `path` with this device's saved pass, without registering (beta telemetry). Err: no
/// pass yet, or the proxy or the network said no.
pub fn post_with_pass(base: &str, path: &str, body: &Value) -> Result<Value, String> {
    let file = autoheal_core::data_dir().join("device-pass.env");
    let pass = std::fs::read_to_string(file).ok().and_then(|t| env_value(&t, "AUTOHEAL_DEVICE_PASS")).ok_or("no device pass")?;
    let http = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(20))).http_status_as_error(false).build().into();
    Hosted { base: base.trim_end_matches('/').into(), pass, question: String::new(), http, usage: Value::Null }.call("POST", path, Some(body))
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
}

fn save_pass(path: &std::path::Path, pass: &str) -> Result<(), String> {
    use std::io::Write;
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let mut f = o.open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    writeln!(f, "AUTOHEAL_DEVICE_PASS={pass}").map_err(|e| format!("{}: {e}", path.display()))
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
    /// request, the request line and headers.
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
                r.read_exact(&mut vec![0; len]).unwrap();
                tx.send(head).unwrap();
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
        let h = Hosted::open(&url, &dir.join("device-pass.env")).unwrap();
        assert_eq!(h.limit_reached(), None);
        h.chat(&serde_json::json!({"model": "m"})).unwrap();
        h.chat(&serde_json::json!({"model": "m"})).unwrap();
        let heads: Vec<String> = rx.try_iter().collect();
        assert!(heads[0].starts_with("POST /v1/register") && heads[1].starts_with("GET /v1/usage"));
        let q = |h: &str| h.lines().find(|l| l.to_ascii_lowercase().starts_with("x-autoheal-question")).map(String::from);
        assert!(q(&heads[2]).is_some() && q(&heads[2]) == q(&heads[3]), "one question id for every call of a question");
        assert!(heads[2].contains("Bearer p1"));
        assert_eq!(std::fs::read_to_string(dir.join("device-pass.env")).unwrap(), "AUTOHEAL_DEVICE_PASS=p1\n");

        let h = Hosted::open(&url, &dir.join("device-pass.env")).unwrap(); // the saved pass: no second registration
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
        let h = Hosted::open(&url, &dir.join("device-pass.env")).unwrap();
        assert!(h.update_required());
        assert_eq!(h.invite_blocked(), Some(CODE_DISABLED));
        assert!(h.ui_tool(), "the A/B flag from /v1/usage");
        assert_eq!(h.chat(&serde_json::json!({})).unwrap_err(), UPDATE_REQUIRED, "426 is final: no retry");
        let version = format!("x-autoheal-version: {}", env!("CARGO_PKG_VERSION"));
        assert!(rx.try_iter().all(|head| head.to_ascii_lowercase().contains(&version)));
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
        let h = Hosted::open(&url, &dir.join("device-pass.env")).unwrap();
        assert_eq!(h.invite_blocked(), Some(INVITE_REQUIRED));
        let heads: Vec<String> = rx.try_iter().collect();
        assert!(heads[0].starts_with("POST /v1/register") && heads[1].starts_with("GET /v1/usage") && heads[1].contains("Bearer p1"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn env_file_parsing() {
        assert_eq!(super::key_from_env_file("# c\nexport OPENROUTER_API_KEY=\"sk-or-x\"\n").as_deref(), Some("sk-or-x"));
        assert_eq!(super::key_from_env_file("OTHER=1\nOPENROUTER_API_KEY= sk \n").as_deref(), Some("sk"));
        assert_eq!(super::key_from_env_file("OPENROUTER_API_KEY=\n"), None);
    }
}
