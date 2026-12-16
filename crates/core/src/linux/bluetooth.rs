//! Category "bluetooth" on Linux: the computer's own Bluetooth (BlueZ). Adapters from /sys/class/bluetooth (unbound
//! USB Bluetooth interfaces: driver not loaded), `systemctl show bluetooth.service`, the radio's rfkill switches
//! (/sys/class/rfkill, bluetooth entries only; the WiFi ones are only read, to tell airplane mode apart) and the
//! adapter's `Powered` property over D-Bus (`busctl`, org.bluez.Adapter1). Headphones that won't pair get the healthy
//! text's steps.

use super::Ctx;
use crate::engine::{Fix, FixOutcome, Probe};
use crate::journal::{Journal, Undo};
use crate::{Finding, Layer};
use FixOutcome::*;
use serde_json::json;

pub const RULES: &str = include_str!("../../../../rules/linux/bluetooth.toml");

pub const PROBES: &[Probe<Ctx>] = &[
    Probe { name: "bluetooth_adapter", description: "Checking the computer has working Bluetooth hardware", run: adapter },
    Probe { name: "bluetooth_service", description: "Checking the Bluetooth service is running", run: service },
    Probe { name: "bluetooth_radio", description: "Checking Bluetooth is switched on", run: radio },
    Probe { name: "bluetooth_power", description: "Checking the Bluetooth adapter is powered on", run: power },
];

pub const FIXES: &[Fix<Ctx>] = &[
    Fix { name: "load_bluetooth_driver", description: "Load the Bluetooth driver (btusb) for hardware that has none", run: load_driver },
    Fix { name: "start_bluetooth_service", description: "Start the Bluetooth service (and switch it back on at startup if it was off)", run: start_service },
    Fix { name: "bluetooth_on", description: "Switch Bluetooth on (its radio switch and the adapter's power; airplane mode and WiFi are left as they are)", run: turn_on },
];

/// Every probe: sysfs, one systemctl and one busctl call.
pub fn quick(c: &mut Ctx) -> Vec<Finding> {
    [adapter(c), service(c), radio(c), power(c)].concat()
}

/// Bluetooth adapters the kernel has (hci0, ...; "hci0:12" entries are connections).
fn adapters(c: &Ctx) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(c.path("/sys/class/bluetooth"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with("hci") && !n.contains(':'))
        .collect();
    v.sort();
    v
}

fn adapter(c: &mut Ctx) -> Vec<Finding> {
    let hci = adapters(c);
    // USB class e0 (wireless controller), subclass 01 (RF controller): Bluetooth.
    let unbound = super::usb_unbound(c, "e0", "01");
    let v = json!({"adapters": hci, "unbound_usb": unbound});
    c.bad = v.clone();
    match (hci.is_empty(), unbound.is_empty()) {
        (false, _) => vec![Finding::ok("bluetooth.adapter", Layer::Local, "The Bluetooth hardware is there.", v)],
        (true, false) => vec![Finding::bad("bluetooth.driver_problem", Layer::Local, "The Bluetooth hardware is there, but its driver is not loaded.", v)],
        (true, true) => vec![Finding::bad("bluetooth.no_adapter", Layer::Local, "The computer can't find any Bluetooth hardware.", v)],
    }
}

fn service(c: &mut Ctx) -> Vec<Finding> {
    let text = c.run(&["systemctl", "show", "bluetooth.service", "-p", "LoadState", "-p", "ActiveState", "-p", "UnitFileState"]).unwrap_or_default();
    let p = super::session::props(&text);
    let get = |k: &str| p.get(k).copied().unwrap_or("").to_string();
    // Switched off at startup, masked or not installed: someone chose that (Arch leaves it off until enabled; issue #53),
    // so its rule is only a possible problem, never raised in the background. Enabled but not running is a real fault.
    let by_choice = matches!(get("UnitFileState").as_str(), "disabled" | "masked") || matches!(get("LoadState").as_str(), "not-found" | "masked");
    let v = json!({"load": get("LoadState"), "active": get("ActiveState"), "file_state": get("UnitFileState"), "by_choice": by_choice});
    c.bad = v.clone();
    if matches!(get("ActiveState").as_str(), "active" | "activating" | "reloading") {
        vec![Finding::ok("bluetooth.service", Layer::Local, "The Bluetooth service is running.", v)]
    } else {
        vec![Finding::bad("bluetooth.service_stopped", Layer::Local, "The Bluetooth service is not running.", v)]
    }
}

/// rfkill switches of `kind` ("bluetooth", "wlan") as (name, soft, hard).
fn switches(c: &Ctx, kind: &str) -> Vec<(String, bool, bool)> {
    let mut names: Vec<String> = std::fs::read_dir(c.path("/sys/class/rfkill")).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    names
        .into_iter()
        .filter(|n| c.read(&format!("/sys/class/rfkill/{n}/type")) == kind)
        .map(|n| {
            let (s, h) = (c.read(&format!("/sys/class/rfkill/{n}/soft")) == "1", c.read(&format!("/sys/class/rfkill/{n}/hard")) == "1");
            (n, s, h)
        })
        .collect()
}

fn radio(c: &mut Ctx) -> Vec<Finding> {
    let (bt, wlan) = (switches(c, "bluetooth"), switches(c, "wlan"));
    let soft: Vec<&String> = bt.iter().filter(|s| s.1).map(|s| &s.0).collect();
    // GNOME's airplane mode soft-blocks every radio; Bluetooth alone off is its Bluetooth switch.
    let airplane = !wlan.is_empty() && wlan.iter().all(|w| w.1);
    let v = json!({"rfkill": soft, "adapter": adapters(c).first(), "airplane": airplane});
    c.bad = v.clone();
    let l = Layer::Local;
    vec![if bt.iter().any(|s| s.2) {
        Finding::bad("bluetooth.radio_hw_off", l, "Bluetooth is switched off with a key or switch on the computer.", v)
    } else if !soft.is_empty() && airplane {
        Finding::bad("bluetooth.airplane_mode", l, "Airplane mode is on, and it switched Bluetooth off.", v)
    } else if !soft.is_empty() {
        Finding::bad("bluetooth.off", l, "Bluetooth is switched off.", v)
    } else {
        Finding::ok("bluetooth.radio", l, "Bluetooth is switched on.", v)
    }]
}

fn powered(c: &mut Ctx, hci: &str) -> Option<bool> {
    // A read must not start a stopped bluetoothd through D-Bus activation (the quick check changes nothing): `call` honours
    // --auto-start=no, `get-property` doesn't (seen with systemd 249 on the Jetson).
    let path = format!("/org/bluez/{hci}");
    let out = c.run(&["busctl", "--auto-start=no", "call", "org.bluez", &path, "org.freedesktop.DBus.Properties", "Get", "ss", "org.bluez.Adapter1", "Powered"]).ok()?;
    match out.trim() {
        "v b true" => Some(true),
        "v b false" => Some(false),
        _ => None,
    }
}

fn power(c: &mut Ctx) -> Vec<Finding> {
    let hci = adapters(c);
    let off: Vec<&String> = hci.iter().filter(|h| powered(c, h) == Some(false)).collect();
    let v = json!({"rfkill": [], "adapter": off.first(), "airplane": false});
    c.bad = v.clone();
    if off.is_empty() {
        vec![Finding::ok("bluetooth.powered", Layer::Local, "The Bluetooth adapter is powered on.", v)]
    } else {
        vec![Finding::bad("bluetooth.off", Layer::Local, "Bluetooth is switched off.", v)]
    }
}

fn record(j: &mut Journal, fix: &str, cmds: Vec<Vec<String>>) -> Result<(), FixOutcome> {
    j.record(fix, Undo::Exec { cmds }).map(|_| ()).map_err(|e| Failed(format!("Could not save the undo record, so nothing was changed ({e}).")))
}

fn argv(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| s.to_string()).collect()
}

fn load_driver(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    if c.bad["unbound_usb"].as_array().is_none_or(Vec::is_empty) {
        return Skipped("No Bluetooth hardware without a driver.".into());
    }
    super::load_module(c, j, "load_bluetooth_driver", "btusb", "Bluetooth")
}

fn start_service(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let (load, file) = (c.bad["load"].as_str().unwrap_or("").to_string(), c.bad["file_state"].as_str().unwrap_or("").to_string());
    if load == "not-found" {
        return Skipped("The Bluetooth service (BlueZ) is not installed.".into());
    }
    if file == "masked" {
        return Skipped("The Bluetooth service is blocked from starting (masked), which is usually done on purpose.".into());
    }
    let disabled = file == "disabled";
    let mut undo = vec![argv(&["systemctl", "stop", "bluetooth.service"])];
    if disabled {
        undo.push(argv(&["systemctl", "disable", "bluetooth.service"]));
    }
    if let Err(e) = record(j, "start_bluetooth_service", undo) {
        return e;
    }
    let cmd: &[&str] = if disabled { &["systemctl", "enable", "--now", "bluetooth.service"] } else { &["systemctl", "start", "bluetooth.service"] };
    match c.run(cmd) {
        Ok(_) => {
            c.sleep(1);
            Applied("Started the Bluetooth service.".into())
        }
        Err(e) => Failed(format!("Starting the Bluetooth service failed: {e}")),
    }
}

/// Unblocks the Bluetooth radio switches the probe found off (never WiFi's), then powers the adapter on if it still
/// is off. Each step journaled first.
fn turn_on(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let bad = c.bad.clone();
    let mut done = false;
    for n in bad["rfkill"].as_array().into_iter().flatten().filter_map(|v| v.as_str()) {
        let Some(id) = n.strip_prefix("rfkill").filter(|id| !id.is_empty() && id.chars().all(|ch| ch.is_ascii_digit())) else { continue };
        if c.read(&format!("/sys/class/rfkill/{n}/type")) != "bluetooth" {
            continue;
        }
        if let Err(e) = record(j, "bluetooth_on", vec![argv(&["rfkill", "block", id])]) {
            return e;
        }
        if let Err(e) = std::fs::write(c.path(&format!("/sys/class/rfkill/{n}/soft")), "0") {
            return Failed(format!("Could not switch Bluetooth on: {e}"));
        }
        done = true;
    }
    if done {
        // BlueZ brings the adapter back up after an unblock when it was on before.
        c.sleep(1);
    }
    if let Some(hci) = bad["adapter"].as_str().map(String::from)
        && powered(c, &hci) == Some(false)
    {
        let path = format!("/org/bluez/{hci}");
        let set = |on: &str| argv(&["busctl", "set-property", "org.bluez", &path, "org.bluez.Adapter1", "Powered", "b", on]);
        if let Err(e) = record(j, "bluetooth_on", vec![set("false")]) {
            return e;
        }
        if let Err(e) = c.run(&set("true").iter().map(String::as_str).collect::<Vec<_>>()) {
            return Failed(format!("Could not power the Bluetooth adapter on: {e}"));
        }
        done = true;
    }
    if done { Applied("Switched Bluetooth on.".into()) } else { Skipped("Bluetooth is already on.".into()) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::linux::tests::Fake;

    fn rfkill(f: &Fake, n: &str, kind: &str, soft: &str, hard: &str) {
        f.file(&format!("/sys/class/rfkill/{n}/type"), kind).file(&format!("/sys/class/rfkill/{n}/soft"), soft).file(&format!("/sys/class/rfkill/{n}/hard"), hard);
    }

    #[test]
    fn adapter_missing_or_without_driver() {
        let f = Fake::new("bt-adapter");
        assert_eq!(adapter(&mut f.ctx())[0].id, "bluetooth.no_adapter");
        f.file("/sys/bus/usb/devices/1-3:1.0/bInterfaceClass", "e0").file("/sys/bus/usb/devices/1-3:1.0/bInterfaceSubClass", "01");
        let mut c = f.ctx();
        assert_eq!(adapter(&mut c)[0].id, "bluetooth.driver_problem");
        f.on("modprobe btusb", Ok(""));
        let mut j = Journal::new("t", None);
        assert!(matches!(load_driver(&mut c, &mut j), Applied(_)));
        assert_eq!(j.entries[0].undo, Undo::Exec { cmds: vec![argv(&["modprobe", "-r", "btusb"])] });
        f.file("/sys/class/bluetooth/hci0/x", "").file("/sys/class/bluetooth/hci0:12/x", "");
        assert_eq!(adapters(&f.ctx()), ["hci0"]);
    }

    #[test]
    fn stopped_and_disabled_service_comes_back_with_undo() {
        let f = Fake::new("bt-svc");
        let show = "systemctl show bluetooth.service -p LoadState -p ActiveState -p UnitFileState";
        f.on(show, Ok("LoadState=loaded\nActiveState=inactive\nUnitFileState=disabled\n")).on("systemctl enable --now bluetooth.service", Ok(""));
        let mut c = f.ctx();
        assert_eq!(service(&mut c)[0].id, "bluetooth.service_stopped");
        let mut j = Journal::new("t", None);
        assert!(matches!(start_service(&mut c, &mut j), Applied(_)));
        assert_eq!(j.entries[0].undo, Undo::Exec { cmds: vec![argv(&["systemctl", "stop", "bluetooth.service"]), argv(&["systemctl", "disable", "bluetooth.service"])] });
        f.on(show, Ok("LoadState=loaded\nActiveState=inactive\nUnitFileState=masked\n"));
        service(&mut c);
        assert!(matches!(start_service(&mut c, &mut j), Skipped(_)));
    }

    /// Issue #53 (Arch Linux on KDE Plasma, 16 Dec 2026): Bluetooth switched off on purpose (the service left disabled,
    /// the radio soft-blocked, the adapter powered off) is never a background flag; a click on Bluetooth still finds it.
    /// A service that should run but stopped is still flagged.
    #[test]
    fn bluetooth_off_on_purpose_is_never_flagged_in_the_background() {
        use crate::engine::{Rules, flags};
        let rules = Rules::parse(RULES).unwrap();
        let background = |found: Vec<Finding>| -> Vec<String> {
            let not = crate::linux::categories::NOT_FLAGGED;
            flags("bluetooth", &rules, &found).into_iter().filter(|f| crate::quick::background(f, not, &[]) && crate::quick::deviates(&f.category, &f.root_cause, f.maybe_deliberate, f.policy, None)).map(|f| f.root_cause).collect()
        };
        let f = Fake::new("bt-kde");
        f.file("/sys/class/bluetooth/hci0/x", "");
        rfkill(&f, "rfkill0", "wlan", "0", "0");
        rfkill(&f, "rfkill1", "bluetooth", "1", "0");
        let show = "systemctl show bluetooth.service -p LoadState -p ActiveState -p UnitFileState";
        let get = "busctl --auto-start=no call org.bluez /org/bluez/hci0 org.freedesktop.DBus.Properties Get ss org.bluez.Adapter1 Powered";
        f.on(get, Ok("v b false\n"));
        let mut c = f.ctx();
        for state in ["LoadState=loaded\nActiveState=inactive\nUnitFileState=disabled\n", "LoadState=masked\nActiveState=inactive\nUnitFileState=masked\n", "LoadState=not-found\nActiveState=inactive\nUnitFileState=\n", "LoadState=loaded\nActiveState=active\nUnitFileState=enabled\n"] {
            f.on(show, Ok(state));
            let found = quick(&mut c);
            assert!(found.iter().any(|x| x.id == "bluetooth.off"), "{state}: the radio is off");
            assert_eq!(background(found), Vec::<String>::new(), "{state}");
        }
        f.on(show, Ok("LoadState=loaded\nActiveState=failed\nUnitFileState=enabled\n"));
        assert_eq!(background(quick(&mut c)), ["bluetooth.service_stopped"], "enabled but stopped: a real fault");
        let off = flags("bluetooth", &rules, &quick(&mut c)).into_iter().filter(|f| f.root_cause == "bluetooth.off").count();
        assert_eq!(off, 1, "a click on Bluetooth still finds it switched off");
    }

    #[test]
    fn radio_switches_and_power() {
        let f = Fake::new("bt-radio");
        f.file("/sys/class/bluetooth/hci0/x", "");
        rfkill(&f, "rfkill0", "wlan", "0", "0");
        rfkill(&f, "rfkill1", "bluetooth", "1", "0");
        let mut c = f.ctx();
        assert_eq!(radio(&mut c)[0].id, "bluetooth.off");
        let get = "busctl --auto-start=no call org.bluez /org/bluez/hci0 org.freedesktop.DBus.Properties Get ss org.bluez.Adapter1 Powered";
        f.on(get, Ok("v b false\n")).on("busctl set-property org.bluez /org/bluez/hci0 org.bluez.Adapter1 Powered b true", Ok(""));
        let mut j = Journal::new("t", None);
        assert!(matches!(turn_on(&mut c, &mut j), Applied(_)));
        assert_eq!(std::fs::read_to_string(f.dir.join("sys/class/rfkill/rfkill1/soft")).unwrap(), "0");
        assert_eq!(std::fs::read_to_string(f.dir.join("sys/class/rfkill/rfkill0/soft")).unwrap(), "0", "WiFi untouched");
        let undo: Vec<String> = j.entries.iter().map(|e| if let Undo::Exec { cmds } = &e.undo { cmds[0].join(" ") } else { panic!() }).collect();
        assert_eq!(undo, ["rfkill block 1", "busctl set-property org.bluez /org/bluez/hci0 org.bluez.Adapter1 Powered b false"]);
        rfkill(&f, "rfkill0", "wlan", "1", "0");
        rfkill(&f, "rfkill1", "bluetooth", "1", "0");
        assert_eq!(radio(&mut c)[0].id, "bluetooth.airplane_mode");
        rfkill(&f, "rfkill1", "bluetooth", "0", "1");
        assert_eq!(radio(&mut c)[0].id, "bluetooth.radio_hw_off");
        assert_eq!(power(&mut c)[0].id, "bluetooth.off");
        f.on(get, Ok("v b true\n"));
        assert_eq!(power(&mut c)[0].id, "bluetooth.powered");
    }
}
