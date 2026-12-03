//! Category "driver": driver health of the devices the engine knows (sound, Bluetooth adapter, touchpad, camera,
//! display adapters; the WiFi device is only reported, the internet repair owns it). Detects a device problem code
//! (and whether its driver changed recently) and Windows' generic fallback driver bound while the maker's driver is in
//! the driver store. Fixes work offline from the driver store: restart the device, roll back to the previous version
//! of its driver, or put the maker's driver back. A driver is always installed on one device by exact INF + version
//! (SetupDiBuildDriverInfoList + DiInstallDevice, documented SetupAPI), and the journal keeps the exact INF + version
//! to put back. Network devices are never changed here. A device switched off in Device Manager (problem 22) is no
//! driver fault and often the user's choice (a laptop's graphics card off for battery life): it is only named and
//! offered (`driver.disabled`, asks first), and `enable_device` switches on exactly the device that question named.
//!
//! HOOK(ai-tier, online only): "a newer driver is available from the maker" needs the internet and the maker's site.
//! The rules never download anything; the AI agent may tell the user where to look (see the fix prompt in
//! crates/agent/src/agent.rs). A future online check would go in a probe after `driver_recent`.

use super::categories::Part;
use super::{Ctx, exe, ps, ps_json, q};
use crate::engine::{Fix, FixOutcome, Probe};
use crate::journal::{Journal, Undo};
use crate::winlogic::{self, Candidate, Dev};
use crate::{Finding, Layer};
use FixOutcome::*;
use serde_json::{Value, json};
use windows::Win32::Devices::DeviceAndDriverInstallation::*;
use windows::core::BOOL;
use windows::core::HSTRING;

pub const RULES: &str = include_str!("../../../../rules/driver.toml");

pub const PROBES: &[Probe<Ctx>] = &[
    Probe { name: "driver_problems", description: "Checking the computer's devices for driver problems", run: problems },
    Probe { name: "driver_generic", description: "Checking devices use their maker's driver", run: generic },
    Probe { name: "driver_recent", description: "Checking which drivers changed recently", run: recent },
];

/// Quick check: problem codes only (the generic-driver probe reads every device's driver list: seconds).
pub fn quick_parts() -> Vec<Part> {
    vec![("devices", devices_script(false), false)]
}

pub fn quick_of(c: &mut Ctx, v: &Value) -> Vec<Finding> {
    problems_of(c, parse_devices(&v["devices"]))
}

pub const FIXES: &[Fix<Ctx>] = &[
    Fix { name: "restart_problem_device", description: "Restart the device that has a driver problem", run: restart },
    Fix { name: "rollback_driver", description: "Go back to the previous version of a device's driver from the driver store (undoable)", run: rollback },
    Fix { name: "use_vendor_driver", description: "Put the device maker's driver back in place of Windows' generic one (undoable)", run: use_vendor },
    Fix { name: "enable_device", description: "Switch the device back on in Device Manager (undoable)", run: enable_device },
];

/// Present devices of the kinds the engine knows, with their driver (`$all` false: driver details only for devices
/// with a problem code, which keeps the quick check fast). Dates as unix seconds.
const DEVICES: &str = r#"function T($d) { if ($d) { ([DateTimeOffset]$d).ToUnixTimeSeconds() } }
$wifi = @(Get-NetAdapter -EA SilentlyContinue | ? { $_.NdisPhysicalMedium -eq 9 -and $_.HardwareInterface } | % PnPDeviceID)
$devs = @(Get-PnpDevice -PresentOnly -Class MEDIA,Camera,Image,Display,Bluetooth,Net,HIDClass -EA SilentlyContinue)
$tp = @($devs | ? { $_.HardwareID -contains 'HID_DEVICE_UP:000D_U:0005' } | % { (Get-PnpDeviceProperty -InstanceId $_.InstanceId -KeyName DEVPKEY_Device_Parent -EA SilentlyContinue).Data })
$kinds = @{MEDIA='audio'; Camera='camera'; Image='camera'; Display='display'; Bluetooth='bluetooth'; Net='wifi'}
@{d=@($devs | ? { $kinds.ContainsKey("$($_.Class)") -or $tp -contains $_.InstanceId } | % {
  $k = if ($tp -contains $_.InstanceId) { 'touchpad' } else { $kinds["$($_.Class)"] }
  if (($k -eq 'wifi' -and $wifi -notcontains $_.InstanceId) -or ($k -eq 'bluetooth' -and $_.InstanceId -match '^(BTH|SWD\\)')) { return }
  $p = @{}; if ($all -or $_.Problem) { Get-PnpDeviceProperty -InstanceId $_.InstanceId -KeyName DEVPKEY_Device_DriverInfPath,DEVPKEY_Device_DriverVersion,DEVPKEY_Device_DriverProvider,DEVPKEY_Device_InstallDate,DEVPKEY_Device_FirstInstallDate -EA SilentlyContinue | % { $p[$_.KeyName] = $_.Data } }
  @{id=$_.InstanceId; name="$($_.FriendlyName)"; kind=$k; problem=[int]$_.Problem; inf="$($p['DEVPKEY_Device_DriverInfPath'])".ToLower(); version="$($p['DEVPKEY_Device_DriverVersion'])"; provider="$($p['DEVPKEY_Device_DriverProvider'])"
    installed=T $p['DEVPKEY_Device_InstallDate']; first=T $p['DEVPKEY_Device_FirstInstallDate']} })}"#;

fn devices_script(all: bool) -> String {
    format!("$all = ${all}\n{DEVICES}")
}

/// `{d: [...]}` from DEVICES; a device that doesn't parse is left out, not the whole list.
fn parse_devices(v: &Value) -> Vec<Dev> {
    crate::winlogic::ps_items(&v["d"]).into_iter().filter_map(|d| serde_json::from_value(d).ok()).collect()
}

pub(crate) fn read_devices(all: bool) -> Vec<Dev> {
    parse_devices(&ps_json(&devices_script(all)).unwrap_or_default())
}

/// Every known device with its driver details.
pub fn devices() -> Vec<Dev> {
    read_devices(true)
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

pub(crate) fn dev_json(d: &Dev) -> Value {
    json!({"id": d.id, "name": d.name, "kind": d.kind, "problem": d.problem, "inf": d.inf, "version": d.version, "provider": d.provider})
}

fn problems(c: &mut Ctx) -> Vec<Finding> {
    problems_of(c, read_devices(false))
}

/// A real driver fault comes first; a device switched off in Device Manager after it (one per question, so a yes
/// switches on only the device it named).
fn problems_of(c: &mut Ctx, devs: Vec<Dev>) -> Vec<Finding> {
    let l = Layer::Local;
    let off = switched_off(&winlogic::disabled(&devs));
    let mut out = match winlogic::driver_problem(&devs, now()) {
        None => {
            c.bad = json!({"devices": []});
            vec![Finding::ok("driver.devices", l, "No device reports a driver problem.", json!({"devices": devs.iter().map(dev_json).collect::<Vec<_>>()}))]
        }
        Some((id, bad)) => {
            let ev = json!({"devices": bad.iter().map(dev_json).collect::<Vec<_>>()});
            c.bad = ev.clone();
            let names = bad.iter().map(|d| d.name.as_str()).collect::<Vec<_>>().join(", ");
            vec![match id {
                "driver.recent_broken" => Finding::bad("driver.recent_broken", l, &format!("A recently updated driver is not working: {names}."), ev),
                "driver.wifi_problem" => Finding::bad("driver.wifi_problem", l, &format!("The WiFi driver is not working: {names}."), ev),
                _ => Finding::bad("driver.problem", l, &format!("A device's driver is not working: {names}."), ev),
            }]
        }
    };
    if let Some(ev) = off {
        c.bad["disabled"] = ev["disabled"].clone();
        let name = ev["name"].as_str().unwrap_or("").to_string();
        out.push(Finding::bad("driver.disabled", l, &format!("{name} is switched off in Device Manager."), ev));
    }
    out
}

/// Evidence of the first device in `off` (`winlogic::disabled`): its name (the rule's `{name}`) and the one device
/// `enable_device` may switch on. Also the slow rules' and the health sweep's.
// shortcut: one device per question; a second one switched off is asked about after the first is answered.
pub(crate) fn switched_off(off: &[Dev]) -> Option<Value> {
    let d = off.first()?;
    Some(json!({"name": d.name, "disabled": [dev_json(d)]}))
}

fn generic(c: &mut Ctx) -> Vec<Finding> {
    let found: Vec<Value> = devices()
        .iter()
        .filter(|d| winlogic::is_generic(d))
        .filter_map(|d| {
            let cands = candidates(&d.id).ok()?;
            let v = winlogic::vendor_driver(&cands)?;
            Some(json!({"id": d.id, "name": d.name, "inf": d.inf, "version": d.version, "vendor_inf": v.inf, "vendor_version": v.version, "vendor": v.provider}))
        })
        .collect();
    c.bad = json!({"devices": found});
    if found.is_empty() {
        vec![Finding::ok("driver.vendor", Layer::Local, "Devices use their maker's driver where one is available.", c.bad.clone())]
    } else {
        vec![Finding::bad("driver.generic", Layer::Local, "A device runs on Windows' basic driver although its maker's driver is on this computer.", c.bad.clone())]
    }
}

/// Never a fault by itself (Windows Update replaces drivers all the time): evidence for the AI agent, which can roll a
/// driver back with the `rollback_driver` tool when the user says a device misbehaves since then.
fn recent(_: &mut Ctx) -> Vec<Finding> {
    let n = now();
    let changed: Vec<Value> = devices().iter().filter(|d| d.kind != "wifi" && d.changed_within(n, winlogic::DRIVER_RECENT_DAYS)).map(dev_json).collect();
    vec![Finding::ok("driver.recent_changes", Layer::Local, &format!("{} device drivers changed in the last {} days.", changed.len(), winlogic::DRIVER_RECENT_DAYS), json!({"devices": changed}))]
}

// ---------- SetupAPI: list and install drivers for one device ----------

struct Set(HDEVINFO);
impl Drop for Set {
    fn drop(&mut self) {
        unsafe {
            let _ = SetupDiDestroyDeviceInfoList(self.0);
        }
    }
}

fn wstr(w: &[u16]) -> String {
    String::from_utf16_lossy(&w[..w.iter().position(|c| *c == 0).unwrap_or(w.len())])
}

/// The device's compatible driver list (every matching driver in the driver store, also hidden ones), with each
/// entry's SP_DRVINFO_DATA, which DiInstallDevice needs to install exactly that one.
fn driver_list(device: &str) -> Result<(Set, SP_DEVINFO_DATA, Vec<(Candidate, SP_DRVINFO_DATA_V2_W)>), String> {
    unsafe {
        let set = Set(SetupDiCreateDeviceInfoList(None, None).map_err(|e| e.to_string())?);
        let mut d = SP_DEVINFO_DATA { cbSize: size_of::<SP_DEVINFO_DATA>() as u32, ..Default::default() };
        SetupDiOpenDeviceInfoW(set.0, &HSTRING::from(device), None, 0, Some(&mut d)).map_err(|e| format!("device {device}: {e}"))?;
        let mut p: SP_DEVINSTALL_PARAMS_W = std::mem::zeroed();
        p.cbSize = size_of::<SP_DEVINSTALL_PARAMS_W>() as u32;
        if SetupDiGetDeviceInstallParamsW(set.0, Some(&d), &mut p).is_ok() {
            // Documented: needed to list every driver file for a PnP device, not just the ones Device Manager offers.
            p.FlagsEx |= DI_FLAGSEX_ALLOWEXCLUDEDDRVS;
            let _ = SetupDiSetDeviceInstallParamsW(set.0, Some(&d), &p);
        }
        SetupDiBuildDriverInfoList(set.0, Some(&mut d), SPDIT_COMPATDRIVER).map_err(|e| e.to_string())?;
        let mut out = vec![];
        for i in 0.. {
            let mut di = SP_DRVINFO_DATA_V2_W { cbSize: size_of::<SP_DRVINFO_DATA_V2_W>() as u32, ..std::mem::zeroed() };
            if SetupDiEnumDriverInfoW(set.0, Some(&d), SPDIT_COMPATDRIVER, i, &mut di).is_err() {
                break;
            }
            // Fixed fields only: a buffer the size of the struct is enough (the call then reports a too-small buffer
            // for the variable hardware id list, but has filled InfFileName).
            let mut det: SP_DRVINFO_DETAIL_DATA_W = std::mem::zeroed();
            det.cbSize = size_of::<SP_DRVINFO_DETAIL_DATA_W>() as u32;
            let _ = SetupDiGetDriverInfoDetailW(set.0, Some(&d), &di, Some(&mut det), size_of::<SP_DRVINFO_DETAIL_DATA_W>() as u32, None);
            let path = wstr(&det.InfFileName);
            let inf = path.rsplit('\\').next().unwrap_or("").to_ascii_lowercase();
            if inf.is_empty() {
                continue;
            }
            let c = Candidate { inf, version: winlogic::version_str(di.DriverVersion), provider: wstr(&di.ProviderName), description: wstr(&di.Description) };
            out.push((c, di));
        }
        Ok((set, d, out))
    }
}

pub fn candidates(device: &str) -> Result<Vec<Candidate>, String> {
    driver_list(device).map(|(_, _, l)| l.into_iter().map(|(c, _)| c).collect())
}

/// Installs exactly `inf` at `version` on `device` (also the journal's undo). Ok(true) = a restart finishes it.
pub fn install(device: &str, inf: &str, version: &str) -> Result<bool, String> {
    let (set, d, list) = driver_list(device)?;
    let Some((_, di)) = list.iter().find(|(c, _)| c.inf.eq_ignore_ascii_case(inf) && winlogic::version_key(&c.version) == winlogic::version_key(version)) else {
        return Err(format!("driver {inf} {version} is not in the driver store"));
    };
    let mut reboot = BOOL(0);
    unsafe { DiInstallDevice(None, set.0, &d, Some(di), DIINSTALLDEVICE_FLAGS(0), Some(&mut reboot)) }.map_err(|e| e.to_string())?;
    Ok(reboot.as_bool())
}

/// The journal's undo: `install`, after putting the saved copy back into the driver store if Windows dropped it.
pub fn restore(device: &str, inf: &str, version: &str) -> Result<(), String> {
    install(device, inf, version).map(|_| ()).or_else(|e| {
        let dir = crate::data_dir().join("driver-backup").join(inf.trim_end_matches(".inf"));
        if !dir.is_dir() {
            return Err(e);
        }
        exe("pnputil.exe", &["/add-driver", &format!("{}\\*.inf", dir.display())]);
        let saved = candidates(device)?.into_iter().find(|c| c.inf.starts_with("oem") && winlogic::version_key(&c.version) == winlogic::version_key(version));
        // Re-added packages may get a new oemNN number: match the saved copy by version.
        let c = saved.ok_or(e)?;
        install(device, &c.inf, &c.version).map(|_| ())
    })
}

/// Copies a third-party driver package out of the driver store before it is replaced (inbox drivers stay in Windows).
/// Kept apart from the WiFi vault (`drivers\`), whose contents the WiFi repair installs.
fn backup(inf: &str) -> Result<(), String> {
    if !inf.starts_with("oem") {
        return Ok(());
    }
    let dir = crate::data_dir().join("driver-backup").join(inf.trim_end_matches(".inf"));
    let _ = std::fs::create_dir_all(&dir);
    let code = exe("pnputil.exe", &["/export-driver", inf, &dir.to_string_lossy()]);
    let saved = std::fs::read_dir(&dir).into_iter().flatten().flatten().any(|e| e.path().extension().is_some_and(|x| x.eq_ignore_ascii_case("inf")));
    if code == 0 && saved { Ok(()) } else { Err(format!("could not save a copy of the current driver (pnputil exit {code})")) }
}

// ---------- fixes ----------

fn record(j: &mut Journal, fix: &str, undo: Undo) -> Result<(), FixOutcome> {
    j.record(fix, undo).map(|_| ()).map_err(|e| Failed(format!("Could not save the undo record, so nothing was changed ({e}).")))
}

fn flagged(c: &Ctx) -> Vec<Value> {
    c.bad["devices"].as_array().cloned().unwrap_or_default()
}

/// Network devices are never changed from here: the WiFi driver belongs to the internet repair, Ethernet may carry
/// the only connection.
fn changeable(d: &Value) -> bool {
    !matches!(d["kind"].as_str(), Some("wifi") | None)
}

fn restart(c: &mut Ctx, _: &mut Journal) -> FixOutcome {
    let devs: Vec<Value> = flagged(c).into_iter().filter(changeable).collect();
    if devs.is_empty() {
        return Skipped("No device with a driver problem that Autoheal may restart.".into());
    }
    for d in &devs {
        // Nothing to undo: a restart changes no setting.
        match exe("pnputil.exe", &["/restart-device", d["id"].as_str().unwrap_or("")]) {
            0 => {}
            3010 => return NeedsReboot("The device will work again after a restart.".into()),
            code => return Failed(format!("Restarting the device failed (code {code}).")),
        }
    }
    std::thread::sleep(std::time::Duration::from_secs(5));
    Applied(format!("Restarted {}.", devs.iter().filter_map(|d| d["name"].as_str()).collect::<Vec<_>>().join(", ")))
}

/// Switches on the device the user said yes to (`c.bad.disabled`), if it is still switched off and not a network
/// device; the journal's undo switches it off again. Also the slow rules' and the health sweep's.
pub(crate) fn enable_device(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let asked: Vec<String> = c.bad["disabled"].as_array().into_iter().flatten().filter(|d| changeable(d)).filter_map(|d| d["id"].as_str().map(String::from)).collect();
    let now_off = |ids: &[String]| -> Vec<Dev> { winlogic::disabled(&read_devices(false)).into_iter().filter(|d| ids.contains(&d.id)).collect() };
    let devs = now_off(&asked);
    if devs.is_empty() {
        return Skipped("No device is switched off in Device Manager.".into());
    }
    let ids = devs.iter().map(|d| q(&d.id)).collect::<Vec<_>>().join(",");
    let names: Vec<String> = devs.iter().map(|d| d.name.clone()).collect();
    if let Err(e) = record(j, "enable_device", Undo::Ps { script: format!("Disable-PnpDevice -InstanceId {ids} -Confirm:$false") }) {
        return e;
    }
    if let Err(e) = ps(&format!("Enable-PnpDevice -InstanceId {ids} -Confirm:$false; Start-Sleep 3")) {
        return Failed(format!("Switching the device on failed: {e}"));
    }
    let names = crate::browsers::and(&names);
    if !now_off(&asked).is_empty() {
        return Failed(format!("{names} is still switched off."));
    }
    Applied(format!("Switched {names} back on."))
}

/// Installs `to` on the device, journaling `from` (the driver it has now) first.
fn swap(j: &mut Journal, fix: &str, id: &str, from: (&str, &str), to: &Candidate) -> Result<bool, FixOutcome> {
    backup(from.0).map_err(|e| Failed(format!("Nothing was changed: {e}.")))?;
    record(j, fix, Undo::Driver { device: id.into(), inf: from.0.into(), version: from.1.into() })?;
    install(id, &to.inf, &to.version).map_err(|e| Failed(format!("Installing the other driver failed: {e}")))
}

/// Rolls back one device to the previous version of its driver; also the AI agent's `rollback_driver` (with `device`).
pub fn rollback_device(j: &mut Journal, d: &Value) -> FixOutcome {
    let name = d["name"].as_str().unwrap_or("the device").to_string();
    if !changeable(d) {
        return Skipped(format!("Autoheal does not change the driver of {name} (a network device)."));
    }
    let cur: Dev = serde_json::from_value(d.clone()).unwrap_or_default();
    let cands = match candidates(&cur.id) {
        Ok(c) => c,
        Err(e) => return Failed(format!("Could not read the drivers for {name}: {e}")),
    };
    let Some(prev) = winlogic::previous(&cands, &cur) else {
        return Skipped(format!("No older driver for {name} is saved on this computer."));
    };
    match swap(j, "rollback_driver", &cur.id, (&cur.inf, &cur.version), prev) {
        Ok(true) => NeedsReboot(format!("Went back to the previous driver of {name} (version {}); it starts after a restart.", prev.version)),
        Ok(false) => Applied(format!("Went back to the previous driver of {name} (version {} instead of {}).", prev.version, cur.version)),
        Err(e) => e,
    }
}

fn rollback(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let devs: Vec<Value> = flagged(c).into_iter().filter(changeable).collect();
    let Some(d) = devs.first() else { return Skipped("No device whose driver Autoheal may roll back.".into()) };
    rollback_device(j, d)
}

fn use_vendor(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let Some(d) = flagged(c).into_iter().find(|d| d["vendor_inf"].is_string()) else {
        return Skipped("No device runs on Windows' basic driver.".into());
    };
    let name = d["name"].as_str().unwrap_or("the device").to_string();
    let to = Candidate {
        inf: d["vendor_inf"].as_str().unwrap_or("").into(),
        version: d["vendor_version"].as_str().unwrap_or("").into(),
        provider: d["vendor"].as_str().unwrap_or("").into(),
        description: String::new(),
    };
    let from = (d["inf"].as_str().unwrap_or("").to_string(), d["version"].as_str().unwrap_or("").to_string());
    // Display or sound devices by construction (winlogic::is_generic), never network ones.
    match swap(j, "use_vendor_driver", d["id"].as_str().unwrap_or(""), (&from.0, &from.1), &to) {
        Ok(true) => NeedsReboot(format!("Put the maker's driver back for {name}; it starts after a restart.")),
        Ok(false) => Applied(format!("Put the maker's driver ({}) back for {name}.", to.provider)),
        Err(e) => e,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::winlogic::ps_clean;

    /// DEVICES output in every shape PowerShell 5.1 gives it. A device without a problem has no driver details, and its
    /// dates come from a function that printed nothing: {} in 5.1, which used to fail the whole list.
    #[test]
    fn devices_take_every_powershell_shape() {
        let ok = json!({"id": "HDAUDIO\\A", "name": "Realtek", "kind": "audio", "problem": 0, "inf": "", "version": "", "provider": "", "installed": {}, "first": {}});
        let bad = json!({"id": "USB\\CAM", "name": "Webcam", "kind": "camera", "problem": 10, "inf": "oem1.inf", "version": "1.0", "provider": "X", "installed": 1, "first": 1});
        for nothing in [json!({}), Value::Null, json!([])] {
            assert!(parse_devices(&ps_clean(json!({"d": nothing}))).is_empty());
            assert!(parse_devices(&nothing).is_empty());
        }
        assert_eq!(parse_devices(&ps_clean(json!({"d": bad}))).len(), 1, "one device, unrolled");
        assert_eq!(parse_devices(&ps_clean(json!({"d": [ok, bad]}))).len(), 2);
        let mut c = Ctx::new(None, Default::default());
        assert_eq!(quick_of(&mut c, &ps_clean(json!({"devices": {"d": [ok, bad]}})))[0].id, "driver.problem");
        assert!(quick_of(&mut c, &Value::Null)[0].ok);
    }
}
