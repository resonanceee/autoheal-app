//! Category "audio": sound and microphone. Mute/volume/default endpoint come from Core Audio
//! (IMMDeviceEnumerator + IAudioEndpointVolume, documented COM). Endpoint volume is machine-wide, so this
//! works from the LocalSystem service (verified on the lab laptop).

use super::categories::{Part, ps_list};
use super::fixes::{settings_switch, signed_in};
use super::{Ctx, browser, ps, ps_json, q};
use crate::browsers::{Media, Verdict};
use crate::engine::{Fix, FixOutcome, Probe};
use crate::journal::{Journal, Undo};
use crate::winlogic::ps_items;
use crate::{Finding, Layer};
use FixOutcome::*;
use serde_json::{Value, json};
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{IMMDeviceEnumerator, MMDeviceEnumerator, eCapture, eConsole, eRender};
use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree};
use windows::core::HSTRING;

pub const RULES: &str = include_str!("../../../../rules/audio.toml");

pub const PROBES: &[Probe<Ctx>] = &[
    Probe { name: "audio_service", description: "Checking the Windows sound service", run: service },
    Probe { name: "sound_devices", description: "Checking the sound hardware is switched on", run: devices },
    Probe { name: "speakers", description: "Checking the speakers are not muted or turned all the way down", run: speakers },
    Probe { name: "microphone", description: "Checking the microphone is not muted or turned all the way down", run: microphone },
    Probe { name: "microphone_privacy", description: "Checking Windows lets apps use the microphone", run: privacy },
    Probe { name: "browser_microphone", description: "Checking web browsers let video-call websites use the microphone", run: browsers },
];

/// Quick check: every probe, with the four PowerShell reads batched (endpoint mute/volume is in-process COM, without
/// the endpoint's name, which would cost a PowerShell run; the browsers' files are read directly).
pub fn quick_parts() -> Vec<Part> {
    vec![("svc", services_script(), true), ("dev", DISABLED.into(), true), ("consent", consent_script(), false), ("browser", browser::script(Media::Mic), false)]
}

pub fn quick_of(c: &mut Ctx, v: &Value) -> Vec<Finding> {
    let mut f = service_of(c, &v["svc"]);
    f.extend(devices_of(c, &v["dev"]));
    f.extend(speakers_of(c, false));
    f.extend(microphone_of(c, false));
    f.extend(privacy_of(c, v["consent"].clone()));
    f.extend(browsers_of(c, &v["browser"]));
    f
}

pub const FIXES: &[Fix<Ctx>] = &[
    Fix { name: "start_audio_service", description: "Start the Windows sound services and set them to start automatically", run: start_service },
    Fix { name: "enable_sound_device", description: "Switch the sound hardware back on in Device Manager", run: enable_device },
    Fix { name: "unmute_speakers", description: "Unmute the speakers", run: unmute_speakers },
    Fix { name: "turn_up_speakers", description: "Turn the speaker volume up to 50%", run: turn_up_speakers },
    Fix { name: "unmute_microphone", description: "Unmute the microphone", run: unmute_microphone },
    Fix { name: "turn_up_microphone", description: "Turn the microphone level up to 80%", run: turn_up_microphone },
    Fix { name: "allow_microphone", description: "Allow apps to use the microphone (Windows privacy settings, as the signed-in user)", run: allow_microphone },
    Fix { name: "unblock_site_microphone", description: "Remove a web browser's block on the microphone for video-call websites (asks before closing the browser)", run: unblock_site_microphone },
];

fn browsers(c: &mut Ctx) -> Vec<Finding> {
    browsers_of(c, &browser::read(Media::Mic))
}

/// One finding: the browser-wide block first, then a blocked call site, then a policy (report only).
fn browsers_of(c: &mut Ctx, v: &Value) -> Vec<Finding> {
    let (verdict, ev) = browser::check_of(v, Media::Mic, None).verdict();
    c.bad = ev.clone();
    let (b, s, l) = (ev["browser"].as_str().unwrap_or("").to_string(), ev["site"].as_str().unwrap_or("").to_string(), Layer::Local);
    vec![match verdict {
        Verdict::AllSites => Finding::bad("audio.browser_mic_off_for_all_sites", l, &format!("{b} is set to block the microphone for every website."), ev),
        Verdict::Site => Finding::bad("audio.site_mic_blocked", l, &format!("{b} blocks the microphone for {s}."), ev),
        Verdict::Policy => Finding::bad("audio.browser_mic_policy", l, &format!("A policy on this computer stops {b} from using the microphone."), ev),
        Verdict::Ok => Finding::ok("audio.browser_mic", l, "No web browser blocks the microphone for video-call websites.", ev),
    }]
}

fn unblock_site_microphone(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    browser::unblock(&c.answers, j, Media::Mic, "unblock_site_microphone", None, None)
}

const SERVICES: [&str; 2] = ["AudioEndpointBuilder", "Audiosrv"];
/// Below this an endpoint counts as "turned all the way down".
const QUIET: f32 = 0.05;

pub struct Endpoint {
    pub id: String,
    pub muted: bool,
    pub volume: f32,
}

fn enumerator() -> windows::core::Result<IMMDeviceEnumerator> {
    unsafe {
        // S_FALSE (already initialized) is fine; COM stays initialized for this thread.
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
    }
}

/// The default (console role) endpoint, if there is an active one.
pub fn default_endpoint(capture: bool) -> Option<Endpoint> {
    unsafe {
        let d = enumerator().ok()?.GetDefaultAudioEndpoint(if capture { eCapture } else { eRender }, eConsole).ok()?;
        let p = d.GetId().ok()?;
        let id = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as _));
        let v: IAudioEndpointVolume = d.Activate(CLSCTX_ALL, None).ok()?;
        Some(Endpoint { id: id?, muted: v.GetMute().ok()?.as_bool(), volume: v.GetMasterVolumeLevelScalar().ok()? })
    }
}

/// Sets mute and level of an endpoint by id (also the journal's undo).
pub fn set_endpoint(id: &str, muted: bool, volume: f32) -> Result<(), String> {
    unsafe {
        let v: IAudioEndpointVolume = enumerator().and_then(|e| e.GetDevice(&HSTRING::from(id))?.Activate(CLSCTX_ALL, None)).map_err(|e| e.to_string())?;
        v.SetMute(muted, std::ptr::null()).and_then(|_| v.SetMasterVolumeLevelScalar(volume, std::ptr::null())).map_err(|e| e.to_string())
    }
}

/// Friendly name for messages only (localized text is shown, never parsed).
fn endpoint_name(id: &str) -> String {
    ps_json(&format!("@{{n=(Get-PnpDevice -InstanceId {} -EA SilentlyContinue).FriendlyName}}", q(&format!(r"SWD\MMDEVAPI\{id}"))))
        .ok()
        .and_then(|v| v["n"].as_str().map(String::from))
        .unwrap_or_default()
}

fn services_script() -> String {
    format!("Get-Service {} | % {{ @{{name=$_.Name; status=$_.Status.ToString(); start=$_.StartType.ToString()}} }}", SERVICES.join(","))
}

fn service(c: &mut Ctx) -> Vec<Finding> {
    service_of(c, &json!(ps_list(&services_script())))
}

fn service_of(c: &mut Ctx, v: &Value) -> Vec<Finding> {
    let l = ps_items(v);
    let v = json!(l);
    c.bad = v.clone();
    if l.len() == SERVICES.len() && l.iter().all(|s| s["status"] == "Running") {
        vec![Finding::ok("audio.service", Layer::Local, "The Windows sound service is running.", v)]
    } else {
        vec![Finding::bad("audio.service_stopped", Layer::Local, "The Windows sound service is not running.", v)]
    }
}

/// CM_PROB_DISABLED (22): switched off in Device Manager. MEDIA = "Sound, video and game controllers".
const DISABLED: &str = "Get-PnpDevice -Class MEDIA -EA SilentlyContinue | ? { $_.Present -and $_.Problem -eq 22 } | % { @{id=$_.InstanceId; name=$_.FriendlyName} }";

fn devices(c: &mut Ctx) -> Vec<Finding> {
    devices_of(c, &json!(ps_list(DISABLED)))
}

fn devices_of(c: &mut Ctx, v: &Value) -> Vec<Finding> {
    let v = json!(ps_items(v));
    c.bad = v.clone();
    if v.as_array().is_some_and(|l| !l.is_empty()) {
        vec![Finding::bad("audio.device_disabled", Layer::Local, "Sound hardware is switched off in Device Manager.", v)]
    } else {
        vec![Finding::ok("audio.devices", Layer::Local, "The sound hardware is switched on.", v)]
    }
}

/// Shared by the speaker and microphone probes: no endpoint, muted, or turned down.
enum Level {
    Missing,
    Muted,
    Low,
    Ok,
}

/// Shared by the speaker and microphone probes; leaves the endpoint in `c.bad` for the fixes. `named`: look up the
/// endpoint's name for the messages when something is wrong.
fn level(c: &mut Ctx, capture: bool, named: bool) -> (Level, Value) {
    let Some(e) = default_endpoint(capture) else {
        c.bad = Value::Null;
        return (Level::Missing, json!({}));
    };
    let lv = if e.muted { Level::Muted } else if e.volume < QUIET { Level::Low } else { Level::Ok };
    // The name is for messages only and costs a PowerShell run: only looked up when something is wrong.
    let name = if matches!(lv, Level::Ok) || !named { String::new() } else { endpoint_name(&e.id) };
    let ev = json!({"id": e.id, "name": name, "muted": e.muted, "volume": e.volume});
    c.bad = ev.clone();
    (lv, ev)
}

fn speakers(c: &mut Ctx) -> Vec<Finding> {
    speakers_of(c, true)
}

fn speakers_of(c: &mut Ctx, named: bool) -> Vec<Finding> {
    let l = Layer::Local;
    vec![match level(c, false, named) {
        (Level::Missing, ev) => Finding::bad("audio.no_speaker", l, "No working speakers or headphones are connected.", ev),
        (Level::Muted, ev) => Finding::bad("audio.speaker_muted", l, "The sound is muted.", ev),
        (Level::Low, ev) => Finding::bad("audio.speaker_volume_low", l, "The volume is turned all the way down.", ev),
        (Level::Ok, ev) => Finding::ok("audio.speaker", l, "The speakers are on and audible.", ev),
    }]
}

fn microphone(c: &mut Ctx) -> Vec<Finding> {
    microphone_of(c, true)
}

fn microphone_of(c: &mut Ctx, named: bool) -> Vec<Finding> {
    let l = Layer::Local;
    vec![match level(c, true, named) {
        (Level::Missing, ev) => Finding::bad("audio.no_mic", l, "No working microphone is connected.", ev),
        (Level::Muted, ev) => Finding::bad("audio.mic_muted", l, "The microphone is muted.", ev),
        (Level::Low, ev) => Finding::bad("audio.mic_volume_low", l, "The microphone is turned all the way down.", ev),
        (Level::Ok, ev) => Finding::ok("audio.mic", l, "The microphone is on.", ev),
    }]
}

const MIC_URI: &str = "ms-settings:privacy-microphone";
/// Settings switches (AutomationIds, never localized text): device-wide access, apps, desktop apps.
const MIC_SWITCHES: [&str; 3] = [
    "SystemSettings_CapabilityAccess_Microphone_SystemGlobal_ToggleSwitch",
    "SystemSettings_CapabilityAccess_Microphone_UserGlobal_ToggleSwitch",
    "SystemSettings_CapabilityAccess_Microphone_ClassicGlobal_ToggleSwitch",
];
const CONSENT: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\microphone";

/// Consent values the three switches write (verified on the lab laptop: each switch flips exactly one of them),
/// in MIC_SWITCHES order. The user ones are read from the signed-in user's hive, so this works as SYSTEM.
fn consent_script() -> String {
    format!(
        r#"$sid = $null; $u = (Get-CimInstance Win32_ComputerSystem).UserName
if ($u) {{ $sid = ([Security.Principal.NTAccount]$u).Translate([Security.Principal.SecurityIdentifier]).Value }}
function V($k) {{ "$((Get-ItemProperty $k -EA SilentlyContinue).Value)" }}
@{{machine=V 'HKLM:\{CONSENT}'; user=$(if ($sid) {{ V "Registry::HKU\$sid\{CONSENT}" }}); desktop=$(if ($sid) {{ V "Registry::HKU\$sid\{CONSENT}\NonPackaged" }}); policy={policy}}}"#,
        policy = crate::winlogic::app_privacy_ps("LetAppsAccessMicrophone")
    )
}

fn consent() -> Value {
    ps_json(&consent_script()).unwrap_or_default()
}

fn blocked_switches(v: &Value) -> Vec<&'static str> {
    crate::winlogic::blocked(v, MIC_SWITCHES)
}

fn privacy(c: &mut Ctx) -> Vec<Finding> {
    privacy_of(c, consent())
}

fn privacy_of(c: &mut Ctx, v: Value) -> Vec<Finding> {
    c.bad = v.clone();
    if crate::winlogic::policy_denies(&v) {
        vec![Finding::bad("audio.mic_privacy_policy", Layer::Local, "Your organisation blocks apps from using the microphone.", v)]
    } else if blocked_switches(&v).is_empty() {
        vec![Finding::ok("audio.mic_allowed", Layer::Local, "Apps are allowed to use the microphone.", v)]
    } else {
        vec![Finding::bad("audio.mic_blocked", Layer::Local, "Windows privacy settings block apps from using the microphone.", v)]
    }
}

/// Journal first; a journal we can't write means we don't touch the machine.
fn record(j: &mut Journal, fix: &str, undo: Undo) -> Result<(), FixOutcome> {
    j.record(fix, undo).map(|_| ()).map_err(|e| Failed(format!("Could not save the undo record, so nothing was changed ({e}).")))
}

fn start_service(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let old: Vec<Value> = c.bad.as_array().cloned().unwrap_or_default();
    let undo: Vec<String> = old
        .iter()
        .map(|s| {
            let n = s["name"].as_str().unwrap_or("");
            let stop = if s["status"] == "Running" { String::new() } else { format!("; Stop-Service {n} -Force") };
            format!("Set-Service {n} -StartupType {}{stop}", q(s["start"].as_str().unwrap_or("Automatic")))
        })
        .collect();
    if let Err(e) = record(j, "start_audio_service", Undo::Ps { script: undo.join("\n") }) {
        return e;
    }
    // AudioEndpointBuilder first: Audiosrv depends on it.
    let script = SERVICES.iter().map(|s| format!("Set-Service {s} -StartupType Automatic; Start-Service {s}")).collect::<Vec<_>>().join("\n");
    match ps(&script) {
        Ok(_) => Applied("Started the Windows sound service.".into()),
        Err(e) => Failed(format!("Starting the sound service failed: {e}")),
    }
}

fn enable_device(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let ids: Vec<String> = c.bad.as_array().into_iter().flatten().filter_map(|d| d["id"].as_str().map(q)).collect();
    if ids.is_empty() {
        return Skipped("No switched-off sound hardware.".into());
    }
    let list = ids.join(",");
    if let Err(e) = record(j, "enable_sound_device", Undo::Ps { script: format!("Disable-PnpDevice -InstanceId {list} -Confirm:$false") }) {
        return e;
    }
    match ps(&format!("Enable-PnpDevice -InstanceId {list} -Confirm:$false; Start-Sleep 5")) {
        Ok(_) => Applied("Switched the sound hardware back on.".into()),
        Err(e) => Failed(format!("Switching the sound hardware on failed: {e}")),
    }
}

/// Changes mute/level of the endpoint the probe found, journaling its old mute/level.
fn adjust(c: &Ctx, j: &mut Journal, fix: &str, muted: Option<bool>, min_volume: Option<f32>, done: &str) -> FixOutcome {
    let (Some(id), Some(was_muted), Some(was)) = (c.bad["id"].as_str(), c.bad["muted"].as_bool(), c.bad["volume"].as_f64()) else {
        return Skipped("No sound device to adjust.".into());
    };
    let was = was as f32;
    if let Err(e) = record(j, fix, Undo::Audio { endpoint: id.into(), muted: was_muted, volume: was }) {
        return e;
    }
    let volume = min_volume.map_or(was, |m| was.max(m));
    match set_endpoint(id, muted.unwrap_or(was_muted), volume) {
        Ok(()) => Applied(done.into()),
        Err(e) => Failed(format!("Changing the sound setting failed: {e}")),
    }
}

fn unmute_speakers(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    adjust(c, j, "unmute_speakers", Some(false), None, "Unmuted the speakers.")
}

fn turn_up_speakers(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    adjust(c, j, "turn_up_speakers", None, Some(0.5), "Turned the speaker volume up to half.")
}

fn unmute_microphone(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    adjust(c, j, "unmute_microphone", Some(false), None, "Unmuted the microphone.")
}

fn turn_up_microphone(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    adjust(c, j, "turn_up_microphone", None, Some(0.8), "Turned the microphone level up.")
}

fn allow_microphone(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let off = blocked_switches(&c.bad);
    if off.is_empty() {
        return Skipped("The microphone is already allowed.".into());
    }
    if !signed_in() {
        return Skipped("Nobody is signed in to Windows, so the microphone setting can't be switched on for you.".into());
    }
    // Undo switches back off only what was off before.
    if let Err(e) = record(j, "allow_microphone", Undo::Ps { script: settings_switch(MIC_URI, &off.join(","), false) }) {
        return e;
    }
    if let Err(e) = ps(&settings_switch(MIC_URI, &MIC_SWITCHES.join(","), true)) {
        return Failed(format!("Turning on microphone access failed: {e}"));
    }
    for _ in 0..10 {
        if blocked_switches(&consent()).is_empty() {
            return Applied("Allowed apps to use the microphone again.".into());
        }
        std::thread::sleep(std::time::Duration::from_secs(1));
    }
    Failed("Tried to allow the microphone, but Windows still blocks it.".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quick_judges_read_the_batched_values() {
        let mut c = Ctx::new(None, Default::default());
        let run = |n: &str| json!({"name": n, "status": "Running", "start": "Automatic"});
        assert!(service_of(&mut c, &json!([run("AudioEndpointBuilder"), run("Audiosrv")]))[0].ok);
        assert_eq!(service_of(&mut c, &json!([run("AudioEndpointBuilder")]))[0].id, "audio.service_stopped");
        assert_eq!(devices_of(&mut c, &json!([{"id": "HDAUDIO\\X", "name": "Realtek"}]))[0].id, "audio.device_disabled");
        assert!(devices_of(&mut c, &json!([]))[0].ok && devices_of(&mut c, &Value::Null)[0].ok);
        assert_eq!(privacy_of(&mut c, json!({"machine": "Allow", "user": "Allow", "desktop": "Deny"}))[0].id, "audio.mic_blocked");
        // Group Policy / MDM force deny: the organisation's, even while the switches still say Allow.
        assert_eq!(privacy_of(&mut c, json!({"machine": "Allow", "user": "Allow", "desktop": "Allow", "policy": "2"}))[0].id, "audio.mic_privacy_policy");
        assert!(privacy_of(&mut c, json!({"machine": "Allow", "user": "Allow", "desktop": "Allow", "policy": "0"}))[0].ok, "user in control");
        assert!(consent_script().contains("LetAppsAccessMicrophone") && consent_script().contains(r"Policies\Microsoft\Windows\AppPrivacy"));
    }

    /// PowerShell 5.1 shapes of a list: nothing as null, {} or [], one item as a bare object.
    #[test]
    fn list_parts_take_every_powershell_shape() {
        let mut c = Ctx::new(None, Default::default());
        let dev = json!({"id": "HDAUDIO\\X", "name": "Realtek"});
        for nothing in [json!({}), Value::Null, json!([])] {
            assert!(devices_of(&mut c, &nothing)[0].ok);
            assert_eq!(service_of(&mut c, &nothing)[0].id, "audio.service_stopped");
        }
        assert_eq!(devices_of(&mut c, &dev)[0].id, "audio.device_disabled", "one disabled device, unrolled");
        assert_eq!(devices_of(&mut c, &json!([dev.clone(), dev]))[0].id, "audio.device_disabled");
        let run = |n: &str| json!({"name": n, "status": "Running", "start": "Automatic"});
        assert_eq!(service_of(&mut c, &run("Audiosrv"))[0].id, "audio.service_stopped", "one of the two services");
        assert!(service_of(&mut c, &json!([run("AudioEndpointBuilder"), run("Audiosrv")]))[0].ok);
        // Consent values that printed nothing reach the judge as null (ps_clean), never as {}.
        assert!(privacy_of(&mut c, crate::winlogic::ps_clean(json!({"machine": "Allow", "user": {}, "desktop": {}})))[0].ok);
        assert!(privacy_of(&mut c, Value::Null)[0].ok);
    }

    #[test]
    fn blocked_switch_mapping() {
        assert!(blocked_switches(&json!({"machine": "Allow", "user": "Allow", "desktop": "Allow"})).is_empty());
        assert_eq!(blocked_switches(&json!({"machine": "Deny", "user": "Allow", "desktop": "Deny"})), [MIC_SWITCHES[0], MIC_SWITCHES[2]]);
        assert!(blocked_switches(&json!({"machine": "Allow", "user": null})).is_empty(), "nobody signed in is not a block");
    }
}
