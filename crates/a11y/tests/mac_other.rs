//! Live check on a Mac of any other app (`App::Other`): opens Calculator by name, through the same lookup as any app
//! (its .app by name or localized name, read by bundle id), and dumps its outline. Read-only: it never acts. Ignored
//! by default (it opens a window); run with `cargo test -p autoheal-a11y --features platform --test mac_other --
//! --ignored --nocapture` in a terminal that has the Accessibility permission.
#![cfg(all(feature = "platform", target_os = "macos"))]

use serde_json::json;

#[test]
#[ignore]
fn reads_calculator_by_name() {
    let mut d = autoheal_a11y::Driver::new(autoheal_a11y::platform(), "macos");
    if !d.p.trusted() {
        eprintln!("SKIPPED: this test runner lacks the Accessibility permission.");
        return;
    }
    let r = d.handle(&json!({"op": "open", "app": "app", "page": "Calculator"}));
    eprintln!("{}", r["outline"].as_str().unwrap_or(&r.to_string()));
    assert_eq!(r["ok"], true, "{r}");
    let text = r["outline"].as_str().unwrap();
    assert!(text.starts_with("window\n"), "the window title stays out: {text}");
    assert!(text.lines().any(|l| l.trim_start().starts_with("[b")), "Calculator's buttons: {text}");
    assert_eq!(d.handle(&json!({"op": "read"}))["ok"], true);
    // A refused app is never opened, whatever is installed.
    assert_eq!(d.handle(&json!({"op": "open", "app": "app", "page": "Terminal"}))["error"], "not_allowed");
}
