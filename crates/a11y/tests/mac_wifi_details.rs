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
