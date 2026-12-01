//! Category "display" on Linux (GNOME, X11 and Wayland).
//!
//! Screens: Mutter's `org.gnome.Mutter.DisplayConfig.GetCurrentState` on the session bus (both session types; on X11
//! Mutter reports the xrandr outputs): connected monitors, and the logical monitors in use with their scale and
//! transform (0 normal, 1 = 90°, 2 = 180°, 3 = 270°, 4-7 flipped). Fixes on X11 with `xrandr --output … --rotate` /
//! `--auto` / `--off` (undo). Wayland: report and steps only, because `ApplyMonitorsConfig` needs the serial of the
//! moment, so a journaled undo command could never be replayed.
//! Brightness: the built-in panel in /sys/class/backlight (changed as root, the old value kept for the undo); an
//! external monitor through DDC/CI only when ddcutil is installed (full check only: it takes seconds; report only).
//! Settings of the user at the screen: the screen blanking delay (`org.gnome.desktop.session idle-delay`, seconds,
//! 0 = never), text size (`org.gnome.desktop.interface text-scaling-factor`), Night Light
//! (`org.gnome.settings-daemon.plugins.color night-light-enabled`, and gsd-color's current `Temperature` over D-Bus).
//! Left out: the lock delay (`org.gnome.desktop.screensaver lock-delay` 0 is GNOME's default: lock when the screen
//! blanks).

use super::{Ctx, session};
use crate::engine::{Fix, FixOutcome, Probe};
use crate::journal::{Journal, Undo};
use crate::{Finding, Layer};
use FixOutcome::*;
use serde_json::json;

pub const RULES: &str = include_str!("../../../../rules/linux/display.toml");

pub const PROBES: &[Probe<Ctx>] = &[
    Probe { name: "display_screens", description: "Checking the screen's orientation and connected displays", run: screens },
    Probe { name: "display_brightness", description: "Checking the screen brightness", run: brightness },
    Probe { name: "display_external_brightness", description: "Checking an external monitor's brightness", run: external },
    Probe { name: "display_blanking", description: "Checking when the screen goes dark", run: blanking },
    Probe { name: "display_scaling", description: "Checking the size of text and pictures on the screen", run: scaling },
    Probe { name: "display_night_light", description: "Checking Night Light", run: night_light },
];

pub const FIXES: &[Fix<Ctx>] = &[
    Fix { name: "fix_rotation", description: "Turn the screen back to its normal orientation (X11)", run: fix_rotation },
    Fix { name: "extend_display", description: "Turn on a connected display that shows nothing (X11)", run: extend },
    Fix { name: "turn_up_brightness", description: "Turn the built-in screen's brightness up", run: turn_up },
    Fix { name: "longer_screen_blank", description: "Let the screen stay on for 5 minutes without use", run: longer_blank },
    Fix { name: "turn_off_night_light", description: "Switch Night Light off", run: night_light_off },
];

/// Everything but the external monitor (DDC/CI takes seconds) and Night Light (often wanted in the evening).
pub fn quick(c: &mut Ctx) -> Vec<Finding> {
    [screens(c), brightness(c), blanking(c), scaling(c)].concat()
}

/// Brightness at or below this (percent) counts as "the screen is very dark" (same as Windows).
const DARK: u64 = 10;
/// What a too-dark screen is set to when the user clicks the fix (automatic brightening: `quick::AUTO_TO`).
const BRIGHT: u64 = 70;

/// `quick::brightness`: the built-in panel's backlight from sysfs (no process started).
pub fn level() -> Option<f64> {
    backlight(&Ctx::new(None, Default::default())).map(|(_, b, max)| b as f64 / max as f64)
}
/// GNOME's default blanking delay; Settings offers nothing under a minute.
const BLANK_SECS: u32 = 300;

const NOBODY: &str = "Nobody is signed in at the screen, so there were no screen settings to check.";

#[derive(Debug, Default, PartialEq)]
pub struct Screens {
    /// Connectors of the monitors that are plugged in.
    pub connected: Vec<String>,
    /// Logical monitors in use: (their connectors, scale, transform).
    pub active: Vec<(Vec<String>, f64, u32)>,
}

/// `gdbus call … GetCurrentState` text: `(uint32 serial, [(('DP-1', vendor, product, serial), [modes], {props}), …],
/// [(x, y, scale, uint32 transform, primary, [('DP-1', vendor, product, serial)], {props}), …], {props})`. GVariant
/// text annotates the type of the first element of an array only, so `uint32 ` may or may not be there.
pub fn parse_state(text: &str) -> Screens {
    let connected = text.split("(('").skip(1).filter_map(|t| t.split('\'').next().map(String::from)).collect();
    let logical = |t: &str| -> Option<(Vec<String>, f64, u32)> {
        let mut f = t.splitn(6, ", ");
        f.next()?.parse::<i32>().ok()?;
        f.next()?.parse::<i32>().ok()?;
        let scale = f.next()?.parse::<f64>().ok()?;
        let transform = f.next()?.trim_start_matches("uint32 ").parse::<u32>().ok()?;
        matches!(f.next()?, "true" | "false").then_some(())?;
        let list = f.next()?.strip_prefix('[')?;
        let conns = list[..list.find(']')?].split("('").skip(1).filter_map(|m| m.split('\'').next().map(String::from)).collect();
        Some((conns, scale, transform))
    };
    Screens { connected, active: text.match_indices('(').filter_map(|(i, _)| logical(&text[i + 1..])).collect() }
}

fn state(c: &mut Ctx, s: &session::Session) -> Option<Screens> {
    let cmd = ["gdbus", "call", "--session", "--dest", "org.gnome.Mutter.DisplayConfig", "--object-path", "/org/gnome/Mutter/DisplayConfig", "--method", "org.gnome.Mutter.DisplayConfig.GetCurrentState"];
    session::run_as(c, s, &cmd).ok().map(|t| parse_state(&t))
}

/// A laptop's own panel is turned off on purpose while its lid is closed.
fn lid_closed(c: &Ctx) -> bool {
    std::fs::read_dir(c.path("/proc/acpi/button/lid")).into_iter().flatten().flatten().any(|e| {
        c.read(&format!("/proc/acpi/button/lid/{}/state", e.file_name().to_string_lossy())).contains("closed")
    })
}

/// Connected monitors no logical monitor uses (the built-in panel left out while the lid is closed).
pub fn unused(s: &Screens, lid_closed: bool) -> Vec<String> {
    let builtin = |n: &str| ["eDP", "LVDS", "DSI"].iter().any(|p| n.starts_with(p));
    s.connected.iter().filter(|m| !s.active.iter().any(|(c, ..)| c.contains(m)) && !(lid_closed && builtin(m))).cloned().collect()
}

/// xrandr's name for a Mutter transform 1-3 (counter-clockwise like RandR: 90° = left).
fn xrandr_rotation(t: u32) -> Option<&'static str> {
    ["normal", "left", "inverted", "right"].get(t as usize).copied()
}

fn screens(c: &mut Ctx) -> Vec<Finding> {
    let Some(s) = c.session() else { return vec![Finding::ok("display.screens", Layer::Local, NOBODY, json!({}))] };
    let Some(st) = state(c, &s) else { return vec![Finding::ok("display.screens_unknown", Layer::Local, "The screen layout couldn't be read.", json!({}))] };
    let off = unused(&st, lid_closed(c));
    let v = json!({"session": s.kind, "connected": st.connected, "in_use": st.active.iter().map(|(m, scale, t)| json!({"monitors": m, "scale": scale, "transform": t})).collect::<Vec<_>>()});
    if let Some((m, _, t)) = st.active.iter().find(|(_, _, t)| *t != 0) {
        c.bad = json!({"session": s.kind, "monitors": m, "transform": t});
        return vec![Finding::bad("display.rotated", Layer::Local, "The screen picture is turned sideways or upside down.", v)];
    }
    if let Some(m) = off.first() {
        c.bad = json!({"session": s.kind, "monitor": m, "next_to": st.active.first().and_then(|a| a.0.first())});
        return vec![Finding::bad("display.screen_unused", Layer::Local, &format!("The display on {m} is connected but shows nothing."), v)];
    }
    vec![Finding::ok("display.screens", Layer::Local, "The screen is the right way up and every connected display is in use.", v)]
}

const WAYLAND: &str = "On Wayland, only Settings can change the screen layout.";

fn xrandr(c: &mut Ctx, j: &mut Journal, fix: &str, s: &session::Session, change: Vec<Vec<&str>>, undo: Vec<Vec<&str>>) -> Result<(), FixOutcome> {
    let undo = undo.iter().map(|u| s.argv(u, session::TIMEOUT_SECS, c.admin)).collect();
    j.record(fix, Undo::Exec { cmds: undo }).map_err(|e| Failed(format!("Could not save the undo record, so nothing was changed ({e}).")))?;
    for cmd in change {
        session::run_as(c, s, &cmd).map_err(|e| Failed(format!("Changing the screen failed: {e}")))?;
    }
    Ok(())
}

fn fix_rotation(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let Some(s) = c.session() else { return Skipped("Nobody is signed in at the screen.".into()) };
    if s.kind != "x11" {
        return Skipped(WAYLAND.into());
    }
    let monitors: Vec<String> = c.bad["monitors"].as_array().into_iter().flatten().filter_map(|m| m.as_str().map(String::from)).collect();
    // Flipped (mirror-image) transforms 4-7 are left to the user.
    let Some(old) = c.bad["transform"].as_u64().filter(|t| (1..=3).contains(t)).and_then(|t| xrandr_rotation(t as u32)) else {
        return Skipped("The screen is mirrored as well as turned; change it in Settings.".into());
    };
    let cmd = |r: &'static str| monitors.iter().map(|m| vec!["xrandr", "--output", m.as_str(), "--rotate", r]).collect::<Vec<_>>();
    match xrandr(c, j, "fix_rotation", &s, cmd("normal"), cmd(old)) {
        Ok(()) => Applied("Turned the screen picture back the right way up.".into()),
        Err(e) => e,
    }
}

fn extend(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let Some(s) = c.session() else { return Skipped("Nobody is signed in at the screen.".into()) };
    if s.kind != "x11" {
        return Skipped(WAYLAND.into());
    }
    let Some(m) = c.bad["monitor"].as_str().map(String::from) else { return Skipped("Every connected display is in use.".into()) };
    let mut on = vec!["xrandr", "--output", &m, "--auto"];
    let next = c.bad["next_to"].as_str().map(String::from);
    if let Some(n) = &next {
        on.extend(["--right-of", n.as_str()]);
    }
    match xrandr(c, j, "extend_display", &s, vec![on], vec![vec!["xrandr", "--output", &m, "--off"]]) {
        Ok(()) => Applied(format!("Turned on the display on {m}.")),
        Err(e) => e,
    }
}

/// The first backlight with a usable range: (sysfs dir, brightness, max).
fn backlight(c: &Ctx) -> Option<(String, u64, u64)> {
    let mut names: Vec<String> = std::fs::read_dir(c.path("/sys/class/backlight")).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    names.into_iter().find_map(|n| {
        let d = format!("/sys/class/backlight/{n}");
        let (b, max) = (c.read(&format!("{d}/brightness")).parse().ok()?, c.read(&format!("{d}/max_brightness")).parse::<u64>().ok()?);
        (max > 0).then_some((d, b, max))
    })
}

fn brightness(c: &mut Ctx) -> Vec<Finding> {
    let Some((dir, b, max)) = backlight(c) else {
        return vec![Finding::ok("display.brightness_unknown", Layer::Local, "This computer has no built-in screen brightness to check (an external monitor has its own buttons).", json!({}))];
    };
    let pct = b * 100 / max;
    let v = json!({"backlight": dir, "brightness": b, "max": max, "percent": pct});
    if pct <= DARK {
        c.bad = v.clone();
        return vec![Finding::bad("display.too_dark", Layer::Local, &format!("The screen brightness is at {pct}%."), v)];
    }
    vec![Finding::ok("display.brightness", Layer::Local, "The screen brightness is fine.", v)]
}

/// `ddcutil --brief getvcp 10`: `VCP 10 C <current> <max>` -> percent.
pub fn ddc_percent(out: &str) -> Option<u64> {
    let f: Vec<&str> = out.split_whitespace().collect();
    let [_, _, "C", cur, max, ..] = f.as_slice() else { return None };
    let (cur, max) = (cur.parse::<u64>().ok()?, max.parse::<u64>().ok()?);
    (max > 0).then(|| cur * 100 / max)
}

fn external(c: &mut Ctx) -> Vec<Finding> {
    if !c.path("/usr/bin/ddcutil").exists() {
        return vec![Finding::ok("display.external_unknown", Layer::Local, "An external monitor's brightness can't be read here (it has its own buttons).", json!({}))];
    }
    // shortcut: the first monitor ddcutil finds; use --display N for each if several external monitors matter.
    let pct = c.run(&["timeout", "8", "ddcutil", "--brief", "getvcp", "10"]).ok().and_then(|o| ddc_percent(&o));
    let v = json!({"percent": pct});
    match pct {
        Some(p) if p <= DARK => vec![Finding::bad("display.external_dark", Layer::Local, &format!("The external monitor's brightness is at {p}%."), v)],
        _ => vec![Finding::ok("display.external_brightness", Layer::Local, "The external monitor's brightness is fine (or it can't be read).", v)],
    }
}

/// The old value is kept in the backup folder and written back by the undo (as root, like the change).
fn turn_up(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let Some((dir, b, max)) = backlight(c) else { return Skipped("This computer's screen brightness can't be changed here.".into()) };
    if b * 100 / max > DARK {
        return Skipped("The screen brightness is already fine.".into());
    }
    let path = format!("{dir}/brightness");
    if let Err(e) = super::fixes::backup(c, j, "turn_up_brightness", &path, &b.to_string()) {
        return e;
    }
    let to = if c.answers.contains_key(crate::quick::AUTO) { (max as f64 * crate::quick::AUTO_TO).round() as u64 } else { max * BRIGHT / 100 };
    if let Err(e) = std::fs::write(c.path(&path), to.to_string()) {
        return Failed(format!("Turning the brightness up failed: {e}"));
    }
    match backlight(c) {
        Some((_, b, max)) if b * 100 / max > DARK => Applied(format!("Turned the screen brightness up to {}%.", b * 100 / max)),
        _ => Failed("Tried to turn the brightness up, but the screen is still dark.".into()),
    }
}

/// `uint32 30` -> 30.
fn uint(v: &str) -> Option<u32> {
    v.trim().trim_start_matches("uint32 ").parse().ok()
}

fn blanking(c: &mut Ctx) -> Vec<Finding> {
    let Some(s) = c.session() else { return vec![Finding::ok("display.blanking", Layer::Local, NOBODY, json!({}))] };
    let delay = session::gsettings(c, &s, "org.gnome.desktop.session").get("idle-delay").and_then(|v| uint(v));
    let v = json!({"idle_delay_s": delay});
    match delay {
        Some(d @ 1..=59) => {
            c.bad = v.clone();
            vec![Finding::bad("display.blank_too_soon", Layer::Local, &format!("The screen goes dark after only {d} seconds without use."), v)]
        }
        _ => vec![Finding::ok("display.blanking", Layer::Local, "The screen stays on long enough while it isn't used.", v)],
    }
}

fn longer_blank(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let Some(old) = c.bad["idle_delay_s"].as_u64().filter(|d| (1..60).contains(d)) else { return Skipped("The screen already stays on long enough.".into()) };
    let Some(s) = c.session() else { return Skipped("Nobody is signed in at the screen.".into()) };
    let (old, new) = (format!("uint32 {old}"), format!("uint32 {BLANK_SECS}"));
    match session::set_gsettings(c, j, &s, "longer_screen_blank", &[("org.gnome.desktop.session", "idle-delay", &old, &new)]) {
        Ok(()) => Applied("The screen now stays on for 5 minutes without use before it goes dark.".into()),
        Err(e) => e,
    }
}

/// Monitor scale beyond GNOME's 2x, or text scaled under 0.75 or over 2 times (Large Text is 1.25).
pub fn odd_scaling(scales: &[f64], text: Option<f64>) -> bool {
    scales.iter().any(|s| *s > 2.01) || text.is_some_and(|t| !(0.75..=2.0).contains(&t))
}

fn scaling(c: &mut Ctx) -> Vec<Finding> {
    let Some(s) = c.session() else { return vec![Finding::ok("display.scaling", Layer::Local, NOBODY, json!({}))] };
    let scales: Vec<f64> = state(c, &s).map(|st| st.active.iter().map(|a| a.1).collect()).unwrap_or_default();
    let text = session::gsettings(c, &s, "org.gnome.desktop.interface").get("text-scaling-factor").and_then(|v| v.parse::<f64>().ok());
    let v = json!({"monitor_scales": scales, "text_scaling_factor": text});
    if odd_scaling(&scales, text) {
        return vec![Finding::bad("display.scaling_odd", Layer::Local, "Text and pictures on the screen are set to an unusual size.", v)];
    }
    vec![Finding::ok("display.scaling", Layer::Local, "Text and pictures on the screen have a normal size.", v)]
}

/// `'Temperature': <uint32 2700>` in gsd-color's GetAll reply.
pub fn temperature(props: &str) -> Option<u32> {
    uint(props.split("'Temperature': <").nth(1)?.split('>').next()?)
}

fn night_light(c: &mut Ctx) -> Vec<Finding> {
    let Some(s) = c.session() else { return vec![Finding::ok("display.night_light_off", Layer::Local, NOBODY, json!({}))] };
    let on = session::gsettings(c, &s, "org.gnome.settings-daemon.plugins.color").get("night-light-enabled").is_some_and(|v| v == "true");
    let props = if on {
        let cmd = ["gdbus", "call", "--session", "--dest", "org.gnome.SettingsDaemon.Color", "--object-path", "/org/gnome/SettingsDaemon/Color", "--method", "org.freedesktop.DBus.Properties.GetAll", "org.gnome.SettingsDaemon.Color"];
        session::run_as(c, &s, &cmd).unwrap_or_default()
    } else {
        String::new()
    };
    let temp = temperature(&props);
    let v = json!({"enabled": on, "temperature_k": temp});
    // 6500 K is neutral; Night Light fades in, so only a clearly warm screen counts.
    if temp.is_some_and(|t| t < 5500) {
        c.bad = v.clone();
        return vec![Finding::bad("display.night_light", Layer::Local, "Night Light is on and makes the screen look orange.", v)];
    }
    vec![Finding::ok("display.night_light_off", Layer::Local, "Night Light isn't tinting the screen.", v)]
}

fn night_light_off(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    if c.bad["enabled"] != true {
        return Skipped("Night Light is off.".into());
    }
    let Some(s) = c.session() else { return Skipped("Nobody is signed in at the screen.".into()) };
    match session::set_gsettings(c, j, &s, "turn_off_night_light", &[("org.gnome.settings-daemon.plugins.color", "night-light-enabled", "true", "false")]) {
        Ok(()) => Applied("Switched Night Light off.".into()),
        Err(e) => e,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::linux::session::tests::{as_wayland, as_x11, gnome_wayland, gnome_x11};
    use crate::linux::tests::Fake;

    const GET_STATE: &str = "gdbus call --session --dest org.gnome.Mutter.DisplayConfig --object-path /org/gnome/Mutter/DisplayConfig --method org.gnome.Mutter.DisplayConfig.GetCurrentState";

    /// Laptop panel rotated left at 2x, HDMI monitor connected but unused (shape of Mutter 42's reply).
    const ROTATED: &str = "(uint32 7, [(('eDP-1', 'BOE', '0x0a2b', '0x00000000'), [('1920x1080@60.000', 1920, 1080, 60.0, 1.0, [1.0, 2.0], {'is-current': <true>})], {'is-builtin': <true>}), \
(('HDMI-1', 'DEL', 'U2415', 'ABC'), [('1920x1200@59.950', 1920, 1200, 59.95, 1.0, [1.0], {'is-preferred': <true>})], {})], \
[(0, 0, 2.0, uint32 1, true, [('eDP-1', 'BOE', '0x0a2b', '0x00000000')], @a{sv} {})], {'layout-mode': <uint32 1>})";

    #[test]
    fn mutter_state() {
        let s = parse_state(ROTATED);
        assert_eq!(s.connected, ["eDP-1", "HDMI-1"]);
        assert_eq!(s.active, [(vec!["eDP-1".to_string()], 2.0, 1)]);
        assert_eq!(unused(&s, false), ["HDMI-1"]);
        let mirror = parse_state("(uint32 2, [(('DP-1', 'a', 'b', 'c'), [], {}), (('DP-2', 'a', 'b', 'd'), [], {})], [(0, 0, 1.0, uint32 0, true, [('DP-1', 'a', 'b', 'c'), ('DP-2', 'a', 'b', 'd')], @a{sv} {}), (-1920, 0, 1.0, 0, false, [], {})], {})");
        assert_eq!(mirror.active[0].0, ["DP-1", "DP-2"]);
        assert!(unused(&mirror, false).is_empty(), "both show the same picture");
        let jetson = "(uint32 2, @a((ssss)a(siiddada{sv})a{sv}) [], @a(iiduba(ssss)a{sv}) [], {'renderer': <'xrandr'>, 'layout-mode': <uint32 2>})";
        assert_eq!(parse_state(jetson), Screens::default(), "no monitor attached");
        let closed = Screens { connected: vec!["eDP-1".into(), "DP-1".into()], active: vec![(vec!["DP-1".into()], 1.0, 0)] };
        assert!(unused(&closed, true).is_empty(), "the lid is closed: the panel is off on purpose");
        assert_eq!(xrandr_rotation(1), Some("left"));
    }

    #[test]
    fn rotated_on_x11_turns_back_with_the_undo_first() {
        let f = Fake::new("disp-rot");
        gnome_x11(&f);
        f.on(&as_x11(GET_STATE), Ok(ROTATED));
        let mut c = f.ctx();
        assert_eq!(screens(&mut c)[0].id, "display.rotated");
        f.on(&as_x11("xrandr --output eDP-1 --rotate normal"), Ok(""));
        let mut j = Journal::new("t", None);
        assert!(matches!(fix_rotation(&mut c, &mut j), Applied(_)));
        let Undo::Exec { cmds } = &j.entries[0].undo else { panic!() };
        assert_eq!(cmds[0].join(" "), as_x11("xrandr --output eDP-1 --rotate left"));
        assert_eq!(f.calls().last().unwrap(), &as_x11("xrandr --output eDP-1 --rotate normal"));
    }

    #[test]
    fn unused_monitor_on_x11_is_turned_on_and_wayland_is_left_to_the_user() {
        let f = Fake::new("disp-unused");
        gnome_x11(&f);
        f.on(&as_x11(GET_STATE), Ok(&ROTATED.replace("uint32 1, true", "uint32 0, true")));
        let mut c = f.ctx();
        let found = screens(&mut c);
        assert_eq!((found[0].id.as_str(), found[0].summary.as_str()), ("display.screen_unused", "The display on HDMI-1 is connected but shows nothing."));
        f.on(&as_x11("xrandr --output HDMI-1 --auto --right-of eDP-1"), Ok(""));
        let mut j = Journal::new("t", None);
        assert!(matches!(extend(&mut c, &mut j), Applied(_)));
        let Undo::Exec { cmds } = &j.entries[0].undo else { panic!() };
        assert_eq!(cmds[0].join(" "), as_x11("xrandr --output HDMI-1 --off"));

        let w = Fake::new("disp-unused-wl");
        gnome_wayland(&w);
        w.on(&as_wayland(GET_STATE), Ok(ROTATED));
        let mut c = w.ctx();
        assert_eq!(screens(&mut c)[0].id, "display.rotated");
        assert_eq!(fix_rotation(&mut c, &mut Journal::new("t", None)), Skipped(WAYLAND.into()));
        assert!(!w.calls().iter().any(|k| k.contains("xrandr")));
    }

    #[test]
    fn dark_backlight_is_turned_up_and_the_old_value_kept() {
        let f = Fake::new("disp-bright");
        f.file("/sys/class/backlight/intel_backlight/brightness", "5\n").file("/sys/class/backlight/intel_backlight/max_brightness", "96000\n");
        let mut c = f.ctx();
        assert_eq!(brightness(&mut c)[0].id, "display.too_dark");
        let mut j = Journal::new("t", None);
        assert_eq!(turn_up(&mut c, &mut j), Applied("Turned the screen brightness up to 70%.".into()));
        let Undo::File { path, backup } = &j.entries[0].undo else { panic!() };
        assert!(path.ends_with("sys/class/backlight/intel_backlight/brightness"));
        assert_eq!(std::fs::read_to_string(backup).unwrap(), "5");
        assert_eq!(ddc_percent("VCP 10 C 5 100\n"), Some(5));
        assert_eq!(ddc_percent("VCP 10 ERR\n"), None);
    }

    #[test]
    fn automatic_brightening_aims_low() {
        let f = Fake::new("disp-auto");
        f.file("/sys/class/backlight/intel_backlight/brightness", "0\n").file("/sys/class/backlight/intel_backlight/max_brightness", "96000\n");
        let mut c = f.ctx();
        c.answers.insert(crate::quick::AUTO.into(), "yes".into());
        assert_eq!(turn_up(&mut c, &mut Journal::new("t", None)), Applied("Turned the screen brightness up to 15%.".into()));
    }

    #[test]
    fn blanking_scaling_and_night_light_on_wayland() {
        let f = Fake::new("disp-wl");
        gnome_wayland(&f);
        f.on(&as_wayland(GET_STATE), Ok("(uint32 2, [], [(0, 0, 1.0, uint32 0, true, [('eDP-1', 'a', 'b', 'c')], @a{sv} {})], {})"));
        f.on(&as_wayland("gsettings list-recursively org.gnome.desktop.session"), Ok("org.gnome.desktop.session idle-delay uint32 15\n"));
        f.on(&as_wayland("gsettings list-recursively org.gnome.desktop.interface"), Ok("org.gnome.desktop.interface text-scaling-factor 2.5\n"));
        let mut c = f.ctx();
        let q: Vec<String> = quick(&mut c).into_iter().filter(|f| !f.ok).map(|f| f.id).collect();
        assert_eq!(q, ["display.blank_too_soon", "display.scaling_odd"]);
        blanking(&mut c);
        f.on(&as_wayland("gsettings set org.gnome.desktop.session idle-delay uint32 300"), Ok(""));
        let mut j = Journal::new("t", None);
        assert!(matches!(longer_blank(&mut c, &mut j), Applied(_)));
        let Undo::Exec { cmds } = &j.entries[0].undo else { panic!() };
        assert_eq!(cmds[0].join(" "), as_wayland("gsettings set org.gnome.desktop.session idle-delay uint32 15"));
        assert!(odd_scaling(&[3.0], Some(1.0)) && !odd_scaling(&[2.0, 1.25], Some(1.25)) && odd_scaling(&[], Some(0.5)));

        f.on(&as_wayland("gsettings list-recursively org.gnome.settings-daemon.plugins.color"), Ok("org.gnome.settings-daemon.plugins.color night-light-enabled true\n"));
        let get_all = "gdbus call --session --dest org.gnome.SettingsDaemon.Color --object-path /org/gnome/SettingsDaemon/Color --method org.freedesktop.DBus.Properties.GetAll org.gnome.SettingsDaemon.Color";
        f.on(&as_wayland(get_all), Ok("({'NightLightActive': <true>, 'Temperature': <uint32 2700>, 'DisabledUntilTomorrow': <false>},)\n"));
        assert_eq!(night_light(&mut c)[0].id, "display.night_light");
        f.on(&as_wayland(get_all), Ok("({'NightLightActive': <false>, 'Temperature': <uint32 6500>},)\n"));
        assert!(night_light(&mut c)[0].ok, "enabled, but outside its hours");
    }
}
