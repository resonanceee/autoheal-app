//! Category "slow" on Linux: disk space (`df`, / and /home), memory (/proc/meminfo, PSI /proc/pressure/memory when the
//! kernel has it, swap traffic from /proc/vmstat), a program of the user at the screen hogging the processor
//! (/proc/<pid>/stat sampled twice), power (powerprofilesctl; else the cpufreq governor; an NVIDIA Jetson's power mode
//! from /etc/nvpmodel.conf, reported only, never changed), and the user's Trash (~/.local/share/Trash).

use super::{Ctx, session};
use crate::engine::{Fix, FixOutcome, Probe};
use crate::journal::{Journal, Undo};
use crate::{Finding, Layer, NeedsUser};
use FixOutcome::*;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::path::Path;
use std::time::Duration;

pub const RULES: &str = include_str!("../../../../rules/linux/slow.toml");

pub const PROBES: &[Probe<Ctx>] = &[
    Probe { name: "disk_space", description: "Checking there is enough free disk space", run: disk },
    Probe { name: "memory", description: "Checking there is enough free memory", run: memory },
    Probe { name: "processor", description: "Checking no program hogs the processor", run: cpu },
    Probe { name: "power_mode", description: "Checking the power settings", run: power },
];

pub const FIXES: &[Fix<Ctx>] = &[
    Fix { name: "clean_temp_files", description: "Delete temporary files unused for 10 days and the picture thumbnail cache", run: clean_temp_files },
    Fix { name: "empty_trash", description: "Empty the Trash, after the user says yes", run: empty_trash },
    Fix { name: "lower_priority", description: "Make a program that hogs the processor run in the background (lower priority)", run: lower_priority },
    Fix { name: "balanced_power", description: "Set the power mode back to Balanced", run: balanced_power },
];

/// Read-only and well under 1 s: no Trash walk, no swap sampling, a short processor sample.
pub fn quick(c: &mut Ctx) -> Vec<Finding> {
    [disk_space(c, false), memory_sample(c, None), cpu_sample(c, QUICK_SAMPLE), power(c)].concat()
}

const GB: f64 = 1024.0 * 1024.0 * 1024.0;
/// Processor share is measured over this window ("sustained", like Windows' 3 s); the quick check uses the short one.
const SAMPLE: Duration = Duration::from_secs(2);
const QUICK_SAMPLE: Duration = Duration::from_millis(500);
/// The desktop itself is never re-prioritised (comm names, at most 15 characters).
const PROTECTED: &[&str] =
    &["gnome-shell", "Xorg", "Xwayland", "gnome-session-b", "mutter", "kwin_x11", "kwin_wayland", "plasmashell", "pipewire", "wireplumber", "pulseaudio", "systemd", "dbus-daemon", "autoheal"];

fn gb(b: f64) -> String {
    format!("{:.0} GB", (b / GB).max(1.0))
}

/// Free space under which the disk counts as nearly full: 10 GB (same rule as Windows and macOS).
fn min_free() -> f64 {
    // Lab builds only: the lab box must keep 10 GB free, so its disk faults raise the bar instead (lab/cat-linux.sh).
    #[cfg(feature = "lab")]
    if let Some(gb) = std::env::var("AUTOHEAL_LAB_DISK_MIN_GB").ok().and_then(|v| v.parse::<f64>().ok()) {
        return gb * GB;
    }
    10.0 * GB
}

/// Nearly full: under 10 GB or under 5% free.
pub fn disk_full(free: f64, size: f64) -> bool {
    free < min_free().max(0.05 * size)
}

/// `df -B1 --output=source,target,avail,size` (C locale): (mount point, free bytes, size bytes), one per filesystem.
pub fn parse_df(out: &str) -> Vec<(String, f64, f64)> {
    let mut seen = vec![];
    let mut v = vec![];
    for l in out.lines().skip(1) {
        let f: Vec<&str> = l.split_whitespace().collect();
        let [source, mid @ .., avail, size] = f.as_slice() else { continue };
        let (Ok(avail), Ok(size)) = (avail.parse::<f64>(), size.parse::<f64>()) else { continue };
        if !mid.is_empty() && !seen.contains(source) {
            seen.push(*source);
            v.push((mid.join(" "), avail, size));
        }
    }
    v
}

/// Bytes of the files under `dir` (symlinks not followed, unreadable entries skipped).
fn size(dir: &Path) -> u64 {
    let Ok(rd) = std::fs::read_dir(dir) else { return 0 };
    rd.flatten()
        .filter_map(|e| Some((e.path(), e.path().symlink_metadata().ok()?)))
        .map(|(p, m)| if m.is_dir() { size(&p) } else { m.len() })
        .sum()
}

fn trash_dir(home: &str) -> String {
    format!("{home}/.local/share/Trash")
}

fn disk(c: &mut Ctx) -> Vec<Finding> {
    disk_space(c, true)
}

fn disk_space(c: &mut Ctx, with_trash: bool) -> Vec<Finding> {
    let fs = parse_df(&c.run(&["df", "-B1", "--output=source,target,avail,size", "/", "/home"]).unwrap_or_default());
    let trash = if with_trash { c.session().map(|s| size(&c.path(&trash_dir(&s.home)))) } else { None };
    let v = json!({"filesystems": fs.iter().map(|(m, f, s)| json!({"mount": m, "free": f, "size": s})).collect::<Vec<_>>(), "trash": trash});
    c.bad = v.clone();
    match fs.iter().find(|(_, free, size)| disk_full(*free, *size)) {
        Some((_, free, _)) => vec![Finding::bad("slow.disk_full", Layer::Local, &format!("The disk is almost full (only {} free).", gb(*free)), v)],
        None => vec![Finding::ok("slow.disk", Layer::Local, "There is enough free disk space.", v)],
    }
}

/// A `Key:   value kB` line of /proc/meminfo, in bytes.
fn meminfo(text: &str, key: &str) -> Option<f64> {
    text.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix(':')?.split_whitespace().next()?.parse::<f64>().ok()).map(|kb| kb * 1024.0)
}

/// `full avg10=` of /proc/pressure/memory: share of the last 10 s in which every task waited for memory.
pub fn psi_full_avg10(text: &str) -> Option<f64> {
    text.lines().find_map(|l| l.strip_prefix("full ")?.split_whitespace().find_map(|f| f.strip_prefix("avg10="))?.parse().ok())
}

/// Pages swapped in plus out since boot (/proc/vmstat).
fn swapped_pages(text: &str) -> Option<u64> {
    let get = |k: &str| text.lines().find_map(|l| l.strip_prefix(k)?.strip_prefix(' ')?.trim().parse::<u64>().ok());
    Some(get("pswpin")? + get("pswpout")?)
}

/// Thrashing: tasks stall on memory (PSI full ≥ 10%), or (kernels without PSI) at least 10 MB/s of 4 KiB pages go to
/// and from swap.
pub fn thrashing(psi_full: Option<f64>, pages_per_s: Option<f64>) -> bool {
    psi_full.is_some_and(|p| p >= 10.0) || pages_per_s.is_some_and(|r| r >= 2560.0)
}

fn memory(c: &mut Ctx) -> Vec<Finding> {
    memory_sample(c, Some(SAMPLE / 4))
}

fn memory_sample(c: &mut Ctx, sample: Option<Duration>) -> Vec<Finding> {
    let m = c.read("/proc/meminfo");
    let (total, avail) = (meminfo(&m, "MemTotal").unwrap_or(0.0), meminfo(&m, "MemAvailable").unwrap_or(f64::MAX));
    let swap_used = meminfo(&m, "SwapTotal").unwrap_or(0.0) - meminfo(&m, "SwapFree").unwrap_or(0.0);
    let psi = psi_full_avg10(&c.read("/proc/pressure/memory"));
    let rate = sample.filter(|_| psi.is_none() && swap_used > 0.0).and_then(|d| {
        let a = swapped_pages(&c.read("/proc/vmstat"))?;
        std::thread::sleep(d);
        Some(swapped_pages(&c.read("/proc/vmstat"))?.saturating_sub(a) as f64 / d.as_secs_f64())
    });
    let mb = |b: f64| (b / 1048576.0).round();
    let v = json!({"total_mb": mb(total), "available_mb": mb(avail.min(total)), "swap_used_mb": mb(swap_used), "psi_full_avg10": psi, "swap_pages_per_s": rate});
    c.bad = v.clone();
    if avail < 0.1 * total {
        vec![Finding::bad("slow.memory_low", Layer::Local, "The computer is almost out of memory.", v)]
    } else if thrashing(psi, rate) {
        vec![Finding::bad("slow.swap_thrashing", Layer::Local, "The computer keeps moving memory to and from the disk (swap).", v)]
    } else {
        vec![Finding::ok("slow.memory", Layer::Local, "There is enough free memory.", v)]
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct Proc {
    pub pid: u32,
    pub name: String,
    pub nice: i32,
    /// Share of the whole machine (all cores) during the sample, percent.
    pub pct: f64,
    /// Start time (clock ticks after boot), so a later fix or undo hits the same process, not a reused pid.
    pub start: u64,
}

/// /proc/<pid>/stat: (name, utime+stime ticks, nice, start ticks). The name sits in parentheses and may hold anything.
pub fn parse_stat(s: &str) -> Option<(String, u64, i32, u64)> {
    let (l, r) = (s.find('(')?, s.rfind(')')?);
    let f: Vec<&str> = s.get(r + 1..)?.split_whitespace().collect();
    // f[0] is field 3 (state); utime 14, stime 15, nice 19, starttime 22 (proc(5)).
    let num = |i: usize| f.get(i)?.parse::<u64>().ok();
    Some((s.get(l + 1..r)?.to_string(), num(11)? + num(12)?, f.get(16)?.parse().ok()?, num(19)?))
}

/// All cores' ticks so far: the first eight numbers of /proc/stat's `cpu` line.
pub fn total_ticks(stat: &str) -> Option<u64> {
    let l = stat.lines().next()?.strip_prefix("cpu ")?;
    l.split_whitespace().take(8).map(|x| x.parse::<u64>().ok()).sum()
}

/// (pid, stat) of every process whose real uid is `uid`.
fn procs_of(c: &Ctx, uid: u32) -> Vec<(u32, (String, u64, i32, u64))> {
    let mut v = vec![];
    for e in std::fs::read_dir(c.path("/proc")).into_iter().flatten().flatten() {
        let Some(pid) = e.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else { continue };
        let owner = c.read(&format!("/proc/{pid}/status")).lines().find_map(|l| l.strip_prefix("Uid:")?.split_whitespace().next()?.parse::<u32>().ok());
        if owner == Some(uid) && pid != std::process::id() {
            if let Some(st) = parse_stat(&c.read(&format!("/proc/{pid}/stat"))) {
                v.push((pid, st));
            }
        }
    }
    v
}

/// The user's busiest programs over `d`, busiest first (top 5, the desktop itself left out).
fn sample_procs(c: &Ctx, uid: u32, d: Duration) -> Vec<Proc> {
    let (t0, a) = (total_ticks(&c.read("/proc/stat")), procs_of(c, uid));
    std::thread::sleep(d);
    let (t1, b) = (total_ticks(&c.read("/proc/stat")), procs_of(c, uid));
    let dt = t1.zip(t0).map_or(0, |(x, y)| x.saturating_sub(y)).max(1) as f64;
    let mut v: Vec<Proc> = b
        .into_iter()
        .filter(|(_, (name, ..))| !protected(name))
        .filter_map(|(pid, (name, ticks, nice, start))| {
            let (_, (_, before, _, _)) = a.iter().find(|(p, s)| *p == pid && s.3 == start)?;
            Some(Proc { pid, name, nice, pct: (ticks.saturating_sub(*before) as f64 * 1000.0 / dt).round() / 10.0, start })
        })
        .collect();
    v.sort_by(|x, y| y.pct.total_cmp(&x.pct));
    v.truncate(5);
    v
}

fn protected(name: &str) -> bool {
    PROTECTED.contains(&name) || name.starts_with("gsd-")
}

/// A single program using at least half the machine at normal (or higher) priority.
pub fn cpu_hog(procs: &[Proc]) -> Option<&Proc> {
    procs.iter().filter(|p| p.pct >= 50.0 && p.nice <= 0).max_by(|a, b| a.pct.total_cmp(&b.pct))
}

fn cpu(c: &mut Ctx) -> Vec<Finding> {
    cpu_sample(c, SAMPLE)
}

fn cpu_sample(c: &mut Ctx, d: Duration) -> Vec<Finding> {
    // System services are never touched: only the programs of the person at the screen.
    let Some(s) = c.session() else {
        return vec![Finding::ok("slow.cpu", Layer::Local, "Nobody is signed in at the screen, so there were no programs to check.", json!({}))];
    };
    let top = sample_procs(c, s.uid, d);
    let v = json!(top);
    match cpu_hog(&top) {
        Some(p) => {
            c.bad = json!(p);
            vec![Finding::bad("slow.cpu_hog", Layer::Local, &format!("The program \"{}\" keeps the processor busy.", p.name), v)]
        }
        None => vec![Finding::ok("slow.cpu", Layer::Local, "No program is hogging the processor.", v)],
    }
}

/// Name of the current NVIDIA Jetson power mode: `pmode:NNNN` in /var/lib/nvpmodel/status, named by the
/// `< POWER_MODEL ID=n NAME=x >` lines of /etc/nvpmodel.conf. None on other machines.
pub fn jetson_mode(conf: &str, status: &str) -> Option<String> {
    let digits: String = status.trim().strip_prefix("pmode:")?.chars().take_while(char::is_ascii_digit).collect();
    let id: u32 = digits.parse().ok()?;
    conf.lines().find_map(|l| {
        let l = l.trim().strip_prefix("< POWER_MODEL ")?.strip_suffix('>')?;
        let get = |k: &str| l.split_whitespace().find_map(|f| f.strip_prefix(k));
        (get("ID=")?.parse::<u32>().ok()? == id).then(|| get("NAME=").map(String::from)).flatten()
    })
}

/// The `powersave` governor pins the processor to its lowest speed, except under intel_pstate / amd-pstate-epp,
/// where it is the normal dynamic mode.
pub fn powersave_governor(governor: &str, driver: &str) -> bool {
    governor == "powersave" && !matches!(driver, "intel_pstate" | "amd-pstate-epp")
}

fn power(c: &mut Ctx) -> Vec<Finding> {
    let profile = c.run(&["powerprofilesctl", "get"]).ok().map(|s| s.trim().to_string());
    let (governor, driver) = (c.read("/sys/devices/system/cpu/cpu0/cpufreq/scaling_governor"), c.read("/sys/devices/system/cpu/cpu0/cpufreq/scaling_driver"));
    let jetson = jetson_mode(&c.read("/etc/nvpmodel.conf"), &c.read("/var/lib/nvpmodel/status"));
    let v = json!({"profile": profile, "governor": governor, "cpufreq_driver": driver, "jetson_power_mode": jetson});
    c.bad = v.clone();
    if profile.as_deref() == Some("power-saver") {
        vec![Finding::bad("slow.power_saver", Layer::Local, "Power saver mode is on, which slows the computer down.", v)]
    } else if profile.is_none() && powersave_governor(&governor, &driver) {
        vec![Finding::bad("slow.cpu_powersave", Layer::Local, "The processor is set to always run at its lowest speed.", v)]
    } else if let Some(m) = jetson.filter(|m| !m.starts_with("MAXN")) {
        let mut v = v;
        v["mode"] = json!(m);
        vec![Finding::bad("slow.power_limited", Layer::Local, &format!("The NVIDIA power mode is {m}, which limits the speed."), v)]
    } else {
        vec![Finding::ok("slow.power", Layer::Local, "The power settings allow full speed.", v)]
    }
}

/// Journal first; a journal we can't write means we don't touch the machine.
fn record(j: &mut Journal, fix: &str, cmds: Vec<Vec<String>>) -> Result<(), FixOutcome> {
    j.record(fix, Undo::Exec { cmds }).map(|_| ()).map_err(|e| Failed(format!("Could not save the undo record, so nothing was changed ({e}).")))
}

/// Bytes `find -printf '%s\n'` reported (a failed run deleted nothing we count).
fn sizes(out: Result<String, String>) -> f64 {
    out.unwrap_or_default().lines().filter_map(|l| l.trim().parse::<f64>().ok()).sum()
}

/// Nothing to journal: these are files programs recreate on their own. /tmp as root with GNU find: `-delete` removes
/// relative to the directory it walked without following symlinks, so a file swapped for a link meanwhile can't
/// point it elsewhere; regular files only, unused (modified and read) for over 10 days, hidden top-level entries (X11
/// locks, sockets) and other services' private folders left alone. Thumbnails: as the user, in their own home.
fn clean_temp_files(c: &mut Ctx, _: &mut Journal) -> FixOutcome {
    let tmp = [
        "find", "/tmp", "-xdev", "-mindepth", "1", "-type", "f", "-mtime", "+10", "-atime", "+10", "!", "-path", "/tmp/.*", "!", "-path", "/tmp/systemd-private-*", "!", "-path",
        "/tmp/snap-private-tmp/*", "-printf", "%s\\n", "-delete",
    ];
    let mut freed = sizes(c.run(&tmp));
    if let Some(s) = c.session() {
        let thumbs = format!("{}/.cache/thumbnails", s.home);
        if c.path(&thumbs).is_dir() {
            freed += sizes(session::run_as(c, &s, &["find", &thumbs, "-xdev", "-mindepth", "1", "-type", "f", "-printf", "%s\\n", "-delete"]));
        }
    }
    if freed < 1024.0 * 1024.0 {
        Skipped("There were no old temporary files to delete.".into())
    } else {
        Applied(format!("Deleted {} of old temporary files and thumbnails.", gb(freed)))
    }
}

/// Asks first: the files in the Trash are the user's and emptying it can't be undone. Only the Trash of the person at
/// the screen, and only when they (or an administrator at the command line) asked. Emptied by GIO in their session,
/// as on the desktop (`gio trash --empty`), never by root deleting in their home.
fn empty_trash(c: &mut Ctx, _: &mut Journal) -> FixOutcome {
    let bin = c.bad["trash"].as_f64().unwrap_or(0.0);
    if bin < GB {
        return Skipped("The Trash is (nearly) empty.".into());
    }
    let Some(s) = c.session() else { return Skipped("Nobody is signed in at the screen, so there is no Trash to empty.".into()) };
    if crate::run_user().is_some_and(|u| u != s.uid.to_string()) {
        return Skipped("Only the person signed in at this computer can empty their Trash.".into());
    }
    const KIND: &str = "confirm_empty_trash";
    let prompt = format!("The Trash holds {} of deleted files. Empty it to make room? Those files will be gone for good.", gb(bin));
    if c.answers.get(KIND).is_some_and(|a| !crate::is_yes(a)) {
        let _ = crate::take_question(KIND);
        return Skipped("You chose to keep the Trash as it is.".into());
    }
    let question = format!("{} {prompt}", s.uid);
    if !crate::approved(c.answers.get(KIND), KIND, &question) {
        crate::ask(KIND, &question);
        return NeedsUser(NeedsUser { router: None, kind: KIND.into(), options: vec![], ssid: None, query: None, prompt });
    }
    if let Err(e) = session::run_as(c, &s, &["gio", "trash", "--empty"]) {
        return Failed(format!("Emptying the Trash failed: {e}"));
    }
    let freed = bin - size(&c.path(&trash_dir(&s.home))) as f64;
    Applied(format!("Emptied the Trash and freed {}.", gb(freed)))
}

/// The flagged process, only if it is still the same one (pid + start time).
fn same_process(c: &Ctx) -> Option<Proc> {
    let p: Proc = serde_json::from_value(c.bad.clone()).ok()?;
    (parse_stat(&c.read(&format!("/proc/{}/stat", p.pid)))?.3 == p.start).then_some(p)
}

/// Thread ids of `pid` grouped by their current nice value (Linux keeps it per thread, setpriority(2)).
fn threads_by_nice(c: &Ctx, pid: u32) -> Vec<(i32, Vec<String>)> {
    let mut tids: Vec<u32> = std::fs::read_dir(c.path(&format!("/proc/{pid}/task"))).into_iter().flatten().flatten().filter_map(|e| e.file_name().to_str()?.parse().ok()).collect();
    tids.sort();
    let mut out: Vec<(i32, Vec<String>)> = vec![];
    for t in tids {
        let Some((_, _, nice, _)) = parse_stat(&c.read(&format!("/proc/{pid}/task/{t}/stat"))) else { continue };
        match out.iter_mut().find(|(n, _)| *n == nice) {
            Some((_, v)) => v.push(t.to_string()),
            None => out.push((nice, vec![t.to_string()])),
        }
    }
    out
}

fn renice(nice: &str, tids: &[String]) -> Vec<String> {
    ["renice", nice, "-p"].iter().map(|s| s.to_string()).chain(tids.iter().cloned()).collect()
}

/// Every thread to nice 19 (renice(1): absolute priority, several ids at once); undo puts each thread's old value back.
/// shortcut: the undo renices by thread id without re-checking the start time; a reused id only gets its priority set.
fn lower_priority(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let Some(p) = same_process(c) else { return Skipped("No program to slow down.".into()) };
    let groups = threads_by_nice(c, p.pid);
    if groups.is_empty() {
        return Skipped("No program to slow down.".into());
    }
    if let Err(e) = record(j, "lower_priority", groups.iter().map(|(n, t)| renice(&n.to_string(), t)).collect()) {
        return e;
    }
    let all: Vec<String> = groups.into_iter().flat_map(|(_, t)| t).collect();
    match c.run(&renice("19", &all).iter().map(String::as_str).collect::<Vec<_>>()) {
        Ok(_) => Applied(format!("\"{}\" was using all the processor; it now runs in the background so the rest of the computer is fast again. If you don't need it, close it.", p.name)),
        Err(e) => Failed(format!("Changing the priority of {} failed: {e}", p.name)),
    }
}

pub(crate) fn balanced_power(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    if c.run(&["powerprofilesctl", "get"]).map(|s| s.trim().to_string()).as_deref() != Ok("power-saver") {
        return Skipped("Power saver mode is not on.".into());
    }
    if let Err(e) = record(j, "balanced_power", vec![["powerprofilesctl", "set", "power-saver"].map(String::from).to_vec()]) {
        return e;
    }
    match c.run(&["powerprofilesctl", "set", "balanced"]) {
        Ok(_) => Applied("Switched the power mode from Power saver to Balanced, so the computer runs at normal speed.".into()),
        Err(e) => Failed(format!("Changing the power mode failed: {e}")),
    }
}

impl crate::health::Target for Ctx {
    fn bad(&mut self) -> &mut serde_json::Value {
        &mut self.bad
    }
}

/// The health sweep's fixes on Linux (`crate::health`).
const HEALTH_FIXES: &[Fix<Ctx>] = &[Fix { name: "clean_temp_files", description: "Delete temporary files unused for 10 days and the picture thumbnail cache", run: clean_temp_files }];

/// What the health sweep finds on this computer (read-only): the root disk, what `clean_temp_files` would delete,
/// memory, and the programs the user at the screen added to start at login (~/.config/autostart; the desktop's own
/// entries in /etc/xdg/autostart are left out, and so are deleted ones and ones whose program is gone).
pub fn health_items(c: &mut Ctx) -> Vec<crate::health::Item> {
    let fs = parse_df(&c.run(&["df", "-B1", "--output=source,target,avail,size", "/"]).unwrap_or_default());
    let (free, total_disk) = fs.first().map_or((f64::MAX, 0.0), |(_, f, s)| (*f, *s));
    let tmp = [
        "find", "/tmp", "-xdev", "-mindepth", "1", "-type", "f", "-mtime", "+10", "-atime", "+10", "!", "-path", "/tmp/.*", "!", "-path", "/tmp/systemd-private-*", "!", "-path",
        "/tmp/snap-private-tmp/*", "-printf", "%s\\n",
    ];
    let mut temp = sizes(c.run(&tmp));
    let mut login = 0;
    if let Some(s) = c.session() {
        temp += size(&c.path(&format!("{}/.cache/thumbnails", s.home))) as f64;
        let dir = c.path(&format!("{}/.config/autostart", s.home));
        login = std::fs::read_dir(dir).into_iter().flatten().flatten().filter(|e| e.path().extension().is_some_and(|x| x == "desktop") && crate::health::login_item_live(&e.path())).count();
    }
    let m = c.read("/proc/meminfo");
    let (total, avail) = (meminfo(&m, "MemTotal").unwrap_or(0.0), meminfo(&m, "MemAvailable").unwrap_or(f64::MAX));
    crate::health::unix_items(login, free, total_disk, avail / 1048576.0, total / 1048576.0, temp)
}

/// The sweep as a rules run (`crate::health::run`).
pub fn health(fix: bool, answers: std::collections::HashMap<String, String>) -> crate::Report {
    let mut c = Ctx::new(None, answers);
    let items = health_items(&mut c);
    crate::health::run(&mut c, fix, items, HEALTH_FIXES, &crate::new_run_id(), crate::health::CATEGORY)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::linux::tests::Fake;
    use serde_json::Value;

    fn p(name: &str, nice: i32, pct: f64) -> Proc {
        Proc { pid: 1, name: name.into(), nice, pct, start: 0 }
    }

    #[test]
    fn disk_rule_and_df() {
        assert!(disk_full(9.0 * GB, 100.0 * GB));
        assert!(disk_full(40.0 * GB, 1000.0 * GB));
        assert!(!disk_full(13.0 * GB, 60.0 * GB));
        let out = "Filesystem       Mounted on        Avail     1B-blocks\n/dev/mmcblk0p1 / 13598388224 60792950784\n/dev/mmcblk0p1 / 13598388224 60792950784\n/dev/sda1 /home/my files 5 100\n";
        assert_eq!(parse_df(out), vec![("/".into(), 13598388224.0, 60792950784.0), ("/home/my files".into(), 5.0, 100.0)]);
    }

    #[test]
    fn disk_probe_counts_the_trash_of_the_user_at_the_screen() {
        let f = Fake::new("slow-disk");
        f.on("df -B1 --output=source,target,avail,size / /home", Ok("Filesystem Mounted Avail Size\n/dev/a / 1073741824 64424509440\n"));
        f.on("loginctl show-seat seat0 -p ActiveSession --value", Err("exit 1: no seat"));
        let mut c = f.ctx();
        let found = disk(&mut c);
        assert_eq!((found[0].id.as_str(), found[0].ok), ("slow.disk_full", false));
        assert_eq!(c.bad["trash"], Value::Null, "nobody at the screen: no Trash to count");
        assert_eq!(quick(&mut c).iter().filter(|f| !f.ok).count(), 1, "quick: the full disk only");
    }

    #[test]
    fn memory_and_swap() {
        let m = "MemTotal:       64349012 kB\nMemFree:        50126532 kB\nMemAvailable:    3215376 kB\nSwapTotal: 100 kB\nSwapFree: 100 kB\n";
        assert_eq!(meminfo(m, "MemAvailable"), Some(3215376.0 * 1024.0));
        assert_eq!(meminfo(m, "MemFree"), Some(50126532.0 * 1024.0), "MemFree is not MemFreeX");
        let psi = "some avg10=31.20 avg60=10.00 avg300=1.00 total=1\nfull avg10=12.50 avg60=3.00 avg300=0.50 total=2\n";
        assert_eq!(psi_full_avg10(psi), Some(12.5));
        assert_eq!(swapped_pages("pgfault 9\npswpin 10\npswpout 32\n"), Some(42));
        assert!(thrashing(Some(12.5), None) && thrashing(None, Some(3000.0)) && !thrashing(Some(2.0), Some(10.0)) && !thrashing(None, None));
        let f = Fake::new("slow-mem");
        f.file("/proc/meminfo", m);
        let mut c = f.ctx();
        assert_eq!(memory_sample(&mut c, None)[0].id, "slow.memory_low");
    }

    #[test]
    fn stat_parsing_and_hogs() {
        // A name with spaces and a parenthesis; utime 300, stime 200, nice -2, starttime 7777.
        let s = "4242 (Web (Content) x) R 1 2 3 4 5 6 7 8 9 10 300 200 0 0 20 -2 12 0 7777 100 200";
        assert_eq!(parse_stat(s), Some(("Web (Content) x".into(), 500, -2, 7777)));
        assert_eq!(total_ticks("cpu  10 20 30 40 0 0 0 0 0 0\ncpu0 1 2 3 4\n"), Some(100));
        assert_eq!(cpu_hog(&[p("a", 0, 30.0), p("game", 0, 80.0)]).map(|x| x.name.as_str()), Some("game"));
        assert!(cpu_hog(&[p("game", 19, 90.0)]).is_none(), "already background priority");
        assert!(protected("gnome-shell") && protected("gsd-color") && !protected("python3"));
    }

    #[test]
    fn power_modes() {
        let conf = "# < POWER_MODEL ID=id_num NAME=mode_name >\n< POWER_MODEL ID=0 NAME=MAXN >\n< POWER_MODEL ID=1 NAME=MODE_15W >\n< PM_CONFIG DEFAULT=2 >\n";
        assert_eq!(jetson_mode(conf, "pmode:0001"), Some("MODE_15W".into()));
        assert_eq!(jetson_mode(conf, "pmode:0000 fmode:quiet"), Some("MAXN".into()));
        assert_eq!(jetson_mode("", ""), None);
        assert!(powersave_governor("powersave", "cpufreq-dt") && !powersave_governor("powersave", "intel_pstate") && !powersave_governor("schedutil", "x"));
        let f = Fake::new("slow-power");
        f.on("powerprofilesctl get", Ok("power-saver\n"));
        f.file("/etc/nvpmodel.conf", conf).file("/var/lib/nvpmodel/status", "pmode:0001");
        let mut c = f.ctx();
        assert_eq!(power(&mut c)[0].id, "slow.power_saver");
        f.on("powerprofilesctl get", Ok("balanced\n"));
        assert_eq!(power(&mut c)[0].id, "slow.power_limited", "reported, never changed");
        f.on("powerprofilesctl get", Err("not installed"));
        f.file("/var/lib/nvpmodel/status", "pmode:0000").file("/sys/devices/system/cpu/cpu0/cpufreq/scaling_governor", "powersave\n");
        assert_eq!(power(&mut c)[0].id, "slow.cpu_powersave");
    }

    #[test]
    fn balanced_power_is_journaled_first() {
        let f = Fake::new("slow-bal");
        f.on("powerprofilesctl get", Ok("power-saver\n")).on("powerprofilesctl set balanced", Ok(""));
        let mut c = f.ctx();
        let mut j = Journal::new("t", None);
        assert!(matches!(balanced_power(&mut c, &mut j), Applied(_)));
        assert_eq!(j.entries[0].undo, Undo::Exec { cmds: vec![vec!["powerprofilesctl".into(), "set".into(), "power-saver".into()]] });
        f.on("powerprofilesctl get", Ok("balanced\n"));
        assert!(matches!(balanced_power(&mut c, &mut j), Skipped(_)));
    }

    #[test]
    fn lower_priority_renices_every_thread_and_undoes_each() {
        let f = Fake::new("slow-renice");
        let stat = |nice: i32| format!("50 (hog) R 1 2 3 4 5 6 7 8 9 10 300 200 0 0 20 {nice} 3 0 999 1 1");
        f.file("/proc/50/stat", &stat(0)).file("/proc/50/task/50/stat", &stat(0)).file("/proc/50/task/51/stat", &stat(0)).file("/proc/50/task/52/stat", &stat(5));
        f.on("renice 19 -p 50 51 52", Ok(""));
        let mut c = f.ctx();
        c.bad = json!(Proc { pid: 50, name: "hog".into(), nice: 0, pct: 90.0, start: 999 });
        let mut j = Journal::new("t", None);
        assert!(matches!(lower_priority(&mut c, &mut j), Applied(_)));
        let Undo::Exec { cmds } = &j.entries[0].undo else { panic!() };
        assert_eq!(cmds.iter().map(|v| v.join(" ")).collect::<Vec<_>>(), ["renice 0 -p 50 51", "renice 5 -p 52"]);
        c.bad["start"] = json!(1);
        assert!(matches!(lower_priority(&mut c, &mut j), Skipped(_)), "a different process with the same pid is left alone");
    }

    #[test]
    fn clean_temp_files_counts_what_find_deleted() {
        let f = Fake::new("slow-clean");
        let tmp = "find /tmp -xdev -mindepth 1 -type f -mtime +10 -atime +10 ! -path /tmp/.* ! -path /tmp/systemd-private-* ! -path /tmp/snap-private-tmp/* -printf %s\\n -delete";
        f.on(tmp, Ok("2147483648\n1024\n"));
        f.on("loginctl show-seat seat0 -p ActiveSession --value", Ok("\n"));
        let mut c = f.ctx();
        assert_eq!(clean_temp_files(&mut c, &mut Journal::new("t", None)), Applied("Deleted 2 GB of old temporary files and thumbnails.".into()));
        f.on(tmp, Ok(""));
        assert!(matches!(clean_temp_files(&mut c, &mut Journal::new("t", None)), Skipped(_)));
    }
}
