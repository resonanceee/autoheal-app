//! Category "audio": default output/input device, mute and volume from Core Audio (AudioObject properties;
//! device volume is system-wide, so this works from a root daemon). Per-app microphone permission (TCC) is read only
//! with Full Disk Access (else reported as not checked, never guessed); browser site permissions: `browser.rs`.

use super::Ctx;
use crate::browsers::{Media, Verdict};
use crate::engine::{Fix, FixOutcome, Probe};
use crate::journal::{Journal, Undo};
use crate::{Finding, Layer};
use FixOutcome::*;
use objc2_core_audio::*;
use objc2_core_foundation::{CFRetained, CFString};
use serde_json::{Value, json};
use std::ffi::c_void;
use std::ptr::NonNull;

pub const RULES: &str = include_str!("../../../../rules/macos/audio.toml");

pub const PROBES: &[Probe<Ctx>] = &[
    Probe { name: "speakers", description: "Checking the speakers are not muted or turned all the way down", run: speakers },
    Probe { name: "microphone", description: "Checking the microphone is not muted or turned all the way down", run: microphone },
    // Before the app permissions: a denied app may be the user's choice, a blocked call site rarely is.
    Probe { name: "browser_microphone", description: "Checking web browsers let video-call websites use the microphone", run: browsers },
    Probe { name: "microphone_privacy", description: "Checking whether apps may use the microphone", run: privacy },
];

pub const FIXES: &[Fix<Ctx>] = &[
    Fix { name: "unmute_speakers", description: "Unmute the speakers", run: unmute_speakers },
    Fix { name: "turn_up_speakers", description: "Turn the speaker volume up to 50%", run: turn_up_speakers },
    Fix { name: "unmute_microphone", description: "Unmute the microphone", run: unmute_microphone },
    Fix { name: "turn_up_microphone", description: "Turn the microphone level up to 80%", run: turn_up_microphone },
    Fix { name: "unblock_site_microphone", description: "Remove a web browser's block on the microphone for video-call websites (asks before closing the browser)", run: unblock_site_microphone },
];

/// Read-only quick check: the same reads as the full check (Core Audio, TCC, the browsers' files: well under 1 s).
pub fn quick(c: &mut Ctx) -> Vec<Finding> {
    [speakers(c), microphone(c), privacy(c), browsers(c)].concat()
}

/// Below this a device counts as "turned all the way down".
const QUIET: f32 = 0.05;
/// kAudioHardwareServiceDeviceProperty_VirtualMainVolume ('vmvc', AudioToolbox/AudioHardwareService.h): the
/// volume the menu bar slider moves, also on devices that only have per-channel controls.
const VIRTUAL_MAIN_VOLUME: u32 = u32::from_be_bytes(*b"vmvc");

fn addr(selector: u32, scope: u32) -> AudioObjectPropertyAddress {
    AudioObjectPropertyAddress { mSelector: selector, mScope: scope, mElement: kAudioObjectPropertyElementMain }
}

fn has(obj: u32, a: &AudioObjectPropertyAddress) -> bool {
    unsafe { AudioObjectHasProperty(obj, NonNull::from(a)) }
}

fn get<T: Copy>(obj: u32, a: &AudioObjectPropertyAddress, init: T) -> Option<T> {
    let mut v = init;
    let mut size = std::mem::size_of::<T>() as u32;
    let st = unsafe { AudioObjectGetPropertyData(obj, NonNull::from(a), 0, std::ptr::null(), NonNull::from(&mut size), NonNull::from(&mut v).cast::<c_void>()) };
    (st == 0).then_some(v)
}

fn set<T: Copy>(obj: u32, a: &AudioObjectPropertyAddress, v: T) -> Result<(), String> {
    let mut v = v;
    let st = unsafe { AudioObjectSetPropertyData(obj, NonNull::from(a), 0, std::ptr::null(), std::mem::size_of::<T>() as u32, NonNull::from(&mut v).cast::<c_void>()) };
    if st == 0 { Ok(()) } else { Err(format!("Core Audio error {st}")) }
}

fn scope(capture: bool) -> u32 {
    if capture { kAudioObjectPropertyScopeInput } else { kAudioObjectPropertyScopeOutput }
}

fn cf_string(obj: u32, selector: u32) -> Option<String> {
    let p: *const CFString = get(obj, &addr(selector, kAudioObjectPropertyScopeGlobal), std::ptr::null())?;
    let s = unsafe { CFRetained::from_raw(NonNull::new(p as *mut CFString)?) };
    Some(s.to_string())
}

#[derive(Debug)]
pub struct Device {
    pub id: u32,
    pub uid: String,
    pub name: String,
    /// None: the device has no mute control.
    pub muted: Option<bool>,
    /// None: the device has no volume control (e.g. digital outputs).
    pub volume: Option<f32>,
}

fn default_device(capture: bool) -> Option<Device> {
    let sel = if capture { kAudioHardwarePropertyDefaultInputDevice } else { kAudioHardwarePropertyDefaultOutputDevice };
    let id: u32 = get(kAudioObjectSystemObject as u32, &addr(sel, kAudioObjectPropertyScopeGlobal), kAudioObjectUnknown)?;
    if id == kAudioObjectUnknown {
        return None;
    }
    let mute = addr(kAudioDevicePropertyMute, scope(capture));
    let vol = addr(VIRTUAL_MAIN_VOLUME, scope(capture));
    Some(Device {
        id,
        uid: cf_string(id, kAudioDevicePropertyDeviceUID)?,
        name: cf_string(id, kAudioObjectPropertyName).unwrap_or_default(),
        muted: has(id, &mute).then(|| get(id, &mute, 0u32)).flatten().map(|m| m != 0),
        volume: has(id, &vol).then(|| get(id, &vol, 0f32)).flatten(),
    })
}

/// "out:<uid>" / "in:<uid>": the journal's endpoint id.
fn endpoint(capture: bool, uid: &str) -> String {
    format!("{}:{uid}", if capture { "in" } else { "out" })
}

/// Sets mute and volume of an endpoint (also the journal's undo). Controls the device lacks are left alone.
pub fn set_endpoint(endpoint: &str, muted: bool, volume: f32) -> Result<(), String> {
    let (dir, uid) = endpoint.split_once(':').ok_or("bad endpoint id")?;
    let capture = dir == "in";
    let uid = CFString::from_str(uid);
    let mut id = kAudioObjectUnknown;
    let mut size = std::mem::size_of::<u32>() as u32;
    let p: *const CFString = &*uid;
    let a = addr(kAudioHardwarePropertyTranslateUIDToDevice, kAudioObjectPropertyScopeGlobal);
    let st = unsafe {
        AudioObjectGetPropertyData(kAudioObjectSystemObject as u32, NonNull::from(&a), std::mem::size_of::<*const CFString>() as u32, (&p as *const *const CFString).cast(), NonNull::from(&mut size), NonNull::from(&mut id).cast())
    };
    if st != 0 || id == kAudioObjectUnknown {
        return Err("That sound device is not connected any more.".into());
    }
    let (mute, vol) = (addr(kAudioDevicePropertyMute, scope(capture)), addr(VIRTUAL_MAIN_VOLUME, scope(capture)));
    if has(id, &mute) {
        set(id, &mute, u32::from(muted))?;
    }
    if has(id, &vol) {
        set(id, &vol, volume.clamp(0.0, 1.0))?;
    }
    Ok(())
}

enum Level {
    Missing,
    Muted,
    Low,
    Ok,
}

/// Shared by the speaker and microphone probes; leaves the device in `c.bad` for the fixes.
fn level(c: &mut Ctx, capture: bool) -> (Level, Value) {
    let Some(d) = default_device(capture) else {
        c.bad = Value::Null;
        return (Level::Missing, json!({}));
    };
    let ev = json!({"id": endpoint(capture, &d.uid), "name": d.name, "muted": d.muted, "volume": d.volume});
    c.bad = ev.clone();
    let lvl = if d.muted == Some(true) {
        Level::Muted
    } else if d.volume.is_some_and(|v| v < QUIET) {
        Level::Low
    } else {
        Level::Ok
    };
    (lvl, ev)
}

fn speakers(c: &mut Ctx) -> Vec<Finding> {
    let l = Layer::Local;
    vec![match level(c, false) {
        (Level::Missing, ev) => Finding::bad("audio.no_speaker", l, "No speakers or headphones are connected.", ev),
        (Level::Muted, ev) => Finding::bad("audio.speaker_muted", l, "The sound is muted.", ev),
        (Level::Low, ev) => Finding::bad("audio.speaker_volume_low", l, "The volume is turned all the way down.", ev),
        (Level::Ok, ev) => Finding::ok("audio.speaker", l, "The speakers are on and audible.", ev),
    }]
}

fn microphone(c: &mut Ctx) -> Vec<Finding> {
    let l = Layer::Local;
    vec![match level(c, true) {
        (Level::Missing, ev) => Finding::bad("audio.no_mic", l, "No microphone is connected.", ev),
        (Level::Muted, ev) => Finding::bad("audio.mic_muted", l, "The microphone is muted.", ev),
        (Level::Low, ev) => Finding::bad("audio.mic_volume_low", l, "The microphone is turned all the way down.", ev),
        (Level::Ok, ev) => Finding::ok("audio.mic", l, "The microphone is on.", ev),
    }]
}

/// Per-app microphone permission (TCC; readable only with Full Disk Access, else reported as not checked).
fn privacy(_: &mut Ctx) -> Vec<Finding> {
    let l = Layer::Local;
    vec![match super::camera::denied(super::tcc::MIC) {
        Err(ev) => Finding::ok("audio.mic_permission", l, "The Mac does not let Autoheal see which apps may use the microphone.", ev),
        Ok((apps, ev)) if apps.is_empty() => Finding::ok("audio.mic_permission", l, "The Mac lets the call apps and browsers use the microphone.", ev),
        Ok((apps, ev)) => Finding::bad("audio.app_denied", l, &format!("The Mac doesn't let {apps} use the microphone."), ev),
    }]
}

fn browsers(c: &mut Ctx) -> Vec<Finding> {
    let (verdict, ev) = super::browser::verdict(Media::Mic, &mut c.bad);
    let (b, s, l) = (ev["browser"].as_str().unwrap_or("").to_string(), ev["site"].as_str().unwrap_or("").to_string(), Layer::Local);
    vec![match verdict {
        Verdict::AllSites => Finding::bad("audio.browser_mic_off_for_all_sites", l, &format!("{b} is set to block the microphone for every website."), ev),
        Verdict::Site => Finding::bad("audio.site_mic_blocked", l, &format!("{b} blocks the microphone for {s}."), ev),
        Verdict::Policy => Finding::bad("audio.browser_mic_policy", l, &format!("A policy on this computer stops {b} from using the microphone."), ev),
        Verdict::Ok => Finding::ok("audio.browser_microphone", l, "No web browser blocks the microphone for video-call websites.", ev),
    }]
}

fn unblock_site_microphone(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    super::browser::unblock(&c.answers, j, Media::Mic, "unblock_site_microphone", None, None)
}

/// Changes mute/level of the device the probe found, journaling its old mute/level.
fn adjust(c: &Ctx, j: &mut Journal, fix: &str, muted: Option<bool>, min_volume: Option<f32>, done: &str) -> FixOutcome {
    let Some(id) = c.bad["id"].as_str() else { return Skipped("No sound device to adjust.".into()) };
    let (was_muted, was) = (c.bad["muted"].as_bool().unwrap_or(false), c.bad["volume"].as_f64().map(|v| v as f32));
    if muted.is_some() && c.bad["muted"].is_null() || min_volume.is_some() && was.is_none() {
        return Skipped("This sound device has no such control.".into());
    }
    let was = was.unwrap_or(1.0);
    if let Err(e) = j.record(fix, Undo::Audio { endpoint: id.into(), muted: was_muted, volume: was }) {
        return Failed(format!("Could not save the undo record, so nothing was changed ({e})."));
    }
    match set_endpoint(id, muted.unwrap_or(was_muted), min_volume.map_or(was, |m| was.max(m))) {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_controls_are_skipped_not_faked() {
        let mut c = Ctx::new(None, Default::default());
        c.bad = json!({"id": "out:x", "muted": null, "volume": null});
        let mut j = Journal::new("t", None);
        assert!(matches!(unmute_speakers(&mut c, &mut j), Skipped(_)));
        assert!(matches!(turn_up_speakers(&mut c, &mut j), Skipped(_)));
        assert!(j.entries.is_empty());
        assert!(set_endpoint("bad", false, 1.0).is_err());
    }
}
