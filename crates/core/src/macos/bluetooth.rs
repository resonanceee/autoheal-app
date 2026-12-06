//! Category "bluetooth": the hardware (IOKit IOBluetoothHCIController), the Bluetooth daemon (bluetoothd, run by
//! launchd), and the controller and paired devices as bluetoothd reports them (`system_profiler -json
//! SPBluetoothDataType`: controller_properties.controller_state "attrib_on"/"attrib_off", device_connected /
//! device_not_connected; keys checked on macOS 26.7, undocumented by Apple).
//! Apple gives a root service no way to switch Bluetooth on (no blueutil either): the assistant offers to switch it in
//! System Settings through the GUI when it can (`agent::bluetooth_rule`), else it is the user's step. A daemon that
//! stopped answering is restarted (root).

use super::{Ctx, read, run};
use crate::engine::{Fix, FixOutcome, Probe};
use crate::journal::Journal;
use crate::{Finding, Layer};
use FixOutcome::*;
use serde_json::{Value, json};

pub const RULES: &str = include_str!("../../../../rules/macos/bluetooth.toml");

pub const PROBES: &[Probe<Ctx>] = &[
    Probe { name: "bluetooth_service", description: "Checking the Mac's Bluetooth hardware and service", run: service },
    Probe { name: "bluetooth_power", description: "Checking Bluetooth is switched on", run: power },
    Probe { name: "bluetooth_devices", description: "Checking paired Bluetooth devices are connected", run: devices },
];

pub const FIXES: &[Fix<Ctx>] = &[Fix { name: "restart_bluetooth", description: "Restart the Bluetooth service (bluetoothd)", run: restart_bluetooth }];

/// Read-only quick check: the full check's findings from one system_profiler read.
pub fn quick(_: &mut Ctx) -> Vec<Finding> {
    let r = report();
    let s = service_of(hardware(), daemon_running(), &r);
    if !s.ok {
        return vec![s];
    }
    vec![s, power_of(&r), devices_of(&r)]
}

fn hardware() -> bool {
    !read::ioreg_class("IOBluetoothHCIController").is_empty()
}

fn daemon_running() -> bool {
    run("pgrep", &["-x", "bluetoothd"]).is_ok()
}

/// What `system_profiler` reports about Bluetooth (its first item), Null when bluetoothd didn't answer.
pub fn report() -> Value {
    read::profiler("SPBluetoothDataType").into_iter().next().unwrap_or_default()
}

/// (hardware found, bluetoothd running, its report) -> the service finding.
pub fn service_of(hardware: bool, running: bool, r: &Value) -> Finding {
    let l = Layer::Local;
    let v = json!({"hardware": hardware, "bluetoothd": running, "controller": r["controller_properties"]["controller_state"]});
    if !hardware {
        Finding::bad("bluetooth.no_adapter", l, "This Mac has no Bluetooth hardware.", v)
    } else if !running {
        Finding::bad("bluetooth.service_stopped", l, "The Bluetooth service (bluetoothd) is not running.", v)
    } else if !r["controller_properties"].is_object() {
        Finding::bad("bluetooth.not_responding", l, "The Bluetooth service doesn't answer.", v)
    } else {
        Finding::ok("bluetooth.service", l, "The Bluetooth service is running.", v)
    }
}

fn service(c: &mut Ctx) -> Vec<Finding> {
    let r = report();
    c.bad = r.clone();
    vec![service_of(hardware(), daemon_running(), &r)]
}

pub fn power_of(r: &Value) -> Finding {
    let state = &r["controller_properties"]["controller_state"];
    if state == "attrib_off" {
        Finding::bad("bluetooth.off", Layer::Local, "Bluetooth is switched off.", json!({"state": state}))
    } else {
        Finding::ok("bluetooth.power", Layer::Local, "Bluetooth is switched on.", json!({"state": state}))
    }
}

fn power(_: &mut Ctx) -> Vec<Finding> {
    vec![power_of(&report())]
}

/// Device names in one of the report's device lists (each entry is `{name: {properties}}`).
pub fn names(r: &Value, list: &str) -> Vec<String> {
    r[list].as_array().into_iter().flatten().filter_map(|d| d.as_object()).flat_map(|o| o.keys().cloned()).collect()
}

/// Paired devices and which are connected: reported, never a fault. Headphones in their case or a mouse switched off
/// are the normal state, and as a fault it turned a repaired Bluetooth into "needs you" (lab, bt_daemon_stopped);
/// the healthy text says how to connect one.
pub fn devices_of(r: &Value) -> Finding {
    let (on, off) = (names(r, "device_connected"), names(r, "device_not_connected"));
    let v = json!({"connected": on, "not_connected": off});
    if on.is_empty() && !off.is_empty() {
        Finding::ok("bluetooth.devices", Layer::Local, "None of the paired Bluetooth devices is connected.", v)
    } else {
        Finding::ok("bluetooth.devices", Layer::Local, "The paired Bluetooth devices that are switched on are connected.", v)
    }
}

fn devices(_: &mut Ctx) -> Vec<Finding> {
    vec![devices_of(&report())]
}

/// Nothing to journal: launchd starts bluetoothd again by itself; connected devices reconnect within seconds.
fn restart_bluetooth(_: &mut Ctx, _: &mut Journal) -> FixOutcome {
    // A stopped (SIGSTOP) daemon ignores TERM until continued, so KILL; launchd keeps it alive.
    let _ = run("pkill", &["-KILL", "-x", "bluetoothd"]);
    for _ in 0..10 {
        std::thread::sleep(std::time::Duration::from_secs(1));
        if daemon_running() && report()["controller_properties"].is_object() {
            return Applied("Restarted the Bluetooth service.".into());
        }
    }
    Failed("The Bluetooth service did not come back after a restart.".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// SPBluetoothDataType as on this Mac (macOS 26.7): controller on, four paired devices, none connected.
    fn report_fixture() -> Value {
        json!({"controller_properties": {"controller_state": "attrib_on", "controller_chipset": "BCM_4388C2"},
               "device_not_connected": [{"AirPods Pro": {"device_minorType": "Headphones"}}, {"DIERYA-M1": {"device_minorType": "Mouse"}}]})
    }

    #[test]
    fn service_states() {
        let r = report_fixture();
        assert_eq!(service_of(false, false, &Value::Null).id, "bluetooth.no_adapter");
        assert_eq!(service_of(true, false, &Value::Null).id, "bluetooth.service_stopped");
        assert_eq!(service_of(true, true, &Value::Null).id, "bluetooth.not_responding");
        assert!(service_of(true, true, &r).ok);
    }

    #[test]
    fn power_and_devices() {
        let mut r = report_fixture();
        assert!(power_of(&r).ok);
        let d = devices_of(&r);
        assert!(d.ok && d.summary.starts_with("None"), "reported, not a fault");
        assert_eq!(names(&r, "device_not_connected"), ["AirPods Pro", "DIERYA-M1"]);
        r["device_connected"] = json!([{"Magic Keyboard": {"device_minorType": "Keyboard"}}]);
        assert!(devices_of(&r).ok);
        r["controller_properties"]["controller_state"] = json!("attrib_off");
        assert_eq!(power_of(&r).id, "bluetooth.off");
        assert!(devices_of(&json!({})).ok, "nothing paired: nothing to connect");
    }
}
