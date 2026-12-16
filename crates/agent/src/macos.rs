//! The real Mac as an agent `Machine` (the counterpart of linux.rs): the macOS engine's internet probes and fixes, the
//! browsers' site permissions and the camera services as typed tools, a read-only shell (`shfilter::check_macos`: on
//! a Mac every change goes through a typed, journaled fix), and one journal for the whole agent run (internet rules
//! included) so `autoheal rollback <run_id>` undoes everything.
//!
//! Seam with the macOS engine: `macos::probes::PROBES`/`macos::fixes::FIXES` (internet) for run_probes/apply_fix, and
//! `macos::dispatch("fix", {category})` for every other category.

use crate::agent::{Machine, Os, Outcome};
use autoheal_core::browsers::{Media, origin_host};
use autoheal_core::engine::{Engine, Fix, FixOutcome, Progress};
use autoheal_core::journal::{EntryStatus, Journal};
use autoheal_core::macos::{self, Ctx, browser, camera, fixes::FIXES, probes::PROBES};
use autoheal_core::{Action, ActionStatus, Finding, NeedsUser, Report, Status};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::time::Duration;

pub struct MacMachine<'p> {
    pub run_id: String,
    pub journal: Journal,
    ctx: Ctx,
    iface: Option<String>,
    /// Rules reports and agent actions, for the saved report.
    pub actions: Vec<Action>,
    pub findings: Vec<Finding>,
    /// Plain-language progress for the GUI (never commands).
    pub progress: Option<Progress<'p>>,
    /// The GUI that asked, for the `ui` tool (None: no window to operate apps from).
    pub ui: Option<crate::ui::Bridge<'p>>,
    /// Rules runs of other categories keep their own journals; `rollback` undoes those too.
    sub_runs: Vec<String>,
}

const SH_TIMEOUT: Duration = Duration::from_secs(60);
const OUTPUT_MAX: usize = 4000;

impl MacMachine<'_> {
    pub fn new(iface: Option<String>) -> Result<Self, String> {
        macos::dispatch::secure_data_dir()?;
        let run_id = autoheal_core::new_run_id();
        let journal = Journal::new(&run_id, Some(autoheal_core::data_dir().join("journal")));
        Ok(MacMachine { run_id, journal, ctx: Ctx::new(iface.clone(), HashMap::new()), iface, actions: vec![], findings: vec![], progress: None, ui: None, sub_runs: vec![] })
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

    /// Runs one journaled change and reports it like an engine fix (action in the report, journal entries marked).
    fn outcome_of(&mut self, name: &str, run: impl FnOnce(&mut Ctx, &mut Journal) -> FixOutcome) -> Value {
        let before = self.journal.entries.len();
        let outcome = run(&mut self.ctx, &mut self.journal);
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
        json!({"outcome": kind, "summary": summary, "needs_user": ask})
    }

    /// An internet engine fix after the probes it acts on; one that may undo the user's own setting only asks (the
    /// yes goes to the internet rules).
    fn apply_fix(&mut self, name: &str) -> Value {
        let Some(fix) = FIXES.iter().find(|f| f.name == name) else { return json!({"error": format!("unknown fix {name}")}) };
        let found: Vec<Finding> = self.walk().into_iter().flat_map(|(_, f)| f).collect();
        let mut r = self.outcome_of(name, |c, j| crate::gated(&macos::rules(), fix, &found, c, j));
        r["category"] = json!("internet");
        r
    }

    /// One fix of a category's table, by name (it reads what it needs itself).
    fn category_fix(&mut self, category: &str, fixes: &[Fix<Ctx>], name: &str) -> Value {
        let Some(f) = fixes.iter().find(|f| f.name == name) else { return json!({"error": format!("unknown fix {name}")}) };
        let mut r = self.outcome_of(name, f.run);
        r["category"] = json!(category);
        r
    }

    /// The category fix for one browser and one site; a close question it must ask carries the category (audio for the
    /// microphone, camera), whose rules take the yes.
    fn allow_site_media(&mut self, args: &Value) -> Value {
        if args["allow"] == true {
            let (b, hosts, kinds) = crate::agent::allow_args(args);
            if b.is_empty() || hosts.is_empty() || kinds.is_empty() {
                return json!({"error": "allow needs browser, a website such as https://meet.google.com, and kind"});
            }
            let agreed = args["agreed"] == true;
            let mut r = self.outcome_of("allow_site_media", |_, j| browser::allow(j, &b, &hosts, &kinds, agreed));
            r["category"] = json!(if kinds == [Media::Camera] { "camera" } else { "audio" });
            return r;
        }
        let (m, category) = match args["kind"].as_str() {
            Some("microphone") => (Media::Mic, "audio"),
            Some("camera") => (Media::Camera, "camera"),
            _ => return json!({"error": "kind must be microphone or camera"}),
        };
        let Some(host) = args["origin"].as_str().and_then(origin_host) else { return json!({"error": "origin must be a website such as https://meet.google.com"}) };
        let b = args["browser"].as_str().unwrap_or("").trim().to_string();
        if b.is_empty() {
            return json!({"error": "browser is required"});
        }
        let mut r = self.outcome_of("allow_site_media", |c, j| browser::unblock(&c.answers, j, m, "allow_site_media", Some(&b), Some(&host)));
        r["category"] = json!(category);
        r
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

impl MacMachine<'_> {
    /// `reinstall_package` with Homebrew, as the signed-in user (Homebrew refuses root, and its files are theirs):
    /// without the user's yes (`agreed`, set only by the service) it checks and asks; Homebrew has no way back to the
    /// old version, which the question says.
    fn reinstall(&mut self, args: &Value) -> Value {
        if args["manager"] != "brew" {
            return json!({"outcome": "refused", "summary": "On a Mac only apps installed with Homebrew can be reinstalled by Autoheal; an App Store app is reinstalled from the App Store."});
        }
        let Some(user) = macos::session::console() else { return json!({"outcome": "refused", "summary": "Nobody is signed in at the screen."}) };
        let Some(brew) = ["/opt/homebrew/bin/brew", "/usr/local/bin/brew"].into_iter().find(|p| std::path::Path::new(p).exists()) else {
            return json!({"outcome": "refused", "summary": "Homebrew is not installed on this Mac."});
        };
        let run = |a: &[String], secs: u32| -> Result<String, String> {
            let cmd: Vec<&str> = std::iter::once("HOMEBREW_NO_AUTO_UPDATE=1").chain(a.iter().map(|x| if x == "@brew" { brew } else { x.as_str() })).collect();
            user.run(&cmd, secs)
        };
        let p = match crate::repair::plan("reinstall_package", args, &mut |a: &[String]| run(a, 60)) {
            Ok(p) => p,
            Err(e) => return json!({"outcome": "refused", "summary": e}),
        };
        if args["agreed"] != true {
            return crate::repair::offer(&p, crate::repair::after_name(args));
        }
        self.say(crate::tool_step("reinstall_package"));
        let d = crate::repair::apply(&p, &mut |a: &[String]| run(a, 15 * 60), &mut |a: &[String]| run(a, 60));
        let status = if d.ok { ActionStatus::Applied } else { ActionStatus::Failed };
        self.actions.push(Action { fix: p.tool.into(), status, journal_id: None, summary: d.summary.clone() });
        json!({"outcome": if d.unsure { "unsure" } else if d.ok { "applied" } else { "failed" }, "summary": d.summary, "details": d.details, "verified": d.verified})
    }
}

/// `ps` lines of app main programs followed by the app's names in en/it/de/ru, tab-separated (`repair::parse_procs`),
/// so "Notizen" finds Notes: CFBundleDisplayName and CFBundleName from the bundle's InfoPlist.loctable (Apple's apps)
/// or each `<lang>.lproj/InfoPlist.strings`. Only apps under /Applications and /System/Applications, which only an
/// administrator can change, and only regular files: read as root, never a path the user controls.
fn with_names(ps: &str) -> String {
    let mut seen: HashMap<String, String> = HashMap::new();
    ps.lines()
        .map(|l| {
            let bundle = l.find('/').zip(l.find(".app/Contents/MacOS/")).map(|(s, e)| &l[s..e + 4]).filter(|b| (b.starts_with("/Applications/") || b.starts_with("/System/Applications/")) && !b.contains("/../"));
            let Some(b) = bundle.filter(|_| l.find(".app/") == l.rfind(".app/")) else { return l.to_string() };
            let names = seen.entry(b.to_string()).or_insert_with(|| app_names(b).join("\t"));
            if names.is_empty() { l.to_string() } else { format!("{l}\t{names}") }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn app_names(bundle: &str) -> Vec<String> {
    let res = std::path::Path::new(bundle).join("Contents/Resources");
    let read = |f: &str| {
        let p = res.join(f);
        let file = std::fs::symlink_metadata(&p).is_ok_and(|m| m.is_file() && m.len() < 8 << 20);
        if file { std::fs::read(&p).map(|b| macos::read::plist(&b)).unwrap_or_default() } else { Value::Null }
    };
    let table = read("InfoPlist.loctable");
    let mut out: Vec<String> = vec![];
    for l in ["en", "it", "de", "ru"] {
        let d = if table.is_object() { table[l].clone() } else { read(&format!("{l}.lproj/InfoPlist.strings")) };
        for k in ["CFBundleDisplayName", "CFBundleName"] {
            if let Some(n) = d[k].as_str().map(|n| n.replace(['\t', '\n'], " ").trim().to_string()).filter(|n| !n.is_empty() && !out.contains(n)) {
                out.push(n);
            }
        }
    }
    out
}

/// The installed app (its .app path) the user calls `name`: by file name or the names it shows (`app_names`), in the
/// app folders and one folder down (Utilities, a vendor's folder).
fn installed_app(home: &str, name: &str) -> Option<String> {
    let is_app = |p: &std::path::Path| p.extension().is_some_and(|e| e == "app");
    let list = |d: &std::path::Path| std::fs::read_dir(d).into_iter().flatten().flatten().map(|e| e.path()).collect::<Vec<_>>();
    let apps: Vec<(String, Vec<String>)> = macos::tcc::app_roots(std::path::Path::new(home))
        .iter()
        .flat_map(|r| list(r))
        .flat_map(|p| if is_app(&p) { vec![p] } else if p.is_dir() { list(&p).into_iter().filter(|q| is_app(q)).collect() } else { vec![] })
        .map(|p| {
            let path = p.to_string_lossy().into_owned();
            let stem = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            let names = std::iter::once(stem).chain(app_names(&path)).collect();
            (path, names)
        })
        .collect();
    crate::repair::best_app(&apps, name).map(String::from)
}

/// `close_app`'s, `app_media_access`'s and `app_info`'s argv (`repair::close_app`, `media`), all as the console user: their own
/// processes only; osascript asks an app to quit (5 s for its answer), kill -KILL force quits; the app's bundle id
/// from its Info.plist; whether an app with a bundle id is installed; its permission from their TCC database (read-only); tccutil in their TCC domain; open -b;
/// System Settings at the device's privacy list.
fn app_exec(user: &macos::session::Session, a: &[String]) -> Result<String, String> {
    let rest: Vec<&str> = a[1..].iter().map(String::as_str).collect();
    match (a[0].as_str(), &rest[..]) {
        ("@list", _) => user.run(&["/bin/ps", "-x", "-o", "pid=,comm="], 15).map(|o| with_names(&o)),
        ("@close", [app, ..]) => user.run(&["/usr/bin/osascript", "-e", "on run argv", "-e", "with timeout of 5 seconds", "-e", "tell application (item 1 of argv) to quit", "-e", "end timeout", "-e", "end run", *app], 15),
        ("@kill", pids) if !pids.is_empty() => user.run(&[&["/bin/kill", "-KILL"], pids].concat(), 15),
        ("@bundle", [path]) if path.starts_with('/') && path.ends_with(".app") => user.run(&["/usr/bin/defaults", "read", &format!("{path}/Contents/Info"), "CFBundleIdentifier"], 15),
        ("@installed", [id]) => macos::tcc::app_path_in(&macos::tcc::app_roots(std::path::Path::new(&user.home)), id).map(|p| p.to_string_lossy().into_owned()).ok_or_else(|| format!("{id} is not installed")),
        ("@tcc", [service, id]) => {
            let service = if *service == "Camera" { macos::tcc::CAMERA } else { macos::tcc::MIC };
            let rows = macos::tcc::rows(std::path::Path::new(&format!("{}/Library/Application Support/com.apple.TCC/TCC.db", user.home)), service)?;
            Ok(rows.iter().find(|(c, _)| c.as_str() == *id).map_or("", |(_, auth)| if *auth >= 2 { "allowed" } else { "denied" }).into())
        }
        ("tccutil", ["reset", service @ ("Microphone" | "Camera"), id]) if crate::media::valid_bundle_id(id) => user.run(&["/usr/bin/tccutil", "reset", *service, *id], 15),
        ("@open", [id]) if crate::media::valid_bundle_id(id) => user.run(&["/usr/bin/open", "-b", *id], 15),
        // `open_app`: the installed app by its name or a localized one (Microsoft Teams for "teams", Rechner), else
        // whatever LaunchServices finds by that name.
        ("@launch", [name]) if crate::repair::valid_app_name(name) => match installed_app(&user.home, name) {
            Some(path) => user.run(&["/usr/bin/open", "-a", &path], 15),
            None => user.run(&["/usr/bin/open", "-a", *name], 15).map_err(|e| if e.contains("Unable to find application") { format!("not found: {name}") } else { e }),
        },
        // Privacy & Security at the device (anchors checked in SecurityPrivacyExtension on macOS 26.7; older too).
        ("@settings", [service @ ("Microphone" | "Camera")]) => user.run(&["/usr/bin/open", &format!("x-apple.systempreferences:com.apple.preference.security?Privacy_{service}")], 15),
        // `app_info`: read as the user; the login and background items as root (`sfltool dumpbtm` needs it).
        ("@app-info", [needle]) => Ok(crate::appinfo::mac_facts(needle, &user.home, &mut |c: &[&str]| user.run(c, 15), &mut |c: &[&str]| macos::session::run_for(&c.iter().map(|s| s.to_string()).collect::<Vec<_>>(), Duration::from_secs(20))).to_string()),
        _ => Err(a[0].clone()),
    }
}

/// Software Update's state, read as root: a real check (`softwareupdate --list`, network) gets 90 seconds at most.
fn update_state() -> crate::updates::State {
    let limit = |a: &[String]| Duration::from_secs(if a[0].ends_with("softwareupdate") { 90 } else { 15 });
    crate::updates::macos_state(&mut |a: &[String]| macos::session::run_for(a, limit(a)), crate::updates::today())
}

/// How a read-only script runs: one plain command as argv, anything else through bash without profile or rc files;
/// always with a clean environment (env -i), killed with its whole process group after SH_TIMEOUT.
pub fn sh_argv(script: &str) -> Vec<String> {
    let cmd = crate::shfilter::argv(script).unwrap_or_else(|| ["/bin/bash", "--noprofile", "--norc", "-c", script].map(String::from).to_vec());
    ["/usr/bin/env", "-i", "PATH=/usr/bin:/bin:/usr/sbin:/sbin", "LC_ALL=C", "LANG=C", "HOME=/var/empty"].into_iter().map(String::from).chain(cmd).collect()
}

fn run_sh(script: &str) -> Value {
    let (code, mut text) = match macos::session::run_for(&sh_argv(script), SH_TIMEOUT) {
        Ok(out) => (0, out),
        Err(e) => (1, e),
    };
    text = text.trim().to_string();
    if text.len() > OUTPUT_MAX {
        text = format!("{}\n[output truncated]", text.chars().take(OUTPUT_MAX).collect::<String>());
    }
    json!({"exit": code, "output": text})
}

/// No phone on the Mac's USB (`run_rules` "phone").
const NO_PHONE: &str = "No phone is plugged into this Mac. An iPhone only needs its cable and a tap on Trust; an Android phone needs USB debugging switched on once.";
/// The iPhone's way, before the Android steps.
const IPHONE_STEP: &str = "For an iPhone: plug it into this Mac with its cable, unlock it and tap Trust.";

impl Machine for MacMachine<'_> {
    fn os(&self) -> Os {
        Os::MacOs
    }

    fn tools(&self) -> Vec<Value> {
        crate::macos_tools()
    }

    fn ui(&mut self, req: &Value) -> Result<Value, String> {
        let r = self.ui.as_mut().ok_or("no Autoheal window to operate apps from")?(req)?;
        crate::ui::record(&mut self.journal, &mut self.actions, req, &r);
        Ok(r)
    }

    fn ui_on(&self) -> bool {
        self.ui.is_some()
    }

    fn ui_mark(&mut self, restore: &Value, waiting: bool) {
        crate::ui::mark(&mut self.journal, &mut self.actions, restore, waiting);
    }

    fn history(&mut self) -> Vec<autoheal_core::Report> {
        crate::past::saved()
    }

    fn gateway(&mut self) -> Option<std::net::Ipv4Addr> {
        let out = std::process::Command::new("/sbin/route").args(["-n", "get", "default"]).output().ok()?;
        String::from_utf8_lossy(&out.stdout).lines().find_map(|l| l.trim().strip_prefix("gateway:")).and_then(|g| g.trim().parse().ok())
    }

    fn low_data(&mut self) -> Option<bool> {
        autoheal_core::macos::net::low_data_mode()
    }

    fn hotspot(&mut self) -> Option<bool> {
        autoheal_core::macos::net::expensive()
    }

    fn run_rules(&mut self, category: &str, fix: bool) -> Value {
        self.say("Running Autoheal's standard checks");
        // A phone: an iPhone through Apple's own USB route (core's phone rules), else an Android phone over USB
        // debugging; neither plugged in: one answer with both ways.
        if category == "phone" {
            let ios = macos::dispatch::dispatch("diagnose", &json!({"category": "phone", "iface": self.iface}), &mut |_, _| {});
            let no_iphone = |v: &Value| v["root_cause"] == "phone.none" || v["findings"].as_array().into_iter().flatten().any(|f| f["id"] == "phone.none");
            if let Ok(v) = ios.as_ref() && !no_iphone(v) {
                self.sub_runs.extend(v["run_id"].as_str().map(String::from));
                return v.clone();
            }
            let mut android = crate::phone_android::check(&mut |s| self.say(s));
            if android["root_cause"] == "phone.not_found" {
                android["summary"] = json!(NO_PHONE);
                if let Some(steps) = android["steps_for_user"].as_array_mut() {
                    steps.insert(0, json!(IPHONE_STEP));
                }
                android["platform"] = json!("none");
            }
            return android;
        }
        if category != "internet" {
            return match macos::dispatch::dispatch(if fix { "fix" } else { "diagnose" }, &json!({"category": category, "iface": self.iface}), &mut |_, _| {}) {
                Ok(v) => {
                    self.sub_runs.extend(v["run_id"].as_str().map(String::from));
                    v
                }
                Err(e) => json!({"category": category, "status": "failed", "summary": e, "findings": [], "actions": []}),
            };
        }
        // In-process with this run's journal: one rollback covers rules and agent changes.
        let rules = macos::rules();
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
            "browser_media_permissions" => browser::summary(),
            "allow_site_media" => self.allow_site_media(args),
            "restart_camera_service" => self.category_fix("camera", camera::FIXES, "restart_camera_service"),
            "reinstall_package" => self.reinstall(args),
            "check_updates" => crate::updates::report(&update_state()),
            crate::uptodate::TOOL => crate::uptodate::report(&crate::uptodate::macos_facts(&mut |a: &[String]| macos::session::run_for(a, Duration::from_secs(20))), crate::updates::today()),
            "watch_connection" => crate::watch_call(args, || autoheal_core::watch::start(autoheal_core::run_user())),
            "watch_result" => crate::watch_result(),
            "wifi_speed" => macos::dispatch::dispatch("diagnose", &crate::speed_request(&self.iface), &mut |_, _| {}).unwrap_or_else(|e| json!({"error": e})),
            "start_updates" => {
                let agreed = args["agreed"] == true;
                if agreed {
                    self.say(crate::tool_step(name));
                }
                let user = macos::session::console();
                // Software Update opens for the signed-in user (installing macOS needs their password); the rest as root.
                let r = crate::updates::start(Os::MacOs, &update_state(), args, &mut |a: &[String]| match (a[0].as_str(), &user) {
                    ("@open-updates", Some(u)) => u.run(&["/usr/bin/open", "/System/Library/PreferencePanes/SoftwareUpdate.prefPane"], 20),
                    ("@open-updates", None) => Err("Nobody is signed in at the screen.".into()),
                    _ => macos::session::run_for(a, Duration::from_secs(120)),
                });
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
                let Some(user) = macos::session::console() else { return json!({"outcome": "refused", "summary": "Nobody is signed in at the screen."}) };
                let r = crate::repair::close_app(args, &mut |a: &[String]| crate::ui::popup_exec(&mut self.ui, a, &mut |a: &[String]| app_exec(&user, a)), Duration::from_secs(1));
                if args["agreed"] == true && r["outcome"] != "needs_user" {
                    let status = if r["outcome"] == "applied" { ActionStatus::Applied } else { ActionStatus::Failed };
                    self.actions.push(Action { fix: "close_app".into(), status, journal_id: None, summary: r["summary"].as_str().unwrap_or("").into() });
                }
                r
            }
            // Read only: what an open app the user names shows in a popup (issue #40), for the diagnosis.
            // Without the GUI no popup can be read: not even the process list.
            "app_popups" => {
                let Some(user) = macos::session::console().filter(|_| self.ui.is_some()) else { return json!({"popups": []}) };
                crate::repair::app_popups(args["text"].as_str().unwrap_or(""), &mut |a: &[String]| crate::ui::popup_exec(&mut self.ui, a, &mut |a: &[String]| app_exec(&user, a)))
            }
            "open_app" => {
                let Some(user) = macos::session::console() else { return json!({"outcome": "refused", "summary": "Nobody is signed in at the screen."}) };
                let r = crate::repair::open_app(args, &mut |a: &[String]| app_exec(&user, a));
                if r["outcome"] == "applied" {
                    self.actions.push(Action { fix: "open_app".into(), status: ActionStatus::Applied, journal_id: None, summary: r["summary"].as_str().unwrap_or("").into() });
                }
                r
            }
            "app_info" => {
                let Some(user) = macos::session::console() else { return json!({"error": "Nobody is signed in at the screen."}) };
                crate::appinfo::app_info(args, &mut |a: &[String]| app_exec(&user, a), crate::updates::today())
            }
            "app_media_access" => {
                if args["agreed"] == true {
                    self.say(crate::tool_step(name));
                }
                let Some(user) = macos::session::console() else { return json!({"outcome": "refused", "summary": "Nobody is signed in at the screen."}) };
                // Nothing to journal: tccutil only clears the app's decision, so it asks again (the user decides).
                let r = crate::media::app_media_access(Os::MacOs, args, &mut |a: &[String]| crate::ui::popup_exec(&mut self.ui, a, &mut |a: &[String]| app_exec(&user, a)), Duration::from_secs(1));
                if args["agreed"] == true {
                    let status = if r["outcome"] == "unsure" { ActionStatus::Applied } else { ActionStatus::Failed };
                    self.actions.push(Action { fix: "app_media_access".into(), status, journal_id: None, summary: r["changed"].as_str().or(r["summary"].as_str()).unwrap_or("").into() });
                }
                r
            }
            _ => json!({"error": format!("unknown tool {name}")}),
        }
    }

    /// Read-only commands already approved by filter and judge (named for the trait it shares with Windows). The
    /// filter rejects every change on a Mac, so there is never an undo to journal.
    fn powershell(&mut self, script: &str, undo: Option<&str>) -> Value {
        if undo.is_some() {
            return json!({"status": "rejected", "reason": "The shell only reads on a Mac: use a typed fix tool to change things."});
        }
        self.say("Looking more closely at this computer's settings");
        run_sh(script)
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
            let _ = macos::rollback(&id);
        }
        json!({"rolled_back": errors.is_empty(), "errors": errors})
    }

    fn undo_run(&mut self, run_id: &str, summary: &str) -> bool {
        let ok = crate::agent::all_undone(macos::rollback(run_id));
        self.actions.push(Action { fix: crate::agent::UNDO_TOOL.into(), status: if ok { ActionStatus::Applied } else { ActionStatus::Failed }, journal_id: None, summary: summary.into() });
        ok
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_runs_read_only_commands_in_a_clean_environment() {
        assert_eq!(sh_argv("sw_vers -productName")[6..], ["sw_vers", "-productName"]);
        assert_eq!(sh_argv("ls /tmp | head")[6..10], ["/bin/bash", "--noprofile", "--norc", "-c"]);
        let r = run_sh("/usr/bin/printenv HOME");
        assert_eq!((r["exit"].as_i64(), r["output"].as_str()), (Some(0), Some("/var/empty")), "nothing inherited from the service");
        assert_eq!(run_sh("/usr/bin/false")["exit"], 1);
    }

    /// This Mac's Dictionary by its Russian or Italian name; a bundle outside the admin-only folders is not read.
    #[test]
    fn app_list_carries_localized_names() {
        let ps = " 30 /System/Applications/Dictionary.app/Contents/MacOS/Dictionary\n 31 /Users/x/Lexikon.app/Contents/MacOS/Lexikon\n 32 /usr/libexec/trustd";
        let l = with_names(ps);
        let first = l.lines().next().unwrap();
        assert!(first.contains("\tLexikon") && first.contains("\tDizionario"), "{l}");
        assert_eq!(l.lines().skip(1).collect::<Vec<_>>(), [" 31 /Users/x/Lexikon.app/Contents/MacOS/Lexikon", " 32 /usr/libexec/trustd"]);
        let procs = crate::repair::parse_procs(&l);
        assert_eq!(crate::repair::pick(&procs, "Словарь").unwrap().iter().map(|p| p.pid).collect::<Vec<_>>(), [30]);
        assert_eq!(crate::repair::pick(&procs, "dizionario").unwrap()[0].app, "Dictionary");
    }
}
