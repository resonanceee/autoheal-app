//! The health sweep on Windows (`crate::health`): one read-only PowerShell run reads everything, `health::windows_items`
//! turns it into ranked items, and these fixes apply the ones the user said yes to. Startup apps are turned off the way
//! Task Manager does it (StartupApproved), so Task Manager shows them disabled and can turn them back on.

use super::slow::{AV, CONSOLE, balanced_power_plan, clean_temp_files, empty_bin, for_requester, record, valid_sid};
use super::{Ctx, ps, ps_json, q};
use crate::engine::{Fix, FixOutcome};
use crate::health::{self, Item, Startup, Target};
use crate::journal::{Journal, Undo};
use FixOutcome::*;
use serde_json::{Value, json};
use std::collections::HashMap;

impl Target for Ctx {
    fn bad(&mut self) -> &mut Value {
        &mut self.bad
    }
}

pub const FIXES: &[Fix<Ctx>] = &[
    Fix { name: "disable_startup_apps", description: "Turn off apps that start with Windows but are not needed at start", run: disable_startup_apps },
    Fix { name: "clean_temp_files", description: "Delete temporary files older than a week", run: clean_temp_files },
    Fix { name: "empty_recycle_bin", description: "Empty the Recycle Bin", run: empty_recycle_bin },
    Fix { name: "balanced_power_plan", description: "Switch from the Power saver plan to the Balanced plan", run: balanced_power_plan },
    Fix { name: "performance_effects", description: "Turn off transparency and window animations", run: performance_effects },
    Fix { name: "enable_device", description: "Switch the graphics card back on in Device Manager (undoable)", run: super::driver::enable_device },
];

const APPROVED: &str = r"\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved";

/// Everything the sweep looks at, read-only, for the console user (`$sid`).
fn script() -> String {
    format!(
        r#"{CONSOLE}
{AV}
$os = Get-CimInstance Win32_OperatingSystem; $cs = Get-CimInstance Win32_ComputerSystem
$d = Get-CimInstance Win32_LogicalDisk -Filter "DeviceID='$env:SystemDrive'"
$media = try {{ $n = (Get-Partition -DriveLetter $env:SystemDrive.Substring(0,1) -EA Stop).DiskNumber; "$(@(Get-PhysicalDisk -EA Stop | ? DeviceId -eq "$n")[0].MediaType)" }} catch {{ '' }}
$cut = (Get-Date).AddDays(-7); $temp = 0
foreach ($dir in @("$env:SystemRoot\Temp") + @(Get-ChildItem "$env:SystemDrive\Users\*\AppData\Local\Temp" -Directory -Force -EA SilentlyContinue | % FullName)) {{
  $temp += [double](Get-ChildItem $dir -Recurse -File -Force -EA SilentlyContinue | ? {{ $_.LastWriteTime -lt $cut }} | Measure-Object Length -Sum).Sum }}
$bin = 0; if ($sid) {{ Get-ChildItem "$env:SystemDrive\`$Recycle.Bin\$sid" -Force -Filter '$R*' -EA SilentlyContinue | % {{
  if ($_.PSIsContainer) {{ $bin += [double](Get-ChildItem $_.FullName -Recurse -File -Force -EA SilentlyContinue | Measure-Object Length -Sum).Sum }} else {{ $bin += $_.Length }} }} }}
function hk($h) {{ if ($h -eq 'HKLM') {{ 'Registry::HKEY_LOCAL_MACHINE\SOFTWARE' }} else {{ "Registry::HKEY_USERS\$sid\Software" }} }}
function hex($h, $k, $n) {{ $v = (Get-ItemProperty -LiteralPath "$(hk $h){APPROVED}\$k" -Name $n -EA SilentlyContinue).$n; if ($v -is [byte[]]) {{ ($v | % {{ $_.ToString('x2') }}) -join '' }} }}
$skip = 'PSPath','PSParentPath','PSChildName','PSDrive','PSProvider'
$st = @(); $runs = @(@('HKLM','Microsoft\Windows\CurrentVersion\Run', 'Run'), @('HKLM', 'WOW6432Node\Microsoft\Windows\CurrentVersion\Run', 'Run32'))
if ($sid) {{ $runs += ,@("HKU\$sid", 'Microsoft\Windows\CurrentVersion\Run', 'Run') }}
foreach ($r in $runs) {{ $p = Get-ItemProperty -LiteralPath "$(hk $r[0])\$($r[1])" -EA SilentlyContinue
  if ($p) {{ $p.PSObject.Properties | ? {{ $skip -notcontains $_.Name }} | % {{ $st += @{{name=$_.Name; cmd="$($_.Value)"; hive=$r[0]; key=$r[2]; old=(hex $r[0] $r[2] $_.Name)}} }} }} }}
$prof = if ($sid) {{ @(Get-CimInstance Win32_UserProfile | ? SID -eq $sid)[0].LocalPath }}
$folders = @(,@('HKLM', "$env:ProgramData\Microsoft\Windows\Start Menu\Programs\StartUp"))
if ($prof) {{ $folders += ,@("HKU\$sid", "$prof\AppData\Roaming\Microsoft\Windows\Start Menu\Programs\Startup") }}
foreach ($f in $folders) {{ Get-ChildItem -LiteralPath $f[1] -File -Force -EA SilentlyContinue | ? Name -ne 'desktop.ini' | % {{
  $st += @{{name=$_.Name; cmd=$_.Name; hive=$f[0]; key='StartupFolder'; old=(hex $f[0] 'StartupFolder' $_.Name)}} }} }}
$fx = if ($sid) {{ @{{transparency=(Get-ItemProperty -LiteralPath "Registry::HKEY_USERS\$sid\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize" -EA SilentlyContinue).EnableTransparency;
  anim=(Get-ItemProperty -LiteralPath "Registry::HKEY_USERS\$sid\Control Panel\Desktop\WindowMetrics" -EA SilentlyContinue).MinAnimate}} }}
$top = @(if ($u) {{ Get-Process -IncludeUserName -EA SilentlyContinue | ? UserName -eq $u | sort PrivateMemorySize64 -Descending | select -First 3 | % {{ @{{name=$_.ProcessName; mb=[math]::Round($_.PrivateMemorySize64 / 1MB)}} }} }})
$keys = @('HKEY_LOCAL_MACHINE\SOFTWARE', 'HKEY_LOCAL_MACHINE\SOFTWARE\WOW6432Node') + @(if ($sid) {{ "HKEY_USERS\$sid\Software" }})
$apps = @($keys | % {{ (Get-ItemProperty "Registry::$_\Microsoft\Windows\CurrentVersion\Uninstall\*" -EA SilentlyContinue).DisplayName }} | ? {{ $_ }} | sort -Unique)
@{{ram_mb=[math]::Round($os.TotalVisibleMemorySize / 1KB); avail_mb=[math]::Round($os.FreePhysicalMemory / 1KB); cpus=$cs.NumberOfLogicalProcessors; free=[double]$d.FreeSpace; size=[double]$d.Size;
  media=$media; temp=[double]$temp; bin=[double]$bin; sid=$sid; startup=$st; av=$av; fx=$fx; top=$top; apps=$apps}}"#
    )
}

/// What the sweep finds on this computer (read-only).
pub fn items() -> Vec<Item> {
    let mut v = ps_json(&script()).unwrap_or_default();
    if v.is_object() {
        v["plan"] = json!(super::power_setting(super::slow::SUB_PROCESSOR, super::slow::THROTTLE_MAX).0);
        let off: Vec<_> = crate::winlogic::disabled(&super::driver::read_devices(false)).into_iter().filter(crate::winlogic::discrete_gpu).collect();
        v["gpu_off"] = super::driver::switched_off(&off).unwrap_or_default();
    }
    health::windows_items(&v)
}

/// The sweep as a rules run: read-only (`fix` false), or applying the offered fixes after the user's yes.
pub fn run(fix: bool, answers: HashMap<String, String>) -> crate::Report {
    let mut ctx = Ctx::new(None, answers);
    health::run(&mut ctx, fix, items(), FIXES, &crate::new_run_id(), health::CATEGORY)
}

/// The provider path of a StartupApproved key; None when the hive isn't HKLM or a user's SID.
fn approved_key(hive: &str, key: &str) -> Option<String> {
    let root = match hive.strip_prefix(r"HKU\") {
        Some(sid) if valid_sid(sid) => format!(r"Registry::HKEY_USERS\{sid}\Software"),
        None if hive == "HKLM" => r"Registry::HKEY_LOCAL_MACHINE\SOFTWARE".into(),
        _ => return None,
    };
    ["Run", "Run32", "StartupFolder"].contains(&key).then(|| format!("{root}{APPROVED}\\{key}"))
}

/// `[byte[]](0x02,0x00,...)` of a hex string; None if it isn't one.
fn bytes(hex: &str) -> Option<String> {
    (hex.len() % 2 == 0 && !hex.is_empty() && hex.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| format!("[byte[]]({})", (0..hex.len()).step_by(2).map(|i| format!("0x{}", &hex[i..i + 2])).collect::<Vec<_>>().join(",")))
}

/// Disabled as Task Manager does: StartupApproved value 03 00 00 00 + the time it was turned off. The undo puts the old
/// value back (or removes it), so the app starts again.
fn disable_startup_apps(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let apps: Vec<Startup> = crate::winlogic::ps_items(&c.bad["apps"]).into_iter().filter_map(|a| serde_json::from_value(a).ok()).collect();
    // Another user's apps are theirs to decide about (HKLM ones start for everyone and are the administrator's).
    let mine = |s: &Startup| s.hive.strip_prefix(r"HKU\").is_none_or(|sid| for_requester(sid, crate::run_user().as_deref()));
    let (mut apply, mut undo, mut names) = (vec![], vec![], vec![]);
    for s in apps.iter().filter(|&s| mine(s)) {
        let Some(k) = approved_key(&s.hive, &s.key) else { continue };
        let (k, n) = (q(&k), q(&s.name));
        apply.push(format!(
            "if (!(Test-Path -LiteralPath {k})) {{ New-Item -Path {k} -Force | Out-Null }}; New-ItemProperty -LiteralPath {k} -Name {n} -PropertyType Binary -Value ([byte[]](@(3,0,0,0) + [BitConverter]::GetBytes((Get-Date).ToFileTimeUtc()))) -Force | Out-Null"
        ));
        undo.push(match s.old.as_deref().and_then(bytes) {
            Some(b) => format!("New-ItemProperty -LiteralPath {k} -Name {n} -PropertyType Binary -Value ({b}) -Force | Out-Null"),
            None => format!("Remove-ItemProperty -LiteralPath {k} -Name {n} -EA SilentlyContinue"),
        });
        names.push(s.name.trim_end_matches(".lnk").to_string());
    }
    if apply.is_empty() {
        return Skipped("No app to turn off at start.".into());
    }
    if let Err(e) = record(j, "disable_startup_apps", Undo::Ps { script: undo.join("\n") }) {
        return e;
    }
    match ps(&apply.join("\n")) {
        Ok(_) => Applied(format!("Turned off at start: {}. They still open when you start them.", crate::browsers::and(&names))),
        Err(e) => Failed(format!("Turning off startup apps failed: {e}")),
    }
}

/// The user said yes to this item (it names the size and that the files are gone for good).
fn empty_recycle_bin(c: &mut Ctx, _: &mut Journal) -> FixOutcome {
    let bin = c.bad["recycle_bin"].as_f64().unwrap_or(0.0);
    match c.bad["sid"].as_str().filter(|s| valid_sid(s)).map(String::from) {
        Some(sid) if for_requester(&sid, crate::run_user().as_deref()) => empty_bin(&sid, bin),
        Some(_) => Skipped("Only the person signed in at this computer can empty their Recycle Bin.".into()),
        None => Skipped("Nobody is signed in to Windows, so there is no Recycle Bin to empty.".into()),
    }
}

/// Transparency off (Personalize EnableTransparency 0) and window animations off (WindowMetrics MinAnimate "0") for
/// the console user; the undo puts both back as they were.
fn performance_effects(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let Some(sid) = c.bad["sid"].as_str().filter(|s| valid_sid(s)).map(String::from) else { return Skipped("Nobody is signed in to Windows.".into()) };
    if !for_requester(&sid, crate::run_user().as_deref()) {
        return Skipped("Only the person signed in at this computer can change their effects.".into());
    }
    let personalize = q(&format!(r"Registry::HKEY_USERS\{sid}\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"));
    let metrics = q(&format!(r"Registry::HKEY_USERS\{sid}\Control Panel\Desktop\WindowMetrics"));
    let fx = &c.bad["fx"];
    let back_t = match fx["transparency"].as_i64() {
        Some(t) => format!("New-ItemProperty -LiteralPath {personalize} -Name EnableTransparency -PropertyType DWord -Value {t} -Force | Out-Null"),
        None => format!("Remove-ItemProperty -LiteralPath {personalize} -Name EnableTransparency -EA SilentlyContinue"),
    };
    let back_a = match fx["anim"].as_str() {
        Some(a) => format!("Set-ItemProperty -LiteralPath {metrics} -Name MinAnimate -Value {}", q(a)),
        None => format!("Remove-ItemProperty -LiteralPath {metrics} -Name MinAnimate -EA SilentlyContinue"),
    };
    if let Err(e) = record(j, "performance_effects", Undo::Ps { script: format!("{back_t}\n{back_a}") }) {
        return e;
    }
    let apply = format!(
        "if (!(Test-Path -LiteralPath {personalize})) {{ New-Item -Path {personalize} -Force | Out-Null }}; New-ItemProperty -LiteralPath {personalize} -Name EnableTransparency -PropertyType DWord -Value 0 -Force | Out-Null\nSet-ItemProperty -LiteralPath {metrics} -Name MinAnimate -Value '0'"
    );
    match ps(&apply) {
        Ok(_) => Applied("Turned off transparency and window animations; the animations stop after the next sign-in.".into()),
        Err(e) => Failed(format!("Changing the effects failed: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_startup_approved_keys_of_hklm_or_a_user() {
        assert_eq!(approved_key("HKLM", "Run32").unwrap(), r"Registry::HKEY_LOCAL_MACHINE\SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run32");
        assert!(approved_key(r"HKU\S-1-5-21-1-2-3-1001", "StartupFolder").unwrap().starts_with(r"Registry::HKEY_USERS\S-1-5-21-1-2-3-1001\Software\"));
        assert!(approved_key(r"HKU\..\x", "Run").is_none() && approved_key("HKCU", "Run").is_none() && approved_key("HKLM", "RunOnce").is_none());
        assert_eq!(bytes("02000000").as_deref(), Some("[byte[]](0x02,0x00,0x00,0x00)"));
        assert!(bytes("0g").is_none() && bytes("020").is_none() && bytes("").is_none());
    }
}
