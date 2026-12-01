//! Category "pointer" on Linux (GNOME, X11 and Wayland): touchpad and mouse.
//!
//! Devices: the kernel's input devices (/sys/class/input/event*) with udev's classification (`ID_INPUT_TOUCHPAD`,
//! `ID_INPUT_MOUSE` in /run/udev/data/c<major>:<minor>, what libinput and GNOME use); a USB mouse the kernel left
//! without a driver from /sys/bus/usb/devices (HID boot-protocol mouse interfaces: class 03, protocol 02).
//! Settings: `org.gnome.desktop.peripherals.touchpad send-events` (enabled | disabled | disabled-on-external-mouse) and
//! the touchpad/mouse `speed` (-1..1). X11 only: a pointer switched off with `xinput disable` (`xinput list --long`
//! prints "This device is disabled"); Wayland has no such switch.

use super::{Ctx, session};
use crate::engine::{Fix, FixOutcome, Probe};
use crate::journal::{Journal, Undo};
use crate::{Finding, Layer};
use FixOutcome::*;
use serde_json::{Value, json};

pub const RULES: &str = include_str!("../../../../rules/linux/pointer.toml");

pub const PROBES: &[Probe<Ctx>] = &[
    Probe { name: "touchpad_setting", description: "Checking the touchpad is turned on in Settings", run: setting },
    Probe { name: "pointer_devices", description: "Checking a touchpad or mouse is found and switched on", run: devices },
    Probe { name: "pointer_speed", description: "Checking the pointer speed", run: speed },
];

pub const FIXES: &[Fix<Ctx>] = &[
    Fix { name: "turn_on_touchpad", description: "Turn the touchpad on in Settings (as the signed-in user)", run: turn_on },
    Fix { name: "enable_pointer_device", description: "Switch a touchpad or mouse that was switched off back on (X11)", run: enable },
];

/// The setting and the devices (the speed is a preference).
pub fn quick(c: &mut Ctx) -> Vec<Finding> {
    [setting(c), devices(c)].concat()
}

const NOBODY: &str = "Nobody is signed in at the screen, so there were no pointer settings to check.";

#[derive(Debug, Default, PartialEq)]
pub struct Pointers {
    pub touchpads: Vec<String>,
    pub mice: Vec<String>,
}

/// Touchpads and mice by name, as udev classified the kernel's input devices.
fn pointers(c: &Ctx) -> Pointers {
    let mut p = Pointers::default();
    let mut ev: Vec<String> =
        std::fs::read_dir(c.path("/sys/class/input")).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.starts_with("event")).collect();
    ev.sort();
    for e in ev {
        let udev = c.read(&format!("/run/udev/data/c{}", c.read(&format!("/sys/class/input/{e}/dev"))));
        let name = c.read(&format!("/sys/class/input/{e}/device/name"));
        let has = |k: &str| udev.lines().any(|l| l == format!("E:{k}=1"));
        if has("ID_INPUT_TOUCHPAD") {
            p.touchpads.push(name);
        } else if has("ID_INPUT_MOUSE") {
            p.mice.push(name);
        }
    }
    p
}

/// A USB boot-protocol mouse interface with no driver bound: plugged in, but the computer can't use it.
fn usb_mouse_without_driver(c: &Ctx) -> bool {
    std::fs::read_dir(c.path("/sys/bus/usb/devices")).into_iter().flatten().flatten().any(|e| {
        let d = format!("/sys/bus/usb/devices/{}", e.file_name().to_string_lossy());
        c.read(&format!("{d}/bInterfaceClass")) == "03" && c.read(&format!("{d}/bInterfaceProtocol")) == "02" && !c.path(&format!("{d}/driver")).exists()
    })
}

/// GVariant string text `'enabled'` -> enabled.
fn unquote(v: &str) -> &str {
    v.trim().trim_matches('\'')
}

/// The finding for `send-events`: off with "disabled" when a touchpad could be the pointer (one exists, or no mouse
/// does); off because of a mouse with "disabled-on-external-mouse" while a touchpad and a mouse are both there.
pub fn touchpad_state(send_events: &str, p: &Pointers) -> Option<&'static str> {
    match send_events {
        "disabled" if !p.touchpads.is_empty() || p.mice.is_empty() => Some("pointer.touchpad_off"),
        "disabled-on-external-mouse" if !p.touchpads.is_empty() && !p.mice.is_empty() => Some("pointer.off_with_mouse"),
        _ => None,
    }
}

fn setting(c: &mut Ctx) -> Vec<Finding> {
    let Some(s) = c.session() else { return vec![Finding::ok("pointer.touchpad_setting", Layer::Local, NOBODY, json!({}))] };
    let g = session::gsettings(c, &s, "org.gnome.desktop.peripherals.touchpad");
    let send = g.get("send-events").cloned().unwrap_or_default();
    let p = pointers(c);
    let v = json!({"send_events": send, "touchpads": p.touchpads, "mice": p.mice});
    let state = touchpad_state(unquote(&send), &p);
    if state.is_some() {
        c.bad = v.clone();
    }
    match state {
        Some("pointer.touchpad_off") => vec![Finding::bad("pointer.touchpad_off", Layer::Local, "The touchpad is turned off in Settings.", v)],
        Some(_) => {
            let text = format!("The touchpad turns itself off while a mouse is connected, and one is: {}.", p.mice.join(", "));
            vec![Finding::bad("pointer.off_with_mouse", Layer::Local, &text, v)]
        }
        None => vec![Finding::ok("pointer.touchpad_setting", Layer::Local, "The touchpad setting is on.", v)],
    }
}

/// (name, id) of the slave pointers `xinput list --long` reports as disabled; the XTEST virtual pointer left out.
/// Device lines are "<tree> <name>\tid=<n>\t[slave  pointer  (2)]"; "\tThis device is disabled" follows in its block.
pub fn disabled_pointers(text: &str) -> Vec<(String, String)> {
    let (mut out, mut cur) = (vec![], None);
    for l in text.lines() {
        if let Some((head, rest)) = l.split_once("\tid=") {
            let id = rest.split('\t').next().unwrap_or("").to_string();
            let name = head.rsplit("↳ ").next().unwrap_or(head).trim_start_matches(['⎡', '⎣', '⎜', '∼', ' ']).trim().to_string();
            cur = (rest.contains("[slave  pointer") && !name.contains("XTEST") && id.bytes().all(|b| b.is_ascii_digit())).then_some((name, id));
        } else if l.trim() == "This device is disabled" {
            out.extend(cur.take());
        }
    }
    out
}

fn devices(c: &mut Ctx) -> Vec<Finding> {
    let p = pointers(c);
    let x11 = c.session().filter(|s| s.kind == "x11");
    let off = match &x11 {
        Some(s) => disabled_pointers(&session::run_as(c, s, &["xinput", "list", "--long"]).unwrap_or_default()),
        None => vec![],
    };
    let v = json!({"touchpads": p.touchpads, "mice": p.mice, "switched_off": off.iter().map(|(n, id)| json!({"name": n, "id": id})).collect::<Vec<_>>()});
    if !off.is_empty() {
        c.bad = v.clone();
        let names: Vec<&str> = off.iter().map(|d| d.0.as_str()).collect();
        return vec![Finding::bad("pointer.device_disabled", Layer::Local, &format!("{} is switched off.", names.join(", ")), v)];
    }
    if p.touchpads.is_empty() && p.mice.is_empty() {
        if usb_mouse_without_driver(c) {
            return vec![Finding::bad("pointer.mouse_not_working", Layer::Local, "A USB mouse is plugged in, but the computer isn't using it.", v)];
        }
        return vec![Finding::bad("pointer.not_found", Layer::Local, "No touchpad or mouse was found.", v)];
    }
    vec![Finding::ok("pointer.devices", Layer::Local, "A touchpad or mouse is found and switched on.", v)]
}

/// Speed at (or within a tenth of) either end of GNOME's -1..1 slider.
pub fn extreme(speed: &str) -> bool {
    speed.trim().parse::<f64>().is_ok_and(|s| s.abs() >= 0.9)
}

fn speed(c: &mut Ctx) -> Vec<Finding> {
    let Some(s) = c.session() else { return vec![Finding::ok("pointer.speed", Layer::Local, NOBODY, json!({}))] };
    let p = pointers(c);
    let mut odd = vec![];
    for (kind, schema, have) in [("touchpad", "org.gnome.desktop.peripherals.touchpad", !p.touchpads.is_empty()), ("mouse", "org.gnome.desktop.peripherals.mouse", !p.mice.is_empty())] {
        if let Some(v) = have.then(|| session::gsettings(c, &s, schema).get("speed").cloned()).flatten().filter(|v| extreme(v)) {
            odd.push(json!({"device": kind, "speed": v}));
        }
    }
    let v = json!({"extreme": odd});
    if odd.is_empty() {
        return vec![Finding::ok("pointer.speed", Layer::Local, "The pointer speed is in the normal range.", v)];
    }
    let which: Vec<&str> = odd.iter().filter_map(|o| o["device"].as_str()).collect();
    // Whole sentences, so each one translates as it is (i18n.rs).
    let says = match which.as_slice() {
        ["touchpad"] => "The touchpad speed is set to an extreme.",
        ["mouse"] => "The mouse speed is set to an extreme.",
        _ => "The touchpad and mouse speed is set to an extreme.",
    };
    vec![Finding::bad("pointer.speed_extreme", Layer::Local, says, v)]
}

fn turn_on(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let old = c.bad["send_events"].as_str().unwrap_or("").to_string();
    if !matches!(unquote(&old), "disabled" | "disabled-on-external-mouse") {
        return Skipped("The touchpad is already on in Settings.".into());
    }
    let Some(s) = c.session() else { return Skipped("Nobody is signed in at the screen.".into()) };
    match session::set_gsettings(c, j, &s, "turn_on_touchpad", &[("org.gnome.desktop.peripherals.touchpad", "send-events", &old, "'enabled'")]) {
        Ok(()) => Applied("Turned the touchpad on in Settings.".into()),
        Err(e) => e,
    }
}

/// `xinput enable <id>` as the user; the undo disables the same ids.
/// shortcut: the undo uses the X device ids of this session; they change after a replug or a new sign-in.
fn enable(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let off: Vec<(String, String)> =
        c.bad["switched_off"].as_array().into_iter().flatten().filter_map(|d: &Value| Some((d["name"].as_str()?.into(), d["id"].as_str()?.into()))).collect();
    let Some(s) = c.session().filter(|s| s.kind == "x11") else { return Skipped("No touchpad or mouse is switched off.".into()) };
    if off.is_empty() {
        return Skipped("No touchpad or mouse is switched off.".into());
    }
    let undo = off.iter().map(|(_, id)| s.argv(&["xinput", "disable", id], session::TIMEOUT_SECS, c.admin)).collect();
    if let Err(e) = j.record("enable_pointer_device", Undo::Exec { cmds: undo }) {
        return Failed(format!("Could not save the undo record, so nothing was changed ({e})."));
    }
    for (name, id) in &off {
        if let Err(e) = session::run_as(c, &s, &["xinput", "enable", id]) {
            return Failed(format!("Switching {name} back on failed: {e}"));
        }
    }
    let names: Vec<&str> = off.iter().map(|d| d.0.as_str()).collect();
    Applied(format!("Switched {} back on.", names.join(", ")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::linux::session::tests::{as_wayland, as_x11, gnome_wayland, gnome_x11};
    use crate::linux::tests::Fake;

    fn input(f: &Fake, ev: &str, minor: u32, name: &str, kind: &str) {
        f.file(&format!("/sys/class/input/{ev}/dev"), &format!("13:{minor}\n"));
        f.file(&format!("/sys/class/input/{ev}/device/name"), &format!("{name}\n"));
        f.file(&format!("/run/udev/data/c13:{minor}"), &format!("E:ID_INPUT=1\nE:{kind}=1\n"));
    }

    #[test]
    fn send_events_rule() {
        let p = |t: usize, m: usize| Pointers { touchpads: vec!["t".into(); t], mice: vec!["m".into(); m] };
        assert_eq!(touchpad_state("disabled", &p(1, 0)), Some("pointer.touchpad_off"));
        assert_eq!(touchpad_state("disabled", &p(0, 0)), Some("pointer.touchpad_off"), "nothing else could move the pointer");
        assert_eq!(touchpad_state("disabled", &p(0, 1)), None, "a desktop with a mouse and no touchpad");
        assert_eq!(touchpad_state("disabled-on-external-mouse", &p(1, 1)), Some("pointer.off_with_mouse"));
        assert_eq!(touchpad_state("disabled-on-external-mouse", &p(1, 0)), None);
        assert_eq!(touchpad_state("enabled", &p(1, 1)), None);
        assert!(extreme("-1.0") && extreme("0.95") && !extreme("0.0") && !extreme("-0.5") && !extreme(""));
    }

    #[test]
    fn xinput_disabled_pointers() {
        let out = "⎡ Virtual core pointer                    \tid=2\t[master pointer  (3)]\n\tReporting 3 classes:\n\
⎜   ↳ Virtual core XTEST pointer              \tid=4\t[slave  pointer  (2)]\n\tThis device is disabled\n\
⎜   ↳ SynPS/2 Synaptics TouchPad              \tid=12\t[slave  pointer  (2)]\n\tReporting 7 classes:\n\t\tButton labels: x\n\tThis device is disabled\n\
⎜   ↳ Logitech USB Optical Mouse              \tid=13\t[slave  pointer  (2)]\n\tReporting 4 classes:\n\
⎣ Virtual core keyboard                   \tid=3\t[master keyboard (2)]\n\
    ↳ AT Translated Set 2 keyboard            \tid=14\t[slave  keyboard (3)]\n\tThis device is disabled\n";
        assert_eq!(disabled_pointers(out), [("SynPS/2 Synaptics TouchPad".to_string(), "12".to_string())]);
    }

    #[test]
    fn touchpad_off_on_wayland_is_turned_on_with_the_undo_first() {
        let f = Fake::new("ptr-wl");
        gnome_wayland(&f);
        input(&f, "event5", 69, "ELAN0712:00 04F3:30FD Touchpad", "ID_INPUT_TOUCHPAD");
        f.on(&as_wayland("gsettings list-recursively org.gnome.desktop.peripherals.touchpad"), Ok("org.gnome.desktop.peripherals.touchpad send-events 'disabled'\norg.gnome.desktop.peripherals.touchpad speed 0.0\n"));
        let mut c = f.ctx();
        let found = quick(&mut c);
        assert_eq!((found[0].id.as_str(), found[0].ok), ("pointer.touchpad_off", false));
        assert!(found[1].ok, "Wayland: no xinput call, the touchpad is found");
        assert!(!f.calls().iter().any(|k| k.contains("xinput")));
        setting(&mut c);
        f.on(&as_wayland("gsettings set org.gnome.desktop.peripherals.touchpad send-events 'enabled'"), Ok(""));
        let mut j = Journal::new("t", None);
        assert_eq!(turn_on(&mut c, &mut j), Applied("Turned the touchpad on in Settings.".into()));
        let Undo::Exec { cmds } = &j.entries[0].undo else { panic!() };
        assert_eq!(cmds[0].join(" "), as_wayland("gsettings set org.gnome.desktop.peripherals.touchpad send-events 'disabled'"));
    }

    #[test]
    fn x11_switched_off_device_is_switched_back_on() {
        let f = Fake::new("ptr-x11");
        gnome_x11(&f);
        input(&f, "event7", 71, "Logitech USB Optical Mouse", "ID_INPUT_MOUSE");
        f.on(&as_x11("xinput list --long"), Ok("⎜   ↳ Logitech USB Optical Mouse              \tid=13\t[slave  pointer  (2)]\n\tThis device is disabled\n"));
        let mut c = f.ctx();
        let found = devices(&mut c);
        assert_eq!((found[0].id.as_str(), found[0].summary.as_str()), ("pointer.device_disabled", "Logitech USB Optical Mouse is switched off."));
        f.on(&as_x11("xinput enable 13"), Ok(""));
        let mut j = Journal::new("t", None);
        assert!(matches!(enable(&mut c, &mut j), Applied(_)));
        let Undo::Exec { cmds } = &j.entries[0].undo else { panic!() };
        assert_eq!(cmds[0].join(" "), as_x11("xinput disable 13"));
        assert_eq!(f.calls().last().unwrap(), &as_x11("xinput enable 13"));
    }

    #[test]
    fn nothing_found_and_a_usb_mouse_without_driver() {
        let f = Fake::new("ptr-none");
        f.on("loginctl show-seat seat0 -p ActiveSession --value", Ok("\n"));
        let mut c = f.ctx();
        assert_eq!(devices(&mut c)[0].id, "pointer.not_found");
        f.file("/sys/bus/usb/devices/1-2:1.0/bInterfaceClass", "03\n").file("/sys/bus/usb/devices/1-2:1.0/bInterfaceProtocol", "02\n");
        assert_eq!(devices(&mut c)[0].id, "pointer.mouse_not_working");
        f.file("/sys/bus/usb/devices/1-2:1.0/driver/x", "");
        assert_eq!(devices(&mut c)[0].id, "pointer.not_found");
    }
}
