//! Category "printer" on Linux: CUPS. The scheduler's units from systemd (`systemctl show cups.service|cups.socket -p`,
//! Key=Value) and its socket /run/cups/cups.sock; queues, device URIs, accepting/enabled state, the default and the
//! queued jobs from one `lpstat -t` (run with LC_ALL=C, so its fixed English keywords are what is read); a job's age
//! from its spool file (/var/spool/cups/dNNNNN-001, readable by root only). Fixes use systemctl and the CUPS admin
//! tools (cupsenable, cupsaccept, cancel, lpadmin -d), journaled first. Without CUPS there is no printing system:
//! that is reported plainly and never "fixed" by installing it. Ubuntu's CUPS can be the snap: then the scheduler is
//! `snap.cups.cupsd.service` and the tools are /snap/bin/cups.lpstat and friends (`cups_tool`).

use super::Ctx;
use super::session::props;
use crate::engine::{Fix, FixOutcome, Probe};
use crate::journal::{Journal, Undo};
use crate::{Finding, Layer};
use FixOutcome::*;
use serde_json::{Value, json};

pub const RULES: &str = include_str!("../../../../rules/linux/printer.toml");

pub const PROBES: &[Probe<Ctx>] = &[
    Probe { name: "cups", description: "Checking the printing service (CUPS)", run: cups },
    Probe { name: "printers", description: "Checking the printers are not paused or refusing documents", run: printers },
    Probe { name: "print_jobs", description: "Checking for stuck documents in the print queue", run: jobs },
    Probe { name: "default_printer", description: "Checking which printer is used by default", run: default_printer },
];

pub const FIXES: &[Fix<Ctx>] = &[
    Fix { name: "start_cups", description: "Switch the printing service (CUPS) on and let it start with the computer", run: start_cups },
    Fix { name: "resume_printer", description: "Resume a paused printer", run: resume_printer },
    Fix { name: "accept_jobs", description: "Let a printer accept documents again", run: accept_jobs },
    Fix { name: "clear_stuck_jobs", description: "Remove stuck documents from the print queue", run: clear_stuck_jobs },
    Fix { name: "set_default_printer", description: "Make the only real printer the default one", run: set_default_printer },
];

/// Quick check. Not "printers": a switched-off network printer is not something to flag all day.
pub fn quick(c: &mut Ctx) -> Vec<Finding> {
    [cups(c), jobs(c)].concat()
}

const SOCKET: &str = "/run/cups/cups.sock";
/// The CUPS snap's scheduler (snapd names a daemon `snap.<snap>.<app>.service`).
const SNAP_UNIT: &str = "snap.cups.cupsd.service";

/// A CUPS tool: the system's, or the CUPS snap's (/snap/bin/cups.lpstat) when only the snap has it.
fn cups_tool(c: &Ctx, t: &str) -> String {
    let system = ["/usr/bin/", "/usr/sbin/", "/bin/", "/sbin/"].iter().any(|d| c.path(&format!("{d}{t}")).exists());
    let snap = format!("/snap/bin/cups.{t}");
    if !system && c.path(&snap).exists() { snap } else { t.into() }
}
const SPOOL: &str = "/var/spool/cups";
/// A job still queued after this long is stuck (same as Windows and macOS).
const JOB_MAX_AGE_S: u64 = 600;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Queue {
    pub name: String,
    pub uri: String,
    pub enabled: bool,
    pub accepting: bool,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Lpstat {
    pub queues: Vec<Queue>,
    pub default: String,
    /// (printer, job id)
    pub jobs: Vec<(String, u32)>,
}

/// `lpstat -t` in the C locale: `device for Q: uri`, `Q [not ]accepting requests since …`, `printer Q is idle.` /
/// `printer Q now printing …` / `printer Q disabled since …`, `system default destination: Q`, and one `Q-N user …`
/// line per queued job. Indented lines (reasons) are skipped.
pub fn parse_lpstat(out: &str) -> Lpstat {
    let mut s = Lpstat::default();
    for l in out.lines() {
        if let Some((name, uri)) = l.strip_prefix("device for ").and_then(|r| r.split_once(": ")) {
            s.queues.push(Queue { name: name.into(), uri: uri.trim().into(), ..Default::default() });
        } else if let Some(d) = l.strip_prefix("system default destination: ") {
            s.default = d.trim().into();
        }
    }
    for l in out.lines().filter(|l| !l.starts_with(char::is_whitespace)) {
        let w: Vec<&str> = l.split_whitespace().collect();
        if let ["printer", name, state, ..] = w[..] {
            if let Some(q) = s.queues.iter_mut().find(|q| q.name == name) {
                q.enabled = state != "disabled";
            }
        } else if let [name, a, b, ..] = w[..] {
            if let Some(q) = s.queues.iter_mut().find(|q| q.name == name) {
                q.accepting |= a == "accepting" && b == "requests";
            } else if let Some((p, id)) = name.rsplit_once('-').and_then(|(p, id)| Some((p, id.parse::<u32>().ok()?))) {
                if s.queues.iter().any(|q| q.name == p) {
                    s.jobs.push((p.into(), id));
                }
            }
        }
    }
    s
}

/// "Save as file" queues (cups-pdf, a file or /dev/null) are not real printers.
pub fn is_virtual(uri: &str) -> bool {
    uri.starts_with("cups-pdf:") || uri.starts_with("file:") || uri == "/dev/null"
}

/// Queues, default and jobs; empty when CUPS doesn't answer.
fn lpstat(c: &mut Ctx) -> Lpstat {
    let lpstat = cups_tool(c, "lpstat");
    parse_lpstat(&c.run(&[&lpstat, "-t"]).unwrap_or_default())
}

fn unit(c: &mut Ctx, name: &str) -> Value {
    let out = c.run(&["systemctl", "show", name, "-p", "LoadState,ActiveState,UnitFileState"]).unwrap_or_default();
    json!(props(&out))
}

/// The scheduler can be reached: running, or its socket listening (systemd starts cupsd on the first request).
pub fn cups_state(service: &Value, socket: &Value, sock_file: bool) -> &'static str {
    // No socket unit (the snap's CUPS): it can't start the service either.
    let off = |u: &Value| matches!(u["UnitFileState"].as_str(), Some("disabled" | "masked")) || u["LoadState"].is_null();
    if service["LoadState"] == "not-found" {
        "missing"
    } else if service["ActiveState"] != "active" && !(socket["ActiveState"] == "active" && sock_file) {
        "stopped"
    } else if off(service) && off(socket) {
        "disabled"
    } else {
        "ok"
    }
}

fn cups(c: &mut Ctx) -> Vec<Finding> {
    let (mut service, mut socket) = (unit(c, "cups.service"), unit(c, "cups.socket"));
    let snap = service["LoadState"] == "not-found" && c.path("/snap/bin/cups.lpstat").exists();
    if snap {
        (service, socket) = (unit(c, SNAP_UNIT), json!({}));
    }
    let v = json!({"service": service, "socket": socket, "socket_file": c.path(SOCKET).exists(), "snap": snap});
    c.bad = v.clone();
    let l = Layer::Local;
    vec![match cups_state(&service, &socket, c.path(SOCKET).exists()) {
        "missing" => Finding::bad("printer.no_cups", l, "This computer has no printing system (CUPS is not installed).", v),
        "stopped" => Finding::bad("printer.spooler_stopped", l, "The printing service (CUPS) is switched off.", v),
        "disabled" => Finding::bad("printer.spooler_stopped", l, "The printing service (CUPS) is set not to start with the computer.", v),
        _ => Finding::ok("printer.spooler", l, "The printing service is running.", v),
    }]
}

fn names(list: &[&Queue]) -> Vec<String> {
    list.iter().map(|q| q.name.clone()).collect()
}

fn queues_json(list: &[&Queue]) -> Value {
    json!(list.iter().map(|q| json!({"name": q.name, "uri": q.uri, "enabled": q.enabled, "accepting": q.accepting})).collect::<Vec<_>>())
}

fn printers(c: &mut Ctx) -> Vec<Finding> {
    let s = lpstat(c);
    let real: Vec<&Queue> = s.queues.iter().filter(|q| !is_virtual(&q.uri)).collect();
    // Only the queues in use (the default, or one with documents waiting) are judged and changed: CUPS also stops the
    // queue of a printer switched off for months, and that one is left alone.
    let used: Vec<&Queue> = real.iter().copied().filter(|q| q.name == s.default || s.jobs.iter().any(|(p, _)| *p == q.name)).collect();
    let paused: Vec<&Queue> = used.iter().copied().filter(|q| !q.enabled).collect();
    let rejecting: Vec<&Queue> = used.iter().copied().filter(|q| !q.accepting).collect();
    let l = Layer::Local;
    if real.is_empty() {
        c.bad = Value::Null;
        vec![Finding::bad("printer.none", l, "No printer is set up on this computer.", queues_json(&s.queues.iter().collect::<Vec<_>>()))]
    } else if !paused.is_empty() {
        c.bad = json!(names(&paused));
        vec![Finding::bad("printer.paused", l, "The printer is paused.", queues_json(&paused))]
    } else if !rejecting.is_empty() {
        c.bad = json!(names(&rejecting));
        vec![Finding::bad("printer.rejecting", l, "The printer is set to refuse new documents.", queues_json(&rejecting))]
    } else {
        vec![Finding::ok("printer.ready", l, "The printers are ready.", queues_json(&real))]
    }
}

/// Seconds since the job's first document was spooled; None when it can't be read (not root, or no document yet).
fn job_age(c: &Ctx, id: u32) -> Option<u64> {
    let m = std::fs::metadata(c.path(&format!("{SPOOL}/d{id:05}-001"))).ok()?.modified().ok()?;
    m.elapsed().ok().map(|d| d.as_secs())
}

fn jobs(c: &mut Ctx) -> Vec<Finding> {
    let s = lpstat(c);
    let all: Vec<Value> = s.jobs.iter().map(|(p, id)| json!({"printer": p, "id": id, "age": job_age(c, *id)})).collect();
    let stuck: Vec<Value> = all.iter().filter(|j| j["age"].as_u64().is_some_and(|a| a > JOB_MAX_AGE_S)).cloned().collect();
    c.bad = json!(stuck);
    if stuck.is_empty() {
        vec![Finding::ok("printer.queue", Layer::Local, "Nothing is stuck in the print queue.", json!(all))]
    } else {
        vec![Finding::bad("printer.stuck_jobs", Layer::Local, "A document is stuck in the print queue and blocks printing.", json!(stuck))]
    }
}

/// The printer the default should be: the only real one, when the default isn't already a real printer.
pub fn wanted_default<'a>(real: &[&'a Queue], current: &str) -> Option<&'a str> {
    match real {
        _ if real.iter().any(|q| q.name == current) => None,
        [one] => Some(&one.name),
        _ => None,
    }
}

fn default_printer(c: &mut Ctx) -> Vec<Finding> {
    let s = lpstat(c);
    let real: Vec<&Queue> = s.queues.iter().filter(|q| !is_virtual(&q.uri)).collect();
    let ev = json!({"default": s.default, "printers": names(&real)});
    match wanted_default(&real, &s.default) {
        Some(want) => {
            c.bad = json!({"want": want, "old": s.default});
            let text = if s.default.is_empty() {
                format!("No default printer is set, so documents don't go to \"{want}\" by themselves.")
            } else {
                format!("Documents go to \"{}\" instead of the printer \"{want}\".", s.default)
            };
            vec![Finding::bad("printer.default_wrong", Layer::Local, &text, ev)]
        }
        None => vec![Finding::ok("printer.default", Layer::Local, "The default printer is a real printer.", ev)],
    }
}

fn argv(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| s.to_string()).collect()
}

fn record(j: &mut Journal, fix: &str, cmds: Vec<Vec<String>>) -> Result<(), FixOutcome> {
    j.record(fix, Undo::Exec { cmds }).map(|_| ()).map_err(|e| Failed(format!("Could not save the undo record, so nothing was changed ({e}).")))
}

/// Undo puts each unit back as the probe found it: disabled ones disabled, stopped ones stopped (socket first, so a
/// request can't start the service again in between).
fn start_cups(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let b = c.bad.clone();
    let units: Vec<(&str, &Value)> = if b["snap"] == true { vec![(SNAP_UNIT, &b["service"])] } else { vec![("cups.socket", &b["socket"]), ("cups.service", &b["service"])] };
    let mut undo: Vec<Vec<String>> = units.iter().filter(|(_, u)| u["UnitFileState"] == "disabled").map(|(n, _)| argv(&["systemctl", "disable", n])).collect();
    undo.extend(units.iter().filter(|(_, u)| u["ActiveState"] != "active").map(|(n, _)| argv(&["systemctl", "stop", n])));
    if let Err(e) = record(j, "start_cups", undo) {
        return e;
    }
    let on: Vec<&str> = ["systemctl", "enable", "--now"].into_iter().chain(units.iter().map(|(n, _)| *n)).collect();
    if let Err(e) = c.run(&on) {
        return Failed(format!("Switching the printing service on failed: {e}"));
    }
    c.sleep(1);
    Applied("Switched the printing service on and set it to start with the computer.".into())
}

/// `tool name...` for every printer the probe flagged; undo runs `undo_tool` on the same printers.
fn per_printer(c: &mut Ctx, j: &mut Journal, fix: &str, tool: &str, undo_tool: &str, done: &str) -> FixOutcome {
    let names: Vec<String> = c.bad.as_array().into_iter().flatten().filter_map(|n| n.as_str().map(String::from)).collect();
    if names.is_empty() {
        return Skipped("No printer needs this.".into());
    }
    let cmd = |t: &str| [vec![cups_tool(c, t)], names.clone()].concat();
    let (run, undo) = (cmd(tool), cmd(undo_tool));
    if let Err(e) = record(j, fix, vec![undo]) {
        return e;
    }
    match c.run(&run.iter().map(String::as_str).collect::<Vec<_>>()) {
        Ok(_) => Applied(format!("{done} (\"{}\").", names.join("\", \""))),
        Err(e) => Failed(format!("Changing the printer failed: {e}")),
    }
}

fn resume_printer(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    per_printer(c, j, "resume_printer", "cupsenable", "cupsdisable", "Resumed the printer, so waiting documents print now")
}

fn accept_jobs(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    per_printer(c, j, "accept_jobs", "cupsaccept", "cupsreject", "Set the printer to accept documents again")
}

/// Nothing to journal: a cancelled print job can't be put back; the user prints it again.
fn clear_stuck_jobs(c: &mut Ctx, _: &mut Journal) -> FixOutcome {
    let ids: Vec<String> = c.bad.as_array().into_iter().flatten().filter_map(|j| Some(format!("{}-{}", j["printer"].as_str()?, j["id"].as_u64()?))).collect();
    if ids.is_empty() {
        return Skipped("Nothing is stuck.".into());
    }
    let cancel = cups_tool(c, "cancel");
    match c.run(&[vec![cancel.as_str()], ids.iter().map(String::as_str).collect()].concat()) {
        Ok(_) => Applied(format!("Removed {} stuck document(s) from the print queue. Please print again.", ids.len())),
        Err(e) => Failed(format!("Removing the stuck documents failed: {e}")),
    }
}

/// Server default via `lpadmin -d`. Undo sets the old default back; with none before there is nothing to journal:
/// CUPS has no command that clears the default, and a default printer harms nothing.
fn set_default_printer(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let (want, old) = (c.bad["want"].as_str().unwrap_or("").to_string(), c.bad["old"].as_str().unwrap_or("").to_string());
    if want.is_empty() {
        return Skipped("There is no single printer to make the default.".into());
    }
    let lpadmin = cups_tool(c, "lpadmin");
    if !old.is_empty() {
        if let Err(e) = record(j, "set_default_printer", vec![argv(&[&lpadmin, "-d", &old])]) {
            return e;
        }
    }
    match c.run(&[&lpadmin, "-d", &want]) {
        Ok(_) => Applied(format!("Made \"{want}\" the default printer, so documents go to it.")),
        Err(e) => Failed(format!("Setting the default printer failed: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::linux::tests::Fake;

    const LPSTAT: &str = "scheduler is running
system default destination: PDF
device for Office: ipp://192.168.1.20/ipp/print
device for PDF: cups-pdf:/
device for Lab-2: socket://10.0.0.9
Office accepting requests since Sat Nov 28 10:00:00 2026
PDF accepting requests since Sat Nov 28 10:00:00 2026
Lab-2 not accepting requests since Sat Nov 28 10:00:00 2026 -
\tRejecting Jobs
printer Office now printing Office-12.  enabled since Sat Nov 28 10:00:00 2026
printer PDF is idle.  enabled since Sat Nov 28 10:00:00 2026
printer Lab-2 disabled since Sat Nov 28 10:00:00 2026 -
\treason unknown
Office-12               nvidia            1024   Sat Nov 28 10:00:00 2026
Lab-2-7                 root              2048   Sat Nov 28 10:01:00 2026
";

    fn q(name: &str, uri: &str, enabled: bool, accepting: bool) -> Queue {
        Queue { name: name.into(), uri: uri.into(), enabled, accepting }
    }

    #[test]
    fn parses_lpstat_t() {
        let s = parse_lpstat(LPSTAT);
        assert_eq!(
            s.queues,
            vec![q("Office", "ipp://192.168.1.20/ipp/print", true, true), q("PDF", "cups-pdf:/", true, true), q("Lab-2", "socket://10.0.0.9", false, false)]
        );
        assert_eq!(s.default, "PDF");
        assert_eq!(s.jobs, vec![("Office".into(), 12), ("Lab-2".into(), 7)]);
        assert_eq!(parse_lpstat("scheduler is running\nno system default destination\n"), Lpstat::default());
    }

    #[test]
    fn default_goes_to_the_only_real_printer() {
        let (o, p) = (q("Office", "ipp://x", true, true), q("PDF", "cups-pdf:/", true, true));
        assert!(is_virtual(&p.uri) && !is_virtual(&o.uri));
        assert_eq!(wanted_default(&[&o], "PDF"), Some("Office"));
        assert_eq!(wanted_default(&[&o], ""), Some("Office"));
        assert_eq!(wanted_default(&[&o], "Office"), None);
        assert_eq!(wanted_default(&[&o, &o], ""), None, "two real printers: the user's choice");
    }

    #[test]
    fn cups_states() {
        let u = |load: &str, active: &str, file: &str| json!({"LoadState": load, "ActiveState": active, "UnitFileState": file});
        assert_eq!(cups_state(&u("not-found", "inactive", ""), &u("not-found", "inactive", ""), false), "missing");
        assert_eq!(cups_state(&u("loaded", "inactive", "enabled"), &u("loaded", "inactive", "enabled"), false), "stopped");
        assert_eq!(cups_state(&u("loaded", "inactive", "enabled"), &u("loaded", "active", "enabled"), true), "ok", "socket-activated");
        assert_eq!(cups_state(&u("loaded", "active", "disabled"), &u("loaded", "inactive", "disabled"), true), "disabled");
    }

    fn cups_units(f: &Fake, service: &str, socket: &str) {
        f.on("systemctl show cups.service -p LoadState,ActiveState,UnitFileState", Ok(service));
        f.on("systemctl show cups.socket -p LoadState,ActiveState,UnitFileState", Ok(socket));
    }

    #[test]
    fn no_cups_is_said_plainly() {
        let f = Fake::new("pr-nocups");
        cups_units(&f, "LoadState=not-found\nActiveState=inactive\nUnitFileState=\n", "LoadState=not-found\nActiveState=inactive\nUnitFileState=\n");
        let found = cups(&mut f.ctx());
        assert_eq!((found[0].id.as_str(), found[0].ok), ("printer.no_cups", false));
    }

    /// Jetson lab 2026-12-12: Ubuntu's CUPS snap was "no printing system installed".
    #[test]
    fn the_cups_snap_is_cups() {
        let f = Fake::new("pr-snap");
        cups_units(&f, "LoadState=not-found\nActiveState=inactive\nUnitFileState=\n", "LoadState=not-found\nActiveState=inactive\nUnitFileState=\n");
        f.file("/snap/bin/cups.lpstat", "").file("/snap/bin/cups.cupsenable", "").file("/snap/bin/cups.cupsdisable", "");
        f.on("systemctl show snap.cups.cupsd.service -p LoadState,ActiveState,UnitFileState", Ok("LoadState=loaded\nActiveState=active\nUnitFileState=enabled\n"));
        let mut c = f.ctx();
        assert_eq!(cups(&mut c)[0].id, "printer.spooler");
        f.on("/snap/bin/cups.lpstat -t", Ok(LPSTAT)).on("/snap/bin/cups.cupsenable Lab-2", Ok(""));
        assert_eq!(printers(&mut c)[0].id, "printer.paused");
        let mut j = Journal::new("t", None);
        assert!(matches!(resume_printer(&mut c, &mut j), Applied(_)));
        assert_eq!(j.entries[0].undo, Undo::Exec { cmds: vec![argv(&["/snap/bin/cups.cupsdisable", "Lab-2"])] });
        // Its scheduler stopped: started with the snap's own unit, undone the same way.
        f.on("systemctl show snap.cups.cupsd.service -p LoadState,ActiveState,UnitFileState", Ok("LoadState=loaded\nActiveState=inactive\nUnitFileState=enabled\n"))
            .on("systemctl enable --now snap.cups.cupsd.service", Ok(""));
        assert_eq!(cups(&mut c)[0].id, "printer.spooler_stopped");
        assert!(matches!(start_cups(&mut c, &mut j), Applied(_)));
        assert_eq!(j.entries[1].undo, Undo::Exec { cmds: vec![argv(&["systemctl", "stop", "snap.cups.cupsd.service"])] });
    }

    #[test]
    fn start_cups_journals_the_old_states_first() {
        let f = Fake::new("pr-start");
        cups_units(&f, "LoadState=loaded\nActiveState=inactive\nUnitFileState=disabled\n", "LoadState=loaded\nActiveState=inactive\nUnitFileState=enabled\n");
        f.on("systemctl enable --now cups.socket cups.service", Ok(""));
        let mut c = f.ctx();
        assert_eq!(cups(&mut c)[0].id, "printer.spooler_stopped");
        let mut j = Journal::new("t", None);
        assert!(matches!(start_cups(&mut c, &mut j), Applied(_)));
        let Undo::Exec { cmds } = &j.entries[0].undo else { panic!() };
        assert_eq!(cmds.iter().map(|v| v.join(" ")).collect::<Vec<_>>(), ["systemctl disable cups.service", "systemctl stop cups.socket", "systemctl stop cups.service"]);
        assert_eq!(f.calls().last().unwrap(), "systemctl enable --now cups.socket cups.service");
    }

    #[test]
    fn paused_then_rejecting_printers_are_fixed_with_undo() {
        let f = Fake::new("pr-paused");
        f.on("lpstat -t", Ok(LPSTAT)).on("cupsenable Lab-2", Ok(""));
        let mut c = f.ctx();
        assert_eq!(printers(&mut c)[0].id, "printer.paused");
        let mut j = Journal::new("t", None);
        assert!(matches!(resume_printer(&mut c, &mut j), Applied(_)));
        assert_eq!(j.entries[0].undo, Undo::Exec { cmds: vec![argv(&["cupsdisable", "Lab-2"])] });
        f.on("lpstat -t", Ok(LPSTAT.replace("printer Lab-2 disabled", "printer Lab-2 is idle.").as_str()));
        assert_eq!(printers(&mut c)[0].id, "printer.rejecting");
        f.on("cupsaccept Lab-2", Ok(""));
        assert!(matches!(accept_jobs(&mut c, &mut j), Applied(_)));
        assert_eq!(j.entries[1].undo, Undo::Exec { cmds: vec![argv(&["cupsreject", "Lab-2"])] });
    }

    /// A stopped queue nobody uses (not the default, nothing waiting: an old printer switched off) is left alone.
    #[test]
    fn printers_not_in_use_are_left_alone() {
        let f = Fake::new("pr-unused");
        f.on("lpstat -t", Ok(LPSTAT.replace("Lab-2-7                 root              2048   Sat Nov 28 10:01:00 2026\n", "").as_str()));
        assert_eq!(printers(&mut f.ctx())[0].id, "printer.ready");
    }

    #[test]
    fn old_jobs_are_stuck_and_cancelled() {
        let f = Fake::new("pr-jobs");
        f.on("lpstat -t", Ok(LPSTAT)).on("cancel Office-12", Ok(""));
        f.file("/var/spool/cups/d00012-001", "x").file("/var/spool/cups/d00007-001", "y");
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
        std::fs::File::options().write(true).open(f.dir.join("var/spool/cups/d00012-001")).unwrap().set_modified(old).unwrap();
        let mut c = f.ctx();
        let found = jobs(&mut c);
        assert_eq!(found[0].id, "printer.stuck_jobs");
        assert_eq!(c.bad.as_array().unwrap().len(), 1, "the fresh job is not stuck");
        assert!(matches!(clear_stuck_jobs(&mut c, &mut Journal::new("t", None)), Applied(_)));
        assert!(f.calls().contains(&"cancel Office-12".to_string()));
    }

    #[test]
    fn default_printer_set_and_undone() {
        let f = Fake::new("pr-default");
        f.on("lpstat -t", Ok("system default destination: PDF\ndevice for Office: usb://HP\ndevice for PDF: cups-pdf:/\n")).on("lpadmin -d Office", Ok(""));
        let mut c = f.ctx();
        assert_eq!(default_printer(&mut c)[0].id, "printer.default_wrong");
        let mut j = Journal::new("t", None);
        assert!(matches!(set_default_printer(&mut c, &mut j), Applied(_)));
        assert_eq!(j.entries[0].undo, Undo::Exec { cmds: vec![argv(&["lpadmin", "-d", "PDF"])] });
    }
}
