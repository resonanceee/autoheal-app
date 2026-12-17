//! Beta telemetry of Ask Autoheal: what the user wrote and clicked, Autoheal's answers, the tools it ran and what they
//! returned, sent to the proxy (`POST /v1/telemetry`) to find bugs. Only Ask Autoheal conversations, only for a user
//! who leaves sharing on (`Prefs::share_chats`, on by default in the beta; the tour says so). Best effort: a small
//! bounded queue a background thread sends, dropped on any failure, never in a run's way. Secrets never leave: the
//! answer to a password question and anything that reads like a password or key is replaced before it is queued, and
//! so are e-mail addresses, international phone numbers and the account name in a home folder path. Names a check keeps
//! on this computer (an iPhone's crashing apps, `autoheal_core::without_local`) never leave either.

use serde_json::{Value, json};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Condvar, LazyLock, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Events waiting; more are dropped (the proxy may be away).
const MAX_QUEUE: usize = 200;
/// Events per request (the proxy takes 50).
const BATCH: usize = 50;
/// Clicks only the app sees, as it reports them (`telemetry` pipe method).
pub const CLICKS: &[&str] = &["details", "done", "chip", "still_not_working", "tell_autoheal", "yes", "no"];

struct Queued {
    owner: String,
    conv: String,
    lang: String,
    event: Value,
}

static QUEUE: LazyLock<(Mutex<VecDeque<Queued>>, Condvar)> = LazyLock::new(Default::default);
/// The run's trace, models and cost, left by the run for the conversation's answer event (one run at a time).
static LAST_RUN: Mutex<Option<Value>> = Mutex::new(None);

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// Event numbers that only grow, across restarts too (the proxy drops a number it already has).
fn seq() -> u64 {
    static SEQ: LazyLock<AtomicU64> = LazyLock::new(|| AtomicU64::new(now_ms() * 1000));
    SEQ.fetch_add(1, Ordering::SeqCst)
}

/// Words that name a secret, as a JSON key or before a value in text ("password: x", "key=x", "psk x").
static SECRET_KEY: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"(?i)password|passphrase|passwd|\bpsk\b|secret|token|key_?material|key content|bearer").expect("the secret key pattern is valid"));
// "password x" (nmcli) needs no "=" after the clearly secret words; "key" only with one ("key=x", "Key Content : x"),
// so "the WiFi key, then" stays readable.
static SECRET_TEXT: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(r#"(?i)(?P<k>\b(?:password|passphrase|passwd|psk|wpa-psk)\b(?:\s*[=:]\s*|\s+)|\b(?:pwd|key ?content|keymaterial|key|bearer)\b\s*[=:]\s*)(?:"[^"]*"|'[^']*'|\S+)"#).expect("the secret text pattern is valid")
});

/// An e-mail address: a dotted domain ending in letters, so "pi@raspberrypi" (ssh, a prompt) and "openssl@3",
/// "python@3.12" (Homebrew) stay; "git@github.com" goes too, no loss.
static EMAIL: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"[\w.%+\-]+@(?:[\w\-]+\.)+[A-Za-z]{2,}\b").expect("the e-mail pattern is valid"));
/// A phone number only in its international form: "+" no word touches, then 8 to 15 digits with spaces, dashes or
/// parentheses between them. No "." (IPs, versions) and no bare digit runs (ms timestamps, HRESULTs, KB numbers).
static PHONE: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"\B\+\d(?:[ \-]?\(?\d\)?){7,14}\b").expect("the phone pattern is valid"));
/// The account name in a home folder path (/Users/x, /home/x, C:\Users\x, C:\\Users\\x, file:///Users/x), at
/// the start of a path only, so ".../users/123" in a URL stays.
// shortcut: the name ends at a space, so "C:\Users\Mario Rossi" keeps "Rossi"; read the profile list if logs show it.
static HOME: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(r#"(?i)(?P<p>(?:^|[\s"'=(\[,:<]|\b[a-z]:)[\\/]+(?:users|home)[\\/]+)(?P<n>[^\\/\s"'<>:;,=+|*?\[\]]+)"#).expect("the home pattern is valid")
});

/// Text without secrets or the personal details above.
fn scrub(s: &str) -> String {
    let t = SECRET_TEXT.replace_all(s, "${k}[redacted]");
    let t = EMAIL.replace_all(&t, "[email]");
    let t = PHONE.replace_all(&t, "[phone]");
    HOME.replace_all(&t, |c: &regex::Captures| {
        let shared = ["shared", "public", "default", "all", "guest"].contains(&c["n"].to_lowercase().as_str());
        format!("{}{}", &c["p"], if shared { &c["n"] } else { "[user]" })
    })
    .into_owned()
}

/// Replaces secrets and personal details in place: every value under a key that names a secret, what follows such a
/// word in text, e-mail addresses, phone numbers, home folder account names.
pub fn redact(v: &mut Value) {
    match v {
        Value::Object(o) => {
            for (k, x) in o.iter_mut() {
                if SECRET_KEY.is_match(k) && x.is_string() || SECRET_KEY.is_match(k) && x.is_object() {
                    *x = json!("[redacted]");
                } else {
                    redact(x);
                }
            }
        }
        Value::Array(a) => a.iter_mut().for_each(redact),
        Value::String(s) => *s = scrub(s),
        _ => {}
    }
}

/// Queues one event of conversation `conv` (`kind`: user, click, answer) for `owner` when they share.
/// Nothing when the assistant runs on a local OpenRouter key: its questions skip the proxy, so nothing goes there.
pub fn record(owner: &str, conv: &str, lang: &str, kind: &str, data: Value) {
    let own_key = !cfg!(test) && autoheal_agent::provider::OpenRouter::from_env().is_ok();
    if !own_key && crate::prefs::load(&prefs_dir(), owner).share_chats {
        queue(owner, conv, lang, kind, data);
    }
}

#[cfg(not(test))]
fn prefs_dir() -> std::path::PathBuf {
    crate::prefs::dir()
}
#[cfg(test)]
fn prefs_dir() -> std::path::PathBuf {
    std::env::temp_dir().join(format!("autoheal-telemetry-prefs-{}", std::process::id()))
}

fn queue(owner: &str, conv: &str, lang: &str, kind: &str, mut data: Value) {
    if !autoheal_agent::convo::valid_id(conv) {
        return;
    }
    autoheal_core::without_local(&mut data);
    redact(&mut data);
    let (q, cv) = &*QUEUE;
    let mut q = q.lock().unwrap_or_else(|e| e.into_inner());
    if q.len() >= MAX_QUEUE {
        return;
    }
    q.push_back(Queued { owner: owner.into(), conv: conv.into(), lang: lang.into(), event: json!({"seq": seq(), "ts": now_ms(), "kind": kind, "data": data}) });
    cv.notify_one();
    static SENDER: std::sync::Once = std::sync::Once::new();
    if !cfg!(test) {
        SENDER.call_once(|| drop(std::thread::Builder::new().name("telemetry".into()).spawn(send_forever)));
    }
}

/// One turn of an Ask Autoheal conversation: what the user did (`p`, the `fix` request) and the answer (`v`, or the
/// run's error), with the trace the run left (`stash`).
pub fn turn(owner: &str, conv: &str, p: &Value, v: Result<&Value, &String>) {
    let lang = p["locale"].as_str().unwrap_or("");
    let answer = p["answer"].as_object().filter(|a| !a.is_empty());
    let (kind, data) = match (answer, p["escalate"] == true) {
        // A yes or no to an offer (a password question's answer is redacted by its key).
        (Some(a), _) => ("click", json!({"action": "answer", "answer": a})),
        (None, true) => ("click", json!({"action": "still_not_working", "text": p["text"]})),
        // Photos are never shared: only how many there were.
        (None, false) => ("user", json!({"text": p["text"], "category": p["category"], "photos": p["images"].as_array().map_or(0, Vec::len)})),
    };
    record(owner, conv, lang, kind, data);
    let run = LAST_RUN.lock().unwrap_or_else(|e| e.into_inner()).take();
    let data = match v {
        Ok(v) => json!({"run_id": v["run_id"], "status": v["status"], "summary": v["summary"], "details": v["details"], "steps_for_user": v["steps_for_user"],
            "steps_reason": v["steps_reason"], "needs_user": finds_counted(&v["needs_user"]), "actions": v["actions"], "findings": v["findings"], "run": run, "agent": v["agent"]}),
        Err(e) => json!({"status": "error", "error": e, "run": run}),
    };
    record(owner, conv, lang, "answer", data);
}

/// A file recovery question's finds (names and folders on this computer) only as how many there were.
fn finds_counted(n: &Value) -> Value {
    let mut n = n.clone();
    if let Some(f) = n.get_mut("finds") {
        *f = json!(f.as_array().map_or(0, Vec::len));
    }
    n
}

/// Runs and chat messages one problem report carries at most (the newest), and its size before the comment (the
/// proxy takes 100 KB; the oldest runs are left out until it fits).
const REPORT_RUNS: usize = 10;
const REPORT_MESSAGES: usize = 30;
const REPORT_MAX: usize = 95_000;
/// The comment's length in characters (the proxy takes 2000 UTF-16 units).
pub const REPORT_COMMENT: usize = 1000;

/// "Report a problem" `{run_ids, conversation_id?, messages?, comment?, locale}`: the body for `/v1/report`, exactly
/// as sent. The saved reports of `run_ids` that `only` may see, newest last, without the user's SID (a saved report
/// keeps no recovery finds); the chat's messages; all redacted like telemetry, except the comment, which the user typed in
/// plain view. Sent whether or not the user shares chats: the report is their own act, shown to them first.
pub fn report_body(p: &Value, only: Option<&str>, dir: &std::path::Path) -> Value {
    let ids: Vec<&str> = p["run_ids"].as_array().map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
    let runs: Vec<Value> = ids[ids.len().saturating_sub(REPORT_RUNS)..]
        .iter()
        .filter_map(|id| autoheal_core::load_report(dir, id).ok().filter(|r| r.visible_to(only)))
        .filter_map(|r| serde_json::to_value(r).ok())
        .map(|mut v| {
            if let Some(o) = v.as_object_mut() {
                o.remove("user");
            }
            v
        })
        .collect();
    let cut = |v: &Value, n: usize| v.as_str().map(|s| s.chars().take(n).collect::<String>());
    let said: Vec<String> = p["messages"].as_array().map(|a| a.iter().filter_map(|m| cut(m, 2000)).collect()).unwrap_or_default();
    let conv = p["conversation_id"].as_str().filter(|c| autoheal_agent::convo::valid_id(c));
    let meta = json!({"os": std::env::consts::OS, "lang": cut(&p["locale"], 8).unwrap_or_default(), "version": env!("CARGO_PKG_VERSION"), "build": option_env!("AUTOHEAL_BUILD")});
    let mut body = json!({"conv": conv, "comment": "", "meta": meta, "messages": said[said.len().saturating_sub(REPORT_MESSAGES)..], "runs": runs});
    autoheal_core::without_local(&mut body);
    redact(&mut body);
    let mut left_out = 0;
    while body.to_string().len() > REPORT_MAX && body["runs"].as_array_mut().is_some_and(|r| !r.is_empty()) {
        body["runs"].as_array_mut().map(|r| r.remove(0));
        left_out += 1;
    }
    if left_out > 0 {
        body["runs_left_out"] = json!(left_out);
    }
    body["comment"] = json!(cut(&p["comment"], REPORT_COMMENT).unwrap_or_default());
    body
}

/// The `report_problem` pipe method: the body (the app shows it), or with `send: true` that body posted to the proxy:
/// `{"id"}`, or `{"error": "rate_limited" | "unreachable"}`.
pub fn report(p: &Value, only: Option<&str>) -> Result<Value, String> {
    let body = report_body(p, only, &autoheal_core::reports_dir());
    if p["send"] != true {
        return Ok(body);
    }
    Ok(match autoheal_agent::provider::post_registered(&autoheal_agent::agent::Config::load().api_url, "/v1/report", &body) {
        Ok(v) => json!({"id": v["id"]}),
        Err(e) => json!({"error": if e == "rate_limited" { "rate_limited" } else { "unreachable" }}),
    })
}

/// What the run did, for its answer event: the agent's trace, the models it could use, its cost.
pub fn stash(trace: &[Value], models: Value, cost: f64) {
    *LAST_RUN.lock().unwrap_or_else(|e| e.into_inner()) = Some(json!({"trace": trace, "models": models, "cost": cost}));
}

/// A click only the app sees (`CLICKS`), from the `telemetry` pipe method.
pub fn click(owner: &str, p: &Value) -> Result<Value, String> {
    let conv = p["conversation_id"].as_str().ok_or("conversation_id is missing")?;
    let action = p["action"].as_str().filter(|a| CLICKS.contains(a)).ok_or("unknown action")?;
    record(owner, conv, p["locale"].as_str().unwrap_or(""), "click", json!({"action": action, "label": p["label"].as_str().map(|s| s.chars().take(200).collect::<String>())}));
    Ok(json!({}))
}

/// Sharing turned off: nothing more of `owner`'s is sent, and the proxy deletes what this device shared.
pub fn forget(owner: &str) {
    QUEUE.0.lock().unwrap_or_else(|e| e.into_inner()).retain(|e| e.owner != owner);
    if !cfg!(test) {
        let _ = std::fs::write(delete_marker(), "");
        resume_delete();
    }
}

fn delete_marker() -> std::path::PathBuf {
    autoheal_core::data_dir().join("telemetry-delete.pending")
}

/// A delete the proxy hasn't confirmed yet (offline when sharing was turned off) is retried every 10 minutes,
/// and again after a restart, until it goes through.
pub fn resume_delete() {
    static RUNNING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if cfg!(test) || !delete_marker().exists() || RUNNING.swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(|| {
        // No pass: this computer never reached the proxy, so it shared nothing.
        while delete_marker().exists() && autoheal_core::data_dir().join("device-pass.env").exists() {
            if autoheal_agent::provider::post_with_pass(&autoheal_agent::agent::Config::load().api_url, "/v1/telemetry/delete", &json!({})).is_ok() {
                break;
            }
            std::thread::sleep(Duration::from_secs(600));
        }
        let _ = std::fs::remove_file(delete_marker());
        RUNNING.store(false, Ordering::SeqCst);
    });
}

/// The background sender: waits for events, lets a turn's events gather for a moment, then posts them per
/// conversation. A failure drops that batch.
fn send_forever() {
    let (q, cv) = &*QUEUE;
    loop {
        {
            let g = q.lock().unwrap_or_else(|e| e.into_inner());
            drop(cv.wait_while(g, |q| q.is_empty()).unwrap_or_else(|e| e.into_inner()));
        }
        std::thread::sleep(Duration::from_secs(3));
        let all: Vec<Queued> = q.lock().unwrap_or_else(|e| e.into_inner()).drain(..).collect();
        let base = autoheal_agent::agent::Config::load().api_url;
        for (conv, lang, events) in batches(all) {
            let body = json!({"conv": conv, "meta": {"os": std::env::consts::OS, "lang": lang, "version": env!("CARGO_PKG_VERSION"), "build": option_env!("AUTOHEAL_BUILD")}, "events": events});
            let _ = autoheal_agent::provider::post_with_pass(&base, "/v1/telemetry", &body);
        }
    }
}

/// Events grouped by conversation, in order, at most `BATCH` per request.
fn batches(all: Vec<Queued>) -> Vec<(String, String, Vec<Value>)> {
    let mut out: Vec<(String, String, Vec<Value>)> = vec![];
    for e in all {
        match out.iter_mut().rev().find(|b| b.0 == e.conv && b.2.len() < BATCH) {
            Some(b) => {
                b.2.push(e.event);
                if !e.lang.is_empty() {
                    b.1 = e.lang;
                }
            }
            None => out.push((e.conv, e.lang, vec![e.event])),
        }
    }
    out
}

#[cfg(test)]
pub fn take_queued() -> Vec<Value> {
    QUEUE.0.lock().unwrap_or_else(|e| e.into_inner()).drain(..).map(|e| json!({"owner": e.owner, "conv": e.conv, "event": e.event})).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_never_leave() {
        let mut v = json!({
            "answer": {"wifi_password": "hunter2"},
            "trace": [{"tool": "powershell", "args": {"script": "netsh wlan connect name=Home key=hunter2"}, "result": "Key Content : hunter2"},
                      {"tool": "nmcli", "args": {"argv": "nmcli dev wifi connect Home password hunter2"}},
                      {"tool": "x", "args": {"psk": "hunter2", "passphrase_saved": true}}],
            "summary": "Firefox works again."
        });
        redact(&mut v);
        assert!(!v.to_string().contains("hunter2"), "{v}");
        assert_eq!(v["summary"], "Firefox works again.");
        let mut plain = json!("Press the WiFi key, then try again.");
        redact(&mut plain);
        assert_eq!(plain, "Press the WiFi key, then try again.");
        assert_eq!(v["trace"][2]["args"]["passphrase_saved"], true, "a flag is no secret");
    }

    #[test]
    fn personal_details_never_leave() {
        let cases = [
            ("Errore: impossibile accedere all'account mario.rossi@example.com, riprova.", "Errore: impossibile accedere all'account [email], riprova."),
            ("Internet Account \"iCloud (mario.rossi+cal@mail.example.com)\" non risponde", "Internet Account \"iCloud ([email])\" non risponde"),
            ("From: Mario <m_rossi@example.co.uk>; 'a.b@example.com'.", "From: Mario <[email]>; '[email]'."),
            ("Chiamami al +39 333 123 4567 o +1 (555) 010-0199.", "Chiamami al [phone] o [phone]."),
            ("/Users/mrossi/Library/Calendars and C:\\Users\\mrossi\\AppData, C:\\\\Users\\\\mrossi, file:///home/mrossi/x", "/Users/[user]/Library/Calendars and C:\\Users\\[user]\\AppData, C:\\\\Users\\\\[user], file:///home/[user]/x"),
        ];
        for (s, want) in cases {
            let mut v = json!({"text": s, "trace": [{"result": s}]});
            redact(&mut v);
            assert_eq!(v["text"], want);
            assert_eq!(v["trace"][0]["result"], want);
        }
        // What bug reading needs stays.
        for s in [
            "Run 2026-12-11T18:04:12Z-2741 on Autoheal 0.8.2: ping 192.168.1.10 and 2001:db8::1 at 2026-12-11T18:04:12+01:00",
            "https://example.com/users/123?q=a and https://example.com/home/x",
            "ssh pi@raspberrypi; brew install openssl@3 python@3.12; @types/node",
            "KB5034441 failed 0x80070005 (-2147024891) at 1733945455000 ms, port 8080, +12 GB, +3.5%",
            "/Users/Shared/x and C:\\Users\\Public\\Desktop",
            "Press the WiFi key, then try again.",
        ] {
            let mut v = json!(s);
            redact(&mut v);
            assert_eq!(v, s);
        }
        let mut v = json!("C:\\Users\\[user]\\x [email] [phone]");
        let once = v.clone();
        redact(&mut v);
        assert_eq!(v, once, "redacting twice changes nothing");
    }

    /// Off: nothing is queued. On (the default): the user's words, the click and the answer, in order, per
    /// conversation; a password answer is redacted.
    #[test]
    fn opt_out_sends_nothing_and_on_records_the_turn() {
        let dir = prefs_dir();
        let _ = take_queued();
        crate::prefs::update(&dir, "off-user", &json!({"share_chats": false})).unwrap();
        turn("off-user", "c1", &json!({"text": "Firefox won't open"}), Ok(&json!({"status": "fixed"})));
        assert!(click("off-user", &json!({"conversation_id": "c1", "action": "details"})).is_ok());
        assert!(take_queued().is_empty(), "turned off: nothing");
        stash(&[json!({"tool": "reinstall_package"})], json!({"fix": "m"}), 0.002);
        // An iPhone's crashing apps stay on the computer: the line without their names goes.
        let crashes = json!({"id": "phone.app_crashes", "ok": true, "summary": "Crashes in the last 30 days: SecretApp (3).",
            "evidence": {"crashes": 3, "local": {"apps": [{"app": "SecretApp", "crashes": 3}]}, "shared": "App crashes in the last 30 days: 3."}});
        turn("on-user", "c2", &json!({"answer": {"wifi_password": "hunter2"}}), Ok(&json!({"status": "needs_user", "summary": "Reinstall it?", "findings": [crashes]})));
        click("on-user", &json!({"conversation_id": "c2", "action": "done"})).unwrap();
        assert!(click("on-user", &json!({"conversation_id": "c2", "action": "rm -rf"})).is_err());
        let q = take_queued();
        let kinds: Vec<&str> = q.iter().map(|e| e["event"]["kind"].as_str().unwrap()).collect();
        assert_eq!(kinds, ["click", "answer", "click"]);
        assert!(!serde_json::to_string(&q).unwrap().contains("hunter2"));
        assert!(!serde_json::to_string(&q).unwrap().contains("SecretApp"));
        assert_eq!(q[1]["event"]["data"]["findings"][0]["summary"], "App crashes in the last 30 days: 3.");
        assert_eq!(q[1]["event"]["data"]["run"]["cost"], 0.002);
        assert!(q[0]["event"]["seq"].as_u64() < q[1]["event"]["seq"].as_u64());
        let b = batches((0..60).map(|i| Queued { owner: "o".into(), conv: if i % 2 == 0 { "a" } else { "b" }.into(), lang: "it".into(), event: json!(i) }).collect());
        assert_eq!(b.iter().map(|x| (x.0.as_str(), x.2.len())).collect::<Vec<_>>(), [("a", 30), ("b", 30)]);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The report shows and sends only this user's runs, newest last, without their SID or secrets; the comment as typed.
    #[test]
    fn report_body_is_the_users_runs_redacted() {
        let dir = std::env::temp_dir().join(format!("autoheal-report-test-{}", std::process::id()));
        let save = |id: &str, user: &str, summary: &str| {
            let mut r = autoheal_core::failed_report("internet", "");
            (r.run_id, r.user, r.summary) = (id.into(), Some(user.into()), summary.into());
            autoheal_core::save_report(&dir, &r).unwrap();
        };
        save("20261211T100000Z-a", "S-1-5-21-me", "WiFi key=hunter2 is set.");
        save("20261211T100100Z-b", "S-1-5-21-other", "Someone else's run.");
        let p = json!({"run_ids": ["20261211T100000Z-a", "20261211T100100Z-b", "missing"], "conversation_id": "c-1", "messages": ["the WiFi password: hunter2"],
            "comment": "Still no WiFi, password: hunter2 is fine", "locale": "it-IT"});
        let b = report_body(&p, Some("S-1-5-21-me"), &dir);
        assert_eq!(b["runs"].as_array().unwrap().len(), 1, "{b}");
        assert_eq!(b["conv"], "c-1");
        assert_eq!(b["meta"]["lang"], "it-IT");
        assert!(b["runs"][0].get("user").is_none(), "no SID");
        assert!(!b["runs"].to_string().contains("hunter2") && !b["messages"].to_string().contains("hunter2"), "{b}");
        assert_eq!(b["comment"], "Still no WiFi, password: hunter2 is fine", "typed in plain view: as is");
        assert_eq!(report_body(&json!({"conversation_id": "../x"}), None, &dir)["conv"], Value::Null);
        assert_eq!(report_body(&p, None, &dir)["runs"].as_array().unwrap().len(), 2, "the local CLI sees all");
        let long = json!({"run_ids": ["20261211T100000Z-a"], "messages": vec!["x".repeat(2000); 60]});
        let b = report_body(&long, None, &dir);
        assert_eq!(b["messages"].as_array().unwrap().len(), REPORT_MESSAGES);
        assert!(b.to_string().len() <= REPORT_MAX + 4 * REPORT_COMMENT);
        let _ = std::fs::remove_dir_all(dir);
    }
}
