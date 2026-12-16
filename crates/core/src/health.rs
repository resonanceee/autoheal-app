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
/// Fixes offered at once, at most (fewer when their question would not fit one short line).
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
    /// What Autoheal found, in plain words, for a question about this item alone ("Power saver is on and slows this
    /// computer.").
    pub label: String,
    /// The question about this item alone: what the fix does, and a reassurance where it could worry ("Switch to the
    /// Balanced plan? You can switch back anytime.").
    pub ask: String,
    /// What the fix does, one short sentence naming what it acts on, for a question about several items ("Switch from
    /// Power saver to Balanced.").
    pub todo: String,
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
        Item { id, weight, label: String::new(), ask: String::new(), todo: String::new(), problem, fix: None, steps: vec![], reason: "user_choice", deliberate: false, evidence: Value::Null }
    }
    fn fix(self, fix: &'static str, evidence: Value, label: String, ask: String, todo: String) -> Item {
        Item { fix: Some(fix), label, ask, todo, evidence, ..self }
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

/// The ones offered: the top ones that have a fix, at most `MAX` and only as many as one short question holds in every
/// language (`fits_short`, as every yes/no question); the rest come up in the next sweep.
pub fn offered(items: &[Item]) -> Vec<&Item> {
    let mut out: Vec<&Item> = vec![];
    for i in items.iter().filter(|i| i.fix.is_some()).take(MAX) {
        let next = [out.as_slice(), &[i]].concat();
        if !out.is_empty() && !crate::fits_short(&question(&next)) {
            break;
        }
        out = next;
    }
    out
}

/// One item: what Autoheal found, then what the fix does as the question ("Apps and updates left 4 GB of temporary
/// files. Delete them? Your documents and photos stay."). Several: what each fix does, one question for all ("Delete
/// 4 GB of temporary files. Stop 6 apps starting with Windows. Do both? Your documents and photos stay.").
pub fn question(offered: &[&Item]) -> String {
    if let [one] = offered {
        return format!("{} {}", one.label, one.ask);
    }
    let n = offered.len();
    let ask = if n == 2 { "Do both?".to_string() } else { format!("Do all {n}?") };
    let safe = offered.iter().any(|i| i.fix == Some("clean_temp_files")).then(|| "Your documents and photos stay.".to_string());
    offered.iter().map(|i| i.todo.clone()).chain([ask]).chain(safe).collect::<Vec<_>>().join(" ")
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
    if temp >= GB {
        item
    } else {
        let ask = "Delete old temporary files? Your documents and photos stay.".into();
        item.fix("clean_temp_files", json!({}), problem, ask, "Delete old temporary files.".into())
    }
}

/// `name` cut with "…" until `line(name)`, a question about one item, is one short line in every language
/// (`fits_short`): an app or device name can be long ("NVIDIA GeForce RTX 3070 Ti Laptop GPU with Max-Q Design").
fn fit(name: &str, line: impl Fn(&str) -> String) -> String {
    let chars: Vec<char> = name.chars().collect();
    let mut cut = name.to_string();
    for n in (1..chars.len()).rev() {
        if crate::fits_short(&line(&cut)) {
            break;
        }
        cut = format!("{}…", chars[..n].iter().collect::<String>().trim_end());
    }
    cut
}

/// Old temporary files (1 GB or more): the cleanup deletes only what apps and updates left in the temporary folders.
fn temp_item(weight: u32, temp: f64) -> Item {
    let s = gb(temp);
    Item::new("health.temp_files", weight, format!("Old temporary files take {s}.")).fix(
        "clean_temp_files",
        json!({}),
        format!("Apps and updates left {s} of temporary files."),
        "Delete them? Your documents and photos stay.".into(),
        format!("Delete {s} of temporary files."),
    )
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

/// One flag per item, for the first scan (`first_scan` in the service): top ones first. Never an item that may be the
/// user's choice (power saver, a graphics card switched off, effects): the sweep a click or a question starts still
/// offers it (issue #53).
pub fn flags(items: &[Item]) -> Vec<Flag> {
    items.iter().filter(|i| !i.deliberate).map(|i| Flag::new(CATEGORY, i.id, &i.problem, &i.problem)).collect()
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
    r.needs_user = Some(NeedsUser { router: None, kind: KIND.into(), ssid: None, query: None, prompt: q, options: vec![] });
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

/// Names of the antivirus programs with real-time protection on (`[{name, state, gone}]`); a leftover registration of
/// an uninstalled one (`gone`) never counts, whatever state it still claims.
pub fn active_av(list: &Value) -> Vec<String> {
    let mut v: Vec<String> = crate::winlogic::present(list)
        .iter()
        .filter(|a| a["state"].as_i64().is_some_and(av_on))
        .filter_map(|a| a["name"].as_str().map(String::from))
        .collect();
    v.dedup();
    v
}

/// What `antivirus_status` tells the assistant, from `win::slow::defender_status` (`s`): each antivirus program
/// Windows Security knows of that is still installed, with real-time protection on or off, and Defender's state.
pub fn antivirus_report(s: &Value) -> Value {
    let av: Vec<Value> = crate::winlogic::present(&s["av"]).iter().map(|a| json!({"name": a["name"], "real_time_protection": a["state"].as_i64().is_some_and(av_on)})).collect();
    json!({"antivirus": av, "defender": {"last_quick_scan": s["last_quick"], "last_full_scan": s["last_full"], "virus_list_updated_minutes_ago": s["sig_min"], "scan_running": s["scan"]}})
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
    // A startup entry whose program is gone starts nothing: it is no app that starts with Windows.
    let starts: Vec<Startup> = crate::winlogic::present(&v["startup"]).into_iter().filter_map(|s| serde_json::from_value(s).ok()).collect();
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
            let k = off.len();
            let label = format!("{n} apps start with Windows and slow the computer.");
            let (ask, todo) = match names.as_slice() {
                [name] => {
                    let ask = |name: &str| format!("Stop {name} from starting with Windows? You can still open it.");
                    let name = fit(name, |x| format!("{label} {}", ask(x)));
                    (ask(&name), format!("Stop {name} starting with Windows."))
                }
                _ => (format!("Stop the {k} not needed at start? You can still open them."), format!("Stop {k} apps starting with Windows.")),
            };
            out.push(Item::new("health.startup_apps", w, format!("{n} apps start with Windows. Not needed at start: {}.", crate::browsers::and(&names))).fix(
                "disable_startup_apps",
                json!({"apps": off, "sid": v["sid"]}),
                label,
                ask,
                todo,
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
        out.push(temp_item(50 + boost, f("temp")));
    }
    if f("bin") >= GB {
        let s = gb(f("bin"));
        out.push(Item::new("health.recycle_bin", 40 + boost, format!("The Recycle Bin holds {s} of deleted files.")).fix(
            "empty_recycle_bin",
            json!({"recycle_bin": f("bin"), "sid": v["sid"]}),
            format!("The Recycle Bin holds {s} of deleted files."),
            "Empty it to make room? Those files will be gone for good.".into(),
            format!("Empty the Recycle Bin: {s}, gone for good."),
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
        let mut i = Item::new("health.power_saver", 60, "The computer is in the Power saver plan, which slows it down.".into()).fix(
            "balanced_power_plan",
            json!({"plan": v["plan"]}),
            "Power saver is on and slows this computer.".into(),
            "Switch to the Balanced plan? You can switch back anytime.".into(),
            "Switch from Power saver to Balanced.".into(),
        );
        i.deliberate = true;
        out.push(i);
    }
    // A graphics card of its own switched off in Device Manager (`win::driver::switched_off`): often on purpose, for
    // battery life, so only offered.
    if let Some(name) = v["gpu_off"]["name"].as_str() {
        let said = |name: &str| format!("The {name} is switched off in Device Manager.");
        let ask = "Switch it back on?";
        let label = said(&fit(name, |x| format!("{} {ask}", said(x))));
        let mut i = Item::new("health.gpu_off", 45, said(name)).fix("enable_device", v["gpu_off"].clone(), label, ask.into(), "Switch the graphics card back on.".into());
        i.deliberate = true;
        out.push(i);
    }
    let fx = &v["fx"];
    let effects = fx["transparency"].as_i64() != Some(0) || fx["anim"].as_str() != Some("0");
    if weak && v["sid"].is_string() && fx.is_object() && effects {
        let mut i = Item::new("health.effects", 30, "Transparency and window animations slow this computer down, which has little memory or a slow processor.".into())
            .fix(
                "performance_effects",
                json!({"sid": v["sid"], "fx": fx}),
                "Transparency and animations slow this computer.".into(),
                "Turn them off? You can turn them back on anytime.".into(),
                "Turn off transparency and animations.".into(),
            );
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
        out.push(temp_item(if low { 80 } else { 50 }, temp));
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

/// A login item that still starts a program: a launch agent (`.plist`, read with plutil) or an autostart entry
/// (`.desktop`). One whose program is gone is a leftover of an uninstalled app (issue #52): it isn't counted, and
/// nothing says that app opens at login. What can't be read counts.
pub fn login_item_live(path: &std::path::Path) -> bool {
    match path.extension().and_then(|x| x.to_str()) {
        Some("plist") => {
            let out = std::process::Command::new("/usr/bin/plutil").args(["-convert", "json", "-o", "-"]).arg(path).output();
            let v = out.ok().filter(|o| o.status.success()).and_then(|o| serde_json::from_slice::<Value>(&o.stdout).ok());
            v.is_none_or(|v| launch_agent_live(&v, program_exists))
        }
        Some("desktop") => std::fs::read_to_string(path).map_or(true, |t| autostart_live(&t, program_exists)),
        _ => true,
    }
}

/// A launch agent's program (Program, else the first of ProgramArguments) is there, or isn't a full path.
pub fn launch_agent_live(plist: &Value, exists: impl Fn(&str) -> bool) -> bool {
    let p = plist["Program"].as_str().or_else(|| plist["ProgramArguments"][0].as_str());
    p.is_none_or(|p| !p.starts_with('/') || exists(p))
}

/// An autostart entry (a freedesktop desktop entry) the user hasn't deleted (Hidden=true) whose TryExec, else the
/// program of its Exec, is there.
pub fn autostart_live(desktop: &str, exists: impl Fn(&str) -> bool) -> bool {
    let (mut entry, mut hidden, mut try_exec, mut exec) = (false, false, None, None);
    for l in desktop.lines().map(str::trim) {
        if l.starts_with('[') {
            entry = l == "[Desktop Entry]";
        } else if let Some((k, v)) = l.split_once('=').filter(|_| entry) {
            match k.trim() {
                "Hidden" => hidden = v.trim() == "true",
                "TryExec" => try_exec = Some(v.trim().to_string()),
                "Exec" => exec = v.trim().strip_prefix('"').map_or_else(|| v.split_whitespace().next(), |q| q.split('"').next()).map(String::from),
                _ => {}
            }
        }
    }
    !hidden && try_exec.or(exec).filter(|p| !p.is_empty()).is_none_or(|p| exists(&p))
}

/// A program is there: a full path that exists, or a bare name found on the PATH (or the usual bin folders, as a
/// service's PATH is short). Anything else can't be told and counts as there.
fn program_exists(p: &str) -> bool {
    if p.starts_with('/') {
        return std::path::Path::new(p).exists();
    }
    if p.contains('/') {
        return true;
    }
    let path = std::env::var("PATH").unwrap_or_default();
    path.split(':')
        .chain(["/usr/local/bin", "/usr/bin", "/bin", "/usr/sbin", "/sbin", "/usr/games", "/snap/bin", "/var/lib/flatpak/exports/bin", "/opt/homebrew/bin"])
        .any(|d| !d.is_empty() && std::path::Path::new(d).join(p).exists())
}

// ---- Microsoft Defender in the slow rules (Windows).--------------------------------------------------------------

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
        assert_eq!(offer.iter().map(|i| i.id).collect::<Vec<_>>(), ["health.temp_files", "health.startup_apps"], "the top ones that can be fixed and fit one question");
        let st = items.iter().find(|i| i.id == "health.startup_apps").unwrap();
        assert!(st.problem.starts_with("25 apps start with Windows") && st.problem.contains("Spotify") && !st.problem.contains("Zoom"), "{}", st.problem);
        assert_eq!(st.evidence["apps"].as_array().unwrap().len(), 6);
        let q = question(&offer);
        assert_eq!(q, "Delete 4 GB of temporary files. Stop 6 apps starting with Windows. Do both? Your documents and photos stay.");
        all_translated(&q);
        let three: Vec<&Item> = items.iter().filter(|i| i.fix.is_some()).take(MAX).collect();
        assert!(three.len() == 3 && !crate::fits_short(&question(&three)), "a third would make the question too long");
        assert!(items.iter().find(|i| i.id == "health.effects").unwrap().deliberate, "effects may be the user's choice");
    }

    /// Issue #52: an uninstalled Kaspersky left in Windows Security, a Run entry and a Startup shortcut whose programs
    /// are gone (`gone`, from `winlogic::GONE`): none of them is an antivirus or an app that starts with Windows.
    #[test]
    fn leftovers_of_uninstalled_programs_count_for_nothing() {
        let mut v = old_laptop();
        v["av"] = json!([{"name": "Kaspersky Anti-Virus", "state": 266240, "gone": true}, {"name": "Windows Defender", "state": 397568, "gone": false}]);
        let mut st: Vec<Value> = (0..8).map(|i| startup(&format!("Driver{i}"), None)).collect();
        for n in ["PowerDVD23", "CLMLServer", "Spotify"] {
            let mut s = startup(n, None);
            s["gone"] = json!(true);
            st.push(s);
        }
        v["startup"] = json!(st);
        assert_eq!(active_av(&v["av"]), ["Windows Defender"]);
        let items = windows_items(&v);
        let ids: Vec<&str> = items.iter().map(|i| i.id).collect();
        assert!(!ids.contains(&"health.two_antivirus"), "{ids:?}");
        assert!(!ids.contains(&"health.startup_apps"), "8 live entries are not 'too many', the 3 leftovers start nothing: {ids:?}");
        assert!(items.iter().all(|i| !i.problem.contains("Kaspersky") && !i.problem.contains("PowerDVD")), "{items:?}");
        v["startup"].as_array_mut().unwrap().extend((8..12).map(|i| startup(&format!("Driver{i}"), None)));
        let st = windows_items(&v).into_iter().find(|i| i.id == "health.startup_apps").expect("12 live entries");
        assert!(st.problem.starts_with("12 apps start with Windows"), "{}", st.problem);
    }

    #[test]
    fn login_items_whose_program_is_gone_are_leftovers() {
        let there = |p: &str| p == "/Applications/Zoom.app/Contents/MacOS/zoom" || p == "/usr/bin/syncthing" || p == "syncthing";
        assert!(launch_agent_live(&json!({"Label": "us.zoom", "ProgramArguments": ["/Applications/Zoom.app/Contents/MacOS/zoom", "--tray"]}), there));
        assert!(!launch_agent_live(&json!({"Label": "com.cyberlink.x", "Program": "/Applications/PowerDVD.app/Contents/MacOS/helper"}), there));
        assert!(launch_agent_live(&json!({"Label": "x", "BundleProgram": "Contents/MacOS/x"}), there), "can't tell: counts");
        let entry = |body: &str| format!("[Desktop Entry]\nType=Application\nName=X\n{body}\n[Desktop Action New]\nExec=/gone/too\n");
        assert!(autostart_live(&entry("Exec=syncthing serve --no-browser"), there));
        assert!(autostart_live(&entry("Exec=\"/usr/bin/syncthing\" %U"), there));
        assert!(!autostart_live(&entry("Exec=/opt/powerdvd/pdvd --tray"), there));
        assert!(!autostart_live(&entry("TryExec=/opt/powerdvd/pdvd\nExec=env A=1 sh -c pdvd"), there), "TryExec decides");
        assert!(!autostart_live(&entry("Exec=syncthing\nHidden=true"), there), "Hidden means deleted");
        assert!(autostart_live("[Desktop Entry]\nName=no exec\n", there));
    }

    /// Every sentence of `q` comes out translated in every language, and a question about one item is one short line.
    fn all_translated(q: &str) {
        for l in crate::i18n::locales().into_iter().filter(|l| *l != crate::i18n::BASE) {
            let t = crate::i18n::tr(q, l);
            for s in crate::sentences(q) {
                assert!(!t.contains(&s), "{l}: {s:?} stays English in {t:?}");
            }
            assert!(!t.contains('{'), "{l}: {t}");
        }
    }

    /// The owner on 0.6.0: "Old temporary files: 1 GB. Fix this?" is not explanatory at all. Each offer says what
    /// Autoheal found, what the fix does and, where it could worry, what stays; several share one question.
    #[test]
    fn every_offer_says_what_its_fix_does() {
        let sid = "S-1-5-21-1-2-3-1001";
        let mut one_app: Vec<Value> = (0..10).map(|i| startup(&format!("Driver{i}"), Some("02"))).collect();
        one_app.push(startup("Spotify", None));
        let cases = [
            (windows_items(&json!({"temp": 4.0 * GB})), "Apps and updates left 4 GB of temporary files. Delete them? Your documents and photos stay."),
            (unix_items(0, 100.0 * GB, 256.0 * GB, 4000.0, 8000.0, 2.0 * GB), "Apps and updates left 2 GB of temporary files. Delete them? Your documents and photos stay."),
            (
                windows_items(&json!({"free": 5.0 * GB, "size": 64.0 * GB, "temp": 0.2 * GB})),
                "The main disk is almost full (only 5 GB free). Delete old temporary files? Your documents and photos stay.",
            ),
            (windows_items(&json!({"startup": old_laptop()["startup"]})), "25 apps start with Windows and slow the computer. Stop the 6 not needed at start? You can still open them."),
            (windows_items(&json!({"startup": one_app})), "11 apps start with Windows and slow the computer. Stop Spotify from starting with Windows? You can still open it."),
            (
                windows_items(&json!({"bin": 3.0 * GB, "sid": sid})),
                "The Recycle Bin holds 3 GB of deleted files. Empty it to make room? Those files will be gone for good.",
            ),
            (windows_items(&json!({"plan": "a1841308-3541-4fab-bc81-f71556f20b4a"})), "Power saver is on and slows this computer. Switch to the Balanced plan? You can switch back anytime."),
            (
                windows_items(&json!({"ram_mb": 2048.0, "cpus": 2, "sid": sid, "fx": {"transparency": 1, "anim": "1"}})),
                "Transparency and animations slow this computer. Turn them off? You can turn them back on anytime.",
            ),
            (windows_items(&json!({"gpu_off": {"name": "Radeon RX 6600M"}})), "The Radeon RX 6600M is switched off in Device Manager. Switch it back on?"),
        ];
        let mut all = vec![];
        for (items, want) in cases {
            let q = question(&offered(&items));
            assert_eq!(q, want);
            assert!(crate::fits_short(&q), "one short line in every language: {q}");
            all_translated(&q);
            all.extend(items);
        }
        // Several: what each fix does, one question; the files reassurance once. One short line, as every question.
        let two = [&all[0], &all[6]];
        assert_eq!(question(&two), "Delete 4 GB of temporary files. Switch from Power saver to Balanced. Do both? Your documents and photos stay.");
        let q = question(&[&all[6], &all[7], &all[8]]);
        assert_eq!(q, "Switch from Power saver to Balanced. Turn off transparency and animations. Switch the graphics card back on. Do all 3?");
        let pick = ranked(all.clone());
        let pick = question(&offered(&pick));
        for q in [question(&two), q, pick, question(&[&all[2], &all[7]]), question(&[&all[4], &all[5]]), question(&[&all[3], &all[6]])] {
            assert!(!q.contains("Fix this") && !q.contains("Fix these"), "{q}");
            assert!(crate::fits_short(&q), "{q}");
            all_translated(&q);
        }
    }

    /// A single item with a very long app or device name is still one short line in every language: the name is cut.
    #[test]
    fn a_long_name_is_cut_to_fit_one_line() {
        let long = "Spotify Music Streaming Desktop Client with Podcasts, Audiobooks and Lyrics, Background Helper";
        let gpu = "NVIDIA GeForce RTX 3070 Ti Laptop GPU with Max-Q Design and Dynamic Boost Technology Edition";
        let mut apps: Vec<Value> = (0..10).map(|i| startup(&format!("Driver{i}"), Some("02"))).collect();
        apps.push(startup(long, None));
        for items in [windows_items(&json!({"startup": apps})), windows_items(&json!({"gpu_off": {"name": gpu}}))] {
            let q = question(&offered(&items));
            assert!(crate::fits_short(&q) && q.contains('…'), "{q}");
            all_translated(&q);
            assert!(items[0].problem.contains(long) || items[0].problem.contains(gpu), "the report keeps the whole name");
        }
        // A name that fits stays whole.
        assert_eq!(fit("Spotify", |x| format!("Stop {x}?")), "Spotify");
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
            ask: "Fix it?".into(),
            todo: format!("Fix thing {n}."),
            fix,
            evidence: json!({"n": n}),
            ..Item::new(id, w, format!("Problem {n}."))
        };
        let items = || vec![item("h.x", 10, Some("a"), 1), item("h.y", 90, None, 2), item("h.z", 50, Some("b"), 3), item("h.w", 40, Some("a"), 4), item("h.v", 30, Some("b"), 5)];
        let mut c = Fake::default();
        let r = run(&mut c, true, items(), FIXES, "t1", "slow");
        assert_eq!(r.status, Status::NeedsUser);
        assert_eq!(r.summary, "Fix thing 3. Fix thing 4. Fix thing 5. Do all 3?", "top three with a fix, ranked");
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
            assert_eq!((r.status, r.summary.as_str()), (Status::NeedsUser, "The main disk is almost full (only 5 GB free). Delete old temporary files? Your documents and photos stay."));
            assert!(r.needs_user.is_some_and(|n| n.kind == KIND) && c.ran.is_empty(), "asks first");
            all_translated(&r.summary);
        }
        let many = unix_items(0, 5.0 * GB, 64.0 * GB, 4000.0, 8000.0, 2.0 * GB);
        assert_eq!(offered(&many).iter().map(|i| i.id).collect::<Vec<_>>(), ["health.temp_files"], "one cleanup, not two");
    }

    /// The lab laptop (2026-12-02): the RTX 3070 switched off in Device Manager on purpose, nothing else to say. The
    /// sweep ("is my PC ok") names it and only offers it; the yes switches on exactly that device.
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
        assert_eq!((r.status, r.summary.as_str()), (Status::NeedsUser, "The NVIDIA GeForce RTX 3070 Laptop GPU is switched off in Device Manager. Switch it back on?"));
        assert!(c.ran.is_empty(), "never switched on without the yes");
        assert!(flags(&items).is_empty(), "the first scan never raises it (issue #53)");
        let de = crate::i18n::tr(&r.summary, "de");
        assert!(de.contains("NVIDIA GeForce RTX 3070 Laptop GPU") && !de.contains("switched off"), "{de}");
        all_translated(&r.summary);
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
        // Issue #52: an uninstalled Kaspersky still registered in Windows Security, claiming protection on.
        let stale = json!({"av": [{"name": "Windows Defender", "state": 397568, "gone": false}, {"name": "Kaspersky Anti-Virus", "state": 266240, "gone": true}]});
        assert_eq!(defender_cause(Some(60.0), 4.0, 5.0, &s(stale.clone()), false), Some("slow.defender_busy"), "a leftover is no second antivirus");
        let r = antivirus_report(&s(stale));
        assert_eq!(r["antivirus"], json!([{"name": "Windows Defender", "real_time_protection": true}]), "the assistant never sees the leftover");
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
