//! Category "keyboard" on Linux (GNOME, X11 and Wayland): the input source (keyboard language) and the accessibility
//! helpers, all GSettings of the user at the screen read and changed through the session helper.
//!
//! Input source: `org.gnome.desktop.input-sources` `sources` (the user's list, usual one first) and `mru-sources`
//! (GNOME Shell writes the source the user switches to at its front; `current` is deprecated and ignored since
//! GNOME 3.x). The Shell never re-reads `mru-sources` while running (js/ui/status/keyboard.js watches only `sources`,
//! `xkb-options` and `per-window`), so there is no way to switch the active source from outside: steps only.
//!
//! Accessibility: Sticky/Slow/Bounce/Mouse Keys (`org.gnome.desktop.a11y.keyboard`), the screen reader and Zoom
//! (`org.gnome.desktop.a11y.applications`), High Contrast (`org.gnome.desktop.a11y.interface`). GSettings keeps no
//! per-key change time (dconf stores one file for all keys), so nothing tells an accidental switch from a deliberate
//! one: switching a helper off always needs a yes to `confirm_accessibility_off`, and the quick check never flags them.

use super::{Ctx, session};
use crate::engine::{Fix, FixOutcome, Probe};
use crate::journal::Journal;
use crate::{Finding, Layer, NeedsUser};
use FixOutcome::*;
use serde_json::json;

pub const RULES: &str = include_str!("../../../../rules/linux/keyboard.toml");

pub const PROBES: &[Probe<Ctx>] = &[
    Probe { name: "keyboard_layout", description: "Checking the keyboard language", run: layout },
    Probe { name: "accessibility", description: "Checking keyboard and screen helpers (Sticky Keys, screen reader, ...)", run: helpers },
];

pub const FIXES: &[Fix<Ctx>] = &[Fix {
    name: "reset_accessibility_toggle",
    description: "Switch off Sticky Keys, Slow Keys, the screen reader and similar helpers that are on (asks first)",
    run: reset,
}];

/// The input source only: the helpers may be on on purpose and nothing says when they went on.
pub fn quick(c: &mut Ctx) -> Vec<Finding> {
    layout(c)
}

/// (schema, key, plain name) of every helper checked.
const HELPERS: &[(&str, &str, &str)] = &[
    ("org.gnome.desktop.a11y.keyboard", "stickykeys-enable", "Sticky Keys"),
    ("org.gnome.desktop.a11y.keyboard", "slowkeys-enable", "Slow Keys"),
    ("org.gnome.desktop.a11y.keyboard", "bouncekeys-enable", "Bounce Keys"),
    ("org.gnome.desktop.a11y.keyboard", "mousekeys-enable", "Mouse Keys"),
    ("org.gnome.desktop.a11y.applications", "screen-reader-enabled", "the screen reader"),
    ("org.gnome.desktop.a11y.applications", "screen-magnifier-enabled", "Zoom (the screen magnifier)"),
    ("org.gnome.desktop.a11y.interface", "high-contrast", "High Contrast"),
];

const NOBODY: &str = "Nobody is signed in at the screen, so there were no keyboard settings to check.";

/// `[('xkb', 'us'), ('ibus', 'mozc-jp')]` -> ["xkb:us", "ibus:mozc-jp"].
pub fn sources(text: &str) -> Vec<String> {
    text.split('(').skip(1).filter_map(|t| {
        let mut q = t.split('\'');
        Some(format!("{}:{}", q.nth(1)?, q.nth(1)?))
    }).collect()
}

/// The source in use (front of the recently-used list) when it isn't the usual one (first of the user's list).
pub fn wrong_source(list: &[String], mru: &[String]) -> Option<String> {
    let active = mru.first()?;
    (list.len() > 1 && list.first() != Some(active) && list.contains(active)).then(|| active.clone())
}

fn layout(c: &mut Ctx) -> Vec<Finding> {
    let Some(s) = c.session() else { return vec![Finding::ok("keyboard.layout", Layer::Local, NOBODY, json!({}))] };
    let g = session::gsettings(c, &s, "org.gnome.desktop.input-sources");
    let get = |k: &str| sources(g.get(k).map_or("", String::as_str));
    let (list, mru) = (get("sources"), get("mru-sources"));
    let v = json!({"sources": list, "recent": mru});
    match wrong_source(&list, &mru) {
        Some(a) => {
            c.bad = json!({"usual": list[0], "active": a});
            vec![Finding::bad("keyboard.wrong_layout", Layer::Local, &format!("The keyboard is set to {a} instead of the usual {}.", list[0]), v)]
        }
        None => vec![Finding::ok("keyboard.layout", Layer::Local, "The keyboard uses its usual language.", v)],
    }
}

/// "A", "A and B", "A, B and C".
fn names(n: &[&str]) -> String {
    match n {
        [] => String::new(),
        [one] => one.to_string(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

fn helpers(c: &mut Ctx) -> Vec<Finding> {
    let Some(s) = c.session() else { return vec![Finding::ok("keyboard.helpers_off", Layer::Local, NOBODY, json!({}))] };
    let mut on = vec![];
    for schema in ["org.gnome.desktop.a11y.keyboard", "org.gnome.desktop.a11y.applications", "org.gnome.desktop.a11y.interface"] {
        let g = session::gsettings(c, &s, schema);
        on.extend(HELPERS.iter().filter(|(sc, k, _)| *sc == schema && g.get(*k).is_some_and(|v| v == "true")).map(|(sc, k, n)| json!({"schema": sc, "key": k, "name": n})));
    }
    let v = json!({"on": on});
    if on.is_empty() {
        return vec![Finding::ok("keyboard.helpers_off", Layer::Local, "Sticky Keys, Slow Keys, the screen reader and the other helpers are off.", v)];
    }
    c.bad = v.clone();
    let n: Vec<&str> = on.iter().filter_map(|f| f["name"].as_str()).collect();
    // Whole sentences, not grammar pieces: each one is translated as it is (i18n.rs).
    let says = if n.len() > 1 { format!("{} are switched on.", names(&n)) } else { format!("{} is switched on.", names(&n)) };
    vec![Finding::bad("keyboard.accessibility_on", Layer::Local, &says, v)]
}

/// Always asks: someone may need the helper, and nothing shows it went on by accident. Only for the person at the
/// screen (or an administrator at the command line); the undo switches each one back on.
fn reset(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let on: Vec<(String, String, String)> = c.bad["on"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|f| Some((f["schema"].as_str()?.into(), f["key"].as_str()?.into(), f["name"].as_str()?.into())))
        .filter(|(s, k, _)| HELPERS.iter().any(|(hs, hk, _)| hs == s && hk == k))
        .collect();
    if on.is_empty() {
        return Skipped("No keyboard or screen helper is switched on.".into());
    }
    let n: Vec<&str> = on.iter().map(|f| f.2.as_str()).collect();
    let names = names(&n);
    let Some(s) = c.session() else { return Skipped("Nobody is signed in at the screen.".into()) };
    if crate::run_user().is_some_and(|u| u != s.uid.to_string()) {
        return Skipped(format!("{names} belongs to the person signed in at this computer; only they can switch it off."));
    }
    const KIND: &str = "confirm_accessibility_off";
    let prompt = if on.len() > 1 {
        format!("{names} are switched on. Switch them off? If you use them on purpose, choose No.")
    } else {
        format!("{names} is switched on. Switch it off? If you use it on purpose, choose No.")
    };
    if c.answers.get(KIND).is_some_and(|a| !crate::is_yes(a)) {
        let _ = crate::take_question(KIND);
        return Skipped(format!("You chose to keep {names} on."));
    }
    let question = format!("{} {prompt}", s.uid);
    if !crate::approved(c.answers.get(KIND), KIND, &question) {
        crate::ask(KIND, &question);
        return NeedsUser(NeedsUser { router: None, kind: KIND.into(), options: vec![], ssid: None, query: None, prompt });
    }
    let keys: Vec<(&str, &str, &str, &str)> = on.iter().map(|(sc, k, _)| (sc.as_str(), k.as_str(), "true", "false")).collect();
    match session::set_gsettings(c, j, &s, "reset_accessibility_toggle", &keys) {
        Ok(()) => Applied(format!("Switched {names} off.")),
        Err(e) => e,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::journal::Undo;
    use crate::linux::session::tests::{as_wayland, as_x11, gnome_wayland, gnome_x11};
    use crate::linux::tests::Fake;

    #[test]
    fn input_sources() {
        assert_eq!(sources("[('xkb', 'us'), ('ibus', 'mozc-jp')]"), ["xkb:us", "ibus:mozc-jp"]);
        assert!(sources("@a(ss) []").is_empty());
        let l = sources("[('xkb', 'us'), ('xkb', 'it')]");
        assert_eq!(wrong_source(&l, &sources("[('xkb', 'it'), ('xkb', 'us')]")).as_deref(), Some("xkb:it"));
        assert_eq!(wrong_source(&l, &sources("[('xkb', 'us'), ('xkb', 'it')]")), None);
        assert_eq!(wrong_source(&l, &[]), None, "no recent list: GNOME uses the first source");
        assert_eq!(wrong_source(&l[..1], &sources("[('xkb', 'it')]")), None, "a source no longer in the list doesn't count");
    }

    #[test]
    fn wrong_layout_on_wayland() {
        let f = Fake::new("kbd-layout");
        gnome_wayland(&f);
        f.on(
            &as_wayland("gsettings list-recursively org.gnome.desktop.input-sources"),
            Ok("org.gnome.desktop.input-sources current uint32 0\norg.gnome.desktop.input-sources mru-sources [('xkb', 'it'), ('xkb', 'us')]\norg.gnome.desktop.input-sources sources [('xkb', 'us'), ('xkb', 'it')]\n"),
        );
        let found = quick(&mut f.ctx());
        assert_eq!((found[0].id.as_str(), found[0].ok), ("keyboard.wrong_layout", false));
        assert_eq!(found[0].summary, "The keyboard is set to xkb:it instead of the usual xkb:us.");
    }

    #[test]
    fn helpers_found_and_switched_off_after_a_yes_with_the_undo_first() {
        let f = Fake::new("kbd-a11y");
        gnome_x11(&f);
        f.on(&as_x11("gsettings list-recursively org.gnome.desktop.a11y.keyboard"), Ok("org.gnome.desktop.a11y.keyboard stickykeys-enable true\norg.gnome.desktop.a11y.keyboard mousekeys-enable false\n"));
        f.on(&as_x11("gsettings list-recursively org.gnome.desktop.a11y.applications"), Ok("org.gnome.desktop.a11y.applications screen-reader-enabled true\n"));
        f.on(&as_x11("gsettings list-recursively org.gnome.desktop.a11y.interface"), Err("exit 1: No such schema"));
        let mut c = f.ctx();
        let found = helpers(&mut c);
        assert_eq!(found[0].id, "keyboard.accessibility_on");
        assert_eq!(found[0].summary, "Sticky Keys and the screen reader are switched on.");
        // A no keeps them on; nothing is run.
        c.answers.insert("confirm_accessibility_off".into(), "no".into());
        let before = f.calls().len();
        assert_eq!(reset(&mut c, &mut Journal::new("t", None)), Skipped("You chose to keep Sticky Keys and the screen reader on.".into()));
        assert_eq!(f.calls().len(), before);
        // The change itself (what runs after an approved yes): undo journaled, then each key set as the user.
        f.on(&as_x11("gsettings set org.gnome.desktop.a11y.keyboard stickykeys-enable false"), Ok(""));
        f.on(&as_x11("gsettings set org.gnome.desktop.a11y.applications screen-reader-enabled false"), Ok(""));
        let s = c.session().unwrap();
        let mut j = Journal::new("t", None);
        session::set_gsettings(&mut c, &mut j, &s, "reset_accessibility_toggle", &[
            ("org.gnome.desktop.a11y.keyboard", "stickykeys-enable", "true", "false"),
            ("org.gnome.desktop.a11y.applications", "screen-reader-enabled", "true", "false"),
        ])
        .unwrap();
        let Undo::Exec { cmds } = &j.entries[0].undo else { panic!() };
        assert_eq!(cmds.iter().map(|v| v.join(" ")).collect::<Vec<_>>(), [
            as_x11("gsettings set org.gnome.desktop.a11y.keyboard stickykeys-enable true"),
            as_x11("gsettings set org.gnome.desktop.a11y.applications screen-reader-enabled true")
        ]);
        assert!(f.calls().ends_with(&[as_x11("gsettings set org.gnome.desktop.a11y.keyboard stickykeys-enable false"), as_x11("gsettings set org.gnome.desktop.a11y.applications screen-reader-enabled false")]));
    }

    #[test]
    fn nobody_at_the_screen_is_fine() {
        let f = Fake::new("kbd-none");
        f.on("loginctl show-seat seat0 -p ActiveSession --value", Ok("\n"));
        let mut c = f.ctx();
        assert!(quick(&mut c).iter().chain(helpers(&mut c).iter()).all(|f| f.ok));
    }
}
