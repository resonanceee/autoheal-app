//! Problems noticed in the background and not fixed yet: the GUI shows each one as a flagged row. Keyed by
//! (category, root_cause); several at once. In memory only (a service restart forgets them; the next checks notice
//! again). Exposed as `flagged` (an array) in the `status` reply and pushed to subscribers as `flagged` / `cleared`.
//! Sources: the internet watcher, and quick-check rounds (`Rounds`) while a GUI is subscribed.

use crate::prefs::Prefs;
use autoheal_core::quick::Flag;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// The flag set. `run_id`: the report of a repair that didn't fix it (the watcher's), if any. `hidden`: (user,
/// category, root_cause) a user hid for now (pipe `dismiss` on a true problem): until that flag clears.
#[derive(Default)]
pub struct Flags {
    list: Vec<(Flag, Option<String>)>,
    hidden: Vec<(String, String, String)>,
}

fn entry(f: &Flag, run_id: Option<&str>) -> Value {
    let mut v = json!(f);
    if let Some(id) = run_id {
        v["run_id"] = json!(id);
    }
    v
}

impl Flags {
    /// Adds a problem, or replaces the one with the same key (keeping its place); returns the `flagged` event.
    pub fn set(&mut self, f: Flag, run_id: Option<String>) -> Value {
        let mut ev = entry(&f, run_id.as_deref());
        ev["event"] = json!("flagged");
        match self.list.iter_mut().find(|(o, _)| o.category == f.category && o.root_cause == f.root_cause) {
            Some(slot) => *slot = (f, run_id),
            None => self.list.push((f, run_id)),
        }
        ev
    }

    /// Clears one problem (`root_cause`) or all of `category` (None); the `cleared` event only when something went.
    pub fn clear(&mut self, category: &str, root_cause: Option<&str>) -> Option<Value> {
        let before = self.list.len();
        self.list.retain(|(f, _)| f.category != category || root_cause.is_some_and(|r| r != f.root_cause));
        if self.list.len() == before {
            return None;
        }
        // Hidden for now ends with the problem: when it comes back, it shows again.
        let list = &self.list;
        self.hidden.retain(|(_, c, r)| list.iter().any(|(f, _)| f.category == *c && f.root_cause == *r));
        let mut ev = json!({"event": "cleared", "category": category});
        if let Some(r) = root_cause {
            ev["root_cause"] = json!(r);
        }
        Some(ev)
    }

    pub fn has(&self, root_cause: &str) -> bool {
        self.list.iter().any(|(f, _)| f.root_cause == root_cause)
    }

    pub fn get(&self, category: &str, root_cause: &str) -> Option<&Flag> {
        self.list.iter().map(|(f, _)| f).find(|f| f.category == category && f.root_cause == root_cause)
    }

    /// For `status`: every flag, oldest first.
    pub fn list(&self) -> Value {
        Value::Array(self.list.iter().map(|(f, id)| entry(f, id.as_deref())).collect())
    }

    /// `user` hides this flag until it clears; false when it isn't flagged (nothing to hide).
    pub fn hide(&mut self, user: &str, category: &str, root_cause: &str) -> bool {
        let key = (user.to_string(), category.to_string(), root_cause.to_string());
        let up = self.get(category, root_cause).is_some();
        if up && !self.hidden.contains(&key) {
            self.hidden.push(key);
        }
        up
    }

    pub fn unhide(&mut self, user: &str, category: &str, root_cause: &str) {
        self.hidden.retain(|(u, c, r)| (u.as_str(), c.as_str(), r.as_str()) != (user, category, root_cause));
    }

    /// `user` doesn't see this flag (a `status` entry or a `flagged` event): kept on purpose or dismissed for good (`p`,
    /// their prefs), hidden for now, an opt-in one (`quick::OPT_IN`) they didn't turn on (another user at this computer
    /// did), the organisation's, or a possibly deliberate state that doesn't depart from their baseline
    /// (`Prefs::deviates`). The watcher's `internet.down` is never judged by the baseline: no internet is a fault.
    pub fn hidden_from(&self, user: &str, p: &Prefs, f: &Value) -> bool {
        let (c, r) = (f["category"].as_str().unwrap_or(""), f["root_cause"].as_str().unwrap_or(""));
        let opt_in = autoheal_core::quick::OPT_IN.contains(&r);
        let judged = !opt_in && r != autoheal_core::quick::internet_down().root_cause;
        p.is_dismissed(c, r)
            || (opt_in && !p.opted_in().contains(&r))
            || self.hidden.iter().any(|(u, hc, hr)| (u.as_str(), hc.as_str(), hr.as_str()) == (user, c, r))
            || (judged && !p.deviates(c, r, f["maybe_deliberate"] == true, f["policy"] == true))
    }

    /// Every flag now, for building a baseline (`prefs::ensure_baseline`).
    pub fn current(&self) -> Vec<Flag> {
        self.list.iter().map(|(f, _)| f.clone()).collect()
    }

    /// For `status`: the flags `user` sees, oldest first.
    pub fn list_for(&self, user: &str, p: &Prefs) -> Value {
        Value::Array(self.list.iter().map(|(f, id)| entry(f, id.as_deref())).filter(|f| !self.hidden_from(user, p, f)).collect())
    }

    /// A quick check of `category` found exactly `found`: problems it no longer sees are cleared, new or changed
    /// ones flagged. A flag carrying a repair's report (run_id) is newer news than the quick check and stays. An
    /// `in_use` flag isn't the quick check's to clear: its own source clears it.
    pub fn reconcile(&mut self, category: &str, found: Vec<Flag>) -> Vec<Value> {
        let gone: Vec<String> = self.list.iter().filter(|(f, _)| f.category == category && !f.in_use && !found.iter().any(|n| n.root_cause == f.root_cause)).map(|(f, _)| f.root_cause.clone()).collect();
        let mut events: Vec<Value> = gone.iter().filter_map(|r| self.clear(category, Some(r))).collect();
        for f in found.into_iter().filter(|f| f.category == category) {
            let known = self.list.iter().any(|(o, id)| o.category == f.category && o.root_cause == f.root_cause && (id.is_some() || *o == f));
            if !known {
                events.push(self.set(f, None));
            }
        }
        events
    }
}

static FLAGS: Mutex<Flags> = Mutex::new(Flags { list: Vec::new(), hidden: Vec::new() });

pub fn flags() -> std::sync::MutexGuard<'static, Flags> {
    FLAGS.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn set(f: Flag, run_id: Option<&str>) -> Value {
    flags().set(f, run_id.map(String::from))
}

/// Flags `f` unless its problem is already flagged (one flag per episode); the `flagged` event when it was new.
#[cfg_attr(not(windows), allow(dead_code))] // use detection is Windows-only so far
pub fn set_new(f: Flag) -> Option<Value> {
    let mut g = flags();
    (!g.has(&f.root_cause)).then(|| g.set(f, None))
}

pub fn clear(category: &str, root_cause: Option<&str>) -> Option<Value> {
    flags().clear(category, root_cause)
}

pub fn reconcile(category: &str, found: Vec<Flag>) -> Vec<Value> {
    flags().reconcile(category, found)
}

/// A run that ended fixed or healthy clears every flag of its category.
pub fn on_result(r: &Value) -> Option<Value> {
    let ok = r["status"] == "fixed" || r["status"] == "healthy";
    r["category"].as_str().filter(|_| ok).and_then(|c| clear(c, None))
}

/// Quick-check rounds run every this long while a GUI is subscribed.
pub const ROUND_EVERY: Duration = Duration::from_secs(300);
/// One category's quick check gets this long; then the round moves on without it.
pub const CHECK_TIMEOUT: Duration = Duration::from_secs(3);

/// Start a round now? Only while a GUI listens: at once when one just subscribed (`kicked`) or none ran yet,
/// otherwise every ROUND_EVERY.
pub fn round_due(subscribed: bool, kicked: bool, since_last: Option<Duration>) -> bool {
    subscribed && (kicked || since_last.is_none_or(|d| d >= ROUND_EVERY))
}

/// Quick-check rounds: categories one after another, each with a timeout. A category that timed out sits out the
/// next round, and every round while its stuck check is still running (a thread can't be killed, only left).
#[derive(Default)]
pub struct Rounds {
    skip: HashSet<String>,
    stuck: HashMap<String, JoinHandle<()>>,
}

impl Rounds {
    /// `check` returns None when it didn't look (e.g. a repair is running): that category keeps its flags.
    /// Returns what each category that answered in time found, for `reconcile`.
    pub fn run(&mut self, categories: &[&str], timeout: Duration, check: fn(&str) -> Option<Vec<Flag>>) -> Vec<(String, Vec<Flag>)> {
        let mut out = Vec::new();
        for c in categories.iter().map(|c| c.to_string()) {
            if self.skip.remove(&c) || self.stuck.get(&c).is_some_and(|h| !h.is_finished()) {
                continue;
            }
            self.stuck.remove(&c);
            let (tx, rx) = channel();
            let name = c.clone();
            let h = std::thread::spawn(move || {
                let _ = tx.send(check(&name));
            });
            match rx.recv_timeout(timeout) {
                Ok(Some(found)) => out.push((c, found)),
                Ok(None) | Err(RecvTimeoutError::Disconnected) => {} // didn't look, or the check panicked
                Err(RecvTimeoutError::Timeout) => {
                    self.skip.insert(c.clone());
                    self.stuck.insert(c, h);
                }
            }
        }
        out
    }
}

/// Automatic brightening in one dark episode: a try, then none again until a read sees the screen bright. A try that
/// left it dark (already at the floor the screen allows, or one it can't change) would otherwise repeat every read.
#[derive(Default)]
pub struct Dark {
    tried: bool,
}

impl Dark {
    /// A round found the screen very dark (`dark`) or not: brighten it now?
    pub fn due(&mut self, dark: bool) -> bool {
        self.tried &= dark;
        dark && !self.tried
    }

    /// After a try: one that brightened it ends the episode (dimmed again later, it is brightened again).
    pub fn tried(&mut self, fixed: bool) {
        self.tried = !fixed;
    }
}

/// Automatic brightening's own pace (`service::auto_brightness`): a read every `every`, and a try only for a screen
/// dimmed below `quick::AUTO_BELOW`, once per dark episode (`Dark`). A screen dim but visible is left alone.
pub struct Brighten {
    every: Duration,
    last: Option<Instant>,
    dark: Dark,
}

impl Brighten {
    pub fn new(every: Duration) -> Self {
        Brighten { every, last: None, dark: Dark::default() }
    }

    /// Read the brightness now (`now`: the clock, a test's own)?
    pub fn due(&mut self, now: Instant) -> bool {
        let due = self.last.is_none_or(|t| now.saturating_duration_since(t) >= self.every);
        if due {
            self.last = Some(now);
        }
        due
    }

    /// A read gave `level` (0..1; None: nothing to read): brighten it now?
    pub fn level(&mut self, level: Option<f64>) -> bool {
        self.dark.due(level.is_some_and(|l| l < autoheal_core::quick::AUTO_BELOW))
    }

    pub fn tried(&mut self, fixed: bool) {
        self.dark.tried(fixed);
    }
}

/// No watcher repair this long after the computer wakes from sleep: Wi-Fi and the network take a moment to come back.
pub const WAKE_GRACE: Duration = Duration::from_secs(120);

/// Wake grace for the watcher. A nap that took much longer on the wall clock than asked means the computer slept:
/// `Instant` stops during sleep on macOS (mach_absolute_time) and Linux (CLOCK_MONOTONIC) and isn't specified on Windows,
/// while the wall clock (`SystemTime`) always keeps going. A clock set forward looks the same (a harmless grace); one set
/// back is ignored.
#[derive(Default)]
pub struct Wake(Option<std::time::SystemTime>);

impl Wake {
    /// `before`/`after`: the wall clock around one watcher nap of `nap`. True while repairs must wait.
    pub fn after_nap(&mut self, before: std::time::SystemTime, after: std::time::SystemTime, nap: Duration) -> bool {
        if after.duration_since(before).is_ok_and(|took| took > nap + Duration::from_secs(15)) {
            self.0 = Some(after + WAKE_GRACE);
        }
        self.0.is_some_and(|until| after < until)
    }
}

/// The watcher's pause after a repair that didn't bring the internet back, so a dead router doesn't mean endless
/// repairs. Only repairs wait: its checks go on, and the flag clears as soon as the internet works.
#[derive(Default)]
pub struct Rest(Option<Instant>);

impl Rest {
    pub const FOR: Duration = Duration::from_secs(600);

    pub fn start(&mut self, now: Instant) {
        self.0 = Some(now + Self::FOR);
    }

    /// No repair now.
    pub fn resting(&self, now: Instant) -> bool {
        self.0.is_some_and(|until| now < until)
    }

    /// Online again: the next offline episode repairs at once.
    pub fn end(&mut self) {
        self.0 = None;
    }
}

/// The watcher's runs in one offline episode. A run that ends like the one before it (same root cause and status) and
/// left nothing changed is not kept in history: the flag keeps pointing at the earlier run. A new cause, or the
/// internet coming back (`end`), saves again.
#[derive(Default)]
pub struct Episode(Option<(Option<String>, autoheal_core::Status, String)>);

impl Episode {
    /// Some(earlier run id) when `r` repeats the last run: its report is not kept and the flag uses that id.
    pub fn repeat(&mut self, r: &autoheal_core::Report) -> Option<String> {
        let changed = r.actions.iter().any(|a| a.status == autoheal_core::ActionStatus::Applied); // its undo stays reachable
        match &self.0 {
            Some((cause, status, id)) if !changed && *cause == r.root_cause && *status == r.status => Some(id.clone()),
            _ => {
                self.0 = Some((r.root_cause.clone(), r.status, r.run_id.clone()));
                None
            }
        }
    }

    pub fn end(&mut self) {
        self.0 = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_nap_means_the_computer_slept() {
        use std::time::UNIX_EPOCH;
        let t = |s: u64| UNIX_EPOCH + Duration::from_secs(1_800_000_000 + s);
        let nap = Duration::from_secs(30);
        let mut w = Wake::default();
        assert!(!w.after_nap(t(0), t(31), nap), "a normal nap");
        assert!(w.after_nap(t(31), t(3600), nap), "an hour asleep");
        assert!(w.after_nap(t(3600), t(3631), nap) && w.after_nap(t(3690), t(3719), nap), "still within 2 minutes of waking");
        assert!(!w.after_nap(t(3720), t(3751), nap), "grace over");
        assert!(!w.after_nap(t(5000), t(4000), nap), "a clock set back is ignored");
    }

    #[test]
    fn a_dark_screen_is_brightened_once_per_episode() {
        let mut d = Dark::default();
        assert!(!d.due(false), "bright: nothing to do");
        assert!(d.due(true), "dark: try");
        d.tried(false);
        assert!(!d.due(true) && !d.due(true), "no effect: not again while it stays dark");
        assert!(!d.due(false) && d.due(true), "bright, then dark again: a new episode");
        d.tried(true);
        assert!(d.due(true), "it worked, and the user dimmed it again: brightened again");
    }

    /// The service's loop on a fake clock: it wakes every second, the screen goes to 0% at 7 s.
    #[test]
    fn a_screen_dimmed_to_nothing_is_brightened_within_30_s_and_only_then() {
        let start = Instant::now();
        let mut b = Brighten::new(Duration::from_secs(10));
        let (mut reads, mut tries) = (0, vec![]);
        let screen = |s: u64| if s < 7 { 0.40 } else { 0.0 };
        for s in 0..120 {
            if !b.due(start + Duration::from_secs(s)) {
                continue;
            }
            reads += 1;
            if b.level(Some(screen(s))) {
                tries.push(s);
                b.tried(false); // the screen can't go up: never tried again while it stays dark
            }
        }
        assert_eq!(reads, 12, "one read per 10 s");
        assert_eq!(tries, [10], "brightened within 30 s of dimming, and not retried in a loop");

        // Brightening worked; the user dims it to 0 again later: brightened again.
        let mut b = Brighten::new(Duration::from_secs(10));
        assert!(b.level(Some(0.0)));
        b.tried(true);
        assert!(b.level(Some(0.01)), "below 2% is still effectively off");
        // Dim but visible, or nothing to read: never touched.
        let mut b = Brighten::new(Duration::from_secs(10));
        assert!(!b.level(Some(0.02)) && !b.level(Some(0.05)) && !b.level(None));
    }

    #[test]
    fn repeated_watcher_runs_are_kept_once_per_cause() {
        use autoheal_core::{Action, ActionStatus, Status};
        let run = |id: &str, cause: &str, status: Status, applied: bool| {
            let mut r = autoheal_core::failed_report("internet", "x");
            (r.run_id, r.root_cause, r.status) = (id.into(), Some(cause.into()), status);
            if applied {
                r.actions.push(Action { fix: "f".into(), status: ActionStatus::Applied, journal_id: None, summary: String::new() });
            }
            r
        };
        let mut e = Episode::default();
        assert_eq!(e.repeat(&run("1", "dns.unreachable", Status::Failed, false)), None, "first run: saved");
        assert_eq!(e.repeat(&run("2", "dns.unreachable", Status::Failed, false)).as_deref(), Some("1"), "same again: dropped");
        assert_eq!(e.repeat(&run("3", "dns.unreachable", Status::Failed, true)), None, "it changed something: kept (undo)");
        assert_eq!(e.repeat(&run("4", "dns.unreachable", Status::NotYourFault, false)), None, "other outcome: kept");
        assert_eq!(e.repeat(&run("5", "ip.no_gateway", Status::NotYourFault, false)), None, "new cause: kept");
        e.end();
        assert_eq!(e.repeat(&run("6", "ip.no_gateway", Status::NotYourFault, false)), None, "back online in between: kept");
    }

    #[test]
    fn the_rest_after_a_failed_repair_ends_when_the_internet_works() {
        let (mut r, t) = (Rest::default(), Instant::now());
        assert!(!r.resting(t));
        r.start(t);
        assert!(r.resting(t + Duration::from_secs(30)) && !r.resting(t + Rest::FOR));
        r.end();
        assert!(!r.resting(t + Duration::from_secs(30)), "online in between: a new outage repairs at once");
    }

    fn camera(rc: &str, summary: &str) -> Flag {
        Flag::new("camera", rc, "Your camera is turned off", summary)
    }

    #[test]
    fn set_replace_and_clear() {
        let mut s = Flags::default();
        assert_eq!(s.list(), json!([]), "status shape when nothing is flagged");
        assert_eq!(s.clear("internet", None), None, "nothing to clear");

        let ev = s.set(autoheal_core::quick::internet_down(), None);
        assert_eq!(ev, json!({"event": "flagged", "category": "internet", "root_cause": "internet.down", "title": "The internet isn't working", "summary": "The internet stopped working."}));
        s.set(camera("camera.off", "The camera switch is off."), None);
        s.set(camera("camera.blocked", "Apps aren't allowed to use the camera."), None);
        assert_eq!(s.list().as_array().unwrap().len(), 3);

        // Same key: replaced in place, with the repair's report.
        s.set(Flag::new("internet", "internet.down", "The internet isn't working", "WiFi is off."), Some("r1".into()));
        assert_eq!(s.list()[0], json!({"category": "internet", "root_cause": "internet.down", "title": "The internet isn't working", "summary": "WiFi is off.", "run_id": "r1"}));
        assert_eq!(s.list().as_array().unwrap().len(), 3);

        // One root cause, then a whole category.
        assert_eq!(s.clear("camera", Some("camera.off")), Some(json!({"event": "cleared", "category": "camera", "root_cause": "camera.off"})));
        assert_eq!(s.clear("camera", Some("camera.off")), None);
        assert_eq!(s.clear("printer", None), None);
        assert_eq!(s.clear("internet", None), Some(json!({"event": "cleared", "category": "internet"})));
        assert_eq!(s.list(), json!([{"category": "camera", "root_cause": "camera.blocked", "title": "Your camera is turned off", "summary": "Apps aren't allowed to use the camera."}]));
    }

    #[test]
    fn reconcile_with_a_quick_check() {
        let mut s = Flags::default();
        let ev = s.reconcile("camera", vec![camera("camera.off", "Off.")]);
        assert_eq!(ev.len(), 1);
        assert_eq!(ev[0]["event"], "flagged");
        assert_eq!(s.reconcile("camera", vec![camera("camera.off", "Off.")]), Vec::<Value>::new(), "unchanged: no event");
        assert_eq!(s.reconcile("camera", vec![camera("camera.off", "Still off.")])[0]["summary"], "Still off.", "changed text is re-sent");

        // A different problem replaces the old one; other categories are untouched.
        s.set(autoheal_core::quick::internet_down(), Some("r1".into()));
        let ev = s.reconcile("camera", vec![camera("camera.blocked", "Blocked.")]);
        assert_eq!(ev, vec![json!({"event": "cleared", "category": "camera", "root_cause": "camera.off"}), json!({"event": "flagged", "category": "camera", "root_cause": "camera.blocked", "title": "Your camera is turned off", "summary": "Blocked."})]);

        // The watcher's flag (with its repair report) survives a quick check that sees the same problem.
        assert_eq!(s.reconcile("internet", vec![autoheal_core::quick::internet_down()]), Vec::<Value>::new());
        assert_eq!(s.list()[0]["run_id"], "r1");
        // Nothing found: cleared.
        assert_eq!(s.reconcile("internet", vec![]), vec![json!({"event": "cleared", "category": "internet", "root_cause": "internet.down"})]);
        assert_eq!(s.list().as_array().unwrap().len(), 1);
    }

    #[test]
    fn quick_checks_leave_use_flags_alone() {
        let mut s = Flags::default();
        let ev = s.set(autoheal_core::usedetect::internet_tried("Microsoft Edge"), None);
        assert_eq!(ev["in_use"], true, "the GUI can tell a use flag from a state flag");
        assert_eq!(s.reconcile("internet", vec![]), Vec::<Value>::new(), "online quick check: not its flag to clear");
        assert_eq!(s.reconcile("internet", vec![autoheal_core::quick::internet_down()]).len(), 1, "the state flag joins it");
        assert_eq!(s.list().as_array().unwrap().len(), 2);
        assert!(s.has(autoheal_core::usedetect::INTERNET_TRIED));
        // The episode ends: its source clears it (the watcher, when the internet works again).
        assert!(s.clear("internet", Some(autoheal_core::usedetect::INTERNET_TRIED)).is_some());
        assert!(!s.has(autoheal_core::usedetect::INTERNET_TRIED));
    }

    #[test]
    fn on_result_clears_the_category() {
        // The only test touching the process-wide set.
        set(camera("camera.off", "Off."), None);
        set(camera("camera.blocked", "Blocked."), None);
        assert_eq!(on_result(&json!({"category": "camera", "status": "failed"})), None);
        assert_eq!(on_result(&json!({"category": "printer", "status": "fixed"})), None);
        assert_eq!(flags().list().as_array().unwrap().len(), 2);
        assert_eq!(on_result(&json!({"category": "camera", "status": "healthy"})), Some(json!({"event": "cleared", "category": "camera"})));
        assert_eq!(flags().list(), json!([]));
    }

    #[test]
    fn hidden_per_user_for_now_or_for_good() {
        let mut s = Flags::default();
        let (a, b) = ("S-1-5-21-a", "S-1-5-21-b");
        let none = Prefs::default();
        assert!(!s.hide(a, "camera", "camera.off"), "nothing flagged: nothing to hide");
        s.set(camera("camera.off", "Off."), None);
        s.set(camera("camera.blocked", "Blocked."), None);
        assert!(s.hide(a, "camera", "camera.off") && s.hide(a, "camera", "camera.off"), "fine to repeat");
        let keys = |v: Value| v.as_array().unwrap().iter().map(|f| f["root_cause"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        assert_eq!(keys(s.list_for(a, &none)), ["camera.blocked"], "a hid it");
        assert_eq!(keys(s.list_for(b, &none)), ["camera.off", "camera.blocked"], "b didn't");
        let ev = s.set(camera("camera.off", "Still off."), None);
        assert!(s.hidden_from(a, &none, &ev) && !s.hidden_from(b, &none, &ev), "a changed text stays hidden for a");

        // Dismissed for good: from that user's prefs.
        let p = Prefs { dismissed: vec![("camera".into(), "camera.blocked".into(), String::new())], ..Default::default() };
        assert_eq!(keys(s.list_for(a, &p)), Vec::<String>::new());

        // Hidden for now ends when the problem clears: when it comes back, a sees it again.
        s.reconcile("camera", vec![camera("camera.blocked", "Blocked.")]);
        let ev = s.set(camera("camera.off", "Off again."), None);
        assert!(!s.hidden_from(a, &none, &ev));
        s.hide(a, "camera", "camera.off");
        s.unhide(a, "camera", "camera.off");
        assert!(!s.hidden_from(a, &none, &ev), "shown again");
    }

    #[test]
    fn opt_in_flags_only_for_who_turned_them_on() {
        let mut s = Flags::default();
        let bt = s.set(Flag { maybe_deliberate: true, ..Flag::new("bluetooth", "bluetooth.off", "Bluetooth is switched off", "Off.") }, None);
        let on = Prefs { warn_bluetooth: true, ..Default::default() };
        let dim = Prefs { auto_brightness: true, ..Default::default() };
        assert!(s.hidden_from("a", &Prefs::default(), &bt), "not opted in: not shown");
        assert!(s.hidden_from("a", &dim, &bt), "the brightness opt-in doesn't show Bluetooth");
        assert!(!s.hidden_from("b", &on, &bt), "opted in: shown");
        assert_eq!(s.list_for("a", &Prefs::default()), json!([]));
        let cam = s.set(camera("camera.off", "Off."), None);
        assert!(!s.hidden_from("a", &Prefs::default(), &cam), "other flags as before");
    }

    #[test]
    fn rounds_are_due_only_while_a_gui_listens() {
        let min = |m: u64| Some(Duration::from_secs(m * 60));
        assert!(!round_due(false, true, None), "nobody subscribed");
        assert!(!round_due(false, false, min(60)));
        assert!(round_due(true, false, None), "first round");
        assert!(round_due(true, true, min(0)), "a GUI just subscribed");
        assert!(!round_due(true, false, min(4)));
        assert!(round_due(true, false, min(5)));
    }

    fn fake(c: &str) -> Option<Vec<Flag>> {
        match c {
            "camera" => Some(vec![camera("camera.off", "Off.")]),
            "slow" => {
                std::thread::sleep(Duration::from_millis(400));
                Some(vec![Flag::new("slow", "slow.disk_full", "", "")])
            }
            "busy" => None,
            "boom" => panic!("check failed"),
            _ => Some(vec![]),
        }
    }

    #[test]
    fn rounds_time_out_and_skip_once() {
        let mut r = Rounds::default();
        let cats = ["camera", "slow", "busy", "boom", "printer"];
        let t = Duration::from_millis(100);
        let names = |v: Vec<(String, Vec<Flag>)>| v.into_iter().map(|(c, f)| format!("{c}:{}", f.len())).collect::<Vec<_>>();
        assert_eq!(names(r.run(&cats, t, fake)), ["camera:1", "printer:0"], "slow timed out; busy and boom didn't look");
        // Next round: slow sits out (its check also still runs).
        assert_eq!(names(r.run(&cats, t, fake)), ["camera:1", "printer:0"]);
        std::thread::sleep(Duration::from_millis(500));
        // Then it is tried again (and times out again with this fake).
        let start = std::time::Instant::now();
        r.run(&["slow"], t, fake);
        assert!(start.elapsed() >= t, "slow was checked this round");
        assert_eq!(names(r.run(&["slow"], t, fake)), Vec::<String>::new(), "and skipped the next");
    }
}
