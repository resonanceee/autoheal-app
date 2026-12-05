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
}

impl Flag {
    pub fn new(category: &str, root_cause: &str, title: &str, summary: &str) -> Self {
        Flag { category: category.into(), root_cause: root_cause.into(), title: title.into(), summary: summary.into(), maybe_deliberate: false, in_use: false }
    }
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
