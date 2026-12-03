//! Live act check on a Mac: opens System Settings > Appearance, finds the window tint toggle by its role and resolved
//! label in the outline, switches it through the driver's act path, reads the state back, switches it back and reads
//! the original state again. A guard switches it back even when an assertion fails, so the setting is never left
//! changed. Prints only the changed outline lines. Ignored by default:
//! `cargo test -p autoheal-a11y --features platform --test mac_act -- --ignored --nocapture`
//! Needs the Accessibility permission for the app running the test (Terminal); without it the test says so and skips.
//! `AUTOHEAL_A11Y_TOGGLE=<label words>` picks another toggle on that page.
#![cfg(all(feature = "platform", target_os = "macos"))]

use autoheal_a11y::{Driver, Platform};
use serde_json::{Value, json};

/// The tint toggle's label in the languages Autoheal speaks ("Allow wallpaper tinting in windows",
/// "Fensterhintergrund mit Hintergrundbildfarbe einfärben", ...): words, not the whole sentence.
const TINT: &str = r"(?i)tint|einfärb|hintergrundbildfarbe|colora|tinta|оттен|окраш";

type D = Driver<dyn Platform + Send>;

/// `[c3] toggle "…" on` -> ("c3", label, on).
fn toggles(outline: &str) -> Vec<(String, String, bool)> {
    let re = regex::Regex::new(r#"^\s*\[(c\d+)\] toggle "(.*)" (on|off)\b"#).unwrap();
    outline
        .lines()
        .filter_map(|l| re.captures(l))
        .map(|c| (c[1].to_string(), c[2].to_string(), &c[3] == "on"))
        .collect()
}

/// The state of `r` as the window shows it now (a full read, not the act's own answer).
fn state(d: &mut D, r: &str) -> Option<bool> {
    let full = d.handle(&json!({"op": "read", "full": true}));
    toggles(full["outline"].as_str().unwrap_or(""))
        .into_iter()
        .find(|(x, _, _)| x == r)
        .map(|(_, _, on)| on)
}

fn toggle(d: &mut D, r: &str) -> Value {
    let a = d.handle(&json!({"op": "act", "ref": r, "action": "toggle"}));
    for l in a["changes"].as_str().unwrap_or("").lines() {
        eprintln!("{l}");
    }
    a
}

/// Puts the toggle back to `was` when dropped (a failed assertion included).
struct Restore<'a> {
    d: &'a mut D,
    r: String,
    was: bool,
}

impl Drop for Restore<'_> {
    fn drop(&mut self) {
        if state(self.d, &self.r) != Some(self.was) {
            eprintln!("restoring {}", self.r);
            toggle(self.d, &self.r);
            let now = state(self.d, &self.r);
            eprintln!("{} restored: {}", self.r, now == Some(self.was));
        }
    }
}

#[test]
#[ignore]
fn toggles_the_window_tint_and_back() {
    let mut d: D = Driver::new(autoheal_a11y::platform(), "macos");
    if !d.p.trusted() {
        eprintln!(
            "SKIPPED: this test runner lacks the Accessibility permission. Grant it to the terminal app in System Settings > Privacy & Security > Accessibility, then run again."
        );
        return;
    }
    let o = d.handle(&json!({"op": "open", "app": "system_settings", "page": "com.apple.Appearance-Settings.extension"}));
    assert_eq!(o["ok"], true, "open failed: {}", o["error"]);
    let all = toggles(o["outline"].as_str().unwrap_or(""));
    let want = std::env::var("AUTOHEAL_A11Y_TOGGLE")
        .ok()
        .filter(|w| !w.trim().is_empty());
    let pick = |l: &str| match &want {
        Some(w) => l.to_lowercase().contains(&w.to_lowercase()),
        None => regex::Regex::new(TINT).unwrap().is_match(l),
    };
    let Some((r, label, was)) = all.iter().find(|(_, l, _)| pick(l)).cloned() else {
        panic!(
            "no tint toggle among {} toggles; set AUTOHEAL_A11Y_TOGGLE to words of its label",
            all.len()
        );
    };
    eprintln!("{r} toggle \"{label}\" {}", if was { "on" } else { "off" });
    let g = Restore {
        d: &mut d,
        r: r.clone(),
        was,
    };

    let a = toggle(g.d, &r);
    assert_eq!(a["ok"], true, "act failed: {}", a["error"]);
    assert_eq!(
        state(g.d, &r),
        Some(!was),
        "the window does not show the new state"
    );

    // Back the way Undo does it: a fresh driver (a later rollback) given only the act's undo record.
    assert_eq!(a["change"], "reversible", "the toggle has no undo record");
    let mut later: D = Driver::new(autoheal_a11y::platform(), "macos");
    let u = later.handle(&json!({"op": "undo", "restore": a["undo"]}));
    assert_eq!(u["ok"], true, "undo failed: {}", u["error"]);
    assert_eq!(state(g.d, &r), Some(was), "the original state is not back");
    eprintln!("{r} round trip ok (back through undo)");
}
