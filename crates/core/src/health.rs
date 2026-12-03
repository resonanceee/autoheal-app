//! Health sweep: "is my PC ok", a slow or an older computer. Read-only checks of what commonly slows a computer down
//! (startup apps, disk space, a hard disk, temporary files, the Recycle Bin, memory, two antivirus programs, the power
//! plan, effects on weak hardware, the maker's extras), ranked; the top `MAX` that Autoheal can fix are offered in one
//! yes/no question bound to exactly those, and nothing changes without that yes. Items that may be the user's own
//! choice (power saver, effects) are only offered, never changed on their own.
//!
//! Every OS reads its own state into `Item`s (`win::health`, `macos::slow::health_items`, `linux::slow::health_items`);
//! this file ranks, words and applies them. One entry point for every caller: `dispatch` category `health` (the GUI's
//! first scan, the chat, the Slow button when its own checks find nothing) and `items` for read-only callers.
//! Windows also feeds Microsoft Defender's state into the slow rules (`defender_cause`).

use crate::engine::{Fix, FixOutcome, Host};
use crate::journal::{EntryStatus, Journal};
use crate::quick::Flag;
use crate::{Action, ActionStatus, Finding, Layer, NeedsUser, Report, Status};
use serde_json::{Value, json};

/// `needs_user.kind` of the sweep's question; the service sends a yes to it to category `health`.
pub const KIND: &str = "confirm_health_fixes";
/// Fixes offered at once.
pub const MAX: usize = 3;
pub const CATEGORY: &str = "health";
pub const HEALTHY: &str = "This computer is in good shape.";
const DECLINED: &str = "Autoheal left everything as it is.";
const GB: f64 = 1024.0 * 1024.0 * 1024.0;

/// One thing that slows the computer down.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub id: &'static str,
    /// Rank: higher first.
    pub weight: u32,
    /// The short sentence the question lists it by ("Power saver is on.").
    pub label: String,
    /// The finding's sentence (the report and the flag).
    pub problem: String,
    /// The fix (a `Fix` of the OS's sweep) that repairs it; None: only the user can (`steps`).
    pub fix: Option<&'static str>,
    pub steps: Vec<String>,
    /// Why the steps are the user's (`STEPS_REASONS`).
    pub reason: &'static str,
    /// The state may be the user's choice: offered, never changed without the yes, and a flag says "possible problem".
    pub deliberate: bool,
    /// What the fix acts on (`Ctx::bad` while it runs).
    pub evidence: Value,
}

impl Item {
    fn new(id: &'static str, weight: u32, problem: String) -> Item {
        Item { id, weight, label: String::new(), problem, fix: None, steps: vec![], reason: "user_choice", deliberate: false, evidence: Value::Null }
    }
    fn fix(self, fix: &'static str, label: String, evidence: Value) -> Item {
        Item { fix: Some(fix), label, evidence, ..self }
    }
    fn steps(self, reason: &'static str, steps: &[&str]) -> Item {
        Item { reason, steps: steps.iter().map(|s| s.to_string()).collect(), ..self }
    }
}

/// The OS's sweep context: the engine host whose `bad` a fix reads.
pub trait Target: Host {
    fn bad(&mut self) -> &mut Value;
}

/// Highest weight first; equal weights keep their order.
pub fn ranked(mut items: Vec<Item>) -> Vec<Item> {
    items.sort_by(|a, b| b.weight.cmp(&a.weight));
    items
}

/// The ones offered: the top `MAX` that have a fix.
pub fn offered(items: &[Item]) -> Vec<&Item> {
    items.iter().filter(|i| i.fix.is_some()).take(MAX).collect()
}

/// "Apps that start with Windows: 25. Power saver is on. Fix these 2?"
pub fn question(offered: &[&Item]) -> String {
    let ask = if offered.len() == 1 { "Fix this?".to_string() } else { format!("Fix these {}?", offered.len()) };
    offered.iter().map(|i| i.label.as_str()).chain([ask.as_str()]).collect::<Vec<_>>().join(" ")
}

/// The question as kept for the answer: a yes approves exactly these items in this state.
fn bound(offered: &[&Item]) -> String {
    let ids: Vec<String> = offered.iter().map(|i| format!("{}={}", i.id, i.evidence)).collect();
    format!("{} | {}", ids.join(" "), question(offered))
}

pub fn gb(b: f64) -> String {
    format!("{:.0} GB", (b / GB).max(1.0))
}

/// Nearly full: under 10 GB or under 5% free (`win::slow::disk_full`).
pub fn disk_low(free: f64, size: f64) -> bool {
    free < (10.0 * GB).max(0.05 * size)
}

/// The nearly full disk. It offers the slow rule's cleanup (`slow.disk_full`'s first fix, `clean_temp_files`), unless
/// the temporary files item (1 GB or more) already offers it: one question never runs the same fix twice.
fn disk_item(free: f64, temp: f64, steps: &[&str]) -> Item {
    let problem = format!("The main disk is almost full (only {} free).", gb(free));
    let item = Item::new("health.disk_low", 85, problem.clone()).steps("user_choice", steps);
    if temp >= GB { item } else { item.fix("clean_temp_files", problem, json!({})) }
}

/// What the sweep finds on this computer, ranked, read-only (the service's first scan).
pub fn items() -> Vec<Item> {
    #[cfg(windows)]
    let found = crate::win::health::items();
    #[cfg(target_os = "macos")]
    let found = crate::macos::slow::health_items();
    #[cfg(target_os = "linux")]
    let found = crate::linux::slow::health_items(&mut crate::linux::Ctx::new(None, Default::default()));
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    let found = vec![];
    ranked(found)
}

/// One flag per item, for the first scan (`first_scan` in the service): top ones first.
pub fn flags(items: &[Item]) -> Vec<Flag> {
    items.iter().map(|i| Flag { maybe_deliberate: i.deliberate, ..Flag::new(CATEGORY, i.id, &i.problem, &i.problem) }).collect()
}

fn base(run_id: &str, category: &str, findings: Vec<Finding>) -> Report {
    let mut r = crate::failed_report(category, "");
    r.run_id = run_id.into();
    r.findings = findings;
    r
}

/// The sweep's result for `items` (already read): the ranked findings and one question for the top fixes; with `fix`
/// and the user's yes to exactly that question, those fixes run (each journals its undo first).
pub fn run<C: Target>(ctx: &mut C, fix: bool, items: Vec<Item>, fixes: &[Fix<C>], run_id: &str, category: &str) -> Report {
    let items = ranked(items);
    let offer = offered(&items);
    let finding = |i: &Item| Finding::bad(i.id, Layer::Local, &i.problem, json!({"weight": i.weight, "fix": i.fix, "maybe_deliberate": i.deliberate}));
    let mut r = base(run_id, category, items.iter().map(finding).collect());
    let answer = ctx.answer(KIND);
    if fix && answer.as_deref().is_some_and(|a| !crate::is_yes(a)) {
        let _ = crate::take_question(KIND);
        r.summary = DECLINED.into();
        return r;
    }
    if fix && !offer.is_empty() && crate::approved(answer.as_ref(), KIND, &bound(&offer)) {
        let mut j = Journal::new(run_id, Some(crate::data_dir().join("journal")));
        apply(ctx, &mut j, &offer, fixes, &mut r);
        return r;
    }
    if items.is_empty() {
        r.status = Status::Healthy;
        r.summary = HEALTHY.into();
        return r;
    }
    r.details = items.iter().map(|i| [vec![i.problem.clone()], i.steps.clone()].concat().join(" ")).collect::<Vec<_>>().join("\n");
    if offer.is_empty() {
        // Nothing Autoheal can change: the most important thing and what the user can do about it.
        let top = &items[0];
        r.status = Status::NeedsUser;
        r.summary = top.problem.clone();
        r.steps_for_user = top.steps.clone();
        r.steps_reason = Some(top.reason.into());
        return r;
    }
    let q = question(&offer);
    crate::ask(KIND, &bound(&offer));
    r.status = Status::NeedsUser;
    r.summary = q.clone();
    r.needs_user = Some(NeedsUser { kind: KIND.into(), ssid: None, query: None, prompt: q, options: vec![] });
    r
}

/// Runs the offered fixes in order; one that fails is backed out and the others still run.
fn apply<C: Target>(ctx: &mut C, j: &mut Journal, offer: &[&Item], fixes: &[Fix<C>], r: &mut Report) {
    let mut done = vec![];
    for item in offer {
        let Some(f) = fixes.iter().find(|f| Some(f.name) == item.fix) else { continue };
        *ctx.bad() = item.evidence.clone();
        let before = j.entries.len();
        let outcome = (f.run)(ctx, j);
        let ids: Vec<String> = j.entries[before..].iter().map(|e| e.journal_id.clone()).collect();
        let (status, summary) = match outcome {
            FixOutcome::Applied(s) | FixOutcome::NeedsReboot(s) => (ActionStatus::Applied, s),
            FixOutcome::Skipped(s) => (ActionStatus::Skipped, s),
            FixOutcome::NeedsUser(n) => (ActionStatus::Skipped, n.prompt),
            FixOutcome::Failed(s) => (ActionStatus::Failed, s),
        };
        for id in &ids {
            if status == ActionStatus::Failed {
                let undo = j.entries.iter().find(|e| &e.journal_id == id).map(|e| e.undo.clone());
                let back = undo.is_some_and(|u| ctx.undo(&u).is_ok());
                j.mark(id, if back { EntryStatus::RolledBack } else { EntryStatus::Failed });
            } else {
                j.mark(id, EntryStatus::Applied);
            }
        }
        if status == ActionStatus::Applied {
            done.push(summary.clone());
            if let Some(f) = r.findings.iter_mut().find(|f| f.id == item.id) {
                (f.ok, f.before_ok, f.summary) = (true, Some(false), summary.clone());
            }
        }
        r.actions.push(Action { fix: f.name.into(), status, journal_id: ids.last().cloned(), summary });
    }
    let failed: Vec<&str> = r.actions.iter().filter(|a| a.status != ActionStatus::Applied).map(|a| a.summary.as_str()).collect();
    r.status = if done.is_empty() { Status::Failed } else { Status::Fixed };
    r.summary = if done.is_empty() { failed.join(" ") } else { done.join(" ") };
    r.details = failed.join(" ");
}

// ---- Windows: what the sweep script (`win::health`) read, into items. Pure, tested anywhere. ----------------------

/// Apps that start with Windows and are not needed at start (lowercase, matched in the entry's name or command).
// shortcut: a fixed list of common heavy ones; anything else the user turns off in Task Manager. Grow it from reports.
const HEAVY: &[&str] = &[
    "spotify", "steam", "discord", "epicgameslauncher", "epic games", "skype", "com.squirrel.teams", "zoom", "microsoftedgeautolaunch",
    "googlechromeautolaunch", "opera browser assistant", "ccleaner", "utorrent", "bittorrent", "itunes", "eadm", "ea desktop", "origin",
    "battle.net", "ubisoft", "gog galaxy", "whatsapp", "telegram", "slack", "adobe creative cloud", "cortana",
];

/// The makers' preinstalled extras and trial offers (matched in an installed program's name, lowercase).
// shortcut: a short known list per maker; the user decides what goes. Grow it from reports.
const EXTRAS: &[&str] = &[
    "wildtangent", "cyberlink", "hp jumpstart", "hp documentation", "dell digital delivery", "acer jumpstart", "acer collection", "asus giftbox",
    "booking.com", "candy crush", "expressvpn", "amazon assistant", "dropbox promotion", "mcafee", "norton",
];

/// A startup entry as `win::health` reads it.
#[derive(serde::Deserialize, serde::Serialize, Clone, Debug, PartialEq)]
pub struct Startup {
    pub name: String,
    #[serde(default)]
    pub cmd: String,
    /// "HKLM" or "HKU\<sid>".
    pub hive: String,
    /// StartupApproved subkey: Run, Run32 or StartupFolder.
    pub key: String,
    /// Its StartupApproved value as hex, if any (what an undo puts back).
    #[serde(default)]
    pub old: Option<String>,
}

/// Task Manager's StartupApproved value: none or an even first byte (02, 06) is enabled; odd (03) disabled.
pub fn startup_enabled(old: Option<&str>) -> bool {
    old.and_then(|h| u8::from_str_radix(h.get(..2)?, 16).ok()).is_none_or(|b| b & 1 == 0)
}

fn heavy(s: &Startup) -> bool {
    let t = format!("{} {}", s.name, s.cmd).to_lowercase();
    HEAVY.iter().any(|h| t.contains(h))
}

/// SecurityCenter2 `productState`: bit 0x1000 set = real-time protection on (the scanner byte is 0x10 or 0x11).
pub fn av_on(state: i64) -> bool {
    state & 0x1000 != 0
}

/// Names of the antivirus programs with real-time protection on (`[{name, state}]`).
pub fn active_av(list: &Value) -> Vec<String> {
    let mut v: Vec<String> = crate::winlogic::ps_items(list)
        .iter()
        .filter(|a| a["state"].as_i64().is_some_and(av_on))
        .filter_map(|a| a["name"].as_str().map(String::from))
        .collect();
    v.dedup();
    v
}

/// The two antivirus item (also the slow rules' `slow.two_antivirus`), when two or more run at once.
fn two_av(av: &Value) -> Option<Item> {
    let on = active_av(av);
    (on.len() >= 2).then(|| {
        Item::new("health.two_antivirus", 90, format!("Two antivirus programs check every file at the same time: {}.", crate::browsers::and(&on)))
            .steps("user_choice", &["Keep one antivirus program and uninstall the other in {ui:settings} Settings, then Apps."])
    })
}

/// Little memory or a slow processor: effects and extras weigh more.
pub fn weak(ram_mb: f64, cpus: u64) -> bool {
    (ram_mb > 0.0 && ram_mb <= 4096.0) || (cpus > 0 && cpus <= 2)
}

/// The system disk is a spinning hard disk (Get-PhysicalDisk MediaType, as a name or its number).
pub fn hdd(media: &str) -> bool {
    matches!(media.trim(), "HDD" | "3")
}

/// The items a Windows sweep found (`win::health::read`'s output).
pub fn windows_items(v: &Value) -> Vec<Item> {
    let f = |k: &str| v[k].as_f64().unwrap_or(0.0);
    let (free, size) = (v["free"].as_f64().unwrap_or(f64::MAX), f("size"));
    let low = disk_low(free, size);
    let weak = weak(f("ram_mb"), v["cpus"].as_u64().unwrap_or(0));
    let mut out = vec![];
    out.extend(two_av(&v["av"]));
    let starts: Vec<Startup> = crate::winlogic::ps_items(&v["startup"]).into_iter().filter_map(|s| serde_json::from_value(s).ok()).collect();
    let on: Vec<&Startup> = starts.iter().filter(|s| startup_enabled(s.old.as_deref())).collect();
    let off: Vec<&Startup> = on.iter().copied().filter(|s| heavy(s)).collect();
    if on.len() >= 10 || off.len() >= 3 {
        let n = on.len();
        let w = 70 + (n.min(30) as u32) / 3;
        if off.is_empty() {
            out.push(
                Item::new("health.startup_apps", w, format!("{n} apps start with Windows, which makes starting and working slow."))
                    .steps("user_choice", &["Open Task Manager (Ctrl+Shift+Esc), click Startup apps and disable the apps you don't need right after switching on."]),
            );
        } else {
            let names: Vec<String> = off.iter().map(|s| s.name.trim_end_matches(".lnk").to_string()).collect();
            out.push(Item::new("health.startup_apps", w, format!("{n} apps start with Windows. Not needed at start: {}.", crate::browsers::and(&names))).fix(
                "disable_startup_apps",
                format!("Apps that start with Windows: {n}, of which {} are not needed at start.", off.len()),
                json!({"apps": off, "sid": v["sid"]}),
            ));
        }
    }
    if low {
        out.push(disk_item(
            free,
            f("temp"),
            &["Copy photos and videos to a USB drive or online storage, then delete them from the computer.", "Uninstall programs you no longer use ({ui:settings} Settings, then Apps)."],
        ));
    }
    let boost = if low { 30 } else { 0 };
    if f("temp") >= GB {
        let s = gb(f("temp"));
        out.push(Item::new("health.temp_files", 50 + boost, format!("Old temporary files take {s}.")).fix("clean_temp_files", format!("Old temporary files: {s}."), json!({})));
    }
    if f("bin") >= GB {
        let s = gb(f("bin"));
        out.push(Item::new("health.recycle_bin", 40 + boost, format!("The Recycle Bin holds {s} of deleted files.")).fix(
            "empty_recycle_bin",
            format!("Recycle Bin: {s} of deleted files, gone for good once emptied."),
            json!({"recycle_bin": f("bin"), "sid": v["sid"]}),
        ));
    }
    if hdd(v["media"].as_str().unwrap_or("")) {
        out.push(
            Item::new("health.hdd", 55, "The main disk is an old hard disk (HDD), which makes everything slow.".into())
                .steps("physical", &["Have a repair shop replace the hard disk with an SSD: the computer becomes several times faster."]),
        );
    }
    let (avail, total) = (v["avail_mb"].as_f64().unwrap_or(f64::MAX), f("ram_mb"));
    if total > 0.0 && avail < 0.15 * total {
        let top: Vec<String> = crate::winlogic::ps_items(&v["top"]).iter().filter_map(|p| p["name"].as_str().map(String::from)).take(3).collect();
        let said = if top.is_empty() { "The computer is short of memory.".to_string() } else { format!("The computer is short of memory: {} use the most.", crate::browsers::and(&top)) };
        out.push(Item::new("health.memory", 75, said).steps(
            "user_choice",
            &["Close programs and browser tabs you are not using.", "Have a repair shop add memory (RAM) if the computer has 4 GB or less."],
        ));
    }
    if v["plan"] == "a1841308-3541-4fab-bc81-f71556f20b4a" {
        let mut i = Item::new("health.power_saver", 60, "The computer is in the Power saver plan, which slows it down.".into()).fix("balanced_power_plan", "Power saver is on.".into(), json!({"plan": v["plan"]}));
        i.deliberate = true;
        out.push(i);
    }
    // A graphics card of its own switched off in Device Manager (`win::driver::switched_off`): often on purpose, for
    // battery life, so only offered.
    if let Some(name) = v["gpu_off"]["name"].as_str() {
        let said = format!("The {name} is switched off in Device Manager.");
        let mut i = Item::new("health.gpu_off", 45, said.clone()).fix("enable_device", said, v["gpu_off"].clone());
        i.deliberate = true;
        out.push(i);
    }
    let fx = &v["fx"];
    let effects = fx["transparency"].as_i64() != Some(0) || fx["anim"].as_str() != Some("0");
    if weak && v["sid"].is_string() && fx.is_object() && effects {
        let mut i = Item::new("health.effects", 30, "Transparency and window animations slow this computer down, which has little memory or a slow processor.".into())
            .fix("performance_effects", "Transparency and animations slow this weak computer.".into(), json!({"sid": v["sid"], "fx": fx}));
        i.deliberate = true;
        out.push(i);
    }
    let apps: Vec<String> = crate::winlogic::ps_items(&v["apps"]).iter().filter_map(|a| a.as_str().map(String::from)).collect();
    let extras: Vec<String> = apps.into_iter().filter(|a| EXTRAS.iter().any(|e| a.to_lowercase().contains(e))).take(5).collect();
    if !extras.is_empty() {
        out.push(
            Item::new("health.extras", 20, format!("Extras the maker put on this computer: {}.", crate::browsers::and(&extras)))
                .steps("user_choice", &["Uninstall the extras you don't use in {ui:settings} Settings, then Apps."]),
        );
    }
    out
}

// ---- macOS and Linux: login items, disk, memory. ----------------------------------------------------------------

/// What a Mac or Linux sweep read: login items (launch agents, autostart entries), disk, memory.
pub fn unix_items(login_items: usize, free: f64, size: f64, avail_mb: f64, total_mb: f64, temp: f64) -> Vec<Item> {
    let mut out = vec![];
    let low = disk_low(free, size);
    if low {
        out.push(disk_item(free, temp, &["Copy photos and videos to a USB drive or online storage, then delete them from the computer."]));
    }
    if temp >= GB {
        let s = gb(temp);
        out.push(Item::new("health.temp_files", if low { 80 } else { 50 }, format!("Old temporary files take {s}.")).fix("clean_temp_files", format!("Old temporary files: {s}."), json!({})));
    }
    if total_mb > 0.0 && avail_mb < 0.15 * total_mb {
        out.push(Item::new("health.memory", 75, "The computer is short of memory.".into()).steps("user_choice", &["Close programs and browser tabs you are not using."]));
    }
    if login_items >= 10 {
        out.push(
            Item::new("health.startup_apps", 70, format!("{login_items} programs start by themselves at login, which makes starting and working slow."))
                .steps("user_choice", &["Turn off the programs you don't need at login in {ui:settings} Settings."]),
        );
    }
    out
}

// ---- Microsoft Defender in the slow rules (Windows). --------------------------------------------------------------

/// Microsoft Defender (MsMpEng) is the cause when it uses at least 80% of one core or 25% of the machine, whichever is
/// less, and no program uses more. A scan runs mostly on one core: on 16 cores that is about 6% of the machine, which a
/// machine-wide 25% never reaches, while on 2 cores 25% is already half a core.
pub fn defender_busy(pct: f64, cpus: f64) -> bool {
    pct >= (80.0 / cpus.max(1.0)).min(25.0)
}

/// A scan start older than this is an interrupted scan that never logged its end, not one running now.
const SCAN_STALE_MIN: i64 = 6 * 60;

/// The scan running now, from Defender/Operational events (`win::slow::defender_status`): each `{id, rec, scan, kind,
/// min, at}`, `id` the event id, `rec` its record number, `scan` its scan id, `kind` the "Scan Parameters Index" (1 quick,
/// 2 full, 3 custom), `min` its age in minutes, `at` its local time. Running: the newest start (1000) has no finished
/// (1001), stopped (1002) or failed (1005) event with the same scan id, and is under 6 hours old. Get-MpComputerStatus
/// can't tell: its scan start and end times only change once the scan is over. `{kind, since, min}` or null.
pub fn defender_scan(events: &Value) -> Value {
    let ev = crate::winlogic::ps_items(events);
    let scan = |e: &Value| e["scan"].as_str().unwrap_or("").trim_matches(['{', '}']).to_ascii_lowercase();
    let Some(start) = ev.iter().filter(|e| e["id"] == 1000).max_by_key(|e| e["rec"].as_i64().unwrap_or(0)) else { return Value::Null };
    let id = scan(start);
    let ended = ev.iter().any(|e| matches!(e["id"].as_i64(), Some(1001 | 1002 | 1005)) && scan(e) == id);
    let min = start["min"].as_i64().unwrap_or(i64::MAX);
    if id.is_empty() || ended || !(0..SCAN_STALE_MIN).contains(&min) {
        return Value::Null;
    }
    let kind = match start["kind"].as_i64().or_else(|| start["kind"].as_str().and_then(|k| k.trim().parse().ok())) {
        Some(2) => "full",
        Some(3) => "custom",
        _ => "quick",
    };
    json!({"kind": kind, "since": start["at"], "min": min})
}

/// Why Microsoft Defender keeps the processor busy, as a slow rule id: `pct` its share of the machine just now, `cpus`
/// the machine's logical processors, `top_user` the busiest user program's share, `s` what Defender's event log,
/// `Get-MpComputerStatus` and SecurityCenter2 said (`win::slow::defender_status`, `scan` from `defender_scan`).
/// `agreed`: the user said yes to limiting it (the yes stands on the earlier finding).
pub fn defender_cause(pct: Option<f64>, cpus: f64, top_user: f64, s: &Value, agreed: bool) -> Option<&'static str> {
    if agreed {
        return Some("slow.defender_busy");
    }
    if !pct.is_some_and(|p| defender_busy(p, cpus) && p >= top_user) {
        return None;
    }
    Some(if active_av(&s["av"]).len() >= 2 {
        "slow.two_antivirus"
    } else if s["scan"]["kind"] == "full" {
        "slow.defender_full_scan"
    } else if s["scan"].is_object() {
        // shortcut: a custom scan (one folder, usually short) reads as a quick one; add its own rule if users see it.
        "slow.defender_quick_scan"
    } else if s["sig_min"].as_i64().is_some_and(|m| (0..=15).contains(&m)) {
        "slow.defender_update"
    } else {
        "slow.defender_busy"
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::journal::Undo;

    #[derive(Default)]
    struct Fake {
        answers: std::collections::HashMap<String, String>,
        bad: Value,
        ran: Vec<Value>,
    }
    impl Host for Fake {
        fn undo(&mut self, _: &Undo) -> Result<(), String> {
            Ok(())
        }
        fn answer(&self, k: &str) -> Option<String> {
            self.answers.get(k).cloned()
        }
    }
    impl Target for Fake {
        fn bad(&mut self) -> &mut Value {
            &mut self.bad
        }
    }
    fn ok(c: &mut Fake, _: &mut Journal) -> FixOutcome {
        c.ran.push(c.bad.clone());
        FixOutcome::Applied(format!("Did {}.", c.bad["n"]))
    }
    const FIXES: &[Fix<Fake>] = &[Fix { name: "a", description: "", run: ok }, Fix { name: "b", description: "", run: ok }];

    fn startup(name: &str, old: Option<&str>) -> Value {
        json!({"name": name, "cmd": format!("C:\\x\\{name}.exe"), "hive": "HKU\\S-1-5-21-1-2-3-1001", "key": "Run", "old": old})
    }

    /// The old laptop: 25 startup apps (6 not needed at start), 5 GB free on a hard disk, two antivirus programs on,
    /// 4 GB of old temporary files, 2 GB of memory, a dual-core processor.
    fn old_laptop() -> Value {
        let mut st: Vec<Value> = ["Spotify", "Steam", "Discord", "Skype", "CCleaner", "uTorrent"].iter().map(|n| startup(n, None)).collect();
        st.extend((0..19).map(|i| startup(&format!("Driver{i}"), Some("020000000000000000000000"))));
        st.push(startup("Zoom", Some("030000000000000000000000"))); // already disabled
        json!({
            "ram_mb": 2048.0, "avail_mb": 900.0, "cpus": 2, "free": 5.0 * GB, "size": 500.0 * GB, "media": "HDD", "temp": 4.0 * GB, "bin": 0.0,
            "sid": "S-1-5-21-1-2-3-1001", "startup": st,
            "av": [{"name": "Avast Antivirus", "state": 266240}, {"name": "McAfee VirusScan", "state": 397312}, {"name": "Windows Defender", "state": 393472}],
            "plan": "381b4222-f694-41f0-9685-ff5bb260df2e", "fx": {"transparency": 1, "anim": "1"}, "top": [{"name": "chrome", "mb": 700}],
            "apps": ["WildTangent Games", "Mozilla Firefox", "CyberLink Power2Go"],
        })
    }

    #[test]
    fn old_laptop_is_ranked_and_offers_three() {
        let items = ranked(windows_items(&old_laptop()));
        let ids: Vec<&str> = items.iter().map(|i| i.id).collect();
        assert_eq!(ids[..2], ["health.two_antivirus", "health.disk_low"], "{ids:?}");
        assert!(ids.contains(&"health.hdd") && ids.contains(&"health.extras") && !ids.contains(&"health.power_saver"), "{ids:?}");
        assert!(items[0].problem.contains("Avast Antivirus and McAfee VirusScan") && !items[0].problem.contains("Windows Defender"), "Defender is off once another one runs");
        let offer = offered(&items);
        assert_eq!(offer.iter().map(|i| i.id).collect::<Vec<_>>(), ["health.temp_files", "health.startup_apps", "health.effects"], "top three that can be fixed");
        let st = items.iter().find(|i| i.id == "health.startup_apps").unwrap();
        assert!(st.problem.starts_with("25 apps start with Windows") && st.problem.contains("Spotify") && !st.problem.contains("Zoom"), "{}", st.problem);
        assert_eq!(st.evidence["apps"].as_array().unwrap().len(), 6);
        let q = question(&offer);
        assert!(q.ends_with("Fix these 3?") && q.contains("Apps that start with Windows: 25, of which 6"), "{q}");
        for l in ["it", "de", "ru"] {
            let t = crate::i18n::tr(&q, l);
            assert!(!t.contains("Fix") && !t.contains("Apps that") && !t.contains("Old temporary"), "{l}: {t}");
        }
        assert!(items.iter().find(|i| i.id == "health.effects").unwrap().deliberate, "effects may be the user's choice");
    }

    #[test]
    fn a_fine_computer_has_nothing_to_say() {
        let v = json!({"ram_mb": 16000.0, "avail_mb": 9000.0, "cpus": 8, "free": 200.0 * GB, "size": 500.0 * GB, "media": "SSD", "temp": 0.1 * GB,
            "startup": [startup("OneDrive", None)], "av": [{"name": "Windows Defender", "state": 397568}], "plan": "381b4222-f694-41f0-9685-ff5bb260df2e",
            "fx": {"transparency": 1, "anim": "1"}, "sid": "S-1-5-21-1-2-3-1001"});
        assert_eq!(windows_items(&v), vec![]);
        assert!(windows_items(&json!({"plan": "a1841308-3541-4fab-bc81-f71556f20b4a"})).iter().any(|i| i.id == "health.power_saver" && i.deliberate));
    }

    #[test]
    fn parsers() {
        assert!(startup_enabled(None) && startup_enabled(Some("020000")) && startup_enabled(Some("06")));
        assert!(!startup_enabled(Some("030000000000")) && !startup_enabled(Some("07")));
        assert!(av_on(397568) && av_on(266240) && !av_on(393472) && !av_on(262144));
        assert!(hdd("HDD") && hdd("3") && !hdd("SSD") && !hdd("4") && !hdd(""));
        assert!(weak(4096.0, 8) && weak(16000.0, 2) && !weak(8192.0, 4) && !weak(0.0, 0));
        assert_eq!(active_av(&json!({"name": "Windows Defender", "state": 397568})), ["Windows Defender"], "one object, not a list");
    }

    #[test]
    fn unix_sweep_reads_disk_memory_and_login_items() {
        let ids = |v: Vec<Item>| v.into_iter().map(|i| i.id).collect::<Vec<_>>();
        assert_eq!(ids(unix_items(12, 5.0 * GB, 256.0 * GB, 500.0, 8000.0, 2.0 * GB)), ["health.disk_low", "health.temp_files", "health.memory", "health.startup_apps"]);
        assert!(unix_items(3, 100.0 * GB, 256.0 * GB, 4000.0, 8000.0, 0.0).is_empty());
    }

    #[test]
    fn one_question_and_a_yes_runs_exactly_those() {
        crate::TEST_DATA.set(Some(std::env::temp_dir().join(format!("autoheal-health-{}", std::process::id()))));
        let item = |id, w, fix: Option<&'static str>, n: u32| Item {
            label: format!("Thing {n}."),
            fix,
            evidence: json!({"n": n}),
            ..Item::new(id, w, format!("Problem {n}."))
        };
        let items = || vec![item("h.x", 10, Some("a"), 1), item("h.y", 90, None, 2), item("h.z", 50, Some("b"), 3), item("h.w", 40, Some("a"), 4), item("h.v", 30, Some("b"), 5)];
        let mut c = Fake::default();
        let r = run(&mut c, true, items(), FIXES, "t1", "slow");
        assert_eq!(r.status, Status::NeedsUser);
        assert_eq!(r.summary, "Thing 3. Thing 4. Thing 5. Fix these 3?", "top three with a fix, ranked");
        assert_eq!(r.needs_user.as_ref().unwrap().kind, KIND);
        assert_eq!(r.findings[0].id, "h.y", "findings ranked, the unfixable one too");
        assert!(c.ran.is_empty(), "nothing changes without the yes");

        // A yes to a different state asks again; a yes to this one runs those three, in rank order.
        c.answers.insert(KIND.into(), "yes".into());
        let mut changed = items();
        changed[2].evidence = json!({"n": 33});
        let r = run(&mut c, true, changed.clone(), FIXES, "t2", "slow");
        assert!(r.needs_user.is_some() && c.ran.is_empty(), "the state changed since the question: asked again");
        let r = run(&mut c, true, changed, FIXES, "t3", "slow");
        assert_eq!(c.ran, [json!({"n": 33}), json!({"n": 4}), json!({"n": 5})]);
        assert_eq!((r.status, r.actions.len()), (Status::Fixed, 3));
        assert!(r.findings.iter().any(|f| f.id == "h.z" && f.ok && f.before_ok == Some(false)));

        // No: nothing runs. Read-only (no fix): asks, never runs.
        let mut c = Fake::default();
        let _ = run(&mut c, false, items(), FIXES, "t4", "health");
        c.answers.insert(KIND.into(), "yes".into());
        let _ = run(&mut c, false, items(), FIXES, "t5", "health");
        assert!(c.ran.is_empty(), "a diagnose never changes anything");
        c.answers.insert(KIND.into(), "no".into());
        let r = run(&mut c, true, items(), FIXES, "t6", "health");
        assert!(c.ran.is_empty() && r.summary == DECLINED);

        // Only steps: the top item and its steps; nothing found: healthy.
        let r = run(&mut Fake::default(), false, vec![Item::new("h.q", 5, "Only you.".into()).steps("physical", &["Press it."])], FIXES, "t7", "health");
        assert_eq!((r.status, r.summary.as_str(), r.steps_for_user.len(), r.steps_reason.as_deref()), (Status::NeedsUser, "Only you.", 1, Some("physical")));
        assert_eq!(run(&mut Fake::default(), false, vec![], FIXES, "t8", "health").summary, HEALTHY);
    }

    /// A nearly full disk with few temporary files (the Jetson: 5 GB free) offers the cleanup the slow rule
    /// `slow.disk_full` runs first, asking first, on every OS. With 1 GB or more of them the temporary files item
    /// offers it instead, never both.
    #[test]
    fn a_full_disk_offers_the_slow_cleanup() {
        crate::TEST_DATA.set(Some(std::env::temp_dir().join(format!("autoheal-health-disk-{}", std::process::id()))));
        for text in [include_str!("../../../rules/slow.toml"), include_str!("../../../rules/linux/slow.toml"), include_str!("../../../rules/macos/slow.toml")] {
            assert_eq!(crate::engine::Rules::parse(text).unwrap().find("slow.disk_full").unwrap().fixes[0], "clean_temp_files");
        }
        const CLEAN: &[Fix<Fake>] = &[Fix { name: "clean_temp_files", description: "", run: ok }];
        let windows = windows_items(&json!({"free": 5.0 * GB, "size": 64.0 * GB, "temp": 0.2 * GB}));
        for items in [unix_items(0, 5.0 * GB, 64.0 * GB, 4000.0, 8000.0, 0.2 * GB), windows] {
            assert_eq!(offered(&items).iter().map(|i| (i.id, i.fix)).collect::<Vec<_>>(), [("health.disk_low", Some("clean_temp_files"))]);
            let mut c = Fake::default();
            let r = run(&mut c, false, items, CLEAN, "d1", CATEGORY);
            assert_eq!((r.status, r.summary.as_str()), (Status::NeedsUser, "The main disk is almost full (only 5 GB free). Fix this?"));
            assert!(r.needs_user.is_some_and(|n| n.kind == KIND) && c.ran.is_empty(), "asks first");
            for l in ["it", "de", "ru"] {
                let t = crate::i18n::tr(&r.summary, l);
                assert!(!t.contains("Fix") && !t.contains("almost full"), "{l}: {t}");
            }
        }
        let many = unix_items(0, 5.0 * GB, 64.0 * GB, 4000.0, 8000.0, 2.0 * GB);
        assert_eq!(offered(&many).iter().map(|i| i.id).collect::<Vec<_>>(), ["health.temp_files"], "one cleanup, not two");
    }

    /// The lab laptop (2026-12-02): the RTX 3070 switched off in Device Manager on purpose, nothing else to say. The
    /// sweep (first scan, "is my PC ok") names it and only offers it; the yes switches on exactly that device.
    #[test]
    fn a_switched_off_graphics_card_is_offered_never_changed() {
        crate::TEST_DATA.set(Some(std::env::temp_dir().join(format!("autoheal-health-gpu-{}", std::process::id()))));
        const ON: &[Fix<Fake>] = &[Fix { name: "enable_device", description: "", run: ok }];
        let off = json!({"name": "NVIDIA GeForce RTX 3070 Laptop GPU", "disabled": [{"id": "PCI\\VEN_10DE&DEV_24DD\\4&1A2B3C4&0&0009", "kind": "display", "name": "NVIDIA GeForce RTX 3070 Laptop GPU"}]});
        let v = json!({"ram_mb": 16000.0, "avail_mb": 9000.0, "cpus": 16, "free": 200.0 * GB, "size": 1000.0 * GB, "media": "SSD", "temp": 0.1 * GB, "plan": "381b4222-f694-41f0-9685-ff5bb260df2e", "gpu_off": off});
        let items = windows_items(&v);
        assert_eq!(items.iter().map(|i| (i.id, i.fix, i.deliberate)).collect::<Vec<_>>(), [("health.gpu_off", Some("enable_device"), true)]);
        let mut c = Fake::default();
        let r = run(&mut c, false, items.clone(), ON, "g1", CATEGORY);
        assert_eq!((r.status, r.summary.as_str()), (Status::NeedsUser, "The NVIDIA GeForce RTX 3070 Laptop GPU is switched off in Device Manager. Fix this?"));
        assert!(c.ran.is_empty(), "never switched on without the yes");
        assert!(flags(&items)[0].maybe_deliberate, "the first scan flags it as a possible problem");
        let de = crate::i18n::tr(&r.summary, "de");
        assert!(de.contains("NVIDIA GeForce RTX 3070 Laptop GPU") && !de.contains("switched off"), "{de}");
        c.answers.insert(KIND.into(), "yes".into());
        let r = run(&mut c, true, items, ON, "g2", CATEGORY);
        assert_eq!((r.status, c.ran.clone()), (Status::Fixed, vec![off]));
        assert!(windows_items(&json!({"gpu_off": null})).is_empty(), "nothing switched off");
    }

    /// The Defender sim cases: 60% with a scan running, with no scan, with two antivirus programs on.
    #[test]
    fn defender_explains_before_it_offers() {
        let s = |extra: Value| {
            let mut v = json!({"scan": null, "sig_min": 600, "av": [{"name": "Windows Defender", "state": 397568}]});
            v.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            v
        };
        let quick = json!({"scan": {"kind": "quick", "since": "14:05", "min": 3}});
        assert_eq!(defender_cause(Some(60.0), 4.0, 5.0, &s(quick.clone()), false), Some("slow.defender_quick_scan"));
        assert_eq!(defender_cause(Some(60.0), 4.0, 5.0, &s(json!({"scan": {"kind": "full", "min": 20}})), false), Some("slow.defender_full_scan"));
        assert_eq!(defender_cause(Some(60.0), 4.0, 5.0, &s(json!({"scan": {"kind": "custom", "min": 1}})), false), Some("slow.defender_quick_scan"));
        assert_eq!(defender_cause(Some(60.0), 4.0, 5.0, &s(json!({})), false), Some("slow.defender_busy"), "no scan: offer the limit");
        assert_eq!(defender_cause(Some(60.0), 4.0, 5.0, &s(json!({"sig_min": 4})), false), Some("slow.defender_update"));
        let two = json!({"av": [{"name": "Windows Defender", "state": 397568}, {"name": "Norton 360", "state": 266240}]});
        assert_eq!(defender_cause(Some(60.0), 4.0, 5.0, &s(two), false), Some("slow.two_antivirus"));
        assert_eq!(defender_cause(Some(10.0), 4.0, 5.0, &s(json!({})), false), None, "not busy");
        assert_eq!(defender_cause(Some(40.0), 4.0, 70.0, &s(json!({})), false), None, "a program uses more: the cpu hog rule");
        assert_eq!(defender_cause(None, 4.0, 0.0, &s(json!({})), true), Some("slow.defender_busy"), "the user's yes stands");
        // The lab laptop: one core of 16 is 6% of the machine.
        assert_eq!(defender_cause(Some(6.0), 16.0, 2.0, &s(quick), false), Some("slow.defender_quick_scan"));
    }

    /// 80% of one core or 25% of the machine, whichever is less.
    #[test]
    fn defender_busy_per_core() {
        assert!(defender_busy(25.0, 2.0) && !defender_busy(24.0, 2.0), "2 cores: 25% of the machine (half a core)");
        assert!(defender_busy(20.0, 4.0) && !defender_busy(19.0, 4.0), "4 cores: 80% of one core");
        assert!(defender_busy(6.0, 16.0) && !defender_busy(4.9, 16.0), "16 cores: 80% of one core is 5%");
        assert!(defender_busy(25.0, 0.0), "unknown core count: one core");
    }

    #[test]
    fn defender_scan_from_events() {
        let e = |id: i64, rec: i64, scan: &str, min: i64| json!({"id": id, "rec": rec, "scan": scan, "kind": 1, "min": min, "at": "19:45"});
        let (a, b) = ("{6A1D2B3C-0000-4000-8000-00000000000A}", "{6A1D2B3C-0000-4000-8000-00000000000B}");
        assert_eq!(defender_scan(&json!([e(1000, 1, a, 2)])), json!({"kind": "quick", "since": "19:45", "min": 2}), "started only: running");
        assert_eq!(defender_scan(&e(1000, 1, a, 2)), json!({"kind": "quick", "since": "19:45", "min": 2}), "one event: an object, not a list");
        assert_eq!(defender_scan(&json!([e(1001, 2, a, 1), e(1000, 1, a, 2)])), Value::Null, "started and finished");
        let ab = defender_scan(&json!([e(1000, 3, b, 1), e(1001, 2, a, 20), e(1000, 1, a, 30)]));
        assert_eq!(ab["since"], "19:45");
        assert_eq!(ab["min"], 1, "started A, finished A, started B: B runs");
        assert_eq!(defender_scan(&json!([e(1000, 1, a, 7 * 60)])), Value::Null, "older than 6 hours: stale");
        assert_eq!(defender_scan(&json!([e(1005, 2, a, 1), e(1000, 1, a, 2)])), Value::Null, "failed");
        assert_eq!(defender_scan(&json!([e(1002, 2, &a.to_lowercase(), 1), e(1000, 1, a, 2)])), Value::Null, "stopped, id in any case");
        let mut full = e(1000, 1, a, 2);
        full["kind"] = json!("2");
        assert_eq!(defender_scan(&json!([full]))["kind"], "full");
        assert_eq!(defender_scan(&Value::Null), Value::Null, "no events");
    }
}
