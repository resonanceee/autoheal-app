//! Live check on a Mac: opens System Settings > Appearance and reads its outline. Ignored by default (it opens a
//! window); run with `cargo test -p autoheal-a11y --features platform -- --ignored --nocapture`. Needs the
//! Accessibility permission for the app running the test (Terminal, iTerm, the IDE): without it the test says so and
//! skips, it never tries to get around TCC.
#![cfg(all(feature = "platform", target_os = "macos"))]

use serde_json::json;

#[test]
#[ignore]
fn reads_appearance_settings() {
    let mut d = autoheal_a11y::Driver::new(autoheal_a11y::platform(), "macos");
    if !d.p.trusted() {
        eprintln!(
            "SKIPPED: this test runner lacks the Accessibility permission. Grant it to the terminal app in System Settings > Privacy & Security > Accessibility, then run again."
        );
        return;
    }
    let r = d.handle(&json!({"op": "open", "app": "system_settings", "page": "com.apple.Appearance-Settings.extension"}));
    eprintln!("{}", r["outline"].as_str().unwrap_or(&r.to_string()));
    assert_eq!(r["ok"], true, "{r}");
    let text = r["outline"].as_str().unwrap();
    assert!(text.starts_with("window"), "{text}");
    assert!(
        text.lines().any(|l| l.trim_start().starts_with('[')),
        "something to act on: {text}"
    );
    eprintln!("{} lines", text.lines().count());
    // Every control says what it controls, and the user's own name never shows (checked without printing it).
    assert!(!text.contains(" \"\""), "an unlabelled control: {text}");
    // Checked on the real output, compared the way the masking compares (NFC, any whitespace, case), never printed.
    let me = d.p.identity();
    assert!(!me.is_empty(), "the OS gave no user name to mask");
    let folded = autoheal_a11y::outline::fold(text);
    for name in me
        .iter()
        .map(|n| autoheal_a11y::outline::fold(n))
        .filter(|n| n.contains(' '))
    {
        assert!(
            !folded.contains(&name),
            "the user's full name is in the outline"
        );
    }
    assert!(
        !folded.contains("apple account") && !folded.contains("apple id"),
        "the account row is not masked"
    );
    assert!(
        text.lines()
            .all(|l| !autoheal_a11y::outline::personal(l, &me)),
        "a line still names the user"
    );
    assert_eq!(d.handle(&json!({"op": "read"}))["ok"], true);
}
