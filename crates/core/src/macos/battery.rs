//! Category "battery": the AppleSmartBattery registry entry (`ioreg -a`, IOPM.h keys: BatteryInstalled,
//! ExternalConnected, IsCharging, FullyCharged, CurrentCapacity %, Amperage mA, CycleCount, DesignCapacity; and the
//! undocumented AppleRawMaxCapacity mAh, ChargerData.NotChargingReason, AdapterDetails.Watts, all checked on a
//! Mac16,1 with macOS 26.7), the health line of `system_profiler -json SPPowerDataType`, and `pmset -g custom` for
//! Low Power Mode. Hardware outcomes end with the user: Autoheal can't fix hardware.

use super::{Ctx, argv, read, run, run_all, slow};
use crate::engine::{Fix, FixOutcome, Probe};
use crate::journal::{Journal, Undo};
use crate::{Finding, Layer};
use FixOutcome::*;
use serde_json::{Value, json};

pub const RULES: &str = include_str!("../../../../rules/macos/battery.toml");

pub const PROBES: &[Probe<Ctx>] = &[
    Probe { name: "battery_device", description: "Checking the battery is found", run: device },
    Probe { name: "battery_health", description: "Checking the battery's health", run: health },
    Probe { name: "battery_charging", description: "Checking the battery charges", run: charging },
    Probe { name: "low_power_mode", description: "Checking the Low Power Mode setting", run: low_power },
];

pub const FIXES: &[Fix<Ctx>] = &[Fix { name: "low_power_battery_only", description: "Let Low Power Mode switch on only on battery, not when plugged in", run: low_power_battery_only }];

/// Read-only quick check: one `ioreg` read and `pmset -g custom` (no health line: a worn battery isn't flagged in the
/// background, as on Windows and Linux).
pub fn quick(c: &mut Ctx) -> Vec<Finding> {
    let f = device(c);
    if f.iter().any(|x| !x.ok) {
        return f;
    }
    [f, charging(c), low_power(c)].concat()
}

/// Below 80% of its design capacity a battery counts as worn (the level macOS starts recommending service at).
const WORN_BELOW: f64 = 80.0;
/// Plugged in and below this charge, the battery should be charging.
const FULL_ENOUGH: i64 = 95;
/// Charge limits and Optimized Battery Charging hold the battery at 80% or more; below this a hold is a fault.
const HOLD_FROM: i64 = 75;
/// |current| below this (mA) is "no current": the battery neither charges nor drains.
const NO_CURRENT_MA: i64 = 50;
/// Chargers under this (W) can't charge a MacBook while it is in use (phone chargers are 5-20 W).
const WEAK_WATTS: f64 = 30.0;

/// The AppleSmartBattery entry, also when it says no battery is installed (some desktops have one, issue #54).
fn entry() -> Option<Value> {
    read::ioreg_class("AppleSmartBattery").into_iter().next()
}

/// The battery's entry when one is installed: health and charging mean nothing without it.
fn battery() -> Option<Value> {
    entry().filter(|b| b["BatteryInstalled"] != false)
}

/// Desktop Macs, by model name: system_profiler's Model Name ("Mac mini"), or an Intel `hw.model` ("Macmini8,1").
/// Apple silicon identifiers ("Mac14,3") are shared by laptops and desktops, so they never count as a desktop.
pub fn is_desktop(model: &str) -> bool {
    let m = model.replace(' ', "");
    ["Macmini", "iMac", "MacStudio", "MacPro"].iter().any(|d| m.starts_with(d))
}

fn model() -> String {
    let name = read::profiler("SPHardwareDataType").first().and_then(|h| h["machine_name"].as_str().map(String::from));
    name.or_else(|| run("sysctl", &["-n", "hw.model"]).ok()).unwrap_or_default().trim().to_string()
}

/// A signed register value: ioreg can print a negative current as its 64-bit two's complement.
fn signed(v: &Value) -> Option<i64> {
    v.as_i64().or_else(|| v.as_u64().map(|u| u as i64))
}

/// `desktop`: a Mac mini, iMac, Mac Studio or Mac Pro, which may still have an entry saying no battery is installed.
pub fn device_of(b: Option<&Value>, desktop: bool) -> Finding {
    let l = Layer::Local;
    match b {
        None => Finding::bad("battery.none", l, "This Mac has no battery.", json!({})),
        Some(_) if desktop => Finding::bad("battery.none", l, "This Mac has no battery.", json!({"desktop": true})),
        Some(b) if b["BatteryInstalled"] == false => Finding::bad("battery.not_found", l, "The Mac can't find its battery.", json!({"installed": false})),
        Some(_) => Finding::ok("battery.device", l, "The battery is found.", json!({"installed": true})),
    }
}

fn device(c: &mut Ctx) -> Vec<Finding> {
    let b = entry();
    c.bad = b.clone().unwrap_or_default();
    // The model is read (about 0.2 s) only when the entry says no battery: a laptop with its battery never waits.
    let desktop = b.as_ref().is_some_and(|b| b["BatteryInstalled"] == false) && is_desktop(&model());
    vec![device_of(b.as_ref(), desktop)]
}

/// Health from the registry (capacity, cycles, permanent failure) and system_profiler's health line ("Good" when
/// fine; Apple's other values are what System Settings shows as "Service Recommended").
pub fn health_of(b: &Value, profiler_health: Option<&str>) -> Finding {
    let l = Layer::Local;
    let design = b["DesignCapacity"].as_f64().unwrap_or(0.0);
    let max = b["AppleRawMaxCapacity"].as_f64().or_else(|| b["NominalChargeCapacity"].as_f64()).unwrap_or(0.0);
    let pct = (design > 0.0).then(|| (100.0 * max / design).round());
    let cycles = b["CycleCount"].as_i64();
    let design_cycles = b["DesignCycleCount9C"].as_i64().unwrap_or(1000);
    let v = json!({"capacity": pct.map(|p| format!("{p}%")), "cycles": cycles, "design_cycles": design_cycles, "health": profiler_health, "permanent_failure": b["PermanentFailureStatus"]});
    if b["PermanentFailureStatus"].as_i64().is_some_and(|f| f != 0) || profiler_health.is_some_and(|h| !["Good", "Normal"].contains(&h)) {
        Finding::bad("battery.service", l, "The Mac reports that its battery needs service.", v)
    } else if pct.is_some_and(|p| p < WORN_BELOW) || cycles.is_some_and(|n| n >= design_cycles) {
        Finding::bad("battery.worn", l, "The battery is worn: it holds much less charge than when it was new.", v)
    } else {
        Finding::ok("battery.health", l, "The battery holds most of its original charge.", v)
    }
}

fn health(c: &mut Ctx) -> Vec<Finding> {
    let Some(b) = battery() else { return vec![] };
    let sp = read::profiler("SPPowerDataType");
    let h = sp.iter().find_map(|i| i["sppower_battery_health_info"]["sppower_battery_health"].as_str().map(String::from));
    c.bad = b.clone();
    vec![health_of(&b, h.as_deref())]
}

/// Plugged in but not charging: a charge limit or Optimized Battery Charging holding it (reported, the user's choice),
/// a charger too weak to keep up, or no current at all (a stuck battery at 52% drawing nothing, which the "charging"
/// flag alone misses).
pub fn charging_of(b: &Value) -> Finding {
    let l = Layer::Local;
    let plugged = b["ExternalConnected"] == true;
    let pct = b["CurrentCapacity"].as_i64().unwrap_or(100);
    let amps = signed(&b["Amperage"]).unwrap_or(0);
    let is_charging = b["IsCharging"] == true;
    let reason = b["ChargerData"]["NotChargingReason"].as_u64().unwrap_or(0);
    let watts = b["AdapterDetails"]["Watts"].as_f64();
    let v = json!({"plugged_in": plugged, "percent": pct, "current_ma": amps, "charging": is_charging, "not_charging_reason": reason, "watts": watts.map(|w| format!("{w} W"))});
    if !plugged {
        Finding::ok("battery.on_battery", l, "The Mac runs on its battery.", v)
    } else if b["FullyCharged"] == true || pct >= FULL_ENOUGH {
        Finding::ok("battery.charged", l, "The battery is charged.", v)
    } else if reason != 0 && pct >= HOLD_FROM {
        Finding::bad("battery.charge_held", l, "The battery is held below full on purpose (charge limit or Optimized Battery Charging).", v)
    } else if amps < -NO_CURRENT_MA || (!is_charging && watts.is_some_and(|w| w < WEAK_WATTS)) {
        Finding::bad("battery.weak_charger", l, "The charger is too weak to charge the Mac.", v)
    } else if !is_charging || amps < NO_CURRENT_MA {
        Finding::bad("battery.not_charging", l, "The Mac is plugged in, but the battery isn't charging.", v)
    } else {
        Finding::ok("battery.charging", l, "The battery is charging.", v)
    }
}

fn charging(_: &mut Ctx) -> Vec<Finding> {
    let Some(b) = battery() else { return vec![] };
    vec![charging_of(&b)]
}

fn low_power(c: &mut Ctx) -> Vec<Finding> {
    let on = slow::low_power_sources(&run("pmset", &["-g", "custom"]).unwrap_or_default());
    let v = json!({"low_power_mode": on});
    c.bad = v.clone();
    if on.contains(&"-b") && on.contains(&"-c") {
        vec![Finding::bad("battery.low_power_always", Layer::Local, "Low Power Mode is set to be on all the time, also when the Mac is plugged in.", v)]
    } else {
        vec![Finding::ok("battery.low_power", Layer::Local, "Low Power Mode is not on all the time.", v)]
    }
}

/// Keeps Low Power Mode on battery (the user chose it), drops it while plugged in. Needs root (pmset).
fn low_power_battery_only(_: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let on = slow::low_power_sources(&run("pmset", &["-g", "custom"]).unwrap_or_default());
    if !on.contains(&"-c") {
        return Skipped("Low Power Mode is not on while the Mac is plugged in.".into());
    }
    if let Err(e) = j.record("low_power_battery_only", Undo::Exec { cmds: vec![argv(&["pmset", "-c", "lowpowermode", "1"])] }) {
        return Failed(format!("Could not save the undo record, so nothing was changed ({e})."));
    }
    match run_all(&[argv(&["pmset", "-c", "lowpowermode", "0"])]) {
        Ok(()) => Applied("Low Power Mode now switches on only on battery, not while the Mac is plugged in.".into()),
        Err(e) => Failed(format!("Changing the power settings failed: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The AppleSmartBattery keys this module reads, as on a Mac16,1 (macOS 26.7) charging at 86%.
    fn mac() -> Value {
        json!({"BatteryInstalled": true, "ExternalConnected": true, "IsCharging": true, "FullyCharged": false, "CurrentCapacity": 86,
               "Amperage": 2448, "CycleCount": 250, "DesignCycleCount9C": 1000, "DesignCapacity": 6249, "AppleRawMaxCapacity": 5570,
               "PermanentFailureStatus": 0, "ChargerData": {"NotChargingReason": 0}, "AdapterDetails": {"Watts": 94}})
    }

    fn with(mut v: Value, k: &[(&str, Value)]) -> Value {
        for (key, val) in k {
            match key.split_once('.') {
                Some((a, b)) => v[a][b] = val.clone(),
                None => v[*key] = val.clone(),
            }
        }
        v
    }

    #[test]
    fn device_states() {
        assert_eq!(device_of(None, false).id, "battery.none");
        assert_eq!(device_of(Some(&with(mac(), &[("BatteryInstalled", json!(false))])), false).id, "battery.not_found", "a MacBook without its battery");
        assert!(device_of(Some(&mac()), false).ok);
    }

    /// Issue #54: a Mac mini (macOS 27.3) with an AppleSmartBattery entry saying no battery is installed.
    fn mac_mini_entry() -> Value {
        json!({"BatteryInstalled": false, "ExternalConnected": true, "IsCharging": false, "FullyCharged": false, "CurrentCapacity": 0,
               "Amperage": 0, "CycleCount": 0, "DesignCapacity": 0, "PermanentFailureStatus": 0})
    }

    #[test]
    fn desktops_by_model() {
        // system_profiler SPHardwareDataType machine_name, and Intel hw.model identifiers.
        for m in ["Mac mini", "iMac", "Mac Studio", "Mac Pro", "Macmini9,1", "iMac21,1", "MacPro7,1"] {
            assert!(is_desktop(m), "{m}");
        }
        // Laptops, Apple silicon identifiers (shared by laptops and desktops) and an unknown model are not desktops.
        for m in ["MacBook Pro", "MacBook Air", "MacBook", "MacBookPro18,3", "MacBookAir10,1", "Mac16,1", "Mac14,3", ""] {
            assert!(!is_desktop(m), "{m}");
        }
        let f = device_of(Some(&mac_mini_entry()), is_desktop("Mac mini"));
        assert_eq!(f.id, "battery.none");
        assert_eq!(device_of(Some(&mac_mini_entry()), is_desktop("MacBook Pro")).id, "battery.not_found");
        // The background check never flags it.
        let rules = crate::engine::Rules::parse(RULES).unwrap();
        let flags = crate::engine::flags("battery", &rules, &[f]);
        assert!(!flags.is_empty() && flags.iter().all(|x| !crate::quick::flagged(&x.root_cause, crate::macos::categories::NOT_FLAGGED, &[])), "{flags:?}");
    }

    #[test]
    fn health_states() {
        let f = health_of(&mac(), Some("Good"));
        assert!(f.ok && f.evidence["capacity"] == "89%", "{f:?}");
        assert_eq!(health_of(&with(mac(), &[("AppleRawMaxCapacity", json!(4500))]), Some("Good")).id, "battery.worn");
        assert_eq!(health_of(&with(mac(), &[("CycleCount", json!(1000))]), Some("Good")).id, "battery.worn");
        assert_eq!(health_of(&mac(), Some("Service Recommended")).id, "battery.service");
        assert_eq!(health_of(&with(mac(), &[("PermanentFailureStatus", json!(4))]), None).id, "battery.service");
    }

    #[test]
    fn charging_states() {
        assert_eq!(charging_of(&mac()).id, "battery.charging");
        assert_eq!(charging_of(&with(mac(), &[("ExternalConnected", json!(false)), ("Amperage", json!(-900))])).id, "battery.on_battery");
        assert_eq!(charging_of(&with(mac(), &[("CurrentCapacity", json!(97))])).id, "battery.charged");
        // Held at 80% by a charge limit / Optimized Battery Charging: NotChargingReason set.
        let held = with(mac(), &[("CurrentCapacity", json!(80)), ("IsCharging", json!(false)), ("Amperage", json!(0)), ("ChargerData.NotChargingReason", json!(16777216))]);
        assert_eq!(charging_of(&held).id, "battery.charge_held");
        // The Windows lab case: stuck at 52%, reported as charging, drawing no current.
        assert_eq!(charging_of(&with(mac(), &[("CurrentCapacity", json!(52)), ("Amperage", json!(0))])).id, "battery.not_charging");
        assert_eq!(charging_of(&with(mac(), &[("CurrentCapacity", json!(52)), ("IsCharging", json!(false)), ("Amperage", json!(0))])).id, "battery.not_charging");
        // A hold reason below 75% is a fault, not a charge limit.
        assert_eq!(charging_of(&with(held.clone(), &[("CurrentCapacity", json!(40))])).id, "battery.not_charging");
        // Draining while plugged in, or a phone charger.
        assert_eq!(charging_of(&with(mac(), &[("Amperage", json!(-1200)), ("IsCharging", json!(false))])).id, "battery.weak_charger");
        assert_eq!(charging_of(&with(mac(), &[("Amperage", json!(u64::MAX - 1199))])).id, "battery.weak_charger", "two's complement current");
        assert_eq!(charging_of(&with(mac(), &[("IsCharging", json!(false)), ("Amperage", json!(0)), ("AdapterDetails.Watts", json!(12))])).id, "battery.weak_charger");
    }

    #[test]
    fn reads_this_mac() {
        // Whatever this Mac is, the reads must give one of the known findings.
        let b = entry();
        assert!(device_of(b.as_ref(), is_desktop(&model())).id.starts_with("battery."));        if let Some(b) = b {
            assert!(charging_of(&b).id.starts_with("battery."));
        }
    }
}
