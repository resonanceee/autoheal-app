//! Category "bluetooth": the computer's own Bluetooth (adapter, Bluetooth Support Service, radio switch). The radio
//! state and switch come from Windows.Devices.Radios (documented; works as LocalSystem, verified on the lab laptop).
//! The adapter is the Bluetooth-class device on its own bus (USB/PCI/...); `BTH*\` devices are its children (profiles,
//! paired devices) and are never touched. Problems with one paired device (pairing, no sound) are left to the user's
//! steps or the AI agent.

use super::categories::{Part, ps_list};
use super::probes::airplane_on;
use super::{Ctx, exe, ps, ps_json, q};
use crate::engine::{Fix, FixOutcome, Probe};
use crate::journal::{Journal, Undo};
use crate::{Finding, Layer};
use FixOutcome::*;
use serde_json::{Value, json};

pub const RULES: &str = include_str!("../../../../rules/bluetooth.toml");

pub const PROBES: &[Probe<Ctx>] = &[
    Probe { name: "bluetooth_adapter", description: "Checking the Bluetooth hardware is found and switched on", run: adapter },
    Probe { name: "bluetooth_service", description: "Checking the Bluetooth service", run: service },
    Probe { name: "bluetooth_radio", description: "Checking Bluetooth is switched on", run: radio },
];

/// Quick check: every probe, batched.
pub fn quick_parts() -> Vec<Part> {
    let state = format!("{RADIO}@{{state=$(if ($bt) {{ \"$($bt.State)\" }})}}");
    vec![("adapters", ADAPTERS.into(), true), ("service", SERVICE.into(), false), ("radio", state, false), ("airplane", super::probes::AIRPLANE.into(), false)]
}

pub fn quick_of(c: &mut Ctx, v: &Value) -> Vec<Finding> {
    let mut f = adapter_of(c, crate::winlogic::ps_items(&v["adapters"]));
    f.extend(service_of(c, v["service"].clone()));
    f.extend(radio_of(c, v["radio"]["state"].clone(), v["airplane"]["v"] == 1));
    f
}

pub const FIXES: &[Fix<Ctx>] = &[
    Fix { name: "scan_for_bluetooth", description: "Ask Windows to look for the Bluetooth hardware again", run: scan },
    Fix { name: "enable_bluetooth_adapter", description: "Switch the Bluetooth adapter back on in Device Manager", run: enable },
    Fix { name: "enable_bluetooth_driver", description: "Re-enable the Bluetooth driver service and restart the adapter", run: enable_driver },
    Fix { name: "restart_bluetooth_adapter", description: "Restart the Bluetooth adapter", run: restart },
    Fix { name: "start_bluetooth_service", description: "Start the Bluetooth Support Service", run: start_service },
    Fix { name: "bluetooth_on", description: "Switch Bluetooth on (the Bluetooth switch in Settings; airplane mode is left as it is)", run: turn_on },
];

/// Adapters (also with a problem code) and their driver service; `BTH*\` and `SWD\` devices are not adapters.
const ADAPTERS: &str = r#"Get-PnpDevice -Class Bluetooth -EA SilentlyContinue | ? { $_.Present -and $_.InstanceId -notmatch '^(BTH|SWD\\)' } | % {
  $s = $_.Service
  @{id=$_.InstanceId; name=$_.FriendlyName; problem=[int]$_.Problem; service=$s; start=$(if ($s) { (Get-ItemProperty "HKLM:\SYSTEM\CurrentControlSet\Services\$s" -EA SilentlyContinue).Start })} }"#;

#[derive(Debug, PartialEq)]
enum Adapter {
    Missing,
    /// Switched off in Device Manager (CM_PROB_DISABLED, 22).
    Disabled,
    /// Any other problem code, e.g. 32: its driver service is disabled.
    Problem,
    Ok,
}

fn classify(adapters: &[Value]) -> Adapter {
    let code = |a: &Value| a["problem"].as_i64().unwrap_or(0);
    if adapters.is_empty() {
        Adapter::Missing
    } else if adapters.iter().any(|a| code(a) == 0) {
        Adapter::Ok // one working adapter is enough (e.g. a USB dongle beside a broken built-in one)
    } else if adapters.iter().any(|a| code(a) == 22) {
        Adapter::Disabled
    } else {
        Adapter::Problem
    }
}

fn adapter(c: &mut Ctx) -> Vec<Finding> {
    adapter_of(c, ps_list(ADAPTERS))
}

fn adapter_of(c: &mut Ctx, l: Vec<Value>) -> Vec<Finding> {
    let v = json!(l);
    c.bad = v.clone();
    let k = Layer::Local;
    vec![match classify(&l) {
        Adapter::Missing => Finding::bad("bluetooth.no_adapter", k, "Windows can't find any Bluetooth hardware.", v),
        Adapter::Disabled => Finding::bad("bluetooth.adapter_disabled", k, "The Bluetooth adapter is switched off in Device Manager.", v),
        Adapter::Problem => Finding::bad("bluetooth.driver_problem", k, "The Bluetooth adapter's driver is not working.", v),
        Adapter::Ok => Finding::ok("bluetooth.adapter", k, "The Bluetooth hardware is found and switched on.", v),
    }]
}

const SERVICE: &str = "Get-Service bthserv | % { @{status=$_.Status.ToString(); start=$_.StartType.ToString()} }";

fn service(c: &mut Ctx) -> Vec<Finding> {
    service_of(c, ps_json(SERVICE).unwrap_or_default())
}

fn service_of(c: &mut Ctx, mut v: Value) -> Vec<Finding> {
    // Set to Disabled: someone switched Bluetooth off on purpose (issue #53), never a background flag.
    // Only an object takes the marker: PowerShell can hand back null or [] (IndexMut on an array panics).
    let by_choice = v["start"] == "Disabled";
    if let Some(o) = v.as_object_mut() {
        o.insert("by_choice".into(), json!(by_choice));
    }
    c.bad = v.clone();
    if v["status"] == "Running" {
        vec![Finding::ok("bluetooth.service", Layer::Local, "The Bluetooth service is running.", v)]
    } else {
        vec![Finding::bad("bluetooth.service_stopped", Layer::Local, "The Bluetooth service is not running.", v)]
    }
}

/// Windows.Devices.Radios from PowerShell 5.1: `$bt` = the Bluetooth radio (or $null), `Await` = blocking WinRT await.
const RADIO: &str = r#"Add-Type -AssemblyName System.Runtime.WindowsRuntime
$at = [System.WindowsRuntimeSystemExtensions].GetMethods() | ? { $_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 -and $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1' } | select -First 1
function Await($op, [type]$t) { $k = $at.MakeGenericMethod($t).Invoke($null, @($op)); $k.Wait(-1) | Out-Null; $k.Result }
[void][Windows.Devices.Radios.Radio, Windows.System.Devices, ContentType = WindowsRuntime]
$bt = (Await ([Windows.Devices.Radios.Radio]::GetRadiosAsync()) ([Collections.Generic.IReadOnlyList[Windows.Devices.Radios.Radio]])) | ? { "$($_.Kind)" -eq 'Bluetooth' } | select -First 1
"#;

/// Radio state: "On", "Off", "Disabled" (hardware switch), "Unknown", or null when Windows lists no Bluetooth radio.
fn radio_state() -> Value {
    ps_json(&format!("{RADIO}@{{state=$(if ($bt) {{ \"$($bt.State)\" }})}}")).map(|v| v["state"].clone()).unwrap_or_default()
}

/// Script that switches the Bluetooth radio on or off; fails unless Windows allows it.
fn set_radio(on: bool) -> String {
    let s = if on { "On" } else { "Off" };
    format!(
        "{RADIO}if (-not $bt) {{ throw 'no Bluetooth radio' }}\n$r = Await ($bt.SetStateAsync([Windows.Devices.Radios.RadioState]::{s})) ([Windows.Devices.Radios.RadioAccessStatus])\nif (\"$r\" -ne 'Allowed') {{ throw \"radio access $r\" }}"
    )
}

fn radio(c: &mut Ctx) -> Vec<Finding> {
    radio_of(c, radio_state(), airplane_on())
}

fn radio_of(c: &mut Ctx, state: Value, airplane: bool) -> Vec<Finding> {
    let v = json!({"state": state, "airplane": airplane});
    c.bad = v.clone();
    let l = Layer::Local;
    vec![match state.as_str() {
        Some("Off") if airplane => Finding::bad("bluetooth.airplane_mode", l, "Airplane mode is on, and it switched Bluetooth off.", v),
        Some("Off") => Finding::bad("bluetooth.off", l, "Bluetooth is switched off.", v),
        Some("Disabled") => Finding::bad("bluetooth.radio_hw_off", l, "Bluetooth is switched off with a key or switch on the computer.", v),
        _ => Finding::ok("bluetooth.on", l, "Bluetooth is switched on.", v),
    }]
}

/// Journal first; a journal we can't write means we don't touch the machine.
fn record(j: &mut Journal, fix: &str, undo: Undo) -> Result<(), FixOutcome> {
    j.record(fix, undo).map(|_| ()).map_err(|e| Failed(format!("Could not save the undo record, so nothing was changed ({e}).")))
}

/// Adapters the adapter probe saw with a problem code matching `f`.
fn flagged<'a>(c: &'a Ctx, f: impl Fn(i64) -> bool + 'a) -> impl Iterator<Item = &'a Value> + 'a {
    c.bad.as_array().into_iter().flatten().filter(move |a| f(a["problem"].as_i64().unwrap_or(0)))
}

fn wait(secs: u64) {
    std::thread::sleep(std::time::Duration::from_secs(secs));
}

fn scan(_: &mut Ctx, _: &mut Journal) -> FixOutcome {
    // Nothing to undo: a rescan only adds back hardware that is really there.
    match exe("pnputil.exe", &["/scan-devices"]) {
        0 => {
            wait(8);
            Applied("Asked Windows to look for the Bluetooth hardware again.".into())
        }
        code => Failed(format!("Hardware scan failed (code {code}).")),
    }
}

fn enable(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let ids: Vec<String> = flagged(c, |p| p == 22).filter_map(|a| a["id"].as_str().map(q)).collect();
    if ids.is_empty() {
        return Skipped("No switched-off Bluetooth adapter.".into());
    }
    let list = ids.join(",");
    if let Err(e) = record(j, "enable_bluetooth_adapter", Undo::Ps { script: format!("Disable-PnpDevice -InstanceId {list} -Confirm:$false") }) {
        return e;
    }
    match ps(&format!("Enable-PnpDevice -InstanceId {list} -Confirm:$false; Start-Sleep 5")) {
        Ok(_) => Applied("Switched the Bluetooth adapter back on.".into()),
        Err(e) => Failed(format!("Switching the Bluetooth adapter on failed: {e}")),
    }
}

fn restart_flagged(c: &Ctx) -> FixOutcome {
    let ids: Vec<String> = flagged(c, |p| p != 0).filter_map(|a| a["id"].as_str().map(String::from)).collect();
    if ids.is_empty() {
        return Skipped("No Bluetooth adapter with a problem.".into());
    }
    for id in &ids {
        match exe("pnputil.exe", &["/restart-device", id]) {
            0 => {}
            3010 => return NeedsReboot("Bluetooth will work again after a restart.".into()),
            code => return Failed(format!("Restarting the Bluetooth adapter failed (code {code}).")),
        }
    }
    wait(5);
    Applied("Restarted the Bluetooth adapter.".into())
}

fn enable_driver(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    // 4 = SERVICE_DISABLED
    let Some(svc) = flagged(c, |p| p != 0).filter(|a| a["start"] == 4).find_map(|a| a["service"].as_str()).map(String::from) else {
        return Skipped("The Bluetooth driver service is not disabled.".into());
    };
    let key = format!(r"HKLM:\SYSTEM\CurrentControlSet\Services\{svc}");
    if let Err(e) = record(j, "enable_bluetooth_driver", Undo::Ps { script: format!("Set-ItemProperty {} -Name Start -Value 4", q(&key)) }) {
        return e;
    }
    // 3 = SERVICE_DEMAND_START, the normal value for a PnP device driver.
    if let Err(e) = ps(&format!("Set-ItemProperty {} -Name Start -Value 3", q(&key))) {
        return Failed(format!("Re-enabling the Bluetooth driver failed: {e}"));
    }
    match restart_flagged(c) {
        Applied(_) => Applied("Turned the Bluetooth driver back on.".into()),
        Failed(_) => NeedsReboot("Turned the Bluetooth driver back on; it starts after a restart.".into()),
        other => other,
    }
}

fn restart(c: &mut Ctx, _: &mut Journal) -> FixOutcome {
    restart_flagged(c)
}

fn start_service(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let start = c.bad["start"].as_str().unwrap_or("Manual").to_string();
    let stop = if c.bad["status"] == "Running" { "" } else { "; Stop-Service bthserv -Force" };
    if let Err(e) = record(j, "start_bluetooth_service", Undo::Ps { script: format!("Set-Service bthserv -StartupType {}{stop}", q(&start)) }) {
        return e;
    }
    // Manual (trigger start) is the Windows default; only a disabled service is changed.
    match ps("if ((Get-Service bthserv).StartType -eq 'Disabled') { Set-Service bthserv -StartupType Manual }\nStart-Service bthserv; Start-Sleep 3") {
        Ok(_) => Applied("Started the Bluetooth service.".into()),
        Err(e) => Failed(format!("Starting the Bluetooth service failed: {e}")),
    }
}

/// Also the agent's `bluetooth_on` tool: switches only the Bluetooth radio, so airplane mode (and WiFi) stay as they are.
fn turn_on(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    match c.bad["state"].as_str() {
        Some("Off") => {}
        Some("On") => return Skipped("Bluetooth is already switched on.".into()),
        Some("Disabled") => return Skipped("Bluetooth is switched off with a key or switch on the computer, which Windows can't change.".into()),
        _ => return Skipped("Windows shows no Bluetooth switch: check the Bluetooth hardware and service first.".into()),
    }
    if let Err(e) = record(j, "bluetooth_on", Undo::Ps { script: set_radio(false) }) {
        return e;
    }
    if let Err(e) = ps(&set_radio(true)) {
        return Failed(format!("Switching Bluetooth on failed: {e}"));
    }
    for _ in 0..10 {
        if radio_state() == "On" {
            return Applied("Switched Bluetooth back on.".into());
        }
        wait(1);
    }
    Failed("Tried to switch Bluetooth on, but Windows still has it off.".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_adapters() {
        let a = |p: i64| json!({"id": "USB\\VID_8087", "problem": p});
        assert_eq!(classify(&[]), Adapter::Missing);
        assert_eq!(classify(&[a(0)]), Adapter::Ok);
        assert_eq!(classify(&[a(22)]), Adapter::Disabled);
        assert_eq!(classify(&[a(32)]), Adapter::Problem);
        assert_eq!(classify(&[a(22), a(0)]), Adapter::Ok, "a working dongle is enough");
    }

    #[test]
    fn quick_judges_read_the_batched_values() {
        let mut c = Ctx::new(None, Default::default());
        assert_eq!(radio_of(&mut c, json!("Off"), false)[0].id, "bluetooth.off");
        assert_eq!(radio_of(&mut c, json!("Off"), true)[0].id, "bluetooth.airplane_mode");
        assert!(radio_of(&mut c, Value::Null, false)[0].ok, "no radio listed: the adapter probe speaks");
        assert_eq!(service_of(&mut c, json!({"status": "Stopped", "start": "Disabled"}))[0].id, "bluetooth.service_stopped");
        // Issue #53: set to Disabled is a choice (never a background flag); stopped while Manual is a real fault.
        let rules = crate::engine::Rules::parse(RULES).unwrap();
        let shown = |v: Value, c: &mut Ctx| crate::engine::flags("bluetooth", &rules, &service_of(c, v)).iter().any(|f| crate::quick::background(f, crate::win::categories::NOT_FLAGGED, &[]) && crate::quick::deviates(&f.category, &f.root_cause, f.maybe_deliberate, f.policy, None));
        assert!(!shown(json!({"status": "Stopped", "start": "Disabled"}), &mut c));
        assert!(shown(json!({"status": "Stopped", "start": "Manual"}), &mut c));
        assert!(service_of(&mut c, json!({"status": "Running", "start": "Manual"}))[0].ok);
    }

    /// The batch output in every shape PowerShell 5.1 gives it: nothing as null, {} or [], one adapter unrolled, and
    /// `$(if ($bt) ...)` with no radio as {}.
    #[test]
    fn quick_takes_every_powershell_shape() {
        let mut c = Ctx::new(None, Default::default());
        let a = |p: i64| json!({"id": "USB\\VID_8087", "problem": p});
        let ids = |f: Vec<crate::Finding>| f.iter().map(|x| x.id.clone()).collect::<Vec<_>>();
        for nothing in [json!({}), Value::Null, json!([])] {
            let v = crate::winlogic::ps_clean(json!({"adapters": nothing, "service": nothing, "radio": {"state": nothing}, "airplane": {"v": nothing}}));
            assert_eq!(ids(quick_of(&mut c, &v)), ["bluetooth.no_adapter", "bluetooth.service_stopped", "bluetooth.on"]);
        }
        let run = json!({"status": "Running", "start": "Manual"});
        assert_eq!(ids(quick_of(&mut c, &json!({"adapters": a(22), "service": run, "radio": {"state": "Off"}, "airplane": {"v": 1}}))), ["bluetooth.adapter_disabled", "bluetooth.service", "bluetooth.airplane_mode"]);
        assert_eq!(ids(quick_of(&mut c, &json!({"adapters": [a(22), a(0)], "service": run, "radio": {"state": "On"}, "airplane": {"v": 0}}))), ["bluetooth.adapter", "bluetooth.service", "bluetooth.on"]);
    }

    #[test]
    fn radio_script_sets_the_state() {
        assert!(set_radio(true).contains("RadioState]::On") && set_radio(false).contains("RadioState]::Off"));
    }
}
