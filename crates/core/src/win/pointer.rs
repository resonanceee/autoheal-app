//! Category "pointer": touchpad (and mouse). The touchpad is found by its Precision Touchpad HID collection
//! (Digitizer / Touch Pad, hardware id HID_DEVICE_UP:000D_U:0005) and that collection's parent device (on the lab
//! laptop the I2C HID device). Fixes act on those device ids only: never on a keyboard or any other HID device.

use super::categories::{Part, ps_list};
use crate::winlogic::ps_items;
use super::fixes::{settings_switch, signed_in};
use super::{Ctx, exe, ps, ps_json, q};
use crate::engine::{Fix, FixOutcome, Probe};
use crate::journal::{Journal, Undo};
use crate::{Finding, Layer};
use FixOutcome::*;
use serde_json::{Value, json};

pub const RULES: &str = include_str!("../../../../rules/pointer.toml");

pub const PROBES: &[Probe<Ctx>] = &[
    Probe { name: "touchpad_device", description: "Checking the touchpad hardware is found and switched on", run: device },
    Probe { name: "touchpad_setting", description: "Checking the touchpad is turned on in Settings", run: setting },
    Probe { name: "touchpad_with_mouse", description: "Checking the touchpad stays on when a mouse is plugged in", run: with_mouse },
];

/// Quick check: the device and the Settings switch, batched (not "off with a mouse": it needs the mouse list, and the
/// steps-only rule has nothing to flag that the user can't see).
pub fn quick_parts() -> Vec<Part> {
    vec![("dev", DEVICES.into(), false), ("user", settings_script(), false)]
}

pub fn quick_of(c: &mut Ctx, v: &Value) -> Vec<Finding> {
    let mut f = device_of(c, v["dev"].clone());
    f.extend(setting_of(c, v["user"].clone()));
    f
}

pub const FIXES: &[Fix<Ctx>] = &[
    Fix { name: "scan_for_touchpad", description: "Ask Windows to look for the touchpad hardware again", run: scan },
    Fix { name: "enable_touchpad", description: "Switch the touchpad back on in Device Manager", run: enable },
    Fix { name: "enable_touchpad_driver", description: "Re-enable the touchpad driver service and restart the touchpad", run: enable_driver },
    Fix { name: "restart_touchpad", description: "Restart the touchpad device", run: restart },
    Fix { name: "turn_on_touchpad", description: "Turn the touchpad on in Windows Settings (as the signed-in user)", run: turn_on },
];

/// The touchpad's devices: Precision Touchpad collections (also non-present ones: a disabled parent leaves them
/// behind as phantoms), their parents and the parents' children, each with problem code and driver service (the
/// device's own Service property). Each property and device lookup is one call for all ids (one call each was seconds).
const DEVICES: &str = r#"function P($ids, $k) { if ($ids) { Get-PnpDeviceProperty -InstanceId $ids -KeyName $k -EA SilentlyContinue | % Data | ? { $_ } } }
function G($ids) { if ($ids) { Get-PnpDevice -InstanceId $ids -EA SilentlyContinue } }
function D($x) { $s = $x.Service
  @{id=$x.InstanceId; present=[bool]$x.Present; problem=[int]$x.Problem; class="$($x.Class)"; service=$s; start=$(if ($s) { (Get-ItemProperty "HKLM:\SYSTEM\CurrentControlSet\Services\$s" -EA SilentlyContinue).Start })} }
$cols = @(Get-PnpDevice -Class HIDClass -EA SilentlyContinue | ? { $_.HardwareID -contains 'HID_DEVICE_UP:000D_U:0005' })
$parents = @(P @($cols | % InstanceId) DEVPKEY_Device_Parent | select -Unique)
@{touchpads=@($cols | % { D $_ }); parents=@(G $parents | % { D $_ }); children=@(G @(P $parents DEVPKEY_Device_Children) | % { D $_ })}"#;

#[derive(Debug, PartialEq)]
enum Device {
    /// No working Precision Touchpad (never found, uninstalled, or hidden by the BIOS).
    Missing,
    /// Switched off in Device Manager (CM_PROB_DISABLED, 22).
    Disabled,
    /// Any other problem code, e.g. 32: its driver service is disabled.
    Problem,
    Ok,
}

/// Present touchpad devices with a problem code matching `f`.
fn with_problem(v: &Value, f: impl Fn(i64) -> bool) -> Vec<Value> {
    ["touchpads", "parents", "children"]
        .iter()
        .flat_map(|k| ps_items(&v[*k]))
        .filter(|d| d["present"] == true && f(d["problem"].as_i64().unwrap_or(0)))
        .collect()
}

fn classify(v: &Value) -> (Device, Vec<Value>) {
    let off = with_problem(v, |p| p == 22);
    if !off.is_empty() {
        return (Device::Disabled, off);
    }
    let broken = with_problem(v, |p| p != 0);
    if !broken.is_empty() {
        return (Device::Problem, broken);
    }
    if !ps_items(&v["touchpads"]).iter().any(|d| d["present"] == true) {
        return (Device::Missing, vec![]);
    }
    (Device::Ok, vec![])
}

/// A keyboard on the same device as the touchpad (some laptops have one HID device for both): never restart it.
fn shares_keyboard(v: &Value) -> bool {
    ps_items(&v["children"]).iter().any(|d| d["class"] == "Keyboard")
}

fn device(c: &mut Ctx) -> Vec<Finding> {
    device_of(c, ps_json(DEVICES).unwrap_or_default())
}

fn device_of(c: &mut Ctx, v: Value) -> Vec<Finding> {
    let (state, bad) = classify(&v);
    c.bad = json!({"devices": bad, "keyboard": shares_keyboard(&v)});
    let l = Layer::Local;
    vec![match state {
        Device::Missing => Finding::bad("pointer.no_touchpad", l, "Windows can't find a working touchpad.", v),
        Device::Disabled => Finding::bad("pointer.touchpad_disabled", l, "The touchpad is switched off in Device Manager.", v),
        Device::Problem => Finding::bad("pointer.touchpad_driver_problem", l, "The touchpad's driver is not working.", v),
        Device::Ok => Finding::ok("pointer.touchpad", l, "The touchpad hardware is found and switched on.", v),
    }]
}

const TP_URI: &str = "ms-settings:devices-touchpad";
/// Settings > Bluetooth & devices > Touchpad > "Touchpad" switch (AutomationId, never localized text).
const TP_SWITCH: &str = "SystemSettings_Input_Touch_EnableTouchPad_ToggleSwitch";
const TP_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\PrecisionTouchPad";

/// The signed-in user's Precision Touchpad settings, read from their hive so this works as SYSTEM. `Status\Enabled`
/// is what the Settings switch writes (verified on the lab laptop, not documented); `LeaveOnWithMouse` is documented
/// (Precision touchpad tuning guidelines).
fn settings_script() -> String {
    format!(
        r#"$u = (Get-CimInstance Win32_ComputerSystem).UserName
if (-not $u) {{ return @{{user=$null}} }}
$sid = ([Security.Principal.NTAccount]$u).Translate([Security.Principal.SecurityIdentifier]).Value
@{{user=$u; enabled=(Get-ItemProperty "Registry::HKU\$sid\{TP_KEY}\Status" -EA SilentlyContinue).Enabled; leave_on_with_mouse=(Get-ItemProperty "Registry::HKU\$sid\{TP_KEY}" -EA SilentlyContinue).LeaveOnWithMouse}}"#
    )
}

fn user_settings() -> Value {
    ps_json(&settings_script()).unwrap_or_default()
}

fn setting(c: &mut Ctx) -> Vec<Finding> {
    setting_of(c, user_settings())
}

fn setting_of(c: &mut Ctx, v: Value) -> Vec<Finding> {
    c.bad = v.clone();
    if v["enabled"] == 0 {
        vec![Finding::bad("pointer.touchpad_off", Layer::Local, "The touchpad is turned off in Windows Settings.", v)]
    } else {
        vec![Finding::ok("pointer.touchpad_on", Layer::Local, "The touchpad is turned on in Windows Settings.", v)]
    }
}

fn with_mouse(c: &mut Ctx) -> Vec<Finding> {
    let v = user_settings();
    // Mice Windows counts as external: present HID mice that aren't the touchpad's own mouse collection.
    let mice = ps_list(
        r"function P($id, $k) { (Get-PnpDeviceProperty -InstanceId $id -KeyName $k -EA SilentlyContinue).Data }
$tp = @(Get-PnpDevice -Class HIDClass -EA SilentlyContinue | ? { $_.HardwareID -contains 'HID_DEVICE_UP:000D_U:0005' } | % { P $_.InstanceId DEVPKEY_Device_Parent })
Get-PnpDevice -Class Mouse -PresentOnly -EA SilentlyContinue | ? { (P $_.InstanceId DEVPKEY_Device_Service) -eq 'mouhid' -and $tp -notcontains (P $_.InstanceId DEVPKEY_Device_Parent) } | % InstanceId",
    );
    let ev = json!({"leave_on_with_mouse": v["leave_on_with_mouse"], "mice": mice});
    c.bad = ev.clone();
    if v["leave_on_with_mouse"] == 0 && !mice.is_empty() {
        vec![Finding::bad("pointer.off_with_mouse", Layer::Local, "The touchpad switches itself off while a mouse is connected.", ev)]
    } else {
        vec![Finding::ok("pointer.with_mouse", Layer::Local, "No mouse is switching the touchpad off.", ev)]
    }
}

/// Journal first; a journal we can't write means we don't touch the machine.
fn record(j: &mut Journal, fix: &str, undo: Undo) -> Result<(), FixOutcome> {
    j.record(fix, undo).map(|_| ()).map_err(|e| Failed(format!("Could not save the undo record, so nothing was changed ({e}).")))
}

/// Device ids the device probe flagged; they are touchpad devices by construction.
fn flagged(c: &Ctx) -> Vec<String> {
    c.bad["devices"].as_array().into_iter().flatten().filter_map(|d| d["id"].as_str().map(String::from)).collect()
}

fn wait(secs: u64) {
    std::thread::sleep(std::time::Duration::from_secs(secs));
}

fn scan(_: &mut Ctx, _: &mut Journal) -> FixOutcome {
    // Nothing to undo: a rescan only adds back hardware that is really there.
    match exe("pnputil.exe", &["/scan-devices"]) {
        0 => {
            wait(8);
            Applied("Asked Windows to look for the touchpad again.".into())
        }
        code => Failed(format!("Hardware scan failed (code {code}).")),
    }
}

fn enable(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let ids: Vec<String> = flagged(c).iter().map(|i| q(i)).collect();
    if ids.is_empty() {
        return Skipped("No switched-off touchpad hardware.".into());
    }
    let list = ids.join(",");
    if let Err(e) = record(j, "enable_touchpad", Undo::Ps { script: format!("Disable-PnpDevice -InstanceId {list} -Confirm:$false") }) {
        return e;
    }
    match ps(&format!("Enable-PnpDevice -InstanceId {list} -Confirm:$false; Start-Sleep 5")) {
        Ok(_) => Applied("Switched the touchpad back on.".into()),
        Err(e) => Failed(format!("Switching the touchpad on failed: {e}")),
    }
}

/// Restarts the flagged touchpad devices; refuses when the touchpad's device also carries a keyboard.
fn restart_flagged(c: &Ctx) -> FixOutcome {
    if c.bad["keyboard"] == true {
        return Skipped("The touchpad shares its hardware with the keyboard, so Autoheal leaves it alone.".into());
    }
    let ids = flagged(c);
    if ids.is_empty() {
        return Skipped("No touchpad hardware with a problem.".into());
    }
    for id in &ids {
        match exe("pnputil.exe", &["/restart-device", id]) {
            0 => {}
            3010 => return NeedsReboot("The touchpad will work again after a restart.".into()),
            code => return Failed(format!("Restarting the touchpad failed (code {code}).")),
        }
    }
    wait(5);
    Applied("Restarted the touchpad.".into())
}

fn enable_driver(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    // 4 = SERVICE_DISABLED
    let devices = c.bad["devices"].as_array().cloned().unwrap_or_default();
    let Some(svc) = devices.iter().filter(|d| d["start"] == 4).find_map(|d| d["service"].as_str()) else {
        return Skipped("The touchpad driver service is not disabled.".into());
    };
    if c.bad["keyboard"] == true {
        return Skipped("The touchpad shares its hardware with the keyboard, so Autoheal leaves it alone.".into());
    }
    let key = format!(r"HKLM:\SYSTEM\CurrentControlSet\Services\{svc}");
    if let Err(e) = record(j, "enable_touchpad_driver", Undo::Ps { script: format!("Set-ItemProperty {} -Name Start -Value 4", q(&key)) }) {
        return e;
    }
    // 3 = SERVICE_DEMAND_START, the normal value for a PnP device driver.
    if let Err(e) = ps(&format!("Set-ItemProperty {} -Name Start -Value 3", q(&key))) {
        return Failed(format!("Re-enabling the touchpad driver failed: {e}"));
    }
    match restart_flagged(c) {
        Applied(_) => Applied("Turned the touchpad driver back on.".into()),
        Failed(_) => NeedsReboot("Turned the touchpad driver back on; it starts after a restart.".into()),
        other => other,
    }
}

fn restart(c: &mut Ctx, _: &mut Journal) -> FixOutcome {
    restart_flagged(c)
}

fn turn_on(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    if c.bad["enabled"] != 0 {
        return Skipped("The touchpad is already turned on in Settings.".into());
    }
    if !signed_in() {
        return Skipped("Nobody is signed in to Windows, so the touchpad can't be turned on for you.".into());
    }
    if let Err(e) = record(j, "turn_on_touchpad", Undo::Ps { script: settings_switch(TP_URI, TP_SWITCH, false) }) {
        return e;
    }
    if let Err(e) = ps(&settings_switch(TP_URI, TP_SWITCH, true)) {
        return Failed(format!("Turning the touchpad on failed: {e}"));
    }
    for _ in 0..10 {
        if user_settings()["enabled"] == 1 {
            return Applied("Turned the touchpad back on.".into());
        }
        wait(1);
    }
    Failed("Tried to turn the touchpad on, but Windows still has it off.".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dev(id: &str, present: bool, problem: i64) -> Value {
        json!({"id": id, "present": present, "problem": problem, "class": "HIDClass"})
    }

    #[test]
    fn classifies_touchpad_states() {
        let ok = json!({"touchpads": [dev("COL02", true, 0)], "parents": [dev("I2C", true, 0)], "children": [dev("COL02", true, 0)]});
        assert_eq!(classify(&ok).0, Device::Ok);
        // Disabled parent: its collections stay behind as phantoms (45 = CM_PROB_PHANTOM, ignored).
        let off = json!({"touchpads": [dev("COL02", false, 45)], "parents": [dev("I2C", true, 22)], "children": []});
        let (s, bad) = classify(&off);
        assert_eq!((s, bad[0]["id"].as_str()), (Device::Disabled, Some("I2C")));
        let svc = json!({"touchpads": [dev("COL02", false, 45)], "parents": [dev("I2C", true, 32)], "children": []});
        assert_eq!(classify(&svc).0, Device::Problem);
        assert_eq!(classify(&json!({"touchpads": [], "parents": [], "children": []})).0, Device::Missing);
        assert_eq!(classify(&json!({"touchpads": [dev("COL02", false, 45)], "parents": [], "children": []})).0, Device::Missing);
    }

    #[test]
    fn quick_judges_read_the_batched_values() {
        let mut c = Ctx::new(None, Default::default());
        assert_eq!(setting_of(&mut c, json!({"user": "PC\\me", "enabled": 0}))[0].id, "pointer.touchpad_off");
        assert!(setting_of(&mut c, json!({"user": "PC\\me", "enabled": 1}))[0].ok && setting_of(&mut c, json!({"user": null}))[0].ok);
        let off = json!({"touchpads": [dev("COL02", false, 45)], "parents": [dev("I2C", true, 22)], "children": []});
        assert_eq!(device_of(&mut c, off)[0].id, "pointer.touchpad_disabled");
    }

    /// Device lists in every shape PowerShell 5.1 gives them: nothing as null, {} or [], one device unrolled.
    #[test]
    fn device_lists_take_every_powershell_shape() {
        for nothing in [json!({}), Value::Null, json!([])] {
            assert_eq!(classify(&json!({"touchpads": nothing, "parents": nothing, "children": nothing})).0, Device::Missing);
            assert_eq!(classify(&nothing).0, Device::Missing);
        }
        let one = json!({"touchpads": dev("COL02", false, 45), "parents": dev("I2C", true, 22), "children": {"id": "KBD", "present": true, "problem": 0, "class": "Keyboard"}});
        assert_eq!(classify(&one).0, Device::Disabled, "one parent, unrolled");
        assert!(shares_keyboard(&one));
        assert_eq!(classify(&json!({"touchpads": [dev("COL02", true, 0), dev("COL03", true, 0)], "parents": dev("I2C", true, 0)})).0, Device::Ok);
        let mut c = Ctx::new(None, Default::default());
        assert!(setting_of(&mut c, crate::winlogic::ps_clean(json!({"user": "PC\\me", "enabled": {}})))[0].ok, "no Enabled value is not off");
    }

    #[test]
    fn keyboard_on_touchpad_device_is_detected() {
        let v = json!({"children": [dev("COL01", true, 0), {"id": "KBD", "present": true, "problem": 0, "class": "Keyboard"}]});
        assert!(shares_keyboard(&v));
        assert!(!shares_keyboard(&json!({"children": [dev("COL01", true, 0)]})));
    }
}
