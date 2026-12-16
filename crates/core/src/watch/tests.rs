use super::*;

fn of(name: &str) -> Vec<Sample> {
    scripted(name).unwrap_or_else(|| panic!("no script {name}"))
}

#[test]
fn every_scripted_class_is_told_apart() {
    for (name, root_id, n) in [
        ("none", "watch.none", 0),
        ("wifi", "watch.wifi", 2),
        ("weak_wifi", "watch.weak_wifi", 2),
        ("router_hangs", "watch.router_hangs", 2),
        ("router_restarts", "watch.router_restarts", 2),
        ("router_restarts_wired", "watch.router_restarts", 2),
        ("router_restarts_once", "watch.router_restarts", 1),
        ("line", "watch.line", 2),
        ("line_reconnect", "watch.line", 2),
        ("line_restarts", "watch.line_restarts", 2),
        ("dns", "watch.dns", 2),
    ] {
        let d = drops(&of(name));
        assert_eq!((root(&d), d.len()), (root_id, n), "{name}: {d:?}");
    }
}

#[test]
fn a_single_bad_sample_and_a_sleep_are_no_drop() {
    let mut s = of("none");
    s[10].internet = 0;
    assert!(drops(&s).is_empty(), "one 5 s blip");
    // The computer slept: an hour between two samples, then everything is fine.
    for x in s.iter_mut().skip(40) {
        x.t += 3600;
    }
    s[39].internet = 0;
    s[40].internet = 0;
    assert!(drops(&s).is_empty(), "the samples around a sleep are not one run: {:?}", drops(&s));
}

#[test]
fn a_drop_still_going_at_the_end_is_ongoing() {
    let mut s = of("none");
    for x in s.iter_mut().skip(100) {
        x.internet = 0;
    }
    let d = drops(&s);
    assert_eq!(d.len(), 1);
    assert!(d[0].ongoing && d[0].kind == Kind::Line, "{d:?}");
    assert!(line(&d[0], 0).starts_with("From "), "{}", line(&d[0], 0));
}

#[test]
fn the_router_word_for_a_line_drop_is_kept() {
    let d = drops(&of("line"));
    assert_eq!(d[0].error.as_deref(), Some("ERROR_NO_CARRIER"));
    let r = report(&of("line"), 0, false);
    assert!(r.details.contains("ERROR_NO_CARRIER"), "{}", r.details);
}

#[test]
fn the_vodafone_restart_loop_reads_as_line_then_restart_with_what_to_tell_the_provider() {
    let s = of("line_restarts");
    let r = report(&s, 3600, false);
    assert_eq!(r.root_cause.as_deref(), Some("watch.line_restarts"));
    assert_eq!(r.status, Status::NotYourFault);
    assert!(r.summary.contains("losing its internet line") && r.summary.contains("restarts itself") && r.summary.contains("computer is fine"), "{}", r.summary);
    let tell = &r.steps_for_user[0];
    assert!(tell.starts_with("Tell your provider:") && tell.contains("It happened at "), "{tell}");
    // Times are local (offset +1 h here) and both drops are named.
    let at = tell.split("It happened at ").nth(1).unwrap().split('.').next().unwrap();
    assert_eq!(at.split(", ").count(), 2, "{tell}");
    assert_eq!(r.findings.iter().filter(|f| f.id == "watch.drop").count(), 2);
    assert!(r.findings.iter().all(|f| !f.summary.is_empty()));
    let text = serde_json::to_string(&r).unwrap();
    assert!(!text.contains("203.0.113") && !text.contains("bssid"), "no address or BSSID in the report: {text}");
    assert!(!r.summary.contains("contact your provider"));
}

#[test]
fn nothing_seen_says_so_and_offers_to_watch_again() {
    let r = report(&of("none"), 0, false);
    assert_eq!((r.status, r.root_cause.as_deref()), (Status::Healthy, Some("watch.none")));
    assert!(r.summary.contains("held the whole time"), "{}", r.summary);
    let r = report(&of("none"), 0, true);
    assert!(r.summary.starts_with("Nothing dropped while I watched (10 min)"), "{}", r.summary);
}

#[test]
fn local_clock() {
    assert_eq!(clock(0, 0), "00:00");
    assert_eq!(clock(3600 * 13 + 125, 3600), "14:02");
    assert_eq!(clock(60, -3600), "23:01");
}

#[test]
fn texts_have_no_dash_separators() {
    for name in ["none", "wifi", "weak_wifi", "router_hangs", "router_restarts", "router_restarts_once", "line", "line_restarts", "dns"] {
        let r = report(&of(name), 0, false);
        for t in std::iter::once(&r.summary).chain(&r.steps_for_user).chain(std::iter::once(&r.details)) {
            assert!(!t.contains('—') && !t.contains(" – "), "{name}: {t}");
        }
    }
}

#[test]
fn a_wifi_down_while_everything_answers_is_no_drop() {
    let mut s = of("none");
    for x in s.iter_mut().skip(20).take(10) {
        x.wifi = Some(Link::default());
    }
    assert!(drops(&s).is_empty(), "the lab laptop on Ethernet with its Wi-Fi off: {:?}", drops(&s));
}

#[test]
fn a_router_that_restarts_again_and_again_is_a_reboot_loop() {
    // Issue #34: twice or more by itself is a loop (power adapter or the router), never "restart the router".
    let r = report(&of("router_restarts"), 0, false);
    assert!(r.summary.starts_with("Your router keeps restarting by itself"), "{}", r.summary);
    assert!(r.steps_for_user.iter().any(|s| s.contains("another power adapter")) && r.steps_for_user.iter().any(|s| s.contains("replace")), "{:?}", r.steps_for_user);
    assert!(!r.steps_for_user.iter().any(|s| s.starts_with("Restart")), "{:?}", r.steps_for_user);
    // Once is no loop yet.
    let r = report(&of("router_restarts_once"), 0, false);
    assert!(r.summary.starts_with("Your router restarted itself while I watched"), "{}", r.summary);
}
