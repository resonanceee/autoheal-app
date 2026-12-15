//! An Android phone plugged in with USB debugging on, read for real (run_rules phone). Needs a phone, so ignored by
//! default; stop any adb server first (it holds the phone):
//!
//!   adb kill-server; AUTOHEAL_DATA=<scratch dir> cargo test -p autoheal-agent --test phone_live -- --ignored --nocapture

#[cfg(any(target_os = "macos", windows))]
#[test]
#[ignore]
fn reads_the_plugged_in_android_phone() {
    let t = std::time::Instant::now();
    let r = autoheal_agent::phone_android::check(&mut |s| eprintln!("step: {s}"));
    println!("{r:#}\n{:?}", t.elapsed());
    assert_eq!(r["category"], "phone");
    assert!(r["phone"]["device"]["model"].as_str().is_some_and(|m| !m.is_empty()), "not read: {}", r["summary"]);
}
