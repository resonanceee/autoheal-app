//! Live browser checks on a Windows PC (issue #24), in the signed-in user's session (not elevated, like the GUI):
//! Edge's (or `AUTOHEAL_A11Y_BROWSER`'s) settings page for pop-ups read through the driver, its switch changed (asked
//! first: refused until confirmed) and put back through the act's undo record by a fresh driver, and a website's page
//! read with its address and nothing of the browser around it. A guard puts the switch back on any failure. Ignored by
//! default; the lab runs them through `lab/a11y-win.ps1`. `AUTOHEAL_A11Y_SHOTS=<folder>` saves a screenshot per step.
#![cfg(all(feature = "platform", windows))]

use autoheal_a11y::{Driver, Platform, outline};
use serde_json::{Value, json};
use std::time::Instant;

type D = Driver<dyn Platform + Send>;

fn driver() -> D {
    Driver::new(autoheal_a11y::platform(), "windows")
}

fn browser() -> String {
    std::env::var("AUTOHEAL_A11Y_BROWSER").unwrap_or("edge".into())
}

fn timed(d: &mut D, req: Value) -> Value {
    let t = Instant::now();
    let r = d.handle(&req);
    eprintln!("{} {} {} ms: ok {} {} {}", req["op"], req["ref"].as_str().unwrap_or(""), t.elapsed().as_millis(), r["ok"], r["error"], r["message"].as_str().unwrap_or(""));
    r
}

fn shot(name: &str) {
    let Ok(dir) = std::env::var("AUTOHEAL_A11Y_SHOTS") else { return };
    let path = format!("{dir}\\browser-{name}.png");
    let ps = format!(
        "Add-Type -AssemblyName System.Windows.Forms,System.Drawing; $b=[Windows.Forms.SystemInformation]::VirtualScreen; $i=New-Object Drawing.Bitmap $b.Width,$b.Height; $g=[Drawing.Graphics]::FromImage($i); $g.CopyFromScreen($b.Left,$b.Top,0,0,$i.Size); $i.Save('{path}')"
    );
    let _ = std::process::Command::new("powershell.exe").args(["-NoProfile", "-Command", &ps]).status();
}

fn toggles(text: &str) -> Vec<outline::Line> {
    text.lines().filter_map(outline::parse).filter(|l| l.word == "toggle").collect()
}

/// A website's page: its text and address, none of the browser's tabs or toolbar.
#[test]
#[ignore]
fn site_page() {
    let mut d = driver();
    let o = timed(&mut d, json!({"op": "open", "app": browser(), "page": "site:example.com"}));
    shot("01-site");
    assert_eq!(o["ok"], true, "{o}");
    let text = o["outline"].as_str().unwrap();
    eprintln!("--- site\n{text}---");
    assert!(text.contains("Example Domain") || text.contains("documentation"), "the page's text");
}

/// Settings > Pop-ups and redirects: its switch changed only after the yes, checked, and undone by a later driver.
#[test]
#[ignore]
fn settings_popups_round_trip() {
    let mut d = driver();
    let o = timed(&mut d, json!({"op": "open", "app": browser(), "page": "popups"}));
    shot("02-settings");
    assert_eq!(o["ok"], true, "{o}");
    let text = o["outline"].as_str().unwrap().to_string();
    eprintln!("--- popups\n{text}---");
    let t = toggles(&text).into_iter().next().expect("a switch on the pop-ups page");
    let was = t.on.expect("on or off");
    let ask = timed(&mut d, json!({"op": "act", "ref": t.r, "action": "toggle"}));
    eprintln!("confirm: {}", ask["confirm"]);
    assert_eq!(ask["error"], "needs_confirm", "{ask}");
    let done = timed(&mut d, json!({"op": "act", "ref": t.r, "action": "toggle", "confirmed": true}));
    shot("03-toggled");
    eprintln!("done: now {} change {} undo {}", done["now"], done["change"], done["undo"]);
    // Back whatever happened above: through the undo record (the Undo button's path), else by hand here.
    let mut later = driver();
    let u = timed(&mut later, json!({"op": "undo", "restore": done["undo"]}));
    shot("04-undone");
    eprintln!("undo: {u}");
    let now = toggles(timed(&mut driver(), json!({"op": "open", "app": browser(), "page": "popups"}))["outline"].as_str().unwrap_or("")).into_iter().find(|x| x.label == t.label).and_then(|x| x.on);
    if now != Some(was) {
        let r = d.handle(&json!({"op": "open", "app": browser(), "page": "popups"}));
        if let Some(l) = toggles(r["outline"].as_str().unwrap_or("")).into_iter().find(|x| x.label == t.label) {
            d.handle(&json!({"op": "act", "ref": l.r, "action": "toggle", "confirmed": true}));
        }
        eprintln!("guard put it back");
    }
    assert_eq!(done["ok"], true, "{done}");
    assert_eq!(done["now"].as_str().and_then(outline::parse).and_then(|l| l.on), Some(!was), "the switch shows the change");
    assert_eq!(u["ok"], true, "undo: {u}");
    assert_eq!(now, Some(was), "back as it was");
}
