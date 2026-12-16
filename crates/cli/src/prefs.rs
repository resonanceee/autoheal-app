//! Per-user preferences the service acts on (pipe method `prefs`): one small JSON file per user (Windows SID, Linux
//! uid) in `<data_dir>/prefs`, which only the service can write.

use autoheal_core::quick::{Choice, Decision, Flag};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq)]
pub struct Prefs {
    /// Automatic brightening: background checks look for a very dark screen (`display.too_dark`) and brighten it for
    /// this user while they are at the screen; off by default, since 0% brightness is often a choice.
    pub auto_brightness: bool,
    /// Possible problems dismissed for good before baselines (0.9.1 and older), oldest first: (category, root_cause,
    /// title). Folded into the baseline when it is built (`ensure_baseline`); empty once there is one.
    pub dismissed: Vec<(String, String, String)>,
    /// This user's baseline (issue #53, owner's decision 16 Dec): what they said about each possibly deliberate state
    /// (kept on purpose, fixed) and what their organisation set; background checks flag only departures from it
    /// (`quick::deviates`). None: none yet (before their first scan, or an update from a version without one). Only
    /// the first scan, `choose`, `dismiss` / `undismiss` and `ensure_baseline` change it, never `set`.
    pub baseline: Option<Vec<Choice>>,
    /// Beta: this user's Ask Autoheal conversations are shared to find bugs (`telemetry`). On by default during the
    /// beta (the tour says so); turning it off stops sending and deletes what this device shared.
    pub share_chats: bool,
    /// Bluetooth switched off is flagged for this user (`quick::BLUETOOTH_OFF`); off by default, since many keep it off
    /// on purpose (asked once in the tour). Their own checks and Ask Autoheal still find it either way.
    pub warn_bluetooth: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs { auto_brightness: false, dismissed: vec![], baseline: None, share_chats: true, warn_bluetooth: false }
    }
}

/// The fields `set` may change, all booleans.
const SETTABLE: &[&str] = &["auto_brightness", "share_chats", "warn_bluetooth"];

/// More would mean the list is being misused: every possibly deliberate rule of an OS fits many times over.
pub const MAX_CHOICES: usize = 128;

/// A flag key as the service makes them: a category this OS has, a short rule id (`slow.power_saver`).
pub fn valid_key(category: &str, root_cause: &str) -> bool {
    autoheal_core::quick::categories().contains(&category)
        && (1..=64).contains(&root_cause.len())
        && root_cause.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '.')
}

impl Prefs {
    /// `dismissed` (the GUI's older list): the kept entries of the baseline, or the old list before there is one.
    pub fn to_json(&self) -> Value {
        let dismissed: Vec<Value> = match &self.baseline {
            Some(b) => b.iter().filter(|c| c.decision == Decision::Keep).map(|c| json!({"category": c.category, "root_cause": c.root_cause, "title": c.title})).collect(),
            None => self.dismissed.iter().map(|(c, r, t)| json!({"category": c, "root_cause": r, "title": t})).collect(),
        };
        json!({"auto_brightness": self.auto_brightness, "dismissed": dismissed, "baseline": self.baseline, "share_chats": self.share_chats, "warn_bluetooth": self.warn_bluetooth})
    }

    /// Missing or mistyped fields keep their defaults; dismissed entries that aren't valid keys are dropped.
    fn from_json(v: &Value) -> Prefs {
        let s = |d: &Value, k: &str| d[k].as_str().unwrap_or_default().to_string();
        let baseline: Option<Vec<Choice>> = v["baseline"].as_array().map(|a| {
            a.iter().filter_map(|c| serde_json::from_value::<Choice>(c.clone()).ok()).filter(|c| valid_key(&c.category, &c.root_cause)).take(MAX_CHOICES).collect()
        });
        let dismissed = v["dismissed"].as_array().into_iter().flatten().filter(|_| baseline.is_none()).map(|d| (s(d, "category"), s(d, "root_cause"), s(d, "title")));
        Prefs {
            auto_brightness: v["auto_brightness"].as_bool().unwrap_or_default(),
            dismissed: dismissed.filter(|(c, r, _)| valid_key(c, r)).take(MAX_CHOICES).collect(),
            baseline,
            share_chats: v["share_chats"].as_bool().unwrap_or(true),
            warn_bluetooth: v["warn_bluetooth"].as_bool().unwrap_or_default(),
        }
    }

    /// The opt-in root causes (`quick::OPT_IN`) this user turned on.
    pub fn opted_in(&self) -> Vec<&'static str> {
        autoheal_core::quick::opted_in(self.auto_brightness, self.warn_bluetooth)
    }

    /// Kept on purpose or the organisation's (or dismissed, before the baseline): never flagged while it stays.
    pub fn is_dismissed(&self, category: &str, root_cause: &str) -> bool {
        match &self.baseline {
            Some(b) => b.iter().any(|c| c.category == category && c.root_cause == root_cause && c.decision != Decision::Fixed),
            None => self.dismissed.iter().any(|(c, r, _)| c == category && r == root_cause),
        }
    }

    /// Whether a background flag (category, root_cause, `maybe_deliberate`, `policy`) departs from this user's baseline
    /// (`quick::deviates`).
    pub fn deviates(&self, category: &str, root_cause: &str, maybe_deliberate: bool, policy: bool) -> bool {
        !self.is_dismissed(category, root_cause) && autoheal_core::quick::deviates(category, root_cause, maybe_deliberate, policy, self.baseline.as_deref())
    }
}

/// Now, Unix seconds (a baseline entry's `at`).
pub fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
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

/// A baseline for a user without one (`quick::baseline_from`: what `flags` shows now counts as kept, plus what they had
/// dismissed before), so an update never floods them with questions. A user with one keeps it. Returns the prefs.
pub fn ensure_baseline(dir: &Path, owner: &str, flags: &[Flag], at: u64) -> Result<Prefs, String> {
    let mut p = load(dir, owner);
    if p.baseline.is_none() {
        let old = p.dismissed.drain(..).map(|(c, r, title)| Choice { category: c, root_cause: r, title, state: String::new(), decision: Decision::Keep, at });
        let mut b = autoheal_core::quick::baseline_from(flags, old.collect(), at);
        b.truncate(MAX_CHOICES);
        p.baseline = Some(b);
        save(dir, owner, &p)?;
    }
    Ok(p)
}

/// The first scan's possibly deliberate and organisation states (`found`), recorded as kept (skipping the question
/// keeps them) or the organisation's; the baseline exists from now on, also when it found none. Other entries stay.
pub fn record_scan(dir: &Path, owner: &str, found: &[Flag], at: u64) -> Result<Prefs, String> {
    let mut p = load(dir, owner);
    let mut b = p.baseline.take().unwrap_or_default();
    for f in found.iter().filter(|f| (f.maybe_deliberate || f.policy) && !autoheal_core::quick::OPT_IN.contains(&f.root_cause.as_str())) {
        b.retain(|c| (c.category.as_str(), c.root_cause.as_str()) != (f.category.as_str(), f.root_cause.as_str()));
        b.push(Choice::of(f, Decision::Keep, at));
    }
    b.truncate(MAX_CHOICES);
    p.baseline = Some(b);
    p.dismissed.clear();
    save(dir, owner, &p)?;
    Ok(p)
}

/// What the user decided about (category, root_cause): `Some(Keep)` on purpose, `Some(Fixed)` fixed (flagged when it
/// comes back), None: reset (asked again: flagged at the next check while it is there). `flag`: the state as flagged
/// now, for an entry the baseline doesn't have yet. The organisation's entries are never changed. Fine to repeat.
/// The caller made sure there is a baseline (`ensure_baseline`).
pub fn choose(dir: &Path, owner: &str, category: &str, root_cause: &str, decision: Option<Decision>, flag: Option<&Flag>, at: u64) -> Result<Prefs, String> {
    if !valid_key(category, root_cause) {
        return Err("Not a problem Autoheal knows.".into());
    }
    let mut p = load(dir, owner);
    let b = p.baseline.get_or_insert_with(Vec::new);
    let same = |c: &Choice| c.category == category && c.root_cause == root_cause;
    if b.iter().any(|c| same(c) && c.decision == Decision::Policy) || flag.is_some_and(|f| f.policy) {
        return Err(ORGANISATION.into());
    }
    match (decision, b.iter_mut().find(|c| same(c))) {
        (None, _) => b.retain(|c| !same(c)),
        (Some(d), Some(c)) => (c.decision, c.at) = (d, at),
        (Some(d), None) => {
            let f = flag.ok_or("That problem isn't showing any more.")?;
            if b.len() >= MAX_CHOICES {
                return Err("Too many choices are saved. Reset some in Settings first.".into());
            }
            b.push(Choice::of(f, d, at));
        }
    }
    p.dismissed.clear();
    save(dir, owner, &p)?;
    Ok(p)
}

pub use autoheal_core::quick::ORGANISATION;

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
        assert_eq!(load(&d, "S-1-5-21-1").to_json(), json!({"auto_brightness": false, "dismissed": [], "baseline": null, "share_chats": true, "warn_bluetooth": false}));
        assert!(!load(&d, "1000").warn_bluetooth, "Bluetooth off isn't flagged by default, also for an existing prefs file");
        assert!(update(&d, "1000", &json!({"warn_bluetooth": true})).unwrap().opted_in().contains(&"bluetooth.off"));
        assert!(!load(&d, "1000").opted_in().contains(&"display.too_dark"), "one opt-in, not the other");
        assert!(!update(&d, "S-1-5-21-1", &json!({"share_chats": false})).unwrap().share_chats);
        assert!(!load(&d, "S-1-5-21-1").share_chats && load(&d, "1000").share_chats, "on by default, off only for who turned it off");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn baseline_per_user_persisted_and_validated() {
        let d = temp("baseline");
        let (a, b) = ("S-1-5-21-1", "1000");
        let saver = Flag { maybe_deliberate: true, ..Flag::new("slow", "slow.power_saver", "Power saver is on", "Power saver is on.") };
        let keep = |c: &str, r: &str| choose(&d, a, c, r, Some(Decision::Keep), Some(&Flag { maybe_deliberate: true, ..Flag::new(c, r, "t", "s") }), 5);
        let p = choose(&d, a, "slow", "slow.power_saver", Some(Decision::Keep), Some(&saver), 7).unwrap();
        assert!(p.is_dismissed("slow", "slow.power_saver"));
        assert_eq!(choose(&d, a, "slow", "slow.power_saver", Some(Decision::Keep), None, 8).unwrap().baseline.unwrap().len(), 1, "idempotent");
        assert!(load(&d, a).is_dismissed("slow", "slow.power_saver"), "kept on disk");
        assert!(!load(&d, b).is_dismissed("slow", "slow.power_saver") && load(&d, b).baseline.is_none(), "another user's baseline is their own");
        assert_eq!(load(&d, a).to_json()["dismissed"], json!([{"category": "slow", "root_cause": "slow.power_saver", "title": "Power saver is on"}]));
        assert_eq!(load(&d, a).to_json()["baseline"], json!([{"category": "slow", "root_cause": "slow.power_saver", "title": "Power saver is on", "state": "Power saver is on.", "decision": "keep", "at": 8}]));
        // Fixed: no longer kept (flagged when it comes back); reset: gone.
        assert!(!choose(&d, a, "slow", "slow.power_saver", Some(Decision::Fixed), None, 9).unwrap().is_dismissed("slow", "slow.power_saver"));
        assert!(choose(&d, a, "slow", "slow.gone", Some(Decision::Keep), None, 9).is_err(), "a new entry needs the flag");

        // Only the baseline calls change it.
        assert!(update(&d, a, &json!({"baseline": []})).is_err() && update(&d, a, &json!({"dismissed": []})).is_err());
        // Strict keys: a known category, a short rule id; never a path for the owner.
        for (c, r) in [("scanner", "x.y"), ("slow", ""), ("slow", "Slow.X"), ("slow", "a/b"), ("slow", &"a".repeat(65))] {
            assert!(keep(c, r).is_err(), "{c} {r}");
        }
        assert!(choose(&d, "..\\x", "slow", "slow.x", Some(Decision::Keep), Some(&saver), 1).is_err());
        // A capped list.
        for i in 1..MAX_CHOICES {
            keep("slow", &format!("slow.n{i}")).unwrap();
        }
        assert!(keep("slow", "slow.one_more").is_err(), "full");
        // A hand-edited file with junk keeps only valid entries; an old dismissed list stays until the baseline is built.
        std::fs::write(d.join(format!("{b}.json")), r#"{"baseline":[{"category":"slow","root_cause":"slow.ok","decision":"keep"},{"category":"x","root_cause":"q","decision":"keep"},{"category":"slow","root_cause":"slow.bad","decision":"maybe"},7]}"#).unwrap();
        assert_eq!(load(&d, b).baseline.unwrap().iter().map(|c| c.root_cause.as_str()).collect::<Vec<_>>(), ["slow.ok"]);
        std::fs::write(d.join(format!("{b}.json")), r#"{"dismissed":[{"category":"slow","root_cause":"slow.ok"},{"category":"x","root_cause":"q"},7]}"#).unwrap();
        assert_eq!(load(&d, b).dismissed, vec![("slow".into(), "slow.ok".into(), String::new())]);
        assert!(load(&d, b).is_dismissed("slow", "slow.ok"), "dismissed before the update: still hidden");

        let p = choose(&d, a, "slow", "slow.power_saver", None, None, 10).unwrap();
        assert!(!p.is_dismissed("slow", "slow.power_saver") && !load(&d, a).is_dismissed("slow", "slow.power_saver"));
        assert!(choose(&d, a, "slow", "slow.power_saver", None, None, 10).is_ok(), "fine to repeat");
        std::fs::remove_dir_all(&d).unwrap();
    }
}
