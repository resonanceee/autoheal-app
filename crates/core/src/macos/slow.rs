//! Category "slow": disk space (statvfs), memory pressure (kern.memorystatus_* sysctls), processor hogs
//! (`ps` numeric columns in the C locale), Low Power Mode and thermal state (NSProcessInfo).

use super::{Ctx, argv, run, run_all, sc};
use crate::engine::{Fix, FixOutcome, Probe};
use crate::journal::{Journal, Undo};
use crate::{Finding, Layer, NeedsUser};
use FixOutcome::*;
use objc2_foundation::{NSProcessInfo, NSProcessInfoThermalState};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

pub const RULES: &str = include_str!("../../../../rules/macos/slow.toml");

pub const PROBES: &[Probe<Ctx>] = &[
    Probe { name: "disk_space", description: "Checking there is enough free disk space", run: disk },
    Probe { name: "memory", description: "Checking there is enough free memory", run: memory },
    Probe { name: "processor", description: "Checking no program hogs the processor", run: cpu },
    Probe { name: "power_mode", description: "Checking Low Power Mode and the Mac's temperature", run: power },
];

pub const FIXES: &[Fix<Ctx>] = &[
    Fix { name: "clean_temp_files", description: "Delete cache and temporary files older than a week", run: clean_temp_files },
    Fix { name: "empty_trash", description: "Empty the Trash, after the user says yes", run: empty_trash },
    Fix { name: "lower_priority", description: "Make a program that hogs the processor run in the background (lower priority)", run: lower_priority },
    Fix { name: "close_app", description: "Quit a program that uses most of the memory, after the user says yes", run: close_app },
    Fix { name: "low_power_off", description: "Turn Low Power Mode off", run: low_power_off },
];

/// Read-only quick check: the full probes without the Trash walk (it can take seconds on a full Trash).
pub fn quick(c: &mut Ctx) -> Vec<Finding> {
    [disk_space(c, false), memory(c), cpu(c), power(c)].concat()
}

const GB: f64 = 1024.0 * 1024.0 * 1024.0;
/// macOS session and system processes: never re-prioritised or quit.
const PROTECTED: &[&str] = &["loginwindow", "Finder", "Dock", "SystemUIServer", "ControlCenter", "WindowServer", "launchd", "autoheal", "Terminal"];
const DATA_VOLUME: &str = "/System/Volumes/Data";
const WEEK: Duration = Duration::from_secs(7 * 86400);

/// Lab builds only: the lab Mac is someone's daily machine, so its faults stay small and raise the engine's bar
/// instead (lab/macos/cat-slow.sh writes the value).
#[cfg(feature = "lab")]
fn lab_knob(name: &str) -> Option<f64> {
    std::env::var(name).ok()?.parse().ok()
}

/// Nearly full: under 10 GB or under 5% free (same rule as Windows).
pub fn disk_full(free: f64, size: f64) -> bool {
    #[cfg(feature = "lab")]
    if let Some(gb) = lab_knob("AUTOHEAL_LAB_DISK_MIN_GB") {
        return free < gb * GB;
    }
    free < (10.0 * GB).max(0.05 * size)
}

/// kern.memorystatus_level (percent of memory still available) under which the Mac is out of memory.
fn memory_low_level() -> i32 {
    #[cfg(feature = "lab")]
    if let Some(l) = lab_knob("AUTOHEAL_LAB_MEM_LEVEL") {
        return l as i32;
    }
    10
}

fn yes(c: &Ctx, kind: &str) -> bool {
    c.answers.get(kind).is_some_and(|a| crate::is_yes(a))
}

/// Answered, but not yes: the user said no, so the fix is skipped instead of asked again.
fn no(c: &Ctx, kind: &str) -> bool {
    c.answers.get(kind).is_some_and(|a| !crate::is_yes(a))
}

fn gb(b: f64) -> String {
    format!("{:.0} GB", (b / GB).max(1.0))
}

/// (free for users, total) bytes. shortcut: statvfs ignores APFS purgeable space, so "free" can read low
/// while Finder shows more; use NSURLVolumeAvailableCapacityForImportantUsageKey if that misfires.
fn space(path: &str) -> Option<(f64, f64)> {
    let c = std::ffi::CString::new(path).ok()?;
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    (unsafe { libc::statvfs(c.as_ptr(), &mut s) } == 0).then(|| (s.f_bavail as f64 * s.f_frsize as f64, s.f_blocks as f64 * s.f_frsize as f64))
}

/// Home of the user at the desktop (as root), or of the caller.
fn home() -> Option<PathBuf> {
    match sc::console_user() {
        Some((name, _)) if super::is_root() => Some(PathBuf::from("/Users").join(name)),
        _ => std::env::var_os("HOME").map(PathBuf::from),
    }
}

/// Bytes under `dir` in files last modified before `older_than` (None = all); deletes them when `delete`.
/// Symlinks are not followed; unreadable entries are skipped.
fn sweep(dir: &Path, older_than: Option<SystemTime>, delete: bool) -> u64 {
    let Ok(rd) = std::fs::read_dir(dir) else { return 0 };
    let mut total = 0;
    for e in rd.flatten() {
        let Ok(m) = e.path().symlink_metadata() else { continue };
        if m.is_dir() {
            total += sweep(&e.path(), older_than, delete);
            if delete && older_than.is_none() {
                let _ = std::fs::remove_dir(e.path());
            }
        } else if older_than.is_none_or(|t| m.modified().is_ok_and(|mt| mt < t)) && (!delete || std::fs::remove_file(e.path()).is_ok()) {
            total += m.len();
        }
    }
    total
}

fn disk(c: &mut Ctx) -> Vec<Finding> {
    disk_space(c, true)
}

fn disk_space(c: &mut Ctx, with_trash: bool) -> Vec<Finding> {
    let (free, size) = space(DATA_VOLUME).or_else(|| space("/")).unwrap_or((f64::MAX, 0.0));
    // The Trash may be unreadable (privacy protection) when not run as root: then its size is unknown.
    let trash = home().filter(|_| with_trash).and_then(|h| std::fs::read_dir(h.join(".Trash")).ok().map(|_| sweep(&h.join(".Trash"), None, false) as f64));
    let v = json!({"free": free, "size": size, "trash": trash});
    c.bad = v.clone();
    if disk_full(free, size) {
        vec![Finding::bad("slow.disk_full", Layer::Local, &format!("The disk is almost full (only {} free).", gb(free)), v)]
    } else {
        vec![Finding::ok("slow.disk", Layer::Local, "There is enough free disk space.", v)]
    }
}

fn sysctl_i32(name: &str) -> Option<i32> {
    let c = std::ffi::CString::new(name).ok()?;
    let mut v: i32 = 0;
    let mut len = std::mem::size_of::<i32>();
    (unsafe { libc::sysctlbyname(c.as_ptr(), (&mut v as *mut i32).cast(), &mut len, std::ptr::null_mut(), 0) } == 0).then_some(v)
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct Proc {
    pub pid: u32,
    pub uid: u32,
    pub nice: i32,
    /// Memory, MB: resident size from ps; the memory probe raises it to the physical footprint (`footprint_mb`).
    pub mb: f64,
    /// Share of the whole machine (all cores), percent.
    pub pct: f64,
    pub name: String,
    /// Start time (seconds), so a later undo/quit hits the same process, not a reused pid.
    #[serde(default)]
    pub start: u64,
}

/// `ps -axo pid=,uid=,nice=,rss=,pcpu=,comm=` in the C locale; comm (full path, may hold spaces) last.
pub fn parse_ps(out: &str, ncpu: f64) -> Vec<Proc> {
    out.lines()
        .filter_map(|l| {
            let mut f = l.split_whitespace();
            let (pid, uid, nice, rss, pcpu) = (f.next()?.parse().ok()?, f.next()?.parse().ok()?, f.next()?.parse().ok()?, f.next()?.parse::<f64>().ok()?, f.next()?.parse::<f64>().ok()?);
            let comm = f.collect::<Vec<_>>().join(" ");
            let name = comm.rsplit('/').next().unwrap_or(&comm).to_string();
            Some(Proc { pid, uid, nice, mb: rss / 1024.0, pct: pcpu / ncpu.max(1.0), name, start: 0 })
        })
        .collect()
}

fn start_time(pid: u32) -> Option<u64> {
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as i32;
    let n = unsafe { libc::proc_pidinfo(pid as i32, libc::PROC_PIDTBSDINFO, 0, (&mut info as *mut libc::proc_bsdinfo).cast(), size) };
    (n == size).then_some(info.pbi_start_tvsec)
}

/// Memory a process holds, MB: its physical footprint (proc_pid_rusage, the "Memory" column of Activity Monitor),
/// which counts compressed and swapped-out pages. Under memory pressure macOS compresses an app's idle memory, so its
/// resident size (ps rss) shrinks far below what it holds. None: not readable (another user's process, not as root).
fn footprint_mb(pid: u32) -> Option<f64> {
    let mut ri: libc::rusage_info_v0 = unsafe { std::mem::zeroed() };
    // libproc.h idiom: the struct's address cast to rusage_info_t * (the kernel fills the struct itself).
    let buf = (&mut ri as *mut libc::rusage_info_v0).cast::<libc::rusage_info_t>();
    (unsafe { libc::proc_pid_rusage(pid as i32, libc::RUSAGE_INFO_V0, buf) } == 0).then(|| ri.ri_phys_footprint as f64 / 1048576.0)
}

/// Programs of the user at the desktop (or of the caller): system daemons are never touched.
fn user_procs() -> Vec<Proc> {
    let uid = sc::console_user().map(|u| u.1).unwrap_or_else(|| unsafe { libc::getuid() });
    let ncpu = NSProcessInfo::processInfo().activeProcessorCount() as f64;
    parse_ps(&run("ps", &["-axo", "pid=,uid=,nice=,rss=,pcpu=,comm="]).unwrap_or_default(), ncpu)
        .into_iter()
        .filter(|p| p.uid == uid && p.pid != std::process::id() && !PROTECTED.contains(&p.name.as_str()))
        .collect()
}

/// A single program using at least half the machine at normal (or higher) priority.
pub fn cpu_hog(procs: &[Proc]) -> Option<&Proc> {
    procs.iter().filter(|p| p.pct >= 50.0 && p.nice <= 0).max_by(|a, b| a.pct.total_cmp(&b.pct))
}

/// The program to offer quitting when memory is low: one that alone holds at least a fifth of the RAM.
pub fn memory_hog(procs: &[Proc], total_mb: f64) -> Option<&Proc> {
    procs.iter().max_by(|a, b| a.mb.total_cmp(&b.mb)).filter(|p| p.mb >= 0.2 * total_mb)
}

/// The process as journal/question evidence, with its start time to tell it from a later one with the same pid.
fn identify(p: &Proc) -> Value {
    json!(Proc { start: start_time(p.pid).unwrap_or(0), ..p.clone() })
}

fn memory(c: &mut Ctx) -> Vec<Finding> {
    // kern.memorystatus_vm_pressure_level: 1 normal, 2 warning, 4 critical (what Activity Monitor's graph shows).
    let (pressure, level) = (sysctl_i32("kern.memorystatus_vm_pressure_level"), sysctl_i32("kern.memorystatus_level"));
    let total_mb = NSProcessInfo::processInfo().physicalMemory() as f64 / 1048576.0;
    let mut procs = user_procs();
    for p in &mut procs {
        p.mb = p.mb.max(footprint_mb(p.pid).unwrap_or(0.0));
    }
    procs.sort_by(|a, b| b.mb.total_cmp(&a.mb));
    procs.truncate(5);
    c.bad = memory_hog(&procs, total_mb).map(identify).unwrap_or_default();
    let v = json!({"pressure_level": pressure, "free_percent": level, "total_mb": total_mb.round(), "top": procs});
    if pressure.is_some_and(|p| p >= 4) || level.is_some_and(|l| l < memory_low_level()) {
        vec![Finding::bad("slow.memory_low", Layer::Local, "The Mac is almost out of memory.", v)]
    } else {
        vec![Finding::ok("slow.memory", Layer::Local, "There is enough free memory.", v)]
    }
}

fn cpu(c: &mut Ctx) -> Vec<Finding> {
    let mut procs = user_procs();
    procs.sort_by(|a, b| b.pct.total_cmp(&a.pct));
    procs.truncate(5);
    let v = json!(procs);
    match cpu_hog(&procs) {
        Some(p) => {
            c.bad = identify(p);
            vec![Finding::bad("slow.cpu_hog", Layer::Local, &format!("The program \"{}\" keeps the processor busy.", p.name), v)]
        }
        None => vec![Finding::ok("slow.cpu", Layer::Local, "No program is hogging the processor.", v)],
    }
}

fn power(c: &mut Ctx) -> Vec<Finding> {
    let pi = NSProcessInfo::processInfo();
    let (low, thermal) = (pi.isLowPowerModeEnabled(), pi.thermalState());
    let v = json!({"low_power_mode": low, "thermal_state": thermal.0});
    c.bad = v.clone();
    if low {
        vec![Finding::bad("slow.power_saver", Layer::Local, "Low Power Mode is on, which slows the Mac down.", v)]
    } else if thermal.0 >= NSProcessInfoThermalState::Serious.0 {
        vec![Finding::bad("slow.too_hot", Layer::Local, "The Mac is very hot, so it slows itself down to cool off.", v)]
    } else {
        vec![Finding::ok("slow.power", Layer::Local, "The Mac runs at full speed and is not overheating.", v)]
    }
}

/// Nothing to journal: cache and temporary files older than a week are what apps rebuild on their own.
fn clean_temp_files(_: &mut Ctx, _: &mut Journal) -> FixOutcome {
    let cut = SystemTime::now() - WEEK;
    let mut dirs = vec![PathBuf::from("/private/var/tmp"), PathBuf::from("/Library/Caches")];
    if let Some(h) = home() {
        dirs.push(h.join("Library/Caches"));
    }
    let freed: u64 = dirs.iter().map(|d| sweep(d, Some(cut), true)).sum();
    if freed < 1024 * 1024 {
        Skipped("There were no old cache or temporary files to delete.".into())
    } else {
        Applied(format!("Deleted {} of old cache and temporary files.", gb(freed as f64)))
    }
}

/// Asks first: files in the Trash are the user's data and emptying it can't be undone.
fn empty_trash(c: &mut Ctx, _: &mut Journal) -> FixOutcome {
    let bin = c.bad["trash"].as_f64().unwrap_or(0.0);
    if bin < GB {
        return Skipped("The Trash is (nearly) empty.".into());
    }
    if no(c, "confirm_empty_trash") {
        return Skipped("You chose to keep the Trash as it is.".into());
    }
    if !yes(c, "confirm_empty_trash") {
        return NeedsUser(NeedsUser {
            router: None,
            kind: "confirm_empty_trash".into(),
            ssid: None,
            query: None,
            options: vec![],
            prompt: format!("The Trash holds {} of deleted files. Empty it to make room? Those files will be gone for good.", gb(bin)),
        });
    }
    let Some(h) = home() else { return Failed("Could not find the Trash.".into()) };
    let freed = sweep(&h.join(".Trash"), None, true);
    Applied(format!("Emptied the Trash and freed {}.", gb(freed as f64)))
}

/// The flagged process, only if it is still the same one (pid + start time).
fn same_process(c: &Ctx) -> Option<Proc> {
    let p: Proc = serde_json::from_value(c.bad.clone()).ok()?;
    (p.start != 0 && start_time(p.pid) == Some(p.start)).then_some(p)
}

fn lower_priority(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let Some(p) = same_process(c) else { return Skipped("No program to slow down.".into()) };
    let pid = p.pid.to_string();
    // shortcut: undo renices by pid without re-checking the start time; a reused pid only gets its priority set.
    if let Err(e) = j.record("lower_priority", Undo::Exec { cmds: vec![argv(&["renice", &p.nice.to_string(), "-p", &pid])] }) {
        return Failed(format!("Could not save the undo record, so nothing was changed ({e})."));
    }
    match run_all(&[argv(&["renice", "20", "-p", &pid])]) {
        Ok(()) => Applied(format!("\"{}\" was using all the processor; it now runs in the background so the rest of the Mac is fast again. If you don't need it, quit it.", p.name)),
        Err(e) => Failed(format!("Changing the priority of {} failed: {e}", p.name)),
    }
}

/// Pending quit question, so a "yes" only ever quits the program it was asked about.
fn pending_path() -> PathBuf {
    crate::data_dir().join("pending-close.json")
}

fn close_app(c: &mut Ctx, _: &mut Journal) -> FixOutcome {
    let Some(p) = same_process(c) else { return Skipped("No single program is using most of the memory.".into()) };
    let asked: Value = std::fs::read_to_string(pending_path()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    let same = asked["pid"] == c.bad["pid"] && asked["start"] == c.bad["start"];
    if no(c, "confirm_close_app") {
        let _ = std::fs::remove_file(pending_path());
        return Skipped(format!("You chose to leave \"{}\" open.", p.name));
    }
    if !(yes(c, "confirm_close_app") && same) {
        let _ = std::fs::write(pending_path(), c.bad.to_string());
        return NeedsUser(NeedsUser {
            router: None,
            kind: "confirm_close_app".into(),
            ssid: None,
            query: None,
            options: vec![],
            prompt: format!("\"{}\" is using most of the Mac's memory. Quit it? Anything not saved in it will be lost.", p.name),
        });
    }
    let _ = std::fs::remove_file(pending_path());
    // Nothing to journal: a quit program can't be reopened in the state it was; the user agreed to that.
    match run_all(&[argv(&["kill", "-TERM", &p.pid.to_string()])]) {
        Ok(()) => Applied(format!("Quit \"{}\", which was using most of the memory.", p.name)),
        Err(e) => Failed(format!("Quitting {} failed: {e}", p.name)),
    }
}

/// Power sources whose saved setting has Low Power Mode on: `pmset -g custom` sections ("Battery Power:",
/// "AC Power:"); pmset output is not localized.
pub fn low_power_sources(custom: &str) -> Vec<&'static str> {
    let mut out = vec![];
    let mut flag = "";
    for l in custom.lines() {
        if l.starts_with("Battery Power") {
            flag = "-b";
        } else if l.starts_with("AC Power") {
            flag = "-c";
        } else if l.split_whitespace().collect::<Vec<_>>() == ["lowpowermode", "1"] && !flag.is_empty() && !out.contains(&flag) {
            out.push(flag);
        }
    }
    out
}

/// The sources to switch off: only the one the Mac draws from now (`pmset -g ps` first line, "Now drawing from
/// 'AC Power'"), so a Low Power Mode the user keeps for battery only survives a fix made on the charger. All that
/// are on when the source is unknown.
pub fn low_power_targets(custom: &str, ps: &str) -> Vec<&'static str> {
    let on = low_power_sources(custom);
    let now = match ps.lines().next().unwrap_or("") {
        l if l.contains("'AC Power'") => "-c",
        l if l.contains("'Battery Power'") => "-b",
        _ => "",
    };
    if on.contains(&now) { vec![now] } else { on }
}

fn low_power_off(_: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let on = low_power_targets(&run("pmset", &["-g", "custom"]).unwrap_or_default(), &run("pmset", &["-g", "ps"]).unwrap_or_default());
    if on.is_empty() {
        return Skipped("Low Power Mode is not switched on in the power settings.".into());
    }
    if let Err(e) = j.record("low_power_off", Undo::Exec { cmds: on.iter().map(|f| argv(&["pmset", f, "lowpowermode", "1"])).collect() }) {
        return Failed(format!("Could not save the undo record, so nothing was changed ({e})."));
    }
    match run_all(&on.iter().map(|f| argv(&["pmset", f, "lowpowermode", "0"])).collect::<Vec<_>>()) {
        Ok(()) => Applied("Turned Low Power Mode off, so the Mac runs at full speed.".into()),
        Err(e) => Failed(format!("Changing the power settings failed: {e}")),
    }
}

impl crate::health::Target for Ctx {
    fn bad(&mut self) -> &mut Value {
        &mut self.bad
    }
}

/// The health sweep's fixes on a Mac (`crate::health`).
const HEALTH_FIXES: &[Fix<Ctx>] = &[Fix { name: "clean_temp_files", description: "Delete cache and temporary files older than a week", run: clean_temp_files }];

/// What the health sweep finds on this Mac (read-only): disk, old caches, memory, login items (launch agents of the
/// user at the desktop and of every user whose program is still there; macOS's own live in /System).
pub fn health_items() -> Vec<crate::health::Item> {
    let (free, size) = space(DATA_VOLUME).or_else(|| space("/")).unwrap_or((f64::MAX, 0.0));
    let cut = SystemTime::now() - WEEK;
    let mut dirs = vec![PathBuf::from("/private/var/tmp"), PathBuf::from("/Library/Caches")];
    let mut agents = vec![PathBuf::from("/Library/LaunchAgents")];
    if let Some(h) = home() {
        dirs.push(h.join("Library/Caches"));
        agents.push(h.join("Library/LaunchAgents"));
    }
    let temp: u64 = dirs.iter().map(|d| sweep(d, Some(cut), false)).sum();
    let plists = |d: &PathBuf| {
        std::fs::read_dir(d).into_iter().flatten().flatten().filter(|e| e.path().extension().is_some_and(|x| x == "plist") && crate::health::login_item_live(&e.path())).count()
    };
    let total_mb = NSProcessInfo::processInfo().physicalMemory() as f64 / 1048576.0;
    let avail_mb = sysctl_i32("kern.memorystatus_level").map_or(f64::MAX, |l| total_mb * l as f64 / 100.0);
    crate::health::unix_items(agents.iter().map(plists).sum(), free, size, avail_mb, total_mb, temp as f64)
}

/// The sweep as a rules run (`crate::health::run`).
pub fn health(fix: bool, answers: std::collections::HashMap<String, String>) -> crate::Report {
    crate::health::run(&mut Ctx::new(None, answers), fix, health_items(), HEALTH_FIXES, &crate::new_run_id(), crate::health::CATEGORY)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(name: &str, nice: i32, pct: f64, mb: f64) -> Proc {
        Proc { pid: 1, uid: 501, nice, mb, pct, name: name.into(), start: 0 }
    }

    #[test]
    fn disk_rule() {
        assert!(disk_full(9.0 * GB, 100.0 * GB));
        assert!(disk_full(40.0 * GB, 1000.0 * GB));
        assert!(!disk_full(60.0 * GB, 1000.0 * GB));
    }

    #[test]
    fn ps_parsing() {
        let out = "  412   501   0  204800  95.5 /Applications/Some App.app/Contents/MacOS/Some App\n    1     0   0   9000   0.0 /sbin/launchd\nbad line\n";
        let v = parse_ps(out, 1.0);
        assert_eq!(v.len(), 2);
        assert_eq!((v[0].pid, v[0].name.as_str(), v[0].mb, v[0].pct), (412, "Some App", 200.0, 95.5));
        assert_eq!(parse_ps(out, 4.0)[0].pct, 95.5 / 4.0);
    }

    #[test]
    fn hogs() {
        assert_eq!(cpu_hog(&[p("a", 0, 30.0, 0.0), p("game", 0, 80.0, 0.0)]).map(|x| x.name.as_str()), Some("game"));
        assert!(cpu_hog(&[p("game", 20, 90.0, 0.0)]).is_none(), "already background priority");
        assert_eq!(memory_hog(&[p("a", 0, 0.0, 1000.0), p("b", 0, 0.0, 5000.0)], 16000.0).map(|x| x.name.as_str()), Some("b"));
        assert!(memory_hog(&[p("b", 0, 0.0, 5000.0)], 32000.0).is_none());
    }

    #[test]
    fn pmset_sections() {
        let laptop = "Battery Power:\n lowpowermode         1\n sleep                1\nAC Power:\n lowpowermode         0\n";
        assert_eq!(low_power_sources(laptop), ["-b"]);
        assert!(low_power_sources("AC Power:\n lowpowermode 0\n").is_empty());
    }

    /// The lab's memory hog showed 375 MB resident while it held 6 GB (paged out while idle): the footprint counts it.
    #[test]
    fn footprint_counts_memory_held() {
        let pid = std::process::id();
        let before = footprint_mb(pid).expect("own footprint is readable");
        let held = vec![1u8; 64 << 20];
        let after = footprint_mb(pid).unwrap();
        assert!(after - before >= 60.0, "footprint {before} -> {after} MB after touching 64 MB");
        assert_eq!(held.iter().map(|&b| b as usize).sum::<usize>(), 64 << 20);
        assert!(footprint_mb(u32::MAX >> 1).is_none(), "no such process");
    }

    #[test]
    fn low_power_off_keeps_the_other_source() {
        let both = "Battery Power:\n lowpowermode         1\nAC Power:\n lowpowermode         1\n";
        let ac = "Now drawing from 'AC Power'\n -InternalBattery-0 (id=1)\t86%; charging\n";
        assert_eq!(low_power_targets(both, ac), ["-c"], "on the charger: battery-only Low Power Mode stays");
        assert_eq!(low_power_targets(both, "Now drawing from 'Battery Power'\n"), ["-b"]);
        assert_eq!(low_power_targets(both, ""), ["-b", "-c"], "source unknown: every one that is on");
        let battery_only = "Battery Power:\n lowpowermode 1\nAC Power:\n lowpowermode 0\n";
        assert_eq!(low_power_targets(battery_only, ac), ["-b"], "the setting that is on is the one turned off");
    }

    #[test]
    fn sweep_only_old_files() {
        let d = std::env::temp_dir().join(format!("autoheal-sweep-{}", std::process::id()));
        std::fs::create_dir_all(d.join("sub")).unwrap();
        std::fs::write(d.join("sub/new.bin"), vec![0u8; 100]).unwrap();
        assert_eq!(sweep(&d, Some(SystemTime::now() - WEEK), true), 0, "fresh files stay");
        assert!(d.join("sub/new.bin").exists());
        assert_eq!(sweep(&d, None, false), 100);
        std::fs::remove_dir_all(d).unwrap();
    }
}
