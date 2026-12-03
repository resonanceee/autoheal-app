//! Live experiment on a Mac: can the AX layer switch an app's access in System Settings > Privacy & Security >
//! Microphone (and Camera)? Opens the pane, finds the app's row, reads its switch, switches it through the platform's
//! act path (AXPress, as the driver does), reads the window again to see whether it took, then switches it back and
//! checks the original state. A guard puts it back even when an assertion fails.
//! Ignored by default (it changes a privacy setting and puts it back):
//! `AUTOHEAL_A11Y_APP=Signal cargo test -p autoheal-a11y --features platform --test mac_privacy -- --ignored --nocapture --test-threads 1`
//! `AUTOHEAL_A11Y_PANE=Privacy_Camera` checks Camera instead. Needs the Accessibility permission (Terminal).
#![cfg(all(feature = "platform", target_os = "macos"))]

use autoheal_a11y::outline::{self, Limits, Refs};
use autoheal_a11y::{Act, App, Platform, Target};
use std::time::{Duration, Instant};

type P = Box<dyn Platform + Send>;

/// What TCC itself has for the app (an independent check): the user's TCC.db, readable only with Full Disk Access.
fn tcc(app: &str) -> String {
    let db = format!(
        "{}/Library/Application Support/com.apple.TCC/TCC.db",
        std::env::var("HOME").unwrap_or_default()
    );
    let q = format!(
        "select service, client, auth_value from access where service in ('kTCCServiceMicrophone','kTCCServiceCamera') and lower(client) like '%{}%'",
        app.to_lowercase().replace('\'', "")
    );
    match std::process::Command::new("/usr/bin/sqlite3")
        .arg(&db)
        .arg(&q)
        .output()
    {
        Ok(o) => format!(
            "{}{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        )
        .trim()
        .replace('\n', "; "),
        Err(e) => format!("sqlite3: {e}"),
    }
}

/// The pane's outline now (after it stops changing, at most `wait`), and the refs to act by. A sheet macOS shows
/// after a switch ("Signal can use the microphone once it quits": Quit & Reopen, Later) is answered Later, so the
/// app keeps running, and printed.
fn look(p: &mut P, refs: &mut Refs, wait: Duration) -> String {
    let text = settled(p, refs, wait);
    let later =
        regex::Regex::new(r"(?i)^(later|später|più tardi|plus tard|позже|más tarde)$").unwrap();
    let Some(b) = text
        .lines()
        .filter_map(outline::parse)
        .find(|l| l.word == "button" && later.is_match(&l.label))
    else {
        return text;
    };
    eprintln!("sheet:\n{text}answering {:?}", b.label);
    let key = refs.key(&b.r).expect("shown").to_string();
    if let Err(f) = p.act(&key, Act::Invoke, None) {
        eprintln!("Later failed: {}", f.message);
    }
    std::thread::sleep(Duration::from_secs(1));
    settled(p, refs, wait)
}

fn settled(p: &mut P, refs: &mut Refs, wait: Duration) -> String {
    let end = Instant::now() + wait;
    let mut prev = String::new();
    loop {
        if let Ok(tree) = p.snapshot(App::MacSystemSettings) {
            let o = outline::build(&tree, refs, Limits::default(), &p.identity());
            if o.text == prev || Instant::now() >= end {
                return o.text;
            }
            prev = o.text;
        }
        std::thread::sleep(Duration::from_millis(300));
    }
}

/// The app's switch: (ref, line) of the toggle whose label names the app.
fn switch(text: &str, app: &str) -> Option<(String, outline::Line)> {
    let app = app.to_lowercase();
    text.lines()
        .filter_map(outline::parse)
        .find(|l| l.word == "toggle" && l.label.to_lowercase().contains(&app))
        .map(|l| (l.r.clone(), l))
}

fn state(p: &mut P, refs: &mut Refs, app: &str) -> Option<bool> {
    switch(&look(p, refs, Duration::from_secs(3)), app).and_then(|(_, l)| l.on)
}

/// Presses the app's switch (found again by label: the key is the platform's, from the last snapshot).
fn press(p: &mut P, refs: &mut Refs, app: &str) -> Result<(), String> {
    let text = look(p, refs, Duration::from_secs(3));
    let (r, _) = switch(&text, app).ok_or("switch gone")?;
    let key = refs.key(&r).ok_or("no key")?.to_string();
    p.act(&key, Act::Toggle, None)
        .map_err(|f| format!("{}: {}", f.code, f.message))
}

struct Restore<'a> {
    p: &'a mut P,
    refs: &'a mut Refs,
    app: String,
    was: bool,
}

impl Drop for Restore<'_> {
    fn drop(&mut self) {
        let now = state(self.p, self.refs, &self.app);
        if now != Some(self.was) {
            eprintln!("restoring: switch reads {now:?}, was {}", self.was);
            if let Err(e) = press(self.p, self.refs, &self.app) {
                eprintln!("restore press failed: {e}");
            }
            std::thread::sleep(Duration::from_secs(2));
            eprintln!(
                "restored: {}",
                state(self.p, self.refs, &self.app) == Some(self.was)
            );
        }
    }
}

/// Puts the app's switch to `AUTOHEAL_A11Y_ENSURE` (on/off): the repair when a run was cut short.
#[test]
#[ignore]
fn ensure_switch() {
    let Ok(want) = std::env::var("AUTOHEAL_A11Y_ENSURE") else {
        return;
    };
    let want = want == "on";
    let mut p: P = autoheal_a11y::platform();
    let app = std::env::var("AUTOHEAL_A11Y_APP").unwrap_or("Signal".into());
    let pane = std::env::var("AUTOHEAL_A11Y_PANE").unwrap_or("Privacy_Microphone".into());
    let mut refs = Refs::default();
    p.launch(&Target {
        app: App::MacSystemSettings,
        page: format!("com.apple.preference.security?{pane}"),
    })
    .expect("open");
    std::thread::sleep(Duration::from_secs(2));
    let now = state(&mut p, &mut refs, &app);
    eprintln!("{app} {pane}: {now:?}, want {want}");
    if now == Some(!want) {
        eprintln!("press: {:?}", press(&mut p, &mut refs, &app));
        std::thread::sleep(Duration::from_secs(2));
    }
    let end = state(&mut p, &mut refs, &app);
    eprintln!("{app} {pane}: now {end:?}; TCC: {}", tcc(&app));
    assert_eq!(end, Some(want));
}

#[test]
#[ignore]
fn switches_an_apps_microphone_access_and_back() {
    let mut p: P = autoheal_a11y::platform();
    if !p.trusted() {
        eprintln!("SKIPPED: this test runner lacks the Accessibility permission.");
        return;
    }
    let app = std::env::var("AUTOHEAL_A11Y_APP")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("Signal".into());
    let pane = std::env::var("AUTOHEAL_A11Y_PANE")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("Privacy_Microphone".into());
    let mut refs = Refs::default();
    // The legacy pane id first (what macOS 13 to 26 still route), then the extension's own.
    let mut text = String::new();
    for page in [
        format!("com.apple.preference.security?{pane}"),
        format!("com.apple.settings.PrivacySecurity.extension?{pane}"),
    ] {
        p.launch(&Target {
            app: App::MacSystemSettings,
            page: page.clone(),
        })
        .expect("open");
        std::thread::sleep(Duration::from_secs(2));
        text = look(&mut p, &mut refs, Duration::from_secs(10));
        eprintln!("--- {page}\n{text}---");
        if switch(&text, &app).is_some() {
            break;
        }
    }
    let Some((r, line)) = switch(&text, &app) else {
        panic!("no switch labelled {app:?} in the outline above");
    };
    let was = line.on.expect("the switch shows on/off");
    eprintln!(
        "{app}: [{r}] toggle {:?} {}; TCC: {}",
        line.label,
        if was { "on" } else { "off" },
        tcc(&app)
    );
    let g = Restore {
        p: &mut p,
        refs: &mut refs,
        app: app.clone(),
        was,
    };

    let t0 = Instant::now();
    let pressed = press(g.p, g.refs, &app);
    eprintln!("press: {pressed:?}");
    std::thread::sleep(Duration::from_secs(2));
    // A sheet or dialog (Touch ID, password, "Quit & Reopen") shows in the window's outline.
    let after = look(g.p, g.refs, Duration::from_secs(5));
    let now = switch(&after, &app).and_then(|(_, l)| l.on);
    eprintln!(
        "after press ({} ms): switch reads {now:?}; TCC: {}",
        t0.elapsed().as_millis(),
        tcc(&app)
    );
    for l in outline::diff(&text, &after).lines() {
        eprintln!("{l}");
    }
    assert!(pressed.is_ok(), "the press failed");
    assert_eq!(now, Some(!was), "the switch did not change");
    // The real permission, as TCC sees it, is in the report too (tccutil cannot read; the user's TCC.db needs FDA).

    let back = press(g.p, g.refs, &app);
    eprintln!("press back: {back:?}");
    std::thread::sleep(Duration::from_secs(2));
    let end = state(g.p, g.refs, &app);
    let after2 = look(g.p, g.refs, Duration::from_secs(3));
    for l in outline::diff(&after, &after2).lines() {
        eprintln!("{l}");
    }
    eprintln!("after press back: switch reads {end:?}; TCC: {}", tcc(&app));
    assert_eq!(end, Some(was), "the original state is not back");
    eprintln!("round trip ok");
}
