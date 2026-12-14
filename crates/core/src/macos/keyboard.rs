//! Category "keyboard": keyboard and accessibility helpers, the input source and key repeat, read as the user.
//! Helpers: Sticky Keys, Slow Keys, Mouse Keys (com.apple.universalaccess stickyKey / slowKey / mouseDriver, Apple's
//! Accessibility payload keys), Speak Selection (com.apple.speech.synthesis.general.prefs
//! SpokenUIUseSpeakingHotKeyFlag), VoiceOver (its process) and Zoom (universalaccess closeViewZoomFactor above 1: the
//! screen is magnified; macOS has no way to zoom back out from outside, so that one ends with the steps).
//! Input source: com.apple.HIToolbox AppleCurrentKeyboardLayoutInputSourceID against the first enabled keyboard
//! layout; key repeat: NSGlobalDomain KeyRepeat / InitialKeyRepeat (the slider writes 2-120 and 15-120).
//!
//! Someone may need a helper: one is only switched off without asking when it went on recently. macOS keeps a dated
//! on/off history per helper in universalaccess `History` (seen for MouseKeys on macOS 26.7; StickyKeys and SlowKeys
//! are read the same way if present); everything else needs a yes to `confirm_accessibility_off`, and the quick check
//! only flags the recent ones.

use super::{Ctx, read, run, session};
use crate::engine::{Fix, FixOutcome, Probe};
use crate::journal::{Journal, Undo};
use crate::{Finding, Layer, NeedsUser};
use FixOutcome::*;
use serde_json::{Value, json};

pub const RULES: &str = include_str!("../../../../rules/macos/keyboard.toml");

pub const PROBES: &[Probe<Ctx>] = &[
    Probe { name: "accessibility_recent", description: "Checking for keyboard and screen helpers switched on by accident", run: recent },
    Probe { name: "zoom", description: "Checking the screen is not zoomed in", run: zoom },
    Probe { name: "keyboard_layout", description: "Checking the keyboard language", run: layout },
    Probe { name: "key_repeat", description: "Checking that held keys repeat normally", run: repeat },
    Probe { name: "accessibility", description: "Checking keyboard and screen helpers (Sticky Keys, VoiceOver, ...)", run: all },
];

pub const FIXES: &[Fix<Ctx>] = &[Fix { name: "reset_accessibility_toggle", description: "Switch keyboard and screen helpers off (asks first unless one just went on)", run: reset }];

/// Read-only quick check: helpers that went on recently, a magnified screen, the keyboard language.
pub fn quick(c: &mut Ctx) -> Vec<Finding> {
    [recent(c), zoom(c), layout(c)].concat()
}

/// A helper switched on within this many days counts as "recent" (as on Windows).
const RECENT_DAYS: i64 = 3;

const UA: &str = "com.apple.universalaccess";
const SPEECH: &str = "com.apple.speech.synthesis.general.prefs";
const VOICEOVER_STARTER: &str = "/System/Library/CoreServices/VoiceOver.app/Contents/MacOS/VoiceOverStarter";

/// (id, preferences domain, key, History name, plain name) of each helper switched with `defaults`.
const HELPERS: &[(&str, &str, &str, &str, &str)] = &[
    ("sticky_keys", UA, "stickyKey", "StickyKeys", "Sticky Keys"),
    ("slow_keys", UA, "slowKey", "SlowKeys", "Slow Keys"),
    ("mouse_keys", UA, "mouseDriver", "MouseKeys", "Mouse Keys"),
    ("speak_selection", SPEECH, "SpokenUIUseSpeakingHotKeyFlag", "", "Speak Selection"),
];

#[derive(Debug, Clone, PartialEq)]
pub struct On {
    pub id: String,
    pub name: String,
    pub recent: bool,
}

/// Days since 1970-01-01 of a "YYYY-MM-DD HH:MM:SS" History date (local time read as UTC: hours off at most).
fn day(date: &str) -> Option<i64> {
    let mut p = date.get(..10)?.split('-').map(|x| x.parse::<i64>().ok());
    let (y, m, d) = (p.next()??, p.next()??, p.next()??);
    // Days from civil (Howard Hinnant's algorithm).
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    Some(era * 146097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719468)
}

fn today() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64 / 86400).unwrap_or(0)
}

/// Switched on within RECENT_DAYS: the History's latest switch to on (an entry on after one off) is that recent.
pub fn went_on_recently(history: &Value, now_day: i64) -> bool {
    let h: Vec<&Value> = history.as_array().into_iter().flatten().collect();
    h.windows(2).rev().find(|w| !read::on(&w[0]["State"]) && read::on(&w[1]["State"])).and_then(|w| day(w[1]["Date"].as_str()?)).is_some_and(|d| now_day - d <= RECENT_DAYS)
}

/// Helpers that are on, from the two preference domains and whether VoiceOver runs.
pub fn helpers_on(ua: &Value, speech: &Value, voiceover: bool, now_day: i64) -> Vec<On> {
    let mut out: Vec<On> = HELPERS
        .iter()
        .filter(|(_, dom, key, ..)| read::on(&(if *dom == UA { ua } else { speech })[*key]))
        .map(|(id, _, _, hist, name)| On { id: id.to_string(), name: name.to_string(), recent: !hist.is_empty() && went_on_recently(&ua["History"][*hist], now_day) })
        .collect();
    if voiceover {
        out.push(On { id: "voiceover".into(), name: "VoiceOver".into(), recent: false });
    }
    out
}

/// "Sticky Keys", "Sticky Keys and Slow Keys", "A, B and C".
pub fn names(on: &[On]) -> String {
    match on {
        [] => String::new(),
        [one] => one.name.clone(),
        [rest @ .., last] => format!("{} and {}", rest.iter().map(|o| o.name.as_str()).collect::<Vec<_>>().join(", "), last.name),
    }
}

fn voiceover_running() -> bool {
    run("pgrep", &["-x", "VoiceOver"]).is_ok()
}

const NOBODY: &str = "Nobody is signed in at the screen, so there were no keyboard settings to check.";

/// The helpers that are on, or None when nobody is signed in at the screen.
fn state() -> Option<(Value, Vec<On>)> {
    let ua = read::user_prefs(UA)?;
    let speech = read::user_prefs(SPEECH).unwrap_or_default();
    let on = helpers_on(&ua, &speech, voiceover_running(), today());
    Some((ua, on))
}

fn evidence(on: &[On]) -> Value {
    json!({"uid": session::console().map(|s| s.uid), "on": on.iter().map(|f| json!({"id": f.id, "name": f.name, "recent": f.recent})).collect::<Vec<_>>()})
}

fn recent(c: &mut Ctx) -> Vec<Finding> {
    let Some((_, on)) = state() else { return vec![Finding::ok("keyboard.no_recent_helper", Layer::Local, NOBODY, json!({}))] };
    let on: Vec<On> = on.into_iter().filter(|f| f.recent).collect();
    c.bad = evidence(&on);
    if on.is_empty() {
        vec![Finding::ok("keyboard.no_recent_helper", Layer::Local, "No keyboard or screen helper was switched on recently.", c.bad.clone())]
    } else {
        vec![Finding::bad("keyboard.accessibility_recent", Layer::Local, &format!("{} went on recently.", names(&on)), c.bad.clone())]
    }
}

fn all(c: &mut Ctx) -> Vec<Finding> {
    let Some((_, on)) = state() else { return vec![Finding::ok("keyboard.no_helper", Layer::Local, NOBODY, json!({}))] };
    c.bad = evidence(&on);
    if on.is_empty() {
        vec![Finding::ok("keyboard.no_helper", Layer::Local, "No keyboard or screen helper is switched on.", c.bad.clone())]
    } else {
        vec![Finding::bad("keyboard.accessibility_on", Layer::Local, &format!("{} is switched on.", names(&on)), c.bad.clone())]
    }
}

pub fn zoom_of(ua: &Value) -> Finding {
    let factor = read::num(&ua["closeViewZoomFactor"]).unwrap_or(1.0);
    let v = json!({"zoom_factor": factor});
    if factor > 1.01 {
        Finding::bad("keyboard.zoomed_in", Layer::Local, "The screen is zoomed in (magnified) with Zoom.", v)
    } else {
        Finding::ok("keyboard.zoom", Layer::Local, "The screen is not zoomed in.", v)
    }
}

fn zoom(_: &mut Ctx) -> Vec<Finding> {
    match read::user_prefs(UA) {
        Some(ua) => vec![zoom_of(&ua)],
        None => vec![Finding::ok("keyboard.zoom", Layer::Local, NOBODY, json!({}))],
    }
}

/// The input source id of a keyboard layout entry ("KeyboardLayout Name" = "U.S." -> com.apple.keylayout.US).
/// shortcut: names with spaces or punctuation are matched with those removed; upgrade to TIS if one is missed.
fn layout_id(entry: &Value) -> Option<String> {
    let name = entry["KeyboardLayout Name"].as_str()?;
    Some(format!("com.apple.keylayout.{}", name.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').collect::<String>()))
}

/// Another language than the usual one: more than one keyboard layout enabled and the current one isn't the first.
pub fn layout_of(hitoolbox: &Value) -> Finding {
    let layouts: Vec<String> = hitoolbox["AppleEnabledInputSources"].as_array().into_iter().flatten().filter(|e| e["InputSourceKind"] == "Keyboard Layout").filter_map(layout_id).collect();
    let current = hitoolbox["AppleCurrentKeyboardLayoutInputSourceID"].as_str().unwrap_or("");
    let v = json!({"current": current, "layouts": layouts});
    if layouts.len() > 1 && layouts.iter().any(|l| l == current) && layouts[0] != current {
        Finding::bad("keyboard.wrong_layout", Layer::Local, "The keyboard is switched to another language than the usual one.", v)
    } else {
        Finding::ok("keyboard.layout", Layer::Local, "The keyboard uses its usual language.", v)
    }
}

fn layout(_: &mut Ctx) -> Vec<Finding> {
    match read::user_prefs("com.apple.HIToolbox") {
        Some(h) => vec![layout_of(&h)],
        None => vec![Finding::ok("keyboard.layout", Layer::Local, NOBODY, json!({}))],
    }
}

/// Key repeat off (a delay beyond the slider: what "Off" stores) or faster than the slider allows.
pub fn repeat_of(global: &Value) -> Finding {
    let (rate, delay) = (read::num(&global["KeyRepeat"]), read::num(&global["InitialKeyRepeat"]));
    let v = json!({"KeyRepeat": rate, "InitialKeyRepeat": delay});
    if rate.is_some_and(|r| r > 120.0) || delay.is_some_and(|d| d > 120.0) {
        Finding::bad("keyboard.repeat_off", Layer::Local, "Holding a key down doesn't repeat it: key repeat is off.", v)
    } else if rate.is_some_and(|r| r < 2.0) || delay.is_some_and(|d| d < 15.0) {
        Finding::bad("keyboard.repeat_extreme", Layer::Local, "Key repeat is set faster than the keyboard settings allow, so keys repeat by themselves.", v)
    } else {
        Finding::ok("keyboard.repeat", Layer::Local, "Held keys repeat normally.", v)
    }
}

fn repeat(_: &mut Ctx) -> Vec<Finding> {
    match read::user_prefs("NSGlobalDomain") {
        Some(g) => vec![repeat_of(&g)],
        None => vec![Finding::ok("keyboard.repeat", Layer::Local, NOBODY, json!({}))],
    }
}

/// argv (as the user) that switches one helper on or off.
fn switch(id: &str, on: bool) -> Option<Vec<&'static str>> {
    if id == "voiceover" {
        // VoiceOverStarter toggles VoiceOver, like Command-F5.
        return Some(vec![VOICEOVER_STARTER]);
    }
    let (_, dom, key, ..) = HELPERS.iter().find(|h| h.0 == id)?;
    Some(vec!["/usr/bin/defaults", "write", dom, key, "-bool", if on { "true" } else { "false" }])
}

fn reset(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let on: Vec<On> = c.bad["on"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|f| On { id: f["id"].as_str().unwrap_or("").into(), name: f["name"].as_str().unwrap_or("").into(), recent: f["recent"] == true })
        .filter(|f| switch(&f.id, false).is_some())
        .collect();
    if on.is_empty() {
        return Skipped("No keyboard or screen helper is switched on.".into());
    }
    let names = names(&on);
    let Some(s) = session::console() else { return Skipped("Nobody is signed in at the screen.".into()) };
    if c.bad["uid"].as_u64() != Some(s.uid as u64) || crate::run_user().is_some_and(|u| u != s.uid.to_string()) {
        return Skipped(format!("{names} belongs to the person signed in at this Mac; only they can switch it off."));
    }
    if on.iter().any(|f| !f.recent) {
        const KIND: &str = "confirm_accessibility_off";
        // Whole sentences, not grammar pieces: each one is translated as it is (i18n.rs).
        let prompt = if on.len() > 1 {
            format!("{names} are switched on. Switch them off? If you use them on purpose, choose No.")
        } else {
            format!("{names} is switched on. Switch it off? If you use it on purpose, choose No.")
        };
        let question = format!("{} {prompt}", s.uid);
        if c.answers.get(KIND).is_some_and(|a| !crate::is_yes(a)) {
            let _ = crate::take_question(KIND);
            return Skipped(format!("You chose to keep {names} on."));
        }
        if !crate::approved(c.answers.get(KIND), KIND, &question) {
            crate::ask(KIND, &question);
            return NeedsUser(NeedsUser { router: None, kind: KIND.into(), options: vec![], ssid: None, query: None, prompt });
        }
    }
    let admin = super::is_root();
    let undo: Vec<Vec<String>> = on.iter().filter_map(|f| switch(&f.id, true)).map(|cmd| s.argv(&cmd, admin)).collect();
    if let Err(e) = j.record("reset_accessibility_toggle", Undo::Exec { cmds: undo }) {
        return Failed(format!("Could not save the undo record, so nothing was changed ({e})."));
    }
    for f in &on {
        if let Err(e) = s.run(&switch(&f.id, false).unwrap_or_default(), session::TIMEOUT_SECS) {
            return Failed(format!("Switching {names} off failed: {e}"));
        }
    }
    std::thread::sleep(std::time::Duration::from_secs(1));
    let left = state().map(|x| x.1).unwrap_or_default();
    if on.iter().any(|f| left.iter().any(|l| l.id == f.id)) {
        return Failed(format!("Tried to switch {names} off, but macOS still has it on."));
    }
    Applied(format!("Switched {names} off."))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hist(entries: &[(&str, bool)]) -> Value {
        json!(entries.iter().map(|(d, s)| json!({"Date": d, "Reason": "LoadingPrefsA", "State": s})).collect::<Vec<_>>())
    }

    #[test]
    fn history_dates() {
        assert_eq!(day("1970-01-02 00:00:00"), Some(1));
        assert_eq!(day("2026-11-28 20:44:41"), Some(20785));
        let now = day("2026-11-28 12:00:00").unwrap();
        assert!(went_on_recently(&hist(&[("2026-11-20 10:00:00", false), ("2026-11-27 09:00:00", true), ("2026-11-28 09:00:00", true)]), now));
        assert!(!went_on_recently(&hist(&[("2026-11-01 10:00:00", false), ("2026-11-02 09:00:00", true), ("2026-11-28 09:00:00", true)]), now), "on for weeks");
        assert!(!went_on_recently(&hist(&[("2026-11-27 18:48:14", false), ("2026-11-28 20:44:41", false)]), now), "this Mac: never on");
        assert!(!went_on_recently(&Value::Null, now));
    }

    #[test]
    fn helpers_and_recent() {
        let now = day("2026-11-28 12:00:00").unwrap();
        let ua = json!({"stickyKey": true, "slowKey": false, "mouseDriver": 1,
                        "History": {"MouseKeys": [{"Date": "2026-11-27 18:00:00", "State": false}, {"Date": "2026-11-28 08:00:00", "State": true}]}});
        let on = helpers_on(&ua, &json!({"SpokenUIUseSpeakingHotKeyFlag": true}), true, now);
        let ids: Vec<(&str, bool)> = on.iter().map(|o| (o.id.as_str(), o.recent)).collect();
        assert_eq!(ids, [("sticky_keys", false), ("mouse_keys", true), ("speak_selection", false), ("voiceover", false)]);
        assert_eq!(names(&on[..2]), "Sticky Keys and Mouse Keys");
        assert_eq!(names(&on), "Sticky Keys, Mouse Keys, Speak Selection and VoiceOver");
        assert!(helpers_on(&json!({}), &json!({}), false, now).is_empty());
    }

    #[test]
    fn zoom_layout_repeat() {
        assert_eq!(zoom_of(&json!({"closeViewZoomFactor": 2.5})).id, "keyboard.zoomed_in");
        assert!(zoom_of(&json!({"closeViewZoomFactor": 1.0})).ok);
        let two = |cur: &str| json!({"AppleCurrentKeyboardLayoutInputSourceID": cur, "AppleEnabledInputSources": [
            {"InputSourceKind": "Keyboard Layout", "KeyboardLayout ID": 0, "KeyboardLayout Name": "U.S."},
            {"Bundle ID": "com.apple.CharacterPaletteIM", "InputSourceKind": "Non Keyboard Input Method"},
            {"InputSourceKind": "Keyboard Layout", "KeyboardLayout ID": 19456, "KeyboardLayout Name": "Russian"}]});
        assert!(layout_of(&two("com.apple.keylayout.US")).ok);
        assert_eq!(layout_of(&two("com.apple.keylayout.Russian")).id, "keyboard.wrong_layout");
        assert!(layout_of(&two("com.apple.keylayout.Dvorak")).ok, "a layout we can't place: not flagged");
        assert!(repeat_of(&json!({})).ok, "defaults");
        assert!(repeat_of(&json!({"KeyRepeat": 2, "InitialKeyRepeat": 15})).ok);
        assert_eq!(repeat_of(&json!({"KeyRepeat": 300000})).id, "keyboard.repeat_off");
        assert_eq!(repeat_of(&json!({"KeyRepeat": 0})).id, "keyboard.repeat_extreme");
    }

    #[test]
    fn switches() {
        assert_eq!(switch("sticky_keys", false).unwrap(), ["/usr/bin/defaults", "write", UA, "stickyKey", "-bool", "false"]);
        assert_eq!(switch("speak_selection", true).unwrap()[3], "SpokenUIUseSpeakingHotKeyFlag");
        assert_eq!(switch("voiceover", false).unwrap(), [VOICEOVER_STARTER]);
        assert!(switch("zoom", false).is_none());
    }
}
