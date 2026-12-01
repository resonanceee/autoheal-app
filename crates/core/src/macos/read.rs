//! Machine-readable reads shared by the categories, as JSON: property lists (`ioreg -a`, `defaults export`,
//! `corebrightnessdiag`) through CFPropertyListCreateWithData, and `system_profiler -json`. Never localized text.
//! Per-user state is read as the person at the screen (session.rs): as root through launchctl asuser + sudo -u.

use super::{run, sc, session};
use objc2_core_foundation::{CFData, CFPropertyListCreateWithData};
use serde_json::Value;

/// A property list (XML, binary or old-style OpenStep text) as JSON; dates and data become null. Null if unparsable.
pub fn plist(bytes: &[u8]) -> Value {
    let data = CFData::from_bytes(bytes);
    let p = unsafe { CFPropertyListCreateWithData(None, Some(&data), 0, std::ptr::null_mut(), std::ptr::null_mut()) };
    p.map_or(Value::Null, |p| sc::to_json(&p))
}

/// Registry entries of an IOKit class (`ioreg -r -a -d 1 -c <class>`), each with its properties.
pub fn ioreg_class(class: &str) -> Vec<Value> {
    ioreg(&["-c", class])
}

/// Registry entries that have a property (`ioreg -r -a -d 1 -k <key>`).
pub fn ioreg_key(key: &str) -> Vec<Value> {
    ioreg(&["-k", key])
}

fn ioreg(sel: &[&str]) -> Vec<Value> {
    let args = [&["-r", "-a", "-d", "1"][..], sel].concat();
    match plist(run("ioreg", &args).unwrap_or_default().as_bytes()) {
        Value::Array(a) => a,
        _ => vec![],
    }
}

/// One `system_profiler -json` data type's items (e.g. SPBluetoothDataType); empty when it fails or times out.
pub fn profiler(data_type: &str) -> Vec<Value> {
    let out = run("system_profiler", &["-json", "-timeout", "5", data_type]).unwrap_or_default();
    match serde_json::from_str::<Value>(&out).unwrap_or_default().get(data_type) {
        Some(Value::Array(a)) => a.clone(),
        _ => vec![],
    }
}

/// A preferences domain of the person at the screen (`defaults export <domain> -`, through cfprefsd so it is current).
/// None: nobody is signed in at the screen or the read failed; an empty object: the domain has no settings.
pub fn user_prefs(domain: &str) -> Option<Value> {
    let out = session::run(&["/usr/bin/defaults", "export", domain, "-"]).ok()?;
    Some(plist(out.as_bytes())).filter(Value::is_object)
}

/// A number from a preference (booleans as 0/1; `defaults write -bool` and the settings apps store either).
pub fn num(v: &Value) -> Option<f64> {
    v.as_f64().or_else(|| v.as_bool().map(|b| b as u8 as f64)).or_else(|| v.as_str()?.trim().parse().ok())
}

/// A preference that is on: true, or a non-zero number.
pub fn on(v: &Value) -> bool {
    num(v).is_some_and(|n| n != 0.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn plists_of_every_format() {
        let xml = br#"<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><dict><key>a</key><integer>3</integer><key>b</key><true/><key>c</key><array><string>x</string></array><key>d</key><real>0.5</real></dict></plist>"#;
        assert_eq!(plist(xml), json!({"a": 3, "b": true, "c": ["x"], "d": 0.5}));
        // corebrightnessdiag nightshift and `defaults read` print old-style (OpenStep) text.
        assert_eq!(plist(b"{\n    BlueReductionEnabled = 1;\n    Schedule = { DayStartHour = 7; };\n}"), json!({"BlueReductionEnabled": "1", "Schedule": {"DayStartHour": "7"}}));
        assert_eq!(plist(b"not a plist {"), Value::Null);
    }

    #[test]
    fn numbers_and_switches() {
        assert_eq!(num(&json!(true)), Some(1.0));
        assert_eq!(num(&json!("0.6875")), Some(0.6875));
        assert!(on(&json!(1)) && on(&json!("1")) && !on(&json!(false)) && !on(&Value::Null));
    }

    #[test]
    fn reads_this_mac() {
        // Smoke test: ioreg always has the platform expert; the parse must give objects.
        assert!(ioreg_class("IOPlatformExpertDevice").iter().all(Value::is_object));
    }
}
