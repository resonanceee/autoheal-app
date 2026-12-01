//! Category "pointer": the built-in trackpad and mice. Hardware from IOKit (AppleMultitouchDevice "MT Built-In" for
//! the trackpad, IOHIDInterface usage page 1 / usage 2 for mice), Bluetooth mice and trackpads from `system_profiler
//! -json SPBluetoothDataType` (connected or not, battery), and the user's settings (`defaults export`, as the user):
//! "Ignore built-in trackpad when mouse or wireless trackpad is present" (com.apple.universalaccess
//! mouseDriverIgnoreTrackpad, Apple's Accessibility payload key; older Macs keep com.apple.AppleMultitouchTrackpad
//! USBMouseStopsTrackpad), tracking speed (NSGlobalDomain com.apple.trackpad.scaling / com.apple.mouse.scaling, 0 to 3
//! on the slider; -1 = acceleration off, a deliberate choice) and tap to click (Clicking, reported only: off is the
//! default). These settings only take effect through System Settings (a `defaults write` waits for the next login),
//! so the rules end with the steps.

use super::{Ctx, read};
use crate::engine::{Fix, Probe};
use crate::{Finding, Layer};
use serde_json::{Value, json};

pub const RULES: &str = include_str!("../../../../rules/macos/pointer.toml");

pub const PROBES: &[Probe<Ctx>] = &[
    Probe { name: "pointing_devices", description: "Checking a touchpad or mouse is found and switched on", run: devices },
    Probe { name: "trackpad_setting", description: "Checking the trackpad stays on when a mouse is connected", run: setting },
    Probe { name: "pointer_speed", description: "Checking the pointer speed", run: speed },
    Probe { name: "bluetooth_pointers", description: "Checking paired Bluetooth devices are connected", run: bluetooth },
];

pub const FIXES: &[Fix<Ctx>] = &[];

/// Read-only quick check: the full check's findings, reading the hardware once.
pub fn quick(c: &mut Ctx) -> Vec<Finding> {
    let p = pointers();
    [vec![devices_of(&p)], setting_with(&p), speed(c), vec![bluetooth_of(&p)]].concat()
}

/// Below this (percent) a Bluetooth mouse or trackpad is about to switch off.
const LOW_BATTERY: u64 = 10;

#[derive(Debug, Default, PartialEq)]
pub struct Pointers {
    pub trackpad: bool,
    /// Wired or connected wireless mice and trackpads besides the built-in one.
    pub external: usize,
    /// Paired Bluetooth mice and trackpads: (name, connected, battery %).
    pub bluetooth: Vec<(String, bool, Option<u64>)>,
}

/// The hardware: `multitouch` = AppleMultitouchDevice entries, `hid` = IOHIDInterface entries, `bt` = the
/// SPBluetoothDataType item.
pub fn pointers_of(multitouch: &[Value], hid: &[Value], bt: &Value) -> Pointers {
    let trackpad = multitouch.iter().any(|d| d["MT Built-In"] == true);
    let mice = hid.iter().filter(|d| d["PrimaryUsagePage"] == 1 && d["PrimaryUsage"] == 2 && d["Built-In"] != true).count();
    let wireless_mt = multitouch.iter().filter(|d| d["MT Built-In"] == false).count();
    let mut bluetooth = vec![];
    for (list, connected) in [("device_connected", true), ("device_not_connected", false)] {
        for (name, d) in bt[list].as_array().into_iter().flatten().filter_map(|e| e.as_object()).flatten() {
            if matches!(d["device_minorType"].as_str(), Some("Mouse" | "Trackpad")) {
                let pct = d["device_batteryLevelMain"].as_str().and_then(|s| s.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok());
                bluetooth.push((name.clone(), connected, pct));
            }
        }
    }
    Pointers { trackpad, external: mice.max(wireless_mt), bluetooth }
}

fn pointers() -> Pointers {
    let bt = read::profiler("SPBluetoothDataType").into_iter().next().unwrap_or_default();
    pointers_of(&read::ioreg_class("AppleMultitouchDevice"), &read::ioreg_class("IOHIDInterface"), &bt)
}

pub fn devices_of(p: &Pointers) -> Finding {
    let l = Layer::Local;
    let v = json!({"trackpad": p.trackpad, "external": p.external, "bluetooth": p.bluetooth});
    if let Some(b) = p.bluetooth.iter().find(|b| b.1 && b.2.is_some_and(|x| x < LOW_BATTERY)) {
        Finding::bad("pointer.bt_battery_low", l, &format!("The battery of \"{}\" is almost empty.", b.0), json!({"name": b.0, "devices": v}))
    } else if !p.trackpad && p.external == 0 && p.bluetooth.iter().all(|b| !b.1) {
        Finding::bad("pointer.not_found", l, "The Mac finds no trackpad or mouse.", v)
    } else {
        Finding::ok("pointer.devices", l, "A touchpad or mouse is found and switched on.", v)
    }
}

fn devices(_: &mut Ctx) -> Vec<Finding> {
    vec![devices_of(&pointers())]
}

/// A paired Bluetooth mouse or trackpad that is not connected while none is: checked last, after the settings, since
/// on a laptop the trackpad still works (often the mouse is just switched off, so the quick check leaves it out).
pub fn bluetooth_of(p: &Pointers) -> Finding {
    let v = json!({"bluetooth": p.bluetooth});
    match p.bluetooth.iter().find(|b| !b.1).filter(|_| p.bluetooth.iter().all(|b| !b.1)) {
        Some(b) => Finding::bad("pointer.bt_disconnected", Layer::Local, &format!("The Bluetooth mouse or trackpad \"{}\" is not connected.", b.0), json!({"name": b.0, "devices": v})),
        None => Finding::ok("pointer.bluetooth", Layer::Local, "The paired Bluetooth devices that are switched on are connected.", v),
    }
}

fn bluetooth(_: &mut Ctx) -> Vec<Finding> {
    vec![bluetooth_of(&pointers())]
}

const NOBODY: &str = "Nobody is signed in at the screen, so there were no pointer settings to check.";

/// "Ignore built-in trackpad" on (either key), with a built-in trackpad and another pointing device connected.
pub fn setting_of(trackpad_prefs: &Value, access: &Value, p: &Pointers) -> Finding {
    let ignore = read::on(&access["mouseDriverIgnoreTrackpad"]) || read::on(&trackpad_prefs["USBMouseStopsTrackpad"]);
    let v = json!({"ignore_trackpad": ignore, "tap_to_click": read::on(&trackpad_prefs["Clicking"]), "trackpad": p.trackpad, "external": p.external});
    if ignore && p.trackpad && (p.external > 0 || p.bluetooth.iter().any(|b| b.1)) {
        Finding::bad("pointer.off_with_mouse", Layer::Local, "The built-in trackpad is set to be ignored while a mouse is connected, and one is.", v)
    } else {
        Finding::ok("pointer.trackpad_setting", Layer::Local, "The trackpad stays on when a mouse is connected.", v)
    }
}

fn setting(_: &mut Ctx) -> Vec<Finding> {
    setting_with(&pointers())
}

fn setting_with(p: &Pointers) -> Vec<Finding> {
    let (Some(t), Some(a)) = (read::user_prefs("com.apple.AppleMultitouchTrackpad"), read::user_prefs("com.apple.universalaccess")) else {
        return vec![Finding::ok("pointer.trackpad_setting", Layer::Local, NOBODY, json!({}))];
    };
    vec![setting_of(&t, &a, p)]
}

/// Tracking speed at either end of the slider (0 or 3); absent = the default.
pub fn speed_of(global: &Value) -> Finding {
    let at_end = |k: &str| read::num(&global[k]).filter(|s| *s == 0.0 || *s >= 3.0);
    let v = json!({"trackpad": global["com.apple.trackpad.scaling"], "mouse": global["com.apple.mouse.scaling"]});
    if at_end("com.apple.trackpad.scaling").is_some() || at_end("com.apple.mouse.scaling").is_some() {
        Finding::bad("pointer.speed_extreme", Layer::Local, "The pointer speed is set all the way to slow or fast.", v)
    } else {
        Finding::ok("pointer.speed", Layer::Local, "The pointer speed is in the normal range.", v)
    }
}

fn speed(_: &mut Ctx) -> Vec<Finding> {
    match read::user_prefs("NSGlobalDomain") {
        Some(g) => vec![speed_of(&g)],
        None => vec![Finding::ok("pointer.speed", Layer::Local, NOBODY, json!({}))],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn builtin() -> Vec<Value> {
        vec![json!({"Product": "Apple Internal Keyboard / Trackpad", "MT Built-In": true})]
    }

    #[test]
    fn hardware_and_bluetooth() {
        let hid = vec![json!({"PrimaryUsagePage": 1, "PrimaryUsage": 2, "Product": "USB Mouse"}), json!({"PrimaryUsagePage": 1, "PrimaryUsage": 2, "Built-In": true})];
        let bt = json!({"device_not_connected": [{"DIERYA-M1": {"device_minorType": "Mouse"}}, {"AirPods": {"device_minorType": "Headphones"}}]});
        let p = pointers_of(&builtin(), &hid, &bt);
        assert_eq!(p, Pointers { trackpad: true, external: 1, bluetooth: vec![("DIERYA-M1".into(), false, None)] });
        assert!(devices_of(&p).ok, "the trackpad works");
        assert_eq!(bluetooth_of(&p).id, "pointer.bt_disconnected");
        assert_eq!(devices_of(&pointers_of(&[], &[], &json!({"device_not_connected": [{"M": {"device_minorType": "Mouse"}}]}))).id, "pointer.not_found");
        let bt = json!({"device_connected": [{"Magic Mouse": {"device_minorType": "Mouse", "device_batteryLevelMain": "7 %"}}]});
        let p = pointers_of(&builtin(), &[], &bt);
        assert_eq!(p.bluetooth, [("Magic Mouse".to_string(), true, Some(7))]);
        assert_eq!(devices_of(&p).id, "pointer.bt_battery_low");
        assert_eq!(devices_of(&pointers_of(&[], &[], &json!({}))).id, "pointer.not_found");
        assert!(devices_of(&pointers_of(&builtin(), &[], &json!({}))).ok);
    }

    #[test]
    fn ignore_trackpad_needs_a_mouse() {
        let with_mouse = Pointers { trackpad: true, external: 1, bluetooth: vec![] };
        let alone = Pointers { trackpad: true, ..Default::default() };
        assert_eq!(setting_of(&json!({"USBMouseStopsTrackpad": 1}), &json!({}), &with_mouse).id, "pointer.off_with_mouse");
        assert_eq!(setting_of(&json!({}), &json!({"mouseDriverIgnoreTrackpad": true}), &with_mouse).id, "pointer.off_with_mouse");
        assert!(setting_of(&json!({"USBMouseStopsTrackpad": 1}), &json!({}), &alone).ok, "no mouse: the trackpad works");
        assert!(setting_of(&json!({"USBMouseStopsTrackpad": 0, "Clicking": 0}), &json!({}), &with_mouse).ok);
    }

    #[test]
    fn speed_extremes() {
        assert!(speed_of(&json!({"com.apple.trackpad.scaling": 1})).ok);
        assert!(speed_of(&json!({"com.apple.mouse.scaling": -1})).ok, "acceleration off is deliberate");
        assert_eq!(speed_of(&json!({"com.apple.trackpad.scaling": 0})).id, "pointer.speed_extreme");
        assert_eq!(speed_of(&json!({"com.apple.mouse.scaling": "3"})).id, "pointer.speed_extreme");
        assert!(speed_of(&json!({})).ok);
    }
}
