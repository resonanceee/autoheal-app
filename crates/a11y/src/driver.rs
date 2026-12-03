//! The GUI side of the agent's `ui` tool: one JSON request in, one JSON answer out, over a `Platform`.
//!
//! - `{"op":"open","app":"settings","page":"colors"}`: opens an allowed page, waits for its window, answers its
//!   outline.
//! - `{"op":"read"}` (`"full":true` for the whole outline): what changed since the last outline sent, or the whole
//!   one the first time.
//! - `{"op":"act","ref":"c3","action":"toggle","value":"…"}`: acts, waits until the window settles (the tree stops
//!   changing, or a timeout), answers what changed and the element's line now, so the result is checked, not assumed.
//!
//! Errors are `{"ok":false,"error":CODE,"message":…}`. The driver re-checks the allowlist, never reads a window about
//! passwords, accounts, privacy or security, never writes into a password field, and stops for good once the user
//! takes back control (`stop`).

use crate::allow::{self, App, Target};
use crate::outline::{self, Limits, Line, Outline, Refs, Shown};
use crate::{Act, Fail, Node, Platform, Role};
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// The most characters a set_value may type: settings take names and numbers, never documents.
const MAX_VALUE: usize = 200;

pub struct Driver<P: Platform + ?Sized> {
    pub p: Box<P>,
    os: &'static str,
    app: Option<App>,
    /// The app and page opened: an act's undo opens it again.
    target: Option<Target>,
    refs: Refs,
    /// The signed-in user's names (`Platform::identity`): masked in every outline.
    private: Vec<String>,
    /// The last outline the model got.
    last: Option<Outline>,
    /// Set when the user takes back control (mouse moved, Esc): every later request is refused.
    pub stop: Arc<AtomicBool>,
    /// Between two looks while waiting for a window or for it to settle.
    pub poll: Duration,
    pub open_timeout: Duration,
    pub settle_timeout: Duration,
}

fn fail(f: Fail) -> Value {
    json!({"ok": false, "error": f.code, "message": f.message})
}

/// The names of what is selected in the tree (the page shown: a sidebar row, a tab).
fn selected(n: &Node, out: &mut Vec<String>) {
    if n.selected == Some(true) && !n.name.trim().is_empty() {
        out.push(n.name.clone());
    }
    n.children.iter().for_each(|c| selected(c, out));
}

impl<P: Platform + ?Sized> Driver<P> {
    /// `os`: "windows", "macos" or "linux" (the allowlist's).
    pub fn new(p: Box<P>, os: &'static str) -> Self {
        Driver {
            private: p.identity(),
            p,
            os,
            app: None,
            target: None,
            refs: Refs::default(),
            last: None,
            stop: Arc::new(AtomicBool::new(false)),
            poll: Duration::from_millis(200),
            open_timeout: Duration::from_secs(10),
            settle_timeout: Duration::from_secs(3),
        }
    }

    pub fn handle(&mut self, req: &Value) -> Value {
        if self.stop.load(Ordering::SeqCst) {
            return fail(Fail::new(
                "user_took_control",
                "The user took back control. Don't operate apps again in this task.",
            ));
        }
        if !self.p.trusted() {
            return fail(Fail::new(
                "no_permission",
                "Autoheal does not have the Accessibility permission, so it can't operate apps.",
            ));
        }
        let r = match req["op"].as_str().unwrap_or("") {
            "open" => self.open(req["app"].as_str().unwrap_or(""), req["page"].as_str()),
            "read" => self.read(req["full"] == true),
            "act" => self.act(
                req["ref"].as_str().unwrap_or(""),
                req["action"].as_str().unwrap_or(""),
                req["value"].as_str(),
            ),
            // Undo of an earlier run's change (the service's rollback): never from the model.
            "undo" => self.undo(&req["restore"]),
            // The user's yes to "Turn on Signal for you?" (app_media_access): never from the model.
            "grant" => self.grant(req["device"].as_str().unwrap_or(""), req["app"].as_str().unwrap_or("")),
            // The user's yes to "Bluetooth is switched off. Switch it on?" (a Mac): never from the model.
            "bluetooth_on" => self.bluetooth_on(),
            op => Err(Fail::new(
                "bad_request",
                format!("Unknown op \"{op}\": open, read or act."),
            )),
        };
        r.unwrap_or_else(fail)
    }

    /// A window of the app, once it has settled: the tree, and its outline (refs assigned).
    fn look(&mut self, app: App, wait: Duration) -> Result<(Node, Outline), Fail> {
        let end = Instant::now() + wait;
        let mut prev: Option<String> = None;
        loop {
            let got = self.p.snapshot(app);
            match got {
                Ok(tree) => {
                    let o = outline::build(&tree, &mut self.refs, Limits::default(), &self.private);
                    let stable = prev.as_deref() == Some(o.text.as_str());
                    if stable || Instant::now() >= end {
                        return Ok((tree, o));
                    }
                    prev = Some(o.text);
                }
                Err(f) if f.code == "no_window" && Instant::now() < end => {}
                Err(f) => return Err(f),
            }
            if self.stop.load(Ordering::SeqCst) {
                return Err(Fail::new(
                    "user_took_control",
                    "The user took back control. Don't operate apps again in this task.",
                ));
            }
            std::thread::sleep(self.poll);
        }
    }

    /// The window may be read only when it isn't about passwords, accounts, privacy or security.
    fn allowed(tree: &Node) -> Result<(), Fail> {
        let mut sel = vec![];
        selected(tree, &mut sel);
        let sel: Vec<&str> = sel.iter().map(String::as_str).collect();
        if allow::page_allowed(&tree.name, &sel) {
            Ok(())
        } else {
            Err(Fail::new(
                "page_not_allowed",
                "This page is about passwords, accounts, privacy or security: Autoheal leaves it to the user. Go back or give the user steps.",
            ))
        }
    }

    fn open(&mut self, app: &str, page: Option<&str>) -> Result<Value, Fail> {
        let t = allow::target(self.os, app, page).map_err(|e| Fail::new("not_allowed", e))?;
        self.p.launch(&t)?;
        let (tree, o) = self.look(t.app, self.open_timeout)?;
        Self::allowed(&tree)?;
        self.app = Some(t.app);
        self.target = Some(t.clone());
        let text = o.text.clone();
        self.last = Some(o);
        Ok(json!({"ok": true, "app": t.app.name(), "outline": text}))
    }

    fn read(&mut self, full: bool) -> Result<Value, Fail> {
        let app = self
            .app
            .ok_or_else(|| Fail::new("not_open", "Open an app first (op open)."))?;
        let (tree, o) = self.look(app, self.settle_timeout)?;
        Self::allowed(&tree)?;
        let text = match (&self.last, full) {
            (Some(prev), false) => outline::diff(&prev.text, &o.text),
            _ => o.text.clone(),
        };
        self.last = Some(o);
        Ok(json!({"ok": true, "outline": text}))
    }

    fn act(&mut self, r: &str, action: &str, value: Option<&str>) -> Result<Value, Fail> {
        let app = self
            .app
            .ok_or_else(|| Fail::new("not_open", "Open an app first (op open)."))?;
        let act = Act::parse(action)
            .ok_or_else(|| Fail::new("bad_request", format!("Unknown action \"{action}\".")))?;
        let shown = self
            .last
            .as_ref()
            .and_then(|o| o.shown.get(r))
            .cloned()
            .ok_or_else(|| {
                Fail::new(
                    "stale_ref",
                    format!("{r} is not in the last outline: read again."),
                )
            })?;
        if shown.secret && matches!(act, Act::SetValue | Act::Focus) {
            return Err(Fail::new(
                "secret_field",
                "That is a password field: Autoheal never types or reads passwords. The user does it.",
            ));
        }
        if !shown.acts.contains(&act) {
            let can: Vec<&str> = shown.acts.iter().map(|a| a.name()).collect();
            return Err(Fail::new(
                "unsupported_action",
                format!(
                    "{r} can't {action}; it can: {}.",
                    if can.is_empty() {
                        "nothing".into()
                    } else {
                        can.join(", ")
                    }
                ),
            ));
        }
        let value = match act {
            Act::SetValue => Some(
                value
                    .filter(|v| v.chars().count() <= MAX_VALUE)
                    .ok_or_else(|| {
                        Fail::new(
                            "bad_request",
                            "set_value needs a value of at most 200 characters.",
                        )
                    })?,
            ),
            _ => None,
        };
        let key = self
            .refs
            .key(r)
            .ok_or_else(|| Fail::new("stale_ref", format!("{r} is gone: read again.")))?
            .to_string();
        if self.stop.load(Ordering::SeqCst) {
            return Err(Fail::new(
                "user_took_control",
                "The user took back control. Don't operate apps again in this task.",
            ));
        }
        let (change, undo) = self.reverse(r, act, &shown);
        self.p.act(&key, act, value)?;
        let (tree, o) = self.look(app, self.settle_timeout)?;
        Self::allowed(&tree)?;
        let prev = self
            .last
            .as_ref()
            .map(|p| p.text.clone())
            .unwrap_or_default();
        let now = o
            .shown
            .get(r)
            .map(|s| s.line.clone())
            .unwrap_or_else(|| format!("{r} is no longer shown"));
        let changes = outline::diff(&prev, &o.text);
        self.last = Some(o);
        Ok(json!({"ok": true, "changes": changes, "now": now, "change": change, "undo": undo}))
    }

    /// What an act changes and how to put it back: a toggle, a radio choice, a list box's or slider's value are
    /// reversible (`undo` restores the state before); a button runs something with no known reverse; opening,
    /// scrolling, focusing and moving between pages change no setting.
    fn reverse(&self, r: &str, act: Act, shown: &Shown) -> (&'static str, Value) {
        let Some(before) = outline::parse(&shown.line).filter(|l| l.label != "[account]") else {
            return (
                if matches!(act, Act::Invoke | Act::Toggle | Act::SetValue) {
                    "irreversible"
                } else {
                    "none"
                },
                Value::Null,
            );
        };
        let (app, page) = self
            .target
            .as_ref()
            .map_or(("", ""), |t| (t.app.name(), t.page.as_str()));
        let undo = match (act, shown.role) {
            (Act::Toggle, Role::Toggle) => before.on.map(|on| json!({"kind": "toggle", "word": before.word, "label": before.label, "on": on})),
            (Act::Select | Act::Invoke, Role::Radio) => self.chosen_before(r).map(|label| json!({"kind": "select", "word": "radio", "label": label})),
            (Act::SetValue | Act::Increment | Act::Decrement, Role::Slider | Role::ComboBox) => before.value.clone().map(|v| json!({"kind": "value", "word": before.word, "label": before.label, "value": v})),
            (Act::Expand | Act::Collapse | Act::Focus | Act::Scroll, _) | (Act::Select, Role::ListItem | Role::Tab | Role::TreeItem) => return ("none", Value::Null),
            _ => None,
        };
        match undo {
            Some(mut u) => {
                u["app"] = json!(app);
                u["page"] = json!(page);
                ("reversible", u)
            }
            None => ("irreversible", Value::Null),
        }
    }

    /// The radio chosen before `r` in its group (the same level, no other group between) in the last outline.
    fn chosen_before(&self, r: &str) -> Option<String> {
        let lines: Vec<&str> = self.last.as_ref()?.text.lines().collect();
        let at = lines
            .iter()
            .position(|l| outline::parse(l).is_some_and(|p| p.r == r))?;
        let depth = |l: &str| l.len() - l.trim_start().len();
        let d = depth(lines[at]);
        let before = lines[..at].iter().rev().take_while(|l| depth(l) >= d);
        let after = lines[at + 1..].iter().take_while(|l| depth(l) >= d);
        before
            .chain(after)
            .filter(|l| depth(l) == d)
            .filter_map(|l| outline::parse(l))
            .find(|p| p.word == "radio" && p.selected && p.label != "[account]")
            .map(|p| p.label)
    }

    /// Switches on `app` in macOS Privacy & Security > Microphone or Camera: the user said yes to exactly that. The one
    /// privacy page Autoheal reads, and on it only the switch whose label is the app's name, only on (an app already on
    /// is left alone, nothing is ever switched off). macOS's sheet after it ("… until it quits": Quit & Reopen, Later) is
    /// answered Later, so the app keeps running (a call goes on). The switch is read again to check.
    fn grant(&mut self, device: &str, app: &str) -> Result<Value, Fail> {
        if self.os != "macos" {
            return Err(Fail::new("not_supported", "Only on a Mac."));
        }
        let t = allow::privacy_pane(device).ok_or_else(|| Fail::new("bad_request", "device is mic or camera."))?;
        let want = outline::fold(app.trim());
        if want.is_empty() || app.chars().count() > 60 {
            return Err(Fail::new("bad_request", "app names one app."));
        }
        self.p.launch(&t)?;
        let (_, o) = self.look(t.app, self.open_timeout)?;
        // A sheet an earlier switch left open blocks the window: answered first.
        let (o, _) = self.later(t.app, o)?;
        let switch = |o: &Outline| -> Result<Option<Line>, Fail> {
            let hits: Vec<Line> = o.text.lines().filter_map(outline::parse).filter(|l| l.word == "toggle" && outline::fold(&l.label) == want).collect();
            if hits.len() > 1 {
                return Err(Fail::new("failed", format!("More than one switch is called {app}.")));
            }
            Ok(hits.into_iter().next())
        };
        let Some(l) = switch(&o)? else { return Err(Fail::new("not_found", format!("{app} is not listed on this page."))) };
        match l.on {
            Some(true) => return Ok(json!({"ok": true, "now": "on", "changed": false, "restart": false})),
            Some(false) => {}
            None => return Err(Fail::new("failed", "The switch shows no state.")),
        }
        let key = self.refs.key(&l.r).ok_or_else(|| Fail::new("stale_ref", "The switch is gone."))?.to_string();
        if self.stop.load(Ordering::SeqCst) {
            return Err(Fail::new("user_took_control", "The user took back control."));
        }
        self.p.act(&key, Act::Toggle, None)?;
        let (_, o) = self.look(t.app, self.settle_timeout)?;
        let (o, restart) = self.later(t.app, o)?;
        if switch(&o)?.and_then(|l| l.on) != Some(true) {
            return Err(Fail::new("failed", "The switch did not turn on."));
        }
        Ok(json!({"ok": true, "now": "on", "changed": true, "restart": restart}))
    }

    /// Switches Bluetooth on in macOS System Settings > Bluetooth: the user said yes to exactly that. Only the power
    /// switch (the toggle whose label says Bluetooth), only on; one already on is left alone. Acted like the model's
    /// `act`, so the answer carries the same `undo` (switch it off again), and the switch is read until it shows on.
    fn bluetooth_on(&mut self) -> Result<Value, Fail> {
        if self.os != "macos" {
            return Err(Fail::new("not_supported", "Only on a Mac."));
        }
        let power = |o: &Outline| o.text.lines().filter_map(outline::parse).find(|l| l.word == "toggle" && outline::fold(&l.label).contains("bluetooth"));
        let mut found = None;
        for page in allow::BLUETOOTH_PANES {
            let t = allow::target(self.os, "system_settings", Some(page)).map_err(|e| Fail::new("not_allowed", e))?;
            self.p.launch(&t)?;
            let (tree, o) = self.look(t.app, self.open_timeout)?;
            Self::allowed(&tree)?;
            if let Some(l) = power(&o) {
                found = Some((t, o, l));
                break;
            }
        }
        let (t, o, l) = found.ok_or_else(|| Fail::new("not_found", "System Settings shows no Bluetooth switch."))?;
        (self.app, self.target, self.last) = (Some(t.app), Some(t.clone()), Some(o));
        match l.on {
            Some(true) => return Ok(json!({"ok": true, "now": "on", "changed": false})),
            Some(false) => {}
            None => return Err(Fail::new("failed", "The Bluetooth switch shows no state.")),
        }
        let mut r = self.act(&l.r, "toggle", None)?;
        // The radio takes a moment to power up: the switch may show on only after the window settled.
        let end = Instant::now() + self.open_timeout;
        while self.last.as_ref().and_then(power).and_then(|l| l.on) != Some(true) {
            if Instant::now() >= end {
                return Err(Fail::new("failed", "Bluetooth did not switch on."));
            }
            std::thread::sleep(self.poll);
            let (_, o) = self.look(t.app, self.settle_timeout)?;
            self.last = Some(o);
        }
        if let Some(s) = self.last.as_ref().and_then(|o| o.shown.get(&l.r)) {
            r["now"] = json!(s.line);
        }
        r["changed"] = json!(true);
        Ok(r)
    }

    /// macOS's sheet after a privacy switch, answered Later; the outline after it, and whether there was one.
    fn later(&mut self, app: App, o: Outline) -> Result<(Outline, bool), Fail> {
        static LATER: std::sync::LazyLock<regex::Regex> =
            std::sync::LazyLock::new(|| regex::Regex::new(r"(?i)^(later|not now|più tardi|dopo|später|позже|plus tard|más tarde)$").expect("valid"));
        let Some(b) = o.text.lines().filter_map(outline::parse).find(|l| l.word == "button" && LATER.is_match(&l.label)) else { return Ok((o, false)) };
        let key = self.refs.key(&b.r).ok_or_else(|| Fail::new("stale_ref", "The sheet is gone."))?.to_string();
        self.p.act(&key, Act::Invoke, None)?;
        let (_, o) = self.look(app, self.settle_timeout)?;
        Ok((o, true))
    }

    /// Puts one control back as `u` (from an act's `undo`) says: opens its page again, finds it by role and label,
    /// acts only when its state differs, and reads the window again to check.
    fn undo(&mut self, u: &Value) -> Result<Value, Fail> {
        let t = allow::target(self.os, u["app"].as_str().unwrap_or(""), u["page"].as_str())
            .map_err(|e| Fail::new("not_allowed", e))?;
        self.p.launch(&t)?;
        let (tree, o) = self.look(t.app, self.open_timeout)?;
        Self::allowed(&tree)?;
        self.app = Some(t.app);
        self.target = Some(t.clone());
        self.last = Some(o);
        let (word, label) = (
            u["word"].as_str().unwrap_or(""),
            u["label"].as_str().unwrap_or(""),
        );
        let find = |d: &Self| {
            d.last.as_ref().and_then(|o| {
                o.text
                    .lines()
                    .filter_map(outline::parse)
                    .find(|l| l.word == word && l.label == label)
            })
        };
        let gone = || {
            Fail::new(
                "not_found",
                "That setting is not on its page any more: it has to be changed back by hand.",
            )
        };
        let line = find(self).ok_or_else(gone)?;
        let done = |l: &Line| match u["kind"].as_str() {
            Some("toggle") => l.on == u["on"].as_bool(),
            Some("select") => l.selected,
            Some("value") => l.value.as_deref() == u["value"].as_str(),
            _ => false,
        };
        if !done(&line) {
            match u["kind"].as_str() {
                Some("toggle") => self.act(&line.r, "toggle", None)?,
                Some("select") => self
                    .act(&line.r, "select", None)
                    .or_else(|_| self.act(&line.r, "invoke", None))?,
                Some("value") => self.act(&line.r, "set_value", u["value"].as_str())?,
                _ => return Err(Fail::new("bad_request", "Unknown undo.")),
            };
        }
        let (_, o) = self.look(t.app, self.settle_timeout)?;
        self.last = Some(o);
        let now = find(self).ok_or_else(gone)?;
        if !done(&now) {
            return Err(Fail::new("failed", "The setting did not go back."));
        }
        Ok(json!({"ok": true, "now": format!("{} \"{}\"", now.word, now.label)}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Role, Target};

    /// Settings with one toggle; `act` flips it after `lag` more snapshots (the window settling).
    struct Mock {
        on: bool,
        lag: u32,
        launched: Vec<Target>,
        acted: Vec<(String, Act, Option<String>)>,
        page: &'static str,
    }

    impl Platform for Mock {
        fn launch(&mut self, t: &Target) -> Result<(), Fail> {
            self.launched.push(t.clone());
            Ok(())
        }
        fn snapshot(&mut self, _: App) -> Result<Node, Fail> {
            if self.launched.is_empty() {
                return Err(Fail::new("no_window", "none"));
            }
            if self.lag > 0 {
                self.lag -= 1;
                if self.lag == 0 {
                    self.on = !self.on;
                }
            }
            let toggle = Node {
                key: "k-t".into(),
                role: Role::Toggle,
                name: "Transparency effects".into(),
                checked: Some(self.on),
                acts: vec![Act::Toggle],
                ..Node::default()
            };
            let pw = Node {
                key: "k-p".into(),
                role: Role::TextField,
                name: "PIN".into(),
                secret: true,
                value: Some("1234".into()),
                acts: vec![Act::SetValue, Act::Focus],
                ..Node::default()
            };
            let nav = Node {
                key: "k-n".into(),
                role: Role::ListItem,
                name: self.page.into(),
                selected: Some(true),
                acts: vec![Act::Select],
                ..Node::default()
            };
            Ok(Node {
                key: "w".into(),
                role: Role::Window,
                name: "Settings".into(),
                children: vec![nav, toggle, pw],
                ..Node::default()
            })
        }
        fn act(&mut self, key: &str, act: Act, value: Option<&str>) -> Result<(), Fail> {
            self.acted.push((key.into(), act, value.map(String::from)));
            self.lag = 2;
            Ok(())
        }
        fn pointer(&self) -> Option<(f64, f64)> {
            None
        }
        fn esc_down(&self) -> bool {
            false
        }
    }

    fn driver(page: &'static str) -> Driver<Mock> {
        let mut d = Driver::new(
            Box::new(Mock {
                on: true,
                lag: 0,
                launched: vec![],
                acted: vec![],
                page,
            }),
            "windows",
        );
        d.poll = Duration::ZERO;
        d
    }

    #[test]
    fn open_read_act_and_check() {
        let mut d = driver("Personalization");
        assert_eq!(d.handle(&json!({"op": "read"}))["error"], "not_open");
        let o = d.handle(&json!({"op": "open", "app": "settings", "page": "colors"}));
        assert_eq!(o["ok"], true, "{o}");
        assert_eq!(
            o["outline"],
            "window \"Settings\"\n[i1] item \"Personalization\" selected\n[c1] toggle \"Transparency effects\" on\n[t1] text field \"PIN\" = [hidden]\n"
        );
        assert_eq!(d.p.launched[0].page, "colors");
        assert_eq!(d.handle(&json!({"op": "read"}))["outline"], "no change");
        let a = d.handle(&json!({"op": "act", "ref": "c1", "action": "toggle"}));
        assert_eq!(
            (a["ok"].as_bool(), a["now"].as_str()),
            (Some(true), Some("[c1] toggle \"Transparency effects\" off")),
            "{a}"
        );
        assert_eq!(
            a["changes"],
            "- [c1] toggle \"Transparency effects\" on\n+ [c1] toggle \"Transparency effects\" off"
        );
        assert_eq!(d.p.acted, [("k-t".to_string(), Act::Toggle, None)]);
        assert!(
            d.handle(&json!({"op": "read", "full": true}))["outline"]
                .as_str()
                .unwrap()
                .contains("[c1] toggle \"Transparency effects\" off")
        );
        // The toggle is reversible: the undo is its state before, with the page to open again.
        assert_eq!(a["change"], "reversible");
        assert_eq!(
            a["undo"],
            json!({"kind": "toggle", "word": "toggle", "label": "Transparency effects", "on": true, "app": "settings", "page": "colors"})
        );
        // Moving between pages changes no setting.
        let nav = d.handle(&json!({"op": "act", "ref": "i1", "action": "select"}));
        assert_eq!(
            (nav["change"].as_str(), nav["undo"].is_null()),
            (Some("none"), true),
            "{nav}"
        );
    }

    /// A later rollback (a new driver, new refs) opens the page again, puts the toggle back and reads it to check;
    /// a setting already back is left alone.
    #[test]
    fn undo_restores_and_checks() {
        let mut d = driver("Personalization");
        d.p.on = false;
        let restore = json!({"kind": "toggle", "word": "toggle", "label": "Transparency effects", "on": true, "app": "settings", "page": "colors"});
        let u = d.handle(&json!({"op": "undo", "restore": restore}));
        assert_eq!(u["ok"], true, "{u}");
        assert_eq!(d.p.launched[0].page, "colors");
        assert_eq!(d.p.acted.len(), 1);
        assert!(d.p.on);
        let again = d.handle(&json!({"op": "undo", "restore": restore}));
        assert_eq!(
            (again["ok"].as_bool(), d.p.acted.len()),
            (Some(true), 1),
            "nothing to do when it is already back"
        );
        let gone = d.handle(&json!({"op": "undo", "restore": {"kind": "toggle", "word": "toggle", "label": "Night light", "on": true, "app": "settings", "page": "colors"}}));
        assert_eq!(gone["error"], "not_found");
        let elsewhere = d.handle(&json!({"op": "undo", "restore": {"kind": "toggle", "word": "toggle", "label": "x", "on": true, "app": "notepad"}}));
        assert_eq!(elsewhere["error"], "not_allowed");
    }

    /// Privacy & Security > Microphone: switches by app; switching one shows macOS's Quit & Reopen / Later sheet.
    struct Privacy {
        apps: Vec<(&'static str, bool)>,
        sheet: bool,
        launched: Vec<Target>,
        acted: Vec<String>,
    }

    impl Platform for Privacy {
        fn launch(&mut self, t: &Target) -> Result<(), Fail> {
            self.launched.push(t.clone());
            Ok(())
        }
        fn snapshot(&mut self, _: App) -> Result<Node, Fail> {
            let b = |k: &str, n: &str| Node { key: k.into(), role: Role::Button, name: n.into(), acts: vec![Act::Invoke], ..Node::default() };
            if self.sheet {
                return Ok(Node { key: "s".into(), role: Role::Window, children: vec![b("quit", "Quit & Reopen"), b("later", "Later")], ..Node::default() });
            }
            let rows = self.apps.iter().map(|(n, on)| Node { key: format!("k-{n}"), role: Role::Toggle, name: n.to_string(), checked: Some(*on), acts: vec![Act::Toggle], ..Node::default() }).collect();
            let nav = Node { key: "nav".into(), role: Role::ListItem, name: "Privacy & Security".into(), selected: Some(true), acts: vec![Act::Select], ..Node::default() };
            Ok(Node { key: "w".into(), role: Role::Window, name: "Microphone".into(), children: [vec![nav], rows].concat(), ..Node::default() })
        }
        fn act(&mut self, key: &str, _: Act, _: Option<&str>) -> Result<(), Fail> {
            self.acted.push(key.into());
            match key {
                "later" => self.sheet = false,
                "quit" => panic!("never Quit & Reopen"),
                k => {
                    let a = self.apps.iter_mut().find(|(n, _)| format!("k-{n}") == k).expect("a switch");
                    a.1 = !a.1;
                    self.sheet = true;
                }
            }
            Ok(())
        }
        fn pointer(&self) -> Option<(f64, f64)> {
            None
        }
        fn esc_down(&self) -> bool {
            false
        }
    }

    fn privacy(os: &'static str) -> Driver<Privacy> {
        let p = Privacy { apps: vec![("Signal Beta", false), ("Signal", false), ("WhatsApp", true)], sheet: false, launched: vec![], acted: vec![] };
        let mut d = Driver::new(Box::new(p), os);
        d.poll = Duration::ZERO;
        d
    }

    /// The user's yes to "Turn on Signal for you?": only Signal's switch, only on, the sheet answered Later, checked.
    #[test]
    fn grant_turns_on_only_the_named_app() {
        let mut d = privacy("macos");
        let g = d.handle(&json!({"op": "grant", "device": "mic", "app": "signal"}));
        assert_eq!(g, json!({"ok": true, "now": "on", "changed": true, "restart": true}));
        assert_eq!(d.p.launched[0].page, "com.apple.preference.security?Privacy_Microphone");
        assert_eq!(d.p.acted, ["k-Signal", "later"]);
        assert_eq!(d.p.apps, [("Signal Beta", false), ("Signal", true), ("WhatsApp", true)]);
        // Already on: nothing is pressed (never off).
        let again = d.handle(&json!({"op": "grant", "device": "mic", "app": "Signal"}));
        assert_eq!((again["changed"].as_bool(), d.p.acted.len()), (Some(false), 2), "{again}");
        assert_eq!(d.handle(&json!({"op": "grant", "device": "mic", "app": "Zoom"}))["error"], "not_found");
        assert_eq!(d.handle(&json!({"op": "grant", "device": "screen", "app": "Signal"}))["error"], "bad_request");
        assert_eq!(d.handle(&json!({"op": "grant", "device": "camera", "app": ""}))["error"], "bad_request");
        assert_eq!(d.p.acted.len(), 2);
        // The model can't open or read that page itself, and grant is a Mac's only.
        assert_eq!(d.handle(&json!({"op": "open", "app": "system_settings", "page": "com.apple.preference.security?Privacy_Microphone"}))["error"], "not_allowed");
        assert_eq!(privacy("windows").handle(&json!({"op": "grant", "device": "mic", "app": "Signal"}))["error"], "not_supported");
        // A sheet left open by an earlier switch is answered before anything else.
        let mut d = privacy("macos");
        d.p.sheet = true;
        assert_eq!(d.handle(&json!({"op": "grant", "device": "mic", "app": "Signal"}))["ok"], true);
        assert_eq!(d.p.acted, ["later", "k-Signal", "later"]);
        d.stop.store(true, Ordering::SeqCst);
        assert_eq!(d.handle(&json!({"op": "grant", "device": "mic", "app": "WhatsApp"}))["error"], "user_took_control");
    }

    /// System Settings > Bluetooth: the sidebar row, the power switch (on only after `lag` more looks, the radio
    /// powering up) and a paired device. Only the first pane id opens a window (`pane`).
    struct Bt {
        on: bool,
        lag: u32,
        pane: &'static str,
        launched: Vec<String>,
        acted: Vec<String>,
    }

    impl Platform for Bt {
        fn launch(&mut self, t: &Target) -> Result<(), Fail> {
            self.launched.push(t.page.clone());
            Ok(())
        }
        fn snapshot(&mut self, _: App) -> Result<Node, Fail> {
            if self.launched.last().map(String::as_str) != Some(self.pane) {
                return Ok(Node { key: "w".into(), role: Role::Window, name: "General".into(), ..Node::default() });
            }
            if self.lag > 0 {
                self.lag -= 1;
                if self.lag == 0 {
                    self.on = true;
                }
            }
            let nav = Node { key: "nav".into(), role: Role::ListItem, name: "Bluetooth".into(), selected: Some(true), acts: vec![Act::Select], ..Node::default() };
            let power = Node { key: "k-bt".into(), role: Role::Toggle, name: "Bluetooth".into(), checked: Some(self.on), acts: vec![Act::Toggle], ..Node::default() };
            let pods = Node { key: "k-pods".into(), role: Role::Button, name: "AirPods Pro".into(), acts: vec![Act::Invoke], ..Node::default() };
            Ok(Node { key: "w".into(), role: Role::Window, name: "Bluetooth".into(), children: vec![nav, power, pods], ..Node::default() })
        }
        fn act(&mut self, key: &str, _: Act, _: Option<&str>) -> Result<(), Fail> {
            self.acted.push(key.into());
            // Off at once; on once the radio is up.
            if self.on {
                self.on = false;
            } else {
                self.lag = 4;
            }
            Ok(())
        }
        fn pointer(&self) -> Option<(f64, f64)> {
            None
        }
        fn esc_down(&self) -> bool {
            false
        }
    }

    /// The user's yes to "Bluetooth is switched off. Switch it on?": the power switch only, on, checked, with the
    /// act's undo; already on is left alone; the older pane id when the first shows no switch.
    #[test]
    fn bluetooth_on_switches_only_the_power_on() {
        let bt = |pane| {
            let mut d = Driver::new(Box::new(Bt { on: false, lag: 0, pane, launched: vec![], acted: vec![] }), "macos");
            (d.poll, d.settle_timeout) = (Duration::ZERO, Duration::ZERO);
            d
        };
        let mut d = bt("com.apple.BluetoothSettings");
        let r = d.handle(&json!({"op": "bluetooth_on"}));
        assert_eq!((r["ok"].as_bool(), r["changed"].as_bool(), r["change"].as_str()), (Some(true), Some(true), Some("reversible")), "{r}");
        assert_eq!(r["now"], "[c1] toggle \"Bluetooth\" on");
        assert_eq!(r["undo"], json!({"kind": "toggle", "word": "toggle", "label": "Bluetooth", "on": false, "app": "system_settings", "page": "com.apple.BluetoothSettings"}));
        assert_eq!(d.p.acted, ["k-bt"]);
        let again = d.handle(&json!({"op": "bluetooth_on"}));
        assert_eq!((again["changed"].as_bool(), d.p.acted.len()), (Some(false), 1), "never switched off: {again}");
        // Its undo goes through the ordinary undo op (the service's rollback).
        let u = d.handle(&json!({"op": "undo", "restore": r["undo"]}));
        assert_eq!((u["ok"].as_bool(), d.p.acted.len()), (Some(true), 2), "{u}");

        let mut old = bt("com.apple.preferences.Bluetooth");
        assert_eq!(old.handle(&json!({"op": "bluetooth_on"}))["ok"], true);
        assert_eq!(old.p.launched, ["com.apple.BluetoothSettings", "com.apple.preferences.Bluetooth"]);
        assert_eq!(bt("nowhere").handle(&json!({"op": "bluetooth_on"}))["error"], "not_found");
        let mut win = bt("com.apple.BluetoothSettings");
        win.os = "windows";
        assert_eq!(win.handle(&json!({"op": "bluetooth_on"}))["error"], "not_supported");
        let mut gone = bt("com.apple.BluetoothSettings");
        gone.stop.store(true, Ordering::SeqCst);
        assert_eq!(gone.handle(&json!({"op": "bluetooth_on"}))["error"], "user_took_control");
    }

    #[test]
    fn lines_read_back() {
        let l = outline::parse("  [x2] list box \"Größe der Seitenleistensymbole\" = \"Mittel\"")
            .unwrap();
        assert_eq!(
            (
                l.r.as_str(),
                l.word.as_str(),
                l.label.as_str(),
                l.value.as_deref(),
                l.on
            ),
            (
                "x2",
                "list box",
                "Größe der Seitenleistensymbole",
                Some("Mittel"),
                None
            )
        );
        let t = outline::parse("[c1] toggle \"Tint\" off (disabled)").unwrap();
        assert_eq!((t.on, t.selected), (Some(false), false));
        let r = outline::parse("[r3] radio \"Dark\" selected").unwrap();
        assert!(r.selected);
        assert_eq!(
            outline::parse("[i1] item [account]").unwrap().label,
            "[account]"
        );
        assert_eq!(
            outline::parse("[t2] text field \"PIN\" = [hidden]")
                .unwrap()
                .value,
            None
        );
        assert!(outline::parse("text \"Farbe\"").is_none());
    }

    #[test]
    fn refusals() {
        let mut d = driver("Personalization");
        assert_eq!(
            d.handle(&json!({"op": "open", "app": "notepad"}))["error"],
            "not_allowed"
        );
        assert!(d.p.launched.is_empty());
        d.handle(&json!({"op": "open", "app": "settings"}));
        assert_eq!(
            d.handle(&json!({"op": "act", "ref": "t1", "action": "set_value", "value": "0000"}))["error"],
            "secret_field"
        );
        assert_eq!(
            d.handle(&json!({"op": "act", "ref": "c1", "action": "invoke"}))["error"],
            "unsupported_action"
        );
        assert_eq!(
            d.handle(&json!({"op": "act", "ref": "c7", "action": "toggle"}))["error"],
            "stale_ref"
        );
        assert!(d.p.acted.is_empty());
        d.stop.store(true, Ordering::SeqCst);
        assert_eq!(
            d.handle(&json!({"op": "act", "ref": "c1", "action": "toggle"}))["error"],
            "user_took_control"
        );
        assert!(d.p.acted.is_empty());
        // A page about the user's accounts is never read.
        let mut d = driver("Accounts");
        let o = d.handle(&json!({"op": "open", "app": "settings"}));
        assert_eq!(o["error"], "page_not_allowed", "{o}");
        assert!(o.get("outline").is_none());
    }
}
