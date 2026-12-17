//! The service: serves requests as JSON lines (DESIGN.md) over a local transport: the named pipe `\\.\pipe\autoheal` on
//! Windows (`service/pipe.rs`), the Unix socket `/run/autoheal/autoheal.sock` on Linux and
//! `/var/run/autoheal/autoheal.sock` on macOS (`service/unix.rs`). Request
//! `{"id","method","params"}`, then `{"id","progress":{"step","pct"}}`* and one `{"id","result"}` or `{"id","error"}`.
//! Rules come from autoheal-core; what they can't fix goes to the AI agent (autoheal-agent) when it is available.

use autoheal_agent::agent::{self, Config, Machine};
use autoheal_agent::convo::{self, Convo, Turn};
use autoheal_agent::recover;
use autoheal_agent::space;
use autoheal_agent::ui;
#[cfg(target_os = "linux")]
use autoheal_agent::linux::LinuxMachine as OsMachine;
#[cfg(target_os = "macos")]
use autoheal_agent::macos::MacMachine as OsMachine;
use autoheal_agent::provider::{Hosted, OpenRouter, Provider};
#[cfg(windows)]
use autoheal_agent::win::WinMachine as OsMachine;
use autoheal_core::engine::Progress;
use autoheal_core::quick::{Decision, Flag, internet_down};
use autoheal_core::{Action, ActionStatus, Finding, Layer, Report, Status, i18n};
#[cfg(windows)]
use autoheal_core::win::{self as os, dispatch::{self as rules, online}};
#[cfg(target_os = "linux")]
use autoheal_core::linux::{self as os, online};
#[cfg(target_os = "linux")]
use autoheal_core::linux as rules;
#[cfg(target_os = "macos")]
use autoheal_core::macos::{self as os, dispatch as rules, online};
use crate::flag;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::sync::{LazyLock, Mutex};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

#[cfg(windows)]
mod pipe;
#[cfg(windows)]
use pipe as transport;
mod link;
#[cfg(unix)]
mod unix;
#[cfg(unix)]
use unix as transport;
pub use transport::{install, run_service, uninstall};
use transport::{Conn, caller, connected, read_request};

/// One run at a time: two fixes racing on the same adapter would undo each other. An agent run holds it for its
/// whole run; the agent reaches the rules through `rules::dispatch`, which never takes it.
static RUN: Mutex<()> = Mutex::new(());

/// Tests that set or read the process-wide `RUN_USER` take turns, or one sees the other's user.
#[cfg(test)]
pub(crate) static RUN_USER_TEST: Mutex<()> = Mutex::new(());

/// Who sent a request.
pub struct Caller {
    /// Windows: the SID; Linux: the uid as text (SO_PEERCRED). Runs, history and conversations are kept per this.
    pub sid: String,
    /// An elevated administrator (Linux: root): sees and can undo every user's runs. A UAC-filtered admin token (the
    /// GUI) is not.
    pub admin: bool,
}

/// `client`: the pipe connection that asked, and who is on it (None: the local CLI, run as administrator). If the
/// connection drops during a `fix`, the run stops at its next safe point and everything it changed is rolled back
/// (the GUI's Stop button just closes the connection).
pub fn dispatch(method: &str, p: &Value, progress: Progress, client: Option<(&Conn, &Caller)>) -> Result<Value, String> {
    // History and undo are per user: None sees everything.
    let only = client.map(|c| c.1).filter(|c| !c.admin).map(|c| c.sid.as_str());
    let reports = autoheal_core::reports_dir();
    let not_found = |id: &str| format!("No report found for run {id}.");
    let owner = client.map_or("local", |c| c.1.sid.as_str());
    match method {
        // `online` gates the GUI's free-text box: true only when the assistant can actually run.
        // `flagged`: every problem noticed in the background and not fixed yet that this caller hasn't hidden (the GUI's
        // flagged rows). `categories`: what this OS's engine has rules for; the GUI shows exactly those rows.
        "status" => return Ok(status(owner)),
        // Ask Autoheal's "New chat" and the app closing: drop that conversation now rather than after 30 idle minutes.
        "forget" => return forget(p, owner),
        // `{}` reads the caller's preferences, `{"set": {"auto_brightness": bool}}` changes them; both answer the prefs.
        "prefs" => return prefs(p, owner),
        // Beta: a click in Ask Autoheal only the app sees (Details, Done...), for the shared conversation.
        "telemetry" => return crate::telemetry::click(owner, p),
        // "Report a problem": the exact body it would send (the app shows it); with `send: true`, sent to the proxy.
        "report_problem" => return crate::telemetry::report(p, only),
        // Accounts: sign-in in the browser, handed back by polling; the session token stays in the service.
        "sign_in" | "sign_in_poll" | "sign_out" | "delete_account" => return Ok(account(method, p)),
        // The phone view's states and result for the phone that asked (service/link.rs).
        "link_report" => return Ok(link::report(p, |path, body| autoheal_agent::provider::session_call(&Config::load().api_url, "POST", path, Some(body)))),
        // Linux "Update now": installs the newest signed .deb (update.rs). Never asked for in the background.
        "update" => return crate::update::install(),
        // The connection watch's Stop (issue #45): it ends now and saves what it saw.
        "watch_stop" => return Ok(json!({"stopped": autoheal_core::watch::stop()})),
        "dismiss" | "undismiss" => return dismiss(p, owner, method == "undismiss", &crate::prefs::dir(), &mut flag::flags()),
        // The first scan's "Is this on purpose?" and Settings' "Your choices": {category, root_cause, decision:
        // keep | fixed | reset}; answers the prefs.
        "choose" => return choose(p, owner, &crate::prefs::dir(), &flag::flags()),
        // Once per machine, the GUI's first look after setup (`first_scan`); every later ask answers at once.
        "first_scan" if !first_scan_due(&autoheal_core::data_dir()) => return Ok(json!({"skipped": true})),
        // Recover a deleted file or folder: read-only searches, then a copy of one result as the caller.
        "recover_search" | "recover_points" | "recover_missing" | "recover_restore" | "recover_preview" => return recover(method, p, progress, client),
        "report" => {
            return match p["run_id"].as_str() {
                Some(id) => to_json(autoheal_core::load_report(&reports, id).ok().filter(|r| r.visible_to(only)).ok_or_else(|| not_found(id))?),
                None => Ok(json!(autoheal_core::history(&reports, 50, |r| r.visible_to(only)))),
            };
        }
        "rollback" if only.is_some() => {
            let id = p["run_id"].as_str().unwrap_or("");
            if !autoheal_core::load_report(&reports, id).is_ok_and(|r| r.visible_to(only)) {
                return Err(not_found(id));
            }
        }
        _ => {}
    }
    let _one = RUN.lock().unwrap_or_else(|e| e.into_inner());
    // What a run does to the Wi-Fi is no drop the connection watch should count.
    let _quiet = autoheal_core::watch::pause();
    autoheal_core::CANCEL.store(false, Ordering::SeqCst);
    *autoheal_core::RUN_USER.lock().unwrap_or_else(|e| e.into_inner()) = client.map(|c| c.1.sid.clone());
    if method == "first_scan" {
        let cats = autoheal_core::quick::categories();
        autoheal_core::quick::prefetch(&cats);
        return first_scan(&autoheal_core::data_dir(), owner, &cats, |c| Some(autoheal_core::quick::quick_check(c)), || autoheal_core::health::flags(&autoheal_core::health::items()));
    }
    // `diagnose --category updates`: the assistant's read-only update check, no rules; starting them stays the assistant's.
    if p["category"] == "updates" {
        return if method == "diagnose" { Ok(OsMachine::new(None)?.call("check_updates", &json!({}))) } else { Err("Autoheal only checks for updates here. Install them in Ask Autoheal.".into()) };
    }
    // `diagnose --category uptodate` (issue #51): read-only, nothing to fix.
    if p["category"] == autoheal_agent::uptodate::CATEGORY {
        return if method == "diagnose" { Ok(OsMachine::new(None)?.call(autoheal_agent::uptodate::TOOL, &json!({}))) } else { Err("Autoheal only reads what is up to date here. It never installs drivers or firmware.".into()) };
    }
    if method == "phone_check" {
        return phone_check(&reports);
    }
    // The GUI can operate Settings for the agent's `ui` tool (it says so with `ui`): it answers on this connection.
    let gui = client.filter(|_| p["ui"] == true && cfg!(any(windows, target_os = "macos"))).and_then(|(pipe, _)| pipe.try_clone().ok());
    if method == "rollback" {
        // Settings the ui tool changed go back through the GUI first; the rules' rollback does the rest.
        *UI_CONN.lock().unwrap_or_else(|e| e.into_inner()) = gui;
        let run_id = p["run_id"].as_str().unwrap_or("");
        let waiting = ui_rollback(run_id, &autoheal_core::data_dir().join("journal"), ui_bridge());
        *UI_CONN.lock().unwrap_or_else(|e| e.into_inner()) = None;
        let mut r = rules::dispatch(method, p, progress)?;
        // The answer's language, as the GUI sends it: the undone answer comes back in it, not the app's (the Windows
        // re-run showed an English answer in Italian after Undo).
        if let Some(l) = p["language"].as_str().filter(|l| !l.is_empty()) {
            r["language"] = json!(l);
        }
        if let Some(n) = undo_auth(run_id, waiting) {
            autoheal_core::ask_with(ui::UI_OFFER, ui::UNDO_AUTH, &n["offer"]);
            (r["status"], r["summary"], r["needs_user"]) = (json!("needs_user"), json!(ui::UNDO_AUTH), n);
        }
        return Ok(r);
    }
    if method != "fix" {
        return rules::dispatch(method, p, progress);
    }
    let done = &AtomicBool::new(false);
    *UI_CONN.lock().unwrap_or_else(|e| e.into_inner()) = gui;
    std::thread::scope(|s| {
        if let Some((pipe, _)) = client {
            s.spawn(move || watch_client(pipe, done));
        }
        let r = fix(p, progress, client.map(|c| c.1));
        *UI_CONN.lock().unwrap_or_else(|e| e.into_inner()) = None;
        done.store(true, Ordering::SeqCst);
        if let Some(ev) = r.as_ref().ok().and_then(flag::on_result) {
            push(&ev);
        }
        r
    })
}

/// The GUI's phone view and Phone tile: the agent's phone check (`run_rules phone`: an iPhone, else an Android phone),
/// with `phone`: "none" (nothing plugged in), "seen" (there but not readable yet: not answering, not unlocked since a restart, not trusted, not allowed) or
/// "read". The view asks every few seconds while it waits, so a run that read no phone stays out of History.
fn phone_check(reports: &std::path::Path) -> Result<Value, String> {
    let since = autoheal_core::file_id(&autoheal_core::new_run_id())[..18].to_string(); // this second: 2026-12-15T120000Z
    let mut r = OsMachine::new(None)?.run_rules("phone", false);
    let phone = phone_state(&r);
    if phone != "read" {
        for p in std::fs::read_dir(reports).into_iter().flatten().flatten().map(|e| e.path()) {
            let new = p.file_stem().and_then(|s| s.to_str()).and_then(|s| s.get(..18)).is_some_and(|t| t >= since.as_str());
            if new && std::fs::read_to_string(&p).ok().and_then(|t| serde_json::from_str::<Report>(&t).ok()).is_some_and(|x| x.category == "phone") {
                let _ = std::fs::remove_file(&p);
            }
        }
    }
    r["phone"] = json!(phone);
    Ok(r)
}

fn phone_state(r: &Value) -> &'static str {
    let bad = r["findings"].as_array().into_iter().flatten().filter(|f| f["ok"] == false).filter_map(|f| f["id"].as_str());
    let mut ids = r["root_cause"].as_str().into_iter().chain(bad);
    match ids.find(|id| ["phone.none", "phone.not_found", "phone.not_allowed", "phone.no_answer", "phone.not_unlocked", "phone.not_trusted"].contains(id)) {
        Some("phone.none" | "phone.not_found") => "none",
        Some(_) => "seen",
        // No phone rules here (Linux), or the check broke: nothing read.
        None if r["status"] == "failed" && r["findings"].as_array().is_none_or(|f| f.is_empty()) => "none",
        None => "read",
    }
}

/// The phone to computer link's polling (service/link.rs): events to the GUIs, the app started when none listens.
#[cfg_attr(target_os = "linux", allow(dead_code))]
fn links() {
    let gui = || {
        let mut s = SUBS.lock().unwrap_or_else(|e| e.into_inner());
        s.retain(|s| connected(&s.0));
        !s.is_empty()
    };
    link::poll(|| Config::load().api_url, gui, push, link::launch);
}

/// `version` / `build`: the macOS app sets up the service again when it is older than the app or another build (DMG
/// installs, helper.rs; `build` is set by tools/build-macos.sh, null elsewhere).
fn status(owner: &str) -> Value {
    crate::telemetry::resume_delete();
    // `assistant`: why it can't run ("not_set_up" | "offline" | "unreachable" | "limit_reached" | "paused" | "update_required": the
    // GUI then shows only "Update required" | "invite_required" | "code_disabled": its invite code form), so the GUI says the
    // right thing; "ready" when it can. `limit`: the sentence for "limit_reached" (when the questions reset), "paused"
    // (when it is back) and "unreachable", shown in place of the offline text.
    let a = assistant().map(|_| ());
    let flagged = flag::flags().list_for(owner, &crate::prefs::load(&crate::prefs::dir(), owner));
    let limit = a.as_ref().err().filter(|e| matches!(e.0, "assistant.limit_reached" | "assistant.paused" | "assistant.unreachable")).map(|e| json!({"summary": e.2}));
    // `account`: the signed-in account (`{email, plan, used, limit, resets, upgrade_url?}`) as the proxy last said, else null.
    let account = ACCOUNT.lock().unwrap_or_else(|e| e.into_inner()).clone();
    json!({"online": a.is_ok(), "assistant": a.as_ref().err().map_or("ready", |e| e.0.trim_start_matches("assistant.")), "limit": limit, "account": account, "flagged": flagged, "categories": autoheal_core::quick::categories(),
        "version": env!("CARGO_PKG_VERSION"), "build": option_env!("AUTOHEAL_BUILD"), "test_build": cfg!(feature = "baked-key"), "watch": autoheal_core::watch::status()})
}

/// A request line has this long to arrive: a client that connects and stays silent must not hold a thread and a
/// pipe instance forever.
const READ_DEADLINE: Duration = Duration::from_secs(5);
/// Room for a chat message's photos (`photos::MAX` of `photos::MAX_CHARS`) and its words; caps memory a misbehaving
/// client can make us use.
const MAX_REQUEST: usize = autoheal_agent::photos::MAX * autoheal_agent::photos::MAX_CHARS + (1 << 16);
/// Concurrent connections (one thread each): GUI requests, up to MAX_SUBS event connections, the CLI. More wait.
const MAX_INSTANCES: usize = 64;

/// Sets CANCEL when the client hangs up. Only the client that owns the run is watched.
fn watch_client(pipe: &Conn, done: &AtomicBool) {
    hung_up(pipe, done, &autoheal_core::CANCEL);
}

/// Sets `flag` when the client hangs up before `done`.
fn hung_up(pipe: &Conn, done: &AtomicBool, flag: &AtomicBool) {
    while !done.load(Ordering::SeqCst) {
        if !connected(pipe) {
            flag.store(true, Ordering::SeqCst);
            return;
        }
        std::thread::sleep(Duration::from_millis(300));
    }
}

/// `recover_search {query, folder?}` → `{results, disk, drive, onedrive, …}`; `recover_points {folder?}` → `{points,
/// file_history}`; `recover_missing {folder?, source, when?}` → `{results, truncated}`; `recover_restore {id}` →
/// `{path, run_id}` (a folder: progress per file; the client hanging up stops it and removes the partial copy);
/// `recover_preview {id}` → `{kind: folder|image|text|pdf|none, ...}`, read-only.
/// Only through the pipe (socket): the caller's SID (uid) decides whose folders are searched and who owns the copy.
fn recover(method: &str, p: &Value, progress: Progress, client: Option<(&Conn, &Caller)>) -> Result<Value, String> {
    #[cfg(unix)]
    use autoheal_core::recover_unix as rec;
    #[cfg(windows)]
    use autoheal_core::win::recover as rec;
    let (pipe, who) = client.ok_or("Recovering a file works only through the Autoheal service.")?;
    let found = autoheal_core::recover::found;
    let folder = p["folder"].as_str();
    if method == "recover_points" {
        return rec::points(&who.sid, who.admin, folder);
    }
    let gone = "That file is no longer in the list. Search again.";
    let hit = || -> Result<autoheal_core::recover::Hit, String> {
        let id = p["id"].as_str().filter(|id| id.len() == 16 && id.chars().all(|c| c.is_ascii_hexdigit())).ok_or(gone)?;
        Ok(found().get(&who.sid, id, Instant::now()).ok_or(gone)?)
    };
    if method == "recover_preview" {
        return rec::preview(&who.sid, &hit()?);
    }
    // Everything else may take a while: stopped when the client hangs up (the GUI's Stop).
    let (stop, done) = (AtomicBool::new(false), AtomicBool::new(false));
    let watched = |f: &mut dyn FnMut(&AtomicBool) -> Result<Value, String>| {
        std::thread::scope(|s| {
            s.spawn(|| hung_up(pipe, &done, &stop));
            let r = f(&stop);
            done.store(true, Ordering::SeqCst);
            r
        })
    };
    match method {
        "recover_restore" => {
            let hit = hit()?;
            // Journaled and in history like a repair: one at a time with them.
            let _one = RUN.lock().unwrap_or_else(|e| e.into_inner());
            watched(&mut |stop| rec::restore(&who.sid, &hit, stop, &mut *progress).map(|(path, run_id)| json!({"path": path, "run_id": run_id})))
        }
        "recover_missing" => watched(&mut |stop| {
            let (hits, cut) = rec::missing(&who.sid, who.admin, folder, p["source"].as_str().unwrap_or(""), p["when"].as_str(), stop)?;
            Ok(json!({"results": found().put(&who.sid, "missing", hits, Instant::now()), "truncated": cut}))
        }),
        _ => watched(&mut |stop| {
            let (hits, mut v) = rec::search(&who.sid, who.admin, p["query"].as_str().unwrap_or(""), folder, stop)?;
            v["results"] = json!(found().put(&who.sid, "search", hits, Instant::now()));
            Ok(v)
        }),
    }
}

/// Ask Autoheal conversations by (caller SID, `conversation_id`): in memory only, bounded, forgotten when idle.
static CONVOS: LazyLock<Mutex<convo::Store>> = LazyLock::new(Default::default);

/// `{"conversation_id"}` → `{"forgotten": bool}`; only the caller's own conversation, and fine to repeat.
fn forget(p: &Value, owner: &str) -> Result<Value, String> {
    let id = p["conversation_id"].as_str().filter(|id| convo::valid_id(id)).ok_or("conversation_id is missing or not valid")?;
    Ok(json!({"forgotten": CONVOS.lock().unwrap_or_else(|e| e.into_inner()).forget(owner, id)}))
}

fn prefs(p: &Value, owner: &str) -> Result<Value, String> {
    let dir = crate::prefs::dir();
    let r = match p.get("set") {
        Some(set) => {
            let was = crate::prefs::load(&dir, owner).share_chats;
            let r = crate::prefs::update(&dir, owner, set)?;
            KICK.store(true, Ordering::SeqCst); // a changed preference shows (or clears) its flags now
            if was && !r.share_chats {
                crate::telemetry::forget(owner);
            }
            r
        }
        None => crate::prefs::load(&dir, owner),
    };
    Ok(r.to_json())
}

/// `dismiss` / `undismiss` `{"category", "root_cause"}`: hides one background flag from this user, or shows it again.
/// A possible problem (`maybe_deliberate`) is dismissed for good (their prefs, until they show it again in Settings):
/// they chose that state, and it may come and go (power saver on battery) without becoming a problem. A true problem,
/// and the watcher's `internet.down` (one key whatever the cause), is hidden only until it clears. Answers the prefs.
fn dismiss(p: &Value, owner: &str, again: bool, dir: &std::path::Path, flags: &mut flag::Flags) -> Result<Value, String> {
    let (c, r) = (p["category"].as_str().unwrap_or(""), p["root_cause"].as_str().unwrap_or(""));
    if !crate::prefs::valid_key(c, r) {
        return Err("Not a problem Autoheal knows.".into());
    }
    if again {
        flags.unhide(owner, c, r);
        crate::prefs::ensure_baseline(dir, owner, &flags.current(), crate::prefs::now())?;
        return crate::prefs::choose(dir, owner, c, r, None, None, crate::prefs::now()).map(|p| p.to_json());
    }
    let f = flags.get(c, r).ok_or("That problem isn't showing any more.")?;
    if f.maybe_deliberate && f.root_cause != internet_down().root_cause {
        crate::prefs::ensure_baseline(dir, owner, &flags.current(), crate::prefs::now())?;
        return crate::prefs::choose(dir, owner, c, r, Some(Decision::Keep), Some(f), crate::prefs::now()).map(|p| p.to_json());
    }
    flags.hide(owner, c, r);
    Ok(crate::prefs::load(dir, owner).to_json())
}

/// `choose` {category, root_cause, decision}: `keep` (on purpose: never flagged while it stays), `fixed` (flagged when
/// it comes back) or `reset` (asked again: flagged at the next check while it is there). A user without a baseline gets
/// one from the current state first (`prefs::ensure_baseline`). The organisation's states can't be chosen.
fn choose(p: &Value, owner: &str, dir: &std::path::Path, flags: &flag::Flags) -> Result<Value, String> {
    let (c, r) = (p["category"].as_str().unwrap_or(""), p["root_cause"].as_str().unwrap_or(""));
    let decision = match p["decision"].as_str() {
        Some("keep") => Some(Decision::Keep),
        Some("fixed") => Some(Decision::Fixed),
        Some("reset") => None,
        _ => return Err("decision must be keep, fixed or reset".into()),
    };
    let now = crate::prefs::now();
    crate::prefs::ensure_baseline(dir, owner, &flags.current(), now)?;
    crate::prefs::choose(dir, owner, c, r, decision, flags.get(c, r), now).map(|p| p.to_json())
}

/// Users with a GUI open and no baseline yet (an update from a version without one, or another user of a computer
/// whose first scan is done) get one from what this round found: what is there now counts as kept, so nobody gets a
/// flood of possible problems after updating. Not while the first scan is still due: it asks.
fn migrate_baselines(owners: &[String], data: &std::path::Path, flags: &flag::Flags) {
    let dir = data.join("prefs");
    for o in owners.iter().filter(|o| crate::prefs::load(&dir, o).baseline.is_none()) {
        if first_scan_due(data) {
            return;
        }
        let _ = crate::prefs::ensure_baseline(&dir, o, &flags.current(), crate::prefs::now());
    }
}

/// In the data folder once the first scan ran on this machine (it holds that run's id).
const FIRST_SCAN_DONE: &str = "first-scan.done";

/// The first scan is due once per machine: it never ran, and History is empty (an install that already has runs
/// isn't new, so an update never starts one).
fn first_scan_due(data: &std::path::Path) -> bool {
    !data.join(FIRST_SCAN_DONE).exists() && autoheal_core::history(&data.join("reports"), 1, |_| true).is_empty()
}

/// `first_scan` → its report, or `{"skipped": true}` when it isn't due. Read-only: `check` only looks (the background
/// quick checks: nothing is fixed, no AI is asked, hardware the computer may not have isn't a problem). What it finds
/// is flagged like a quick round's (a possible problem stays one: `evidence.maybe_deliberate`; the organisation's:
/// `evidence.policy`, its title as the line) and saved as one History entry, category `first_scan`; the GUI offers to
/// fix the real problems with the usual fix runs and asks "Is this on purpose?" about the possible ones. These and the
/// organisation's become `owner`'s baseline (kept until they answer: skipping keeps them, issue #53).
/// `sweep`: the health sweep's findings as flags, top first (`autoheal_core::health`).
fn first_scan(data: &std::path::Path, owner: &str, categories: &[&str], check: fn(&str) -> Option<Vec<Flag>>, sweep: fn() -> Vec<Flag>) -> Result<Value, String> {
    if !first_scan_due(data) {
        return Ok(json!({"skipped": true}));
    }
    let mut r = autoheal_core::failed_report("first_scan", "");
    // The health sweep (startup apps, disk, duplicate antivirus...) joins the quick checks: the first scan is the
    // proactive one. Its top `MAX` are flagged (each opens the sweep's own question), all are in the report.
    let health = (autoheal_core::health::CATEGORY.to_string(), sweep());
    let mut all = vec![];
    for (c, found) in flag::Rounds::default().run(categories, flag::CHECK_TIMEOUT, check).into_iter().chain([health]) {
        for f in &found {
            let mut ev = json!({"category": c, "maybe_deliberate": f.maybe_deliberate});
            if f.policy {
                ev["policy"] = json!(true);
            }
            // A possible problem or the organisation's is one short line in the GUI's question: its title.
            let line = if (f.maybe_deliberate || f.policy) && !f.title.is_empty() { &f.title } else { &f.summary };
            r.findings.push(Finding::bad(&f.root_cause, Layer::Local, line, ev));
        }
        all.extend(found.iter().cloned());
        let flagged = if c == autoheal_core::health::CATEGORY { found.into_iter().take(autoheal_core::health::MAX).collect() } else { found };
        for ev in flag::reconcile(&c, flagged) {
            push(&ev);
        }
    }
    let n = r.findings.len();
    (r.status, r.summary) = match n {
        0 => (Status::Healthy, "Autoheal checked your computer. Everything looks fine.".into()),
        1 => (Status::Failed, "Autoheal checked your computer and found 1 thing.".into()),
        _ => (Status::Failed, format!("Autoheal checked your computer and found {n} things.")),
    };
    autoheal_core::save_report(&data.join("reports"), &r)?;
    crate::prefs::record_scan(&data.join("prefs"), owner, &all, crate::prefs::now())?;
    std::fs::write(data.join(FIRST_SCAN_DONE), &r.run_id).map_err(|e| e.to_string())?;
    to_json(r)
}

/// `who`: the pipe caller (None: the local CLI). A `conversation_id` gives the run what that conversation already
/// found, and the run is added to it.
fn fix(p: &Value, progress: Progress, who: Option<&Caller>) -> Result<Value, String> {
    let owner = who.map_or("local", |c| c.sid.as_str());
    let only = who.filter(|c| !c.admin).map(|c| c.sid.as_str());
    let id = p["conversation_id"].as_str().filter(|id| convo::valid_id(id));
    let convos = || CONVOS.lock().unwrap_or_else(|e| e.into_inner());
    let earlier = id.and_then(|id| convos().get(owner, id, Instant::now()));
    let prior = still_broken_from(p, only)?;
    // The chat gets one short line; the explanation stays in `details` (report and History only).
    let r = fix_run(p, progress, earlier.clone(), prior.clone()).map(|mut v| {
        autoheal_core::fit_json(&mut v);
        answer_language(&mut v, p, earlier.as_ref());
        order_flag(&mut v, p, earlier.as_ref());
        v
    });
    if let Ok(v) = &r {
        settle(&autoheal_core::reports_dir(), p, v, only);
    }
    if let Some(id) = id {
        crate::telemetry::turn(owner, id, p, r.as_ref());
    }
    if let (Some(id), Ok(v)) = (id, &r) {
        let mut s = convos();
        // "Still not working" from a result screen: that result opens the conversation.
        if let Some(pr) = prior.filter(|pr| !earlier.as_ref().is_some_and(|c| c.has_run(pr["run_id"].as_str().unwrap_or(""))))
        {
            // "Let Autoheal do it": its words go with the offer's turn, the result came from the category's button.
            let said = p["text"].as_str().map(str::trim).filter(|t| !t.is_empty() && p["assist"] != true).map(String::from);
            let said = said.unwrap_or_else(|| format!("(The user pressed the {} button.)", pr["category"].as_str().unwrap_or("")));
            s.record(owner, id, Turn::new(&said, &pr), Instant::now());
        }
        let mut t = Turn::new(&convo::user_words(p), v);
        t.offer = kept_offer(v);
        s.record(owner, id, t, Instant::now());
    }
    r
}

/// The language the answer `v` goes out in (`language`, issue #29): the assistant's when it ran, else this turn's words,
/// else the conversation's (a Yes to its offer keeps it), else the app's (`agent::turn_language`).
fn answer_language(v: &mut Value, p: &Value, earlier: Option<&Convo>) {
    if v["language"].as_str().is_some_and(|l| !l.is_empty()) {
        return;
    }
    let typed = p["text"].as_str().map(str::trim).filter(|t| !t.is_empty() && p["answer"].as_object().is_none_or(|a| a.is_empty()));
    v["language"] = json!(agent::turn_language(typed, None, earlier, i18n::locale(p["locale"].as_str().unwrap_or(""))).0);
}

/// `order` on an answer to an order ("close Teams"), so the chat thanks rather than says "It works now"; missing: a
/// problem. By the user's words (`agent::is_order`): a button's answer carries the request's text, a typed yes to the
/// offer is about the turn that asked. Never on an answer about what an app is.
// shortcut: a typed yes to an offer that itself answered an offer reads "Yes, go ahead." there; upgrade if gates show it.
fn order_flag(v: &mut Value, p: &Value, earlier: Option<&Convo>) {
    let text = p["text"].as_str().unwrap_or("");
    let words = match convo::typed_yes(earlier, text) {
        Some(_) => earlier.and_then(|c| c.turns.last()).map_or("", |t| t.user.as_str()),
        None => text,
    };
    if v["category"] != agent::INFO && agent::is_order(words) {
        v["order"] = json!(true);
    }
}

/// The offer `v` asks, as `remember` kept it for the yes (with what the yes does, which the result doesn't carry).
fn kept_offer(v: &Value) -> Option<Value> {
    let (kind, prompt) = (v["needs_user"]["kind"].as_str()?, v["needs_user"]["prompt"].as_str()?);
    autoheal_core::peek_offer(kind).filter(|(q, _)| q == prompt).map(|(q, d)| json!({"kind": kind, "prompt": q, "offer": d}))
}

/// "Still not working" or "Let Autoheal do it" on an earlier result (`escalate` or `assist`, + `run_id`): that run's
/// saved report, when this caller may see it. The service's own copy, never one the client sends.
fn still_broken_from(p: &Value, only: Option<&str>) -> Result<Option<Value>, String> {
    let answering = p["answer"].as_object().is_some_and(|a| !a.is_empty());
    let Some(id) = p["run_id"].as_str().filter(|_| (p["escalate"] == true || p["assist"] == true) && !answering) else { return Ok(None) };
    let r = autoheal_core::load_report(&autoheal_core::reports_dir(), id).ok().filter(|r| r.visible_to(only)).ok_or_else(|| format!("No report found for run {id}."))?;
    to_json(r).map(Some)
}

fn fix_run(p: &Value, progress: Progress, earlier: Option<Convo>, prior: Option<Value>) -> Result<Value, String> {
    let category = p["category"].as_str().unwrap_or("internet");
    let text = p["text"].as_str().unwrap_or("").trim();
    // "Do it yourself" typed while Autoheal's offer waits, "now it works" while "does it work now?" does: the yes to
    // that question (`convo::typed_yes`), no model.
    let typed = p["answer"].as_object().is_none_or(|a| a.is_empty()).then(|| convo::typed_yes(earlier.as_ref(), text)).flatten();
    let answer = |kind: &str| p["answer"][kind].as_str().or(typed.filter(|k| *k == kind).map(|_| "yes"));
    // The health sweep's question ("… Do both?"), asked from any button, the chat or the first scan: the yes goes to the sweep,
    // which runs only what that question named (bound to it in core); no model runs.
    if p["answer"][autoheal_core::health::KIND].is_string() {
        let mut q = p.clone();
        q["category"] = json!(autoheal_core::health::CATEGORY);
        return rules::dispatch("fix", &q, progress);
    }
    // The answer to the assistant's offer to allow a call site: a yes does what was kept with that question, nothing
    // the client sends; no model and no rules run.
    if let Some(a) = answer(agent::ALLOW_OFFER) {
        let offer = autoheal_core::take_offer(agent::ALLOW_OFFER).map(|(_, d)| d).filter(|_| autoheal_core::is_yes(a));
        let mut m = OsMachine::new(None)?;
        m.progress = Some(progress);
        let o = agent::answer_offer(&mut m, offer.as_ref(), category);
        let rep = m.result(&o);
        crate::telemetry::stash(&o.trace, Value::Null, 0.0);
        remember(&o);
        let _ = autoheal_core::save_report(&autoheal_core::reports_dir(), &rep);
        return to_json(rep).map(|v| applied(v, &o));
    }
    // The answer to the assistant's offer of a typed repair: a yes runs what was kept with that question (tool and
    // validated arguments), never what the client sends; no model and no rules run.
    if let Some(a) = answer(agent::ACTION_OFFER) {
        let offer = autoheal_core::take_offer(agent::ACTION_OFFER).map(|(_, d)| d).filter(|_| autoheal_core::is_yes(a));
        let mut m = OsMachine::new(None)?;
        m.progress = Some(progress);
        m.ui = ui_bridge().filter(|_| offer.as_ref().is_some_and(reads_popups));
        let o = agent::answer_action(&mut m, offer.as_ref(), category);
        let rep = m.result(&o);
        crate::telemetry::stash(&o.trace, Value::Null, 0.0);
        remember(&o);
        let _ = autoheal_core::save_report(&autoheal_core::reports_dir(), &rep);
        return to_json(rep).map(|v| applied(v, &o));
    }
    // The pick for an app's "Save changes?" (issue #40): that button pressed by the repair kept with the question,
    // never what the client sends; Cancel presses nothing.
    if let Some(a) = p["answer"][agent::SAVE_CHOICE].as_str() {
        let kept = autoheal_core::take_offer(agent::SAVE_CHOICE).map(|(_, d)| d);
        let mut m = OsMachine::new(None)?;
        m.progress = Some(progress);
        m.ui = ui_bridge();
        let o = agent::answer_save(&mut m, kept.as_ref(), a, category);
        let rep = m.result(&o);
        crate::telemetry::stash(&o.trace, Value::Null, 0.0);
        remember(&o);
        let _ = autoheal_core::save_report(&autoheal_core::reports_dir(), &rep);
        return to_json(rep).map(|v| applied(v, &o));
    }
    // Ask Autoheal's file recovery: the name it asked for is searched for, the find picked from several is restored
    // (`recover`), no model. Words that are neither (a new problem typed into the box) go on as a typed message.
    let named = p["answer"][recover::NAME].as_str().map(str::trim).filter(|a| !a.is_empty());
    let picked = p["answer"][recover::CHOICE].as_str().map(str::trim).filter(|a| !a.is_empty());
    if let Some(a) = named.or(picked) {
        let kept = picked.and_then(|_| autoheal_core::take_offer(recover::CHOICE)).map(|(_, d)| d);
        let mut m = OsMachine::new(None)?;
        m.progress = Some(progress);
        let o = match (named, picked) {
            (Some(q), _) if recover::looks_like_name(q) => {
                let mut o = agent::Outcome::default();
                let t = recover::search(&mut m, q, &mut o);
                o.trace.push(t);
                Some(o)
            }
            (_, Some(a)) => recover::choice(&mut m, kept.as_ref(), a),
            _ => None,
        };
        let Some(o) = o else {
            drop(m);
            return match assistant() {
                Ok(provider) => run_agent(provider.as_ref(), p, None, a, None, None, earlier, false, progress, None),
                Err((id, finding, summary, steps)) => to_json(failure(category, &summary, id, finding, steps)),
            };
        };
        let rep = m.result(&o);
        crate::telemetry::stash(&o.trace, Value::Null, 0.0);
        remember(&o);
        let _ = autoheal_core::save_report(&autoheal_core::reports_dir(), &rep);
        return to_json(rep).map(|v| applied(v, &o));
    }
    // The card of big files (`space`): the pick runs on the files kept with the card, never paths the client sends
    // (a "Copy first" folder is the user's pick, written as them). Words that are none of its answers go on as a
    // typed message, and the card stays answerable.
    if let Some(a) = p["answer"][space::CHOICE].as_str() {
        let kept = autoheal_core::peek_offer(space::CHOICE).map(|(_, d)| d);
        let mut m = OsMachine::new(None)?;
        m.progress = Some(progress);
        let Some(o) = space::answer(&mut m, kept.as_ref(), a) else {
            drop(m);
            return match assistant() {
                Ok(provider) => run_agent(provider.as_ref(), p, None, a, None, None, earlier, false, progress, None),
                Err((id, finding, summary, steps)) => to_json(failure(category, &summary, id, finding, steps)),
            };
        };
        let _ = autoheal_core::take_offer(space::CHOICE);
        let rep = m.result(&o);
        crate::telemetry::stash(&o.trace, Value::Null, 0.0);
        remember(&o);
        let _ = autoheal_core::save_report(&autoheal_core::reports_dir(), &rep);
        return to_json(rep).map(|v| applied(v, &o));
    }
    // "Does Firefox open now?" after a repair its check couldn't confirm: a no offers the repair kept for what ran next.
    if let Some(a) = answer(agent::WORKS_OFFER) {
        let kept = autoheal_core::take_offer(agent::WORKS_OFFER).map(|(_, d)| d);
        let mut m = OsMachine::new(None)?;
        m.progress = Some(progress);
        // Its next step may offer to switch the app on for the user (app_media_access): only in the ui A/B group.
        m.ui = ui_bridge().filter(|_| UI_AB.load(Ordering::SeqCst));
        let o = agent::answer_works(&mut m, kept.as_ref(), autoheal_core::is_yes(a), category);
        let rep = m.result(&o);
        crate::telemetry::stash(&o.trace, Value::Null, 0.0);
        remember(&o);
        let _ = autoheal_core::save_report(&autoheal_core::reports_dir(), &rep);
        return to_json(rep).map(|v| applied(v, &o));
    }
    // The answer to the assistant's printer question: what was kept with that question, never what the client sends.
    if let Some((kind, a)) = [agent::PRINTER_OFFER, agent::PRINTER_CHOICE].into_iter().find_map(|k| p["answer"][k].as_str().map(|a| (k, a))) {
        let kept = autoheal_core::take_offer(kind).map(|(_, d)| d);
        let mut m = OsMachine::new(None)?;
        m.progress = Some(progress);
        let o = agent::answer_printer_mode(&mut m, agent::printer_pick(kind, kept.as_ref(), a).as_ref());
        let rep = m.result(&o);
        crate::telemetry::stash(&o.trace, Value::Null, 0.0);
        remember(&o);
        let _ = autoheal_core::save_report(&autoheal_core::reports_dir(), &rep);
        return to_json(rep);
    }
    // The answer to "May Autoheal take control for a moment…?": the assistant goes on with the same task, a yes letting
    // it operate the app kept with that question (a no: it gives the steps). Only a question this user was asked.
    if let Some(a) = answer(ui::UI_OFFER) {
        let kept = autoheal_core::take_offer(ui::UI_OFFER).map(|(_, d)| d);
        let yes = kept.is_some() && autoheal_core::is_yes(a);
        // "Bluetooth is switched off. Switch it on?": the GUI switches it on in System Settings, no model.
        if kept.as_ref().is_some_and(|k| k["bluetooth"].is_string()) {
            let mut m = OsMachine::new(None)?;
            m.progress = Some(progress);
            m.ui = ui_bridge();
            let o = ui::bluetooth_answer(&mut m, yes, kept.as_ref().expect("checked"));
            let rep = m.result(&o);
            crate::telemetry::stash(&o.trace, Value::Null, 0.0);
            remember(&o);
            let _ = autoheal_core::save_report(&autoheal_core::reports_dir(), &rep);
            return to_json(rep).map(|v| applied(v, &o));
        }
        // "Approve it there, then may Autoheal check it?" (macOS's Touch ID or password prompt after a change or an
        // Undo): the GUI reads the setting back, no model.
        if let Some(k) = kept.as_ref().filter(|k| k["auth"] == true) {
            let mut m = OsMachine::new(None)?;
            m.progress = Some(progress);
            m.ui = ui_bridge();
            let mut o = agent::Outcome { category: category.into(), ..agent::Outcome::default() };
            let mut trace = vec![];
            ui::auth_answer(&mut ui::Session::after(Some(yes), Some(k)), &mut m, yes, k, &mut o, &mut trace);
            o.trace = trace;
            let rep = m.result(&o);
            crate::telemetry::stash(&o.trace, Value::Null, 0.0);
            remember(&o);
            let _ = autoheal_core::save_report(&autoheal_core::reports_dir(), &rep);
            return to_json(rep).map(|v| applied(v, &o));
        }
        // "Turn on Signal for you?" (app_media_access's next step): the GUI does that one switch, no model.
        if let Some(g) = kept.as_ref().map(|k| k["grant"].clone()).filter(Value::is_object) {
            let mut m = OsMachine::new(None)?;
            m.progress = Some(progress);
            m.ui = ui_bridge();
            let o = autoheal_agent::media::grant_answer(&mut m, yes, &g, category);
            let rep = m.result(&o);
            crate::telemetry::stash(&o.trace, Value::Null, 0.0);
            remember(&o);
            let _ = autoheal_core::save_report(&autoheal_core::reports_dir(), &rep);
            return to_json(rep);
        }
        let cat = Some(category).filter(|c| agent::CATEGORIES.contains(c));
        let words = if text.is_empty() { "Change the setting Autoheal offered to change." } else { text };
        return match assistant() {
            Ok(provider) => run_agent(provider.as_ref(), p, cat, words, None, None, earlier, false, progress, Some((yes, kept.unwrap_or_default()))),
            Err((id, finding, summary, steps)) => to_json(failure(category, &summary, id, finding, steps)),
        };
    }
    let data_loss = p["answer"]["confirm_data_loss"].as_str();
    // A yes approves only the sentence this user was asked (the agent must ask exactly that again); used up either way.
    let asked = data_loss.and_then(|_| autoheal_core::take_question("confirm_data_loss"));
    if data_loss.is_some_and(|a| !autoheal_core::is_yes(a)) {
        let mut r = failure(category, "Autoheal left your files as they are, as you asked. Nothing else was changed.", "agent.declined", "The repair needed to delete some data, and you chose to keep it.", &[]);
        r.actions.push(Action { fix: "confirm_data_loss".into(), status: ActionStatus::Skipped, journal_id: None, summary: "Left your files as they are.".into() });
        return to_json(r);
    }
    let confirmed = asked;
    // "Let Autoheal do it" on a check's result: Autoheal's own offer for what it found (`agent::assist`), by rule, no
    // model. Ask Autoheal must be able to run (invite code, questions left), as the GUI's button promised.
    if let Some(pr) = prior.as_ref().filter(|_| p["assist"] == true) {
        let provider = match assistant() {
            Ok(x) => x,
            Err((id, finding, summary, steps)) => return to_json(failure(category, &summary, id, finding, steps)),
        };
        let mut m = OsMachine::new(None)?;
        m.progress = Some(progress);
        m.ui = ui_bridge().filter(|_| provider.ui_tool() || provider.ui_fixed());
        if let Some(o) = agent::assist(&mut m, pr) {
            UI_AB.store(true, Ordering::SeqCst);
            let rep = m.result(&o);
            crate::telemetry::stash(&o.trace, Value::Null, 0.0);
            remember(&o);
            let _ = autoheal_core::save_report(&autoheal_core::reports_dir(), &rep);
            return to_json(rep);
        }
    }
    // The fix model inherits everything that run checked and changed; the rules don't run again.
    if let Some(prior) = prior {
        let cat = prior["category"].as_str().filter(|c| agent::CATEGORIES.contains(c)).map(String::from);
        let words = agent::still_words(text);
        return match assistant() {
            Ok(provider) => run_agent(provider.as_ref(), p, cat.as_deref(), &words, Some(prior), confirmed, earlier, true, progress, None),
            Err((id, finding, summary, _)) => to_json(failure(
                cat.as_deref().unwrap_or(category),
                if matches!(id, "assistant.limit_reached" | "assistant.paused" | "assistant.unreachable" | "assistant.update_required" | "assistant.invite_required" | "assistant.code_disabled") { &summary } else { "To look further, Autoheal's assistant needs the internet, and it isn't available right now. Nothing was changed." },
                id,
                finding,
                &["Restarting the computer fixes many problems.", "Save a report and show it to someone who can help."],
            )),
        };
    }
    if category == "freeform" {
        if text.is_empty() {
            return to_json(failure(category, "Please describe the problem in a few words.", "freeform.empty", "No problem was described.", &[]));
        }
        return match assistant() {
            Ok(provider) => run_agent(provider.as_ref(), p, None, text, None, confirmed.clone(), earlier, false, progress, None),
            Err((id, finding, summary, steps)) => to_json(failure(category, &summary, id, finding, steps)),
        };
    }
    let r = rules::dispatch("fix", p, progress)?;
    let rules_run = r["run_id"].as_str().unwrap_or("").to_string();
    if autoheal_core::cancelled() {
        return undo(r);
    }
    if !escalate(category, &r, p) {
        return Ok(assistable(r));
    }
    let Ok(provider) = assistant() else { return Ok(r) };
    let text = if text.is_empty() { "Autoheal's automatic repair did not solve the problem." } else { text };
    let v = run_agent(provider.as_ref(), p, Some(category), text, Some(r), confirmed, earlier, p["escalate"] == true, progress, None);
    if autoheal_core::cancelled() {
        if let Ok(rep) = os::rollback(&rules_run) {
            stopped(rep); // the agent already undid its own changes
        }
    }
    v
}

/// An answer (`answer` + the asking run's `run_id`): that run's saved report takes the answer run's status and line, so
/// History shows how the question ended instead of "Waiting for you" under the question (Windows lab 0.8.5: "May
/// Autoheal take control for a moment?" stayed as a finished run's line). Only a question this caller may see, once.
fn settle(dir: &std::path::Path, p: &Value, answered: &Value, only: Option<&str>) {
    let answering = p["answer"].as_object().is_some_and(|a| !a.is_empty());
    let Some(id) = p["run_id"].as_str().filter(|id| answering && answered["run_id"] != *id) else { return };
    let Ok(mut asked) = autoheal_core::load_report(dir, id) else { return };
    let Ok(status) = serde_json::from_value::<Status>(answered["status"].clone()) else { return };
    if asked.visible_to(only) && asked.status == Status::NeedsUser {
        (asked.status, asked.needs_user) = (status, None);
        if let Some(line) = answered["summary"].as_str().filter(|l| !l.trim().is_empty()) {
            asked.summary = line.into();
        }
        let _ = autoheal_core::save_report(dir, &asked);
    }
}

/// Rolls back a stopped rules run and returns its updated report.
fn undo(r: Value) -> Result<Value, String> {
    match os::rollback(r["run_id"].as_str().unwrap_or("")) {
        Ok(rep) => to_json(stopped(rep)),
        Err(_) => to_json(stopped(serde_json::from_value(r).map_err(|e| e.to_string())?)), // no journal: nothing was changed
    }
}

/// History must not say "fixed" for a run the user stopped and that was put back.
fn stopped(mut rep: Report) -> Report {
    rep.status = Status::Failed;
    rep.stopped = true;
    rep.summary = "You stopped the repair. Autoheal put back everything it had changed.".into();
    rep.needs_user = None;
    let _ = autoheal_core::save_report(&autoheal_core::reports_dir(), &rep);
    rep
}

/// A check's result Ask Autoheal can act on itself here (`agent::can_assist`): `assist` tells the GUI to show "Let
/// Autoheal do it". The ui group as the proxy last said (`UI_GROUP`), and this run's GUI can operate apps.
fn assistable(mut r: Value) -> Value {
    const HOST: agent::Os = if cfg!(target_os = "macos") { agent::Os::MacOs } else if cfg!(windows) { agent::Os::Windows } else { agent::Os::Linux };
    let ui = UI_GROUP.load(Ordering::SeqCst) && UI_CONN.lock().unwrap_or_else(|e| e.into_inner()).is_some();
    if agent::can_assist(HOST, ui, &r) {
        r["assist"] = json!(true);
    }
    r
}

/// Rules gave up, or the user says it is still broken (`params.escalate`). Not while the user is answering a
/// question (a "no" means leave it).
fn escalate(category: &str, r: &Value, p: &Value) -> bool {
    // The Wi-Fi speed request is no answer: a failed run still goes to the assistant.
    let answering = p["answer"].as_object().is_some_and(|a| a.keys().any(|k| k != autoheal_core::speed::ASK));
    agent::CATEGORIES.contains(&category) && !answering && (r["status"] == "failed" || (p["escalate"] == true && r["status"] != "needs_user"))
}

fn to_json(r: Report) -> Result<Value, String> {
    serde_json::to_value(r).map_err(|e| e.to_string())
}

/// A failed result that says why in plain words: one finding, and steps when the user can do something.
fn failure(category: &str, summary: &str, id: &str, finding: &str, steps: &[&str]) -> Report {
    let mut r = autoheal_core::failed_report(category, summary);
    r.findings.push(Finding::bad(id, Layer::Local, finding, json!({})));
    r.steps_for_user = steps.iter().map(|s| s.to_string()).collect();
    r
}

type Unavailable = (&'static str, &'static str, String, &'static [&'static str]);

/// The assistant needs the internet and either a local OpenRouter key (development, self-hosting:
/// `<data_dir>/openrouter.env`; Linux: /var/lib/autoheal/openrouter.env, root-only) or Autoheal's hosted proxy with
/// questions left this month. Called once per user question: one `Hosted` is one question on the proxy.
/// Err is (finding id, finding, summary, steps) for the user.
fn assistant() -> Result<Box<dyn Provider>, Unavailable> {
    const STEPS: &[&str] = if cfg!(windows) {
        &["Use one of the buttons instead: Internet, Sound, Printer or Slow computer.", "Restarting the computer fixes many problems."]
    } else {
        &["Use one of the buttons instead, such as Internet.", "Restarting the computer fixes many problems."]
    };
    if !online() {
        return Err((
            "assistant.offline",
            "This computer is not connected to the internet, and the assistant needs it.",
            "Autoheal's assistant needs the internet, and this computer is offline.".into(),
            &["Press the Internet button so Autoheal can fix the connection first."],
        ));
    }
    if let Ok(p) = OpenRouter::from_env() {
        *ACCOUNT.lock().unwrap_or_else(|e| e.into_inner()) = Value::Null;
        UI_GROUP.store(p.ui_tool() || p.ui_fixed(), Ordering::SeqCst);
        return Ok(Box::new(p));
    }
    // Tests never register a device with the real proxy.
    let url = if cfg!(test) { "http://127.0.0.1:9".into() } else { Config::load().api_url };
    let h = Hosted::connect(&url).map_err(|_| -> Unavailable {
        ("assistant.unreachable", "Autoheal's assistant could not be reached.", "Ask Autoheal can't be reached right now. The checks and fixes in the list still work.".into(), STEPS)
    })?;
    UI_GROUP.store(h.ui_tool() || h.ui_fixed(), Ordering::SeqCst);
    *ACCOUNT.lock().unwrap_or_else(|e| e.into_inner()) = h.account();
    if h.update_required() {
        return Err(("assistant.update_required", "This version of Autoheal is too old for its assistant.", "Autoheal needs an update. Download the new version from autoheal.app.".into(), STEPS));
    }
    // Signing in is the way on for all three (the invite code is asked during sign-up in the browser).
    match h.invite_blocked() {
        Some(autoheal_agent::provider::SIGN_IN_REQUIRED) => return Err(("assistant.sign_in_required", "Autoheal's assistant needs you to sign in.", "Sign in in Ask Autoheal.".into(), STEPS)),
        Some(autoheal_agent::provider::INVITE_REQUIRED) => return Err(("assistant.invite_required", "Autoheal's assistant needs you to sign in.", "Sign in in Ask Autoheal.".into(), STEPS)),
        Some(_) => return Err(("assistant.code_disabled", "This invite code no longer works.", "Sign in with another account in Ask Autoheal.".into(), STEPS)),
        None => {}
    }
    if let Some((limit, resets)) = h.limit_reached() {
        return Err(("assistant.limit_reached", "All of this month's questions to Autoheal's assistant are used.", agent::limit_message(limit, &resets), STEPS));
    }
    // Paused for everyone (the daily cap, a refused key or credits): said before anyone asks, not after a failed question.
    if let Some(code) = h.paused() {
        return Err(("assistant.paused", "Ask Autoheal is paused for everyone right now.", agent::paused_message(code).unwrap_or_default(), STEPS));
    }
    Ok(Box::new(h))
}

/// The signed-in account as the proxy last said (`status`), Null when signed out or on a local key.
static ACCOUNT: Mutex<Value> = Mutex::new(Value::Null);

/// The account commands (`provider::account_call`); a sign-out or deleted account also drops the account `status` shows.
fn account(method: &str, p: &Value) -> Value {
    let url = if cfg!(test) { "http://127.0.0.1:9".into() } else { Config::load().api_url };
    let v = autoheal_agent::provider::account_call(&url, method, p);
    if matches!(method, "sign_out" | "delete_account") && v["ok"] == true {
        *ACCOUNT.lock().unwrap_or_else(|e| e.into_inner()) = Value::Null;
    }
    v
}

/// `earlier`: the conversation so far; `still_broken`: the user says `rules` did not solve it.
#[allow(clippy::too_many_arguments)]
/// `ui`: the user's answer to the `ui` question this run continues from, with the app and page kept with it.
fn run_agent(provider: &dyn Provider, p: &Value, category: Option<&str>, text: &str, rules: Option<Value>, confirmed: Option<String>, earlier: Option<Convo>, still_broken: bool, progress: Progress, ui: Option<(bool, Value)>) -> Result<Value, String> {
    let mut cfg = Config::load();
    cfg.iface = p["iface"].as_str().map(String::from);
    cfg.confirmed = confirmed;
    cfg.earlier = earlier;
    cfg.still_broken = still_broken;
    cfg.locale = i18n::locale(p["locale"].as_str().unwrap_or(""));
    cfg.images = autoheal_agent::photos::from_request(p)?;
    let bridge = ui_bridge();
    // A/B: the tool only for devices the proxy puts in the ui group, and only with a GUI that can operate apps.
    cfg.ui_tool = provider.ui_tool() && bridge.is_some();
    // "fixed": the bridge only for Autoheal's own offers and their yes (`Config::ui_fixed`), never the model's own ui.
    cfg.ui_fixed = provider.ui_fixed() && bridge.is_some();
    if let Some((yes, offer)) = ui {
        cfg.ui_granted = Some(yes);
        cfg.ui_offer = Some(offer).filter(|o| o.is_object());
    }
    progress("Asking Autoheal's assistant to look deeper", None);
    let mut m = OsMachine::new(cfg.iface.clone())?;
    if let Some(r) = &rules {
        m.findings = serde_json::from_value(r["findings"].clone()).unwrap_or_default();
    }
    m.progress = Some(progress);
    m.ui = bridge.filter(|_| cfg.ui_offers());
    UI_AB.store(cfg.ui_offers(), Ordering::SeqCst);
    let o = agent::run_from(provider, &mut m, &cfg, text, category, rules);
    let models = json!({"intake": cfg.intake_model, "fix": cfg.fix_model, "non_english_fix": cfg.non_english_fix_model, "judge": cfg.judge_model, "ui_tool": cfg.ui_tool, "ui_fixed": cfg.ui_fixed});
    crate::telemetry::stash(&o.trace, models, o.cost);
    let cancelled = autoheal_core::cancelled();
    if cancelled {
        m.rollback(); // the intake's rules changes too, not only the fix model's
    }
    let mut rep = m.result(&o);
    if cancelled {
        rep = stopped(rep);
    }
    // Why it stopped is kept in the saved report: it is the only record of a run that ended without the model's answer.
    if rep.status == Status::Failed && rep.findings.is_empty() && o.stopped.is_some() {
        rep.findings.push(Finding::bad("assistant.stopped", Layer::Local, "Autoheal's assistant could not finish looking into this.", json!({"why": o.stopped})));
    }
    if let Some(u) = &o.ui {
        ui_report(&mut rep, u);
    }
    if rep.needs_user.is_some() {
        remember(&o);
    }
    let _ = autoheal_core::save_report(&autoheal_core::reports_dir(), &rep);
    let mut v = applied(to_json(rep)?, &o);
    v["language"] = json!(o.language);
    if o.photo {
        v["photo"] = json!(true);
    }
    // `ui_tool` and `ui` go to Ask Autoheal telemetry with the answer, so fixed rates compare by A/B group.
    v["agent"] = json!({"escalated": o.escalated, "steps": o.steps, "cost": o.cost, "secs": o.secs, "stopped": o.stopped, "ui_tool": cfg.ui_tool, "ui_fixed": cfg.ui_fixed, "ui": o.ui});
    Ok(v)
}

/// The run operated an app: the report says so (every step in the finding's evidence, never screen text). Each change
/// is already among its actions, journaled when it can be undone (`ui::record`).
fn ui_report(rep: &mut Report, u: &Value) {
    if u["steps"].as_u64().unwrap_or(0) > 0 {
        rep.findings.push(Finding::ok("ui.used", Layer::Local, "Autoheal operated Settings for you.", u.clone()));
    }
}

/// Undoes the run's `ui` changes, newest first, through the GUI (`bridge`), each checked by the GUI reading the
/// setting again; one that went back is marked rolled back, so the rules' rollback leaves it and the report shows it
/// undone. Without the GUI they stay, and that rollback says some changes could not be undone. Returned: how to read
/// back each one macOS waits to put back until the user approves its Touch ID or password prompt (`UNDO_AUTH`).
fn ui_rollback(run_id: &str, dir: &std::path::Path, bridge: Option<ui::Bridge<'_>>) -> Vec<Value> {
    let Some(mut bridge) = bridge else { return vec![] };
    let Ok(mut j) = autoheal_core::journal::Journal::load(dir.to_path_buf(), run_id) else { return vec![] };
    let mut waiting = vec![];
    for e in j.undoable() {
        let autoheal_core::journal::Undo::Ui { restore } = &e.undo else { continue };
        match bridge(&json!({"op": "undo", "restore": restore})) {
            Ok(r) if r["ok"] == true => j.mark(&e.journal_id, autoheal_core::journal::EntryStatus::RolledBack),
            Ok(r) if r["error"] == "needs_auth" && r["check"].is_object() => waiting.push(r["check"].clone()),
            _ => {}
        }
    }
    waiting
}

/// The question an Undo ends with when macOS waits for the user's approval to put a change back (`ui_rollback`):
/// the prompt is theirs, its yes reads the setting back (`ui::auth_answer`), and Autoheal stays behind it.
fn undo_auth(run_id: &str, waiting: Vec<Value>) -> Option<Value> {
    (!waiting.is_empty()).then(|| json!({"kind": ui::UI_OFFER, "prompt": ui::UNDO_AUTH, "offer": {"auth": true, "undo": true, "run": run_id, "check": waiting, "steps": 0, "secs": 0}}))
}

/// The GUI that asked for this run, when it can operate apps (`params.ui`): the agent's `ui` requests go to it on the
/// run's own connection as `{"ui": …}` lines, and it answers each with one `{"ui_result": …}` line.
static UI_CONN: Mutex<Option<Conn>> = Mutex::new(None);
/// This device's ui A/B group (or "fixed") as the last assistant run found it: an answer later in the conversation runs
/// no model.
static UI_AB: AtomicBool = AtomicBool::new(false);
/// This device's ui A/B group (or "fixed") as the proxy (or a local key's `AUTOHEAL_UI_TOOL`) last said, also while an
/// invite code is missing: `status` asks for it every minute (`assistant`).
static UI_GROUP: AtomicBool = AtomicBool::new(false);
/// Opening a page waits for its window (seconds); an answer later than this means the window is gone.
const UI_WAIT: Duration = Duration::from_secs(60);

fn ui_bridge() -> Option<ui::Bridge<'static>> {
    let conn = UI_CONN.lock().unwrap_or_else(|e| e.into_inner()).as_ref()?.try_clone().ok()?;
    Some(Box::new(move |req: &Value| {
        if !send(&conn, &json!({"ui": req})) {
            return Err("Autoheal's window is gone".into());
        }
        let line = read_request(&conn, UI_WAIT).ok_or("Autoheal's window did not answer")?;
        let v: Value = serde_json::from_str(&line).map_err(|e| e.to_string())?;
        v.get("ui_result").cloned().ok_or_else(|| "Autoheal's window sent no result".to_string())
    }))
}

/// What the run did with the user's yes, for the conversation (`convo::Turn::applied`: never offered again), and the
/// finds a file recovery question shows (`recover`) or the files the space card lists (`space`; the saved report keeps
/// only the question).
fn applied(mut v: Value, o: &agent::Outcome) -> Value {
    if !o.applied.is_empty() {
        v["applied"] = json!(o.applied);
    }
    if let Some(n) = o.needs_user.as_ref().filter(|_| v["needs_user"].is_object()) {
        for k in ["finds", "more"].iter().chain(space::SHOWN) {
            if !n[*k].is_null() {
                v["needs_user"][*k] = n[*k].clone();
            }
        }
    }
    v
}

/// A repair that quits an app on its way (`close_app`, `app_media_access`'s restart): it reads and answers that app's
/// popups through the GUI (issue #40), so a "Save changes?" is never force quit away.
fn reads_popups(offer: &Value) -> bool {
    offer["tool"] == "close_app" || (offer["tool"] == "app_media_access" && offer["args"]["step"].is_null())
}

/// The assistant's own yes/no questions, kept so that a yes approves only them (with what the yes does).
fn remember(o: &agent::Outcome) {
    let Some(n) = &o.needs_user else { return };
    let (kind, prompt) = (n["kind"].as_str().unwrap_or(""), n["prompt"].as_str().unwrap_or(""));
    match kind {
        "confirm_data_loss" => autoheal_core::ask(kind, prompt),
        agent::ALLOW_OFFER | agent::SAVE_CHOICE | agent::PRINTER_OFFER | agent::PRINTER_CHOICE | agent::ACTION_OFFER | agent::WORKS_OFFER | ui::UI_OFFER | recover::CHOICE | space::CHOICE => autoheal_core::ask_with(kind, prompt, &n["offer"]),
        _ => {}
    }
}

fn send(mut w: &Conn, v: &Value) -> bool {
    w.write_all(format!("{v}\n").as_bytes()).is_ok()
}

/// CLI side of the pipe (Linux: the socket).
pub fn request(method: &str, params: &Value, progress: Progress) -> Result<Value, String> {
    let pipe = transport::connect()?;
    if !send(&pipe, &json!({"id": 1, "method": method, "params": params})) {
        return Err("Could not talk to the Autoheal service.".into());
    }
    for line in BufReader::new(&pipe).lines() {
        let msg: Value = serde_json::from_str(&line.map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        if let Some(p) = msg.get("progress") {
            progress(p["step"].as_str().unwrap_or(""), p["pct"].as_u64().map(|n| n as u8));
        } else if let Some(r) = msg.get("result") {
            return Ok(r.clone());
        } else if let Some(e) = msg.get("error") {
            return Err(e.as_str().map_or_else(|| e.to_string(), String::from));
        }
    }
    Err("The Autoheal service closed the connection.".into())
}

fn client(pipe: Conn) {
    let Some(line) = read_request(&pipe, READ_DEADLINE) else { return };
    let req: Value = match serde_json::from_str(&line) {
        Ok(v) => v,
        Err(e) => {
            send(&pipe, &json!({"id": null, "error": format!("bad request: {e}")}));
            return;
        }
    };
    let id = req["id"].clone();
    let method = req["method"].as_str().unwrap_or("");
    // Everything the service makes is English; it goes out in the asker's language (DESIGN.md "IPC details").
    let loc = i18n::locale(req["params"]["locale"].as_str().unwrap_or(""));
    if method == "subscribe" {
        // Events are pushed by `watch`. Never read here: a blocking read on this synchronous handle would
        // stall the watcher's writes to it. A client that left is dropped on the next failed write.
        // Each kept handle holds one of the pipe's 255 instances: drop closed ones and cap the rest, or a loop of
        // subscribe-and-disconnect locks every client out until the next auto_fixed event.
        // Whose GUI it is: their preferences decide what the background checks may flag.
        let owner = caller(&pipe).map(|c| c.sid).unwrap_or_default();
        let mut subs = SUBS.lock().unwrap_or_else(|e| e.into_inner());
        subs.retain(|s| connected(&s.0));
        if subs.len() >= MAX_SUBS {
            subs.remove(0);
        }
        subs.push((pipe, owner, loc));
        KICK.store(true, Ordering::SeqCst); // a GUI opened: look for problems now
        return;
    }
    let Some(who) = caller(&pipe) else {
        send(&pipe, &json!({"id": id, "error": i18n::tr("Autoheal could not tell which user is asking.", loc)}));
        return;
    };
    let res = dispatch(
        method,
        &req["params"],
        &mut |step, pct| {
            let mut p = json!({"step": i18n::tr(step, loc)});
            if let Some(n) = pct {
                p["pct"] = json!(n);
            }
            send(&pipe, &json!({"id": id, "progress": p}));
        },
        Some((&pipe, &who)),
    );
    let msg = match res {
        Ok(r) => json!({"id": id, "result": r}),
        Err(e) => json!({"id": id, "error": e}),
    };
    send(&pipe, &reply_in(msg, loc));
    transport::flush(&pipe);
}

/// GUI connections that asked for events (`subscribe`), with their user (SID / uid; empty if unknown) and locale.
static SUBS: Mutex<Vec<(Conn, String, &'static str)>> = Mutex::new(Vec::new());
/// One GUI per signed-in user is the normal case.
const MAX_SUBS: usize = 8;

/// Lab builds only: lab and eval runs own the machine while this file exists; the watcher stays out of their way
/// unless it has a line `allow-watcher <iface>` (how the watcher itself is tested). Shipped builds must not have
/// it: any user can create folders at C:\.
#[cfg(all(feature = "lab", windows))]
fn lab_lock() -> Option<String> {
    std::fs::read_to_string(r"C:\autoheal-dev\LAB_LOCK").ok()
}

/// Linux lab builds: the same lock, in the root-owned lab directory.
#[cfg(all(feature = "lab", target_os = "linux"))]
fn lab_lock() -> Option<String> {
    std::fs::read_to_string("/var/lib/autoheal-lab/LAB_LOCK").ok()
}

/// macOS lab builds: the mac lab's lock, in the console user's Library (the lab runs as that user) or root's.
#[cfg(all(feature = "lab", target_os = "macos"))]
fn lab_lock() -> Option<String> {
    let user = autoheal_core::macos::session::console().map(|s| format!("{}/Library/Application Support/autoheal-lab/LAB_LOCK", s.home));
    user.into_iter().chain(Some("/var/root/autoheal-lab/LAB_LOCK".into())).find_map(|p| std::fs::read_to_string(p).ok())
}

#[cfg(not(feature = "lab"))]
fn lab_lock() -> Option<String> {
    None
}

/// Set when a GUI subscribes: the next quick-check round starts at once.
static KICK: AtomicBool = AtomicBool::new(false);

/// Read-only quick checks of every category while a GUI is subscribed (at once, then every 5 minutes); what they
/// find is flagged, never fixed (automatic brightening has its own loop, `auto_brightness`). Not while lab or eval
/// runs own the machine.
fn quick_rounds() {
    let mut rounds = flag::Rounds::default();
    let mut last: Option<Instant> = None;
    let cats = autoheal_core::quick::categories();
    loop {
        std::thread::sleep(Duration::from_secs(1));
        let (subscribed, owners) = {
            let mut s = SUBS.lock().unwrap_or_else(|e| e.into_inner());
            s.retain(|s| connected(&s.0));
            (!s.is_empty(), s.iter().map(|s| s.1.clone()).collect::<Vec<_>>())
        };
        let kicked = KICK.swap(false, Ordering::SeqCst);
        if lab_lock().is_some() || !flag::round_due(subscribed, kicked, last.map(|t| t.elapsed())) {
            continue;
        }
        last = Some(Instant::now());
        // A very dark screen, or Bluetooth switched off, is checked for when a user with a GUI open opted in to it; each
        // user sees only the opt-in flags they turned on (`Flags::hidden_from`).
        *OPT_IN.lock().unwrap_or_else(|e| e.into_inner()) = round_opt_in(&owners);
        // One PowerShell run for the whole round's reads (not while a repair runs: quick_check won't look then anyway).
        if !matches!(RUN.try_lock(), Err(std::sync::TryLockError::WouldBlock)) {
            autoheal_core::quick::prefetch(&cats);
        }
        for (c, found) in rounds.run(&cats, flag::CHECK_TIMEOUT, quick_check) {
            for ev in flag::reconcile(&c, found) {
                push(&ev);
            }
        }
        migrate_baselines(&owners, &autoheal_core::data_dir(), &flag::flags());
    }
}

/// The opt-in root causes this round may flag (`quick::OPT_IN`, a subscribed user's prefs). `Rounds::run` takes a
/// plain fn.
static OPT_IN: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());
const TOO_DARK: &str = autoheal_core::quick::TOO_DARK;

/// Every opt-in root cause one of the subscribed users turned on.
fn round_opt_in(owners: &[String]) -> Vec<&'static str> {
    let dir = crate::prefs::dir();
    let mut all: Vec<&'static str> = owners.iter().flat_map(|o| crate::prefs::load(&dir, o).opted_in()).collect();
    all.sort_unstable();
    all.dedup();
    all
}

/// The subscribed users who turned on automatic brightening.
fn opted_in(owners: Vec<String>) -> Vec<String> {
    let dir = crate::prefs::dir();
    owners.into_iter().filter(|o| crate::prefs::load(&dir, o).auto_brightness).collect()
}

/// Automatic brightening, apart from the 5-minute rounds: while a subscribed user who turned it on is the one at the
/// screen, a cheap brightness read every `quick::BRIGHTNESS_EVERY` (10 s; Windows 5 min), and a screen dimmed to
/// (almost) nothing is brightened to a low level for them: journaled, in their history, `auto_fixed` to their GUIs
/// only. One try per dark episode (`flag::Brighten`). Not while lab or eval runs own the machine.
fn auto_brightness() {
    let mut b = flag::Brighten::new(autoheal_core::quick::BRIGHTNESS_EVERY);
    loop {
        std::thread::sleep(Duration::from_secs(1));
        // Lab: an `allow-brighten` line lets it act on an injected dark screen.
        if !b.due(Instant::now()) || lab_lock().is_some_and(|t| !t.lines().any(|l| l.trim() == "allow-brighten")) {
            continue;
        }
        let owners: Vec<String> = SUBS.lock().unwrap_or_else(|e| e.into_inner()).iter().map(|s| s.1.clone()).collect();
        let opted = opted_in(owners);
        let Some(user) = (!opted.is_empty()).then(autoheal_core::quick::screen_user).flatten().filter(|u| opted.contains(u)) else {
            continue;
        };
        if !b.level(autoheal_core::quick::brightness()) {
            continue;
        }
        // A repair is running: read again next time.
        let Some(r) = brighten(&user) else { continue };
        let fixed = r.as_ref().is_some_and(|r| r.status == Status::Fixed);
        b.tried(fixed);
        if let Some(r) = r.filter(|_| fixed) {
            if let Some(ev) = flag::clear("display", Some(TOO_DARK)) {
                push(&ev);
            }
            push_to(&json!({"event": "auto_fixed", "result": r}), Some(&user));
        }
    }
}

/// Brightens a very dark screen for `user` (at the screen): a display fix run of only that cause, recorded as theirs
/// (history, undo). None: a repair is running. Some(None): the display check found another cause or none.
fn brighten(user: &str) -> Option<Option<Report>> {
    let _one = match RUN.try_lock() {
        Ok(g) => g,
        Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
        Err(std::sync::TryLockError::WouldBlock) => return None,
    };
    autoheal_core::CANCEL.store(false, Ordering::SeqCst);
    *autoheal_core::RUN_USER.lock().unwrap_or_else(|e| e.into_inner()) = Some(user.to_string());
    Some(autoheal_core::quick::auto_fix("display", TOO_DARK))
}

/// Doesn't look while a repair runs (it would see a half-changed machine; the repair's result clears flags anyway).
fn quick_check(category: &str) -> Option<Vec<Flag>> {
    if matches!(RUN.try_lock(), Err(std::sync::TryLockError::WouldBlock)) {
        return None;
    }
    let opt_in = OPT_IN.lock().unwrap_or_else(|e| e.into_inner()).clone();
    Some(autoheal_core::quick::quick_check_with(category, &opt_in))
}

/// Sends an event to every subscribed GUI in its language, dropping the ones that left. A user never gets a `flagged`
/// event for a problem they hid.
fn push(ev: &Value) {
    push_to(ev, None);
}

/// `push`, to one user's GUIs only (`only`: their SID / uid).
fn push_to(ev: &Value, only: Option<&str>) {
    let dir = crate::prefs::dir();
    let skip = |owner: &str| only.is_some_and(|o| o != owner) || !shown(ev, owner, &dir, &flag::flags());
    SUBS.lock().unwrap_or_else(|e| e.into_inner()).retain(|s| skip(&s.1) || send(&s.0, &localized(ev, s.2)));
}

fn shown(ev: &Value, owner: &str, dir: &std::path::Path, flags: &flag::Flags) -> bool {
    ev["event"] != "flagged" || !flags.hidden_from(owner, &crate::prefs::load(dir, owner), ev)
}

/// A reply rendered for the asker: an answer in its own language (`answer_language`), whatever the app's (`app`) is,
/// so its checks, rule texts and steps are in the model's language (issue #29); anything else in the app's.
fn reply_in(msg: Value, app: &'static str) -> Value {
    localized(&msg, i18n::answer_locale(msg["result"]["language"].as_str().unwrap_or(""), app))
}

fn localized(v: &Value, loc: &str) -> Value {
    let mut v = v.clone();
    i18n::localize(&mut v, loc);
    v
}

/// Auto-heal: when the internet stays down for two checks in a row, run a fix and tell subscribers if
/// it worked. After a run that didn't fix it, no repair for a while (`flag::Rest`) so a dead router doesn't mean
/// endless repairs. The problem is flagged for the GUI while the repair runs and stays flagged if it couldn't be
/// fixed, until a check finds the internet working (whatever advisories, a weak WiFi signal, a run left as tips).
fn watch() {
    const NAP: Duration = Duration::from_secs(30);
    let mut down = 0;
    let mut wake = flag::Wake::default();
    let mut episode = flag::Episode::default();
    let mut rest = flag::Rest::default();
    loop {
        let before = std::time::SystemTime::now();
        std::thread::sleep(NAP);
        // Just woken from sleep: Wi-Fi is still coming back, so no repair yet (checks and flags go on).
        let waking = wake.after_nap(before, std::time::SystemTime::now(), NAP);
        let lock = lab_lock();
        // Lab: a `use-offline` line makes use detection act as if offline (Ethernet keeps the lab laptop online).
        let lab_offline = lock.as_deref().is_some_and(|t| t.lines().any(|l| l.trim() == "use-offline"));
        let iface = match lock {
            None => {
                if online() {
                    down = 0;
                    episode.end();
                    rest.end();
                    use_detect(false);
                    if let Some(ev) = flag::clear("internet", Some(&internet_down().root_cause)) {
                        push(&ev);
                    }
                    continue;
                }
                use_detect(true);
                if waking {
                    down = 0;
                    continue;
                }
                down += 1;
                if down < 2 {
                    continue;
                }
                down = 0;
                None
            }
            // Watcher test: Ethernet keeps the machine online, so check the named adapter every round.
            Some(t) => {
                use_detect(lab_offline);
                match t.lines().find_map(|l| l.trim().strip_prefix("allow-watcher")) {
                    Some(rest) => Some(rest.trim().to_string()).filter(|s| !s.is_empty()),
                    None => continue,
                }
            }
        };
        if rest.resting(Instant::now()) {
            continue;
        }
        push(&flag::set(internet_down(), None));
        // The connection watch is looking at exactly this (issue #45): a repair now would hide what drops.
        if autoheal_core::watch::running() {
            continue;
        }
        // Lab Linux boxes reach SSH over the default-route link, the lab Mac is someone's daily machine: flag only;
        // repair only an `allow-watcher` interface.
        #[cfg(all(feature = "lab", any(target_os = "linux", target_os = "macos")))]
        if iface.is_none() {
            continue;
        }
        let r = {
            let _one = RUN.lock().unwrap_or_else(|e| e.into_inner());
            autoheal_core::CANCEL.store(false, Ordering::SeqCst);
            *autoheal_core::RUN_USER.lock().unwrap_or_else(|e| e.into_inner()) = None;
            os::auto_heal(iface)
        };
        match r {
            // Nothing found to fix after all (the internet works, at most advisories left as tips).
            None | Some(Report { status: Status::Healthy, .. }) => {
                if let Some(ev) = flag::clear("internet", None) {
                    push(&ev);
                }
            }
            Some(r) if r.status == autoheal_core::Status::Fixed => {
                push(&json!({"event": "auto_fixed", "result": r}));
                if let Some(ev) = flag::clear("internet", None) {
                    push(&ev);
                }
            }
            Some(r) => {
                // A cause that may be the user's choice (WiFi off, DNS servers or a proxy they set) stays a possible problem.
                let maybe_deliberate = r
                    .root_cause
                    .as_deref()
                    .and_then(|id| Some(os::rules().find(id)?.filled(&autoheal_core::engine::evidence_of(&r.findings, id)).maybe_deliberate))
                    .unwrap_or(false);
                // The same outcome again while still offline: one history entry is enough.
                let run_id = match episode.repeat(&r) {
                    Some(earlier) => {
                        let _ = std::fs::remove_file(autoheal_core::reports_dir().join(format!("{}.json", autoheal_core::file_id(&r.run_id))));
                        earlier
                    }
                    None => r.run_id.clone(),
                };
                push(&flag::set(Flag { summary: r.summary.clone(), maybe_deliberate, ..internet_down() }, Some(&run_id)));
                rest.start(Instant::now());
            }
        }
    }
}

/// The connection watch (issue #45) to the GUIs: `{"event": "watch", "watch": {running, minutes, drops, summary}}` when
/// its line changes, and `{"event": "watch_done", "result": <report>}` once when it ends (also to a GUI opened later:
/// `status.watch`, History). Its owner's GUIs only for the result.
fn watch_events() {
    let mut last = Value::Null;
    loop {
        std::thread::sleep(Duration::from_secs(2));
        if let Some(r) = autoheal_core::watch::take_done() {
            push_to(&json!({"event": "watch_done", "result": r}), r.user.as_deref());
            last = Value::Null;
            continue;
        }
        let now = autoheal_core::watch::status();
        if now["summary"] != last["summary"] {
            if !now.is_null() {
                push(&json!({"event": "watch", "watch": now}));
            }
            last = now;
        }
    }
}

/// Use detection while offline (`usedetect`): watches for a browser trying to open a website; online again ends the
/// episode and clears its flag.
#[cfg(windows)]
fn use_detect(offline: bool) {
    use autoheal_core::win::dnswatch;
    if offline {
        dnswatch::start(tried);
        return;
    }
    dnswatch::stop();
    if let Some(ev) = flag::clear("internet", Some(autoheal_core::usedetect::INTERNET_TRIED)) {
        push(&ev);
    }
}

#[cfg(not(windows))]
fn use_detect(_offline: bool) {}

/// One flag per offline episode: later attempts change nothing.
#[cfg(windows)]
fn tried(browser: &'static str) {
    if let Some(ev) = flag::set_new(autoheal_core::usedetect::internet_tried(browser)) {
        push(&ev);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_phone_view_waits_until_a_phone_is_read() {
        let r = |root: &str, status: &str| json!({"root_cause": root, "status": status, "findings": [{"id": root, "ok": false, "summary": "x"}]});
        for (root, want) in [("phone.none", "none"), ("phone.not_found", "none"), ("phone.no_answer", "seen"), ("phone.not_unlocked", "seen"), ("phone.not_trusted", "seen"), ("phone.not_allowed", "seen"), ("phone.battery_worn", "read"), ("phone.busy", "read")] {
            assert_eq!(phone_state(&r(root, "needs_user")), want, "{root}");
        }
        // The iPhone's report names no root cause for "no iPhone", only its finding.
        assert_eq!(phone_state(&json!({"status": "needs_user", "findings": [{"id": "phone.none", "ok": false}]})), "none");
        assert_eq!(phone_state(&json!({"status": "healthy", "findings": [{"id": "phone.battery", "ok": true}]})), "read");
        // No phone rules on this OS: nothing read.
        assert_eq!(phone_state(&json!({"status": "failed", "summary": "unknown category", "findings": []})), "none");
    }

    #[test]
    fn an_answered_question_shows_how_it_ended() {
        let dir = std::env::temp_dir().join(format!("autoheal-cli-settle-{}", std::process::id()));
        let mut q = autoheal_core::failed_report("freeform", "Close Firefox?");
        (q.run_id, q.status, q.user) = ("2026-11-30T10-00-00Z-q".into(), Status::NeedsUser, Some("S-1".into()));
        autoheal_core::save_report(&dir, &q).unwrap();
        let yes = json!({"answer": {"confirm_action": "yes"}, "run_id": q.run_id});
        let fixed = json!({"run_id": "2026-11-30T10-00-05Z-a", "status": "fixed", "summary": "Firefox is closed."});
        let status = || autoheal_core::load_report(&dir, &q.run_id).unwrap().status;
        settle(&dir, &json!({"run_id": q.run_id}), &fixed, None);
        assert_eq!(status(), Status::NeedsUser, "no answer: still waiting");
        settle(&dir, &yes, &fixed, Some("S-2"));
        assert_eq!(status(), Status::NeedsUser, "another user's question stays");
        settle(&dir, &yes, &fixed, Some("S-1"));
        assert_eq!(status(), Status::Fixed);
        assert!(autoheal_core::load_report(&dir, &q.run_id).unwrap().needs_user.is_none());
        assert_eq!(autoheal_core::load_report(&dir, &q.run_id).unwrap().summary, "Firefox is closed.", "the answer's line, not the question");
        settle(&dir, &yes, &json!({"run_id": "x", "status": "failed"}), None);
        assert_eq!(status(), Status::Fixed, "settled once");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A rule's question (power saver, a proxy, DNS typed in) binds to the caller the service records for the run
    /// (`RUN_USER`, as `dispatch` sets it): only that user's yes, to that question, once, lets the fix run.
    #[test]
    fn a_rules_question_is_approved_only_by_the_user_asked() {
        use autoheal_core::engine::{ASK, Engine, Fix, FixOutcome, Host, Probe, Rules};
        use autoheal_core::journal::{Journal, Undo};
        struct Pc {
            on: bool,
            answer: Option<String>,
        }
        impl Host for Pc {
            fn undo(&mut self, _: &Undo) -> Result<(), String> {
                Ok(())
            }
            fn answer(&self, kind: &str) -> Option<String> {
                self.answer.clone().filter(|_| kind == ASK)
            }
        }
        fn probe(c: &mut Pc) -> Vec<Finding> {
            vec![Finding { ok: !c.on, ..Finding::ok("slow.power_saver", Layer::Local, "Low Power Mode", json!({})) }]
        }
        fn off(c: &mut Pc, _: &mut Journal) -> FixOutcome {
            c.on = false;
            FixOutcome::Applied("off".into())
        }
        let _turn = RUN_USER_TEST.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("autoheal-cli-ask-{}", std::process::id()));
        // SAFETY: the only test of this crate that sets AUTOHEAL_DATA; the others don't depend on where it points.
        unsafe { std::env::set_var("AUTOHEAL_DATA", &dir) };
        let rules = Rules::parse(include_str!("../../../rules/macos/slow.toml")).unwrap();
        let (probes, fixes) = ([Probe { name: "power", description: "", run: probe }], [Fix { name: "low_power_off", description: "", run: off }]);
        let eng = Engine { rules: &rules, probes: &probes, fixes: &fixes };
        let run_as = |uid: &str, answer: Option<&str>| {
            *autoheal_core::RUN_USER.lock().unwrap() = Some(uid.into());
            let mut pc = Pc { on: true, answer: answer.map(String::from) };
            let r = eng.fix(&mut pc, "r1", &mut Journal::new("r1", None), &mut |_, _| {});
            (r.status, pc.on)
        };
        assert_eq!(run_as("501", None), (Status::NeedsUser, true));
        assert_eq!(run_as("502", Some("yes")), (Status::NeedsUser, true), "another user's yes doesn't approve it");
        assert_eq!(run_as("501", Some("yes")), (Status::NeedsUser, true), "that try used the question up: asked again");
        assert_eq!(run_as("501", Some("yes")), (Status::Fixed, false));
        *autoheal_core::RUN_USER.lock().unwrap() = None;
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The first scan runs once per machine, only on a new install, and only looks: one report with what it found
    /// (a possible problem marked so), no actions, nothing journaled.
    #[test]
    fn first_scan_once_per_new_machine_and_read_only() {
        let data = std::env::temp_dir().join(format!("autoheal-first-scan-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data);
        fn check(c: &str) -> Option<Vec<Flag>> {
            Some(match c {
                "fs_test_slow" => vec![
                    Flag::new(c, "slow.disk_full", "The disk is almost full", "The disk is almost full."),
                    Flag { maybe_deliberate: true, ..Flag::new(c, "slow.power_saver", "Power saver is on", "Power saver is on.") },
                ],
                _ => vec![],
            })
        }
        // The health sweep's findings join the quick checks' (#7).
        fn sweep() -> Vec<Flag> {
            vec![Flag::new("health", "health.startup_apps", "25 apps start with Windows.", "25 apps start with Windows.")]
        }
        fn none() -> Vec<Flag> {
            vec![]
        }
        let cats = ["fs_test_internet", "fs_test_slow"];
        assert!(first_scan_due(&data), "new machine");
        let r = first_scan(&data, "S-1-5-21-fs", &cats, check, sweep).unwrap();
        assert_eq!((r["category"].as_str(), r["status"].as_str()), (Some("first_scan"), Some("failed")));
        assert_eq!(r["summary"], "Autoheal checked your computer and found 3 things.");
        assert_eq!(r["actions"], json!([]), "read-only: nothing changed");
        assert!(!data.join("journal").exists(), "read-only: nothing to undo");
        let f = r["findings"].as_array().unwrap();
        assert_eq!((f[0]["id"].as_str(), f[0]["evidence"]["maybe_deliberate"].as_bool()), (Some("slow.disk_full"), Some(false)));
        assert_eq!(f[1]["evidence"], json!({"category": "fs_test_slow", "maybe_deliberate": true}));
        assert_eq!(f[1]["summary"], "Power saver is on", "a possible problem: its title, one short line");
        assert_eq!((f[2]["id"].as_str(), &f[2]["evidence"]), (Some("health.startup_apps"), &json!({"category": "health", "maybe_deliberate": false})), "the sweep's finding");
        assert!(autoheal_core::load_report(&data.join("reports"), r["run_id"].as_str().unwrap()).is_ok(), "in History");
        assert!(!first_scan_due(&data));
        assert_eq!(first_scan(&data, "S-1-5-21-fs", &cats, check, sweep).unwrap(), json!({"skipped": true}), "once");
        // The baseline exists from now on (its test categories aren't this OS's, so no entry survives a load; the
        // entries: `company_pc_from_the_forum_baseline`).
        assert!(crate::prefs::load(&data.join("prefs"), "S-1-5-21-fs").baseline.is_some());

        // An install that already has runs (an update) never gets one, and nothing found reads as fine.
        std::fs::remove_dir_all(&data).unwrap();
        autoheal_core::save_report(&data.join("reports"), &autoheal_core::failed_report("audio", "x")).unwrap();
        assert!(!first_scan_due(&data));
        std::fs::remove_dir_all(&data).unwrap();
        let r = first_scan(&data, "S-1-5-21-fs", &cats[..1], check, none).unwrap();
        assert_eq!((r["status"].as_str(), r["summary"].as_str()), (Some("healthy"), Some("Autoheal checked your computer. Everything looks fine.")));
        flag::reconcile("fs_test_slow", vec![]);
        flag::reconcile("health", vec![]);
        std::fs::remove_dir_all(&data).unwrap();
    }

    #[test]
    fn escalation_rules() {
        let r = |s: &str| json!({"status": s});
        assert!(escalate("internet", &r("failed"), &json!({})));
        assert!(!escalate("internet", &r("fixed"), &json!({})));
        assert!(escalate("audio", &r("fixed"), &json!({"escalate": true})), "user says still broken");
        assert!(!escalate("internet", &r("needs_user"), &json!({"escalate": true})), "answer the question first");
        assert!(!escalate("scanner", &r("failed"), &json!({})), "unknown categories never reach the agent");
    }

    /// Issue #29, the owner's case: an English question in a German app. The answer, its checks, the rules' follow-up
    /// and its steps all go out in English; the other way round (German words, English app) every line is German. A
    /// Yes or "ok" later keeps the conversation's language; a click with no conversation is in the app's.
    #[test]
    fn one_language_per_answer() {
        let answer = |lang: &str| {
            json!({"id": 1, "result": {"run_id": "r", "category": "internet", "status": "needs_user", "language": lang,
                "summary": format!("Your Wi-Fi is on the crowded 2.4 GHz band. {}", autoheal_core::i18n::tr(autoheal_core::FOLLOW_Q, lang)),
                "findings": [{"id": "wifi.hw", "ok": true, "summary": "The Wi-Fi hardware and its network service are there."}, {"id": "wifi.on", "ok": true, "summary": "Wi-Fi is switched on."}],
                "actions": [], "needs_user": null, "steps_for_user": ["Restart the computer."]}})
        };
        let lines = |v: &Value| {
            let r = &v["result"];
            let mut l: Vec<String> = r["findings"].as_array().unwrap().iter().map(|f| f["summary"].as_str().unwrap().to_string()).collect();
            l.extend(r["steps_for_user"].as_array().unwrap().iter().map(|s| s.as_str().unwrap().to_string()));
            l.extend(autoheal_core::sentences(r["summary"].as_str().unwrap()).into_iter().skip(1));
            l
        };
        let en = answer("en");
        assert_eq!(reply_in(en.clone(), i18n::locale("de")), en, "an English answer in a German app stays English, every line");
        let de = reply_in(answer("de"), i18n::locale("en"));
        for (shown, said) in lines(&de).iter().zip(lines(&answer("en"))) {
            assert_ne!(shown, &said, "a German answer in an English app: every check, step and rule line German");
            assert_eq!(agent::guess_language(shown).unwrap_or("de"), "de", "{shown}");
        }
        assert_eq!(de["result"]["findings"][1]["summary"], "WLAN ist eingeschaltet.");
        // A language Autoheal has no texts for: the app's.
        assert_ne!(reply_in(answer("other"), i18n::locale("it")), answer("other"));
        // Not an answer (an error): the app's language.
        assert_ne!(reply_in(json!({"id": 1, "error": "Autoheal could not tell which user is asking."}), i18n::locale("de"))["error"], "Autoheal could not tell which user is asking.");

        // The language each answer goes out in: the assistant's; else the words typed; else the conversation's.
        let convo = |l: &str| Convo { turns: vec![Turn { user: "can you figure out why my network is so slow".into(), language: l.into(), ..Turn::default() }] };
        let decide = |v: Value, p: Value, c: Option<&Convo>| {
            let mut v = v;
            answer_language(&mut v, &p, c);
            v["language"].as_str().unwrap().to_string()
        };
        let de_app = |p: Value| {
            let mut p = p;
            p["locale"] = json!("de-DE");
            p
        };
        assert_eq!(decide(json!({"language": "en"}), de_app(json!({"text": "can you figure out why my network is so slow"})), None), "en", "the assistant's own");
        assert_eq!(decide(json!({}), de_app(json!({"answer": {"confirm_action": "yes"}})), Some(&convo("en"))), "en", "a Yes keeps the conversation's");
        assert_eq!(decide(json!({}), de_app(json!({"text": "ok"})), Some(&convo("en"))), "en", "\"ok\" too");
        assert_eq!(decide(json!({}), de_app(json!({"text": "the sound is gone"})), None), "en", "the words typed (the assistant offline)");
        assert_eq!(decide(json!({}), de_app(json!({"category": "audio"})), None), "de", "a button and no conversation: the app's");
        assert_eq!(decide(json!({}), json!({"text": "Не помогло"}), Some(&convo("de"))), "ru", "clear words beat the conversation");
    }

    #[test]
    fn an_order_is_marked_for_its_chips() {
        let flag = |v: Value, p: Value, c: Option<&Convo>| {
            let mut v = v;
            order_flag(&mut v, &p, c);
            v["order"] == true
        };
        let fixed = json!({"category": "freeform", "status": "fixed"});
        assert!(flag(fixed.clone(), json!({"text": "close Teams"}), None));
        assert!(flag(fixed.clone(), json!({"text": "chiudi Teams", "answer": {"confirm_action": "yes"}}), None), "a Yes carries the order's words");
        let asked = Convo { turns: vec![Turn { user: "close Teams".into(), offer: Some(json!({"kind": agent::ACTION_OFFER})), ..Turn::default() }] };
        assert!(flag(fixed.clone(), json!({"text": "do it yourself"}), Some(&asked)), "a typed yes: the turn that asked");
        assert!(!flag(fixed.clone(), json!({"text": "my wifi is slow"}), None), "a problem");
        assert!(!flag(json!({"category": agent::INFO}), json!({"text": "remove AnyDesk"}), None), "what an app is: no chips");
        assert!(!flag(fixed, json!({"category": "audio"}), None), "a button");
    }

    #[test]
    fn events_go_out_in_each_subscribers_language() {
        let ev = json!({"event": "flagged", "category": "internet", "root_cause": "internet.down", "title": internet_down().title, "summary": internet_down().summary});
        let it = localized(&ev, i18n::locale("it-IT"));
        assert_ne!(it["title"], ev["title"]);
        assert_ne!(it["summary"], ev["summary"]);
        assert_eq!((&it["root_cause"], &it["category"]), (&ev["root_cause"], &ev["category"]), "ids never change");
        assert_eq!(localized(&ev, i18n::locale("")), ev, "no locale: English");
    }

    #[test]
    fn forget_drops_only_the_callers_conversation() {
        let id = "forget-test-1";
        let now = Instant::now();
        for owner in ["S-1-5-21-a", "S-1-5-21-b"] {
            CONVOS.lock().unwrap().record(owner, id, Turn::new("hi", &json!({})), now);
        }
        let p = json!({"conversation_id": id});
        assert_eq!(forget(&p, "S-1-5-21-a").unwrap()["forgotten"], true);
        assert_eq!(forget(&p, "S-1-5-21-a").unwrap()["forgotten"], false, "idempotent");
        assert!(CONVOS.lock().unwrap().get("S-1-5-21-b", id, now).is_some(), "other user's chat stays");
        assert!(forget(&json!({"conversation_id": "a/b"}), "x").is_err() && forget(&json!({}), "x").is_err());
    }

    #[test]
    /// Undo puts the run's Settings changes back through the GUI and marks only those that went back; the others are
    /// the rules' rollback's. One macOS puts back only once the user approves its prompt (Low Data Mode on macOS 26)
    /// ends the Undo with that question, and its yes reads it back.
    fn ui_changes_roll_back_through_the_gui() {
        use autoheal_core::journal::{EntryStatus, Journal, Undo};
        let dir = std::env::temp_dir().join(format!("autoheal-ui-rollback-{}", std::process::id()));
        let restore = json!({"kind": "toggle", "word": "toggle", "label": "Tint", "on": true, "app": "system_settings", "page": "com.apple.Appearance-Settings.extension"});
        let mut j = Journal::new("run-ui", Some(dir.clone()));
        let ldm = json!({"kind": "toggle", "word": "toggle", "label": "Low data mode", "on": false, "app": "system_settings", "page": "com.apple.wifi-settings-extension", "commit": "OK"});
        for u in [Undo::Exec { cmds: vec![] }, Undo::Ui { restore: ldm.clone() }, Undo::Ui { restore: restore.clone() }, Undo::Ui { restore: json!({"kind": "toggle", "label": "Gone"}) }] {
            let id = j.record("x", u).unwrap();
            j.mark(&id, EntryStatus::Applied);
        }
        let mut sent = vec![];
        let bridge: ui::Bridge = Box::new(|req: &Value| {
            sent.push(req.clone());
            Ok(match req["restore"]["label"].as_str() {
                Some("Tint") => json!({"ok": true}),
                Some("Low data mode") => json!({"ok": false, "error": "needs_auth", "check": {"restore": req["restore"], "now": "[c0] toggle \"Low data mode\" off"}}),
                _ => json!({"ok": false, "error": "not_found"}),
            })
        });
        let waiting = ui_rollback("run-ui", &dir, Some(bridge));
        assert_eq!(sent.len(), 3);
        assert_eq!(sent[1], json!({"op": "undo", "restore": restore}));
        let back = Journal::load(dir.clone(), "run-ui").unwrap();
        let st: Vec<EntryStatus> = back.entries.iter().map(|e| e.status).collect();
        assert_eq!(st, [EntryStatus::Applied, EntryStatus::Applied, EntryStatus::RolledBack, EntryStatus::Applied]);
        assert_eq!(waiting, [json!({"restore": ldm, "now": "[c0] toggle \"Low data mode\" off"})]);
        let q = undo_auth("run-ui", waiting).unwrap();
        assert_eq!((q["kind"].as_str(), q["prompt"].as_str()), (Some(ui::UI_OFFER), Some(ui::UNDO_AUTH)));
        assert_eq!((&q["offer"]["auth"], &q["offer"]["undo"], &q["offer"]["run"]), (&json!(true), &json!(true), &json!("run-ui")));
        assert!(undo_auth("run-ui", vec![]).is_none());
        assert!(ui_rollback("run-ui", &dir, None).is_empty()); // no GUI: nothing happens
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn status_lists_the_supported_categories() {
        let s = status("local");
        assert!(s["online"].is_boolean() && s["flagged"].is_array());
        assert_eq!(s["version"], env!("CARGO_PKG_VERSION"));
        let cats: Vec<&str> = s["categories"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
        assert_eq!(cats, autoheal_core::quick::categories());
        assert_eq!(cats[0], "internet");
        #[cfg(windows)]
        assert!(cats.contains(&"bluetooth") && cats.contains(&"battery"));
        #[cfg(target_os = "linux")]
        assert!(cats.contains(&"slow") && cats.contains(&"bluetooth") && cats.contains(&"keyboard"));
        #[cfg(target_os = "macos")]
        assert!(cats.contains(&"audio") && cats.contains(&"keyboard") && cats.contains(&"camera"));
    }

    #[test]
    fn dismiss_per_user_and_events_skip_who_hid_it() {
        let dir = std::env::temp_dir().join(format!("autoheal-dismiss-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (a, b) = ("S-1-5-21-a", "S-1-5-21-b");
        let mut flags = flag::Flags::default();
        let saver = Flag { maybe_deliberate: true, ..Flag::new("slow", "slow.power_saver", "Power saver is on", "Power saver is on.") };
        let ev = flags.set(saver, None);
        let disk = flags.set(Flag::new("slow", "slow.disk_full", "The disk is almost full", "Full."), None);
        let key = |r: &str| json!({"category": "slow", "root_cause": r});
        crate::prefs::record_scan(&dir, b, &[], 0).unwrap();

        // Strict input; only a problem flagged right now.
        assert!(dismiss(&json!({"category": "scanner", "root_cause": "x"}), a, false, &dir, &mut flags).is_err());
        assert!(dismiss(&json!({"category": "slow"}), a, false, &dir, &mut flags).is_err());
        assert!(dismiss(&key("slow.not_flagged"), a, false, &dir, &mut flags).is_err());

        // A possible problem: for good, kept in a's baseline; b's baseline doesn't have it, so b still gets it.
        let p = dismiss(&key("slow.power_saver"), a, false, &dir, &mut flags).unwrap();
        assert_eq!(p["dismissed"], json!([{"category": "slow", "root_cause": "slow.power_saver", "title": "Power saver is on"}]));
        assert!(!shown(&ev, a, &dir, &flags) && shown(&ev, b, &dir, &flags));
        assert!(shown(&json!({"event": "cleared", "category": "slow"}), a, &dir, &flags), "other events go to everyone");
        // It clears and comes back: still dismissed for a (a new flag set, as after a service restart, too).
        flags.clear("slow", Some("slow.power_saver"));
        let mut fresh = flag::Flags::default();
        let ev = fresh.set(Flag { maybe_deliberate: true, ..Flag::new("slow", "slow.power_saver", "", "") }, None);
        assert!(!shown(&ev, a, &dir, &fresh) && shown(&ev, b, &dir, &fresh));

        // A true problem: hidden for now, not saved; back once it clears and returns.
        let p = dismiss(&key("slow.disk_full"), b, false, &dir, &mut flags).unwrap();
        assert_eq!(p["dismissed"], json!([]));
        assert!(!shown(&disk, b, &dir, &flags) && shown(&disk, a, &dir, &flags));
        flags.clear("slow", None);
        let disk = flags.set(Flag::new("slow", "slow.disk_full", "", ""), None);
        assert!(shown(&disk, b, &dir, &flags));

        // Show again (Settings, or Undo right after): reset, asked again while it is there.
        let p = dismiss(&key("slow.power_saver"), a, true, &dir, &mut flags).unwrap();
        assert_eq!(p["dismissed"], json!([]));
        assert!(p["baseline"].is_array(), "a has a baseline now");
        assert!(shown(&ev, a, &dir, &fresh));
        dismiss(&key("slow.disk_full"), b, false, &dir, &mut flags).unwrap();
        dismiss(&key("slow.disk_full"), b, true, &dir, &mut flags).unwrap();
        assert!(shown(&disk, b, &dir, &flags), "undo of hide for now");

        // The watcher's internet flag, even when possibly deliberate (WiFi off), is never hidden for good.
        flags.set(Flag { maybe_deliberate: true, ..internet_down() }, Some("r1".into()));
        let p = dismiss(&json!({"category": "internet", "root_cause": "internet.down"}), a, false, &dir, &mut flags).unwrap();
        assert_eq!(p["dismissed"], json!([]));
        assert_eq!(flags.list_for(a, &crate::prefs::load(&dir, a)).as_array().unwrap().len(), 1, "only disk_full");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The forum's company PC (issue #53, 16 Dec 2026): the microphone volume at 0, Windows privacy blocking the
    /// microphone and camera by Group Policy, Edge's policy blocking both for every site, the Bluetooth service set to
    /// Disabled. The first scan lists the organisation's as such (never asked, never a fix) and asks about the rest;
    /// afterwards nothing is flagged in the background, a later departure from the baseline is, and a fixed one that
    /// comes back is. An update without a baseline builds one silently from the current state.
    #[test]
    fn company_pc_from_the_forum_baseline() {
        use autoheal_core::engine::{Rules, flags};
        fn found(c: &str) -> Option<Vec<Flag>> {
            let edge = json!({"browser": "Microsoft Edge"});
            let bad = |id: &str, ev: Value| Finding::bad(id, Layer::Local, "x", ev);
            let (rules, f) = match c {
                "audio" => (include_str!("../../../rules/audio.toml"), vec![bad("audio.mic_volume_low", json!({})), bad("audio.mic_privacy_policy", json!({"policy": "2"})), bad("audio.browser_mic_policy", edge)]),
                "camera" => (include_str!("../../../rules/camera.toml"), vec![bad("camera.privacy_policy", json!({"policy": "2"})), bad("camera.browser_camera_policy", edge)]),
                "bluetooth" => (include_str!("../../../rules/bluetooth.toml"), vec![bad("bluetooth.service_stopped", json!({"start": "Disabled", "by_choice": true}))]),
                _ => return Some(vec![]),
            };
            Some(flags(c, &Rules::parse(rules).unwrap(), &f))
        }
        fn none() -> Vec<Flag> {
            vec![]
        }
        let data = std::env::temp_dir().join(format!("autoheal-company-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data);
        let (dir, user, other) = (data.join("prefs"), "S-1-5-21-company", "S-1-5-21-colleague");
        let r = first_scan(&data, user, &["audio", "camera", "bluetooth"], found, none).unwrap();
        let fs = r["findings"].as_array().unwrap();
        let ids = |policy: bool| -> Vec<&str> { fs.iter().filter(|f| (f["evidence"]["policy"] == true) == policy).map(|f| f["id"].as_str().unwrap()).collect() };
        assert_eq!(ids(true), ["audio.mic_privacy_policy", "audio.browser_mic_policy", "camera.privacy_policy", "camera.browser_camera_policy"], "the organisation's");
        assert_eq!(ids(false), ["audio.mic_volume_low", "bluetooth.service_stopped"], "asked");
        assert!(fs.iter().all(|f| f["evidence"]["maybe_deliberate"] == true), "none is fixed by the scan's yes");
        let policy_line = fs.iter().find(|f| f["id"] == "camera.browser_camera_policy").unwrap();
        assert_eq!(policy_line["summary"], "Microsoft Edge isn't allowed to use the camera");
        let p = crate::prefs::load(&dir, user);
        let decision = |p: &crate::prefs::Prefs, r: &str| p.baseline.as_ref().unwrap().iter().find(|c| c.root_cause == r).map(|c| c.decision);
        assert_eq!(decision(&p, "audio.mic_volume_low"), Some(Decision::Keep), "skipping keeps it");
        assert_eq!(decision(&p, "camera.browser_camera_policy"), Some(Decision::Policy));

        // The background, with everything still as it was: nothing for this user.
        let mut fl = flag::Flags::default();
        let mut evs = vec![];
        for c in ["audio", "camera", "bluetooth"] {
            evs.extend(fl.reconcile(c, found(c).unwrap()));
        }
        assert_eq!(evs.len(), 6);
        assert!(evs.iter().all(|ev| fl.hidden_from(user, &p, ev)), "no flood after the first scan");
        // The organisation's can't be chosen; the user's can.
        let refused = choose(&json!({"category": "audio", "root_cause": "audio.mic_privacy_policy", "decision": "keep"}), user, &dir, &fl);
        assert_eq!(refused.unwrap_err(), crate::prefs::ORGANISATION);
        assert!(choose(&json!({"category": "audio", "root_cause": "audio.mic_volume_low", "decision": "maybe"}), user, &dir, &fl).is_err());
        let v = choose(&json!({"category": "audio", "root_cause": "audio.mic_volume_low", "decision": "fixed"}), user, &dir, &fl).unwrap();
        assert!(v["baseline"].as_array().unwrap().iter().any(|c| c["root_cause"] == "audio.mic_volume_low" && c["decision"] == "fixed"));
        // Fixed, then back at 0: a departure, flagged. A new possibly deliberate state (speakers muted): flagged too.
        let p = crate::prefs::load(&dir, user);
        let low = fl.list_for(user, &p);
        assert_eq!(low.as_array().unwrap().iter().map(|f| f["root_cause"].as_str().unwrap()).collect::<Vec<_>>(), ["audio.mic_volume_low"]);
        let muted = fl.set(Flag { maybe_deliberate: true, ..Flag::new("audio", "audio.speaker_muted", "Your sound is muted", "Muted.") }, None);
        assert!(!fl.hidden_from(user, &p, &muted), "not in the baseline, there now");
        // Reset ("Ask again" in Settings): the Bluetooth service is asked again (flagged while it stays off).
        choose(&json!({"category": "bluetooth", "root_cause": "bluetooth.service_stopped", "decision": "reset"}), user, &dir, &fl).unwrap();
        let bt = json!({"category": "bluetooth", "root_cause": "bluetooth.service_stopped", "maybe_deliberate": true});
        assert!(!fl.hidden_from(user, &crate::prefs::load(&dir, user), &bt));

        // Another user (or an update from 0.9.1): no baseline. Nothing possibly deliberate shows before the round
        // builds it; after, the states there now count as kept (the old dismissed list too) and only real faults or
        // later departures show.
        fl.clear("audio", Some("audio.speaker_muted"));
        std::fs::write(dir.join(format!("{other}.json")), r#"{"dismissed":[{"category":"slow","root_cause":"slow.power_saver","title":"Power saver is on"}]}"#).unwrap();
        let before = crate::prefs::load(&dir, other);
        assert!(before.baseline.is_none() && fl.list_for(other, &before) == json!([]));
        migrate_baselines(&[other.to_string()], &data, &fl);
        let after = crate::prefs::load(&dir, other);
        assert_eq!(fl.list_for(other, &after), json!([]), "no flood after updating");
        assert_eq!(decision(&after, "slow.power_saver"), Some(Decision::Keep), "dismissed before: kept");
        assert_eq!(decision(&after, "camera.privacy_policy"), Some(Decision::Policy));
        let stopped = fl.set(Flag::new("audio", "audio.service_stopped", "Sound isn't working", "Stopped."), None);
        assert!(!fl.hidden_from(other, &after, &stopped), "a real fault still shows");
        migrate_baselines(&[other.to_string()], &data, &fl);
        assert_eq!(crate::prefs::load(&dir, other), after, "built once, then kept");
        std::fs::remove_dir_all(&data).unwrap();
        for c in ["audio", "camera", "bluetooth"] {
            flag::reconcile(c, vec![]);
        }
    }
}
