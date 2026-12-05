//! Per-user preferences the service acts on (pipe method `prefs`): one small JSON file per user (Windows SID, Linux
//! uid) in `<data_dir>/prefs`, which only the service can write.

use serde_json::{Value, json};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq)]
pub struct Prefs {
    /// Automatic brightening: background checks look for a very dark screen (`display.too_dark`) and brighten it for
    /// this user while they are at the screen; off by default, since 0% brightness is often a choice.
    pub auto_brightness: bool,
    /// Possible problems this user dismissed for good (pipe `dismiss`), oldest first: (category, root_cause, the flag's
    /// title for Settings). Only `dismiss` / `undismiss` change it, never `set`.
    pub dismissed: Vec<(String, String, String)>,
    /// Beta: this user's Ask Autoheal conversations are shared to find bugs (`telemetry`). On by default during the
    /// beta (the tour says so); turning it off stops sending and deletes what this device shared.
    pub share_chats: bool,
    /// Bluetooth switched off is flagged for this user (`quick::BLUETOOTH_OFF`); off by default, since many keep it off
    /// on purpose (asked once in the tour). Their own checks and Ask Autoheal still find it either way.
    pub warn_bluetooth: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs { auto_brightness: false, dismissed: vec![], share_chats: true, warn_bluetooth: false }
    }
}

/// The fields `set` may change, all booleans.
const SETTABLE: &[&str] = &["auto_brightness", "share_chats", "warn_bluetooth"];

/// More would mean the list is being misused: every possible problem fits many times over.
pub const MAX_DISMISSED: usize = 64;

/// A flag key as the service makes them: a category this OS has, a short rule id (`slow.power_saver`).
pub fn valid_key(category: &str, root_cause: &str) -> bool {
    autoheal_core::quick::categories().contains(&category)
        && (1..=64).contains(&root_cause.len())
        && root_cause.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '.')
}

impl Prefs {
    pub fn to_json(&self) -> Value {
        let dismissed: Vec<Value> = self.dismissed.iter().map(|(c, r, t)| json!({"category": c, "root_cause": r, "title": t})).collect();
        json!({"auto_brightness": self.auto_brightness, "dismissed": dismissed, "share_chats": self.share_chats, "warn_bluetooth": self.warn_bluetooth})
    }

    /// Missing or mistyped fields keep their defaults; dismissed entries that aren't valid keys are dropped.
    fn from_json(v: &Value) -> Prefs {
        let s = |d: &Value, k: &str| d[k].as_str().unwrap_or_default().to_string();
        let dismissed = v["dismissed"].as_array().into_iter().flatten().map(|d| (s(d, "category"), s(d, "root_cause"), s(d, "title")));
        Prefs {
            auto_brightness: v["auto_brightness"].as_bool().unwrap_or_default(),
            dismissed: dismissed.filter(|(c, r, _)| valid_key(c, r)).take(MAX_DISMISSED).collect(),
            share_chats: v["share_chats"].as_bool().unwrap_or(true),
            warn_bluetooth: v["warn_bluetooth"].as_bool().unwrap_or_default(),
        }
    }

    /// The opt-in root causes (`quick::OPT_IN`) this user turned on.
    pub fn opted_in(&self) -> Vec<&'static str> {
        autoheal_core::quick::opted_in(self.auto_brightness, self.warn_bluetooth)
    }

    pub fn is_dismissed(&self, category: &str, root_cause: &str) -> bool {
        self.dismissed.iter().any(|(c, r, _)| c == category && r == root_cause)
    }
}

pub fn dir() -> PathBuf {
    autoheal_core::data_dir().join("prefs")
}

/// A SID (`S-1-5-21-…`), a uid, or `local` (the CLI): never a path.
fn file(dir: &Path, owner: &str) -> Option<PathBuf> {
    let ok = !owner.is_empty() && owner.len() <= 184 && owner.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    ok.then(|| dir.join(format!("{owner}.json")))
}

/// Missing or unreadable: the defaults.
pub fn load(dir: &Path, owner: &str) -> Prefs {
    file(dir, owner)
        .and_then(|f| std::fs::read(f).ok())
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .map_or_else(Prefs::default, |v| Prefs::from_json(&v))
}

fn save(dir: &Path, owner: &str, p: &Prefs) -> Result<(), String> {
    let path = file(dir, owner).ok_or("Autoheal could not tell which user is asking.")?;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    // Write then rename: a crash never leaves a half-written file.
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, p.to_json().to_string()).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &path).map_err(|e| e.to_string())
}

/// `set`: the fields to change (`{"auto_brightness": true}`); unknown or mistyped fields are refused. Returns the prefs
/// now in force.
pub fn update(dir: &Path, owner: &str, set: &Value) -> Result<Prefs, String> {
    let mut v = load(dir, owner).to_json();
    for (k, val) in set.as_object().ok_or("set must be an object")? {
        if !SETTABLE.contains(&k.as_str()) || std::mem::discriminant(&v[k]) != std::mem::discriminant(val) {
            return Err(format!("Unknown or invalid preference: {k}"));
        }
        v[k] = val.clone();
    }
    let p = Prefs::from_json(&v);
    save(dir, owner, &p)?;
    Ok(p)
}

/// Hides (category, root_cause) from this user's background flags until they show it again; `title` is what Settings
/// lists. Fine to repeat. The caller checks that it is a possible problem flagged right now.
pub fn dismiss(dir: &Path, owner: &str, category: &str, root_cause: &str, title: &str) -> Result<Prefs, String> {
    let mut p = load(dir, owner);
    if !valid_key(category, root_cause) {
        return Err("Not a problem Autoheal knows.".into());
    }
    if !p.is_dismissed(category, root_cause) {
        if p.dismissed.len() >= MAX_DISMISSED {
            return Err("Too many problems are hidden. Show some again in Settings first.".into());
        }
        p.dismissed.push((category.into(), root_cause.into(), title.chars().take(200).collect()));
    }
    save(dir, owner, &p)?;
    Ok(p)
}

/// Shows it again; fine to repeat.
pub fn undismiss(dir: &Path, owner: &str, category: &str, root_cause: &str) -> Result<Prefs, String> {
    let mut p = load(dir, owner);
    p.dismissed.retain(|(c, r, _)| (c.as_str(), r.as_str()) != (category, root_cause));
    save(dir, owner, &p)?;
    Ok(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("autoheal-prefs-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn per_user_default_off_and_validated() {
        let d = temp("brightness");
        assert!(!load(&d, "S-1-5-21-1").auto_brightness, "off by default");
        assert!(update(&d, "S-1-5-21-1", &json!({"auto_brightness": true})).unwrap().auto_brightness);
        assert!(load(&d, "S-1-5-21-1").auto_brightness);
        assert!(!load(&d, "1000").auto_brightness, "another user keeps the default");
        assert!(update(&d, "S-1-5-21-1", &json!({"auto_brightness": "yes"})).is_err(), "wrong type");
        assert!(update(&d, "S-1-5-21-1", &json!({"admin": true})).is_err(), "unknown field");
        assert!(update(&d, "..\\x", &json!({})).is_err() && update(&d, "", &json!({})).is_err(), "never a path");
        assert!(update(&d, "S-1-5-21-1", &json!({})).unwrap().auto_brightness, "an empty set changes nothing");
        assert!(!update(&d, "S-1-5-21-1", &json!({"auto_brightness": false})).unwrap().auto_brightness);
        assert_eq!(load(&d, "S-1-5-21-1").to_json(), json!({"auto_brightness": false, "dismissed": [], "share_chats": true, "warn_bluetooth": false}));
        assert!(!load(&d, "1000").warn_bluetooth, "Bluetooth off isn't flagged by default, also for an existing prefs file");
        assert!(update(&d, "1000", &json!({"warn_bluetooth": true})).unwrap().opted_in().contains(&"bluetooth.off"));
        assert!(!load(&d, "1000").opted_in().contains(&"display.too_dark"), "one opt-in, not the other");
        assert!(!update(&d, "S-1-5-21-1", &json!({"share_chats": false})).unwrap().share_chats);
        assert!(!load(&d, "S-1-5-21-1").share_chats && load(&d, "1000").share_chats, "on by default, off only for who turned it off");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn dismissed_per_user_persisted_and_validated() {
        let d = temp("dismissed");
        let (a, b) = ("S-1-5-21-1", "1000");
        let p = dismiss(&d, a, "slow", "slow.power_saver", "Power saver is on").unwrap();
        assert!(p.is_dismissed("slow", "slow.power_saver"));
        assert_eq!(dismiss(&d, a, "slow", "slow.power_saver", "Power saver is on").unwrap().dismissed.len(), 1, "idempotent");
        assert!(load(&d, a).is_dismissed("slow", "slow.power_saver"), "kept on disk");
        assert!(!load(&d, b).is_dismissed("slow", "slow.power_saver"), "another user's list is their own");
        assert_eq!(load(&d, a).to_json()["dismissed"], json!([{"category": "slow", "root_cause": "slow.power_saver", "title": "Power saver is on"}]));

        // Only dismiss/undismiss change the list.
        assert!(update(&d, a, &json!({"dismissed": []})).is_err());
        // Strict keys: a known category, a short rule id; never a path for the owner.
        for (c, r) in [("scanner", "x.y"), ("slow", ""), ("slow", "Slow.X"), ("slow", "a/b"), ("slow", &"a".repeat(65))] {
            assert!(dismiss(&d, a, c, r, "t").is_err(), "{c} {r}");
        }
        assert!(dismiss(&d, "../x", "slow", "slow.x", "t").is_err());
        // A capped list.
        for i in 1..MAX_DISMISSED {
            dismiss(&d, a, "slow", &format!("slow.n{i}"), "t").unwrap();
        }
        assert!(dismiss(&d, a, "slow", "slow.one_more", "t").is_err(), "full");
        // A hand-edited file with junk keeps only valid entries.
        std::fs::write(d.join(format!("{b}.json")), r#"{"dismissed":[{"category":"slow","root_cause":"slow.ok"},{"category":"x","root_cause":"../"},7]}"#).unwrap();
        assert_eq!(load(&d, b).dismissed, vec![("slow".into(), "slow.ok".into(), String::new())]);

        let p = undismiss(&d, a, "slow", "slow.power_saver").unwrap();
        assert!(!p.is_dismissed("slow", "slow.power_saver") && !load(&d, a).is_dismissed("slow", "slow.power_saver"));
        assert!(undismiss(&d, a, "slow", "slow.power_saver").is_ok(), "fine to repeat");
        std::fs::remove_dir_all(&d).unwrap();
    }
}
