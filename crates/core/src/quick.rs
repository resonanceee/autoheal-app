//! Quick checks: cheap, read-only looks at one category that the service runs in the background while a GUI is
//! open. They never fix anything; what they find becomes a flagged row in the GUI (`status.flagged`, `flagged` events).

use serde::{Deserialize, Serialize};

/// One problem a quick check found. `(category, root_cause)` identifies it; `title` is the GUI row's text for
/// categories without a row of their own (e.g. "Your camera is turned off"), `summary` the one-line reason.
/// `maybe_deliberate` (from the rule): the state may be the user's choice (WiFi switched off), so the GUI words it as a
/// possible problem. Left out of the JSON when false.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Flag {
    pub category: String,
    pub root_cause: String,
    pub title: String,
    pub summary: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub maybe_deliberate: bool,
    /// Raised because something tried to use what doesn't work (`usedetect`), not by a state check: quick-check
    /// rounds leave it alone; it clears when the condition ends. Sent only when true.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub in_use: bool,
    /// Set by the organisation (the rule's `policy`): never asked, never fixed, never shown as a background flag; the
    /// first scan lists it read-only. Sent only when true.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub policy: bool,
}

impl Flag {
    pub fn new(category: &str, root_cause: &str, title: &str, summary: &str) -> Self {
        Flag { category: category.into(), root_cause: root_cause.into(), title: title.into(), summary: summary.into(), maybe_deliberate: false, in_use: false, policy: false }
    }
}

/// What Autoheal says about a state the organisation set (`Flag::policy`) instead of offering a fix.
pub const ORGANISATION: &str = "Your organisation set this. Ask your IT department.";

/// What the user said about a possibly deliberate state (the first scan's "Is this on purpose?", a flag's keep, a fix),
/// or that the organisation set it. One per (category, root_cause) in a user's baseline.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Decision {
    /// On purpose: the state is the baseline, never flagged while it stays.
    Keep,
    /// Fixed: the baseline is the state without it, so it is flagged when it comes back.
    Fixed,
    /// The organisation's (`Flag::policy`): never flagged, never offered as a fix.
    Policy,
}

/// One baseline entry: the rule, the observed state (the flag's summary when it was recorded, for Settings and
/// History; the comparison is by rule), the decision and when (Unix seconds).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    pub category: String,
    pub root_cause: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub state: String,
    pub decision: Decision,
    #[serde(default)]
    pub at: u64,
}

impl Choice {
    pub fn of(f: &Flag, decision: Decision, at: u64) -> Choice {
        let decision = if f.policy { Decision::Policy } else { decision };
        Choice { category: f.category.clone(), root_cause: f.root_cause.clone(), title: f.title.clone(), state: f.summary.clone(), decision, at }
    }
}

/// Whether a background flag shows for a user whose baseline is `baseline` (None: none yet, before their first scan or
/// right after an update; the service builds it then). Real faults always; the organisation's never; a possibly
/// deliberate state only when it departs from the baseline in the problem direction: it is there now and the baseline
/// has it absent or fixed (mic on in the baseline, muted now). Kept on purpose and still so: nothing. The tour's opt-ins
/// (`OPT_IN`) also keep their own switch (`Flags::hidden_from`) and are never baseline entries unless kept from a flag.
pub fn deviates(category: &str, root_cause: &str, maybe_deliberate: bool, policy: bool, baseline: Option<&[Choice]>) -> bool {
    let kept = baseline.is_some_and(|b| b.iter().any(|c| c.category == category && c.root_cause == root_cause && c.decision != Decision::Fixed));
    !policy && !kept && (!maybe_deliberate || baseline.is_some())
}

/// The baseline a user without one gets from what the checks see now (an update from a version without baselines, or
/// another user of a computer whose first scan is done): every possibly deliberate or organisation state there now
/// counts as kept, so nobody gets a flood of questions after updating. `extra`: entries they had already (dismissed).
pub fn baseline_from(flags: &[Flag], mut extra: Vec<Choice>, at: u64) -> Vec<Choice> {
    for f in flags.iter().filter(|f| (f.maybe_deliberate || f.policy) && !f.in_use && !OPT_IN.contains(&f.root_cause.as_str())) {
        if !extra.iter().any(|c| c.category == f.category && c.root_cause == f.root_cause) {
            extra.push(Choice::of(f, Decision::Keep, at));
        }
    }
    extra
}

/// The internet watcher's flag (and the internet quick check's): one key for "the internet is down", whatever the
/// repair later finds, so the watcher and the quick check never show two internet problems at once.
pub fn internet_down() -> Flag {
    Flag::new("internet", "internet.down", "The internet isn't working", "The internet stopped working.")
}

/// Read-only: must never change the machine, and should return well within 3 s (the service gives up after that
/// and skips the category on its next round). Empty = nothing wrong (or nothing checked for that category).
/// Internet: one key, `internet.down`, the same as the watcher's. Every other category: its read-only `QUICK` probes,
/// each failing finding with a rule becomes a flag titled by that rule (`win::categories::quick_check`).
pub fn quick_check(category: &str) -> Vec<Flag> {
    quick_check_with(category, &[])
}

/// Root causes the quick checks leave out unless the user opted in (the service passes them per its users' prefs):
/// a very dark screen (`auto_brightness`; the service also brightens it in the background for the opted-in user at
/// the screen, `auto_fix`) and Bluetooth switched off (`warn_bluetooth`; only flagged, never switched on unasked).
pub const OPT_IN: &[&str] = &[TOO_DARK, BLUETOOTH_OFF[0], BLUETOOTH_OFF[1], BLUETOOTH_OFF[2]];
pub const TOO_DARK: &str = "display.too_dark";
/// Bluetooth switched off, by the user, airplane mode or a key: often on purpose, so flagged only for who asked.
pub const BLUETOOTH_OFF: [&str; 3] = ["bluetooth.off", "bluetooth.airplane_mode", "bluetooth.radio_hw_off"];

/// The opt-in root causes a user's two preferences turn on.
pub fn opted_in(auto_brightness: bool, warn_bluetooth: bool) -> Vec<&'static str> {
    OPT_IN.iter().copied().filter(|r| if *r == TOO_DARK { auto_brightness } else { warn_bluetooth }).collect()
}

/// The user signed in at the screen, named as the service names its callers (Windows: SID; Linux, macOS: uid). None:
/// nobody (a login window, a remote session only).
pub fn screen_user() -> Option<String> {
    #[cfg(windows)]
    return crate::win::slow::console_sid();
    #[cfg(target_os = "linux")]
    return crate::linux::session::active(&mut crate::linux::Ctx::new(None, Default::default())).map(|s| s.uid.to_string());
    #[cfg(target_os = "macos")]
    return crate::macos::session::console().map(|s| s.uid.to_string());
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    None
}

/// Automatic brightening only for a screen dimmed to (almost) nothing, below this (0..1): it never fights a user who
/// likes it dim but still visible (the opt-in flag still shows anything up to the display check's 10%).
pub const AUTO_BELOW: f64 = 0.02;
/// ...and only up to this: low but readable, two of a Mac's 16 brightness-key steps above 0, and above the 10% the
/// display check calls very dark, so the run's own after-check passes and no round flags it right after.
pub const AUTO_TO: f64 = 0.15;
/// The answer an automatic run passes, so `turn_up_brightness` aims at `AUTO_TO` instead of the 70% of a fix the user
/// clicked.
pub const AUTO: &str = "auto";
/// How often the service reads the brightness for automatic brightening: a dimmed screen is brightened within ~30 s
/// where the read is cheap (macOS: one CoreBrightness read, Linux: sysfs). Windows reads it through PowerShell (WMI),
/// so there it keeps the quick rounds' 5 minutes.
pub const BRIGHTNESS_EVERY: std::time::Duration = std::time::Duration::from_secs(if cfg!(windows) { 300 } else { 10 });

/// The built-in screen's brightness, 0..1; None: nothing to read (no built-in screen, lid closed, nobody at it).
pub fn brightness() -> Option<f64> {
    #[cfg(windows)]
    return crate::win::display::level();
    #[cfg(target_os = "linux")]
    return crate::linux::display::level();
    #[cfg(target_os = "macos")]
    return crate::macos::display::level();
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    None
}

/// A background repair of a problem the user opted in to (`OPT_IN`): a fix run of `category` only when its diagnosis
/// finds exactly `root_cause`, never another cause they didn't ask to have fixed, aiming low (`AUTO`). Saved like any
/// run (history, undo). None: it found another cause or none.
pub fn auto_fix(category: &str, root_cause: &str) -> Option<crate::Report> {
    let _ = (category, root_cause);
    #[cfg(windows)]
    return crate::win::categories::auto_fix(category, root_cause);
    #[cfg(target_os = "linux")]
    return crate::linux::categories::auto_fix(category, root_cause);
    #[cfg(target_os = "macos")]
    return crate::macos::categories::auto_fix(category, root_cause);
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    None
}

/// Whether a quick check flags `root_cause`: never one of the OS's `not_flagged` (hardware the computer may not have, a
/// deliberate low brightness), unless the user opted in to it.
#[cfg_attr(not(any(windows, target_os = "linux", target_os = "macos")), allow(dead_code))]
pub(crate) fn flagged(root_cause: &str, not_flagged: &[&str], opt_in: &[&str]) -> bool {
    !not_flagged.contains(&root_cause) || opt_in.contains(&root_cause)
}

/// Whether a quick check returns `f`: `flagged`. A state that may be the user's choice (`maybe_deliberate`: muted,
/// blocked permissions, a site blocked in the browser...) and the organisation's (`policy`) come back marked as such:
/// the first scan asks about them, and the service shows one in the background only when it departs from that user's
/// baseline (`deviates`, issue #53).
#[cfg_attr(not(any(windows, target_os = "linux", target_os = "macos")), allow(dead_code))]
pub(crate) fn background(f: &Flag, not_flagged: &[&str], opt_in: &[&str]) -> bool {
    flagged(&f.root_cause, not_flagged, opt_in)
}

/// `quick_check`, also flagging the root causes in `opt_in` (from `OPT_IN`) that it would otherwise leave out.
pub fn quick_check_with(category: &str, opt_in: &[&str]) -> Vec<Flag> {
    let _ = opt_in;
    match category {
        #[cfg(windows)]
        "internet" if !crate::win::dispatch::online() => vec![internet_down()],
        #[cfg(target_os = "linux")]
        "internet" if !crate::linux::online() => vec![internet_down()],
        #[cfg(target_os = "macos")]
        "internet" if !crate::macos::online() => vec![internet_down()],
        "internet" => Vec::new(),
        #[cfg(windows)]
        c => crate::win::categories::quick_check(c, opt_in).unwrap_or_default(),
        #[cfg(target_os = "linux")]
        c => crate::linux::categories::quick_check(c, opt_in).unwrap_or_default(),
        #[cfg(target_os = "macos")]
        c => crate::macos::categories::quick_check(c, opt_in).unwrap_or_default(),
        #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
        _ => Vec::new(),
    }
}

/// Before a round of quick_check calls: Windows reads every category's data in one PowerShell run (one start, the
/// categories side by side) and the quick_check calls that follow use it; a category it didn't get reads on its own.
/// Returns timings for the lab. Elsewhere nothing to do (the checks are in-process and fast).
pub fn prefetch(categories: &[&str]) -> serde_json::Value {
    #[cfg(windows)]
    return crate::win::categories::prefetch(categories);
    #[cfg(not(windows))]
    {
        let _ = categories;
        serde_json::Value::Null
    }
}

/// The categories this OS's engine has rules for, in the GUI's order: `internet` first, then the OS registry
/// (`<os>::categories::CATEGORIES`). The service reports it as `status.categories` (the GUI shows exactly those rows)
/// and runs its quick checks over it.
pub fn categories() -> Vec<&'static str> {
    #[cfg(windows)]
    let rest = crate::win::categories::CATEGORIES;
    #[cfg(target_os = "linux")]
    let rest = crate::linux::categories::CATEGORIES;
    #[cfg(target_os = "macos")]
    let rest = crate::macos::categories::CATEGORIES;
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    let rest: &[&str] = &[];
    std::iter::once("internet").chain(rest.iter().copied()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flag_json_shape() {
        let v = serde_json::to_value(internet_down()).unwrap();
        assert_eq!(v, serde_json::json!({"category": "internet", "root_cause": "internet.down", "title": "The internet isn't working", "summary": "The internet stopped working."}));
        assert_eq!(quick_check("no-such-category"), Vec::new());
    }

    #[test]
    fn low_brightness_is_flagged_only_when_opted_in() {
        let not = &["battery.none", "display.too_dark"];
        assert!(!flagged("display.too_dark", not, &[]));
        assert!(flagged("display.too_dark", not, OPT_IN));
        assert!(!flagged("battery.none", not, OPT_IN), "opting in to brightness shows nothing else");
        assert!(flagged("display.off", not, &[]));
    }

    #[test]
    fn bluetooth_off_is_flagged_only_when_opted_in() {
        let mut lists: Vec<&[&str]> = vec![];
        #[cfg(windows)]
        lists.push(crate::win::categories::NOT_FLAGGED);
        #[cfg(unix)]
        lists.push(crate::linux::categories::NOT_FLAGGED);
        #[cfg(target_os = "macos")]
        lists.push(crate::macos::categories::NOT_FLAGGED);
        for not in lists {
            for r in BLUETOOTH_OFF {
                assert!(!flagged(r, not, &[]), "{r}: not flagged by default");
                assert!(!flagged(r, not, &opted_in(true, false)), "{r}: brightness alone doesn't show it");
                assert!(flagged(r, not, &opted_in(false, true)), "{r}: flagged after the opt-in");
            }
            assert!(!flagged(TOO_DARK, not, &opted_in(false, true)), "the Bluetooth opt-in shows nothing else");
            assert!(flagged("bluetooth.service_stopped", not, &[]), "a true Bluetooth problem is still flagged");
        }
        assert_eq!(opted_in(true, true), OPT_IN);
        assert!(opted_in(false, false).is_empty());
    }

    /// Issue #53: a state that may be the user's choice (a site blocked in the browser, blocked permissions, muted, an
    /// extreme pointer speed, the touchpad off) never becomes a background flag on any OS; a real fault in the same
    /// category still does, and an opt-in one still shows for who asked.
    #[test]
    fn possibly_deliberate_states_are_never_raised_in_the_background() {
        use crate::engine::{Rules, flags};
        let ev = serde_json::json!({"browser": "Google Chrome", "site": "Microsoft Teams"});
        // Shown for a user with `baseline` (None: before their first scan or a migration).
        let shown = |category: &str, rules: &Rules, id: &str, opt_in: &[&str], baseline: Option<&[Choice]>| {
            assert!(rules.find(id).is_some(), "{category}: no rule {id}");
            let f = flags(category, rules, &[crate::Finding::bad(id, crate::Layer::Local, "x", ev.clone())]);
            f.iter().any(|f| background(f, &[], opt_in) && deviates(&f.category, &f.root_cause, f.maybe_deliberate, f.policy, baseline))
        };
        let raised = |category: &str, rules: &Rules, id: &str, opt_in: &[&str]| shown(category, rules, id, opt_in, None);
        let cases: &[(&str, &str, &[&str], &str)] = &[
            // Windows (the forum report: Chrome blocking the camera for a site).
            ("camera", include_str!("../../../rules/camera.toml"), &["camera.site_camera_blocked", "camera.browser_camera_off_for_all_sites", "camera.browser_camera_policy", "camera.blocked", "camera.disabled"], "camera.driver_problem"),
            ("audio", include_str!("../../../rules/audio.toml"), &["audio.site_mic_blocked", "audio.browser_mic_off_for_all_sites", "audio.mic_blocked", "audio.speaker_muted", "audio.speaker_volume_low", "audio.mic_muted", "audio.mic_volume_low", "audio.device_disabled"], "audio.service_stopped"),
            ("pointer", include_str!("../../../rules/pointer.toml"), &["pointer.touchpad_off", "pointer.touchpad_disabled"], "pointer.touchpad_driver_problem"),
            ("keyboard", include_str!("../../../rules/keyboard.toml"), &["keyboard.accessibility_recent", "keyboard.wrong_layout"], ""),
            ("bluetooth", include_str!("../../../rules/bluetooth.toml"), &["bluetooth.adapter_disabled", "bluetooth.off"], "bluetooth.service_stopped"),
            ("slow", include_str!("../../../rules/slow.toml"), &["slow.cpu_capped", "slow.power_saver"], "slow.disk_full"),
            // macOS (the forum report: the pointer speed at the maximum on 27.3).
            ("pointer", include_str!("../../../rules/macos/pointer.toml"), &["pointer.speed_extreme", "pointer.off_with_mouse"], "pointer.bt_battery_low"),
            ("camera", include_str!("../../../rules/macos/camera.toml"), &["camera.site_camera_blocked", "camera.app_denied"], "camera.usb_unrecognized"),
            ("audio", include_str!("../../../rules/macos/audio.toml"), &["audio.site_mic_blocked", "audio.speaker_muted", "audio.app_denied"], "audio.no_speaker"),
            ("keyboard", include_str!("../../../rules/macos/keyboard.toml"), &["keyboard.accessibility_recent", "keyboard.wrong_layout"], ""),
            ("display", include_str!("../../../rules/macos/display.toml"), &["display.night_shift", "display.scaling_odd"], "display.external_not_detected"),
            // Linux.
            ("pointer", include_str!("../../../rules/linux/pointer.toml"), &["pointer.speed_extreme", "pointer.touchpad_off", "pointer.device_disabled"], "pointer.mouse_not_working"),
            ("camera", include_str!("../../../rules/linux/camera.toml"), &["camera.site_camera_blocked", "camera.blocked"], "camera.driver_problem"),
            ("audio", include_str!("../../../rules/linux/audio.toml"), &["audio.site_mic_blocked", "audio.mic_blocked", "audio.mic_muted"], "audio.service_stopped"),
            ("display", include_str!("../../../rules/linux/display.toml"), &["display.rotated", "display.screen_unused", "display.blank_too_soon", "display.scaling_odd"], ""),
            ("keyboard", include_str!("../../../rules/linux/keyboard.toml"), &["keyboard.wrong_layout"], ""),
            ("slow", include_str!("../../../rules/linux/slow.toml"), &["slow.cpu_powersave"], "slow.disk_full"),
            ("driver", include_str!("../../../rules/linux/driver.toml"), &["driver.blacklisted"], "driver.module_missing"),
        ];
        for (category, text, deliberate, real) in cases {
            let rules = Rules::parse(text).unwrap();
            for id in *deliberate {
                assert!(!raised(category, &rules, id, &[]), "{id} is raised in the background");
                if rules.find(id).unwrap().policy {
                    continue; // the organisation's: below
                }
                // The owner's baseline (16 Dec): kept on purpose and still so, nothing; absent or fixed in the
                // baseline and there now, a departure: flagged.
                let keep = [Choice { category: category.to_string(), root_cause: id.to_string(), title: String::new(), state: String::new(), decision: Decision::Keep, at: 0 }];
                let fixed = [Choice { decision: Decision::Fixed, ..keep[0].clone() }];
                assert!(!shown(category, &rules, id, &[], Some(&keep)), "{id}: kept on purpose");
                assert!(shown(category, &rules, id, &[], Some(&fixed)), "{id}: fixed in the baseline, back now");
                assert!(shown(category, &rules, id, &[], Some(&[])), "{id}: absent in the baseline, there now");
            }
            if !real.is_empty() {
                assert!(raised(category, &rules, real, &[]), "{real}: a real fault is still raised");
            }
        }
        let bt = Rules::parse(include_str!("../../../rules/bluetooth.toml")).unwrap();
        assert!(shown("bluetooth", &bt, "bluetooth.off", &opted_in(false, true), Some(&[])), "the tour's opt-in still shows it");
        // The organisation's: never, whatever the baseline; a real fault: always.
        let policy: &[(&str, &str)] = &[
            ("camera", include_str!("../../../rules/camera.toml")),
            ("audio", include_str!("../../../rules/audio.toml")),
            ("camera", include_str!("../../../rules/macos/camera.toml")),
            ("audio", include_str!("../../../rules/macos/audio.toml")),
            ("camera", include_str!("../../../rules/linux/camera.toml")),
            ("audio", include_str!("../../../rules/linux/audio.toml")),
        ];
        for (category, text) in policy {
            let rules = Rules::parse(text).unwrap();
            let ids: Vec<&str> = rules.rules.iter().filter(|r| r.policy).map(|r| r.id.as_str()).collect();
            assert!(ids.iter().any(|id| id.contains("browser_")), "{category}: the browser policy rule is the organisation's");
            for id in ids {
                assert!(rules.find(id).unwrap().fixes.is_empty(), "{id}: never fixed");
                for b in [None, Some(&[][..])] {
                    assert!(!shown(category, &rules, id, &[], b), "{id}: never flagged");
                }
            }
        }
        assert!(shown("bluetooth", &bt, "bluetooth.service_stopped", &[], Some(&[])) && shown("bluetooth", &bt, "bluetooth.service_stopped", &[], None));
    }

    /// An update from a version without baselines: what is there now counts as kept, so nothing new is flagged; what
    /// the user had dismissed stays; real faults and the tour's opt-ins aren't baseline entries.
    #[test]
    fn baseline_from_the_current_state_after_an_update() {
        let md = |c: &str, r: &str| Flag { maybe_deliberate: true, ..Flag::new(c, r, "t", "s") };
        let now = [md("audio", "audio.mic_muted"), Flag { policy: true, ..md("camera", "camera.browser_camera_policy") }, Flag::new("audio", "audio.service_stopped", "t", "s"), md("bluetooth", "bluetooth.off")];
        let old = vec![Choice { category: "slow".into(), root_cause: "slow.power_saver".into(), title: "Power saver is on".into(), state: String::new(), decision: Decision::Keep, at: 1 }];
        let b = baseline_from(&now, old, 9);
        let of = |r: &str| b.iter().find(|c| c.root_cause == r).map(|c| c.decision);
        assert_eq!((of("audio.mic_muted"), of("camera.browser_camera_policy"), of("slow.power_saver")), (Some(Decision::Keep), Some(Decision::Policy), Some(Decision::Keep)));
        assert_eq!((of("audio.service_stopped"), of("bluetooth.off")), (None, None));
        for f in &now {
            let shown = deviates(&f.category, &f.root_cause, f.maybe_deliberate, f.policy, Some(&b));
            assert_eq!(shown, f.root_cause == "audio.service_stopped" || f.root_cause == "bluetooth.off", "{}", f.root_cause);
        }
        assert!(deviates("audio", "audio.mic_volume_low", true, false, Some(&b)), "a new departure after the update is flagged");
        assert_eq!(serde_json::to_value(&b[1]).unwrap()["decision"], "keep");
    }

    #[test]
    fn categories_start_with_internet_and_have_no_duplicates() {
        let c = categories();
        assert_eq!(c[0], "internet");
        assert!(c.iter().enumerate().all(|(i, x)| !c[..i].contains(x)));
        if cfg!(any(target_os = "linux", target_os = "macos")) {
            assert!(c.contains(&"slow"));
        }
    }
}
