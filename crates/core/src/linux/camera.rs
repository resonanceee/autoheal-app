//! Category "camera" on Linux: GNOME's camera privacy switch (gsettings org.gnome.desktop.privacy disable-camera), V4L2
//! devices from sysfs (/sys/class/video4linux; `v4l2-ctl` isn't needed and often isn't installed), USB video
//! interfaces no driver took (uvcvideo not loaded), whether the person at the screen may open /dev/video* (group or
//! logind ACL, tested as that user), programs holding the camera (`fuser`, report only), browser site permissions
//! (`browser.rs`). The privacy switch comes first: it is the one thing that can be wrong on a machine without a camera.

use super::session::{self, Session};
use super::{Ctx, audio, browser};
use crate::browsers::{Media, Verdict};
use crate::engine::{Fix, FixOutcome, Probe};
use crate::journal::Journal;
use crate::{Finding, Layer};
use FixOutcome::*;
use serde_json::json;

pub const RULES: &str = include_str!("../../../../rules/linux/camera.toml");

pub const PROBES: &[Probe<Ctx>] = &[
    Probe { name: "camera_privacy", description: "Checking the desktop lets apps use the camera", run: privacy },
    Probe { name: "camera_device", description: "Checking the computer can find the camera", run: device },
    Probe { name: "camera_access", description: "Checking your account may use the camera", run: access },
    Probe { name: "camera_in_use", description: "Checking no other program holds the camera", run: in_use },
    Probe { name: "browser_camera", description: "Checking web browsers let video-call websites use the camera", run: browsers },
];

pub const FIXES: &[Fix<Ctx>] = &[
    Fix { name: "allow_camera", description: "Allow apps to use the camera (GNOME privacy setting, as the user)", run: allow_camera },
    Fix { name: "load_camera_driver", description: "Load the USB camera driver (uvcvideo) for a camera that has none", run: load_driver },
    Fix { name: "unblock_site_camera", description: "Remove a web browser's block on the camera for video-call websites (asks before closing the browser)", run: unblock_site_camera },
];

/// Everything but the programs holding the camera (being in a call is not a problem to flag).
pub fn quick(c: &mut Ctx) -> Vec<Finding> {
    [privacy(c), device(c), access(c), browsers(c)].concat()
}

fn privacy(c: &mut Ctx) -> Vec<Finding> {
    let blocked = c.session().is_some_and(|s| audio::privacy_blocks(c, &s, "disable-camera"));
    if blocked {
        vec![Finding::bad("camera.blocked", Layer::Local, "The desktop's privacy settings block apps from using the camera.", json!({"key": "disable-camera"}))]
    } else {
        vec![Finding::ok("camera.allowed", Layer::Local, "Apps are allowed to use the camera.", json!({}))]
    }
}

/// (/dev node, name) of every V4L2 device (a webcam often has two: picture and metadata).
fn nodes(c: &Ctx) -> Vec<(String, String)> {
    let mut v: Vec<(String, String)> = std::fs::read_dir(c.path("/sys/class/video4linux"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with("video"))
        .map(|n| (format!("/dev/{n}"), c.read(&format!("/sys/class/video4linux/{n}/name"))))
        .collect();
    v.sort();
    v
}

fn device(c: &mut Ctx) -> Vec<Finding> {
    let found = nodes(c);
    // USB class 0e (video), subclass 01 (video control): a UVC camera.
    let unbound = super::usb_unbound(c, "0e", "01");
    let v = json!({"devices": found.iter().map(|(n, name)| json!({"node": n, "name": name})).collect::<Vec<_>>(), "unbound_usb": unbound});
    c.bad = v.clone();
    match (found.is_empty(), unbound.is_empty()) {
        (false, _) => vec![Finding::ok("camera.device", Layer::Local, &format!("The camera is there ({}).", found[0].1), v)],
        (true, false) => vec![Finding::bad("camera.driver_problem", Layer::Local, "The camera is plugged in, but its driver is not loaded.", v)],
        (true, true) => vec![Finding::bad("camera.missing", Layer::Local, "The computer can't find a camera.", v)],
    }
}

/// The user may open the node for reading and writing (as that user: group membership and logind's ACL both count).
fn may_open(c: &mut Ctx, s: &Session, node: &str) -> bool {
    session::run_as(c, s, &["test", "-r", node, "-a", "-w", node]).is_ok()
}

fn access(c: &mut Ctx) -> Vec<Finding> {
    let (Some(s), found) = (c.session(), nodes(c)) else {
        return vec![Finding::ok("camera.access", Layer::Local, "Nobody is signed in at the screen.", json!({}))];
    };
    if found.is_empty() || found.iter().any(|(n, _)| may_open(c, &s, n)) {
        return vec![Finding::ok("camera.access", Layer::Local, "Your account may use the camera.", json!({}))];
    }
    let v = json!({"user": s.user, "node": found[0].0});
    vec![Finding::bad("camera.no_permission", Layer::Local, "Your account is not allowed to use the camera.", v)]
}

/// Pids `fuser` prints on stdout (file names and access letters go to stderr).
pub fn parse_fuser(out: &str) -> Vec<u32> {
    let mut v: Vec<u32> = out.split_whitespace().filter_map(|t| t.trim_end_matches(|ch: char| ch.is_ascii_alphabetic()).parse().ok()).collect();
    v.sort();
    v.dedup();
    v
}

fn in_use(c: &mut Ctx) -> Vec<Finding> {
    let found = nodes(c);
    if found.is_empty() {
        return vec![Finding::ok("camera.free", Layer::Local, "No camera to check.", json!({}))];
    }
    let mut argv = vec!["fuser"];
    argv.extend(found.iter().map(|(n, _)| n.as_str()));
    let pids = parse_fuser(&c.run(&argv).unwrap_or_default());
    let names: Vec<String> = pids.iter().map(|p| c.read(&format!("/proc/{p}/comm"))).filter(|n| !n.is_empty()).collect();
    let v = json!({"pids": pids, "programs": names.join(", ")});
    if names.is_empty() {
        vec![Finding::ok("camera.free", Layer::Local, "No other program is using the camera.", v)]
    } else {
        vec![Finding::bad("camera.in_use", Layer::Local, &format!("{} is using the camera right now.", names.join(", ")), v)]
    }
}

fn browsers(c: &mut Ctx) -> Vec<Finding> {
    let (verdict, ev) = browser::verdict(c, Media::Camera);
    let (b, s, l) = (ev["browser"].as_str().unwrap_or("").to_string(), ev["site"].as_str().unwrap_or("").to_string(), Layer::Local);
    vec![match verdict {
        Verdict::AllSites => Finding::bad("camera.browser_camera_off_for_all_sites", l, &format!("{b} is set to block the camera for every website."), ev),
        Verdict::Site => Finding::bad("camera.site_camera_blocked", l, &format!("{b} blocks the camera for {s}."), ev),
        Verdict::Policy => Finding::bad("camera.browser_camera_policy", l, &format!("A policy on this computer stops {b} from using the camera."), ev),
        Verdict::Ok => Finding::ok("camera.browser_camera", l, "No web browser blocks the camera for video-call websites.", ev),
    }]
}

fn allow_camera(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    audio::allow(c, j, "allow_camera", "disable-camera", "Allowed apps to use the camera again.")
}

fn load_driver(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    if c.bad["unbound_usb"].as_array().is_none_or(Vec::is_empty) {
        return Skipped("No camera without a driver.".into());
    }
    super::load_module(c, j, "load_camera_driver", "uvcvideo", "camera")
}

fn unblock_site_camera(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    browser::unblock(c, j, Media::Camera, "unblock_site_camera")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::journal::Undo;
    use crate::linux::session::tests::{AS_USER, gnome_x11};
    use crate::linux::tests::Fake;

    #[test]
    fn privacy_switch_comes_first_and_is_undoable() {
        let f = Fake::new("cam-priv");
        gnome_x11(&f);
        f.on(&format!("{AS_USER} gsettings get org.gnome.desktop.privacy disable-camera"), Ok("true\n"));
        f.on(&format!("{AS_USER} gsettings set org.gnome.desktop.privacy disable-camera false"), Ok(""));
        let mut c = f.ctx();
        assert_eq!(privacy(&mut c)[0].id, "camera.blocked");
        let mut j = Journal::new("t", None);
        assert!(matches!(allow_camera(&mut c, &mut j), Applied(_)));
        let Undo::Exec { cmds } = &j.entries[0].undo else { panic!() };
        assert_eq!(cmds[0].join(" "), format!("{AS_USER} gsettings set org.gnome.desktop.privacy disable-camera true"));
    }

    #[test]
    fn missing_driverless_and_present() {
        let f = Fake::new("cam-dev");
        assert_eq!(device(&mut f.ctx())[0].id, "camera.missing");
        f.file("/sys/bus/usb/devices/3-1:1.0/bInterfaceClass", "0e").file("/sys/bus/usb/devices/3-1:1.0/bInterfaceSubClass", "01");
        f.file("/sys/bus/usb/devices/3-1:1.1/bInterfaceClass", "0e").file("/sys/bus/usb/devices/3-1:1.1/bInterfaceSubClass", "02");
        let mut c = f.ctx();
        assert_eq!(device(&mut c)[0].id, "camera.driver_problem");
        assert_eq!(c.bad["unbound_usb"], json!(["3-1:1.0"]), "only the video-control interface counts");
        f.on("modprobe uvcvideo", Ok(""));
        let mut j = Journal::new("t", None);
        assert!(matches!(load_driver(&mut c, &mut j), Applied(_)));
        assert_eq!(j.entries[0].undo, Undo::Exec { cmds: vec![vec!["modprobe".into(), "-r".into(), "uvcvideo".into()]] });
        f.file("/sys/class/video4linux/video0/name", "Integrated Camera: Integrated C\n");
        assert_eq!(device(&mut f.ctx())[0].id, "camera.device");
    }

    #[test]
    fn permission_and_in_use() {
        let f = Fake::new("cam-use");
        gnome_x11(&f);
        f.file("/sys/class/video4linux/video0/name", "cam").file("/sys/class/video4linux/video1/name", "cam");
        let mut c = f.ctx();
        assert_eq!(access(&mut c)[0].id, "camera.no_permission", "test fails for both nodes");
        f.on(&format!("{AS_USER} test -r /dev/video1 -a -w /dev/video1"), Ok(""));
        assert_eq!(access(&mut c)[0].id, "camera.access");
        assert_eq!(parse_fuser(" 4242m 4242 77\n"), [77, 4242]);
        f.on("fuser /dev/video0 /dev/video1", Ok(" 4242")).file("/proc/4242/comm", "zoom\n");
        let found = in_use(&mut c);
        assert_eq!((found[0].id.as_str(), found[0].summary.as_str()), ("camera.in_use", "zoom is using the camera right now."));
    }
}
