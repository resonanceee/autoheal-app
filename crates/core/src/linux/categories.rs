//! Linux rule categories besides internet (the registry). Same engine, journal and report as internet; each category
//! is one module with RULES (`rules/linux/<category>.toml`), PROBES, FIXES and a read-only `quick`, listed in
//! CATEGORIES and `parts` below. The service reports `internet` + CATEGORIES as the supported list
//! (`quick::categories`), and the GUI shows exactly those rows. How to add one: docs/DESIGN.md.

use super::{Ctx, audio, battery, bluetooth, camera, display, driver, keyboard, pointer, printer, slow};
use crate::Finding;
use crate::engine::{Engine, Fix, Probe, Progress, Rules};
use crate::journal::Journal;
use crate::quick::Flag;
use std::collections::HashMap;

/// In the GUI's order (its rows and number keys follow app/src/routes/+page.svelte `allTiles`).
pub const CATEGORIES: &[&str] =
    &["slow", "audio", "printer", "pointer", "bluetooth", "battery", "driver", "camera", "display", "keyboard"];

/// Rules, probes, fixes, and the quick check (read-only findings, well under 1 s).
type Parts = (&'static str, &'static [Probe<Ctx>], &'static [Fix<Ctx>], fn(&mut Ctx) -> Vec<Finding>);

pub fn parts(category: &str) -> Option<Parts> {
    Some(match category {
        "slow" => (slow::RULES, slow::PROBES, slow::FIXES, slow::quick),
        "audio" => (audio::RULES, audio::PROBES, audio::FIXES, audio::quick),
        "printer" => (printer::RULES, printer::PROBES, printer::FIXES, printer::quick),
        "pointer" => (pointer::RULES, pointer::PROBES, pointer::FIXES, pointer::quick),
        "bluetooth" => (bluetooth::RULES, bluetooth::PROBES, bluetooth::FIXES, bluetooth::quick),
        "battery" => (battery::RULES, battery::PROBES, battery::FIXES, battery::quick),
        "driver" => (driver::RULES, driver::PROBES, driver::FIXES, driver::quick),
        "camera" => (camera::RULES, camera::PROBES, camera::FIXES, camera::quick),
        "display" => (display::RULES, display::PROBES, display::FIXES, display::quick),
        "keyboard" => (keyboard::RULES, keyboard::PROBES, keyboard::FIXES, keyboard::quick),
        _ => return None,
    })
}

/// One diagnose (`fix=false`) or diagnose+fix run of a category; None if it isn't one of CATEGORIES.
pub fn run(category: &str, fix: bool, answers: HashMap<String, String>, progress: Progress) -> Option<crate::Report> {
    if category == crate::health::CATEGORY {
        let r = super::slow::health(fix, answers);
        let _ = crate::save_report(&crate::reports_dir(), &r);
        return Some(r);
    }
    let (text, probes, fixes, _) = parts(category)?;
    let rules = Rules::parse(text).expect("rules/linux/<category>.toml is embedded and tested");
    rules.check(fixes).expect("rules reference registered fixes");
    let eng = Engine { rules: &rules, probes, fixes };
    let mut ctx = Ctx::new(None, answers);
    let run_id = crate::new_run_id();
    let mut r = if fix {
        let mut j = Journal::new(&run_id, Some(crate::data_dir().join("journal")));
        eng.fix(&mut ctx, &run_id, &mut j, progress)
    } else {
        eng.report_diagnosis(&mut ctx, &run_id, progress)
    };
    // Nothing acute slows it down: the health sweep looks further and offers what it finds (it only asks).
    if category == "slow" && r.status == crate::Status::Healthy && r.actions.is_empty() {
        progress("Looking for other things that slow the computer down", None);
        let h = super::slow::health(false, HashMap::new());
        if h.status != crate::Status::Healthy {
            r = h;
        }
    }
    r.category = category.into();
    let _ = crate::save_report(&crate::reports_dir(), &r);
    Some(r)
}

/// `crate::quick::auto_fix`: a fix run of `category` only when its diagnosis finds `root_cause`.
pub fn auto_fix(category: &str, root_cause: &str) -> Option<crate::Report> {
    let (text, probes, fixes, _) = parts(category)?;
    let rules = Rules::parse(text).ok()?;
    let cause = Engine { rules: &rules, probes, fixes }.cause(&mut Ctx::new(None, HashMap::new()))?;
    let auto = HashMap::from([(crate::quick::AUTO.to_string(), "yes".to_string())]);
    (cause.id == root_cause).then(|| run(category, true, auto, &mut |_, _| {}))?
}

/// Root causes the quick check never flags: a deliberate setting or hardware the computer may simply not have (the
/// full check still reports them when the user asks).
/// No touchpad or mouse at all is normal for a kiosk or a headless box; being in a call (camera in use) is not a
/// problem either.
pub(crate) const NOT_FLAGGED: &[&str] = &[
    "slow.power_limited",
    // Power saver the user may have chosen: fixed only when they click Slow.
    "slow.power_saver",
    "audio.no_mic",
    "printer.no_cups",
    "pointer.not_found",
    "bluetooth.no_adapter",
    // Bluetooth switched off is often on purpose: flagged only for a user who asked in the tour (`quick::OPT_IN`).
    "bluetooth.off",
    "bluetooth.airplane_mode",
    "bluetooth.radio_hw_off",
    "battery.none",
    "driver.no_driver",
    "camera.missing",
    "camera.in_use",
    // A very low brightness is often a choice: fixed only when the user asks (or opts in to automatic brightening).
    "display.too_dark",
];

/// Quick check of one category (`crate::quick::quick_check`): its `quick` findings, each failing one that has a rule
/// becomes a flag titled by that rule. Nothing changes, nothing is asked or saved. None: unknown category.
/// `opt_in`: NOT_FLAGGED root causes the user asked to see anyway (`quick::OPT_IN`).
pub fn quick_check(category: &str, opt_in: &[&str]) -> Option<Vec<Flag>> {
    let (text, _, _, quick) = parts(category)?;
    let rules = Rules::parse(text).ok()?;
    let findings = quick(&mut Ctx::new(None, HashMap::new()));
    Some(crate::engine::flags(category, &rules, &findings).into_iter().filter(|f| crate::quick::flagged(&f.root_cause, NOT_FLAGGED, opt_in)).collect())
}

#[cfg(test)]
mod tests {
    use crate::Status;
    use crate::engine::Rules;

    /// (category, module source, lab fault in lab/cat-linux.sh, root cause it must produce, fix that must be tried or "").
    const LAB: &[(&str, &str, &str, &str, &str)] = &[
        ("slow", include_str!("slow.rs"), "cpu_hog", "slow.cpu_hog", "lower_priority"),
        ("slow", include_str!("slow.rs"), "memory_hog", "slow.memory_low", ""),
        ("slow", include_str!("slow.rs"), "disk_full", "slow.disk_full", "clean_temp_files"),
        ("slow", include_str!("slow.rs"), "trash_full", "slow.disk_full", "empty_trash"),
        ("slow", include_str!("slow.rs"), "power_saver", "slow.power_saver", "balanced_power"),
        ("audio", include_str!("audio.rs"), "speaker_muted", "audio.speaker_muted", "unmute_speakers"),
        ("audio", include_str!("audio.rs"), "speaker_volume_zero", "audio.speaker_volume_low", "turn_up_speakers"),
        ("audio", include_str!("audio.rs"), "mic_muted", "audio.mic_muted", "unmute_microphone"),
        ("audio", include_str!("audio.rs"), "wrong_output", "audio.wrong_output", "choose_speakers"),
        ("audio", include_str!("audio.rs"), "sound_server_stopped", "audio.service_stopped", "restart_sound_service"),
        ("audio", include_str!("audio.rs"), "mic_privacy", "audio.mic_blocked", "allow_microphone"),
        ("printer", include_str!("printer.rs"), "no_cups", "printer.no_cups", ""),
        ("pointer", include_str!("pointer.rs"), "touchpad_off", "pointer.touchpad_off", "turn_on_touchpad"),
        ("bluetooth", include_str!("bluetooth.rs"), "bt_service_stopped", "bluetooth.service_stopped", "start_bluetooth_service"),
        ("bluetooth", include_str!("bluetooth.rs"), "bt_rfkill", "bluetooth.off", "bluetooth_on"),
        ("bluetooth", include_str!("bluetooth.rs"), "bt_powered_off", "bluetooth.off", "bluetooth_on"),
        ("battery", include_str!("battery.rs"), "no_battery", "battery.none", ""),
        ("driver", include_str!("driver.rs"), "module_blacklisted", "driver.blacklisted", "load_module"),
        ("camera", include_str!("camera.rs"), "camera_privacy", "camera.blocked", "allow_camera"),
        ("display", include_str!("display.rs"), "night_light", "display.night_light", "turn_off_night_light"),
        ("display", include_str!("display.rs"), "text_scale", "display.scaling_odd", ""),
        ("keyboard", include_str!("keyboard.rs"), "sticky_keys", "keyboard.accessibility_on", "reset_accessibility_toggle"),
        ("keyboard", include_str!("keyboard.rs"), "input_source", "keyboard.wrong_layout", ""),
    ];

    /// Quoted ids after `marker` in Rust source, e.g. `Finding::bad("x"` -> x.
    fn ids_after(src: &str, marker: &str) -> Vec<String> {
        src.split(marker).skip(1).filter_map(|s| Some(s.split('"').nth(1)?.to_string())).collect()
    }

    /// Every category: every failing finding has a rule, every rule matches a finding, has a GUI title, a past-tense
    /// line when it can fix, steps when it ends with the user, and names fixes that exist; every category has lab faults.
    #[test]
    fn rules_match_probes_fixes_and_lab() {
        let lab = include_str!("../../../../lab/cat-linux.sh");
        for c in super::CATEGORIES {
            let (text, _, fixes, _) = super::parts(c).unwrap();
            let rules = Rules::parse(text).unwrap();
            rules.check(fixes).unwrap();
            let src = LAB.iter().find(|l| l.0 == *c).unwrap_or_else(|| panic!("{c} has no lab fault in LAB")).1;
            let bad = ids_after(src, "Finding::bad(");
            for id in &bad {
                assert!(rules.find(id).is_some(), "{c}: probe emits {id} but no rule handles it");
            }
            for r in &rules.rules {
                assert!(bad.contains(&r.id), "{c}: rule {} matches no probe finding", r.id);
                assert!(!r.title.is_empty() && r.title.len() <= 60 && !r.title.ends_with('.'), "rule {} needs a short title for the GUI row", r.id);
                assert!(r.fixes.is_empty() || (!r.fixed.is_empty() && !r.resolved.is_empty()), "rule {} needs `fixed` and `resolved`", r.id);
                assert!(r.status == Status::Failed || !r.steps.is_empty(), "rule {} ends with the user but gives no steps", r.id);
                assert!(!r.fixes.is_empty() || !r.steps.is_empty(), "rule {} can neither fix nor tell the user what to do", r.id);
                assert!(!r.problem.contains("Windows") && !r.problem.contains("Mac"), "rule {} names another OS", r.id);
            }
        }
        for (c, _, fault, id, fix) in LAB {
            assert!(lab.contains(&format!("    {fault})")), "lab/cat-linux.sh has no fault {fault}");
            let (text, ..) = super::parts(c).unwrap();
            let rules = Rules::parse(text).unwrap();
            let r = rules.find(id).unwrap_or_else(|| panic!("{fault}: no rule {id}"));
            assert!(fix.is_empty() || r.fixes.iter().any(|f| f == fix), "{fault}: {id} does not try {fix}");
        }
    }
}
