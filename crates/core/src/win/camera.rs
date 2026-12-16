//! Category "camera": the built-in or USB camera (device classes Camera and Image). Probes in order: the device
//! (missing / switched off / driver problem), the Windows camera privacy switches (read from the consent registry
//! values the switches write, so this works as SYSTEM; flipped through the real Settings switches by AutomationId, like
//! the microphone ones), and an app that is using the camera right now (what Settings shows as "in use").

use super::categories::{Part, ps_list};
use super::fixes::{settings_switch, signed_in};
use super::slow::{for_requester, valid_sid};
use super::{Ctx, browser, driver, exe, ps, ps_json, q};
use crate::browsers::{Media, Verdict};
use crate::engine::{Fix, FixOutcome, Probe};
use crate::journal::{Journal, Undo};
use crate::winlogic;
use crate::{Finding, Layer, NeedsUser};
use FixOutcome::*;
use serde_json::{Value, json};

pub const RULES: &str = include_str!("../../../../rules/camera.toml");

pub const PROBES: &[Probe<Ctx>] = &[
    Probe { name: "camera_device", description: "Checking the camera is found and switched on", run: device },
    Probe { name: "camera_privacy", description: "Checking Windows lets apps use the camera", run: privacy },
    Probe { name: "browser_camera", description: "Checking web browsers let video-call websites use the camera", run: browsers },
    Probe { name: "camera_in_use", description: "Checking whether another app is using the camera", run: in_use },
];

/// Quick check: the device, the privacy switches and the browsers, batched (the browsers' files read directly). Not
/// "in use": normal during a call.
pub fn quick_parts() -> Vec<Part> {
    vec![("dev", DEVICES.into(), true), ("consent", consent_script(), false), ("browser", browser::script(Media::Camera), false)]
}

pub fn quick_of(c: &mut Ctx, v: &Value) -> Vec<Finding> {
    let mut f = device_of(c, winlogic::ps_items(&v["dev"]));
    f.extend(privacy_of(c, v["consent"].clone()));
    f.extend(browsers_of(c, &v["browser"]));
    f
}

fn browsers(c: &mut Ctx) -> Vec<Finding> {
    browsers_of(c, &browser::read(Media::Camera))
}

/// One finding: the browser-wide block first, then a blocked call site, then a policy (report only).
fn browsers_of(c: &mut Ctx, v: &Value) -> Vec<Finding> {
    let (verdict, ev) = browser::check_of(v, Media::Camera, None).verdict();
    c.bad = ev.clone();
    let (b, s, l) = (ev["browser"].as_str().unwrap_or("").to_string(), ev["site"].as_str().unwrap_or("").to_string(), Layer::Local);
    vec![match verdict {
        Verdict::AllSites => Finding::bad("camera.browser_camera_off_for_all_sites", l, &format!("{b} is set to block the camera for every website."), ev),
        Verdict::Site => Finding::bad("camera.site_camera_blocked", l, &format!("{b} blocks the camera for {s}."), ev),
        Verdict::Policy => Finding::bad("camera.browser_camera_policy", l, &format!("A policy on this computer stops {b} from using the camera."), ev),
        Verdict::Ok => Finding::ok("camera.browser_camera", l, "No web browser blocks the camera for video-call websites.", ev),
    }]
}

fn unblock_site_camera(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    browser::unblock(&c.answers, j, Media::Camera, "unblock_site_camera", None, None)
}

pub const FIXES: &[Fix<Ctx>] = &[
    Fix { name: "scan_for_camera", description: "Ask Windows to look for the camera again", run: scan },
    Fix { name: "enable_camera", description: "Switch the camera back on in Device Manager", run: enable },
    Fix { name: "restart_camera", description: "Restart the camera device", run: restart },
    Fix { name: "rollback_driver", description: "Go back to the previous version of the camera's driver (undoable)", run: rollback },
    Fix { name: "allow_camera", description: "Allow apps to use the camera (Windows privacy settings, as the signed-in user)", run: allow },
    Fix { name: "close_camera_app", description: "Close the app that is holding the camera (asks first)", run: close_app },
    Fix { name: "unblock_site_camera", description: "Remove a web browser's block on the camera for video-call websites (asks before closing the browser)", run: unblock_site_camera },
];

/// Camera devices (also with a problem code), with their driver for the rollback fix.
const DEVICES: &str = r#"Get-PnpDevice -Class Camera,Image -EA SilentlyContinue | ? Present | % {
  $p = @{}; Get-PnpDeviceProperty -InstanceId $_.InstanceId -KeyName DEVPKEY_Device_DriverInfPath,DEVPKEY_Device_DriverVersion,DEVPKEY_Device_DriverProvider -EA SilentlyContinue | % { $p[$_.KeyName] = $_.Data }
  @{id=$_.InstanceId; name="$($_.FriendlyName)"; kind='camera'; problem=[int]$_.Problem; inf="$($p['DEVPKEY_Device_DriverInfPath'])".ToLower(); version="$($p['DEVPKEY_Device_DriverVersion'])"; provider="$($p['DEVPKEY_Device_DriverProvider'])"} }"#;

fn device(c: &mut Ctx) -> Vec<Finding> {
    device_of(c, ps_list(DEVICES))
}

fn device_of(c: &mut Ctx, l: Vec<Value>) -> Vec<Finding> {
    let code = |d: &Value| d["problem"].as_i64().unwrap_or(0);
    let off: Vec<Value> = l.iter().filter(|d| code(d) == 22).cloned().collect();
    let broken: Vec<Value> = l.iter().filter(|d| code(d) != 0 && code(d) != 22).cloned().collect();
    let k = Layer::Local;
    // Any switched-off or broken camera counts, even beside a working one: an infrared (Windows Hello) camera works
    // on its own but can't stand in for the video camera.
    let (f, bad) = if !off.is_empty() {
        (Finding::bad("camera.disabled", k, "The camera is switched off in Device Manager.", json!(off)), off)
    } else if !broken.is_empty() {
        (Finding::bad("camera.driver_problem", k, "The camera's driver is not working.", json!(broken)), broken)
    } else if l.is_empty() {
        (Finding::bad("camera.missing", k, "Windows can't find a camera.", json!(l)), vec![])
    } else {
        (Finding::ok("camera.device", k, "The camera is found and switched on.", json!(l)), vec![])
    };
    c.bad = json!({"devices": bad});
    vec![f]
}

const URI: &str = "ms-settings:privacy-webcam";
/// Settings > Privacy & security > Camera: device-wide "Camera access", "Let apps", "Let desktop apps" (AutomationIds).
const SWITCHES: [&str; 3] = [
    "SystemSettings_CapabilityAccess_Camera_SystemGlobal_ToggleSwitch",
    "SystemSettings_CapabilityAccess_Camera_UserGlobal_ToggleSwitch",
    "SystemSettings_CapabilityAccess_Camera_ClassicGlobal_ToggleSwitch",
];
const CONSENT: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\webcam";

/// `$sid` = the console user's SID (or $null).
const SID: &str = r#"$sid = $null; $u = (Get-CimInstance Win32_ComputerSystem).UserName
if ($u) { $sid = ([Security.Principal.NTAccount]$u).Translate([Security.Principal.SecurityIdentifier]).Value }"#;

/// Consent values of the three switches (machine; the signed-in user's apps and desktop apps), plus apps' last use.
fn consent() -> Value {
    ps_json(&consent_script()).unwrap_or_default()
}

fn consent_script() -> String {
    format!(
        r#"{SID}
function V($k) {{ "$((Get-ItemProperty $k -EA SilentlyContinue).Value)" }}
function Use($k) {{ Get-ChildItem $k -EA SilentlyContinue | ? {{ $_.PSChildName -ne 'NonPackaged' }} | % {{ $p = Get-ItemProperty $_.PSPath -EA SilentlyContinue; @{{name=$_.PSChildName; start=[int64]$p.LastUsedTimeStart; stop=[int64]$p.LastUsedTimeStop}} }} }}
$apps = @(); if ($sid) {{ $apps = @(Use "Registry::HKU\$sid\{CONSENT}") + @(Use "Registry::HKU\$sid\{CONSENT}\NonPackaged") }}
@{{sid=$sid; machine=V 'HKLM:\{CONSENT}'; user=$(if ($sid) {{ V "Registry::HKU\$sid\{CONSENT}" }}); desktop=$(if ($sid) {{ V "Registry::HKU\$sid\{CONSENT}\NonPackaged" }}); apps=$apps; policy={policy}}}"#,
        policy = winlogic::app_privacy_ps("LetAppsAccessCamera")
    )
}

fn privacy(c: &mut Ctx) -> Vec<Finding> {
    privacy_of(c, consent())
}

fn privacy_of(c: &mut Ctx, mut v: Value) -> Vec<Finding> {
    v.as_object_mut().map(|o| o.remove("apps"));
    c.bad = v.clone();
    if winlogic::policy_denies(&v) {
        vec![Finding::bad("camera.privacy_policy", Layer::Local, "Your organisation blocks apps from using the camera.", v)]
    } else if winlogic::blocked(&v, SWITCHES).is_empty() {
        vec![Finding::ok("camera.allowed", Layer::Local, "Apps are allowed to use the camera.", v)]
    } else {
        vec![Finding::bad("camera.blocked", Layer::Local, "Windows privacy settings block apps from using the camera.", v)]
    }
}

fn in_use(c: &mut Ctx) -> Vec<Finding> {
    let v = consent();
    let users = winlogic::camera_users(&v["apps"]);
    let keys: Vec<Value> = winlogic::ps_items(&v["apps"]).iter().filter(|a| a["start"].as_i64().unwrap_or(0) > 0 && a["stop"].as_i64() == Some(0)).map(|a| a["name"].clone()).collect();
    c.bad = json!({"sid": v["sid"], "apps": keys, "names": users});
    if users.is_empty() {
        vec![Finding::ok("camera.free", Layer::Local, "No app is using the camera right now.", c.bad.clone())]
    } else {
        vec![Finding::bad("camera.in_use", Layer::Local, &format!("{} is using the camera right now.", users.join(", ")), c.bad.clone())]
    }
}

fn record(j: &mut Journal, fix: &str, undo: Undo) -> Result<(), FixOutcome> {
    j.record(fix, undo).map(|_| ()).map_err(|e| Failed(format!("Could not save the undo record, so nothing was changed ({e}).")))
}

fn flagged(c: &Ctx) -> Vec<Value> {
    c.bad["devices"].as_array().cloned().unwrap_or_default()
}

fn wait(secs: u64) {
    std::thread::sleep(std::time::Duration::from_secs(secs));
}

fn scan(_: &mut Ctx, _: &mut Journal) -> FixOutcome {
    // Nothing to undo: a rescan only adds back hardware that is really there.
    match exe("pnputil.exe", &["/scan-devices"]) {
        0 => {
            wait(8);
            Applied("Asked Windows to look for the camera again.".into())
        }
        code => Failed(format!("Hardware scan failed (code {code}).")),
    }
}

fn enable(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let ids: Vec<String> = flagged(c).iter().filter_map(|d| d["id"].as_str().map(q)).collect();
    if ids.is_empty() {
        return Skipped("No switched-off camera.".into());
    }
    let list = ids.join(",");
    if let Err(e) = record(j, "enable_camera", Undo::Ps { script: format!("Disable-PnpDevice -InstanceId {list} -Confirm:$false") }) {
        return e;
    }
    match ps(&format!("Enable-PnpDevice -InstanceId {list} -Confirm:$false; Start-Sleep 3")) {
        Ok(_) => Applied("Switched the camera back on.".into()),
        Err(e) => Failed(format!("Switching the camera on failed: {e}")),
    }
}

fn restart(c: &mut Ctx, _: &mut Journal) -> FixOutcome {
    let ids: Vec<String> = flagged(c).iter().filter_map(|d| d["id"].as_str().map(String::from)).collect();
    if ids.is_empty() {
        return Skipped("No camera with a problem.".into());
    }
    for id in &ids {
        match exe("pnputil.exe", &["/restart-device", id]) {
            0 => {}
            3010 => return NeedsReboot("The camera will work again after a restart.".into()),
            code => return Failed(format!("Restarting the camera failed (code {code}).")),
        }
    }
    wait(5);
    Applied("Restarted the camera.".into())
}

fn rollback(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    match flagged(c).first() {
        Some(d) => driver::rollback_device(j, d),
        None => Skipped("No camera with a driver problem.".into()),
    }
}

/// Also the AI agent's `camera_on` (with `enable`).
fn allow(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let off = winlogic::blocked(&c.bad, SWITCHES);
    if off.is_empty() {
        return Skipped("The camera is already allowed.".into());
    }
    if !signed_in() {
        return Skipped("Nobody is signed in to Windows, so the camera setting can't be switched on for you.".into());
    }
    // Undo switches back off only what was off before.
    if let Err(e) = record(j, "allow_camera", Undo::Ps { script: settings_switch(URI, &off.join(","), false) }) {
        return e;
    }
    if let Err(e) = ps(&settings_switch(URI, &SWITCHES.join(","), true)) {
        return Failed(format!("Turning on camera access failed: {e}"));
    }
    for _ in 0..10 {
        if winlogic::blocked(&consent(), SWITCHES).is_empty() {
            return Applied("Allowed apps to use the camera again.".into());
        }
        wait(1);
    }
    Failed("Tried to allow the camera, but Windows still blocks it.".into())
}

/// `$ps` = the signed-in user's processes of the apps the probe saw holding the camera: desktop apps by path (the
/// consent key is the path with `#` for `\`), Store apps by their install folder (Name_Version_Arch__PublisherId).
fn processes(c: &Ctx, sid: &str) -> String {
    let apps: Vec<String> = c.bad["apps"].as_array().into_iter().flatten().filter_map(|a| a.as_str().map(q)).collect();
    format!(
        r#"$ps = @(Get-Process -IncludeUserName -EA SilentlyContinue | ? {{ $_.Path -and $_.SessionId -ne 0 }} | ? {{ try {{ ([Security.Principal.NTAccount]$_.UserName).Translate([Security.Principal.SecurityIdentifier]).Value -eq {sid} }} catch {{ $false }} }} | ? {{
  $path = $_.Path; @({}) | ? {{ $path -eq ($_ -replace '#', '\') -or ($_ -match '^(.+)_([a-z0-9]+)$' -and $path -like "*\WindowsApps\$($matches[1])_*_$($matches[2])\*") }} }})"#,
        apps.join(",")
    )
}

fn close_app(c: &mut Ctx, _: &mut Journal) -> FixOutcome {
    let names = c.bad["names"].as_array().map(|a| a.iter().filter_map(|n| n.as_str()).collect::<Vec<_>>().join(", ")).unwrap_or_default();
    if names.is_empty() {
        return Skipped("No app is holding the camera.".into());
    }
    let Some(sid) = c.bad["sid"].as_str().filter(|s| valid_sid(s)).map(String::from) else {
        return Skipped("Nobody is signed in, so no app is closed.".into());
    };
    if !for_requester(&sid, crate::run_user().as_deref()) {
        return Skipped(format!("{names} belongs to the person signed in at this computer; only they can choose to close it."));
    }
    let pids = ps_list(&format!("{}\n$ps | % {{ \"$($_.Id)-$($_.StartTime.ToFileTimeUtc())\" }}", processes(c, &q(&sid))));
    if pids.is_empty() {
        return Skipped(format!("{names} has already let go of the camera."));
    }
    const KIND: &str = "confirm_close_app";
    let prompt = format!("{names} is using the camera, so other apps can't. Close it? Anything not saved in it will be lost.");
    // A yes only ever closes the very processes it was asked about (pid + start time).
    let question = format!("{prompt} [{}]", pids.iter().filter_map(|p| p.as_str()).collect::<Vec<_>>().join(" "));
    if c.answers.get(KIND).is_some_and(|a| !crate::is_yes(a)) {
        let _ = crate::take_question(KIND);
        return Skipped(format!("You chose to leave {names} open."));
    }
    if !crate::approved(c.answers.get(KIND), KIND, &question) {
        crate::ask(KIND, &question);
        return NeedsUser(NeedsUser { router: None, kind: KIND.into(), options: vec![], ssid: None, query: None, prompt });
    }
    // Nothing to journal: a closed app can't be reopened in the state it was; the user agreed to that.
    let ids = pids.iter().filter_map(|p| p.as_str()).map(q).collect::<Vec<_>>().join(",");
    match ps(&format!("{}\n$ps | ? {{ @({ids}) -contains \"$($_.Id)-$($_.StartTime.ToFileTimeUtc())\" }} | Stop-Process -Force\nStart-Sleep 2", processes(c, &q(&sid)))) {
        Ok(_) => Applied(format!("Closed {names}, which was holding the camera.")),
        Err(e) => Failed(format!("Closing {names} failed: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quick_judges_read_the_batched_values() {
        let mut c = Ctx::new(None, Default::default());
        let cam = |p: i64| json!({"id": "USB\\VID_0C45", "name": "Integrated Webcam", "kind": "camera", "problem": p});
        assert_eq!(device_of(&mut c, vec![cam(22), cam(0)])[0].id, "camera.disabled", "a working IR camera doesn't hide a disabled one");
        assert_eq!(device_of(&mut c, vec![cam(10)])[0].id, "camera.driver_problem");
        assert_eq!(device_of(&mut c, vec![])[0].id, "camera.missing");
        assert!(device_of(&mut c, vec![cam(0)])[0].ok);
        assert_eq!(privacy_of(&mut c, json!({"machine": "Deny", "user": "Allow", "desktop": "Allow", "apps": []}))[0].id, "camera.blocked");
        assert!(privacy_of(&mut c, json!({"machine": "Allow", "user": null, "desktop": null}))[0].ok, "nobody signed in is not a block");
        assert_eq!(privacy_of(&mut c, json!({"machine": "Deny", "user": "Allow", "desktop": "Allow", "policy": 2}))[0].id, "camera.privacy_policy", "the organisation's, not the switch");
        assert!(consent_script().contains("LetAppsAccessCamera") && consent_script().contains(r"PolicyManager\current\device\Privacy"));
    }

    /// The batch output in every shape PowerShell 5.1 gives it: nothing as null, {} or [], one camera unrolled.
    #[test]
    fn quick_takes_every_powershell_shape() {
        let mut c = Ctx::new(None, Default::default());
        let cam = json!({"id": "USB\\VID_0C45", "name": "Integrated Webcam", "kind": "camera", "problem": 22});
        let allow = json!({"machine": "Allow", "user": "Allow", "desktop": "Allow"});
        for nothing in [json!({}), Value::Null, json!([])] {
            let v = winlogic::ps_clean(json!({"dev": nothing, "consent": {"machine": "Allow", "user": nothing, "desktop": nothing, "apps": nothing}}));
            let f = quick_of(&mut c, &v);
            assert_eq!(f[0].id, "camera.missing");
            assert!(f[1].ok, "nothing read is not a block");
        }
        let f = quick_of(&mut c, &json!({"dev": cam, "consent": allow}));
        assert_eq!(f[0].id, "camera.disabled", "one camera, unrolled");
        assert_eq!(quick_of(&mut c, &json!({"dev": [cam, {"id": "USB\\IR", "problem": 0}], "consent": allow}))[0].id, "camera.disabled");
    }

    #[test]
    fn switch_ids_are_the_ones_settings_shows() {
        // UIA dump of ms-settings:privacy-webcam on Win11 26200 (lab laptop, 2026-11-28): "Camera", not "Webcam".
        let off = winlogic::blocked(&json!({"machine": "Deny", "user": "Allow", "desktop": "Deny"}), SWITCHES);
        assert_eq!(off, ["SystemSettings_CapabilityAccess_Camera_SystemGlobal_ToggleSwitch", "SystemSettings_CapabilityAccess_Camera_ClassicGlobal_ToggleSwitch"]);
    }
}
