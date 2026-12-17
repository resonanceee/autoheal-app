//! Autoheal engine: probes walk the network layers, TOML rules map the first
//! failing finding to a root cause and a fix chain, fixes journal an undo
//! record before they touch anything.

pub mod browsers;
#[cfg(test)]
mod category_rules;
pub mod dns;
pub mod engine;
pub mod health;
pub mod i18n;
pub mod journal;
// Also built for tests on any Unix, so its parsers, fixes and rules are tested on the Mac.
#[cfg(any(target_os = "linux", all(test, unix)))]
pub mod linux;
#[cfg(target_os = "macos")]
pub mod macos;
pub mod net;
pub mod quick;
pub mod recover;
// Not on the phones: no other users there, nothing of theirs to recover.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub mod recover_unix;
pub mod router;
pub mod speed;
pub mod trash;
pub mod usedetect;
pub mod watch;
#[cfg(windows)]
pub mod win;
pub mod winlogic;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::PathBuf;

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Layer {
    Local,
    Association,
    Ip,
    Dns,
    Upstream,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Finding {
    pub id: String,
    pub layer: Layer,
    pub ok: bool,
    pub summary: String,
    pub evidence: Value,
    /// Fix runs only: false = this check failed before the repair (the finding itself is the state after it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before_ok: Option<bool>,
}

impl Finding {
    pub fn ok(id: &str, layer: Layer, summary: &str, evidence: Value) -> Self {
        Finding { id: id.into(), layer, ok: true, summary: summary.into(), evidence, before_ok: None }
    }
    pub fn bad(id: &str, layer: Layer, summary: &str, evidence: Value) -> Self {
        Finding { id: id.into(), layer, ok: false, summary: summary.into(), evidence, before_ok: None }
    }
}

/// A finding's `evidence.local` (the names of a phone's apps that crash) shows on this computer only, in its summary.
/// What leaves it (telemetry, a problem report, the AI) goes through this first: every finding in `v` loses `local`,
/// and its summary becomes `evidence.shared`, the same line without the names.
pub fn without_local(v: &mut Value) {
    match v {
        Value::Object(o) => {
            if let Some(e) = o.get_mut("evidence").and_then(Value::as_object_mut)
                && e.remove("local").is_some()
            {
                let shared = e.remove("shared").unwrap_or_default();
                o.insert("summary".into(), shared);
            }
            o.values_mut().for_each(without_local);
        }
        Value::Array(a) => a.iter_mut().for_each(without_local),
        _ => {}
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Fixed,
    NotYourFault,
    NeedsUser,
    NeedsReboot,
    Failed,
    Healthy,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ActionStatus {
    Applied,
    Failed,
    RolledBack,
    Skipped,
    /// Made, but macOS saves it only once the user approves its Touch ID or password prompt.
    Pending,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Action {
    pub fix: String,
    pub status: ActionStatus,
    pub journal_id: Option<String>,
    pub summary: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct NeedsUser {
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub ssid: Option<String>,
    pub prompt: String,
    /// A choice among these (installed printers' names): the answer is one of them, never free text.
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub options: Vec<String>,
    /// `confirm_fda` (file recovery, macOS): the name to search for again once Full Disk Access is there.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub query: Option<String>,
    /// `router_password` (issue #41): the router page the app logs into with the password, `{app, page}`.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub router: Option<serde_json::Value>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Report {
    pub run_id: String,
    pub category: String,
    pub status: Status,
    pub summary: String,
    pub root_cause: Option<String>,
    pub findings: Vec<Finding>,
    pub actions: Vec<Action>,
    pub needs_user: Option<NeedsUser>,
    pub steps_for_user: Vec<String>,
    /// A healthy run's steps for a problem the checks can't see (its rules' `healthy_tips`: "Switch the headphones
    /// off and on again."), shown folded under the short `summary`. A healthy or fixed run also carries here what
    /// `advisory` rules found (a weak WiFi signal): each one's problem, then its steps. Sent only when there are any.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tips: Vec<String>,
    /// The steps are the user's because the OS lets no app do them (its rule's `os_limit`, or the agent's say).
    /// Sent only when true.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub os_limit: bool,
    /// SID of the user the run was for (None: the service's own runs and the local CLI). Set when saved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
    /// The user stopped the run and what it changed was put back (history says "Stopped", not "Not fixed").
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stopped: bool,
    /// The explanation (cause, what was checked, technical detail) that the chat leaves out: shown only in the saved
    /// report and History. `fit` moves what doesn't fit the short `summary` here. Sent only when there is one.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub details: String,
    /// Why the user must do `steps_for_user` themselves (`STEPS_REASONS`): physical, credentials, user_choice,
    /// os_forbids or no_tool. Sent only with steps.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steps_reason: Option<String>,
}

/// Why an answer leaves steps to the user: something only hands can do, a password or account only they have, a
/// preference that is theirs to pick, a limit the OS really sets (checked against a known list), or no tool for it.
pub const STEPS_REASONS: &[&str] = &["physical", "credentials", "user_choice", "os_forbids", "no_tool"];

/// The line an answer with steps ends with when it asks nothing itself (the conversation goes on from it).
pub const FOLLOW_Q: &str = "Tell me what you see after these steps, or where you get stuck.";

/// The most characters of a one-line question or result in the chat.
pub const SHORT_LINE: usize = 120;

/// `line` is one short line in English (`SHORT_LINE`) and in every language it is translated to (about a third
/// longer: German runs longest).
pub fn fits_short(line: &str) -> bool {
    line.chars().count() <= SHORT_LINE && i18n::locales().into_iter().all(|l| i18n::tr(line, l).chars().count() <= SHORT_LINE * 135 / 100)
}

/// Sentences of `text`: each ends at . ! ? or … followed by a space and a capital, a quote or a digit (so "e.g. x",
/// "3.5 GB" and a lowercase word after an abbreviation don't split).
pub fn sentences(text: &str) -> Vec<String> {
    let cs: Vec<char> = text.trim().chars().collect();
    let (mut out, mut cur) = (vec![], String::new());
    for (i, c) in cs.iter().enumerate() {
        cur.push(*c);
        let next = cs.get(i + 2).copied();
        let ends = matches!(c, '.' | '!' | '?' | '…' | '？')
            && cs.get(i + 1).is_some_and(|n| n.is_whitespace())
            && next.is_some_and(|n| n.is_uppercase() || n.is_ascii_digit() || "\"«„“'(".contains(n));
        if ends {
            out.push(cur.trim().to_string());
            cur.clear();
        }
    }
    if !cur.trim().is_empty() {
        out.push(cur.trim().to_string());
    }
    out
}

/// The chat's line and the report's explanation from one text: when Autoheal fixed it or offers to (`can_fix`) the
/// line is the first sentence, otherwise the first two; a closing question stays in the line (it is the user's turn).
/// The rest is the explanation.
pub fn fit(summary: &str, can_fix: bool) -> (String, String) {
    let s = sentences(summary);
    let keep = if can_fix { 1 } else { 2 };
    if s.len() <= keep {
        return (summary.trim().to_string(), String::new());
    }
    let mut line: Vec<&str> = s[..keep].iter().map(String::as_str).collect();
    let mut rest: Vec<&str> = s[keep..].iter().map(String::as_str).collect();
    // The follow-up line, in whichever language the answer was written (the assistant adds it in the user's).
    let follow = |q: &str| i18n::locales().into_iter().any(|l| i18n::tr(FOLLOW_Q, l) == q);
    if let Some(q) = rest.last().copied().filter(|q| q.ends_with(['?', '？']) || follow(q)) {
        rest.pop();
        line.push(q);
    }
    (line.join(" "), rest.join(" "))
}

impl Report {
    /// Autoheal fixed it, changed something, or offers to (a yes/no question): the answer is one short line.
    pub fn can_fix(&self) -> bool {
        self.status == Status::Fixed
            || self.actions.iter().any(|a| a.status == ActionStatus::Applied)
            || self.needs_user.as_ref().is_some_and(|n| n.kind.starts_with("confirm_"))
    }

    /// The summary within the chat's budget (`fit`); what doesn't fit goes in front of `details`. A question the user
    /// is asked stays whole: it is the line itself.
    pub fn fit(&mut self) {
        if self.needs_user.as_ref().is_some_and(|n| n.prompt == self.summary) {
            return;
        }
        let (line, rest) = fit(&self.summary, self.can_fix());
        if !rest.is_empty() {
            self.summary = line;
            self.details = if self.details.is_empty() { rest } else { format!("{rest}\n\n{}", self.details) };
        }
    }
}

/// `Report::fit` on a result as the service sends it (other keys, such as the agent's stats, stay).
pub fn fit_json(v: &mut Value) {
    let Ok(mut r) = serde_json::from_value::<Report>(v.clone()) else { return };
    r.fit();
    v["summary"] = Value::String(r.summary);
    if !r.details.is_empty() {
        v["details"] = Value::String(r.details);
    }
}

impl Report {
    /// `user` None (an administrator, the local CLI) sees every run; others their own runs and the service's.
    pub fn visible_to(&self, user: Option<&str>) -> bool {
        user.is_none_or(|u| self.user.as_deref().is_none_or(|o| o == u))
    }
}

#[cfg(test)]
thread_local! {
    /// Tests: this thread's data folder (questions asked), so tests never share or touch the real one.
    pub static TEST_DATA: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

/// `C:\ProgramData\Autoheal` on Windows, `/Library/Application Support/Autoheal` on macOS; on Linux
/// `/var/lib/autoheal` for root, else `$XDG_STATE_HOME/autoheal` (`~/.local/state/autoheal`). Overridable with AUTOHEAL_DATA.
pub fn data_dir() -> PathBuf {
    #[cfg(test)]
    if let Some(d) = TEST_DATA.with_borrow(Clone::clone) {
        return d;
    }
    if let Some(d) = std::env::var_os("AUTOHEAL_DATA") {
        return d.into();
    }
    #[cfg(target_os = "linux")]
    {
        if linux::is_root() {
            return "/var/lib/autoheal".into();
        }
        let home = || PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".local/state");
        std::env::var_os("XDG_STATE_HOME").map(PathBuf::from).unwrap_or_else(home).join("autoheal")
    }
    #[cfg(target_os = "macos")]
    {
        PathBuf::from("/Library/Application Support/Autoheal")
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let base = std::env::var_os("ProgramData").unwrap_or_else(|| "C:\\ProgramData".into());
        PathBuf::from(base).join("Autoheal")
    }
}

/// File name for a run id: drops ':' (Windows forbids it) and anything else that isn't
/// alphanumeric or '-', so a run id from the pipe can't walk out of the journal directory.
pub fn file_id(run_id: &str) -> String {
    run_id.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').collect()
}

/// PowerShell single-quoted literal. PowerShell also ends a '...' string at the typographic quotes U+2018-U+201B
/// (language spec 2.3.5.2), and those come from adapter names, printer names and user registry values: every
/// single-quote character is doubled, which PowerShell reads back as one literal quote.
pub fn q(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('\'');
    for c in s.chars() {
        if matches!(c, '\'' | '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}') {
            out.push(c);
        }
        out.push(c);
    }
    out.push('\'');
    out
}

pub fn reports_dir() -> PathBuf {
    data_dir().join("reports")
}

pub fn save_report(dir: &std::path::Path, r: &Report) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let mut r = r.clone();
    r.user = r.user.or_else(run_user);
    r.fit();
    let text = serde_json::to_string_pretty(&r).map_err(|e| e.to_string())?;
    std::fs::write(dir.join(format!("{}.json", file_id(&r.run_id))), text).map_err(|e| e.to_string())
}

pub fn load_report(dir: &std::path::Path, run_id: &str) -> Result<Report, String> {
    let path = dir.join(format!("{}.json", file_id(run_id)));
    let text = std::fs::read_to_string(&path).map_err(|_| format!("No report found for run {run_id}."))?;
    serde_json::from_str(&text).map_err(|e| e.to_string())
}

/// Past reports that pass `keep`, newest first (file names start with the run's UTC timestamp).
pub fn history(dir: &std::path::Path, limit: usize, keep: impl Fn(&Report) -> bool) -> Vec<Report> {
    let mut names: Vec<_> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "json")).collect();
    names.sort_unstable_by(|a, b| b.cmp(a));
    names.iter().filter_map(|p| serde_json::from_str(&std::fs::read_to_string(p).ok()?).ok()).filter(|r| keep(r)).take(limit).collect()
}

/// A yes to a `confirm_*` question; anything else is a no.
pub fn is_yes(answer: &str) -> bool {
    matches!(answer.trim().to_ascii_lowercase().as_str(), "yes" | "y" | "si" | "sì" | "ok" | "true")
}

/// shortcut: one flag, not per run; correct because the service runs one fix at a time. Make it per run if runs
/// ever overlap. Set when the client that asked for the run is gone; engine and agent stop at their next safe point.
pub static CANCEL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn cancelled() -> bool {
    CANCEL.load(std::sync::atomic::Ordering::SeqCst)
}

/// shortcut: one value, not per run; correct because the service runs one fix at a time (like CANCEL). SID of the
/// user who asked for the current run, set by the service; None for its own runs and the local CLI.
pub static RUN_USER: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

pub fn run_user() -> Option<String> {
    RUN_USER.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

fn question_path(dir: &std::path::Path, kind: &str) -> PathBuf {
    dir.join("pending").join(format!("{}.json", file_id(kind)))
}

/// Remembers the yes/no question `kind` just asked, so that a later yes approves only this question, from this user.
pub fn ask(kind: &str, question: &str) {
    ask_with(kind, question, &Value::Null);
}

/// `ask`, keeping with the question what a yes does (`data`), so the yes never depends on what the client sends.
pub fn ask_with(kind: &str, question: &str, data: &Value) {
    ask_in(&data_dir(), kind, question, run_user().as_deref(), data);
}

/// The pending question `kind`, if the current user was the one asked. Taken: one answer per question.
pub fn take_question(kind: &str) -> Option<String> {
    take_in(&data_dir(), kind, run_user().as_deref()).map(|(q, _)| q)
}

/// `take_question` with the data `ask_with` kept.
pub fn take_offer(kind: &str) -> Option<(String, Value)> {
    take_in(&data_dir(), kind, run_user().as_deref())
}

/// `take_offer` without taking it: the question stays answerable (a question about it comes before the yes).
pub fn peek_offer(kind: &str) -> Option<(String, Value)> {
    peek_in(&data_dir(), kind, run_user().as_deref())
}

fn ask_in(dir: &std::path::Path, kind: &str, question: &str, user: Option<&str>, data: &Value) {
    let _ = std::fs::create_dir_all(dir.join("pending"));
    let _ = std::fs::write(question_path(dir, kind), serde_json::json!({"question": question, "user": user, "data": data}).to_string());
}

fn take_in(dir: &std::path::Path, kind: &str, user: Option<&str>) -> Option<(String, Value)> {
    let p = question_path(dir, kind);
    let v: Value = serde_json::from_str(&std::fs::read_to_string(&p).ok()?).ok()?;
    let _ = std::fs::remove_file(&p);
    asked_of(&v, user)
}

fn peek_in(dir: &std::path::Path, kind: &str, user: Option<&str>) -> Option<(String, Value)> {
    asked_of(&serde_json::from_str(&std::fs::read_to_string(question_path(dir, kind)).ok()?).ok()?, user)
}

fn asked_of(v: &Value, user: Option<&str>) -> Option<(String, Value)> {
    v["question"].as_str().filter(|_| v["user"].as_str() == user).map(|q| (q.to_string(), v["data"].clone()))
}

/// The answer to `kind` approves exactly `question`: a yes, and `question` is what this user was asked.
pub fn approved(answer: Option<&String>, kind: &str, question: &str) -> bool {
    answer.is_some_and(|a| is_yes(a)) && take_question(kind).as_deref() == Some(question)
}

/// A run that could not start (unknown category, assistant unavailable); not saved to history.
pub fn failed_report(category: &str, summary: &str) -> Report {
    Report {
        run_id: new_run_id(),
        category: category.into(),
        status: Status::Failed,
        summary: summary.into(),
        root_cause: None,
        findings: vec![],
        actions: vec![],
        needs_user: None,
        steps_for_user: vec![],
        tips: vec![],
        os_limit: false,
        user: None,
        stopped: false,
        details: String::new(),
        steps_reason: None,
    }
}

/// `2026-11-27T15:04:05Z-ab12`
pub fn new_run_id() -> String {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    let tag = (now.subsec_nanos() ^ std::process::id().rotate_left(16)) & 0xffff;
    format!("{}-{tag:04x}", utc(now.as_secs()))
}

/// `secs` since 1970 as `YYYY-MM-DDTHH:MM:SSZ`.
pub fn utc(secs: u64) -> String {
    // Civil-from-days (Howard Hinnant), avoids a date crate for one timestamp.
    let (days, rem) = ((secs / 86400) as i64, secs % 86400);
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", rem / 3600, rem % 3600 / 60, rem % 60)
}

#[cfg(test)]
mod tests {
    #[test]
    fn utc_format() {
        assert_eq!(super::utc(0), "1970-01-01T00:00:00Z");
        assert_eq!(super::utc(1_795_791_845), "2026-11-27T15:04:05Z");
        assert_eq!(super::utc(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(super::file_id("2026-11-27T15:04:05Z-ab12"), "2026-11-27T150405Z-ab12");
        assert_eq!(super::file_id(r"..\..\Users\x/evil.json"), "Usersxeviljson");
    }

    #[test]
    fn q_cannot_be_closed_early() {
        assert_eq!(super::q("it's"), "'it''s'");
        // Each run of quote characters inside the literal must have even length, or PowerShell ends the string there.
        for evil in ["Wi-Fi\u{2019}; Add-LocalGroupMember Administrators bob; \u{2018}", "a\u{201A}b\u{201B}'c"] {
            let lit = super::q(evil);
            let body: Vec<char> = lit[1..lit.len() - 1].chars().collect();
            let quote = |c: &char| matches!(c, '\'' | '\u{2018}'..='\u{201B}');
            let mut run = 0;
            for c in body.iter().chain(Some(&'x')) {
                if quote(c) {
                    run += 1;
                } else {
                    assert_eq!(run % 2, 0, "unpaired quote in {lit}");
                    run = 0;
                }
            }
        }
    }

    #[test]
    fn report_store_round_trip_newest_first() {
        use super::*;
        let dir = std::env::temp_dir().join(format!("autoheal-reports-{}", std::process::id()));
        let rep = |id: &str| Report {
            run_id: id.into(),
            category: "internet".into(),
            status: Status::Healthy,
            summary: "ok".into(),
            root_cause: None,
            findings: vec![],
            actions: vec![],
            needs_user: None,
            steps_for_user: vec![],
            tips: vec![],
            os_limit: false,
            user: None,
            stopped: false,
            details: String::new(),
            steps_reason: None,
        };
        save_report(&dir, &rep("2026-11-27T15:04:05Z-ab12")).unwrap();
        save_report(&dir, &rep("2026-11-28T09:00:00Z-0001")).unwrap();
        assert_eq!(load_report(&dir, "2026-11-27T15:04:05Z-ab12").unwrap().run_id, "2026-11-27T15:04:05Z-ab12");
        assert!(load_report(&dir, "nope").is_err());
        let h: Vec<_> = history(&dir, 10, |_| true).into_iter().map(|r| r.run_id).collect();
        assert_eq!(h, ["2026-11-28T09:00:00Z-0001", "2026-11-27T15:04:05Z-ab12"]);
        assert_eq!(history(&dir, 10, |r| r.run_id.starts_with("2026-11-27")).len(), 1);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// The chat gets one line when Autoheal can fix it, two sentences otherwise; the rest goes to `details`, a closing
    /// question stays, and a yes/no question is never cut.
    #[test]
    fn long_answers_split_into_a_line_and_details() {
        use super::*;
        assert_eq!(sentences("It uses 3.5 GB, e.g. photos. Done! Next?"), ["It uses 3.5 GB, e.g. photos.", "Done!", "Next?"]);
        let long = "Firefox works again. The helper that starts snap apps had lost a security permission. I reinstalled it.";
        assert_eq!(fit(long, true), ("Firefox works again.".into(), "The helper that starts snap apps had lost a security permission. I reinstalled it.".into()));
        let steps = "The mouse is switched off. Its batteries may be empty. It was last seen an hour ago. Tell me what you see after these steps?";
        assert_eq!(fit(steps, false), ("The mouse is switched off. Its batteries may be empty. Tell me what you see after these steps?".into(), "It was last seen an hour ago.".into()));
        assert_eq!(fit("Short.", true), ("Short.".into(), String::new()));
        // The follow-up line stays in the user's language too.
        let q = i18n::tr(FOLLOW_Q, "it");
        let it = format!("La batteria è scarica. Il caricatore non è collegato. Ieri era al 90%. {q}");
        assert_eq!(fit(&it, false), (format!("La batteria è scarica. Il caricatore non è collegato. {q}"), "Ieri era al 90%.".into()));
        let mut r = failed_report("internet", long);
        r.status = Status::Fixed;
        r.fit();
        assert_eq!((r.summary.as_str(), r.details.starts_with("The helper")), ("Firefox works again.", true));
        let q = "Firefox is damaged. Reinstall it? About 1 minute, needs the internet.";
        let mut o = failed_report("freeform", q);
        o.needs_user = Some(NeedsUser { router: None, kind: "confirm_action".into(), ssid: None, query: None, prompt: q.into(), options: vec![] });
        o.fit();
        assert_eq!((o.summary.as_str(), o.details.as_str()), (q, ""), "the offer's question is the line");
        let mut v = serde_json::to_value(&r).unwrap();
        v["summary"] = serde_json::json!(long);
        v["agent"] = serde_json::json!({"steps": 3});
        fit_json(&mut v);
        assert_eq!((v["summary"].as_str(), v["agent"]["steps"].as_u64()), (Some("Firefox works again."), Some(3)));
    }

    #[test]
    fn runs_are_visible_to_their_user_and_admins() {
        let mut r = super::failed_report("internet", "x");
        assert!(r.visible_to(Some("S-1-5-21-1")), "the service's own runs are everyone's");
        r.user = Some("S-1-5-21-1".into());
        assert!(r.visible_to(Some("S-1-5-21-1")) && r.visible_to(None));
        assert!(!r.visible_to(Some("S-1-5-21-2")), "another user's run");
    }

    #[test]
    fn a_yes_answers_only_the_question_asked() {
        let dir = std::env::temp_dir().join(format!("autoheal-pending-{}", std::process::id()));
        let (a, b) = (Some("S-1-5-21-1"), Some("S-1-5-21-2"));
        let none = &serde_json::Value::Null;
        super::ask_in(&dir, "confirm_data_loss", "Delete the old backups?", a, none);
        assert_eq!(super::take_in(&dir, "confirm_data_loss", a).map(|(q, _)| q).as_deref(), Some("Delete the old backups?"));
        assert_eq!(super::take_in(&dir, "confirm_data_loss", a), None, "one answer per question");
        super::ask_in(&dir, "confirm_data_loss", "Delete the old backups?", a, none);
        assert_eq!(super::take_in(&dir, "confirm_data_loss", b), None, "another user can't answer it");
        assert_eq!(super::take_in(&dir, "confirm_close_app", a), None, "nor a question of another kind");
        let offer = serde_json::json!({"browser": "Google Chrome"});
        super::ask_in(&dir, "confirm_allow_site_media", "Allow it?", a, &offer);
        assert_eq!(super::peek_in(&dir, "confirm_allow_site_media", b), None, "another user can't read it");
        assert_eq!(super::peek_in(&dir, "confirm_allow_site_media", a), Some(("Allow it?".into(), offer.clone())), "a peek leaves it pending");
        assert_eq!(super::take_in(&dir, "confirm_allow_site_media", a), Some(("Allow it?".into(), offer)), "what the yes does is kept with the question");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
