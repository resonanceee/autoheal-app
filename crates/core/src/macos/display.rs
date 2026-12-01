//! Category "display": connected screens (`system_profiler -json SPDisplaysDataType`: spdisplays_ndrvs with
//! spdisplays_mirror, spdisplays_online, _spdisplays_pixels, _spdisplays_resolution), USB-C ports whose display
//! hot-plug line is up (IOKit AppleHPMInterface "HPDAsserted"), and CoreBrightness's own report, read as the user:
//! `/usr/libexec/corebrightnessdiag status-info` (XML plist: per display DisplayServicesBrightness 0..1,
//! DisplayServicesIsBuiltInDisplay, ColorModule.ColorAdaptationEnabled = True Tone) and `corebrightnessdiag
//! nightshift` (OpenStep plist: BlueReductionEnabled = on now, BlueReductionMode 0 manual / 1 sunset / 2 custom).
//! All undocumented by Apple; keys checked on a Mac16,1 with macOS 26.7.
//! Fixes run in the user's session through JavaScript for Automation: DisplayServicesSetBrightness and
//! CBBlueLightClient setEnabled: (private frameworks; Apple has no public API for either).

use super::{Ctx, read, session};
use crate::engine::{Fix, FixOutcome, Probe};
use crate::journal::{Journal, Undo};
use crate::{Finding, Layer};
use FixOutcome::*;
use serde_json::{Value, json};

pub const RULES: &str = include_str!("../../../../rules/macos/display.toml");

pub const PROBES: &[Probe<Ctx>] = &[
    Probe { name: "screens", description: "Checking the connected displays", run: screens },
    Probe { name: "brightness", description: "Checking the screen brightness", run: brightness },
    Probe { name: "night_shift", description: "Checking Night Shift and True Tone", run: night_shift },
    Probe { name: "scaling", description: "Checking the size of text and pictures on the screen", run: scaling },
];

pub const FIXES: &[Fix<Ctx>] = &[
    Fix { name: "turn_up_brightness", description: "Turn the screen brightness up to 70%", run: turn_up_brightness },
    Fix { name: "turn_off_night_shift", description: "Switch Night Shift off", run: turn_off_night_shift },
];

/// Read-only quick check: every probe, reading the displays and CoreBrightness's report once.
pub fn quick(_: &mut Ctx) -> Vec<Finding> {
    let (d, s) = (displays(), status());
    let b = s.as_ref().map_or_else(|| Finding::ok("display.brightness", Layer::Local, NOBODY, json!({})), brightness_of);
    [screens_with(&d), vec![b], night_shift_with(s.as_ref()), vec![scaling_of(&d)]].concat()
}

/// Brightness at or below this (0..1) counts as "the screen is very dark" (10%, as on Windows and Linux).
const DARK: f64 = 0.10;
/// What a too-dark screen is set to when the user clicks the fix (automatic brightening aims lower, `to`).
const BRIGHT: f64 = 0.70;

/// `quick::brightness`: one CoreBrightness read as the console user (`corebrightnessdiag status-info`).
pub fn level() -> Option<f64> {
    let s = status()?;
    let d = &builtin(&s)?["Display"];
    (s["CBClamshellState"] != true && d["DisplayServicesCanChangeBrightness"] != false).then_some(())?;
    d["DisplayServicesBrightness"].as_f64()
}

/// The level a fix aims at: 70% when the user clicked it, low when automatic brightening runs it.
fn to(c: &Ctx) -> f64 {
    if c.answers.contains_key(crate::quick::AUTO) { crate::quick::AUTO_TO } else { BRIGHT }
}

const NOBODY: &str = "Nobody is signed in at the screen, so there were no screen settings to check.";

fn displays() -> Vec<Value> {
    read::profiler("SPDisplaysDataType").iter().flat_map(|g| g["spdisplays_ndrvs"].as_array().cloned().unwrap_or_default()).collect()
}

fn external(d: &Value) -> bool {
    d["spdisplays_connection_type"] != "spdisplays_internal"
}

/// `displays`: spdisplays_ndrvs entries; `hot_ports`: ports with a display hot-plug signal.
pub fn screens_of(displays: &[Value], hot_ports: &[String]) -> Finding {
    let l = Layer::Local;
    let names: Vec<&str> = displays.iter().filter_map(|d| d["_name"].as_str()).collect();
    let v = json!({"displays": names, "ports_with_display": hot_ports});
    let externals = displays.iter().filter(|d| external(d) && d["spdisplays_online"] != "spdisplays_no").count();
    if !hot_ports.is_empty() && externals == 0 {
        Finding::bad("display.external_not_detected", l, "A display is plugged in, but the Mac doesn't show anything on it.", v)
    } else if displays.iter().any(|d| d["spdisplays_mirror"] == "spdisplays_on") {
        Finding::bad("display.mirrored", l, "The displays show the same picture (mirroring).", v)
    } else {
        Finding::ok("display.screens", l, "Every connected display is in use.", v)
    }
}

fn screens(_: &mut Ctx) -> Vec<Finding> {
    screens_with(&displays())
}

fn screens_with(displays: &[Value]) -> Vec<Finding> {
    let hot: Vec<String> = read::ioreg_key("HPDAsserted")
        .into_iter()
        .filter(|p| p["HPDAsserted"] == true)
        .filter_map(|p| p["PortDescription"].as_str().or(p["IORegistryEntryName"].as_str()).map(String::from))
        .collect();
    vec![screens_of(displays, &hot)]
}

/// CoreBrightness's report for the person at the screen. None: nobody is signed in.
fn status() -> Option<Value> {
    let out = session::run(&["/usr/libexec/corebrightnessdiag", "status-info"]).ok()?;
    Some(read::plist(out.as_bytes())).filter(Value::is_object)
}

/// The built-in display's entry in `status-info` (its `Display` and `ColorModule` sections).
pub fn builtin(status: &Value) -> Option<&Value> {
    status["CBDisplays"].as_object()?.values().find(|d| d["Display"]["DisplayServicesIsBuiltInDisplay"] == true)
}

pub fn brightness_of(status: &Value) -> Finding {
    let l = Layer::Local;
    let Some(d) = builtin(status).map(|d| &d["Display"]) else {
        return Finding::ok("display.brightness", l, "An external monitor's brightness can't be read here (it has its own buttons).", json!({}));
    };
    let level = d["DisplayServicesBrightness"].as_f64();
    let id = d["CBDisplayInfo"]["CBDisplayInfoDisplayID"].as_u64();
    let v = json!({"brightness": level, "display_id": id, "auto": status["CBDisplays"].as_object().and_then(|m| m.values().next()).map(|x| x["AutoBrightness"]["CBAutoBrightnessEnabled"].clone()), "lid_closed": status["CBClamshellState"]});
    if status["CBClamshellState"] != true && d["DisplayServicesCanChangeBrightness"] != false && level.is_some_and(|b| b <= DARK) {
        Finding::bad("display.too_dark", l, "The screen brightness is turned almost all the way down.", v)
    } else {
        Finding::ok("display.brightness", l, "The screen brightness is normal.", v)
    }
}

fn brightness(c: &mut Ctx) -> Vec<Finding> {
    let Some(s) = status() else { return vec![Finding::ok("display.brightness", Layer::Local, NOBODY, json!({}))] };
    let f = brightness_of(&s);
    c.bad = f.evidence.clone();
    vec![f]
}

/// `corebrightnessdiag nightshift`: a title line, then an OpenStep property list.
pub fn night_shift_status(out: &str) -> Value {
    read::plist(out.split_once('\n').map_or("", |x| x.1).as_bytes())
}

/// Night Shift on now: switched on by hand (mode 0, until tomorrow) or by its schedule (sunset or custom hours: the
/// user set that up, so only the full check reports it). True Tone is reported only: it is on by default.
pub fn night_shift_of(ns: &Value, true_tone: Option<bool>) -> Finding {
    let l = Layer::Local;
    let on = read::on(&ns["BlueReductionEnabled"]);
    let mode = read::num(&ns["BlueReductionMode"]).unwrap_or(0.0);
    let v = json!({"night_shift": on, "mode": mode, "true_tone": true_tone});
    match (on, mode == 0.0) {
        (true, true) => Finding::bad("display.night_shift", l, "Night Shift is on and makes the screen look orange.", v),
        (true, false) => Finding::bad("display.night_shift_scheduled", l, "Night Shift's schedule makes the screen look orange now.", v),
        _ => Finding::ok("display.night_shift_off", l, "Night Shift isn't tinting the screen.", v),
    }
}

fn night_shift(_: &mut Ctx) -> Vec<Finding> {
    night_shift_with(status().as_ref())
}

fn night_shift_with(status: Option<&Value>) -> Vec<Finding> {
    let Ok(out) = session::run(&["/usr/libexec/corebrightnessdiag", "nightshift"]) else {
        return vec![Finding::ok("display.night_shift_off", Layer::Local, NOBODY, json!({}))];
    };
    let tt = status.and_then(|s| builtin(s)?["ColorModule"]["ColorModule"]["ColorAdaptationEnabled"].as_bool());
    vec![night_shift_of(&night_shift_status(&out), tt)]
}

/// Points across vs pixels across of a display ("1512 x 982 @ 120.00Hz", "3024 x 1964").
fn width(s: &Value) -> Option<f64> {
    s.as_str()?.split_whitespace().next()?.parse().ok()
}

/// Odd sizes: the built-in screen at its largest-text setting (under 1100 points across), or a 4K-class monitor run
/// at full resolution without scaling (text a quarter of its normal size).
pub fn scaling_of(displays: &[Value]) -> Finding {
    let l = Layer::Local;
    let odd: Vec<&str> = displays
        .iter()
        .filter(|d| {
            let (Some(pts), Some(px)) = (width(&d["_spdisplays_resolution"]), width(&d["_spdisplays_pixels"])) else { return false };
            if external(d) { px >= 3800.0 && px / pts < 1.2 } else { pts < 1100.0 }
        })
        .filter_map(|d| d["_name"].as_str())
        .collect();
    let v = json!({"odd": odd, "displays": displays.iter().map(|d| json!({"name": d["_name"], "resolution": d["_spdisplays_resolution"], "pixels": d["_spdisplays_pixels"]})).collect::<Vec<_>>()});
    if odd.is_empty() {
        Finding::ok("display.scaling", l, "Text and pictures on the screen are a normal size.", v)
    } else {
        Finding::bad("display.scaling_odd", l, "Text and pictures on a screen are set to an unusual size.", v)
    }
}

fn scaling(_: &mut Ctx) -> Vec<Finding> {
    vec![scaling_of(&displays())]
}

/// JavaScript for Automation that sets the brightness of display `id` (DisplayServices, private).
fn brightness_script(id: u64, level: f64) -> String {
    format!(
        "ObjC.import('Foundation'); $.NSBundle.bundleWithPath('/System/Library/PrivateFrameworks/DisplayServices.framework').load; \
         ObjC.bindFunction('DisplayServicesSetBrightness', ['int', ['unsigned int', 'float']]); $.DisplayServicesSetBrightness({id}, {level:.4})"
    )
}

/// JavaScript for Automation that switches Night Shift on or off now (CBBlueLightClient, private).
fn night_shift_script(on: bool) -> String {
    format!(
        "ObjC.import('Foundation'); $.NSBundle.bundleWithPath('/System/Library/PrivateFrameworks/CoreBrightness.framework').load; \
         $.NSClassFromString('CBBlueLightClient').alloc.init.setEnabled({on}); 0"
    )
}

fn jxa(script: &str) -> [&str; 5] {
    ["/usr/bin/osascript", "-l", "JavaScript", "-e", script]
}

/// Journals `undo` (run as the same user), then runs `apply` as the user.
fn user_change(j: &mut Journal, fix: &str, apply: &str, undo: &str) -> Result<(), FixOutcome> {
    let s = session::console().ok_or_else(|| Skipped("Nobody is signed in at the screen.".into()))?;
    j.record(fix, Undo::Exec { cmds: vec![s.argv(&jxa(undo), super::is_root())] }).map_err(|e| Failed(format!("Could not save the undo record, so nothing was changed ({e}).")))?;
    s.run(&jxa(apply), session::TIMEOUT_SECS).map(|_| ()).map_err(|e| Failed(format!("Changing the screen failed: {e}")))
}

fn turn_up_brightness(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let Some(f) = status().map(|s| brightness_of(&s)) else { return Skipped("Nobody is signed in at the screen.".into()) };
    let (Some(id), Some(old)) = (f.evidence["display_id"].as_u64(), f.evidence["brightness"].as_f64()) else {
        return Skipped("The Mac's own screen brightness can't be read.".into());
    };
    if f.ok {
        return Skipped("The screen brightness is not low.".into());
    }
    if let Err(e) = user_change(j, "turn_up_brightness", &brightness_script(id, to(c)), &brightness_script(id, old)) {
        return e;
    }
    match status().map(|s| brightness_of(&s)) {
        Some(f) if f.ok => Applied("Turned the screen brightness up.".into()),
        _ => Failed("Tried to turn the brightness up, but the screen is still dark.".into()),
    }
}

fn turn_off_night_shift(_: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let on = || session::run(&["/usr/libexec/corebrightnessdiag", "nightshift"]).ok().map(|o| read::on(&night_shift_status(&o)["BlueReductionEnabled"]));
    match on() {
        None => return Skipped("Nobody is signed in at the screen.".into()),
        Some(false) => return Skipped("Night Shift is off.".into()),
        Some(true) => {}
    }
    if let Err(e) = user_change(j, "turn_off_night_shift", &night_shift_script(false), &night_shift_script(true)) {
        return e;
    }
    if on() == Some(false) { Applied("Switched Night Shift off.".into()) } else { Failed("Tried to switch Night Shift off, but it is still on.".into()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// SPDisplaysDataType's built-in screen on a Mac16,1 (macOS 26.7).
    fn lcd() -> Value {
        json!({"_name": "Color LCD", "_spdisplays_pixels": "3024 x 1964", "_spdisplays_resolution": "1512 x 982 @ 120.00Hz",
               "spdisplays_connection_type": "spdisplays_internal", "spdisplays_main": "spdisplays_yes", "spdisplays_mirror": "spdisplays_off", "spdisplays_online": "spdisplays_yes"})
    }

    fn monitor(res: &str, mirror: &str) -> Value {
        json!({"_name": "DELL U2720Q", "_spdisplays_pixels": "3840 x 2160", "_spdisplays_resolution": res, "spdisplays_mirror": mirror, "spdisplays_online": "spdisplays_yes"})
    }

    #[test]
    fn screens_states() {
        assert!(screens_of(&[lcd()], &[]).ok);
        assert_eq!(screens_of(&[lcd()], &["Port-USB-C@1".into()]).id, "display.external_not_detected");
        assert!(screens_of(&[lcd(), monitor("1920 x 1080 @ 60.00Hz", "spdisplays_off")], &["Port-USB-C@1".into()]).ok);
        assert_eq!(screens_of(&[lcd(), monitor("1512 x 982 @ 60.00Hz", "spdisplays_on")], &[]).id, "display.mirrored");
    }

    #[test]
    fn scaling_states() {
        assert!(scaling_of(&[lcd(), monitor("1920 x 1080 @ 60.00Hz", "spdisplays_off")]).ok);
        let mut big = lcd();
        big["_spdisplays_resolution"] = json!("1024 x 665 @ 120.00Hz");
        assert_eq!(scaling_of(&[big]).id, "display.scaling_odd");
        assert_eq!(scaling_of(&[monitor("3840 x 2160 @ 60.00Hz", "spdisplays_off")]).id, "display.scaling_odd");
    }

    /// The parts of `corebrightnessdiag status-info` this module reads, as on a Mac16,1.
    fn status_fixture(level: f64) -> Value {
        json!({"CBClamshellState": false, "CBDisplays": {"37D8832A": {
            "AutoBrightness": {"CBAutoBrightnessEnabled": true},
            "ColorModule": {"ColorModule": {"ColorAdaptationEnabled": false}},
            "Display": {"DisplayServicesBrightness": level, "DisplayServicesIsBuiltInDisplay": true, "DisplayServicesCanChangeBrightness": true,
                        "CBDisplayInfo": {"CBDisplayInfoDisplayID": 1}}}}})
    }

    #[test]
    fn brightness_states() {
        let f = brightness_of(&status_fixture(0.38));
        assert!(f.ok && f.evidence["display_id"] == 1);
        assert_eq!(brightness_of(&status_fixture(0.05)).id, "display.too_dark");
        assert_eq!(brightness_of(&status_fixture(0.0)).id, "display.too_dark", "dimmed all the way down");
        assert_eq!(brightness_of(&status_fixture(0.10)).id, "display.too_dark", "10% counts too");
        let mut closed = status_fixture(0.0);
        closed["CBClamshellState"] = json!(true);
        assert!(brightness_of(&closed).ok, "lid closed: the built-in screen is off on purpose");
        assert!(brightness_of(&json!({"CBDisplays": {}})).ok, "no built-in screen (Mac mini)");
    }

    #[test]
    fn night_shift_states() {
        let out = "Night Shift Status\n{\n    BlueReductionEnabled = 1;\n    BlueReductionMode = 1;\n    BlueReductionSchedule = { DayStartHour = 7; };\n}\n";
        let ns = night_shift_status(out);
        assert_eq!(night_shift_of(&ns, Some(false)).id, "display.night_shift_scheduled");
        let manual = night_shift_status("Night Shift Status\n{ BlueReductionEnabled = 1; BlueReductionMode = 0; }");
        assert_eq!(night_shift_of(&manual, None).id, "display.night_shift");
        assert!(night_shift_of(&night_shift_status("Night Shift Status\n{ BlueReductionEnabled = 0; BlueReductionMode = 1; }"), Some(true)).ok);
    }

    #[test]
    fn scripts_are_plain_values() {
        assert!(brightness_script(1, 0.7).ends_with("$.DisplayServicesSetBrightness(1, 0.7000)"));
        assert!(night_shift_script(false).contains("setEnabled(false)"));
    }
}
