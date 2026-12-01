//! Category "battery": the laptop's battery as Windows sees it. Sources (all documented, none localized):
//! GetSystemPowerStatus (AC, charging, percent, battery saver), Win32_PnPEntity for the battery-class devices and their
//! problem codes, Win32_ComputerSystem.PCSystemType (2 = mobile), the battery report (`powercfg /batteryreport /xml`,
//! written to the admin-only data dir and parsed as XML: design and full-charge capacity, chemistry, cycle count) and
//! the active plan's Energy Saver threshold (ESBATTTHRESHOLD). Judgements live in `winlogic` (unit-tested anywhere).
//! Fixes only ever touch the ACPI control-method battery (`ACPI\PNP0C0A\…`, driver cmbatt). A battery the laptop
//! can't read, worn out or not charging after a driver restart is hardware: the result says so plainly.
//! Charge limits (battery-care modes) are vendor-specific with no documented interface: reported, never changed.

use super::categories::{Part, ps_list};
use super::{Ctx, exe, ps, ps_json, q};
use crate::winlogic::ps_items;
use crate::engine::{Fix, FixOutcome, Probe};
use crate::journal::{Journal, Undo};
use crate::winlogic::{self, BatDev, BatteryDevice, BatteryHealth, BatteryInfo, Charging, Power};
use crate::{Finding, Layer};
use FixOutcome::*;
use serde_json::{Value, json};

pub const RULES: &str = include_str!("../../../../rules/battery.toml");

pub const PROBES: &[Probe<Ctx>] = &[
    Probe { name: "battery_device", description: "Checking the battery is found and its driver works", run: device },
    Probe { name: "battery_health", description: "Reading the battery's health report", run: health },
    Probe { name: "battery_charging", description: "Checking the battery charges", run: charging },
    Probe { name: "battery_saver", description: "Checking the battery saver setting", run: saver },
];

pub const FIXES: &[Fix<Ctx>] = &[
    Fix { name: "scan_for_battery", description: "Ask Windows to look for the battery again", run: scan },
    Fix { name: "enable_battery_device", description: "Switch the battery back on in Device Manager", run: enable },
    Fix { name: "reset_battery_driver", description: "Restart the battery's driver (remove the battery device and let Windows find it again)", run: reset },
    Fix { name: "battery_saver_default", description: "Let battery saver switch on only when the battery is low (20%)", run: saver_default },
];

/// Battery-class devices (the battery, the AC adapter, vendor or UPS batteries), present ones only.
const DEVICES: &str = r#"Get-CimInstance Win32_PnPEntity -Filter "PNPClass='Battery'" | % { @{id=$_.PNPDeviceID; name=$_.Name; problem=[int]$_.ConfigManagerErrorCode} }"#;
const MOBILE: &str = "@{v=[int](Get-CimInstance Win32_ComputerSystem).PCSystemType}";
const ENERGY_SAVER: &str = "de830923-a562-41af-a086-e3a2c6bad2da"; // SUB_ENERGYSAVER
const THRESHOLD: &str = "e69653ca-cf7f-4f05-aa73-cb833fa90ad4"; // ESBATTTHRESHOLD
/// Windows' own default for "turn battery saver on at".
const DEFAULT_THRESHOLD: i64 = 20;

/// Active plan and its on-battery Energy Saver threshold (percent; null when the plan doesn't set it).
fn threshold() -> Value {
    let (plan, _, dc) = super::power_setting(ENERGY_SAVER, THRESHOLD);
    json!({"plan": plan, "threshold": dc})
}

/// Quick check: device and power status in one PowerShell batch, plus GetSystemPowerStatus and the saver threshold
/// in-process; the battery report (powercfg takes seconds) is left out, so a worn battery isn't flagged in the background.
pub fn quick_parts() -> Vec<Part> {
    vec![("devices", DEVICES.into(), true), ("mobile", MOBILE.into(), false)]
}

pub fn quick_of(c: &mut Ctx, v: &Value) -> Vec<Finding> {
    let p = power();
    let mut f = device_of(c, ps_items(&v["devices"]), v["mobile"]["v"] == 2, p);
    if f.iter().all(|x| x.ok) {
        f.extend(health_of(c, p, None));
        f.extend(charging_of(c, p));
        f.extend(saver_of(c, p, threshold()));
    }
    f
}

/// GetSystemPowerStatus, in-process (instant). Unknown everywhere when the call fails.
pub fn power() -> Power {
    use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    let mut s = SYSTEM_POWER_STATUS::default();
    if unsafe { GetSystemPowerStatus(&mut s) }.is_err() {
        return Power { ac: 255, flag: 255, percent: 255, saver: 0 };
    }
    Power { ac: s.ACLineStatus, flag: s.BatteryFlag, percent: s.BatteryLifePercent, saver: s.SystemStatusFlag }
}

fn devices() -> Vec<Value> {
    ps_list(DEVICES)
}

fn device(c: &mut Ctx) -> Vec<Finding> {
    let mobile = ps_json(MOBILE).map(|v| v["v"] == 2).unwrap_or(true);
    device_of(c, devices(), mobile, power())
}

fn device_of(c: &mut Ctx, devs: Vec<Value>, mobile: bool, p: Power) -> Vec<Finding> {
    let parsed: Vec<BatDev> = devs.iter().filter_map(|d| serde_json::from_value(d.clone()).ok()).collect();
    let v = json!({"devices": devs, "mobile": mobile, "power": p});
    c.bad = v.clone();
    let l = Layer::Local;
    vec![match winlogic::battery_device(&parsed, mobile, p) {
        BatteryDevice::None => Finding::bad("battery.none", l, "This computer has no battery.", v),
        BatteryDevice::NotFound => Finding::bad("battery.not_found", l, "Windows can't find the laptop's battery.", v),
        BatteryDevice::Disabled => Finding::bad("battery.device_disabled", l, "The battery is switched off in Device Manager.", v),
        BatteryDevice::Problem => Finding::bad("battery.driver_problem", l, "The battery's driver is not working.", v),
        BatteryDevice::Ok => Finding::ok("battery.device", l, "Windows finds the battery and its driver works.", v),
    }]
}

/// Writes the battery report into the data dir, reads it and deletes it. None when powercfg or the file fails.
pub fn report() -> Option<Vec<BatteryInfo>> {
    let path = crate::data_dir().join("battery-report.xml");
    let _ = std::fs::remove_file(&path);
    let code = exe("powercfg.exe", &["/batteryreport", "/output", &path.to_string_lossy(), "/xml", "/duration", "1"]);
    let bytes = std::fs::read(&path).ok();
    let _ = std::fs::remove_file(&path);
    let text = winlogic::report_text(&bytes?);
    (code == 0 && text.contains("<BatteryReport")).then(|| winlogic::battery_report(&text))
}

fn health(c: &mut Ctx) -> Vec<Finding> {
    let r = report();
    health_of(c, power(), r.as_deref())
}

fn health_of(c: &mut Ctx, p: Power, report: Option<&[BatteryInfo]>) -> Vec<Finding> {
    let batteries: Vec<Value> = report.into_iter().flatten().map(|b| json!({"battery": b, "health_pct": b.health_pct(), "implausible": winlogic::implausible(b)})).collect();
    let mut v = json!({"power": p, "report": report.is_some(), "batteries": batteries});
    let l = Layer::Local;
    let f = match winlogic::battery_health(p, report) {
        BatteryHealth::Unreadable(why) => {
            v["why"] = json!(why);
            Finding::bad("battery.unreadable", l, "Windows can't read the battery properly: the values it reports can't be right.", v.clone())
        }
        BatteryHealth::Worn(h) => Finding::bad("battery.worn", l, &format!("The battery holds only {h}% of the charge it held when new."), v.clone()),
        BatteryHealth::Ok if report.is_none() => Finding::ok("battery.health", l, "The battery's charge level reads normally (its health report wasn't read).", v.clone()),
        BatteryHealth::Ok => Finding::ok("battery.health", l, "The battery reports sensible values and holds most of its original charge.", v.clone()),
    };
    c.bad = v;
    vec![f]
}

fn charging(c: &mut Ctx) -> Vec<Finding> {
    charging_of(c, power())
}

fn charging_of(c: &mut Ctx, p: Power) -> Vec<Finding> {
    let v = json!({"power": p});
    c.bad = v.clone();
    let l = Layer::Local;
    vec![match winlogic::charging(p) {
        Charging::NotCharging => Finding::bad("battery.not_charging", l, &format!("The laptop is plugged in, but the battery is not charging (at {}%).", p.percent), v),
        Charging::MaybeLimit => Finding::ok(
            "battery.charge_limit",
            l,
            &format!("Plugged in and not charging at {}%: probably a battery-care setting of the laptop maker that stops charging early (left as it is).", p.percent),
            v,
        ),
        Charging::Ok => Finding::ok("battery.charging", l, "The battery charges normally.", v),
    }]
}

fn saver(c: &mut Ctx) -> Vec<Finding> {
    saver_of(c, power(), threshold())
}

fn saver_of(c: &mut Ctx, p: Power, plan: Value) -> Vec<Finding> {
    let v = json!({"saver_on": p.saver == 1, "plan": plan["plan"], "threshold": plan["threshold"]});
    c.bad = v.clone();
    if winlogic::saver_always(p, plan["threshold"].as_i64()) {
        vec![Finding::bad("battery.saver_always", Layer::Local, "Battery saver is set to be on all the time while the laptop runs on battery.", v)]
    } else {
        vec![Finding::ok("battery.saver", Layer::Local, "Battery saver switches on only when the battery runs low.", v)]
    }
}

/// Journal first; a journal we can't write means we don't touch the machine.
fn record(j: &mut Journal, fix: &str, undo: Undo) -> Result<(), FixOutcome> {
    j.record(fix, undo).map(|_| ()).map_err(|e| Failed(format!("Could not save the undo record, so nothing was changed ({e}).")))
}

fn wait(secs: u64) {
    std::thread::sleep(std::time::Duration::from_secs(secs));
}

/// The control-method batteries present now (fresh read: the probe that chose the fix may not have been the device one).
fn cm_batteries() -> Vec<BatDev> {
    devices().into_iter().filter_map(|d| serde_json::from_value::<BatDev>(d).ok()).filter(|d| winlogic::is_cm_battery(&d.id)).collect()
}

fn scan(_: &mut Ctx, _: &mut Journal) -> FixOutcome {
    // Nothing to undo: a rescan only adds back hardware that is really there.
    match exe("pnputil.exe", &["/scan-devices"]) {
        0 => {
            wait(8);
            Applied("Asked Windows to look for the battery again.".into())
        }
        code => Failed(format!("Hardware scan failed (code {code}).")),
    }
}

fn enable(_: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let ids: Vec<String> = cm_batteries().into_iter().filter(|d| d.problem == 22).map(|d| q(&d.id)).collect();
    if ids.is_empty() {
        return Skipped("No switched-off battery.".into());
    }
    let list = ids.join(",");
    if let Err(e) = record(j, "enable_battery_device", Undo::Ps { script: format!("Disable-PnpDevice -InstanceId {list} -Confirm:$false") }) {
        return e;
    }
    match ps(&format!("Enable-PnpDevice -InstanceId {list} -Confirm:$false; Start-Sleep 5")) {
        Ok(_) => Applied("Switched the battery back on in Windows.".into()),
        Err(e) => Failed(format!("Switching the battery on failed: {e}")),
    }
}

/// The classic repair for "battery not detected / stuck percentage / plugged in, not charging": uninstall the
/// "Microsoft ACPI-Compliant Control Method Battery" device and scan for hardware changes, which binds its inbox driver
/// afresh. Only while plugged in, so Windows' power policy never acts on a battery that briefly vanished.
fn reset(_: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let ids: Vec<String> = cm_batteries().into_iter().filter(|d| d.problem != 22).map(|d| d.id).collect();
    if ids.is_empty() {
        return Skipped("This laptop has no standard Windows battery driver to restart.".into());
    }
    if power().ac != 1 {
        return Skipped("The battery's driver is only restarted while the charger is plugged in. Plug it in and run Autoheal again.".into());
    }
    // The undo of a removal is the rescan that brings the device back (ACPI lists it from the firmware every time).
    if let Err(e) = record(j, "reset_battery_driver", Undo::Ps { script: "pnputil.exe /scan-devices | Out-Null".into() }) {
        return e;
    }
    for id in &ids {
        match exe("pnputil.exe", &["/remove-device", id]) {
            0 => {}
            3010 => return NeedsReboot("The battery's driver restarts with the computer.".into()),
            code => {
                exe("pnputil.exe", &["/scan-devices"]);
                return Failed(format!("Restarting the battery's driver failed (code {code})."));
            }
        }
    }
    exe("pnputil.exe", &["/scan-devices"]);
    for _ in 0..10 {
        wait(2);
        let now = cm_batteries();
        if ids.iter().all(|id| now.iter().any(|d| d.id.eq_ignore_ascii_case(id))) {
            wait(3); // the battery reports its values a moment after its driver starts
            return Applied("Restarted the battery's driver: Windows removed the battery and found it again.".into());
        }
    }
    NeedsReboot("Restarted the battery's driver; Windows shows the battery again after a restart.".into())
}

fn powercfg_threshold(plan: &str, value: i64) -> String {
    format!("powercfg.exe /setdcvalueindex {plan} {ENERGY_SAVER} {THRESHOLD} {value}; powercfg.exe /setactive {plan}; if ($LASTEXITCODE) {{ throw 'powercfg' }}")
}

fn saver_default(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let Some(plan) = c.bad["plan"].as_str().filter(|p| p.len() == 36 && p.chars().all(|x| x.is_ascii_hexdigit() || x == '-')).map(String::from) else {
        return Skipped("Could not read the power plan.".into());
    };
    let Some(old) = c.bad["threshold"].as_i64() else { return Skipped("Battery saver has no threshold in this power plan.".into()) };
    if let Err(e) = record(j, "battery_saver_default", Undo::Ps { script: powercfg_threshold(&plan, old) }) {
        return e;
    }
    match ps(&powercfg_threshold(&plan, DEFAULT_THRESHOLD)) {
        Ok(_) => Applied(format!("Battery saver now switches on at {DEFAULT_THRESHOLD}% instead of always.")),
        Err(e) => Failed(format!("Changing the battery saver setting failed: {e}")),
    }
}

/// The agent's `battery_report`: every battery probe's findings (read-only) and one plain line.
pub fn summary(c: &mut Ctx) -> Value {
    let findings: Vec<Finding> = PROBES.iter().flat_map(|p| (p.run)(c)).collect();
    let bad: Vec<&str> = findings.iter().filter(|f| !f.ok).map(|f| f.summary.as_str()).collect();
    json!({"summary": if bad.is_empty() { "The battery looks fine.".to_string() } else { bad.join(" ") }, "findings": findings})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn judges_read_the_batched_values() {
        let mut c = Ctx::new(None, Default::default());
        let p = Power { ac: 1, flag: 8, percent: 60, saver: 0 };
        let dev = |problem: i64| vec![json!({"id": r"ACPI\PNP0C0A\1", "name": "Batteria con metodo di controllo conforme ACPI Microsoft", "problem": problem})];
        assert!(device_of(&mut c, dev(0), true, p)[0].ok);
        assert_eq!(device_of(&mut c, dev(22), true, p)[0].id, "battery.device_disabled");
        assert_eq!(device_of(&mut c, vec![], false, Power { flag: 128, ..p })[0].id, "battery.none");
        assert_eq!(charging_of(&mut c, Power { flag: 2, percent: 10, ..p })[0].id, "battery.not_charging");
        assert!(charging_of(&mut c, Power { flag: 0, percent: 80, ..p })[0].ok, "a charge limit is only reported");
        let bad = BatteryInfo { chemistry: String::new(), design: Some(0), full: Some(0), ..Default::default() };
        assert_eq!(health_of(&mut c, p, Some(&[bad]))[0].id, "battery.unreadable");
        assert_eq!(c.bad["why"][0], "design capacity missing or 0");
        assert_eq!(saver_of(&mut c, Power { saver: 1, ..p }, json!({"plan": "381b4222-f694-41f0-9685-ff5bb260df2e", "threshold": 100}))[0].id, "battery.saver_always");
    }

    /// The batch output in every shape PowerShell 5.1 gives it: nothing as null, {} or [], one device unrolled.
    #[test]
    fn quick_takes_every_powershell_shape() {
        let mut c = Ctx::new(None, Default::default());
        // Windows reports no battery (flag 128): the device list alone decides.
        let p = Power { ac: 1, flag: 128, percent: 255, saver: 0 };
        let cm = json!({"id": r"ACPI\PNP0C0A\1", "name": "Battery", "problem": 22});
        for nothing in [json!({}), Value::Null, json!([])] {
            assert_eq!(device_of(&mut c, ps_items(&nothing), true, p)[0].id, "battery.not_found");
        }
        assert_eq!(device_of(&mut c, ps_items(&cm), true, p)[0].id, "battery.device_disabled", "one device, unrolled");
        assert_eq!(device_of(&mut c, ps_items(&json!([cm, {"id": r"ACPI\ACPI0003\0", "name": "AC", "problem": 0}])), true, p)[0].id, "battery.device_disabled");
        assert_eq!(quick_of(&mut c, &json!({"devices": cm, "mobile": {"v": 2}}))[0].id, "battery.device_disabled");
        assert!(saver_of(&mut c, p, Value::Null)[0].ok);
    }

    #[test]
    fn threshold_is_set_on_battery() {
        assert_eq!(powercfg_threshold("p", 20), format!("powercfg.exe /setdcvalueindex p {ENERGY_SAVER} {THRESHOLD} 20; powercfg.exe /setactive p; if ($LASTEXITCODE) {{ throw 'powercfg' }}"));
    }
}
