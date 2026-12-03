//! The fix model's `ui` tool: Autoheal operates an allow-listed settings app for the user (Windows Settings, Control
//! Panel applets, Device Manager; macOS System Settings) through the accessibility layer of the GUI, which runs in the
//! user's session (`autoheal_a11y::Driver`; the service only forwards). Offered only when the hosted proxy's A/B flag
//! says so for this device and the GUI asked with a bridge (`Config::ui_tool`).
//!
//! Safety, here and again in the GUI: one yes per task before anything opens (`QUESTION`, the run ends with it; the
//! yes runs the assistant again with `Config::ui_granted`), the allowlist, a step and a time budget, refusal once the
//! user takes back control, password fields never read or typed into. Every step goes in the trace and the summary
//! (`Session::summary`) tags the run for the report and telemetry.

use crate::agent::Os;
use autoheal_core::journal::{EntryStatus, Journal, Undo};
use autoheal_core::{Action, ActionStatus};
use serde_json::{Value, json};
use std::sync::LazyLock;
use std::time::{Duration, Instant};

/// The question's kind: a yes/no offer like `confirm_action`, but the yes runs the assistant again (service).
pub const UI_OFFER: &str = "confirm_ui";
pub const QUESTION: &str = "May Autoheal take control for a moment to change this in Settings?";
/// Steps (open, read, act) one task may take.
pub const MAX_STEPS: usize = 25;
/// Time from the first step on.
pub const BUDGET: Duration = Duration::from_secs(180);

/// What the GUI answers a request with (`autoheal_a11y::Driver::handle`), or Err when it can't be reached.
pub type Bridge<'a> = Box<dyn FnMut(&Value) -> Result<Value, String> + 'a>;

fn os_name(os: Os) -> &'static str {
    match os {
        Os::Windows => "windows",
        Os::MacOs => "macos",
        Os::Linux => "linux",
    }
}

/// The tool spec for `os`.
pub fn spec(os: Os) -> Value {
    let apps: Vec<&str> = autoheal_a11y::allow::apps(os_name(os)).iter().map(|a| a.name()).collect();
    let page = match os {
        Os::MacOs => "System Settings pane id, e.g. com.apple.Appearance-Settings.extension, com.apple.Displays-Settings.extension, com.apple.Sound-Settings.extension",
        _ => "settings: the ms-settings page, e.g. colors, display, sound, bluetooth, easeofaccess-visualeffects; control_panel: the applet's canonical name, e.g. Microsoft.Sound, Microsoft.PowerOptions; device_manager: none",
    };
    json!({"type": "function", "function": {"name": "ui", "description": format!(
        "Operate {} for the user, the way they would by hand, when no typed tool does the change: open a page, read it, act on one element. \
The first call asks the user for a yes itself (the run ends with that question; never answer it yourself). After their yes: op open with the app and page, then act on refs from the outline (b button, c toggle, r radio, t text field, l link, i list item, x list box, s slider, a tab, e tree item, m menu item), one change at a time, and read the result each act returns: it is the real state, say only what it shows. \
Passwords, accounts, privacy and security pages are the user's: refused. Password fields show [hidden] and are never typed into. At most {MAX_STEPS} steps. If the user takes back control, stop using ui and finish with steps for the rest.",
        apps.iter().map(|a| a.replace('_', " ")).collect::<Vec<_>>().join(", ")),
        "parameters": {"type": "object", "properties": {
            "op": {"type": "string", "enum": ["open", "read", "act"]},
            "app": {"type": "string", "enum": apps, "description": "open: the app"},
            "page": {"type": "string", "description": format!("open: {page}")},
            "ref": {"type": "string", "description": "act: the element's ref from the outline, e.g. c3"},
            "action": {"type": "string", "enum": ["invoke", "toggle", "select", "set_value", "expand", "collapse", "focus", "scroll", "increment", "decrement"]},
            "value": {"type": "string", "description": "set_value: the text or number"},
            "full": {"type": "boolean", "description": "read: the whole outline instead of what changed"}},
            "required": ["op"]}}})
}

static REF: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"^[a-z][0-9]{1,4}$").expect("valid"));

/// One task's use of `ui`.
#[derive(Debug, Default)]
pub struct Session {
    /// The user's answer to `QUESTION` for this task: None not asked yet.
    pub granted: Option<bool>,
    /// This run asked `QUESTION`.
    asked: bool,
    steps: usize,
    started: Option<Instant>,
    apps: Vec<String>,
    acts: usize,
    /// Why ui stopped for this task (the user took back control, a budget, no GUI).
    stopped: Option<String>,
    /// Each step: op, app/ref/action, ok or the error code. Never screen text.
    log: Vec<Value>,
    /// What each act left, as the element's line after it (checked state).
    changed: Vec<String>,
}

impl Session {
    pub fn new(granted: Option<bool>) -> Self {
        Session { granted, ..Session::default() }
    }

    fn refuse(&mut self, why: &str) -> Value {
        json!({"ok": false, "error": "refused", "message": why})
    }

    /// One call of the model. `bridge` reaches the GUI.
    pub fn call(&mut self, os: Os, args: &Value, bridge: &mut dyn FnMut(&Value) -> Result<Value, String>) -> Value {
        let op = args["op"].as_str().unwrap_or("");
        if !["open", "read", "act"].contains(&op) {
            return json!({"ok": false, "error": "bad_request", "message": "op is open, read or act."});
        }
        if self.granted == Some(false) {
            return self.refuse("The user said no to Autoheal operating Settings: give them the steps instead.");
        }
        if let Some(why) = &self.stopped {
            let why = why.clone();
            return self.refuse(&format!("ui is stopped for this task ({why}): finish, with steps for what is left."));
        }
        let target = if op == "open" {
            // A Mac has one app to operate: a call without it means that one (gate 4cc613d: the model kept leaving it out).
            let app = args["app"].as_str().filter(|a| !a.is_empty()).unwrap_or(if os == Os::MacOs { "system_settings" } else { "" });
            match autoheal_a11y::allow::target(os_name(os), app, args["page"].as_str()) {
                Ok(t) => Some(t),
                Err(e) => return json!({"ok": false, "error": "not_allowed", "message": e}),
            }
        } else {
            None
        };
        if self.granted != Some(true) {
            let Some(t) = target else { return json!({"ok": false, "error": "bad_request", "message": "Start with op open."}) };
            self.asked = true;
            return json!({"outcome": "needs_user", "summary": QUESTION, "needs_user": {"kind": UI_OFFER, "prompt": QUESTION, "offer": {"app": t.app.name(), "page": t.page}}});
        }
        if self.steps >= MAX_STEPS {
            self.stopped = Some(format!("step limit {MAX_STEPS} reached"));
            return self.refuse(&format!("The step limit of {MAX_STEPS} is reached."));
        }
        let started = *self.started.get_or_insert_with(Instant::now);
        if started.elapsed() >= BUDGET {
            self.stopped = Some("time limit reached".into());
            return self.refuse("The time for operating Settings is up.");
        }
        let req = match op {
            "open" => {
                let t = target.expect("checked above");
                json!({"op": "open", "app": t.app.name(), "page": t.page})
            }
            "read" => json!({"op": "read", "full": args["full"] == true}),
            _ => {
                let r = args["ref"].as_str().unwrap_or("");
                let a = args["action"].as_str().unwrap_or("");
                let v = args["value"].as_str();
                if !REF.is_match(r) || autoheal_a11y::Act::parse(a).is_none() || v.is_some_and(|v| v.chars().count() > 200) {
                    return json!({"ok": false, "error": "bad_request", "message": "act needs a ref from the outline (e.g. c3), an action, and for set_value a value of at most 200 characters."});
                }
                json!({"op": "act", "ref": r, "action": a, "value": v})
            }
        };
        self.steps += 1;
        let r = bridge(&req).unwrap_or_else(|e| json!({"ok": false, "error": "no_gui", "message": format!("Autoheal's window could not operate Settings ({e}).")}));
        let err = r["error"].as_str().map(String::from);
        match err.as_deref() {
            Some("user_took_control") => self.stopped = Some("the user took back control".into()),
            Some("no_permission") => self.stopped = Some("no Accessibility permission".into()),
            Some("no_gui" | "not_supported") => self.stopped = Some("Autoheal's window can't operate apps".into()),
            _ => {}
        }
        if let Some(app) = req["app"].as_str().filter(|a| !self.apps.iter().any(|x| x == a)) {
            self.apps.push(app.into());
        }
        if op == "act" && r["ok"] == true {
            self.acts += 1;
            if let Some(now) = r["now"].as_str().filter(|_| r["change"] != "none") {
                self.changed.push(now.into());
            }
        }
        let mut step = json!({"op": op, "ok": r["ok"] == true});
        for k in ["app", "page", "ref", "action"] {
            if let Some(v) = req[k].as_str().filter(|v| !v.is_empty()) {
                step[k] = json!(v);
            }
        }
        if let Some(e) = err {
            step["error"] = json!(e);
        }
        self.log.push(step);
        r
    }

    /// The run's use of ui, for the report and telemetry: None when the model never called it. `outcome`: changed
    /// (an act worked), looked (only reads), stopped (the user took back control, a limit), declined, asked.
    pub fn summary(&self) -> Option<Value> {
        if self.log.is_empty() && self.granted.is_none() && !self.asked {
            return None;
        }
        let outcome = match (self.granted, &self.stopped) {
            (Some(false), _) => "declined",
            (None, _) => "asked",
            (_, Some(s)) if s.contains("took back") => "taken_back",
            _ if self.acts > 0 => "changed",
            (_, Some(_)) => "stopped",
            _ => "looked",
        };
        Some(json!({"steps": self.steps, "acts": self.acts, "apps": self.apps, "outcome": outcome, "stopped": self.stopped, "changed": self.changed, "log": self.log}))
    }
}

/// "[c1] toggle \"Transparency effects\" off" -> "\"Transparency effects\" off": what the report says changed.
fn described(now: &str) -> &str {
    now.split_once("] ").map_or(now, |(_, rest)| rest.split_once(' ').map_or(rest, |(_, r)| r))
}

/// After the GUI answered `req` with `r`: a setting an act changed goes in the run's report, and in its journal
/// with how to put it back when it can be (`r["undo"]`, done through the GUI on rollback). One with no known
/// reverse (a button that ran something) says so.
pub fn record(j: &mut Journal, actions: &mut Vec<Action>, req: &Value, r: &Value) {
    let Some((summary, undo)) = change(req, r) else { return };
    let id = undo.then(|| j.record("ui", Undo::Ui { restore: r["undo"].clone() }).ok()).flatten();
    if let Some(id) = &id {
        j.mark(id, EntryStatus::Applied);
    }
    // Not journaled after all: no undo either.
    let summary = if undo && id.is_none() {
        let mut none = r.clone();
        none["undo"] = Value::Null;
        change(req, &none).map_or(summary, |c| c.0)
    } else {
        summary
    };
    actions.push(Action { fix: "ui".into(), status: ActionStatus::Applied, journal_id: id, summary });
}

/// What the report says `req` changed (answered `r`), and whether it can be undone; None: nothing changed. A privacy
/// switch turned on for the user (`grant`) is theirs to switch off again in Settings.
pub fn change(req: &Value, r: &Value) -> Option<(String, bool)> {
    if r["ok"] != true {
        return None;
    }
    match req["op"].as_str() {
        Some("act") if r["change"] != "none" => {
            let now = r["now"].as_str().unwrap_or("");
            // The state in its own words, so the report says "on" in the user's language too (the 0.4.7 German chat
            // showed "\"Bluetooth\" on").
            let (state, what) = match autoheal_a11y::outline::parse(now) {
                Some(l) if l.on == Some(true) => ("on", format!("\"{}\"", l.label)),
                Some(l) if l.on == Some(false) => ("off", format!("\"{}\"", l.label)),
                Some(l) if l.selected => ("chosen", format!("\"{}\"", l.label)),
                _ => ("", described(now).to_string()),
            };
            let undo = r["undo"].is_object();
            let said = match (state, undo) {
                ("on", true) => format!("Switched on in Settings: {what}"),
                ("on", false) => format!("Switched on in Settings: {what} (no undo)"),
                ("off", true) => format!("Switched off in Settings: {what}"),
                ("off", false) => format!("Switched off in Settings: {what} (no undo)"),
                ("chosen", true) => format!("Chosen in Settings: {what}"),
                ("chosen", false) => format!("Chosen in Settings: {what} (no undo)"),
                (_, true) => format!("Changed in Settings: {what}"),
                (_, false) => format!("Changed in Settings: {what} (no undo)"),
            };
            Some((said, undo))
        }
        // Autoheal's own offer, the user's yes (`bluetooth_answer`).
        Some("bluetooth_on") if r["changed"] == true => Some(("Switched Bluetooth on.".into(), r["undo"].is_object())),
        Some("grant") if r["changed"] == true => {
            let app = req["app"].as_str().unwrap_or("");
            Some((if req["device"] == "camera" { format!("Allowed {app} to use the camera.") } else { format!("Allowed {app} to use the microphone.") }, false))
        }
        _ => None,
    }
}

/// Autoheal's offer to switch Bluetooth on for the user on a Mac that can operate System Settings (the same line as
/// `bluetooth_on`'s on Windows and Linux). Asked as a `UI_OFFER`, so the GUI checks the Accessibility permission (its
/// guide) before a yes goes out; the yes runs the driver's `bluetooth_on`, never the model (`bluetooth_answer`).
pub const BT_QUESTION: &str = "Bluetooth is switched off. Switch it on?";
/// The offer again after a question about it typed instead of Yes/No ("Wie lange dauert das?"), once.
pub const BT_AGAIN: &str = "It takes a few seconds, and you can undo it. Switch Bluetooth on?";
/// The user's own way, without the offer (the step of `rules/macos/bluetooth.toml`'s `bluetooth.off`).
pub const BT_STEP: &str = "Click the {ui:control_center} Control Center icon in the menu bar (two small switches), then click {ui:bluetooth} Bluetooth and switch it on.";

/// The offer as the run's question (`needs_user`); what the answer had found moves to the details.
pub fn bluetooth_offer(out: &mut crate::agent::Outcome) {
    let explained = [out.summary.as_str(), out.details.as_str()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n\n");
    (out.status, out.category, out.root_cause) = ("needs_user".into(), "bluetooth".into(), Some("bluetooth.off".into()));
    (out.summary, out.details, out.steps_for_user, out.steps_reason, out.os_limit) = (BT_QUESTION.into(), explained, vec![], None, false);
    out.needs_user = Some(json!({"kind": UI_OFFER, "prompt": BT_QUESTION, "offer": {"bluetooth": "on"}}));
}

/// The user's answer to `BT_QUESTION`. Yes: the GUI switches Bluetooth on in System Settings (checked by reading the
/// switch again; journaled with its undo, `record`). No, or a GUI that can't: the step to do it by hand. Without the
/// Accessibility permission (a typed yes skips the GUI's guide) the same question again, so its Yes opens the guide.
pub fn bluetooth_answer(m: &mut dyn crate::agent::Machine, yes: bool) -> crate::agent::Outcome {
    let mut out = crate::agent::Outcome { category: "bluetooth".into(), root_cause: Some("bluetooth.off".into()), ..Default::default() };
    out.trace.push(json!({"intent": UI_OFFER, "bluetooth": "on", "yes": yes}));
    if yes {
        let req = json!({"op": "bluetooth_on"});
        let r = m.ui(&req).unwrap_or_else(|e| json!({"ok": false, "error": "no_gui", "message": e}));
        out.trace.push(json!({"tool": "ui", "args": req, "result": r}));
        if r["ok"] == true {
            out.status = "fixed".into();
            out.summary = if r["changed"] == true { "Switched Bluetooth on." } else { "Bluetooth is already switched on." }.into();
            out.applied.push(json!({"tool": "ui", "args": {"bluetooth": "on"}}));
            return out;
        }
        if r["error"] == "no_permission" {
            bluetooth_offer(&mut out);
            out.details = String::new();
            return out;
        }
    }
    (out.status, out.summary, out.steps_for_user) = ("needs_user".into(), "Bluetooth is switched off.".into(), vec![BT_STEP.into()]);
    out.steps_reason = Some(if yes { "no_tool" } else { "user_choice" }.into());
    out
}

/// The ui tool's intent for the capability registry: steps that walk the user through a settings app.
pub const INTENT: &str = r"open (the )?settings|windows settings|system settings|system preferences|control panel|device manager|apri (le )?impostazioni|impostazioni di (windows|sistema)|pannello di controllo|gestione dispositivi|einstellungen (öffnen|von windows)|öffnen sie (die )?einstellungen|systemeinstellungen|systemsteuerung|geräte-manager|открой\w* (параметры|настройки)|параметры windows|системные настройки|панел\w* управлени|диспетчер устройств";

#[cfg(test)]
mod tests {
    use super::*;

    fn ok_bridge(log: &mut Vec<Value>) -> impl FnMut(&Value) -> Result<Value, String> + '_ {
        |req: &Value| {
            log.push(req.clone());
            Ok(match req["op"].as_str() {
                Some("act") => json!({"ok": true, "changes": "- [c1] toggle \"Transparency effects\" on\n+ [c1] toggle \"Transparency effects\" off", "now": "[c1] toggle \"Transparency effects\" off"}),
                _ => json!({"ok": true, "outline": "window \"Settings\"\n[c1] toggle \"Transparency effects\" on\n"}),
            })
        }
    }

    #[test]
    fn asks_once_before_anything_opens() {
        let mut sent = vec![];
        let mut s = Session::new(None);
        let r = s.call(Os::Windows, &json!({"op": "open", "app": "settings", "page": "colors"}), &mut ok_bridge(&mut sent));
        assert_eq!(r["needs_user"]["kind"], UI_OFFER);
        assert_eq!(r["needs_user"]["prompt"], QUESTION);
        assert_eq!(r["needs_user"]["offer"], json!({"app": "settings", "page": "colors"}));
        assert!(sent.is_empty(), "nothing reaches the GUI before the yes");
        assert_eq!(s.call(Os::Windows, &json!({"op": "open", "app": "notepad"}), &mut ok_bridge(&mut sent))["error"], "not_allowed", "not even asked for another app");
        assert_eq!(s.call(Os::Windows, &json!({"op": "act", "ref": "c1", "action": "toggle"}), &mut ok_bridge(&mut sent))["error"], "bad_request");
        assert_eq!(s.summary().unwrap()["outcome"], "asked");
        let mut no = Session::new(Some(false));
        assert_eq!(no.call(Os::Windows, &json!({"op": "open", "app": "settings"}), &mut ok_bridge(&mut sent))["error"], "refused");
        assert!(sent.is_empty());
        assert!(QUESTION.len() <= autoheal_core::SHORT_LINE);
        let tr = autoheal_core::i18n::tr;
        assert_eq!(tr(QUESTION, "de"), "Darf Autoheal kurz die Steuerung übernehmen, um das in den Einstellungen zu ändern?");
        assert_eq!(tr(QUESTION, "it"), "Autoheal può prendere il controllo per un momento per cambiarlo nelle Impostazioni?");
        assert_eq!(tr(QUESTION, "ru"), "Разрешить Autoheal ненадолго взять управление, чтобы изменить это в настройках?");
    }

    #[test]
    fn after_the_yes_it_works_and_is_tagged() {
        let mut sent = vec![];
        let mut s = Session::new(Some(true));
        let mut b = ok_bridge(&mut sent);
        assert_eq!(s.call(Os::Windows, &json!({"op": "open", "app": "settings", "page": "ms-settings:colors"}), &mut b)["ok"], true);
        assert_eq!(s.call(Os::Windows, &json!({"op": "act", "ref": "c1", "action": "toggle"}), &mut b)["now"], "[c1] toggle \"Transparency effects\" off");
        assert_eq!(s.call(Os::Windows, &json!({"op": "act", "ref": "c1; rm", "action": "toggle"}), &mut b)["error"], "bad_request");
        assert_eq!(s.call(Os::Windows, &json!({"op": "act", "ref": "t1", "action": "set_value", "value": "x".repeat(201)}), &mut b)["error"], "bad_request");
        drop(b);
        assert_eq!(sent[0], json!({"op": "open", "app": "settings", "page": "colors"}));
        assert_eq!(sent[1], json!({"op": "act", "ref": "c1", "action": "toggle", "value": null}));
        let t = s.summary().unwrap();
        assert_eq!((t["steps"].as_u64(), t["acts"].as_u64(), t["outcome"].as_str()), (Some(2), Some(1), Some("changed")));
        assert_eq!(t["apps"], json!(["settings"]));
        assert_eq!(t["log"][1], json!({"op": "act", "ok": true, "ref": "c1", "action": "toggle"}));
        assert!(!t.to_string().contains("window \\\"Settings\\\""), "no screen text in the tag");

        // A Mac's open without the app: its one app (System Settings); Windows still needs it named.
        let mut sent = vec![];
        let mut mac = Session::new(Some(true));
        assert_eq!(mac.call(Os::MacOs, &json!({"op": "open", "page": "com.apple.Displays-Settings.extension"}), &mut ok_bridge(&mut sent))["ok"], true);
        assert_eq!(sent[0]["app"], "system_settings");
        assert_eq!(Session::new(Some(true)).call(Os::Windows, &json!({"op": "open", "page": "colors"}), &mut ok_bridge(&mut sent))["error"], "not_allowed");
    }

    #[test]
    fn step_budget_and_taking_back_control() {
        let mut sent = vec![];
        let mut s = Session::new(Some(true));
        let mut b = ok_bridge(&mut sent);
        for _ in 0..MAX_STEPS {
            assert_eq!(s.call(Os::MacOs, &json!({"op": "read"}), &mut b)["ok"], true);
        }
        let r = s.call(Os::MacOs, &json!({"op": "read"}), &mut b);
        assert_eq!(r["error"], "refused", "{r}");
        assert_eq!(s.call(Os::MacOs, &json!({"op": "read"}), &mut b)["error"], "refused", "stays stopped");
        drop(b);
        assert_eq!(sent.len(), MAX_STEPS);
        assert_eq!(s.summary().unwrap()["outcome"], "stopped");
        // The user moves the mouse: the GUI says so once, ui stops for the task.
        let mut s = Session::new(Some(true));
        let mut took = |_: &Value| Ok(json!({"ok": false, "error": "user_took_control", "message": "x"}));
        s.call(Os::MacOs, &json!({"op": "open", "app": "system_settings"}), &mut took);
        let mut never = |_: &Value| -> Result<Value, String> { panic!("no more requests after the user took control") };
        assert_eq!(s.call(Os::MacOs, &json!({"op": "read"}), &mut never)["error"], "refused");
        assert_eq!(s.summary().unwrap()["outcome"], "taken_back");
        // No GUI on the other end.
        let mut s = Session::new(Some(true));
        let r = s.call(Os::Windows, &json!({"op": "open", "app": "device_manager"}), &mut |_: &Value| Err("closed".to_string()));
        assert_eq!(r["error"], "no_gui");
    }

    /// A reversible change is journaled with its undo (the Undo button comes back for it); a button's is reported as
    /// having none; moving between pages is no change at all.
    #[test]
    fn changes_go_in_the_journal_and_report() {
        let mut j = Journal::new("r1", None);
        let mut actions = vec![];
        let act = json!({"op": "act", "ref": "c1", "action": "toggle"});
        let undo = json!({"kind": "toggle", "word": "toggle", "label": "Transparency effects", "on": true, "app": "settings", "page": "colors"});
        record(&mut j, &mut actions, &act, &json!({"ok": true, "now": "[c1] toggle \"Transparency effects\" off", "change": "reversible", "undo": undo}));
        record(&mut j, &mut actions, &json!({"op": "act", "ref": "b2", "action": "invoke"}), &json!({"ok": true, "now": "[b2] button \"Reset\"", "change": "irreversible", "undo": null}));
        record(&mut j, &mut actions, &json!({"op": "act", "ref": "i1", "action": "select"}), &json!({"ok": true, "now": "[i1] item \"Colors\" selected", "change": "none"}));
        record(&mut j, &mut actions, &act, &json!({"ok": false, "error": "stale_ref"}));
        record(&mut j, &mut actions, &json!({"op": "read"}), &json!({"ok": true, "outline": "x"}));
        assert_eq!(actions.len(), 2);
        assert_eq!((actions[0].summary.as_str(), actions[0].journal_id.as_deref()), ("Switched off in Settings: \"Transparency effects\"", Some("r1#1")));
        assert_eq!((actions[1].summary.as_str(), actions[1].journal_id.as_deref()), ("Changed in Settings: \"Reset\" (no undo)", None));
        // The state in the user's language (0.4.7 showed "In den Einstellungen geändert: \"Bluetooth\" on").
        let on = change(&act, &json!({"ok": true, "now": "[c1] toggle \"Bluetooth\" on", "change": "reversible", "undo": {}})).unwrap().0;
        let tr = autoheal_core::i18n::tr;
        assert_eq!(tr(&on, "de"), "In den Einstellungen eingeschaltet: \"Bluetooth\"");
        assert_eq!(tr(&on, "it"), "Attivato nelle Impostazioni: \"Bluetooth\"");
        assert_eq!(tr(&on, "ru"), "Включено в настройках: \"Bluetooth\"");
        assert_eq!(tr("Switched off in Settings: \"Reset\" (no undo)", "de"), "In den Einstellungen ausgeschaltet: \"Reset\" (nicht rückgängig zu machen)");
        let e = j.undoable();
        assert_eq!(e.len(), 1);
        assert_eq!(e[0].undo, Undo::Ui { restore: undo });
        assert_eq!(e[0].status, EntryStatus::Applied);
    }

    #[test]
    fn spec_lists_this_os_apps() {
        assert_eq!(spec(Os::Windows)["function"]["parameters"]["properties"]["app"]["enum"], json!(["settings", "control_panel", "device_manager"]));
        assert_eq!(spec(Os::MacOs)["function"]["parameters"]["properties"]["app"]["enum"], json!(["system_settings"]));
    }
}
