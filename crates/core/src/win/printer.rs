//! Category "printer". State comes from CIM (Win32_Printer, Win32_PrintJob, Win32_TCPIPPrinterPort: numeric status
//! fields only) and the signed-in user's registry hive (default printer); the default is set in the user's own
//! session, because SetDefaultPrinter acts for the calling user. Only the printers in use (the user's default, and any
//! with documents waiting) are judged and changed: an old printer switched off for months is left alone.

use super::categories::{Part, ps_list};
use super::fixes::{as_user, signed_in};
use super::slow::{for_requester, valid_sid};
use super::{Ctx, ps, ps_json, q};
use crate::engine::{Fix, FixOutcome, Probe};
use crate::journal::{Journal, Undo};
use crate::winlogic::{self, is_virtual, ps_items};
use crate::{Finding, Layer, NeedsUser};
use FixOutcome::*;
use serde_json::{Value, json};

pub const RULES: &str = include_str!("../../../../rules/printer.toml");

pub const PROBES: &[Probe<Ctx>] = &[
    Probe { name: "print_spooler", description: "Checking the Windows printing service", run: spooler },
    Probe { name: "printers", description: "Checking the printer you use is switched on and not paused", run: printers },
    Probe { name: "print_jobs", description: "Checking for stuck documents in the print queue", run: jobs },
    Probe { name: "default_printer", description: "Checking which printer is used by default", run: default_printer },
];

/// Quick check: spooler and stuck jobs. Not "printers": a switched-off printer shows as offline all day.
pub fn quick_parts() -> Vec<Part> {
    vec![("spooler", SPOOLER.into(), false), ("jobs", JOBS.into(), true)]
}

pub fn quick_of(c: &mut Ctx, v: &Value) -> Vec<Finding> {
    let mut f = spooler_of(c, v["spooler"].clone());
    f.extend(jobs_of(c, ps_items(&v["jobs"])));
    f
}

pub const FIXES: &[Fix<Ctx>] = &[
    Fix { name: "start_spooler", description: "Start the Windows printing service (Print Spooler) and set it to start automatically", run: start_spooler },
    Fix { name: "resume_printer", description: "Resume a paused printer", run: resume_printer },
    Fix { name: "printer_online", description: "Turn off \"Use printer offline\"", run: printer_online },
    Fix { name: "clear_stuck_jobs", description: "Remove stuck documents from the print queue (restarts the printing service if needed)", run: clear_stuck_jobs },
    Fix { name: "set_default_printer", description: "Make the real printer the default one and stop Windows from changing it", run: set_default_printer },
    Fix { name: "choose_default_printer", description: "Ask which printer to use and make it the default one", run: choose_default_printer },
];

const WIN_KEY: &str = r"Software\Microsoft\Windows NT\CurrentVersion\Windows";
/// Win32_PrintJob.StatusMask: Error 0x2, Offline 0x20, Paperout 0x40, User_Intervention_Req 0x400.
const JOB_STUCK: i64 = 0x2 | 0x20 | 0x40 | 0x400;
/// A job still queued after this long is stuck even without an error flag.
const JOB_MAX_AGE_S: i64 = 600;
/// `needs_user.kind` of "Which printer do you want to use?"; the answer is one of its `options`. A run carrying this
/// answer empty is the user asking for the question ("Use a different printer" on a result).
const CHOOSE: &str = "choose_printer";

const SPOOLER: &str = "Get-Service Spooler | % { @{status=$_.Status.ToString(); start=$_.StartType.ToString()} }";
const JOBS: &str = "Get-CimInstance Win32_PrintJob | % { @{printer=($_.Name -split ',')[0]; id=[int]$_.JobId; mask=[int]$_.StatusMask; age=[int]((Get-Date) - $_.TimeSubmitted).TotalSeconds} }";

fn spooler(c: &mut Ctx) -> Vec<Finding> {
    spooler_of(c, ps_json(SPOOLER).unwrap_or_default())
}

fn spooler_of(c: &mut Ctx, v: Value) -> Vec<Finding> {
    c.bad = v.clone();
    if v["status"] == "Running" {
        vec![Finding::ok("printer.spooler", Layer::Local, "The printing service is running.", v)]
    } else {
        vec![Finding::bad("printer.spooler_stopped", Layer::Local, "The Windows printing service is not running.", v)]
    }
}

/// Every printer, with its Standard TCP/IP port's address (`host`, `tcp`: the port number, 515 for LPR) when it has one.
fn list() -> Vec<Value> {
    ps_list(
        "$tp = @{}; Get-CimInstance Win32_TCPIPPrinterPort -EA SilentlyContinue | % { $tp[$_.Name] = $_ }
Get-CimInstance Win32_Printer | % { $t = $tp[$_.PortName]
@{name=$_.Name; port=$_.PortName; driver=$_.DriverName; status=[int]$_.ExtendedPrinterStatus; detected=[int]$_.DetectedErrorState; attributes=[int]$_.Attributes; offline=[bool]$_.WorkOffline
host=$(if ($t) { $t.HostAddress }); tcp=$(if ($t) { if ($t.Protocol -eq 2) { 515 } else { [int]$t.PortNumber } })} }",
    )
}

fn real(all: &[Value]) -> Vec<Value> {
    all.iter().filter(|p| !is_virtual(p["port"].as_str().unwrap_or(""), p["driver"].as_str().unwrap_or(""))).cloned().collect()
}

fn real_names(real: &[Value]) -> Vec<String> {
    real.iter().filter_map(|p| p["name"].as_str().map(String::from)).collect()
}

/// Does the printer's network address answer (TCP connect within 2 s)? A refused connection is an answer too.
fn reachable(host: &str, port: i64) -> bool {
    let script = format!(
        r#"$c = New-Object Net.Sockets.TcpClient
try {{ if ($c.ConnectAsync({}, {port}).Wait(2000)) {{ 'yes' }} else {{ 'no' }} }}
catch {{ $e = $_.Exception; while ($e.InnerException) {{ $e = $e.InnerException }}; if ("$($e.SocketErrorCode)" -eq 'ConnectionRefused') {{ 'yes' }} else {{ 'no' }} }}
finally {{ $c.Close() }}"#,
        q(host)
    );
    ps(&script).is_ok_and(|o| o.trim() == "yes")
}

/// The user's default printer name ("" when nobody is signed in).
fn current_default(u: &Value) -> String {
    u["device"].as_str().unwrap_or("").split(',').next().unwrap_or("").to_string()
}

/// The decoy default the user chose (`set_mode` Decoy), kept per user: an old printer they never use is the default on
/// purpose, so it is not judged as the printer in use, and a "save as file" default is not "documents go to the wrong
/// printer".
fn decoy_file(sid: &str) -> std::path::PathBuf {
    crate::data_dir().join("printer-decoy").join(format!("{}.txt", crate::file_id(sid)))
}

fn decoy_of(sid: &Value) -> Option<String> {
    sid.as_str().and_then(|s| std::fs::read_to_string(decoy_file(s)).ok()).map(|t| t.trim().to_string()).filter(|t| !t.is_empty())
}

fn printers(c: &mut Ctx) -> Vec<Finding> {
    let mut real = real(&list());
    let u = user_default();
    let default = current_default(&u);
    // A decoy default is never the printer in use; documents waiting for it still are (and show as stuck).
    let default = if decoy_of(&u["sid"]).as_deref() == Some(default.as_str()) { String::new() } else { default };
    let queued: Vec<String> = ps_list(JOBS).iter().filter_map(|j| j["printer"].as_str().map(String::from)).collect();
    // Only the printers in use are asked whether they answer (each one up to 2 s).
    let used = real_names(&winlogic::printers_in_use(&real, &default, &queued).into_iter().cloned().collect::<Vec<_>>());
    for p in real.iter_mut().filter(|p| p["name"].as_str().is_some_and(|n| used.iter().any(|u| u == n))) {
        if let (Some(h), Some(port)) = (p["host"].as_str().filter(|h| !h.is_empty()).map(String::from), p["tcp"].as_i64()) {
            p["reachable"] = json!(reachable(&h, port));
        }
    }
    let (id, names) = winlogic::printer_verdict(&real, &default, &queued);
    let ev = |names: &[String]| json!({"name": names.join("\", \""), "printers": real.iter().filter(|p| p["name"].as_str().is_some_and(|n| names.iter().any(|x| x == n))).collect::<Vec<_>>()});
    let l = Layer::Local;
    match id {
        "printer.none" => {
            c.bad = Value::Null;
            vec![Finding::bad("printer.none", l, "No printer is set up on this computer.", json!({}))]
        }
        "printer.paused" => {
            c.bad = json!(names);
            vec![Finding::bad("printer.paused", l, &format!("The printer \"{}\" is paused.", names.join("\", \"")), ev(&names))]
        }
        "printer.off" => {
            c.bad = json!({"off": names[0]});
            vec![Finding::bad("printer.off", l, &format!("The printer \"{}\" is switched off or can't be reached.", names[0]), ev(&names))]
        }
        "printer.offline" => {
            c.bad = json!(names);
            vec![Finding::bad("printer.offline", l, &format!("The printer \"{}\" is set to \"Use printer offline\".", names.join("\", \"")), ev(&names))]
        }
        _ if names.is_empty() => vec![Finding::ok("printer.ready", l, "No printer is in use yet.", json!({"default": default}))],
        _ => vec![Finding::ok("printer.ready", l, &format!("The printer \"{}\" is ready.", names.join("\", \"")), ev(&names))],
    }
}

fn jobs(c: &mut Ctx) -> Vec<Finding> {
    jobs_of(c, ps_list(JOBS))
}

fn jobs_of(c: &mut Ctx, v: Vec<Value>) -> Vec<Finding> {
    let stuck: Vec<Value> = v
        .iter()
        .filter(|j| j["mask"].as_i64().unwrap_or(0) & JOB_STUCK != 0 || j["age"].as_i64().unwrap_or(0) > JOB_MAX_AGE_S)
        .cloned()
        .collect();
    c.bad = json!(stuck);
    if stuck.is_empty() {
        vec![Finding::ok("printer.queue", Layer::Local, "Nothing is stuck in the print queue.", json!(v))]
    } else {
        vec![Finding::bad("printer.stuck_jobs", Layer::Local, "A document is stuck in the print queue and blocks printing.", json!(stuck))]
    }
}

/// Signed-in user's SID and default printer name ("Name,winspool,Ne00:" — printer names can't contain commas).
fn user_default() -> Value {
    ps_json(&format!(
        r#"$u = (Get-CimInstance Win32_ComputerSystem).UserName
if (-not $u) {{ @{{sid=$null}} }} else {{
$sid = ([Security.Principal.NTAccount]$u).Translate([Security.Principal.SecurityIdentifier]).Value
$w = Get-ItemProperty "Registry::HKU\$sid\{WIN_KEY}" -EA SilentlyContinue
@{{sid=$sid; device=$w.Device; legacy=$w.LegacyDefaultPrinterMode}} }}"#
    ))
    .unwrap_or_default()
}

/// The printer the default should be: the only real one. None when there is no or more than one choice.
pub fn wanted_default<'a>(real: &'a [Value], current: &str) -> Option<&'a str> {
    if real.iter().any(|p| p["name"] == current) {
        return None; // already a real printer
    }
    match real {
        [one] => one["name"].as_str(),
        _ => None,
    }
}

/// With two or more printers, the check asks which one to use ("printer.choose") until this run's answer is the default.
fn default_printer(c: &mut Ctx) -> Vec<Finding> {
    let u = user_default();
    if u["sid"].is_null() {
        return vec![]; // nobody signed in: no per-user default to judge
    }
    let current = current_default(&u);
    let all = list();
    let real = real(&all);
    let names = real_names(&real);
    let chosen = c.answers.get(CHOOSE).cloned();
    let virt: Vec<&str> = all.iter().filter(|p| !real.contains(p)).filter_map(|p| p["name"].as_str()).collect();
    let decoy = decoy_of(&u["sid"]).filter(|d| *d == current);
    let mut ev = json!({"default": current, "name": current, "user_sid": u["sid"], "legacy_mode": u["legacy"], "printers": names, "virtual": virt, "decoy": decoy});
    if decoy.is_some() {
        c.bad = Value::Null;
        return vec![Finding::ok("printer.default", Layer::Local, &format!("Documents go to \"{current}\", as you chose."), ev)];
    }
    if let Some(want) = wanted_default(&real, &current) {
        c.bad = json!({"want": want, "old": u["device"], "old_legacy": u["legacy"], "sid": u["sid"]});
        return vec![Finding::bad("printer.default_wrong", Layer::Local, &format!("Documents go to \"{current}\" instead of the printer \"{want}\"."), ev)];
    }
    c.bad = Value::Null; // no printer switched off: every one is offered
    match winlogic::printer_offer(&names, &current, chosen.as_deref()) {
        winlogic::PrinterOffer::Ask("printer.no_default") => vec![Finding::bad("printer.no_default", Layer::Local, "Documents don't go to any of your printers.", ev)],
        winlogic::PrinterOffer::Ask(_) => vec![Finding::bad("printer.choose", Layer::Local, &format!("Documents go to \"{current}\"; other printers are set up too."), ev)],
        offer => {
            // `choices`: the GUI offers "Use a different printer" on the result (healthy: no question asked).
            if let winlogic::PrinterOffer::Option(o) = offer {
                ev["choices"] = json!(o);
            }
            vec![Finding::ok("printer.default", Layer::Local, &format!("Documents go to \"{current}\"."), ev)]
        }
    }
}

fn record(j: &mut Journal, fix: &str, undo: Undo) -> Result<(), FixOutcome> {
    j.record(fix, undo).map(|_| ()).map_err(|e| Failed(format!("Could not save the undo record, so nothing was changed ({e}).")))
}

fn start_spooler(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let stop = if c.bad["status"] == "Running" { "" } else { "; Stop-Service Spooler -Force" };
    if let Err(e) = record(j, "start_spooler", Undo::Ps { script: format!("Set-Service Spooler -StartupType {}{stop}", q(c.bad["start"].as_str().unwrap_or("Automatic"))) }) {
        return e;
    }
    match ps("Set-Service Spooler -StartupType Automatic; Start-Service Spooler; Start-Sleep 2") {
        Ok(_) => Applied("Started the Windows printing service.".into()),
        Err(e) => Failed(format!("Starting the printing service failed: {e}")),
    }
}

fn names(c: &Ctx) -> Vec<String> {
    c.bad.as_array().into_iter().flatten().filter_map(|p| p.as_str().map(String::from)).collect()
}

/// `-Filter` argument selecting one printer by name, as a single-quoted PowerShell literal: names come from network
/// devices and shares, and inside "..." PowerShell would run a `$(...)` in the name as SYSTEM. WQL escapes \ and '.
fn name_filter(name: &str) -> String {
    q(&format!("Name='{}'", name.replace('\\', r"\\").replace('\'', r"\'")))
}

/// Calls a Win32_Printer method on each named printer; Err if any returns non-zero.
fn printer_method(names: &[String], method: &str) -> String {
    names
        .iter()
        .map(|n| format!("$rc = (Invoke-CimMethod -InputObject (Get-CimInstance Win32_Printer -Filter {}) -MethodName {method}).ReturnValue; if ($rc) {{ throw \"{method} rc=$rc\" }}", name_filter(n)))
        .collect::<Vec<_>>()
        .join("\n")
}

fn resume_printer(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let n = names(c);
    if n.is_empty() {
        return Skipped("No printer needs this.".into());
    }
    if let Err(e) = record(j, "resume_printer", Undo::Ps { script: printer_method(&n, "Pause") }) {
        return e;
    }
    match ps(&printer_method(&n, "Resume")) {
        Ok(_) => Applied(format!("Resumed the paused printer \"{}\".", n.join("\", \""))),
        Err(e) => Failed(format!("Resuming the printer failed: {e}")),
    }
}

fn set_offline(names: &[String], on: bool) -> String {
    names
        .iter()
        .map(|n| format!("Get-CimInstance Win32_Printer -Filter {} | Set-CimInstance -Property @{{WorkOffline=${on}}}", name_filter(n)))
        .collect::<Vec<_>>()
        .join("\n")
}

fn printer_online(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let n = names(c);
    if n.is_empty() {
        return Skipped("No printer needs this.".into());
    }
    if let Err(e) = record(j, "printer_online", Undo::Ps { script: set_offline(&n, true) }) {
        return e;
    }
    match ps(&set_offline(&n, false)) {
        Ok(_) => Applied(format!("Switched the printer \"{}\" back online.", n.join("\", \""))),
        Err(e) => Failed(format!("Switching the printer online failed: {e}")),
    }
}

/// Nothing to journal: a removed print job can't be put back, and the document itself is untouched (it can be printed again).
fn clear_stuck_jobs(c: &mut Ctx, _: &mut Journal) -> FixOutcome {
    let stuck: Vec<(String, i64)> =
        c.bad.as_array().into_iter().flatten().filter_map(|j| Some((j["printer"].as_str()?.to_string(), j["id"].as_i64()?))).collect();
    if stuck.is_empty() {
        return Skipped("No stuck documents.".into());
    }
    let filter = stuck.iter().map(|(p, id)| format!("($_.JobId -eq {id} -and $_.Name -like {})", q(&format!("{p},*")))).collect::<Vec<_>>().join(" -or ");
    // A job the printer stopped taking hangs in "deleting" until the spooler lets go of it: restart the spooler
    // and drop only those jobs' spool files (job N = 0000N.SPL/.SHD) if cancelling alone doesn't work.
    let files = stuck.iter().map(|(_, id)| format!("'{id:05}.SPL','{id:05}.SHD'")).collect::<Vec<_>>().join(",");
    let script = format!(
        r#"function Left {{ @(Get-CimInstance Win32_PrintJob | ? {{ {filter} }}) }}
Left | Remove-CimInstance -EA SilentlyContinue
for ($i = 0; $i -lt 5 -and (Left); $i++) {{ Start-Sleep 1 }}
if (Left) {{
  Stop-Service Spooler -Force
  try {{ foreach ($f in @({files})) {{ Remove-Item (Join-Path "$env:SystemRoot\System32\spool\PRINTERS" $f) -Force -EA SilentlyContinue }} }}
  finally {{ Start-Service Spooler; Start-Sleep 2 }}
}}
if (Left) {{ throw 'jobs still queued' }}"#
    );
    match ps(&script) {
        Ok(_) => Applied("Removed a stuck document from the print queue. Please print it again.".into()),
        Err(e) => Failed(format!("Clearing the print queue failed: {e}")),
    }
}

/// Script for the user's session: set the default via winspool (acts for the calling user).
fn set_default_script(name: &str) -> String {
    format!(
        "Add-Type -Namespace AH -Name W -MemberDefinition '[DllImport(\"winspool.drv\", CharSet = CharSet.Unicode)] public static extern bool SetDefaultPrinter(string n);'; [void][AH.W]::SetDefaultPrinter({})",
        q(name)
    )
}

/// Makes `want` the user's default and turns off "Let Windows manage my default printer" (LegacyDefaultPrinterMode=1;
/// otherwise Windows moves the default to the last-used printer again). Undo puts both back. `old`: the registry's
/// Device value before ("Name,winspool,Ne00:"); `old_legacy`: LegacyDefaultPrinterMode before (null: not set).
fn switch_default(j: &mut Journal, fix: &str, sid: &str, want: &str, old: &Value, old_legacy: &Value) -> Result<(), FixOutcome> {
    let key = q(&format!(r"Registry::HKU\{sid}\{WIN_KEY}"));
    let undo_legacy = match old_legacy.as_i64() {
        Some(v) => format!("Set-ItemProperty {key} -Name LegacyDefaultPrinterMode -Value {v} -Type DWord"),
        None => format!("Remove-ItemProperty {key} -Name LegacyDefaultPrinterMode -EA SilentlyContinue"),
    };
    let undo_default = old.as_str().and_then(|d| d.split(',').next()).filter(|d| !d.is_empty()).map(|d| as_user(&set_default_script(d))).unwrap_or_default();
    record(j, fix, Undo::Ps { script: format!("{undo_legacy}\n{undo_default}") })?;
    let apply = format!("Set-ItemProperty {key} -Name LegacyDefaultPrinterMode -Value 1 -Type DWord\n{}", as_user(&set_default_script(want)));
    if let Err(e) = ps(&apply) {
        return Err(Failed(format!("Changing the default printer failed: {e}")));
    }
    if current_default(&user_default()) == want {
        Ok(())
    } else {
        Err(Failed("Tried to change the default printer, but Windows kept the old one.".into()))
    }
}

fn set_default_printer(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let (Some(want), Some(sid)) = (c.bad["want"].as_str().map(String::from), c.bad["sid"].as_str().map(String::from)) else {
        return Skipped("No default printer to change.".into());
    };
    if !signed_in() {
        return Skipped("Nobody is signed in, so the default printer can't be changed.".into());
    }
    let (old, old_legacy) = (c.bad["old"].clone(), c.bad["old_legacy"].clone());
    match switch_default(j, "set_default_printer", &sid, &want, &old, &old_legacy) {
        Ok(()) => Applied(format!("Made \"{want}\" the default printer again.")),
        Err(e) => e,
    }
}

/// "Which printer do you want to use?" (the installed printers but one switched off, `c.bad["off"]`), then the answer
/// made the signed-in user's default. The answer must be one of the printers offered to this user and still installed.
fn choose_default_printer(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let off = c.bad["off"].as_str().map(String::from);
    let u = user_default();
    let Some(sid) = u["sid"].as_str().filter(|s| valid_sid(s)).map(String::from) else {
        return Skipped("Nobody is signed in to Windows.".into());
    };
    if !for_requester(&sid, crate::run_user().as_deref()) || !signed_in() {
        return Skipped("The default printer belongs to the person signed in at this computer; only they can change it.".into());
    }
    let installed = real_names(&real(&list()));
    let Some(options) = winlogic::printer_choices(&installed, off.as_deref()) else {
        return Skipped("No other printer is set up.".into());
    };
    let current = current_default(&u);
    if let Some(want) = c.answers.get(CHOOSE).cloned() {
        let offered = crate::take_offer(CHOOSE).map(|(_, d)| d["options"].clone()).unwrap_or_default();
        let ok = offered.as_array().is_some_and(|o| o.iter().any(|x| x == want.as_str())) && installed.contains(&want);
        if ok && want == current {
            return Skipped(format!("\"{want}\" is already the default printer."));
        }
        if ok {
            return match switch_default(j, "choose_default_printer", &sid, &want, &u["device"], &u["legacy"]) {
                Ok(()) => Applied(format!("Made \"{want}\" the default printer, so documents go to it.")),
                Err(e) => e,
            };
        }
    }
    // Whole sentences, not grammar pieces: each one is translated as it is (i18n.rs).
    let prompt = match (&off, u["legacy"].as_i64() == Some(1)) {
        (Some(o), _) => format!("\"{o}\" is switched off or can't be reached. Which printer do you want to use instead?"),
        (None, true) => "Which printer do you want to use?".to_string(),
        (None, false) => "Which printer do you want to use? Autoheal also stops Windows from changing it by itself.".to_string(),
    };
    crate::ask_with(CHOOSE, &format!("{sid} {prompt}"), &json!({"options": options}));
    NeedsUser(NeedsUser { router: None, kind: CHOOSE.into(), options, ssid: None, query: None, prompt })
}

/// `needs_user.kind` of the yes to `set_mode` (the agent's `PRINTER_OFFER`); the service keeps what the yes does.
const CONFIRM_MODE: &str = "confirm_printer_mode";

/// How Windows picks the signed-in user's default printer (the assistant's `printer_default_mode`). Without `agreed`
/// (the user's yes, which only the service passes) it only asks. Journaled: undo puts the default, "Let Windows
/// manage my default printer" and the remembered decoy back.
pub fn set_mode(j: &mut Journal, mode: winlogic::PrinterMode, printer: Option<&str>, agreed: bool) -> FixOutcome {
    use winlogic::PrinterMode::*;
    let u = user_default();
    let Some(sid) = u["sid"].as_str().filter(|s| valid_sid(s)).map(String::from) else {
        return Skipped("Nobody is signed in to Windows.".into());
    };
    if !for_requester(&sid, crate::run_user().as_deref()) || !signed_in() {
        return Skipped("The default printer belongs to the person signed in at this computer; only they can change it.".into());
    }
    let all = list();
    let installed = real_names(&real(&all));
    let current = current_default(&u);
    // LegacyDefaultPrinterMode 1: the user picks the default; 0 or not set: Windows manages it.
    let manages = u["legacy"].as_i64() != Some(1);
    let target = match (mode, printer.map(str::trim).filter(|p| !p.is_empty())) {
        (WindowsManages, _) => None,
        (_, Some(p)) if installed.iter().any(|n| n == p) => Some(p.to_string()),
        (_, Some(p)) => return Skipped(format!("No printer \"{p}\" is set up on this computer.")),
        (Fixed, None) => None,
        (Decoy, None) => match winlogic::safe_decoy(&all) {
            Some(d) => Some(d),
            None => return Skipped("Neither \"Microsoft Print to PDF\" nor the XPS Document Writer is set up on this computer.".into()),
        },
    };
    let to_current = target.as_deref().is_none_or(|t| t == current);
    match mode {
        WindowsManages if manages => return Skipped("Windows already chooses the default printer by itself: the last printer you used.".into()),
        Fixed | Decoy if !manages && to_current => return Skipped(format!("\"{current}\" is already the default printer, and Windows doesn't change it.")),
        _ => {}
    }
    let virtual_target = target.as_deref().is_some_and(|t| !installed.iter().any(|n| n == t));
    if !agreed {
        let prompt = winlogic::printer_mode_question(mode, target.as_deref(), &current, virtual_target);
        return NeedsUser(NeedsUser { router: None, kind: CONFIRM_MODE.into(), options: vec![], ssid: None, query: None, prompt });
    }
    let key = q(&format!(r"Registry::HKU\{sid}\{WIN_KEY}"));
    let legacy = |v: i64| format!("Set-ItemProperty {key} -Name LegacyDefaultPrinterMode -Value {v} -Type DWord");
    if mode == WindowsManages {
        let undo = match u["legacy"].as_i64() {
            Some(v) => legacy(v),
            None => format!("Remove-ItemProperty {key} -Name LegacyDefaultPrinterMode -EA SilentlyContinue"),
        };
        if let Err(e) = record(j, "printer_default_mode", Undo::Ps { script: undo }) {
            return e;
        }
        return match ps(&legacy(0)) {
            Ok(_) => Applied("Windows now makes the last printer you used the default, and on a laptop it can switch to the last printer used at each place.".into()),
            Err(e) => Failed(format!("Changing the default printer setting failed: {e}")),
        };
    }
    let Some(t) = target.filter(|t| *t != current) else {
        // Fixed, keeping the current default: only stop Windows from changing it.
        let undo = match u["legacy"].as_i64() {
            Some(v) => legacy(v),
            None => format!("Remove-ItemProperty {key} -Name LegacyDefaultPrinterMode -EA SilentlyContinue"),
        };
        if let Err(e) = record(j, "printer_default_mode", Undo::Ps { script: undo }) {
            return e;
        }
        return match ps(&legacy(1)) {
            Ok(_) => Applied(format!("\"{current}\" stays the default printer, and Windows no longer changes it by itself.")),
            Err(e) => Failed(format!("Changing the default printer setting failed: {e}")),
        };
    };
    if mode == Decoy {
        // Remembered first, so the undo (newest first) forgets it after putting the old default back.
        let f = decoy_file(&sid);
        let undo = match std::fs::read_to_string(&f) {
            Ok(old) => format!("Set-Content -LiteralPath {} -Value {} -NoNewline", q(&f.to_string_lossy()), q(old.trim())),
            Err(_) => format!("Remove-Item -LiteralPath {} -EA SilentlyContinue", q(&f.to_string_lossy())),
        };
        if let Err(e) = record(j, "printer_default_mode", Undo::Ps { script: undo }) {
            return e;
        }
        if let Err(e) = f.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|_| std::fs::write(&f, &t)) {
            return Failed(format!("Could not remember the chosen printer ({e})."));
        }
    }
    if let Err(e) = switch_default(j, "printer_default_mode", &sid, &t, &u["device"], &u["legacy"]) {
        return e;
    }
    Applied(match mode {
        Decoy if virtual_target => format!("Made \"{t}\" the default printer: a document you forget to send to a printer now only opens a Save window, and nothing prints by mistake."),
        Decoy => format!("Made \"{t}\" the default printer. Documents you forget to send elsewhere wait in its queue; Autoheal's printer check shows them."),
        _ => format!("Made \"{t}\" the default printer, and Windows no longer changes it by itself."),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The quick check's batch output in every shape PowerShell 5.1 gives it.
    #[test]
    fn quick_takes_every_powershell_shape() {
        let mut c = Ctx::new(None, Default::default());
        let ids = |f: Vec<Finding>| f.iter().map(|x| x.id.clone()).collect::<Vec<_>>();
        let job = json!({"printer": "HP", "id": 3, "mask": 0x2, "age": 5});
        let run = json!({"status": "Running", "start": "Automatic"});
        for nothing in [json!({}), Value::Null, json!([])] {
            assert_eq!(ids(quick_of(&mut c, &json!({"spooler": run, "jobs": nothing}))), ["printer.spooler", "printer.queue"]);
            assert_eq!(ids(quick_of(&mut c, &crate::winlogic::ps_clean(json!({"spooler": nothing, "jobs": []}))))[0], "printer.spooler_stopped");
        }
        assert_eq!(ids(quick_of(&mut c, &json!({"spooler": run, "jobs": job})))[1], "printer.stuck_jobs", "one job, unrolled");
        assert_eq!(ids(quick_of(&mut c, &json!({"spooler": run, "jobs": [job, {"id": 4, "mask": 0, "age": 1}]})))[1], "printer.stuck_jobs");
        assert_eq!(ids(quick_of(&mut c, &Value::Null)), ["printer.spooler_stopped", "printer.queue"]);
    }

    #[test]
    fn printer_names_stay_data() {
        // PowerShell sees one verbatim string; WQL gets the name with \ and ' escaped.
        assert_eq!(name_filter(r"\\srv\HP's $(calc)"), r"'Name=''\\\\srv\\HP\''s $(calc)'''");
        assert!(!set_offline(&["x".into()], true).contains('"'), "no expandable string around the name");
    }

    #[test]
    fn default_choice() {
        let p = |n: &str| json!({"name": n});
        assert_eq!(wanted_default(&[p("HP")], "Microsoft Print to PDF"), Some("HP"));
        assert_eq!(wanted_default(&[p("HP")], ""), Some("HP"), "no default at all");
        assert_eq!(wanted_default(&[p("HP")], "HP"), None);
        assert_eq!(wanted_default(&[p("HP"), p("Canon")], "Microsoft Print to PDF"), None, "can't guess between two");
        assert_eq!(wanted_default(&[], "Microsoft Print to PDF"), None);
    }
}
