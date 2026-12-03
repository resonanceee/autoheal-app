//! Live experiment on a Mac: can the driver switch Bluetooth off and on in System Settings > Bluetooth? Opens the
//! pane, finds the power switch, reads it, switches it through the driver, checks the window and the controller
//! (system_profiler) agree, switches it back and checks again. A guard puts it back even when an assertion fails.
//! Never runs the round trip while a Bluetooth keyboard, mouse or trackpad is connected: switching Bluetooth off
//! would cut it, and a failed restore would leave the user without it.
//! Ignored by default: `cargo test -p autoheal-a11y --features platform --test mac_bluetooth -- --ignored --nocapture`
#![cfg(all(feature = "platform", target_os = "macos"))]

use autoheal_a11y::{Driver, Platform, outline};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

type D = Driver<dyn Platform + Send>;

fn profiler() -> String {
    let out = std::process::Command::new("/usr/sbin/system_profiler")
        .arg("SPBluetoothDataType")
        .output()
        .expect("system_profiler");
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// The controller's power as system_profiler reports it ("State: On").
fn controller_on() -> Option<bool> {
    profiler()
        .lines()
        .map(str::trim)
        .find_map(|l| l.strip_prefix("State: "))
        .map(|s| s.eq_ignore_ascii_case("on"))
}

/// Minor types of connected input devices (keyboard, mouse, trackpad) in system_profiler's "Connected:" section.
fn connected_inputs(report: &str) -> Vec<String> {
    let mut inside = false;
    let mut found = vec![];
    for l in report.lines() {
        let t = l.trim();
        let indent = l.len() - l.trim_start().len();
        if t == "Connected:" {
            inside = true;
        } else if indent <= 6 && t.ends_with(':') {
            inside = false;
        } else if inside && let Some(kind) = t.strip_prefix("Minor Type: ") {
            if regex::Regex::new(r"(?i)keyboard|mouse|trackpad|pointing|combo|digitizer")
                .unwrap()
                .is_match(kind)
            {
                found.push(kind.to_string());
            }
        }
    }
    found
}

/// The power switch: the first toggle whose label says Bluetooth.
fn power(outline: &str) -> Option<outline::Line> {
    outline
        .lines()
        .filter_map(outline::parse)
        .find(|l| l.word == "toggle" && l.label.to_lowercase().contains("bluetooth"))
}

fn read(d: &mut D) -> String {
    d.handle(&json!({"op": "read", "full": true}))["outline"]
        .as_str()
        .unwrap_or("")
        .to_string()
}

/// The controller's state once it settles to `want` (at most 10 s).
fn controller_becomes(want: bool) -> Option<bool> {
    let end = Instant::now() + Duration::from_secs(10);
    loop {
        let now = controller_on();
        if now == Some(want) || Instant::now() >= end {
            return now;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

fn toggle(d: &mut D) -> Value {
    let Some(l) = power(&read(d)) else {
        return json!({"ok": false, "error": "switch gone"});
    };
    let a = d.handle(&json!({"op": "act", "ref": l.r, "action": "toggle"}));
    for c in a["changes"].as_str().unwrap_or("").lines() {
        eprintln!("{c}");
    }
    a
}

struct Restore<'a> {
    d: &'a mut D,
    was: bool,
}

impl Drop for Restore<'_> {
    fn drop(&mut self) {
        if controller_on() != Some(self.was)
            || power(&read(self.d)).and_then(|l| l.on) != Some(self.was)
        {
            eprintln!(
                "restoring Bluetooth {}",
                if self.was { "on" } else { "off" }
            );
            let a = toggle(self.d);
            eprintln!("restore act: {}", a["ok"]);
            eprintln!(
                "restored: controller {:?}, switch {:?}",
                controller_becomes(self.was),
                power(&read(self.d)).and_then(|l| l.on)
            );
        }
    }
}

#[test]
#[ignore]
fn switches_bluetooth_off_and_on() {
    let mut d: D = Driver::new(autoheal_a11y::platform(), "macos");
    if !d.p.trusted() {
        eprintln!("SKIPPED: this test runner lacks the Accessibility permission.");
        return;
    }
    let inputs = connected_inputs(&profiler());
    if !inputs.is_empty() {
        eprintln!(
            "SKIPPED: Bluetooth input devices connected ({}); switching Bluetooth off would cut them.",
            inputs.join(", ")
        );
        return;
    }
    let mut text = String::new();
    for page in [
        "com.apple.BluetoothSettings",
        "com.apple.preferences.Bluetooth",
    ] {
        let o = d.handle(&json!({"op": "open", "app": "system_settings", "page": page}));
        text = o["outline"].as_str().unwrap_or("").to_string();
        eprintln!("--- {page}: ok {}\n{text}---", o["ok"]);
        if power(&text).is_some() {
            break;
        }
    }
    let l = power(&text).expect("no Bluetooth switch in the outline above");
    let was = l.on.expect("the switch shows on/off");
    let ctl = controller_on();
    eprintln!(
        "[{}] toggle {:?} {}; controller {:?}",
        l.r,
        l.label,
        if was { "on" } else { "off" },
        ctl
    );
    assert_eq!(
        ctl,
        Some(was),
        "the switch and the controller disagree before anything is done"
    );
    let g = Restore { d: &mut d, was };

    let t0 = Instant::now();
    let a = toggle(g.d);
    eprintln!(
        "act: ok {} error {} change {} undo {}",
        a["ok"], a["error"], a["change"], a["undo"]
    );
    let ctl = controller_becomes(!was);
    let after = read(g.d);
    let sw = power(&after).and_then(|l| l.on);
    eprintln!(
        "after toggle ({} ms): switch {sw:?}, controller {ctl:?}",
        t0.elapsed().as_millis()
    );
    for c in outline::diff(&text, &after).lines() {
        eprintln!("{c}");
    }
    assert_eq!(a["ok"], true, "act failed");
    assert_eq!(
        (sw, ctl),
        (Some(!was), Some(!was)),
        "Bluetooth did not switch"
    );

    let b = toggle(g.d);
    let ctl = controller_becomes(was);
    let sw = power(&read(g.d)).and_then(|l| l.on);
    eprintln!(
        "after toggle back: ok {} switch {sw:?}, controller {ctl:?}",
        b["ok"]
    );
    assert_eq!((sw, ctl), (Some(was), Some(was)), "Bluetooth is not back");
    eprintln!("round trip ok");
}

#[test]
fn input_devices_are_found_only_when_connected() {
    let report = "Bluetooth:\n\n      Bluetooth Controller:\n          State: On\n      Connected:\n          Magic Keyboard:\n              Minor Type: Keyboard\n          AirPods:\n              Minor Type: Headphones\n      Not Connected:\n          M1:\n              Minor Type: Mouse\n";
    assert_eq!(connected_inputs(report), ["Keyboard"]);
    assert!(
        connected_inputs(&report.replace(
            "Connected:\n          Magic",
            "Not Connected:\n          Magic"
        ))
        .is_empty()
    );
}

/// Live check of the driver's `bluetooth_on` (the user's yes to "Bluetooth is switched off. Switch it on?"): only
/// while Bluetooth is off. Switches it on, checks the controller agrees, then puts it back off through the answer's
/// `undo` (the service's rollback path) and checks again, so the Mac ends as it was.
/// `cargo test -p autoheal-a11y --features platform --test mac_bluetooth bluetooth_on_op -- --ignored --nocapture`
#[test]
#[ignore]
fn bluetooth_on_op_then_undo() {
    let mut d: D = Driver::new(autoheal_a11y::platform(), "macos");
    if !d.p.trusted() {
        eprintln!("SKIPPED: this test runner lacks the Accessibility permission.");
        return;
    }
    if controller_on() != Some(false) {
        eprintln!("SKIPPED: Bluetooth is not off; never switched off to test.");
        return;
    }
    let t0 = Instant::now();
    let r = d.handle(&json!({"op": "bluetooth_on"}));
    let ctl = controller_becomes(true);
    eprintln!("bluetooth_on ({} ms): {r}\ncontroller {ctl:?}", t0.elapsed().as_millis());
    let undo = r["undo"].clone();
    let back = if undo.is_object() { d.handle(&json!({"op": "undo", "restore": undo})) } else { json!({"ok": false}) };
    let after = controller_becomes(false);
    eprintln!("undo: {back}\ncontroller {after:?}");
    if after != Some(false) {
        // A failed undo still leaves the Mac as it was found.
        let _ = toggle(&mut d);
        eprintln!("restored by hand: controller {:?}", controller_becomes(false));
    }
    assert_eq!((r["ok"].as_bool(), r["changed"].as_bool(), ctl), (Some(true), Some(true), Some(true)), "switched on");
    assert_eq!((back["ok"].as_bool(), after), (Some(true), Some(false)), "back off through its undo");
}
