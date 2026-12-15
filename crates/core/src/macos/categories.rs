//! macOS rule categories besides internet (the registry). Same engine, journal and report as internet; each category
//! is one module with RULES (`rules/macos/<category>.toml`), PROBES, FIXES and a read-only `quick`, listed in
//! CATEGORIES and `parts` below. The service reports `internet` + CATEGORIES as the supported list
//! (`quick::categories`), and the GUI shows exactly those rows. How to add one: docs/DESIGN.md
//! (same shape; lab faults go in `lab/macos/cat-<category>.sh`, see docs/DESIGN.md).

use super::{Ctx, audio, battery, bluetooth, camera, display, driver, keyboard, phone, pointer, printer, slow};
use crate::Finding;
use crate::engine::{Engine, Fix, Probe, Progress, Rules};
use crate::journal::Journal;
use crate::quick::Flag;
use std::collections::HashMap;

/// In the GUI's order (its rows and number keys follow app/src/routes/+page.svelte `allTiles`).
pub const CATEGORIES: &[&str] = &["slow", "audio", "printer", "pointer", "bluetooth", "battery", "display", "keyboard", "driver", "camera", "phone"];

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
        "display" => (display::RULES, display::PROBES, display::FIXES, display::quick),
        "keyboard" => (keyboard::RULES, keyboard::PROBES, keyboard::FIXES, keyboard::quick),
        "driver" => (driver::RULES, driver::PROBES, driver::FIXES, driver::quick),
        "camera" => (camera::RULES, camera::PROBES, camera::FIXES, camera::quick),
        "phone" => (phone::RULES, phone::PROBES, phone::FIXES, phone::quick),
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
    let rules = Rules::parse(text).expect("rules/macos/<category>.toml is embedded and tested");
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

/// Root causes the quick check never flags: a deliberate setting or hardware the Mac may simply not have (the full
/// check still reports them when the user asks). A Mac mini or Mac Studio has no microphone or battery; many people
/// have no printer; earbuds in their case and a mouse switched off are not connected; a charge limit, mirroring, a
/// Night Shift schedule and Zoom are set up on purpose. A Mac without a camera is normal too, so is being in a call
/// (camera in use), and an extension the user switched off.
pub(crate) const NOT_FLAGGED: &[&str] = &[
    "audio.no_mic",
    "printer.none",
    // Low Power Mode the user may have turned on (also "Always" in Battery settings): changed only when they click Slow
    // or Battery.
    "slow.power_saver",
    "battery.low_power_always",
    "pointer.not_found",
    "pointer.bt_disconnected",
    "bluetooth.no_adapter",
    // Bluetooth switched off is often on purpose: flagged only for a user who asked in the tour (`quick::OPT_IN`).
    "bluetooth.off",
    "bluetooth.airplane_mode",
    "bluetooth.radio_hw_off",
    "battery.none",
    "battery.charge_held",
    "display.mirrored",
    "display.night_shift_scheduled",
    "keyboard.zoomed_in",
    "camera.missing",
    "camera.in_use",
    "driver.extension_disabled",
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

    #[test]
    fn low_power_mode_is_never_flagged_in_the_background() {
        assert!(!crate::quick::flagged("slow.power_saver", super::NOT_FLAGGED, &[]));
        assert!(!crate::quick::flagged("battery.low_power_always", super::NOT_FLAGGED, &[]), "Low Power Mode set to Always");
        let rules = Rules::parse(super::battery::RULES).unwrap();
        assert!(rules.find("battery.low_power_always").unwrap().maybe_deliberate, "a possible problem when the user clicks Battery");
        assert!(!crate::quick::flagged("slow.power_saver", crate::linux::categories::NOT_FLAGGED, &[]), "Linux too");
    }

    /// Lab fault scripts, one per category (`lab/macos/cat-<category>.sh`, contract in docs/DESIGN.md).
    const LAB_FILES: &[(&str, &str)] = &[
        ("slow", include_str!("../../../../lab/macos/cat-slow.sh")),
        ("audio", include_str!("../../../../lab/macos/cat-audio.sh")),
        ("printer", include_str!("../../../../lab/macos/cat-printer.sh")),
        ("pointer", include_str!("../../../../lab/macos/cat-pointer.sh")),
        ("bluetooth", include_str!("../../../../lab/macos/cat-bluetooth.sh")),
        ("battery", include_str!("../../../../lab/macos/cat-battery.sh")),
        ("display", include_str!("../../../../lab/macos/cat-display.sh")),
        ("keyboard", include_str!("../../../../lab/macos/cat-keyboard.sh")),
        ("camera", include_str!("../../../../lab/macos/cat-camera.sh")),
    ];

    /// (category, module source, lab fault in lab/macos/cat-<category>.sh, root cause it must produce, fix that must
    /// be tried or "").
    const LAB: &[(&str, &str, &str, &str, &str)] = &[
        ("slow", include_str!("slow.rs"), "cpu_hog", "slow.cpu_hog", "lower_priority"),
        ("slow", include_str!("slow.rs"), "memory_hog", "slow.memory_low", "close_app"),
        ("slow", include_str!("slow.rs"), "disk_full", "slow.disk_full", "clean_temp_files"),
        ("slow", include_str!("slow.rs"), "low_power_mode","slow.power_saver", "low_power_off"),
        ("audio", include_str!("audio.rs"), "speaker_muted", "audio.speaker_muted", "unmute_speakers"),
        ("audio", include_str!("audio.rs"), "speaker_volume_zero", "audio.speaker_volume_low", "turn_up_speakers"),
        ("audio", include_str!("audio.rs"), "mic_muted", "audio.mic_muted", "unmute_microphone"),
        ("audio", include_str!("audio.rs"), "mic_volume_zero","audio.mic_volume_low", "turn_up_microphone"),
        ("printer", include_str!("printer.rs"), "printer_paused", "printer.paused", "resume_printer"),
        ("printer", include_str!("printer.rs"), "printer_rejecting", "printer.rejecting", "accept_jobs"),
        ("printer", include_str!("printer.rs"), "print_job_stuck", "printer.stuck_jobs", "clear_stuck_jobs"),
        ("pointer", include_str!("pointer.rs"), "speed_extreme", "pointer.speed_extreme", ""),
        ("bluetooth", include_str!("bluetooth.rs"), "bt_daemon_stopped", "bluetooth.not_responding", "restart_bluetooth"),
        ("battery", include_str!("battery.rs"), "low_power_always", "battery.low_power_always", "low_power_battery_only"),
        ("display", include_str!("display.rs"), "too_dark", "display.too_dark", "turn_up_brightness"),
        ("display", include_str!("display.rs"), "night_shift_on", "display.night_shift_scheduled", "turn_off_night_shift"),
        ("keyboard", include_str!("keyboard.rs"), "sticky_keys", "keyboard.accessibility_on", "reset_accessibility_toggle"),
        ("keyboard", include_str!("keyboard.rs"), "key_repeat_off", "keyboard.repeat_off", ""),
        ("audio", include_str!("audio.rs"), "site_mic_blocked", "audio.site_mic_blocked", "unblock_site_microphone"),
        ("camera", include_str!("camera.rs"), "site_camera_blocked", "camera.site_camera_blocked", "unblock_site_camera"),
        ("camera", include_str!("camera.rs"), "camera_all_sites_blocked", "camera.browser_camera_off_for_all_sites", "unblock_site_camera"),
    ];

    /// Categories no lab fault can be made for on a daily Mac, with why (their rules are still checked against the
    /// module's findings).
    const NO_LAB: &[(&str, &str, &str)] = &[
        (
            "driver",
            include_str!("driver.rs"),
            "approving device software happens in System Settings only; a fault needs third-party driver software installed",
        ),
        ("phone", include_str!("phone.rs"), "it needs an iPhone plugged in; phone.rs tests run on a redacted real phone instead"),
    ];

    /// Quoted ids after `marker` in Rust source, e.g. `Finding::bad("x"` -> x.
    fn ids_after(src: &str, marker: &str) -> Vec<String> {
        src.split(marker).skip(1).filter(|s| s.starts_with('"')).filter_map(|s| Some(s.split('"').nth(1)?.to_string())).collect()
    }

    /// Every category: every failing finding has a rule, every rule matches a finding, has a GUI title, a past-tense
    /// line when it can fix, steps when it ends with the user, and names fixes that exist; every category has lab
    /// faults, and each lab file follows the contract (inject/restore per fault, check and faults per category).
    #[test]
    fn rules_match_probes_fixes_and_lab() {
        for c in super::CATEGORIES {
            let (text, _, fixes, _) = super::parts(c).unwrap();
            let rules = Rules::parse(text).unwrap();
            rules.check(fixes).unwrap();
            let src = LAB.iter().map(|l| (l.0, l.1)).chain(NO_LAB.iter().map(|l| (l.0, l.1))).find(|l| l.0 == *c).unwrap_or_else(|| panic!("{c} has no lab fault in LAB")).1;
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
                assert!(r.os_limit.is_some() || (r.steps.is_empty() && r.status != Status::NeedsUser), "rule {} ends with the user: say os_limit (true when macOS lets no app do it)", r.id);
                for w in ["Windows", "Linux", "GNOME"] {
                    assert!(!r.problem.contains(w) && r.steps.iter().all(|s| !s.contains(w)), "rule {} names {w}", r.id);
                }
            }
            if NO_LAB.iter().any(|l| l.0 == *c) {
                continue;
            }
            let lab = LAB_FILES.iter().find(|l| l.0 == *c).unwrap_or_else(|| panic!("{c} has no lab/macos/cat-{c}.sh")).1;
            for f in [format!("check_{c}() {{"), format!("faults_{c}() {{")] {
                assert!(lab.contains(&f), "lab/macos/cat-{c}.sh has no {f}");
            }
        }
        for (c, _, fault, id, fix) in LAB {
            let lab = LAB_FILES.iter().find(|l| l.0 == *c).unwrap().1;
            for f in [format!("inject_{fault}() {{"), format!("restore_{fault}() {{")] {
                assert!(lab.contains(&f), "lab/macos/cat-{c}.sh has no {f}");
            }
            let (text, ..) = super::parts(c).unwrap();
            let rules = Rules::parse(text).unwrap();
            let r = rules.find(id).unwrap_or_else(|| panic!("{fault}: no rule {id}"));
            assert!(fix.is_empty() || r.fixes.iter().any(|f| f == fix), "{fault}: {id} does not try {fix}");
        }
    }

    /// Lab only, on a Mac as the signed-in user (per-user fixes need no root; `autoheal fix` insists on it):
    /// `AUTOHEAL_DATA=<dir> AH_LAB_FIX=<category> [AH_LAB_ANSWER=<kind>=yes] [AH_LAB_ROLLBACK=<run_id>]
    /// cargo test -p autoheal-core --lib lab_fix -- --ignored --nocapture`. Prints the report as JSON.
    #[test]
    #[ignore]
    fn lab_fix() {
        let data = std::env::var("AUTOHEAL_DATA").expect("AUTOHEAL_DATA: a scratch folder, never the real one");
        std::fs::create_dir_all(&data).unwrap();
        let r = match std::env::var("AH_LAB_ROLLBACK") {
            Ok(id) => super::super::rollback(&id).unwrap(),
            Err(_) => {
                let c = std::env::var("AH_LAB_FIX").expect("AH_LAB_FIX=<category>");
                let answers = std::env::var("AH_LAB_ANSWER").ok().and_then(|a| a.split_once('=').map(|(k, v)| (k.to_string(), v.to_string()))).into_iter().collect();
                super::run(&c, true, answers, &mut |_, _| {}).unwrap()
            }
        };
        println!("LAB {}", serde_json::to_string(&r).unwrap());
    }

    /// Every fault a lab file lists in `faults_<category>` has its inject and restore functions, and the reverse.
    #[test]
    fn lab_files_list_their_faults() {
        for (c, lab) in LAB_FILES {
            let listed: Vec<&str> = lab.split(&format!("faults_{c}() {{")).nth(1).unwrap().split("\n}").next().unwrap().lines().filter_map(|l| l.trim().strip_prefix("printf '")?.split('\\').next()).collect();
            let injects: Vec<&str> = lab.lines().filter_map(|l| l.strip_prefix("inject_")?.split("() {").next()).collect();
            assert!(!listed.is_empty(), "{c}: faults_{c} lists nothing");
            assert_eq!(listed, injects, "{c}: faults_{c} must list exactly its inject_ functions, in order");
            for f in &listed {
                assert!(lab.contains(&format!("restore_{f}() {{")), "{c}: {f} has no restore");
            }
        }
    }

    #[test]
    fn internet_rules() {
        check(
            super::super::RULES,
            &[include_str!("probes.rs"), include_str!("fixes.rs")].concat(),
            &[
                ("wifi_off", "wlan.radio_off", "radio_on"),
                ("service_disabled", "adapter.disabled", "enable_wifi_service"),
                ("service_removed", "adapter.no_service", "add_wifi_service"),
                ("ipv4_off", "ip.ipv4_off", "use_dhcp"),
                ("static_ip_bad", "ip.static_bad", "use_dhcp"),
                ("dns_bad", "dns.unreachable", "reset_dns"),
                ("proxy_bad", "proxy.dead", "disable_proxy"),
                ("pac_bad", "proxy.dead", "disable_proxy"),
                ("hosts_hijack", "dns.hosts_hijack", "clean_hosts"),
                ("route_hijack", "ip.route_hijack", "remove_bad_routes"),
                ("pf_block", "fw.outbound_block", "disable_packet_filter"),
                ("disassociated", "wlan.not_connected", "connect_wifi"),
                ("network_forgotten", "wlan.ssid_absent", ""),
                ("vpn_dead", "ip.vpn_blocking", ""),
            ],
        );
    }

    /// Internet: every failing finding has a rule, every rule matches a finding, fixes exist, and the lab plan's
    /// faults (lab/README-macos.md) map to the root cause and fix they are meant to exercise.
    fn check(rules_text: &str, src: &str, table: &[(&str, &str, &str)]) {
        let rules = Rules::parse(rules_text).unwrap();
        let fixes = ids_after(src, "Fix { name: ");
        let mut bad = ids_after(src, "Finding::bad(");
        // The internet probes also report what router.rs finds, and dns.unreachable through router::dns_cause.
        if src.contains("router::dns_cause") {
            bad.extend(crate::router::CAUSES.iter().chain(&["dns.unreachable"]).map(|s| s.to_string()));
        }
        for id in &bad {
            assert!(rules.find(id).is_some(), "probe emits {id} but no rule handles it");
        }
        for r in &rules.rules {
            assert!(bad.contains(&r.id), "rule {} matches no probe finding", r.id);
            assert!(r.fixes.is_empty() || !r.fixed.is_empty(), "rule {} needs a `fixed` message", r.id);
            assert!(r.status == Status::Failed || !r.steps.is_empty(), "rule {} ends with the user but gives no steps", r.id);
            assert!(!r.fixes.is_empty() || !r.steps.is_empty(), "rule {} can neither fix nor tell the user what to do", r.id);
            assert!(r.os_limit.is_some() || (r.steps.is_empty() && r.status != Status::NeedsUser), "rule {} ends with the user: say os_limit (true when macOS lets no app do it)", r.id);
            assert!(!r.problem.contains("Windows"), "rule {} talks about Windows", r.id);
            for f in &r.fixes {
                assert!(fixes.contains(f), "rule {} references unknown fix {f}", r.id);
            }
        }
        let lab = include_str!("../../../../lab/README-macos.md");
        for (fault, id, fix) in table {
            assert!(lab.contains(&format!("`{fault}`")), "lab/README-macos.md has no fault {fault}");
            let r = rules.find(id).unwrap_or_else(|| panic!("{fault}: no rule {id}"));
            assert!(fix.is_empty() || r.fixes.iter().any(|f| f == fix), "{fault}: {id} does not try {fix}");
        }
    }
}
