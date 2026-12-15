//! Phone to computer link, the computer's side (issue #42; the proxy is a separate program, not in this repository). While this computer is signed in to an
//! account, the service asks the proxy for that account's open phone-check requests every 10 s: one request at a
//! time, longer waits after errors, none at all while signed out. A new request opens the GUI on its phone view (the
//! app is started for the person at the screen when no GUI listens); the event repeats each poll until the GUI
//! reports a state for it. The GUI reports through `report`: states and the check's plain words, nothing else.
//! macOS and Windows only (the phone check needs them); Linux builds it for the shared `link_report` request.
#![cfg_attr(target_os = "linux", allow(dead_code))]

use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

pub const EVERY: Duration = Duration::from_secs(10);
/// Right after starting the app: look again soon, so its view comes up once it listens.
const SOON: Duration = Duration::from_secs(3);
/// The longest wait after errors in a row.
const MOST: Duration = Duration::from_secs(300);
const STATES: [&str; 5] = ["opened", "phone_seen", "checking", "done", "failed"];

#[derive(Debug, PartialEq)]
pub enum Step {
    /// The GUI shows the phone view (`phone_link` event).
    Show(Value),
    /// No GUI listens: start the app.
    Launch,
    /// No longer open on the proxy (done, failed, expired, replaced): the GUI closes its view quietly.
    Closed(String),
}

#[derive(Default)]
pub struct Poller {
    errors: u32,
    /// The requests open in the last answer.
    open: BTreeSet<String>,
    /// The GUI reported a state for these: no more events.
    reported: BTreeSet<String>,
    /// The app was started for these (once each).
    launched: BTreeSet<String>,
}

impl Poller {
    /// One answer of `GET /v1/link/pending` (`gui`: a GUI listens): what to do, and the wait before the next poll.
    pub fn on(&mut self, answer: Result<Value, String>, gui: bool) -> (Vec<Step>, Duration) {
        let v = match answer {
            Ok(v) => v,
            Err(_) => {
                self.errors = (self.errors + 1).min(5);
                return (vec![], (EVERY * 2u32.pow(self.errors)).min(MOST));
            }
        };
        self.errors = 0;
        let links: Vec<&Value> = v["links"].as_array().into_iter().flatten().filter(|l| l["kind"] == "phone_check" && l["id"].is_string()).collect();
        let now: BTreeSet<String> = links.iter().filter_map(|l| l["id"].as_str().map(String::from)).collect();
        let mut steps: Vec<Step> = self.open.difference(&now).map(|id| Step::Closed(id.clone())).collect();
        self.reported.retain(|id| now.contains(id));
        self.launched.retain(|id| now.contains(id));
        let mut wait = EVERY;
        for l in links {
            let id = l["id"].as_str().unwrap_or_default();
            if self.reported.contains(id) {
                continue;
            }
            if gui {
                steps.push(Step::Show(json!({"event": "phone_link", "id": id, "platform": l["platform"], "model": l["model"]})));
            } else if self.launched.insert(id.into()) {
                steps.push(Step::Launch);
                wait = SOON;
            }
        }
        self.open = now;
        (steps, wait)
    }

    /// Signed out: every open view closes and nothing is remembered.
    pub fn signed_out(&mut self) -> Vec<Step> {
        let steps = std::mem::take(&mut self.open).into_iter().map(Step::Closed).collect();
        *self = Self::default();
        steps
    }
}

static POLLER: LazyLock<Mutex<Poller>> = LazyLock::new(Default::default);
fn poller() -> std::sync::MutexGuard<'static, Poller> {
    POLLER.lock().unwrap_or_else(|e| e.into_inner())
}

/// The service's polling thread. `call`: the proxy with this computer's session; `gui`: a GUI listens; `push`: an event
/// to the GUIs; `launch`: starts the app for the console user.
pub fn poll(api: impl Fn() -> String, gui: impl Fn() -> bool, push: impl Fn(&Value), launch: impl Fn()) {
    loop {
        let (steps, wait) = if autoheal_agent::provider::signed_in() {
            let answer = autoheal_agent::provider::session_call(&api(), "GET", "/v1/link/pending", None);
            poller().on(answer, gui())
        } else {
            (poller().signed_out(), EVERY)
        };
        for s in steps {
            match s {
                Step::Show(ev) => push(&ev),
                Step::Closed(id) => push(&json!({"event": "phone_link_closed", "id": id})),
                Step::Launch => launch(),
            }
        }
        std::thread::sleep(wait);
    }
}

/// `link_report` from the GUI: `{id, state, summary?, findings?}` to `POST /v1/link/{id}` through `call(path, body)`.
/// `{"ok": true}`, or `{"error": code}` ("closed": the phone gave up or it expired; the GUI then closes quietly).
pub fn report(p: &Value, call: impl FnOnce(&str, &Value) -> Result<Value, String>) -> Value {
    let id = p["id"].as_str().unwrap_or("");
    let state = p["state"].as_str().unwrap_or("");
    // The id goes into the URL path: only the proxy's own alphabet.
    if !(16..=40).contains(&id.len()) || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') || !STATES.contains(&state) {
        return json!({"error": "bad_request"});
    }
    poller().reported.insert(id.into());
    let line = |s: &str, n: usize| s.trim().chars().take(n).collect::<String>();
    let mut body = json!({"state": state});
    if let Some(s) = p["summary"].as_str() {
        body["summary"] = json!(line(s, 500));
    }
    if let Some(f) = p["findings"].as_array() {
        body["findings"] = json!(f.iter().filter_map(Value::as_str).map(|s| line(s, 200)).filter(|s| !s.is_empty()).take(20).collect::<Vec<_>>());
    }
    match call(&format!("/v1/link/{id}"), &body) {
        Ok(_) => json!({"ok": true}),
        Err(e) => json!({"error": if e.contains(' ') || e.is_empty() { "unreachable".into() } else { e }}),
    }
}

/// Starts the app for the person at the screen (the service runs as root / SYSTEM).
pub fn launch() {
    #[cfg(target_os = "macos")]
    let _ = autoheal_core::macos::session::run(&["/usr/bin/open", "-b", "com.autoheal.app"]);
    // Machine-wide install first, then a per-user one; the task returns once it started.
    #[cfg(windows)]
    let _ = autoheal_core::win::fixes::user_code_for(
        r#"$p = "$env:ProgramFiles\Autoheal\autoheal-app.exe", "$env:LOCALAPPDATA\Autoheal\autoheal-app.exe" | Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $p) { exit 1 }
Start-Process $p; exit 0"#,
        20,
        false,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "abcdefghijklmnop0123";
    fn pending(ids: &[&str]) -> Result<Value, String> {
        Ok(json!({"links": ids.iter().map(|id| json!({"id": id, "kind": "phone_check", "platform": "ios", "model": "iPhone 15", "state": "pending"})).collect::<Vec<_>>()}))
    }
    fn shown(id: &str) -> Step {
        Step::Show(json!({"event": "phone_link", "id": id, "platform": "ios", "model": "iPhone 15"}))
    }

    #[test]
    fn errors_back_off_and_an_answer_resets_the_wait() {
        let mut p = Poller::default();
        let waits: Vec<u64> = (0..7).map(|_| p.on(Err("unreachable".into()), true).1.as_secs()).collect();
        assert_eq!(waits, [20, 40, 80, 160, 300, 300, 300]);
        assert_eq!(p.on(pending(&[]), true), (vec![], EVERY));
        assert_eq!(p.on(Err("HTTP 500".into()), true).1.as_secs(), 20);
    }

    #[test]
    fn a_request_is_shown_until_the_gui_reports_then_closes_when_it_goes() {
        let mut p = Poller::default();
        assert_eq!(p.on(pending(&[ID]), true), (vec![shown(ID)], EVERY));
        // Not reported yet (a GUI that started late may have missed it): again.
        assert_eq!(p.on(pending(&[ID]), true).0, vec![shown(ID)]);
        p.reported.insert(ID.into());
        assert_eq!(p.on(pending(&[ID]), true).0, vec![]);
        // Done, expired or replaced by a newer one: the view closes, the new one shows.
        let next = "qrstuvwxyzabcdef4567";
        assert_eq!(p.on(pending(&[next]), true).0, vec![Step::Closed(ID.into()), shown(next)]);
        assert!(p.reported.is_empty());
    }

    #[test]
    fn without_a_gui_the_app_starts_once_and_the_view_follows() {
        let mut p = Poller::default();
        assert_eq!(p.on(pending(&[ID]), false), (vec![Step::Launch], SOON));
        assert_eq!(p.on(pending(&[ID]), false), (vec![], EVERY));
        assert_eq!(p.on(pending(&[ID]), true).0, vec![shown(ID)]);
    }

    #[test]
    fn other_kinds_and_bad_answers_are_ignored_and_signing_out_closes_views() {
        let mut p = Poller::default();
        assert_eq!(p.on(Ok(json!({"links": [{"id": ID, "kind": "other"}, {"kind": "phone_check"}]})), true).0, vec![]);
        assert_eq!(p.on(Ok(json!({"oops": 1})), true), (vec![], EVERY));
        p.on(pending(&[ID]), true);
        assert_eq!(p.signed_out(), vec![Step::Closed(ID.into())]);
        assert_eq!(p.signed_out(), vec![]);
    }

    #[test]
    fn reports_go_to_the_proxy_trimmed_and_stop_the_events() {
        let id = "reportreportreport01";
        let mut sent = None;
        let r = report(&json!({"id": id, "state": "done", "summary": " Battery 91% ", "findings": ["a", 3, "", "x".repeat(300)], "extra": 1}), |path, body| {
            sent = Some((path.to_string(), body.clone()));
            Ok(json!({"ok": true}))
        });
        assert_eq!(r, json!({"ok": true}));
        let (path, body) = sent.unwrap();
        assert_eq!(path, format!("/v1/link/{id}"));
        assert_eq!(body, json!({"state": "done", "summary": "Battery 91%", "findings": ["a", "x".repeat(200)]}));
        assert!(poller().reported.contains(id));
        // The proxy's answers: closed (expired, the phone gave up) passes through; a transport error is "unreachable".
        assert_eq!(report(&json!({"id": id, "state": "failed"}), |_, _| Err("closed".into())), json!({"error": "closed"}));
        assert_eq!(report(&json!({"id": id, "state": "opened"}), |_, _| Err("io: timed out".into())), json!({"error": "unreachable"}));
    }

    #[test]
    fn bad_reports_never_reach_the_proxy() {
        for p in [json!({"id": "../../v1/chat/xxxxxxxx", "state": "done"}), json!({"id": "short", "state": "done"}), json!({"id": ID, "state": "fixed"}), json!({})] {
            assert_eq!(report(&p, |_, _| panic!("sent {p}")), json!({"error": "bad_request"}));
        }
    }
}
