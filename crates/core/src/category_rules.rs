//! rules/{audio,printer,slow,pointer,bluetooth,driver,camera,display,keyboard,battery}.toml against the Windows probe/fix sources (which only compile on Windows)
//! and the lab faults in lab/cat.ps1, so a rename on either side fails on any platform.

use crate::Status;
use crate::engine::Rules;

/// Quoted ids after `marker` in Rust source, e.g. `Finding::bad("x"` -> x.
fn ids_after(src: &str, marker: &str) -> Vec<String> {
    src.split(marker).skip(1).filter_map(|s| Some(s.split('"').nth(1)?.to_string())).collect()
}

fn check(rules_text: &str, src: &str, table: &[(&str, &str, &str, Status)]) {
    let rules = Rules::parse(rules_text).unwrap();
    let fixes = ids_after(src, "Fix { name: ");
    let bad = ids_after(src, "Finding::bad(");
    for id in &bad {
        assert!(rules.find(id).is_some(), "probe emits {id} but no rule handles it");
    }
    for r in &rules.rules {
        assert!(bad.contains(&r.id), "rule {} matches no probe finding", r.id);
        assert!(!r.problem.is_empty());
        assert!(!r.title.is_empty() && r.title.len() <= 60 && !r.title.ends_with('.'), "rule {} needs a short title for the GUI row", r.id);
        assert!(r.fixes.is_empty() || !r.fixed.is_empty(), "rule {} needs a `fixed` message", r.id);
        assert!(r.fixes.is_empty() || !r.resolved.is_empty(), "rule {} needs a `resolved` line", r.id);
        assert!(r.status == Status::Failed || !r.steps.is_empty(), "rule {} ends with the user but gives no steps", r.id);
        assert!(!r.fixes.is_empty() || !r.steps.is_empty(), "rule {} can neither fix nor tell the user what to do", r.id);
        for f in &r.fixes {
            assert!(fixes.contains(f), "rule {} references unknown fix {f}", r.id);
        }
    }
    let lab = include_str!("../../../lab/cat.ps1");
    for (fault, id, fix, status) in table {
        assert!(lab.contains(&format!("        {fault} ")), "lab/cat.ps1 has no fault {fault}");
        let r = rules.find(id).unwrap_or_else(|| panic!("{fault}: no rule {id}"));
        assert!(r.fixes.iter().any(|f| f == fix), "{fault}: {id} does not try {fix}");
        assert_eq!(r.status, *status, "{fault}: {id}");
    }
}

#[test]
fn audio_rules() {
    check(
        include_str!("../../../rules/audio.toml"),
        include_str!("win/audio.rs"),
        &[
            ("audio_service_stopped", "audio.service_stopped", "start_audio_service", Status::Failed),
            ("audio_device_disabled", "audio.device_disabled", "enable_sound_device", Status::Failed),
            ("mic_device_disabled", "audio.device_disabled", "enable_sound_device", Status::Failed),
            ("speaker_muted", "audio.speaker_muted", "unmute_speakers", Status::Failed),
            ("speaker_volume_zero", "audio.speaker_volume_low", "turn_up_speakers", Status::Failed),
            ("mic_muted", "audio.mic_muted", "unmute_microphone", Status::Failed),
            ("mic_volume_zero", "audio.mic_volume_low", "turn_up_microphone", Status::Failed),
            ("mic_privacy_off", "audio.mic_blocked", "allow_microphone", Status::NeedsUser),
            ("mic_desktop_apps_off", "audio.mic_blocked", "allow_microphone", Status::NeedsUser),
            ("site_mic_blocked_edge", "audio.site_mic_blocked", "unblock_site_microphone", Status::NeedsUser),
            ("site_mic_blocked_chrome", "audio.site_mic_blocked", "unblock_site_microphone", Status::NeedsUser),
        ],
    );
}

#[test]
fn printer_rules() {
    check(
        include_str!("../../../rules/printer.toml"),
        include_str!("win/printer.rs"),
        &[
            ("spooler_stopped", "printer.spooler_stopped", "start_spooler", Status::Failed),
            ("printer_paused", "printer.paused", "resume_printer", Status::Failed),
            ("printer_offline", "printer.offline", "printer_online", Status::Failed),
            ("print_job_stuck", "printer.stuck_jobs", "clear_stuck_jobs", Status::Failed),
            ("default_printer_wrong", "printer.default_wrong", "set_default_printer", Status::Failed),
        ],
    );
}

#[test]
fn slow_rules() {
    check(
        include_str!("../../../rules/slow.toml"),
        include_str!("win/slow.rs"),
        &[
            ("cpu_hog", "slow.cpu_hog", "lower_priority", Status::Failed),
            ("memory_hog", "slow.memory_low", "close_app", Status::Failed),
            ("disk_full_temp", "slow.disk_full", "clean_temp_files", Status::Failed),
            ("recycle_bin_full", "slow.disk_full", "empty_recycle_bin", Status::Failed),
            ("power_throttled", "slow.cpu_capped", "full_cpu_speed", Status::Failed),
        ],
    );
}

#[test]
fn pointer_rules() {
    check(
        include_str!("../../../rules/pointer.toml"),
        include_str!("win/pointer.rs"),
        &[
            ("touchpad_off", "pointer.touchpad_off", "turn_on_touchpad", Status::NeedsUser),
            ("touchpad_device_disabled", "pointer.touchpad_disabled", "enable_touchpad", Status::Failed),
            ("touchpad_driver_broken", "pointer.touchpad_driver_problem", "enable_touchpad_driver", Status::Failed),
            ("touchpad_uninstalled", "pointer.no_touchpad", "scan_for_touchpad", Status::NeedsUser),
        ],
    );
}

#[test]
fn bluetooth_rules() {
    check(
        include_str!("../../../rules/bluetooth.toml"),
        include_str!("win/bluetooth.rs"),
        &[
            ("bluetooth_off", "bluetooth.off", "bluetooth_on", Status::NeedsUser),
            ("bluetooth_service_stopped", "bluetooth.service_stopped", "start_bluetooth_service", Status::Failed),
        ],
    );
}

#[test]
fn driver_rules() {
    check(include_str!("../../../rules/driver.toml"), include_str!("win/driver.rs"), &[("driver_generic_audio", "driver.generic", "use_vendor_driver", Status::Failed)]);
}

#[test]
fn camera_rules() {
    check(
        include_str!("../../../rules/camera.toml"),
        include_str!("win/camera.rs"),
        &[
            ("camera_privacy_off", "camera.blocked", "allow_camera", Status::NeedsUser),
            ("camera_desktop_apps_off", "camera.blocked", "allow_camera", Status::NeedsUser),
            ("camera_device_disabled", "camera.disabled", "enable_camera", Status::Failed),
            ("camera_in_use", "camera.in_use", "close_camera_app", Status::NeedsUser),
            ("site_camera_blocked_edge", "camera.site_camera_blocked", "unblock_site_camera", Status::NeedsUser),
            ("site_camera_blocked_chrome", "camera.site_camera_blocked", "unblock_site_camera", Status::NeedsUser),
        ],
    );
}

#[test]
fn display_rules() {
    check(
        include_str!("../../../rules/display.toml"),
        include_str!("win/display.rs"),
        &[("display_rotated", "display.rotated", "fix_rotation", Status::NeedsUser), ("brightness_low", "display.too_dark", "turn_up_brightness", Status::Failed)],
    );
}

#[test]
fn keyboard_rules() {
    let recent = |f| (f, "keyboard.accessibility_recent", "reset_accessibility_toggle", Status::NeedsUser);
    check(
        include_str!("../../../rules/keyboard.toml"),
        include_str!("win/keyboard.rs"),
        &[recent("sticky_keys_on"), recent("filter_keys_on"), recent("mouse_keys_on"), recent("high_contrast_on"), recent("narrator_on"), recent("magnifier_on")],
    );
}

#[test]
fn battery_rules() {
    check(include_str!("../../../rules/battery.toml"), include_str!("win/battery.rs"), &[("battery_device_disabled", "battery.device_disabled", "enable_battery_device", Status::Failed)]);
    // Hardware outcomes never claim a fix and always say so plainly.
    let rules = Rules::parse(include_str!("../../../rules/battery.toml")).unwrap();
    for id in ["battery.unreadable", "battery.worn", "battery.not_found", "battery.driver_problem"] {
        let r = rules.find(id).unwrap();
        assert_eq!(r.status, Status::NeedsUser, "{id}");
        assert!(r.problem.contains("Autoheal can't fix hardware") && r.steps.len() >= 2, "{id}");
    }
    assert!(rules.find("battery.unreadable").unwrap().problem.starts_with("Windows can't read this battery properly. This usually means the battery isn't compatible with this laptop or is faulty."));
}

#[test]
fn internet_rules_have_titles() {
    // The internet rules are checked against probes.rs elsewhere; here only the titles the quick check shows.
    for r in Rules::parse(include_str!("../../../rules/internet.toml")).unwrap().rules {
        assert!(!r.title.is_empty() && r.title.len() <= 60, "rule {} needs a short title", r.id);
    }
}

#[test]
fn quick_check_flags_have_the_gui_shape() {
    use crate::{Finding, Layer};
    use serde_json::json;
    let rules = Rules::parse(include_str!("../../../rules/camera.toml")).unwrap();
    let f = |id: &str, ok: bool| Finding { ok, ..Finding::bad(id, Layer::Local, "x", json!({})) };
    let flags = crate::engine::flags("camera", &rules, &[f("camera.driver_problem", false), f("camera.device", true), f("camera.driver_problem", false), f("camera.unknown", false)]);
    assert_eq!(flags.len(), 1, "one flag per root cause, only for failing findings with a rule");
    let v = serde_json::to_value(&flags[0]).unwrap();
    assert_eq!(
        v,
        json!({"category": "camera", "root_cause": "camera.driver_problem", "title": "Your camera's driver isn't working", "summary": "The camera's driver isn't working, so apps can't use the camera."})
    );
}

#[test]
fn quick_checks_cover_the_common_problems_and_stay_fast() {
    // (module, calls its judge must make). All PowerShell reads are quick_parts, which the round batches into one run.
    let srcs = [
        (include_str!("win/audio.rs"), &["service_of(", "devices_of(", "speakers_of(c, false)", "microphone_of(c, false)", "privacy_of(", "browsers_of("][..]),
        (include_str!("win/bluetooth.rs"), &["adapter_of(", "service_of(", "radio_of("][..]),
        (include_str!("win/pointer.rs"), &["device_of(", "setting_of("][..]),
        (include_str!("win/camera.rs"), &["device_of(", "privacy_of(", "browsers_of("][..]),
        (include_str!("win/printer.rs"), &["spooler_of(", "jobs_of("][..]),
        (include_str!("win/slow.rs"), &["disk_of(", "power(c)"][..]),
        (include_str!("win/driver.rs"), &["problems_of("][..]),
        (include_str!("win/display.rs"), &["brightness_of("][..]),
        (include_str!("win/keyboard.rs"), &["recent_of("][..]),
        (include_str!("win/battery.rs"), &["device_of(", "power()", "charging_of(", "saver_of("][..]),
    ];
    for (src, must) in srcs {
        let section = |start: &str| src.split(start).nth(1).unwrap_or_else(|| panic!("module has {start}")).split("\n}\n").next().unwrap().to_string();
        let (parts, judge) = (section("pub fn quick_parts() -> Vec<Part> {"), section("pub fn quick_of(c: &mut Ctx, v: &Value) -> Vec<Finding> {"));
        for m in must {
            assert!(judge.contains(m), "quick check misses {m}:\n{judge}");
        }
        for ps in ["ps_json(", "ps_list(", "ps_batch(", "ps(", "endpoint_name("] {
            assert!(!judge.contains(ps), "the judge runs no PowerShell of its own ({ps}):\n{judge}");
        }
        // A helper in the user's session, CPU sampling, the camera's users, every device's driver list, the Recycle
        // Bin's size or the WMI power classes take seconds.
        for slow in ["user_code", "as_user", "read_screens", "foreground_hkl", "layout(", "cpu", "in_use", "generic(", "candidates", "all(c)", "report()", "disk_script(true)", "devices_script(true)", "Win32_PowerSettingDataIndex"] {
            assert!(!parts.contains(slow) && !judge.contains(slow), "{slow} is too slow for the quick check");
        }
    }
}
