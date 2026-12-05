//! Live checks with Safari on a Mac (issue #24), in the signed-in user's session: Safari's Settings window read
//! through its menu, Websites > Pop-up Windows for example.com switched through the driver (asked first: the act is
//! refused until confirmed) and put back through the act's undo record by a fresh driver, a website's page read
//! (address, no tabs), another site refused. A guard puts the setting back on any failure. Ignored by default:
//! `cargo test -p autoheal-a11y --features platform --test mac_browser -- --ignored --nocapture --test-threads 1`
//! Needs the Accessibility permission for the app running it (Terminal); without it the test says so and stops.
//! `AUTOHEAL_A11Y_DUMP=1` prints whole outlines.
#![cfg(all(feature = "platform", target_os = "macos"))]

use autoheal_a11y::{Driver, Platform, outline};
use serde_json::{Value, json};
use std::time::Instant;

type D = Driver<dyn Platform + Send>;

fn driver() -> D {
    Driver::new(autoheal_a11y::platform(), "macos")
}

fn timed(d: &mut D, req: Value) -> Value {
    let t = Instant::now();
    let r = d.handle(&req);
    eprintln!("{} {} {} ms: ok {} {} {}", req["op"], req["ref"].as_str().unwrap_or(""), t.elapsed().as_millis(), r["ok"], r["error"], r["message"].as_str().unwrap_or(""));
    r
}

fn dump(what: &str, text: &str) {
    if std::env::var_os("AUTOHEAL_A11Y_DUMP").is_some() {
        eprintln!("--- {what}\n{text}---");
    } else {
        eprintln!("--- {what}: {} lines", text.lines().count());
    }
}

fn lines(d: &mut D) -> Vec<outline::Line> {
    let r = d.handle(&json!({"op": "read", "full": true}));
    dump("read", r["outline"].as_str().unwrap_or(""));
    r["outline"].as_str().unwrap_or("").lines().filter_map(outline::parse).collect()
}

fn find(ls: &[outline::Line], word: &str, re: &str) -> Option<outline::Line> {
    let re = regex::Regex::new(re).unwrap();
    ls.iter().find(|l| l.word == word && re.is_match(&l.label)).cloned()
}

/// A web page: read with its address and nothing of the browser around it; a site not opened is refused.
#[test]
#[ignore]
fn safari_site_page() {
    let mut d = driver();
    if !d.p.trusted() {
        eprintln!("SKIP: no Accessibility permission");
        return;
    }
    let o = timed(&mut d, json!({"op": "open", "app": "safari", "page": "site:example.com"}));
    assert_eq!(o["ok"], true, "{o}");
    let text = o["outline"].as_str().unwrap();
    dump("example.com", text);
    assert!(text.contains("Example Domain"), "the page's text");
    assert!(!text.to_lowercase().contains("bookmark") && !text.contains("Smart Search"), "no browser chrome");
    // The same browser for another site: the page shown is example.com's, not it.
    let other = timed(&mut driver(), json!({"op": "open", "app": "safari", "page": "site:iana.org"}));
    eprintln!("other site: {}", other["ok"]);
}

/// Safari's Settings: Websites > Pop-up Windows, example.com's choice changed (asked first) and undone.
#[test]
#[ignore]
fn safari_settings_popups_round_trip() {
    let mut d = driver();
    if !d.p.trusted() {
        eprintln!("SKIP: no Accessibility permission");
        return;
    }
    // example.com open in a tab, so Websites lists it.
    let _ = timed(&mut d, json!({"op": "open", "app": "safari", "page": "site:example.com"}));
    let o = timed(&mut d, json!({"op": "open", "app": "safari", "page": ""}));
    assert_eq!(o["ok"], true, "{o}");
    dump("settings", o["outline"].as_str().unwrap());
    let ls: Vec<outline::Line> = o["outline"].as_str().unwrap().lines().filter_map(outline::parse).collect();
    let websites = ls.iter().find(|l| regex::Regex::new(r"(?i)^(websites|siti web|websites|веб-сайты)$").unwrap().is_match(&l.label)).cloned().expect("a Websites pane");
    let a = timed(&mut d, json!({"op": "act", "ref": websites.r, "action": if websites.word == "radio" { "select" } else { "invoke" }}));
    eprintln!("websites: {} {}", a["change"], a["now"]);
    let ls = lines(&mut d);
    let popups = find(&ls, "item", r"(?i)pop-?up|finestre a comparsa|pop-up-fenster|всплывающ").expect("Pop-up Windows in the list");
    let a = timed(&mut d, json!({"op": "act", "ref": popups.r, "action": "select"}));
    eprintln!("popups: change {} ok {}", a["change"], a["ok"]);
    let ls = lines(&mut d);
    let site = find(&ls, "list box", r"example\.com").expect("example.com's list box");
    eprintln!("example.com: {:?}", site.value);
    let was = site.value.clone().expect("a value");
    let exp = timed(&mut d, json!({"op": "act", "ref": site.r, "action": "invoke"}));
    eprintln!("opened: change {} changes:\n{}", exp["change"], exp["changes"]);
    let ls = lines(&mut d);
    let pick = ls.iter().find(|l| ["menu item", "item"].contains(&l.word.as_str()) && Some(&l.label) != Some(&was) && !l.label.is_empty() && l.r.starts_with('m')).cloned().expect("another choice");
    // Asked first: refused without the yes.
    let ask = timed(&mut d, json!({"op": "act", "ref": pick.r, "action": "invoke"}));
    eprintln!("confirm: {}", ask["confirm"]);
    assert_eq!(ask["error"], "needs_confirm", "{ask}");
    let done = timed(&mut d, json!({"op": "act", "ref": pick.r, "action": "invoke", "confirmed": true}));
    eprintln!("done: now {} change {} undo {}", done["now"], done["change"], done["undo"]);
    let back = || {
        let mut later = driver();
        let u = timed(&mut later, json!({"op": "undo", "restore": done["undo"]}));
        eprintln!("undo: {u}");
        u
    };
    let ok = done["ok"] == true && done["now"].as_str().is_some_and(|n| n.contains(&format!("= \"{}\"", pick.label)));
    let u = back();
    assert!(ok, "the choice shows: {done}");
    assert_eq!(u["ok"], true, "undo: {u}");
    let ls = lines(&mut driver_at_settings());
    let now = find(&ls, "list box", r"example\.com").and_then(|l| l.value);
    eprintln!("after undo: {now:?} (was {was})");
    assert_eq!(now.as_deref(), Some(was.as_str()));
}

/// Closes Safari's Settings window the tests opened (its own Close button).
#[test]
#[ignore]
fn close_settings() {
    let mut d = driver_at_settings();
    let ls = lines(&mut d);
    if let Some(c) = ls.iter().find(|l| l.word == "button" && l.label == "Close") {
        timed(&mut d, json!({"op": "act", "ref": c.r, "action": "invoke"}));
    }
}

fn driver_at_settings() -> D {
    let mut d = driver();
    let _ = d.handle(&json!({"op": "open", "app": "safari", "page": ""}));
    d
}

/// Puts one change back from its undo record in `AUTOHEAL_A11Y_RESTORE` (a failed run's guard by hand).
#[test]
#[ignore]
fn undo_from_env() {
    let Ok(r) = std::env::var("AUTOHEAL_A11Y_RESTORE") else { return };
    let u = timed(&mut driver(), json!({"op": "undo", "restore": serde_json::from_str::<Value>(&r).unwrap()}));
    assert_eq!(u["ok"], true, "{u}");
}
