//! Live check on a Mac, read-only: opens System Settings > Wi-Fi (the driver's page link), presses "Details…" of the
//! network it is connected to, reads that sheet, presses Cancel (never OK) and quits System Settings. Nothing is
//! switched. Labels that are not Settings' own words (network names, addresses) are printed as `<redacted>`, digits
//! and hex as `#`. Ignored by default:
//! `cargo test -p autoheal-a11y --features platform --test mac_wifi_details -- --ignored --nocapture`
#![cfg(all(feature = "platform", target_os = "macos"))]

use autoheal_a11y::outline;
use serde_json::json;

/// Settings' own words on the Wi-Fi page and its Details sheet (en, it, de): shown as they are.
const WORDS: &str = r"(?i)^(wi-?fi|wlan|details…?|dettagli…?|low data mode|modalità dati ridotti|datensparmodus|ok|cancel|annulla|abbrechen|done|fine|fertig|automatically join.*|accedi automaticamente.*|automatisch verbinden.*|private wi-?fi address|indirizzo wi-?fi privato|private wlan-adresse|limit ip address tracking|limita.*tracciamento.*|ip-adressverfolgung.*|ip address|indirizzo ip|ip-adresse|router|forget this network…?|dimentica questa rete…?|dieses netzwerk ignorieren…?|tcp/ip|dns|wins|802\.1x|proxies|proxy|hardware|advanced…?|avanzate…?|weitere optionen…?|known networks|reti conosciute|bekannte netzwerke|personal hotspots?|hotspot personali?|other networks|altre reti|andere netzwerke|ask to join .*|chiedi di accedere .*|.*beitreten.*|connected|connessa|verbunden|off|fixed|fisso|rotating|a rotazione|static|statico|.*search.*|cerca|suchen|back|forward|indietro|avanti|zurück|vor|sidebar|barra laterale|seitenleiste|bluetooth|network|rete|netzwerk|general|generali|allgemein|wi-?fi 6e mode|modalità wi-?fi 6e|configure ipv\d|configura ipv\d|ipv\d .*|.*address.*|.*indirizzo.*|.*adresse.*|subnet mask|maschera sottorete|teilnetzmaske|renew dhcp lease|rinnova lease dhcp|dhcp-lease erneuern|using dhcp|uso dhcp|dhcp|.*hotspot.*|bekannte netzwerke|andere netzwerke|.*\bmodus\b.*|.*verbinden.*|.*beschränk.*|.*optionen.*|.*ignorieren.*|private wlan-adresse|wlan-adresse|ip-adressverfolgung.*|teilnetzmaske|.*konfigurieren.*|mit dhcp|.*erneuern.*|zurück|vorwärts|suchen|ok|abbrechen|fertig)$";

/// The outline with every label that is not one of `WORDS` redacted, and digits and hex pairs masked.
fn redact(text: &str) -> String {
    let words = regex::Regex::new(WORDS).unwrap();
    let quoted = regex::Regex::new(r#""([^"]*)""#).unwrap();
    let ellipsis = regex::Regex::new(r"\s*(…|\.\.\.)$").unwrap();
    let nums = regex::Regex::new(r"[0-9A-Fa-f]{2}(:[0-9A-Fa-f]{2}){5}|\d").unwrap();
    text.lines()
        .map(|l| {
            let l = quoted.replace_all(l, |c: &regex::Captures| if words.is_match(ellipsis.replace(c[1].trim(), "").as_ref()) { format!("\"{}\"", &c[1]) } else { "\"<redacted>\"".into() });
            nums.replace_all(&l, "#").into_owned()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn find(text: &str, label: &regex::Regex) -> Option<outline::Line> {
    text.lines().filter_map(outline::parse).find(|l| l.word == "button" && label.is_match(&l.label))
}

#[test]
#[ignore]
fn reads_wifi_details_and_cancels() {
    let mut d = autoheal_a11y::Driver::new(autoheal_a11y::platform(), "macos");
    if !d.p.trusted() {
        eprintln!("SKIPPED: this test runner lacks the Accessibility permission.");
        return;
    }
    let r = d.handle(&json!({"op": "open", "app": "system_settings", "page": "com.apple.wifi-settings-extension"}));
    println!("OPEN ok={} error={}", r["ok"], r["error"]);
    let page = r["outline"].as_str().unwrap_or("").to_string();
    println!("--- Wi-Fi page\n{}", redact(&page));
    let details = regex::Regex::new(r"(?i)^(details|dettagli|details anzeigen)\s*(…|\.\.\.)?$").unwrap();
    let Some(b) = find(&page, &details) else {
        println!("NO DETAILS BUTTON");
        quit();
        return;
    };
    let a = d.handle(&json!({"op": "act", "ref": b.r, "action": "invoke"}));
    println!("DETAILS ok={} change={} error={}", a["ok"], a["change"], a["error"]);
    let sheet = d.handle(&json!({"op": "read", "full": true}));
    let sheet = sheet["outline"].as_str().unwrap_or("").to_string();
    println!("--- Details sheet\n{}", redact(&sheet));
    let cancel = regex::Regex::new(r"(?i)^(cancel|annulla|abbrechen)$").unwrap();
    match find(&sheet, &cancel) {
        Some(c) => {
            let x = d.handle(&json!({"op": "act", "ref": c.r, "action": "invoke"}));
            println!("CANCEL ok={} error={}", x["ok"], x["error"]);
        }
        None => println!("NO CANCEL BUTTON: sheet left open, quitting System Settings"),
    }
    quit();
}

fn quit() {
    let _ = std::process::Command::new("/usr/bin/osascript").args(["-e", "quit app \"System Settings\""]).status();
}

/// The Low Data Mode switch's node in a tree: (its element path, checked).
fn ldm(n: &autoheal_a11y::Node) -> Option<(String, Option<bool>)> {
    let re = regex::Regex::new(r"(?i)^(low data mode|modalità dati ridotti|datensparmodus)$").unwrap();
    if n.role == autoheal_a11y::Role::Toggle && re.is_match(n.name.trim()) {
        return Some((n.key.clone(), n.checked));
    }
    n.children.iter().find_map(ldm)
}

/// Live, on the hotspot only: opens the connected network's Details, presses Low Data Mode through the raw platform
/// and samples its AX value every 100 ms for 6 s, then presses it back the same way and samples again; Cancel (never
/// OK), so nothing is saved. Measures how long the switch's AX value lags its press on this macOS.
/// `cargo test -p autoheal-a11y --features platform --test mac_wifi_details toggle_lag -- --ignored --nocapture`
#[test]
#[ignore]
fn toggle_lag() {
    use std::time::{Duration, Instant};
    // Only on an iPhone hotspot (its network is 172.20.10.0/28): never another network's setting.
    let route = std::process::Command::new("/sbin/route").args(["-n", "get", "default"]).output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
    if !route.contains("gateway: 172.20.10.1") {
        eprintln!("SKIPPED: not on an iPhone hotspot.");
        return;
    }
    let mut d = autoheal_a11y::Driver::new(autoheal_a11y::platform(), "macos");
    if !d.p.trusted() {
        eprintln!("SKIPPED: this test runner lacks the Accessibility permission.");
        return;
    }
    let r = d.handle(&json!({"op": "open", "app": "system_settings", "page": "com.apple.wifi-settings-extension"}));
    let page = r["outline"].as_str().unwrap_or("").to_string();
    let details = regex::Regex::new(r"(?i)^(details|dettagli|details anzeigen)\s*(…|\.\.\.)?$").unwrap();
    let Some(b) = find(&page, &details) else {
        println!("NO DETAILS BUTTON");
        return quit();
    };
    let a = d.handle(&json!({"op": "act", "ref": b.r, "action": "invoke"}));
    println!("DETAILS ok={} error={}", a["ok"], a["error"]);
    std::thread::sleep(Duration::from_millis(800));
    let app = autoheal_a11y::App::MacSystemSettings;
    for round in 0..2 {
        let tree = d.p.snapshot(app).expect("snapshot");
        let Some((at, before)) = ldm(&tree) else {
            println!("NO LOW DATA MODE SWITCH");
            break;
        };
        println!("ROUND {round} before={before:?}");
        let t0 = Instant::now();
        d.p.act(&at, autoheal_a11y::Act::Toggle, None).expect("press");
        let mut last = before;
        while t0.elapsed() < Duration::from_secs(6) {
            let now = d.p.snapshot(app).ok().as_ref().and_then(ldm).and_then(|(_, c)| c);
            if now != last {
                println!("  t={:>5} ms checked={now:?}", t0.elapsed().as_millis());
                last = now;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        println!("  after 6 s checked={last:?}");
        if last == before {
            println!("  NEVER FLIPPED: stopping");
            break;
        }
    }
    let sheet = d.handle(&json!({"op": "read", "full": true}));
    let cancel = regex::Regex::new(r"(?i)^(cancel|annulla|abbrechen)$").unwrap();
    match find(sheet["outline"].as_str().unwrap_or(""), &cancel) {
        Some(c) => println!("CANCEL ok={}", d.handle(&json!({"op": "act", "ref": c.r, "action": "invoke"}))["ok"]),
        None => println!("NO CANCEL BUTTON"),
    }
    quit();
}
