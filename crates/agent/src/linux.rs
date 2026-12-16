//! The real Linux computer as an agent `Machine` (the counterpart of win.rs): the Linux engine's probes and fixes as
//! typed tools, bash through `shfilter` (run without a shell when it is one plain command), and one journal for the
//! whole agent run (internet rules included) so `autoheal rollback <run_id>` undoes everything.
//!
//! Seam with the Linux engine: `linux::PROBES`/`linux::FIXES` (internet) for run_probes/apply_fix, and
//! `linux::dispatch("fix", {category})` for every other category: whatever the engine has answers, a category it lacks
//! answers `failed` without changing anything, which hands the problem to the fix model.

use crate::agent::{Machine, Os, Outcome};
use autoheal_core::engine::{Engine, FixOutcome, Progress};
use autoheal_core::journal::{EntryStatus, Journal, Undo};
use autoheal_core::linux::{self, Ctx, fixes::FIXES, probes::PROBES};
use autoheal_core::{Action, ActionStatus, Finding, NeedsUser, Report, Status};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub struct LinuxMachine<'p> {
    pub run_id: String,
    pub journal: Journal,
    ctx: Ctx,
    iface: Option<String>,
    /// Rules reports and agent actions, for the saved report.
    pub actions: Vec<Action>,
    pub findings: Vec<Finding>,
    /// Plain-language progress for the GUI (never commands).
    pub progress: Option<Progress<'p>>,
    /// The GUI that asked, for the `ui` tool; Linux has no accessibility layer yet, so it stays unused.
    pub ui: Option<crate::ui::Bridge<'p>>,
    /// Rules runs of other categories keep their own journals; `rollback` undoes those too.
    sub_runs: Vec<String>,
}

const SH_TIMEOUT: Duration = Duration::from_secs(60);
const OUTPUT_MAX: usize = 4000;
/// Output parsed here, not shown to the model: whole (apt's simulation of 500 upgrades is ~130 KB), bounded only
/// against a runaway command. A cut is marked, so readers that need the end (apt's summary) see it missing.
const READ_MAX: usize = 16 << 20;
const HOSTS: &str = "/etc/hosts";
const PATH: &str = "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";

impl LinuxMachine<'_> {
    pub fn new(iface: Option<String>) -> Result<Self, String> {
        linux::secure_data_dir()?;
        let run_id = autoheal_core::new_run_id();
        let journal = Journal::new(&run_id, Some(autoheal_core::data_dir().join("journal")));
        Ok(LinuxMachine { run_id, journal, ctx: Ctx::new(iface.clone(), HashMap::new()), iface, actions: vec![], findings: vec![], progress: None, ui: None, sub_runs: vec![] })
    }

    fn say(&mut self, step: &str) {
        if let Some(p) = self.progress.as_mut() {
            p(step, None);
        }
    }

    /// Every probe in layer order without stopping (later probes read state earlier ones set).
    fn walk(&mut self) -> Vec<(&'static str, Vec<Finding>)> {
        PROBES.iter().map(|p| (p.name, (p.run)(&mut self.ctx))).collect()
    }

    /// Records `undo`, runs `apply`, and marks the entry; the action goes into the report.
    fn journaled(&mut self, fix: &str, undo: Undo, apply: impl FnOnce() -> Result<String, String>) -> Value {
        let id = match self.journal.record(fix, undo) {
            Ok(id) => id,
            Err(e) => return json!({"outcome": "failed", "summary": format!("Could not save the undo record, so nothing was changed ({e}).")}),
        };
        let r = apply();
        self.journal.mark(&id, if r.is_ok() { EntryStatus::Applied } else { EntryStatus::Failed });
        let (status, summary) = match r {
            Ok(s) => (ActionStatus::Applied, s),
            Err(e) => (ActionStatus::Failed, e),
        };
        self.actions.push(Action { fix: fix.into(), status, journal_id: Some(id.clone()), summary: summary.clone() });
        json!({"outcome": if status == ActionStatus::Applied { "applied" } else { "failed" }, "summary": summary, "journal_id": id})
    }

    /// `app_media_access`'s argv (`media`), as the console user (the Flatpak permission store is theirs): `flatpak`
    /// reads, and `@allow-camera APP_ID OLD`, journaled with the argv that puts the old entry back (or removes it).
    fn media_exec(&mut self, s: &linux::session::Session, a: &[String]) -> Result<String, String> {
        let user = |cmd: &[String]| s.argv(&cmd.iter().map(String::as_str).collect::<Vec<_>>(), 15, true);
        match (a[0].as_str(), a.get(1).map(String::as_str)) {
            ("flatpak", Some("list" | "permission-show")) => run_checked(&user(a), Duration::from_secs(20)),
            ("@allow-camera", Some(id)) if crate::repair::valid_name(crate::repair::Manager::Flatpak, id) => {
                let old = a.get(2).map(String::as_str).filter(|o| ["yes", "no", "ask"].contains(o));
                let (set, undo) = (user(&crate::media::flatpak_camera_argv(id, Some("yes"))[..]), user(&crate::media::flatpak_camera_argv(id, old)[..]));
                let r = self.journaled("app_media_access", Undo::Exec { cmds: vec![undo] }, || run_checked(&set, Duration::from_secs(20)).map(|_| "Allowed the app to use the camera.".into()));
                if r["outcome"] == "applied" { Ok(String::new()) } else { Err(r["summary"].as_str().unwrap_or("").into()) }
            }
            _ => Err(a[0].clone()),
        }
    }

    /// An engine fix after the probes it acts on; reported like the engine reports it. One that may undo the user's
    /// own setting only asks (the yes goes to the internet rules).
    fn apply_fix(&mut self, name: &str) -> Value {
        let Some(fix) = FIXES.iter().find(|f| f.name == name) else { return json!({"error": format!("unknown fix {name}")}) };
        let found: Vec<Finding> = self.walk().into_iter().flat_map(|(_, f)| f).collect();
        let before = self.journal.entries.len();
        let outcome = crate::gated(&linux::rules(), fix, &found, &mut self.ctx, &mut self.journal);
        let ids: Vec<String> = self.journal.entries[before..].iter().map(|e| e.journal_id.clone()).collect();
        let failed = matches!(outcome, FixOutcome::Failed(_));
        for id in &ids {
            self.journal.mark(id, if failed { EntryStatus::Failed } else { EntryStatus::Applied });
        }
        let mut ask = Value::Null;
        let (kind, summary, status) = match outcome {
            FixOutcome::Applied(s) => ("applied", s, ActionStatus::Applied),
            FixOutcome::NeedsReboot(s) => ("needs_reboot", s, ActionStatus::Applied),
            FixOutcome::Skipped(s) => ("skipped", s, ActionStatus::Skipped),
            FixOutcome::Failed(s) => ("failed", s, ActionStatus::Failed),
            FixOutcome::NeedsUser(n) => {
                ask = json!({"kind": n.kind, "prompt": n.prompt});
                ("needs_user", n.prompt, ActionStatus::Skipped)
            }
        };
        self.actions.push(Action { fix: name.into(), status, journal_id: ids.last().cloned(), summary: summary.clone() });
        json!({"outcome": kind, "summary": summary, "needs_user": ask, "category": "internet"})
    }

    fn hosts_remove_entry(&mut self, domain: &str) -> Value {
        let d = domain.trim().trim_start_matches("*.").to_ascii_lowercase();
        if d.is_empty() || !d.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-') {
            return json!({"error": "domain must be a plain host name"});
        }
        let Ok(text) = std::fs::read_to_string(HOSTS) else { return json!({"outcome": "failed", "summary": "Could not read the hosts file."}) };
        let hit = |l: &str| {
            let code = l.split('#').next().unwrap_or("");
            code.split_whitespace().skip(1).any(|h| {
                let h = h.to_ascii_lowercase();
                h == d || h.ends_with(&format!(".{d}"))
            })
        };
        if !text.lines().any(hit) {
            return json!({"outcome": "skipped", "summary": format!("The hosts file has no entry for {d}.")});
        }
        let backup = autoheal_core::data_dir().join("backup").join(format!("hosts-{}-{}.bak", autoheal_core::file_id(&self.run_id), self.journal.entries.len()));
        if std::fs::create_dir_all(backup.parent().unwrap()).and_then(|_| std::fs::write(&backup, &text)).is_err() {
            return json!({"outcome": "failed", "summary": "Could not back up the hosts file, so it was left alone."});
        }
        let undo = Undo::File { path: HOSTS.into(), backup: backup.to_string_lossy().into() };
        self.journaled("hosts_remove_entry", undo, || {
            let out: Vec<String> = text.lines().map(|l| if hit(l) { format!("# [autoheal disabled] {l}") } else { l.to_string() }).collect();
            std::fs::write(HOSTS, out.join("\n") + "\n").map_err(|e| format!("Could not update the hosts file: {e}"))?;
            let _ = linux::exec(&["resolvectl", "flush-caches"]); // only where systemd-resolved caches names
            Ok(format!("Disabled hosts file entries for {d}."))
        })
    }

    /// Soft-blocked Bluetooth radios (rfkill: airplane mode, a Bluetooth toggle) switched back on.
    fn bluetooth_on(&mut self) -> Value {
        let radios = rfkill("bluetooth");
        if radios.is_empty() {
            return json!({"outcome": "skipped", "summary": "Linux finds no Bluetooth adapter in this computer."});
        }
        let soft: Vec<String> = radios.iter().filter(|r| r.1 && !r.2).map(|r| r.0.clone()).collect();
        if soft.is_empty() {
            let hard = radios.iter().all(|r| r.2);
            let s = if hard { "Bluetooth is switched off by a switch or key on the computer itself; the user must switch it on there." } else { "Bluetooth is already switched on." };
            return json!({"outcome": "skipped", "summary": s});
        }
        let undo = Undo::Exec { cmds: soft.iter().map(|i| vec!["rfkill".into(), "block".into(), i.clone()]).collect() };
        self.journaled("bluetooth_on", undo, || {
            for i in &soft {
                linux::exec(&["rfkill", "unblock", i])?;
            }
            Ok("Switched Bluetooth on.".into())
        })
    }

    /// Automatic time (NTP) on, so the clock is set from the internet.
    fn resync_clock(&mut self) -> Value {
        match linux::exec(&["timedatectl", "show", "-p", "NTP", "--value"]).map(|s| s.trim() == "yes") {
            Err(e) => json!({"outcome": "failed", "summary": format!("Could not read the clock settings ({e}).")}),
            Ok(true) => json!({"outcome": "skipped", "summary": "Automatic time is already on."}),
            Ok(false) => self.journaled("resync_clock", Undo::Exec { cmds: vec![vec!["timedatectl".into(), "set-ntp".into(), "false".into()]] }, || {
                linux::exec(&["timedatectl", "set-ntp", "true"]).map(|_| "Turned on automatic time, so the clock is set from the internet.".into())
            }),
        }
    }

    /// A privileged repair (`repair`): without the user's yes (`agreed`, set only by the service) it checks and asks;
    /// with it, the undo is journaled first, the fixed argv lists run as root (no shell), and the app is launched as the
    /// signed-in user to see that it starts.
    fn repair(&mut self, name: &str, args: &Value) -> Value {
        // Lab mode: NetworkManager carries the remote session.
        if name == "restart_service" && self.iface.is_some() && args["unit"].as_str().is_some_and(|u| u.to_ascii_lowercase().starts_with("networkmanager")) {
            return json!({"outcome": "refused", "summary": "Not on this computer: NetworkManager carries the remote session."});
        }
        let p = match crate::repair::plan(name, args, &mut |a: &[String]| run_checked(a, CHECK_TIMEOUT)) {
            Ok(p) => p,
            Err(e) => return json!({"outcome": "refused", "summary": e}),
        };
        if args["agreed"] != true {
            return crate::repair::offer(&p, crate::repair::after_name(args));
        }
        self.say(crate::tool_step(name));
        let journal_id = match &p.undo {
            crate::repair::Undo::Cmds(c) => match self.journal.record(p.tool, Undo::Exec { cmds: c.clone() }) {
                Ok(id) => Some(id),
                Err(e) => return json!({"outcome": "failed", "summary": format!("Could not save the undo record, so nothing was changed ({e}).")}),
            },
            _ => None,
        };
        let session = self.ctx.session();
        let mut as_user = |a: &[String]| match &session {
            Some(s) => run_checked(&s.argv(&a.iter().map(String::as_str).collect::<Vec<_>>(), 60, true), Duration::from_secs(65)),
            None => Err("nobody is signed in to try it".into()),
        };
        let d = crate::repair::apply(&p, &mut |a: &[String]| run_checked(a, REPAIR_TIMEOUT), &mut as_user);
        if let Some(id) = &journal_id {
            self.journal.mark(id, if d.ok { EntryStatus::Applied } else { EntryStatus::Failed });
        }
        let status = if d.ok { ActionStatus::Applied } else { ActionStatus::Failed };
        self.actions.push(Action { fix: p.tool.into(), status, journal_id: journal_id.clone(), summary: d.summary.clone() });
        json!({"outcome": if d.unsure { "unsure" } else if d.ok { "applied" } else { "failed" }, "summary": d.summary, "details": d.details, "verified": d.verified, "journal_id": journal_id})
    }

    /// Saved like an engine run, so history and `autoheal rollback <run_id>` work.
    pub fn report(&self, o: &Outcome) -> Report {
        let r = self.result(o);
        let _ = autoheal_core::save_report(&autoheal_core::reports_dir(), &r);
        r
    }

    /// The run's result without saving it to history.
    pub fn result(&self, o: &Outcome) -> Report {
        let status = match o.status.as_str() {
            "fixed" => Status::Fixed,
            "healthy" => Status::Healthy,
            "not_your_fault" => Status::NotYourFault,
            "needs_user" => Status::NeedsUser,
            "needs_reboot" => Status::NeedsReboot,
            _ => Status::Failed,
        };
        let needs_user = o.needs_user.as_ref().and_then(|v| serde_json::from_value::<NeedsUser>(v.clone()).ok());
        Report {
            run_id: self.run_id.clone(),
            category: o.category.clone(),
            status,
            summary: o.summary.clone(),
            root_cause: o.root_cause.clone(),
            findings: self.findings.clone(),
            actions: self.actions.clone(),
            needs_user,
            steps_for_user: o.steps_for_user.clone(),
            tips: o.tips.clone(),
            os_limit: o.os_limit,
            user: None,
            stopped: false,
            details: o.details.clone(),
            steps_reason: o.steps_reason.clone(),
        }
    }
}

/// rfkill radios of a type from sysfs: (index, soft-blocked, hard-blocked).
fn rfkill(kind: &str) -> Vec<(String, bool, bool)> {
    let read = |p: &Path, f: &str| std::fs::read_to_string(p.join(f)).unwrap_or_default().trim().to_string();
    let mut v: Vec<(String, bool, bool)> = std::fs::read_dir("/sys/class/rfkill")
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| read(&e.path(), "type") == kind)
        .filter_map(|e| Some((e.file_name().to_str()?.strip_prefix("rfkill")?.to_string(), read(&e.path(), "soft") == "1", read(&e.path(), "hard") == "1")))
        .collect();
    v.sort();
    v
}

/// Batteries and chargers as the kernel reports them (/sys/class/power_supply).
pub fn battery_report(dir: &Path) -> Value {
    let read = |p: &Path, f: &str| std::fs::read_to_string(p.join(f)).ok().map(|s| s.trim().to_string());
    let (mut batteries, mut plugged) = (vec![], None);
    let mut entries: Vec<_> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).collect();
    entries.sort();
    for p in entries {
        match read(&p, "type").as_deref() {
            Some("Battery") => {
                let num = |f: &str| read(&p, f).and_then(|s| s.parse::<f64>().ok());
                let full = num("energy_full").or_else(|| num("charge_full"));
                let design = num("energy_full_design").or_else(|| num("charge_full_design"));
                batteries.push(json!({
                    "name": p.file_name().map(|n| n.to_string_lossy().to_string()),
                    "present": read(&p, "present").map(|s| s == "1"),
                    "status": read(&p, "status"),
                    "charge_percent": num("capacity"),
                    // An incompatible or faulty battery reports impossible values, e.g. no or 0 design capacity.
                    "sensible_values": design.is_some_and(|d| d > 0.0) && full.is_some_and(|f| f > 0.0),
                    "health_percent": full.zip(design).filter(|(_, d)| *d > 0.0).map(|(f, d)| (f / d * 100.0).round()),
                    "cycle_count": num("cycle_count"),
                    "technology": read(&p, "technology"),
                    "model": read(&p, "model_name"),
                    "manufacturer": read(&p, "manufacturer"),
                }));
            }
            Some("Mains" | "USB" | "USB_C" | "USB_PD") => plugged = Some(plugged.unwrap_or(false) || read(&p, "online").as_deref() == Some("1")),
            _ => {}
        }
    }
    let summary = match batteries.len() {
        0 => "Linux finds no battery in this computer.".to_string(),
        1 => "Linux sees one battery.".to_string(),
        n => format!("Linux sees {n} batteries."),
    };
    json!({"summary": summary, "batteries": batteries, "charger_plugged_in": plugged})
}

impl Machine for LinuxMachine<'_> {
    fn history(&mut self) -> Vec<autoheal_core::Report> {
        crate::past::saved()
    }

    fn gateway(&mut self) -> Option<std::net::Ipv4Addr> {
        let out = std::process::Command::new("ip").args(["-j", "-4", "route", "show", "default"]).output().ok()?;
        autoheal_core::linux::probes::default_gateway(&serde_json::from_slice(&out.stdout).ok()?)
    }

    /// NetworkManager's metered flag of the default route's device, else a phone's gateway (`net::on_hotspot`).
    fn hotspot(&mut self) -> Option<bool> {
        let out = Command::new("ip").args(["-j", "-4", "route", "show", "default"]).output().ok()?;
        let routes: Value = serde_json::from_slice(&out.stdout).ok()?;
        let metered = linux::probes::default_route(&routes).and_then(|r| r["dev"].as_str()).and_then(|dev| {
            let o = Command::new("nmcli").env("LC_ALL", "C").args(["-t", "-g", "GENERAL.METERED", "device", "show", dev]).output().ok()?;
            autoheal_core::net::nm_metered(&String::from_utf8_lossy(&o.stdout))
        });
        autoheal_core::net::on_hotspot(metered, linux::probes::default_gateway(&routes))
    }

    fn os(&self) -> Os {
        Os::Linux
    }

    fn tools(&self) -> Vec<Value> {
        crate::linux_tools()
    }

    fn run_rules(&mut self, category: &str, fix: bool) -> Value {
        self.say("Running Autoheal's standard checks");
        if category != "internet" {
            return match linux::dispatch(if fix { "fix" } else { "diagnose" }, &json!({"category": category, "iface": self.iface}), &mut |_, _| {}) {
                Ok(v) => {
                    self.sub_runs.extend(v["run_id"].as_str().map(String::from));
                    v
                }
                Err(e) => json!({"category": category, "status": "failed", "summary": e, "findings": [], "actions": []}),
            };
        }
        // In-process with this run's journal: one rollback covers rules and agent changes.
        let rules = linux::rules();
        let e = Engine { rules: &rules, probes: PROBES, fixes: FIXES };
        let r = if fix { e.fix(&mut self.ctx, &self.run_id.clone(), &mut self.journal, &mut |_, _| {}) } else { e.report_diagnosis(&mut self.ctx, &self.run_id.clone(), &mut |_, _| {}) };
        if self.findings.is_empty() {
            self.findings = r.findings.clone();
        }
        self.actions.extend(r.actions.clone());
        serde_json::to_value(r).unwrap_or_default()
    }

    fn call(&mut self, name: &str, args: &Value) -> Value {
        let step = match name {
            "run_probes" => "Checking the network step by step".to_string(),
            "apply_fix" => FIXES.iter().find(|f| Some(f.name) == args["name"].as_str()).map_or("Applying a repair".into(), |f| f.description.to_string()),
            _ => crate::tool_step(name).to_string(),
        };
        self.say(&step);
        match name {
            crate::space::FIND | crate::space::TRASH => crate::space::os_call(self.os(), name, args, &mut self.journal, &mut self.actions),
            "find_deleted" | "restore_deleted" => {
                let progress = &mut self.progress;
                crate::recover::os_call(name, args, &mut self.journal, &mut self.actions, &mut |s, n| {
                    if let Some(p) = progress.as_mut() {
                        p(s, n);
                    }
                })
            }
            "run_probes" => {
                let want: Vec<String> = serde_json::from_value(args["names"].clone()).unwrap_or_default();
                let all = self.walk();
                json!(all.into_iter().filter(|(n, _)| want.is_empty() || want.iter().any(|w| w == n)).map(|(n, f)| json!({"probe": n, "findings": f})).collect::<Vec<_>>())
            }
            "apply_fix" => self.apply_fix(args["name"].as_str().unwrap_or("")),
            "hosts_remove_entry" => self.hosts_remove_entry(args["domain"].as_str().unwrap_or("")),
            "battery_report" => battery_report(Path::new("/sys/class/power_supply")),
            "bluetooth_on" => self.bluetooth_on(),
            "resync_clock" => self.resync_clock(),
            "reinstall_package" | "repair_package_system" | "restart_service" => self.repair(name, args),
            "check_updates" => crate::updates::report(&update_state()),
            crate::uptodate::TOOL => crate::uptodate::report(
                &crate::uptodate::linux_facts(&mut |a: &[String]| run_checked(a, CHECK_TIMEOUT), &|p: &str| std::fs::read_to_string(p).ok(), &|p: &str| std::fs::read(p).ok()),
                crate::updates::today(),
            ),
            "watch_connection" => crate::watch_call(args, || autoheal_core::watch::start(autoheal_core::run_user())),
            "watch_result" => crate::watch_result(),
            "wifi_speed" => linux::dispatch("diagnose", &crate::speed_request(&self.iface), &mut |_, _| {}).unwrap_or_else(|e| json!({"error": e})),
            "start_updates" => {
                let agreed = args["agreed"] == true;
                if agreed {
                    self.say(crate::tool_step(name));
                }
                let r = crate::updates::start(Os::Linux, &update_state(), args, &mut |a: &[String]| run_checked(a, UPDATE_TIMEOUT));
                if agreed {
                    let status = if r["outcome"] == "applied" { ActionStatus::Applied } else { ActionStatus::Failed };
                    self.actions.push(Action { fix: "start_updates".into(), status, journal_id: None, summary: r["summary"].as_str().unwrap_or("").into() });
                }
                r
            }
            "close_app" => {
                if args["agreed"] == true {
                    self.say(crate::tool_step(name));
                }
                let Some(s) = self.ctx.session() else { return json!({"outcome": "refused", "summary": "Nobody is signed in at the screen."}) };
                // As the console user: their own processes only; SIGTERM asks the app to close, SIGKILL force quits.
                let mut exec = |a: &[String]| {
                    let rest: Vec<&str> = a[1..].iter().map(String::as_str).collect();
                    let cmd: Vec<&str> = match a[0].as_str() {
                        "@list" => vec!["ps", "x", "-o", "pid=,comm="],
                        "@close" => [&["kill", "-TERM"], &rest[1..]].concat(),
                        "@kill" => [&["kill", "-KILL"], &rest[..]].concat(),
                        _ => return Err(a[0].clone()),
                    };
                    let out = run_checked(&s.argv(&cmd, 15, true), Duration::from_secs(20));
                    if a[0] == "@list" { out.map(|o| full_names(&o, |pid| std::fs::read(format!("/proc/{pid}/cmdline")).ok())) } else { out }
                };
                let r = crate::repair::close_app(args, &mut exec, Duration::from_secs(1));
                if args["agreed"] == true {
                    let status = if r["outcome"] == "applied" { ActionStatus::Applied } else { ActionStatus::Failed };
                    self.actions.push(Action { fix: "close_app".into(), status, journal_id: None, summary: r["summary"].as_str().unwrap_or("").into() });
                }
                r
            }
            "open_app" => {
                let Some(s) = self.ctx.session() else { return json!({"outcome": "refused", "summary": "Nobody is signed in at the screen."}) };
                let r = crate::repair::open_app(args, &mut |a: &[String]| launch(&s, a));
                if r["outcome"] == "applied" {
                    self.actions.push(Action { fix: "open_app".into(), status: ActionStatus::Applied, journal_id: None, summary: r["summary"].as_str().unwrap_or("").into() });
                }
                r
            }
            // Packages read as root, the default browser as the console user (`appinfo::linux_facts`).
            "app_info" => {
                let s = self.ctx.session();
                crate::appinfo::app_info(args, &mut |a: &[String]| match (a[0].as_str(), a.get(1)) {
                    ("@app-info", Some(n)) => {
                        let home = s.as_ref().map_or(String::new(), |s| s.home.clone());
                        let mut root = |c: &[&str]| run_checked(&c.iter().map(|x| x.to_string()).collect::<Vec<_>>(), Duration::from_secs(20));
                        let mut user = |c: &[&str]| match &s {
                            Some(s) => run_checked(&s.argv(c, 15, true), Duration::from_secs(20)),
                            None => Err("nobody is signed in".into()),
                        };
                        Ok(crate::appinfo::linux_facts(n, &home, &mut root, &mut user).to_string())
                    }
                    _ => Err(a[0].clone()),
                }, crate::updates::today())
            }
            "app_media_access" => {
                if args["agreed"] == true {
                    self.say(crate::tool_step(name));
                }
                let Some(s) = self.ctx.session() else { return json!({"outcome": "refused", "summary": "Nobody is signed in at the screen."}) };
                crate::media::app_media_access(Os::Linux, args, &mut |a: &[String]| self.media_exec(&s, a), Duration::ZERO)
            }
            _ => json!({"error": format!("unknown tool {name}")}),
        }
    }

    /// Bash already approved by filter and judge (named for the trait it shares with Windows).
    fn powershell(&mut self, script: &str, undo: Option<&str>) -> Value {
        self.say(if undo.is_some() { "Changing a setting (it can be undone)" } else { "Looking more closely at this computer's settings" });
        let argv = self.argv(script);
        match undo {
            Some(u) => {
                let (undo, mut out) = (self.argv(u), String::new());
                let r = self.journaled("shell", Undo::Exec { cmds: vec![undo] }, || {
                    let (code, text) = run_sh(&argv);
                    out = text;
                    if code == 0 { Ok("Changed a setting.".into()) } else { Err(format!("exit {code}")) }
                });
                json!({"outcome": r["outcome"], "output": out, "journal_id": r["journal_id"]})
            }
            None => {
                let (code, out) = run_sh(&argv);
                json!({"exit": code, "output": out})
            }
        }
    }

    fn name_change(&mut self, summary: &str) {
        if let Some(a) = self.actions.last_mut().filter(|a| a.fix == "shell") {
            a.summary = summary.into();
        }
    }

    fn rollback(&mut self) -> Value {
        use autoheal_core::engine::Host;
        let mut errors = vec![];
        for e in self.journal.undoable() {
            match self.ctx.undo(&e.undo) {
                Ok(()) => self.journal.mark(&e.journal_id, EntryStatus::RolledBack),
                Err(err) => errors.push(format!("{}: {err}", e.journal_id)),
            }
        }
        for a in &mut self.actions {
            if self.journal.entries.iter().any(|e| Some(&e.journal_id) == a.journal_id.as_ref() && e.status == EntryStatus::RolledBack) {
                a.status = ActionStatus::RolledBack;
            }
        }
        for id in std::mem::take(&mut self.sub_runs) {
            // Err = no journal, nothing changed.
            let _ = linux::rollback(&id);
        }
        json!({"rolled_back": errors.is_empty(), "errors": errors})
    }

    fn undo_run(&mut self, run_id: &str, summary: &str) -> bool {
        let ok = crate::agent::all_undone(linux::rollback(run_id));
        self.actions.push(Action { fix: crate::agent::UNDO_TOOL.into(), status: if ok { ActionStatus::Applied } else { ActionStatus::Failed }, journal_id: None, summary: summary.into() });
        ok
    }
}

impl LinuxMachine<'_> {
    /// How a script runs. Audio tools (pactl, wpctl) need the signed-in user's sound server and `systemctl --user` their
    /// service manager (PipeWire, WirePlumber): such a script runs as the desktop session's user, in that session (the
    /// undo too).
    fn argv(&mut self, script: &str) -> Vec<String> {
        let a = sh_argv(script);
        match self.ctx.session().filter(|_| in_session(script)) {
            Some(s) => s.argv(&a.iter().map(String::as_str).collect::<Vec<_>>(), SH_TIMEOUT.as_secs() as u32 - 5, true),
            None => a,
        }
    }
}

/// The script talks to the signed-in user's own sound server or service manager.
fn in_session(script: &str) -> bool {
    script.contains("pactl") || script.contains("wpctl") || script.contains("systemctl --user")
}

/// One plain command runs as argv; anything with shell syntax through bash without profile or rc files.
fn sh_argv(script: &str) -> Vec<String> {
    crate::shfilter::argv(script).unwrap_or_else(|| ["bash", "--noprofile", "--norc", "-c", script].map(String::from).to_vec())
}

/// How long a repair's reads and checks may take, and the repair itself (a snap download).
const CHECK_TIMEOUT: Duration = Duration::from_secs(30);
const REPAIR_TIMEOUT: Duration = Duration::from_secs(15 * 60);

/// apt-get update and upgrade of everything waiting (a Jetson's first upgrade in months is slow).
const UPDATE_TIMEOUT: Duration = Duration::from_secs(60 * 60);

/// apt's state: reads only, each command bounded by CHECK_TIMEOUT.
fn update_state() -> crate::updates::State {
    let modified = |p: &Path| std::fs::metadata(p).ok()?.modified().ok();
    let age = |p: &str| {
        let newest = match std::fs::read_dir(p) {
            Ok(d) => d.filter_map(|e| modified(&e.ok()?.path())).max(),
            Err(_) => modified(Path::new(p)),
        };
        newest?.elapsed().ok().map(|d| d.as_secs() / 86_400)
    };
    crate::updates::linux_state(&mut |a: &[String]| run_checked(a, CHECK_TIMEOUT), &crate::updates::read_log, &age, crate::updates::today())
}

/// `ps -o comm=` lines with the kernel's 15-character names (gnome-calculato) made whole from argv[0] of `cmdline`
/// (pid's /proc/PID/cmdline), so "calculator" and "gnome-calculator" find the app.
fn full_names(out: &str, cmdline: impl Fn(&str) -> Option<Vec<u8>>) -> String {
    out.lines()
        .map(|l| {
            let Some((pid, comm)) = l.trim().split_once(' ').map(|(p, c)| (p, c.trim())) else { return l.to_string() };
            let argv0 = cmdline(pid).map(|c| String::from_utf8_lossy(c.split(|&b| b == 0).next().unwrap_or(&[])).into_owned());
            match argv0.as_deref().and_then(|a| a.rsplit('/').next()).filter(|b| comm.len() == 15 && b.starts_with(comm)) {
                Some(full) => format!("{pid} {full}"),
                None => l.to_string(),
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// `run_for` as Ok(output) on exit 0, Err(output) otherwise; the output whole, for parsing.
/// `open_app`'s `@launch NAME`: the menu app with that name (`repair::desktop_names`, `best_app`) in the system's, the
/// snaps' and Flatpak's and the user's own application folders, started as the console user in their session (`gio
/// launch`, else `gtk-launch`). Output goes nowhere: the app outlives the launcher and must not hold our pipe open.
fn launch(s: &linux::session::Session, a: &[String]) -> Result<String, String> {
    let [l, name] = a else { return Err(a.first().cloned().unwrap_or_default()) };
    if l != "@launch" || !crate::repair::valid_app_name(name) {
        return Err(l.clone());
    }
    let dirs = ["/usr/share/applications", "/usr/local/share/applications", "/var/lib/snapd/desktop/applications", "/var/lib/flatpak/exports/share/applications"]
        .map(String::from)
        .into_iter()
        .chain([format!("{}/.local/share/applications", s.home), format!("{}/.local/share/flatpak/exports/share/applications", s.home)]);
    let apps: Vec<(String, Vec<String>)> = dirs
        .flat_map(|d| std::fs::read_dir(d).into_iter().flatten().flatten().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|e| e == "desktop") && std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.len() < 1 << 20))
        .filter_map(|p| crate::repair::desktop_names(&std::fs::read_to_string(&p).ok()?).map(|n| (p.to_string_lossy().into_owned(), n)))
        .collect();
    let path = crate::repair::best_app(&apps, name).ok_or_else(|| format!("not found: {name}"))?;
    let id = Path::new(path).file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
    let quiet = |cmd: &[&str]| {
        let argv = s.argv(cmd, 15, true);
        Command::new(&argv[0]).args(&argv[1..]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status()
    };
    match quiet(&["gio", "launch", path]) {
        Ok(st) if st.success() => Ok(String::new()),
        _ => match quiet(&["gtk-launch", id.as_str()]) {
            Ok(st) if st.success() => Ok(String::new()),
            Ok(st) => Err(format!("gtk-launch {id}: {st}")),
            Err(e) => Err(format!("gtk-launch: {e}")),
        },
    }
}

fn run_checked(argv: &[String], limit: Duration) -> Result<String, String> {
    match run_for(argv, limit, READ_MAX) {
        (0, out) => Ok(out),
        (code, out) => Err(format!("{} exit {code}: {}", argv[0], out.chars().take(300).collect::<String>())),
    }
}

fn run_sh(argv: &[String]) -> (i32, String) {
    run_for(argv, SH_TIMEOUT, OUTPUT_MAX)
}

/// Runs with a scrubbed environment, from an empty root-only directory (a relative path reaches nothing), in its own
/// process group killed whole after `limit`; stdout+stderr as text (cut after `max` chars). apt never asks anything.
fn run_for(argv: &[String], limit: Duration, max: usize) -> (i32, String) {
    let dir = autoheal_core::data_dir().join("agent");
    let empty = dir.join("empty");
    let _ = std::fs::create_dir_all(&empty);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
    let out_path = dir.join(format!("sh-{}-{nanos}.out", std::process::id()));
    // Root-only file: a command run as the session user writes through the descriptor it inherits.
    let Ok(out_file) = std::fs::File::create(&out_path) else { return (-1, "could not create the output file".into()) };
    let mut cmd = Command::new(&argv[0]);
    cmd.args(&argv[1..]).env_clear().env("PATH", PATH).env("LC_ALL", "C").env("HOME", &empty).env("DEBIAN_FRONTEND", "noninteractive").current_dir(&empty).process_group(0);
    if argv[0] == "timeout" {
        cmd.current_dir("/"); // runs as the session user, who can't enter the root-only directory
    }
    let child = cmd.stdin(Stdio::null()).stdout(out_file.try_clone().map(Stdio::from).unwrap_or(Stdio::null())).stderr(Stdio::from(out_file)).spawn();
    let r = finish(child, &out_path, limit, max);
    let _ = std::fs::remove_file(&out_path);
    r
}

/// Waits up to `limit`, killing the whole process group after it; the output from `out`.
fn finish(child: std::io::Result<std::process::Child>, out: &Path, limit: Duration, max: usize) -> (i32, String) {
    let mut c = match child {
        Err(e) => return (-1, e.to_string()),
        Ok(c) => c,
    };
    let t = Instant::now();
    let code = loop {
        match c.try_wait() {
            Ok(Some(s)) => break s.code().unwrap_or(-1),
            Ok(None) if t.elapsed() < limit => std::thread::sleep(Duration::from_millis(200)),
            _ => {
                let _ = c.kill();
                let _ = c.wait();
                break -2;
            }
        }
    };
    // Whatever it left running in the background goes too (the group id stays taken while any member lives).
    let _ = Command::new("kill").args(["-KILL", "--", &format!("-{}", c.id())]).env_clear().env("PATH", PATH).stderr(Stdio::null()).status();
    let mut bytes = vec![];
    let _ = std::fs::File::open(out).map(|f| std::io::Read::read_to_end(&mut std::io::Read::take(f, max as u64 * 4 + 4), &mut bytes));
    let mut text = String::from_utf8_lossy(&bytes).trim().to_string();
    if code == -2 {
        text.push_str(&format!("\n[stopped: took longer than {} seconds]", limit.as_secs()));
    }
    if text.chars().nth(max).is_some() {
        let cut: String = text.chars().take(max).collect();
        text = format!("{cut}\n[output truncated]");
    }
    (code, text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_names_undo_the_15_char_comm() {
        let cmd = |pid: &str| match pid {
            "7" => Some(b"/usr/bin/gnome-calculator\0--x\0".to_vec()),
            "8" => Some(b"/usr/bin/other-name-entirely\0".to_vec()),
            _ => None,
        };
        assert_eq!(full_names(" 7 gnome-calculato\n 8 gnome-calculato\n 9 gedit\n", cmd), "7 gnome-calculator\n 8 gnome-calculato\n 9 gedit");
    }

    #[test]
    fn battery_report_reads_sysfs() {
        let d = std::env::temp_dir().join(format!("autoheal-bat-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        for (f, v) in [("BAT0/type", "Battery"), ("BAT0/present", "1"), ("BAT0/status", "Discharging"), ("BAT0/capacity", "54"), ("BAT0/energy_full", "40000000"), ("BAT0/energy_full_design", "50000000"), ("AC/type", "Mains"), ("AC/online", "0")] {
            std::fs::create_dir_all(d.join(f).parent().unwrap()).unwrap();
            std::fs::write(d.join(f), v).unwrap();
        }
        let r = battery_report(&d);
        assert_eq!(r["batteries"][0]["health_percent"], 80.0);
        assert_eq!(r["batteries"][0]["sensible_values"], true);
        assert_eq!(r["charger_plugged_in"], false);
        std::fs::write(d.join("BAT0/energy_full_design"), "0").unwrap();
        assert_eq!(battery_report(&d)["batteries"][0]["sensible_values"], false, "an impossible design capacity");
        let _ = std::fs::remove_dir_all(&d);
        assert_eq!(battery_report(Path::new("/nonexistent"))["summary"], "Linux finds no battery in this computer.");
    }

    #[test]
    fn shell_runs_scrubbed_with_a_timeout_and_argv() {
        let tmp = crate::test_data();
        assert_eq!(sh_argv("ls -l /sys"), ["ls", "-l", "/sys"]);
        assert_eq!(sh_argv("ls | head")[..4], ["bash", "--noprofile", "--norc", "-c"]);
        let (code, out) = run_sh(&sh_argv("echo \"$HOME|${LD_PRELOAD:-none}|$(pwd)\"; sleep 30 & echo started"));
        let e = tmp.join("agent/empty").display().to_string();
        assert_eq!((code, out), (0, format!("{e}|none|{e}\nstarted")), "scrubbed environment, empty working directory");
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
