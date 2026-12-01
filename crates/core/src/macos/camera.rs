//! Category "camera" on macOS. Cameras and whether one is running come from Core Media IO (CMIOObject properties, the
//! same objects every camera app sees; reading them opens no camera, so no privacy prompt). A USB camera macOS did not
//! take is a USB video interface (`ioreg`) with no USB camera among those objects. Per-app camera permission comes from
//! TCC (`tcc.rs`, only when readable: Full Disk Access) and is the user's to change. Browser site permissions:
//! `browser.rs`. The one repair macOS allows without touching privacy settings is restarting its camera services
//! (launchd starts them again on the next use).

use super::{Ctx, browser, tcc};
use crate::browsers::{Media, Verdict};
use crate::engine::{Fix, FixOutcome, Probe};
use crate::journal::Journal;
use crate::{Finding, Layer};
use FixOutcome::*;
use objc2_core_foundation::{CFRetained, CFString};
use serde_json::{Value, json};
use std::ffi::c_void;
use std::ptr::NonNull;

pub const RULES: &str = include_str!("../../../../rules/macos/camera.toml");

pub const PROBES: &[Probe<Ctx>] = &[
    Probe { name: "camera_device", description: "Checking the Mac can find the camera", run: device },
    // Before the app permissions: a denied app may be the user's choice, a blocked call site rarely is.
    Probe { name: "browser_camera", description: "Checking web browsers let video-call websites use the camera", run: browsers },
    Probe { name: "camera_privacy", description: "Checking which apps macOS lets use the camera", run: privacy },
    Probe { name: "camera_in_use", description: "Checking whether an app is using the camera right now", run: in_use },
];

pub const FIXES: &[Fix<Ctx>] = &[
    Fix { name: "restart_camera_service", description: "Restart the Mac's camera services, so a camera that isn't recognized or shows nothing is found again", run: restart_service },
    Fix { name: "unblock_site_camera", description: "Remove a web browser's block on the camera for video-call websites (asks before closing the browser)", run: unblock_site_camera },
];

/// Everything but whether an app is using the camera right now (being in a call is not a problem to flag).
pub fn quick(c: &mut Ctx) -> Vec<Finding> {
    [device(c), privacy(c), browsers(c)].concat()
}

// Core Media IO (CoreMediaIO/CMIOHardwareObject.h, CMIOHardwareSystem.h, CMIOHardwareDevice.h).
#[repr(C)]
struct Addr {
    selector: u32,
    scope: u32,
    element: u32,
}

#[link(name = "CoreMediaIO", kind = "framework")]
unsafe extern "C" {
    fn CMIOObjectGetPropertyDataSize(object: u32, address: *const Addr, qualifier_size: u32, qualifier: *const c_void, size: *mut u32) -> i32;
    fn CMIOObjectGetPropertyData(object: u32, address: *const Addr, qualifier_size: u32, qualifier: *const c_void, size: u32, used: *mut u32, data: *mut c_void) -> i32;
}

const fn fourcc(s: &[u8; 4]) -> u32 {
    u32::from_be_bytes(*s)
}
const SYSTEM_OBJECT: u32 = 1;
const DEVICES: u32 = fourcc(b"dev#");
const NAME: u32 = fourcc(b"lnam");
const TRANSPORT: u32 = fourcc(b"tran");
const RUNNING_SOMEWHERE: u32 = fourcc(b"gone");
const SCOPE_GLOBAL: u32 = fourcc(b"glob");
const SCOPE_ANY: u32 = fourcc(b"****");
/// Transport types (IOKit/audio/IOAudioTypes.h kIOAudioDeviceTransportType*).
const USB: u32 = fourcc(b"usb ");
const VIRTUAL: u32 = fourcc(b"virt");

fn get<T: Copy>(obj: u32, selector: u32, scope: u32, init: T) -> Option<T> {
    let a = Addr { selector, scope, element: 0 };
    let mut v = init;
    let mut used = 0;
    let st = unsafe { CMIOObjectGetPropertyData(obj, &a, 0, std::ptr::null(), std::mem::size_of::<T>() as u32, &mut used, (&mut v as *mut T).cast()) };
    (st == 0).then_some(v)
}

fn device_ids() -> Vec<u32> {
    let a = Addr { selector: DEVICES, scope: SCOPE_GLOBAL, element: 0 };
    let mut size = 0;
    if unsafe { CMIOObjectGetPropertyDataSize(SYSTEM_OBJECT, &a, 0, std::ptr::null(), &mut size) } != 0 || size == 0 {
        return vec![];
    }
    let mut ids = vec![0u32; size as usize / 4];
    let mut used = 0;
    let st = unsafe { CMIOObjectGetPropertyData(SYSTEM_OBJECT, &a, 0, std::ptr::null(), size, &mut used, ids.as_mut_ptr().cast()) };
    if st != 0 {
        return vec![];
    }
    ids.truncate(used as usize / 4);
    ids
}

fn fourcc_text(v: u32) -> String {
    v.to_be_bytes().iter().map(|b| if b.is_ascii_graphic() || *b == b' ' { *b as char } else { '?' }).collect()
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct Camera {
    pub name: String,
    pub transport: String,
    /// Some app has it open right now (kCMIODevicePropertyDeviceIsRunningSomewhere).
    pub running: bool,
    /// A software camera (OBS Virtual Camera and the like), not hardware.
    #[serde(rename = "virtual")]
    pub virt: bool,
}

pub fn cameras() -> Vec<Camera> {
    device_ids()
        .into_iter()
        .map(|id| {
            let p: *const CFString = get(id, NAME, SCOPE_GLOBAL, std::ptr::null()).unwrap_or(std::ptr::null());
            let name = NonNull::new(p as *mut CFString).map(|p| unsafe { CFRetained::from_raw(p) }.to_string()).unwrap_or_default();
            let t = get(id, TRANSPORT, SCOPE_GLOBAL, 0u32).unwrap_or(0);
            Camera { name, transport: fourcc_text(t), running: get(id, RUNNING_SOMEWHERE, SCOPE_ANY, 0u32).is_some_and(|r| r != 0), virt: t == VIRTUAL }
        })
        .collect()
}

/// Names of USB devices with a video interface (USB class 14), from `ioreg -r -c IOUSBHostDevice -l -w0`: each
/// device's block runs until the next device, and holds its interfaces' properties.
pub fn usb_video(ioreg: &str) -> Vec<String> {
    ioreg
        .split("+-o ")
        .skip(1)
        .fold(vec![], |mut acc: Vec<(String, bool)>, block| {
            if block.lines().next().is_some_and(|l| l.contains("<class IOUSBHostDevice,")) {
                acc.push((block.split('@').next().unwrap_or("").trim().to_string(), false));
            }
            if let Some(last) = acc.last_mut() {
                last.1 |= block.lines().any(|l| l.trim().trim_start_matches('|').trim() == "\"bInterfaceClass\" = 14");
            }
            acc
        })
        .into_iter()
        .filter(|(_, video)| *video)
        .map(|(n, _)| n)
        .collect()
}

fn device(c: &mut Ctx) -> Vec<Finding> {
    let cams = cameras();
    let usb = usb_video(&super::run("/usr/sbin/ioreg", &["-r", "-c", "IOUSBHostDevice", "-l", "-w0"]).unwrap_or_default());
    // The built-in camera first: it is the one people mean.
    let mut real: Vec<&Camera> = cams.iter().filter(|c| !c.virt).collect();
    real.sort_by_key(|c| c.transport != "bltn");
    let usb_seen = cams.iter().any(|c| c.transport == fourcc_text(USB));
    let v = json!({"cameras": cams, "usb_video_devices": usb});
    c.bad = v.clone();
    let l = Layer::Local;
    if !usb.is_empty() && !usb_seen {
        let name = usb[0].clone();
        return vec![Finding::bad("camera.usb_unrecognized", l, &format!("The USB camera \"{name}\" is plugged in, but the Mac doesn't use it as a camera."), json!({"device": name, "cameras": cams}))];
    }
    match real.first() {
        Some(cam) => vec![Finding::ok("camera.device", l, &format!("The camera is there ({}).", cam.name), v)],
        None => vec![Finding::bad("camera.missing", l, "The Mac can't find a camera.", v)],
    }
}

/// Apps people call with that macOS doesn't let use `service` (the user once clicked Don't Allow, or switched them off):
/// Ok(names, evidence). Other apps' denials are evidence only: those are usually the user's choice. Err: not readable.
pub fn denied(service: &str) -> Result<(String, Value), Value> {
    let apps = tcc::apps(service).map_err(|e| tcc::unreadable(service, &e))?;
    let call: Vec<String> = apps.iter().filter(|a| a.call && !a.allowed).map(|a| a.name.clone()).collect();
    let others: Vec<&String> = apps.iter().filter(|a| !a.call && !a.allowed).map(|a| &a.name).collect();
    Ok((call.join(", "), json!({"apps": call.join(", "), "other_denied": others, "checked": true})))
}

fn privacy(_: &mut Ctx) -> Vec<Finding> {
    let l = Layer::Local;
    vec![match denied(tcc::CAMERA) {
        Err(ev) => Finding::ok("camera.permission", l, "The Mac does not let Autoheal see which apps may use the camera.", ev),
        Ok((apps, ev)) if apps.is_empty() => Finding::ok("camera.permission", l, "The Mac lets the call apps and browsers use the camera.", ev),
        Ok((apps, ev)) => Finding::bad("camera.app_denied", l, &format!("The Mac doesn't let {apps} use the camera."), ev),
    }]
}

fn in_use(_: &mut Ctx) -> Vec<Finding> {
    let busy: Vec<String> = cameras().into_iter().filter(|c| c.running && !c.virt).map(|c| c.name).collect();
    let v = json!({"running": busy});
    if busy.is_empty() {
        vec![Finding::ok("camera.free", Layer::Local, "No app is using the camera right now.", v)]
    } else {
        vec![Finding::bad("camera.in_use", Layer::Local, "An app is using the camera right now.", v)]
    }
}

fn browsers(c: &mut Ctx) -> Vec<Finding> {
    let (verdict, ev) = browser::verdict(Media::Camera, &mut c.bad);
    let (b, s, l) = (ev["browser"].as_str().unwrap_or("").to_string(), ev["site"].as_str().unwrap_or("").to_string(), Layer::Local);
    vec![match verdict {
        Verdict::AllSites => Finding::bad("camera.browser_camera_off_for_all_sites", l, &format!("{b} is set to block the camera for every website."), ev),
        Verdict::Site => Finding::bad("camera.site_camera_blocked", l, &format!("{b} blocks the camera for {s}."), ev),
        Verdict::Policy => Finding::bad("camera.browser_camera_policy", l, &format!("A policy on this computer stops {b} from using the camera."), ev),
        Verdict::Ok => Finding::ok("camera.browser_camera", l, "No web browser blocks the camera for video-call websites.", ev),
    }]
}

/// The camera services by program name: VDCAssistant/AppleCameraAssistant (Intel), appleh<N>camerad (Apple silicon
/// built-in cameras), cameracaptured (capture on macOS 14 and later), UVCAssistant (USB cameras).
pub fn is_camera_service(path: &str) -> bool {
    let n = path.rsplit('/').next().unwrap_or(path);
    matches!(n, "VDCAssistant" | "AppleCameraAssistant" | "cameracaptured" | "UVCAssistant")
        || n.strip_prefix("appleh").and_then(|r| r.strip_suffix("camerad")).is_some_and(|d| !d.is_empty() && d.chars().all(|c| c.is_ascii_digit()))
}

/// Nothing to journal: a restart changes no setting, and launchd starts the services again on the next use.
fn restart_service(_: &mut Ctx, _: &mut Journal) -> FixOutcome {
    if !super::is_root() {
        return Skipped("Restarting the camera services needs administrator rights.".into());
    }
    let pids: Vec<String> = browser::parse_ps(&super::run("/bin/ps", &["-axo", "pid=,uid=,comm="]).unwrap_or_default())
        .into_iter()
        .filter(|(_, _, p)| is_camera_service(p))
        .map(|(pid, ..)| pid.to_string())
        .collect();
    if pids.is_empty() {
        return Skipped("The camera services were not running; they start by themselves when an app uses the camera.".into());
    }
    let mut argv = vec!["-TERM"];
    argv.extend(pids.iter().map(String::as_str));
    if let Err(e) = super::run("/bin/kill", &argv) {
        return Failed(format!("Restarting the camera services failed: {e}"));
    }
    std::thread::sleep(std::time::Duration::from_secs(2));
    Applied("Restarted the Mac's camera services. Quit and reopen the app you want to use the camera in.".into())
}

fn unblock_site_camera(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    browser::unblock(&c.answers, j, Media::Camera, "unblock_site_camera", None, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usb_video_devices_from_ioreg() {
        let out = r#"+-o USB Camera@01100000  <class IOUSBHostDevice, id 0x100001234, registered, matched, active, busy 0 (12 ms), retain 30>
    {
      "USB Product Name" = "USB Camera"
      "idVendor" = 1133
    }
    +-o IOUSBHostInterface@0  <class IOUSBHostInterface, id 0x100001235, registered, matched, active, busy 0 (0 ms), retain 7>
      {
        "bInterfaceClass" = 14
        "bInterfaceSubClass" = 1
      }
+-o USB Keyboard@01200000  <class IOUSBHostDevice, id 0x100001240, registered, matched, active, busy 0 (3 ms), retain 20>
    {
      "USB Product Name" = "USB Keyboard"
    }
    +-o IOUSBHostInterface@0  <class IOUSBHostInterface, id 0x100001241, registered, matched, active, busy 0 (0 ms), retain 7>
      {
        "bInterfaceClass" = 3
      }
"#;
        assert_eq!(usb_video(out), ["USB Camera"]);
        assert!(usb_video("").is_empty());
    }

    #[test]
    fn camera_services_by_name() {
        for p in ["/usr/sbin/appleh16camerad", "/usr/sbin/appleh13camerad", "/usr/libexec/cameracaptured", "/System/Library/Frameworks/CoreMediaIO.framework/Versions/A/Resources/VDC.plugin/Contents/Resources/VDCAssistant"] {
            assert!(is_camera_service(p), "{p}");
        }
        for p in ["/usr/libexec/ptpcamerad", "/usr/sbin/applehcamerad", "/Applications/Camera.app/Contents/MacOS/Camera"] {
            assert!(!is_camera_service(p), "{p}");
        }
    }

    #[test]
    fn transport_codes_read_as_text() {
        assert_eq!((fourcc_text(USB), fourcc_text(0)), ("usb ".to_string(), "????".to_string()));
    }

    /// The real Core Media IO objects of this Mac answer (no camera is opened).
    #[test]
    fn cameras_can_be_listed() {
        let v: Value = json!(cameras());
        assert!(v.is_array());
    }
}
