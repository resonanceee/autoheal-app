//! Category "slow": slow computer. Disk space, memory, CPU and power settings come from CIM, process objects
//! and powercfg exit codes. Never closes a program without the user's yes; a CPU hog only gets a lower priority.

use super::categories::Part;
use super::{Ctx, ps, ps_json, q};
use crate::engine::{Fix, FixOutcome, Probe};
use crate::journal::{Journal, Undo};
use crate::winlogic::GONE;
use crate::{Finding, Layer, NeedsUser};
use FixOutcome::*;
use serde::Deserialize;
use serde_json::{Value, json};

pub const RULES: &str = include_str!("../../../../rules/slow.toml");

pub const PROBES: &[Probe<Ctx>] = &[
    Probe { name: "disk_space", description: "Checking free space on the main disk", run: disk },
    Probe { name: "memory", description: "Checking free memory", run: memory },
    Probe { name: "cpu", description: "Checking for a program that keeps the processor busy", run: cpu },
    Probe { name: "power_plan", description: "Checking the power settings don't slow the computer down", run: power },
    Probe { name: "graphics_card", description: "Checking the graphics card is switched on", run: graphics_card },
];

/// Quick check: disk (without the Recycle Bin's size, which only the fix needs and can take seconds to add up) and
/// power settings (in-process). Not cpu: it samples for seconds; not memory: use comes and goes.
pub fn quick_parts() -> Vec<Part> {
    vec![("disk", disk_script(false), false)]
}

pub fn quick_of(c: &mut Ctx, v: &Value) -> Vec<Finding> {
    let mut f = disk_of(c, v["disk"].clone());
    f.extend(power(c));
    f
}

pub const FIXES: &[Fix<Ctx>] = &[
    Fix { name: "clean_temp_files", description: "Delete temporary files older than a week (the ones Windows Disk Cleanup removes)", run: clean_temp_files },
    Fix { name: "empty_recycle_bin", description: "Empty the Recycle Bin, after the user says yes", run: empty_recycle_bin },
    Fix { name: "lower_priority", description: "Make a program that hogs the processor run in the background (lower priority)", run: lower_priority },
    Fix { name: "close_app", description: "Close a program that uses most of the memory, after the user says yes", run: close_app },
    Fix { name: "balanced_power_plan", description: "Switch from the Power saver plan to the Balanced plan", run: balanced_power_plan },
    Fix { name: "full_cpu_speed", description: "Let the processor run at full speed again (maximum processor state 100%)", run: full_cpu_speed },
    Fix { name: "enable_device", description: "Switch the graphics card back on in Device Manager (undoable)", run: super::driver::enable_device },
    Fix { name: "defender_cpu_limit", description: "Let Microsoft Defender's scans use less of the processor and run when the computer is idle, after the user says yes", run: defender_cpu_limit },
];

const GB: f64 = 1024.0 * 1024.0 * 1024.0;
const BALANCED: &str = "381b4222-f694-41f0-9685-ff5bb260df2e";
/// GUID_MAX_POWER_SAVINGS (learn.microsoft.com "Power Policy Settings").
const POWER_SAVER: &str = "a1841308-3541-4fab-bc81-f71556f20b4a";
pub(crate) const SUB_PROCESSOR: &str = "54533251-82be-4824-96c1-47b60b740d00"; // GUID_PROCESSOR_SETTINGS_SUBGROUP
pub(crate) const THROTTLE_MAX: &str = "bc5038f7-23e0-4960-96da-33abaf5935ec"; // PROCTHROTTLEMAX
/// Windows' shell and session processes: never re-prioritised or closed.
const PROTECTED: &[&str] = &["explorer", "dwm", "csrss", "winlogon", "wininit", "lsass", "services", "smss", "sihost", "ctfmon", "fontdrvhost", "audiodg", "svchost", "autoheal"];

/// Nearly full: under 10 GB or under 5% free (same rule as lab/cat.ps1 DiskLimit).
pub fn disk_full(free: f64, size: f64) -> bool {
    free < (10.0 * GB).max(0.05 * size)
}

/// Answered, but not yes: the user said no, so the fix is skipped instead of asked again.
fn no(c: &Ctx, kind: &str) -> bool {
    c.answers.get(kind).is_some_and(|a| !crate::is_yes(a))
}

fn gb(b: f64) -> String {
    format!("{:.0} GB", (b / GB).max(1.0))
}

/// `$u` = the user signed in at the console (DOMAIN\name, as Get-Process -IncludeUserName shows it), `$sid` = their SID.
/// The data-loss fixes only ever touch this user's things (same user as fixes::as_user).
pub(crate) const CONSOLE: &str = r#"$u = (Get-CimInstance Win32_ComputerSystem).UserName
$sid = if ($u) { try { ([Security.Principal.NTAccount]$u).Translate([Security.Principal.SecurityIdentifier]).Value } catch { $null } }"#;

/// The console user's SID (`quick::screen_user`); None when nobody is signed in at the screen.
pub fn console_sid() -> Option<String> {
    ps_json(&format!("{CONSOLE}\n@{{sid=$sid}}")).ok()?["sid"].as_str().filter(|s| valid_sid(s)).map(String::from)
}

/// A SID as Windows writes it (S-1-5-21-...): safe to put in a path.
pub fn valid_sid(s: &str) -> bool {
    s.len() > 4 && s.starts_with("S-1-") && s[4..].chars().all(|c| c.is_ascii_digit() || c == '-')
}

/// The console user's data may only be deleted on their own request (or from the local admin CLI, `requester` None).
pub fn for_requester(console_sid: &str, requester: Option<&str>) -> bool {
    requester.is_none_or(|r| r == console_sid)
}

/// Free and total space of the system drive, and (`bin`) the console user's Recycle Bin size: deleted items are $R*
/// entries in their folder of the system drive.
fn disk_script(bin: bool) -> String {
    format!(
        r#"{CONSOLE}
$d = Get-CimInstance Win32_LogicalDisk -Filter "DeviceID='$env:SystemDrive'"
$bin = 0; if ($sid -and ${bin}) {{ Get-ChildItem "$env:SystemDrive\`$Recycle.Bin\$sid" -Force -Filter '$R*' -EA SilentlyContinue | % {{
  if ($_.PSIsContainer) {{ $bin += (Get-ChildItem $_.FullName -Recurse -File -Force -EA SilentlyContinue | Measure-Object Length -Sum).Sum }} else {{ $bin += $_.Length }} }} }}
@{{free=[double]$d.FreeSpace; size=[double]$d.Size; recycle_bin=[double]$bin; sid=$sid}}"#
    )
}

fn disk(c: &mut Ctx) -> Vec<Finding> {
    disk_of(c, ps_json(&disk_script(true)).unwrap_or_default())
}

fn disk_of(c: &mut Ctx, v: Value) -> Vec<Finding> {
    c.bad = v.clone();
    let (free, size) = (v["free"].as_f64().unwrap_or(f64::MAX), v["size"].as_f64().unwrap_or(0.0));
    if disk_full(free, size) {
        vec![Finding::bad("slow.disk_full", Layer::Local, &format!("The main disk is almost full (only {} free).", gb(free)), v)]
    } else {
        vec![Finding::ok("slow.disk", Layer::Local, "There is enough free disk space.", v)]
    }
}

#[derive(Deserialize, serde::Serialize, Debug, Clone, PartialEq)]
pub struct Proc {
    pub pid: u32,
    pub name: String,
    /// ProcessPriorityClass value.
    pub prio: u32,
    /// Share of the whole machine (all cores), percent.
    #[serde(default)]
    pub pct: f64,
    /// Private memory, MB.
    #[serde(default)]
    pub mb: f64,
    /// Start time as FILETIME, to make sure a later undo/close hits the same process, not a reused pid.
    pub start: i64,
    /// Owner as DOMAIN\name (memory probe only).
    #[serde(default)]
    pub user: Option<String>,
}

fn protected(p: &Proc) -> bool {
    PROTECTED.contains(&p.name.to_ascii_lowercase().as_str())
}

/// Normal (32), AboveNormal (32768), High (128), RealTime (256); Idle and BelowNormal don't slow the user down.
fn normal_or_higher(prio: u32) -> bool {
    matches!(prio, 32 | 128 | 256 | 32768)
}

/// A single program using at least half the machine at normal priority.
pub fn cpu_hog(top: &[Proc]) -> Option<&Proc> {
    top.iter().find(|p| p.pct >= 50.0 && normal_or_higher(p.prio) && !protected(p))
}

/// The program to offer closing when memory is low: one of `owner`'s that alone holds at least a fifth of the RAM.
/// Never another user's: closing it loses their unsaved work on someone else's yes.
pub fn memory_hog<'a>(top: &'a [Proc], total_mb: f64, owner: &str) -> Option<&'a Proc> {
    top.iter()
        .filter(|p| !protected(p) && p.user.as_deref().is_some_and(|u| u.eq_ignore_ascii_case(owner)))
        .max_by(|a, b| a.mb.total_cmp(&b.mb))
        .filter(|p| p.mb >= 0.2 * total_mb)
}

/// User programs only (interactive sessions): services and remote shells run in session 0.
const USER_PROCS: &str = "Get-Process | ? { $_.SessionId -ne 0 -and $_.StartTime }";

fn memory(c: &mut Ctx) -> Vec<Finding> {
    let mut v = ps_json(&format!(
        r#"{CONSOLE}
$os = Get-CimInstance Win32_OperatingSystem
$top = @(Get-Process -IncludeUserName | ? {{ $_.SessionId -ne 0 -and $_.StartTime }} | sort PrivateMemorySize64 -Descending | select -First 20 | % {{ @{{pid=$_.Id; name=$_.ProcessName; prio=[int]$_.PriorityClass; mb=[math]::Round($_.PrivateMemorySize64 / 1MB); start=$_.StartTime.ToFileTimeUtc(); user=$_.UserName}} }})
@{{avail_mb=[math]::Round($os.FreePhysicalMemory / 1KB); total_mb=[math]::Round($os.TotalVisibleMemorySize / 1KB); top=$top; user=$u; sid=$sid}}"#
    ))
    .unwrap_or_default();
    let (avail, total) = (v["avail_mb"].as_f64().unwrap_or(f64::MAX), v["total_mb"].as_f64().unwrap_or(0.0));
    let (owner, sid) = (v["user"].as_str().unwrap_or("").to_string(), v["sid"].clone());
    let top: Vec<Proc> = crate::winlogic::ps_items(&v["top"]).into_iter().filter_map(|p| serde_json::from_value(p).ok()).collect();
    c.bad = json!(memory_hog(&top, total, &owner).map(|p| json!({"pid": p.pid, "name": p.name, "start": p.start, "mb": p.mb, "sid": sid})));
    // Evidence ends up in the report: only the console user's programs, not what other users run.
    v["top"] = json!(top.iter().filter(|p| p.user.as_deref().is_some_and(|u| u.eq_ignore_ascii_case(&owner))).take(5).map(|p| json!({"name": p.name, "mb": p.mb})).collect::<Vec<_>>());
    if avail < 0.1 * total {
        vec![Finding::bad("slow.memory_low", Layer::Local, "The computer is almost out of memory.", v)]
    } else {
        vec![Finding::ok("slow.memory", Layer::Local, "There is enough free memory.", v)]
    }
}

/// Microsoft Defender's engine (MsMpEng) runs as a protected service in session 0, so the user-program sample never
/// sees it: its processor time comes from Win32_Process, which reads it without opening the process.
const MSMPENG: &str = r#"$m = @(Get-CimInstance Win32_Process -Filter "Name='MsMpEng.exe'" -EA SilentlyContinue)[0]; if ($m) { ([double]$m.KernelModeTime + [double]$m.UserModeTime) / 1e7 } else { $null }"#;

/// The antivirus programs Windows Security knows of, as `$av` (`health::active_av`); none on Windows Server. An
/// uninstalled one often stays registered: `gone` when every path it gives to its program is missing (needs
/// `winlogic::GONE`; Defender's product path is a windowsdefender:// link, so its reporting exe decides).
pub(crate) const AV: &str = r#"$av = @(try { Get-CimInstance -Namespace root/SecurityCenter2 -ClassName AntiVirusProduct -EA Stop | % { $f = @(@($_.pathToSignedProductExe, $_.pathToSignedReportingExe) | ? { $_ })
  @{name=$_.displayName; state=[int64]$_.productState; gone=($f.Count -gt 0 -and @($f | ? { -not (gone $_ $null) }).Count -eq 0)} } } catch {})"#;

/// Microsoft Defender's state (`health::defender_cause`). A running scan comes from the Defender/Operational log
/// (`health::defender_scan`): Get-MpComputerStatus keeps the previous scan's start and end until a scan is over, so its
/// times only say when the last scan ended. Event fields are read by name from the event XML (names aren't localized);
/// the scan id falls back to the first GUID among the values.
/// The assistant's `antivirus_status` (read-only): the antivirus programs this computer has, from Windows Security's
/// list without the leftovers of uninstalled ones (issue #52), and Microsoft Defender's scans and virus list.
pub fn antivirus_status() -> Value {
    let s = defender_status();
    crate::health::antivirus_report(&s)
}

fn defender_status() -> Value {
    let mut s = ps_json(&format!(
        r#"$s = Get-MpComputerStatus -EA SilentlyContinue; $now = Get-Date
function mins($t) {{ if ($t) {{ [int]($now - $t).TotalMinutes }} else {{ $null }} }}
function day($t) {{ if ($t) {{ $t.ToString('yyyy-MM-dd HH:mm') }} else {{ $null }} }}
{GONE}
{AV}
$ev = @(try {{ Get-WinEvent -FilterHashtable @{{LogName='Microsoft-Windows-Windows Defender/Operational'; Id=1000,1001,1002,1005; StartTime=$now.AddHours(-6)}} -EA Stop | % {{
  $d = @{{}}; foreach ($x in ([xml]$_.ToXml()).Event.EventData.Data) {{ $d[$x.Name] = $x.InnerText }}
  $g = if ($d['Scan ID']) {{ $d['Scan ID'] }} else {{ @($d.Values | ? {{ $_ -match '^\{{?[0-9a-f]{{8}}-([0-9a-f]{{4}}-){{3}}[0-9a-f]{{12}}\}}?$' }})[0] }}
  @{{id=$_.Id; rec=$_.RecordId; scan=$g; kind=$d['Scan Parameters Index']; min=(mins $_.TimeCreated); at=$_.TimeCreated.ToString('HH:mm')}} }} }} catch {{}})
@{{events=$ev; last_quick=(day $s.QuickScanEndTime); last_full=(day $s.FullScanEndTime); sig_min=(mins $s.AntivirusSignatureLastUpdated); av=$av}}"#
    ))
    .unwrap_or_default();
    s["scan"] = crate::health::defender_scan(&s["events"]);
    // A leftover registration is no antivirus at all, not even in the evidence the assistant reads.
    s["av"] = json!(crate::winlogic::present(&s["av"]));
    if let Some(o) = s.as_object_mut() {
        o.remove("events");
    }
    s
}

/// `needs_user.kind` of "let Defender's scans use less of the processor?".
const DEFENDER_KIND: &str = "confirm_defender_limit";

fn cpu(c: &mut Ctx) -> Vec<Finding> {
    let v = ps_json(&format!(
        r#"$a = @{{}}; {USER_PROCS} | % {{ $a[$_.Id] = $_.TotalProcessorTime.TotalSeconds }}
$d = {{ {MSMPENG} }}; $d0 = & $d
Start-Sleep 3; $n = [Environment]::ProcessorCount; $d1 = & $d
$top = @({USER_PROCS} | ? {{ $a.ContainsKey($_.Id) }} | % {{ @{{pid=$_.Id; name=$_.ProcessName; prio=[int]$_.PriorityClass; start=$_.StartTime.ToFileTimeUtc(); pct=[math]::Round(100 * ($_.TotalProcessorTime.TotalSeconds - $a[$_.Id]) / 3 / $n, 1)}} }} | sort {{ $_.pct }} -Descending | select -First 5)
$def = if ($null -ne $d0 -and $null -ne $d1) {{ [math]::Round(100 * ($d1 - $d0) / 3 / $n, 1) }} else {{ $null }}
@{{top=$top; defender=$def; cpus=$n}}"#
    ))
    .unwrap_or_default();
    let top: Vec<Proc> = crate::winlogic::ps_items(&v["top"]).into_iter().filter_map(|p| serde_json::from_value(p).ok()).collect();
    let pct = v["defender"].as_f64();
    let user = top.first().map_or(0.0, |p| p.pct);
    let cpus = v["cpus"].as_f64().unwrap_or(1.0);
    // The user's yes to limiting Defender stands on the finding they were shown, even if this sample is calmer.
    let agreed = c.answers.get(DEFENDER_KIND).is_some_and(|a| crate::is_yes(a));
    if agreed || pct.is_some_and(|p| crate::health::defender_busy(p, cpus) && p >= user) {
        let s = defender_status();
        if let Some(id) = crate::health::defender_cause(pct, cpus, user, &s, agreed) {
            let names = crate::browsers::and(&crate::health::active_av(&s["av"]));
            let ev = json!({"pct": format!("{:.0}", pct.unwrap_or(0.0)), "since": s["scan"]["since"], "names": names, "status": s, "top": top});
            c.bad = ev.clone();
            const SCAN: &str = "Microsoft Defender is scanning this computer for viruses.";
            return vec![match id {
                "slow.two_antivirus" => Finding::bad("slow.two_antivirus", Layer::Local, &format!("Two antivirus programs run at the same time: {names}."), ev),
                "slow.defender_busy" => Finding::bad("slow.defender_busy", Layer::Local, "Microsoft Defender keeps the processor busy.", ev),
                "slow.defender_update" => Finding::bad("slow.defender_update", Layer::Local, "Microsoft Defender has just updated its virus list and is checking files.", ev),
                "slow.defender_full_scan" => Finding::bad("slow.defender_full_scan", Layer::Local, SCAN, ev),
                _ => Finding::bad("slow.defender_quick_scan", Layer::Local, SCAN, ev),
            }];
        }
    }
    let v = json!(top);
    match cpu_hog(&top) {
        Some(p) => {
            c.bad = json!({"pid": p.pid, "name": p.name, "prio": p.prio, "start": p.start});
            vec![Finding::bad("slow.cpu_hog", Layer::Local, &format!("The program \"{}\" keeps the processor busy.", p.name), v)]
        }
        None => vec![Finding::ok("slow.cpu", Layer::Local, "No program is hogging the processor.", v)],
    }
}

fn power(c: &mut Ctx) -> Vec<Finding> {
    let (plan, ac, dc) = super::power_setting(SUB_PROCESSOR, THROTTLE_MAX);
    let v = json!({"plan": plan, "max_cpu_ac": ac, "max_cpu_dc": dc});
    c.bad = v.clone();
    let capped = |k: &str| v[k].as_i64().is_some_and(|x| x < 100);
    if v["plan"] == POWER_SAVER {
        vec![Finding::bad("slow.power_saver", Layer::Local, "The computer is in the Power saver plan, which slows it down.", v)]
    } else if capped("max_cpu_ac") || capped("max_cpu_dc") {
        vec![Finding::bad("slow.cpu_capped", Layer::Local, "The power settings hold the processor below full speed.", v)]
    } else {
        vec![Finding::ok("slow.power", Layer::Local, "The power settings let the computer run at full speed.", v)]
    }
}

/// A graphics card of its own switched off in Device Manager (often on purpose, for battery life): games and 3D apps
/// run on the processor's slower built-in graphics. Last: only the cause when nothing else slows the computer.
fn graphics_card(c: &mut Ctx) -> Vec<Finding> {
    let off: Vec<_> = crate::winlogic::disabled(&super::driver::read_devices(false)).into_iter().filter(crate::winlogic::discrete_gpu).collect();
    match super::driver::switched_off(&off) {
        Some(ev) => {
            c.bad = ev.clone();
            let name = ev["name"].as_str().unwrap_or("").to_string();
            vec![Finding::bad("slow.gpu_off", Layer::Local, &format!("{name} is switched off in Device Manager."), ev)]
        }
        None => vec![Finding::ok("slow.gpu", Layer::Local, "No graphics card is switched off.", json!({}))],
    }
}

pub(crate) fn record(j: &mut Journal, fix: &str, undo: Undo) -> Result<(), FixOutcome> {
    j.record(fix, undo).map(|_| ()).map_err(|e| Failed(format!("Could not save the undo record, so nothing was changed ({e}).")))
}

/// Nothing to journal: temporary files older than a week are what Windows' own Disk Cleanup deletes; files in use are skipped.
pub(crate) fn clean_temp_files(_: &mut Ctx, _: &mut Journal) -> FixOutcome {
    let v = ps_json(
        r#"$cut = (Get-Date).AddDays(-7); $freed = 0
foreach ($dir in @("$env:SystemRoot\Temp") + @(Get-ChildItem "$env:SystemDrive\Users\*\AppData\Local\Temp" -Directory -Force -EA SilentlyContinue | % FullName)) {
  Get-ChildItem $dir -Recurse -File -Force -EA SilentlyContinue | ? { $_.LastWriteTime -lt $cut } | % {
    $n = $_.Length; try { Remove-Item -LiteralPath $_.FullName -Force -EA Stop; $freed += $n } catch {} } }
@{freed=[double]$freed}"#,
    )
    .unwrap_or_default();
    let freed = v["freed"].as_f64().unwrap_or(0.0);
    if freed < 1024.0 * 1024.0 {
        Skipped("There were no old temporary files to delete.".into())
    } else {
        Applied(format!("Deleted {} of old temporary files.", gb(freed)))
    }
}

/// Asks first: deleted files in the Recycle Bin are the user's data and emptying it can't be undone.
fn empty_recycle_bin(c: &mut Ctx, _: &mut Journal) -> FixOutcome {
    let bin = c.bad["recycle_bin"].as_f64().unwrap_or(0.0);
    if bin < 1024.0 * 1024.0 * 1024.0 {
        return Skipped("The Recycle Bin is (nearly) empty.".into());
    }
    let Some(sid) = c.bad["sid"].as_str().filter(|s| valid_sid(s)).map(String::from) else {
        return Skipped("Nobody is signed in to Windows, so there is no Recycle Bin to empty.".into());
    };
    if !for_requester(&sid, crate::run_user().as_deref()) {
        return Skipped("Only the person signed in at this computer can empty their Recycle Bin.".into());
    }
    const KIND: &str = "confirm_empty_recycle_bin";
    let prompt = format!("The Recycle Bin holds {} of deleted files. Empty it to make room? Those files will be gone for good.", gb(bin));
    if no(c, KIND) {
        let _ = crate::take_question(KIND);
        return Skipped("You chose to keep the Recycle Bin as it is.".into());
    }
    if !crate::approved(c.answers.get(KIND), KIND, &format!("{sid} {prompt}")) {
        crate::ask(KIND, &format!("{sid} {prompt}"));
        return NeedsUser(NeedsUser { router: None, kind: KIND.into(), options: vec![], ssid: None, query: None, prompt });
    }
    empty_bin(&sid, bin)
}

/// Empties `sid`'s Recycle Bin (`bin` bytes): only the console user's own bin, the other users' deleted files are
/// theirs to decide about. The caller has the user's yes.
pub(crate) fn empty_bin(sid: &str, bin: f64) -> FixOutcome {
    match ps(&format!(r#"Get-ChildItem -LiteralPath "$env:SystemDrive\`$Recycle.Bin\{sid}" -Force | ? Name -ne 'desktop.ini' | Remove-Item -Recurse -Force"#)) {
        Ok(_) => Applied(format!("Emptied the Recycle Bin and freed {}.", gb(bin))),
        Err(e) => Failed(format!("Emptying the Recycle Bin failed: {e}")),
    }
}

/// PowerShell that runs `body` with `$p` bound to the process, only if it is still the same one (pid + start time).
fn on_process(c: &Ctx, body: &str) -> Option<String> {
    let (pid, start) = (c.bad["pid"].as_u64()?, c.bad["start"].as_i64()?);
    Some(format!("$p = Get-Process -Id {pid} -EA SilentlyContinue; if ($p -and $p.StartTime.ToFileTimeUtc() -eq {start}) {{ {body} }}"))
}

fn lower_priority(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let name = c.bad["name"].as_str().unwrap_or("").to_string();
    let (Some(undo), Some(apply)) = (on_process(c, &format!("$p.PriorityClass = {}", c.bad["prio"].as_u64().unwrap_or(32))), on_process(c, "$p.PriorityClass = 'Idle'"))
    else {
        return Skipped("No program to slow down.".into());
    };
    if let Err(e) = record(j, "lower_priority", Undo::Ps { script: undo }) {
        return e;
    }
    match ps(&apply) {
        Ok(_) => Applied(format!("\"{name}\" was using all the processor; it now runs in the background so the rest of the computer is fast again. If you don't need it, close it.")),
        Err(e) => Failed(format!("Changing the priority of {name} failed: {e}")),
    }
}

fn close_app(c: &mut Ctx, _: &mut Journal) -> FixOutcome {
    let Some(name) = c.bad["name"].as_str().map(String::from) else {
        return Skipped("No single program is using most of the memory.".into());
    };
    if !c.bad["sid"].as_str().is_some_and(|sid| for_requester(sid, crate::run_user().as_deref())) {
        return Skipped(format!("\"{name}\" belongs to the person signed in at this computer; only they can choose to close it."));
    }
    const KIND: &str = "confirm_close_app";
    let prompt = format!("\"{name}\" is using most of the computer's memory. Close it? Anything not saved in it will be lost.");
    // A yes only ever closes the very process it was asked about (pid + start time), not a later one with the same name.
    let question = format!("{prompt} [{} {}]", c.bad["pid"], c.bad["start"]);
    if no(c, KIND) {
        let _ = crate::take_question(KIND);
        return Skipped(format!("You chose to leave \"{name}\" open."));
    }
    if !crate::approved(c.answers.get(KIND), KIND, &question) {
        crate::ask(KIND, &question);
        return NeedsUser(NeedsUser { router: None, kind: KIND.into(), options: vec![], ssid: None, query: None, prompt });
    }
    // Nothing to journal: a closed program can't be reopened in the state it was; the user agreed to that.
    match on_process(c, "Stop-Process -Id $p.Id -Force").map(|s| ps(&s)) {
        Some(Ok(_)) => Applied(format!("Closed \"{name}\", which was using most of the memory.")),
        Some(Err(e)) => Failed(format!("Closing {name} failed: {e}")),
        None => Skipped("No program to close.".into()),
    }
}

fn powercfg(args: &[&str]) -> Result<(), String> {
    match super::exe("powercfg.exe", args) {
        0 => Ok(()),
        code => Err(format!("powercfg exit {code}")),
    }
}

pub(crate) fn balanced_power_plan(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let old = c.bad["plan"].as_str().unwrap_or(POWER_SAVER).to_string();
    if let Err(e) = record(j, "balanced_power_plan", Undo::Ps { script: format!("powercfg.exe /setactive {}; if ($LASTEXITCODE) {{ throw 'powercfg' }}", q(&old)) }) {
        return e;
    }
    match powercfg(&["/setactive", BALANCED]) {
        Ok(()) => Applied("Switched the power plan from Power saver to Balanced.".into()),
        Err(e) => Failed(format!("Changing the power plan failed: {e}")),
    }
}

fn throttle_script(plan: &str, ac: i64, dc: i64) -> String {
    format!(
        "powercfg.exe /setacvalueindex {plan} SUB_PROCESSOR PROCTHROTTLEMAX {ac}; powercfg.exe /setdcvalueindex {plan} SUB_PROCESSOR PROCTHROTTLEMAX {dc}; powercfg.exe /setactive {plan}; if ($LASTEXITCODE) {{ throw 'powercfg' }}"
    )
}

fn full_cpu_speed(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let Some(plan) = c.bad["plan"].as_str().filter(|p| p.len() == 36 && p.chars().all(|x| x.is_ascii_hexdigit() || x == '-')).map(String::from) else {
        return Skipped("Could not read the power plan.".into());
    };
    let (ac, dc) = (c.bad["max_cpu_ac"].as_i64().unwrap_or(100), c.bad["max_cpu_dc"].as_i64().unwrap_or(100));
    if let Err(e) = record(j, "full_cpu_speed", Undo::Ps { script: throttle_script(&plan, ac, dc) }) {
        return e;
    }
    match ps(&throttle_script(&plan, 100, 100)) {
        Ok(_) => Applied("Let the processor run at full speed again; the power settings were holding it back.".into()),
        Err(e) => Failed(format!("Changing the power settings failed: {e}")),
    }
}

/// Asks first. Lowers the processor share Defender's scans aim for (ScanAvgCPULoadFactor, default 50), and has
/// scheduled scans start only while the computer is idle and at low priority. Real-time protection is never touched.
fn defender_cpu_limit(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let prompt = "Microsoft Defender's scans keep the processor busy. Let them use less of it and run when the computer is idle? Protection stays on.";
    if no(c, DEFENDER_KIND) {
        let _ = crate::take_question(DEFENDER_KIND);
        return Skipped("You chose to keep Microsoft Defender's settings as they are.".into());
    }
    if !crate::approved(c.answers.get(DEFENDER_KIND), DEFENDER_KIND, prompt) {
        crate::ask(DEFENDER_KIND, prompt);
        return NeedsUser(NeedsUser { router: None, kind: DEFENDER_KIND.into(), options: vec![], ssid: None, query: None, prompt: prompt.into() });
    }
    let Ok(p) = ps_json("$p = Get-MpPreference; @{load=[int]$p.ScanAvgCPULoadFactor; idle=[bool]$p.ScanOnlyIfIdleEnabled; low=[bool]$p.EnableLowCpuPriority}") else {
        return Failed("Could not read Microsoft Defender's settings.".into());
    };
    let (load, idle, low) = (p["load"].as_i64().unwrap_or(50), p["idle"] == true, p["low"] == true);
    if (1..=LOAD).contains(&load) && idle && low {
        return Skipped("Microsoft Defender's scans already use little of the processor and wait until the computer is idle.".into());
    }
    let set = |load: i64, idle: bool, low: bool| format!("Set-MpPreference -ScanAvgCPULoadFactor {load} -ScanOnlyIfIdleEnabled ${idle} -EnableLowCpuPriority ${low}");
    if let Err(e) = record(j, "defender_cpu_limit", Undo::Ps { script: set(load, idle, low) }) {
        return e;
    }
    // Tamper Protection or an organization's policy may ignore the change silently: read it back.
    match ps(&format!("{}; if ((Get-MpPreference).ScanAvgCPULoadFactor -ne {LOAD}) {{ throw 'not applied' }}", set(LOAD, true, true))) {
        Ok(_) => Applied("Microsoft Defender's scans now use less of the processor and run when the computer is idle. Protection stays on.".into()),
        Err(_) => Failed("Microsoft Defender did not accept the change: its settings may be managed by an organization or locked by Tamper Protection.".into()),
    }
}

/// ScanAvgCPULoadFactor after the fix (percent; Microsoft's default is 50).
const LOAD: i64 = 30;

#[cfg(test)]
mod tests {
    use super::*;

    fn p(name: &str, prio: u32, pct: f64, mb: f64) -> Proc {
        Proc { pid: 1, name: name.into(), prio, pct, mb, start: 0, user: Some(r"PC\anna".into()) }
    }

    #[test]
    fn disk_rule() {
        assert!(disk_full(9.0 * GB, 100.0 * GB), "under 10 GB");
        assert!(disk_full(40.0 * GB, 1000.0 * GB), "under 5% of a big disk");
        assert!(!disk_full(60.0 * GB, 1000.0 * GB));
        assert!(!disk_full(12.0 * GB, 128.0 * GB));
    }

    #[test]
    fn cpu_hog_needs_half_the_machine_at_normal_priority() {
        assert_eq!(cpu_hog(&[p("game", 32, 90.0, 0.0)]).map(|x| x.name.as_str()), Some("game"));
        assert!(cpu_hog(&[p("game", 64, 90.0, 0.0)]).is_none(), "already idle priority");
        assert!(cpu_hog(&[p("game", 32, 30.0, 0.0)]).is_none(), "not enough to slow the machine");
        assert!(cpu_hog(&[p("explorer", 32, 90.0, 0.0)]).is_none(), "shell is never touched");
    }

    #[test]
    fn memory_hog_is_the_biggest_holding_a_fifth() {
        let top = [p("a", 32, 0.0, 1000.0), p("b", 32, 0.0, 5000.0), p("dwm", 32, 0.0, 9000.0)];
        assert_eq!(memory_hog(&top, 16000.0, r"PC\anna").map(|x| x.name.as_str()), Some("b"));
        assert_eq!(memory_hog(&top, 16000.0, r"pc\ANNA").map(|x| x.name.as_str()), Some("b"), "Windows names ignore case");
        assert!(memory_hog(&top, 32000.0, r"PC\anna").is_none(), "5 GB of 32 GB is not one culprit");
    }

    #[test]
    fn only_the_console_users_programs_can_be_closed() {
        let mut other = p("game", 32, 0.0, 9000.0);
        other.user = Some(r"PC\bob".into());
        let top = [p("a", 32, 0.0, 4000.0), other, Proc { user: None, ..p("unknown", 32, 0.0, 9500.0) }];
        assert_eq!(memory_hog(&top, 16000.0, r"PC\anna").map(|x| x.name.as_str()), Some("a"), "bob's bigger program is not anna's to close");
        assert!(memory_hog(&top, 16000.0, "").is_none(), "nobody signed in: nothing to close");
    }

    #[test]
    fn data_loss_fixes_act_only_for_the_console_user() {
        let anna = "S-1-5-21-1-2-3-1001";
        assert!(for_requester(anna, Some(anna)));
        assert!(for_requester(anna, None), "local admin CLI");
        assert!(!for_requester(anna, Some("S-1-5-21-1-2-3-1002")), "another user's yes doesn't empty anna's bin");
        assert!(valid_sid(anna));
        for bad in ["", "S-1-", r"S-1-5\..\..\x", "S-1-5-21 x", "s-1-5-21"] {
            assert!(!valid_sid(bad), "{bad}");
        }
    }
}
