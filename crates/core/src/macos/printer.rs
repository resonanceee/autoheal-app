//! Category "printer": CUPS. Queues and jobs come from libcups (IPP attributes: numeric states and
//! keywords, never the localized `lpstat` text); fixes use the CUPS admin tools (exit code only).

use super::{Ctx, argv, run_all};
use crate::engine::{Fix, FixOutcome, Probe};
use crate::journal::{Journal, Undo};
use crate::{Finding, Layer};
use FixOutcome::*;
use serde_json::{Value, json};
use std::ffi::{CStr, c_char, c_int, c_void};

pub const RULES: &str = include_str!("../../../../rules/macos/printer.toml");

pub const PROBES: &[Probe<Ctx>] = &[
    Probe { name: "cups", description: "Checking the printing service (CUPS)", run: cups },
    Probe { name: "printers", description: "Checking the printers are not paused or refusing documents", run: printers },
    Probe { name: "print_jobs", description: "Checking for stuck documents in the print queue", run: jobs },
];

pub const FIXES: &[Fix<Ctx>] = &[
    Fix { name: "start_cups", description: "Switch the printing service (CUPS) back on", run: start_cups },
    Fix { name: "resume_printer", description: "Resume a paused printer", run: resume_printer },
    Fix { name: "accept_jobs", description: "Let a printer accept documents again", run: accept_jobs },
    Fix { name: "clear_stuck_jobs", description: "Remove stuck documents from the print queue", run: clear_stuck_jobs },
];

/// Read-only quick check: the printing service and stuck documents (paused queues and "no printer" are left to the
/// full check, as on Linux: many people have no printer at all).
pub fn quick(c: &mut Ctx) -> Vec<Finding> {
    [cups(c), jobs(c)].concat()
}

/// cups/cups.h structs (macOS SDK).
#[repr(C)]
struct CupsOption {
    name: *const c_char,
    value: *const c_char,
}
#[repr(C)]
struct CupsDest {
    name: *const c_char,
    instance: *const c_char,
    is_default: c_int,
    num_options: c_int,
    options: *const CupsOption,
}
#[repr(C)]
struct CupsJob {
    id: c_int,
    dest: *const c_char,
    title: *const c_char,
    user: *const c_char,
    format: *const c_char,
    state: c_int,
    size: c_int,
    priority: c_int,
    completed_time: libc::time_t,
    creation_time: libc::time_t,
    processing_time: libc::time_t,
}

#[link(name = "cups")]
unsafe extern "C" {
    fn cupsGetDests2(http: *mut c_void, dests: *mut *mut CupsDest) -> c_int;
    fn cupsFreeDests(num: c_int, dests: *mut CupsDest);
    fn cupsGetJobs2(http: *mut c_void, jobs: *mut *mut CupsJob, name: *const c_char, myjobs: c_int, whichjobs: c_int) -> c_int;
    fn cupsFreeJobs(num: c_int, jobs: *mut CupsJob);
}

const CUPSD_SOCKET: &str = "/private/var/run/cupsd";
const CUPSD: &str = "system/org.cups.cupsd";
const CUPSD_PLIST: &str = "/System/Library/LaunchDaemons/org.cups.cupsd.plist";
/// IPP printer-state 5 = stopped (paused); job states 3 pending, 5 processing, 6 stopped.
const STOPPED: &str = "5";
/// A job still queued after this long is stuck.
const JOB_MAX_AGE_S: i64 = 600;

fn s(p: *const c_char) -> String {
    if p.is_null() { String::new() } else { unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned() }
}

/// Local print queues with their IPP attributes. Discovered-but-not-added network printers (no device-uri) are left out.
pub fn queues() -> Vec<Value> {
    let mut d: *mut CupsDest = std::ptr::null_mut();
    let n = unsafe { cupsGetDests2(std::ptr::null_mut(), &mut d) };
    let mut out = vec![];
    for i in 0..n.max(0) as usize {
        let dest = unsafe { &*d.add(i) };
        if !dest.instance.is_null() {
            continue; // lpoptions instances share their queue
        }
        let opts: serde_json::Map<String, Value> =
            (0..dest.num_options.max(0) as usize).map(|k| unsafe { &*dest.options.add(k) }).map(|o| (s(o.name), Value::String(s(o.value)))).collect();
        if opts.contains_key("device-uri") {
            out.push(json!({"name": s(dest.name), "default": dest.is_default != 0, "state": opts.get("printer-state"), "accepting": opts.get("printer-is-accepting-jobs"), "reasons": opts.get("printer-state-reasons")}));
        }
    }
    if !d.is_null() {
        unsafe { cupsFreeDests(n, d) };
    }
    out
}

/// Active jobs on every queue, all users: (id, printer, state, age in seconds).
pub fn active_jobs() -> Vec<Value> {
    let mut j: *mut CupsJob = std::ptr::null_mut();
    let n = unsafe { cupsGetJobs2(std::ptr::null_mut(), &mut j, std::ptr::null(), 0, 0) };
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    let out = (0..n.max(0) as usize)
        .map(|i| unsafe { &*j.add(i) })
        .map(|x| json!({"id": x.id, "printer": s(x.dest), "state": x.state, "age": now - x.creation_time as i64}))
        .collect();
    if !j.is_null() {
        unsafe { cupsFreeJobs(n, j) };
    }
    out
}

pub fn stuck(job: &Value) -> bool {
    job["state"] == 6 || job["age"].as_i64().unwrap_or(0) > JOB_MAX_AGE_S
}

/// cupsd is socket-activated by launchd: a refused connection means it was switched off.
fn cupsd_up() -> bool {
    std::os::unix::net::UnixStream::connect(CUPSD_SOCKET).is_ok()
}

fn cups(_: &mut Ctx) -> Vec<Finding> {
    if cupsd_up() {
        vec![Finding::ok("printer.spooler", Layer::Local, "The printing service is available.", json!({}))]
    } else {
        vec![Finding::bad("printer.spooler_stopped", Layer::Local, "The printing service (CUPS) is switched off.", json!({"socket": CUPSD_SOCKET}))]
    }
}

fn names(list: &[&Value]) -> Vec<String> {
    list.iter().filter_map(|p| p["name"].as_str().map(String::from)).collect()
}

/// The queues in use: the default and any with documents waiting. Only these are judged and changed: CUPS also stops
/// the queue of a printer switched off for months, and that one is left alone.
pub fn in_use<'a>(all: &'a [Value], jobs: &[Value]) -> Vec<&'a Value> {
    all.iter().filter(|p| p["default"] == true || jobs.iter().any(|j| j["printer"] == p["name"])).collect()
}

fn printers(c: &mut Ctx) -> Vec<Finding> {
    let all = queues();
    let l = Layer::Local;
    let used = in_use(&all, &active_jobs());
    let paused: Vec<&Value> = used.iter().copied().filter(|p| p["state"] == STOPPED).collect();
    let rejecting: Vec<&Value> = used.iter().copied().filter(|p| p["accepting"] == "false").collect();
    if all.is_empty() {
        vec![Finding::bad("printer.none", l, "No printer is set up on this Mac.", json!({}))]
    } else if !paused.is_empty() {
        c.bad = json!(names(&paused));
        vec![Finding::bad("printer.paused", l, "The printer is paused.", json!(paused))]
    } else if !rejecting.is_empty() {
        c.bad = json!(names(&rejecting));
        vec![Finding::bad("printer.rejecting", l, "The printer is set to refuse new documents.", json!(rejecting))]
    } else {
        vec![Finding::ok("printer.ready", l, "The printers are ready.", json!(all))]
    }
}

fn jobs(c: &mut Ctx) -> Vec<Finding> {
    let all = active_jobs();
    let bad: Vec<Value> = all.iter().filter(|j| stuck(j)).cloned().collect();
    if bad.is_empty() {
        vec![Finding::ok("printer.queue", Layer::Local, "Nothing is stuck in the print queue.", json!(all))]
    } else {
        c.bad = json!(bad);
        vec![Finding::bad("printer.stuck_jobs", Layer::Local, "A document is stuck in the print queue and blocks printing.", json!(bad))]
    }
}

fn record(j: &mut Journal, fix: &str, undo: Vec<Vec<String>>) -> Result<(), FixOutcome> {
    j.record(fix, Undo::Exec { cmds: undo }).map(|_| ()).map_err(|e| Failed(format!("Could not save the undo record, so nothing was changed ({e}).")))
}

fn start_cups(_: &mut Ctx, j: &mut Journal) -> FixOutcome {
    if let Err(e) = record(j, "start_cups", vec![argv(&["launchctl", "disable", CUPSD]), argv(&["launchctl", "bootout", CUPSD])]) {
        return e;
    }
    if let Err(e) = run_all(&[argv(&["launchctl", "enable", CUPSD])]) {
        return Failed(format!("Switching the printing service on failed: {e}"));
    }
    let _ = run_all(&[argv(&["launchctl", "bootstrap", "system", CUPSD_PLIST])]); // fails harmlessly when already loaded
    std::thread::sleep(std::time::Duration::from_secs(2));
    if cupsd_up() { Applied("Switched the printing service back on.".into()) } else { Failed("The printing service still does not start.".into()) }
}

/// `tool name...` for every printer the probe flagged; undo runs `undo_tool` on the same printers.
fn per_printer(c: &Ctx, j: &mut Journal, fix: &str, tool: &str, undo_tool: &str, done: &str) -> FixOutcome {
    let names: Vec<String> = c.bad.as_array().into_iter().flatten().filter_map(|n| n.as_str().map(String::from)).collect();
    if names.is_empty() {
        return Skipped("No printer needs this.".into());
    }
    let cmd = |t: &str| [vec![t.to_string()], names.clone()].concat();
    if let Err(e) = record(j, fix, vec![cmd(undo_tool)]) {
        return e;
    }
    match run_all(&[cmd(tool)]) {
        Ok(()) => Applied(done.into()),
        Err(e) => Failed(format!("Changing the printer failed: {e}")),
    }
}

fn resume_printer(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    per_printer(c, j, "resume_printer", "cupsenable", "cupsdisable", "Resumed the printer, so waiting documents print now.")
}

fn accept_jobs(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    per_printer(c, j, "accept_jobs", "cupsaccept", "cupsreject", "Set the printer to accept documents again.")
}

/// Nothing to journal: a cancelled print job can't be put back; the user prints it again.
fn clear_stuck_jobs(c: &mut Ctx, _: &mut Journal) -> FixOutcome {
    let ids: Vec<String> = c.bad.as_array().into_iter().flatten().filter_map(|j| j["id"].as_i64().map(|i| i.to_string())).collect();
    if ids.is_empty() {
        return Skipped("Nothing is stuck.".into());
    }
    match run_all(&[[vec!["cancel".to_string()], ids.clone()].concat()]) {
        Ok(()) => Applied(format!("Removed {} stuck document(s) from the print queue.", ids.len())),
        Err(e) => Failed(format!("Removing the stuck documents failed: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stuck_rule() {
        assert!(stuck(&json!({"state": 6, "age": 5})), "stopped job");
        assert!(stuck(&json!({"state": 3, "age": 1200})), "queued for 20 minutes");
        assert!(!stuck(&json!({"state": 5, "age": 30})));
    }

    #[test]
    fn only_queues_in_use_count() {
        let q = |n: &str, d: bool| json!({"name": n, "default": d, "state": STOPPED});
        let all = [q("Office", true), q("Old HP", false), q("Lab", false)];
        let names = |v: Vec<&Value>| v.iter().map(|p| p["name"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        assert_eq!(names(in_use(&all, &[])), ["Office"]);
        assert_eq!(names(in_use(&all, &[json!({"printer": "Lab", "id": 3})])), ["Office", "Lab"]);
    }

    #[test]
    fn struct_layout_matches_cups_h() {
        // cups_job_t: 1 int + 4 pointers + 3 ints + 3 time_t, 8-byte aligned on 64-bit macOS.
        assert_eq!(std::mem::size_of::<CupsJob>(), 8 + 4 * 8 + 16 + 3 * 8);
        assert_eq!(std::mem::size_of::<CupsDest>(), 2 * 8 + 2 * 4 + 8);
    }
}
