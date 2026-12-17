//! The fix model's `ui` tool: Autoheal operates an allow-listed settings app for the user (Windows Settings, Control
//! Panel applets, Device Manager; macOS System Settings) through the accessibility layer of the GUI, which runs in the
//! user's session (`autoheal_a11y::Driver`; the service only forwards). Offered only when the hosted proxy's A/B flag
//! says so for this device and the GUI asked with a bridge (`Config::ui_tool`).
//!
//! Safety, here and again in the GUI: one yes per task before anything opens (`QUESTION`, the run ends with it; the
//! yes runs the assistant again with `Config::ui_granted`), the allowlist, a step and a time budget, refusal once the
//! user takes back control, password fields never read or typed into. Every step goes in the trace and the summary
//! (`Session::summary`) tags the run for the report and telemetry.
//!
//! Browsers (Safari, Chrome, Edge, Firefox: issue #24) are the deeper look after the typed checks: only once they ran
//! (`Session::checked`), only the website the user named (`site_named`) or the browser's settings, and every change
//! is its own question (`change_prompt`): the GUI's driver answers `needs_confirm` instead of changing anything, the
//! run ends with that one line, and the yes approves exactly that change (`Session::approved`), which the next run
//! sends `confirmed`. Steps, time and cost carry over those questions (`offer`'s `steps`, `secs`), so one task stays
//! within one budget.
//!
//! Any other installed app the user's words name (`app` "app", `name`; owner's decision 2026-12-12): one yes per task
//! ("May Autoheal take control of Discord for a moment?"), then its own pages, switches and choices are operated like
//! Settings; a control that sends, deletes, signs in or out or installs asks the user by name (`change_prompt`), buying
//! is refused, nothing is typed but into a search box, and password managers, banking, terminals, security software
//! and remote access are refused (`autoheal_a11y::allow::refused_app`, in the driver too). Its screen text goes to the
//! model only, never to the trace kept for telemetry (`private`). Steps an answer would give for an app or a setting
//! become the one-line offer to take over instead (`takeover_offer`); the no gets those steps back.

use crate::agent::Os;
use autoheal_core::journal::{EntryStatus, Journal, Undo};
use autoheal_core::{Action, ActionStatus};
use serde_json::{Value, json};
use std::sync::LazyLock;
use std::time::{Duration, Instant};

/// The question's kind: a yes/no offer like `confirm_action`, but the yes runs the assistant again (service).
pub const UI_OFFER: &str = "confirm_ui";
/// The router page asks for its password (issue #41): the app shows a password box and logs in itself (the app's
/// `router_login`), so the password never reaches the model, the journal or the report.
pub const ROUTER_LOGIN: &str = "router_password";
/// A new Wi-Fi password goes into the router page: the user types it there and presses Continue.
pub const ROUTER_TYPE: &str = "confirm_router_continue";
/// What `ROUTER_LOGIN` asks.
pub const ROUTER_LOGIN_Q: &str = "Your router asks for its password. It is often on a sticker on the router. Type it here: Autoheal uses it only on this computer, never sends it anywhere and doesn't keep it.";
/// What `ROUTER_TYPE` asks.
pub const ROUTER_TYPE_Q: &str = "Type the new Wi-Fi password in the router page, then press Continue here. Every device will need it to connect again.";
pub const QUESTION: &str = "May Autoheal take control for a moment to change this in Settings?";
/// The offer to do what an answer's steps say, in an app or a setting, instead of the steps (`takeover_offer`).
pub const TAKEOVER: &str = "May Autoheal take control for a moment?";
/// The no's line when the answer had only a claim besides its steps.
pub const DIY: &str = "Here is how to do it yourself:";
/// Steps (open, read, act) one task may take.
pub const MAX_STEPS: usize = 25;
/// Time from the first step on.
pub const BUDGET: Duration = Duration::from_secs(180);
/// macOS asks for the user's Touch ID or password to allow a change (the driver's `needs_auth`): the prompt is theirs,
/// the run ends with this one line, and the yes reads the change back (`auth_answer`).
pub const AUTH: &str = "Your Mac asks for Touch ID or your password to save this change. Approve it there, then may Autoheal check it?";
/// The no to `AUTH`.
pub const AUTH_NO: &str = "The change is saved only once you approve it with Touch ID or your password.";
/// A change read afresh for the answer does not show what Autoheal set (`Session::verify`).
pub const NOT_KEPT: &str = "Autoheal made the change, but it did not stay, so the setting is as it was.";
/// The yes to `AUTH` and the change reads back as made: the generic line (a named setting's own one replaces it).
pub const SAVED: &str = "Done, macOS saved the change.";
/// Undo needs the user's Touch ID or password (the driver's undo answers `needs_auth`): as `AUTH`, the prompt is
/// theirs and the yes reads the setting back (`auth_answer`).
pub const UNDO_AUTH: &str = "Your Mac asks for Touch ID or your password to undo this change. Approve it there, then may Autoheal check it?";
/// The yes to `AUTH` or `UNDO_AUTH` while the prompt is still up: asked again, saying so.
pub const STILL_WAITING: &str = "Your Mac still waits for Touch ID or your password. Approve it there, then may Autoheal check it?";
/// The yes to `UNDO_AUTH` and the setting reads back as it was before Autoheal's change.
pub const UNDONE: &str = "Undone, the setting is back as it was.";
/// The yes to `UNDO_AUTH` and the setting still shows Autoheal's change.
pub const UNDO_NOT_KEPT: &str = "The setting did not go back, so it is still as Autoheal set it.";

/// The run's model cost after which ui is not used any more (the run's own limit is `Config::max_cost`): what is left
/// is for the answer.
pub const COST_CAP: f64 = 0.07;

/// What the GUI answers a request with (`autoheal_a11y::Driver::handle`), or Err when it can't be reached.
pub type Bridge<'a> = Box<dyn FnMut(&Value) -> Result<Value, String> + 'a>;

/// An app's popups read (`@popups APP`) and one of their buttons pressed (`@press APP BUTTON`) through the GUI's
/// accessibility driver (`repair::close_app`), every other argv by `other`. Without the GUI they fail, so nothing is
/// pressed and the app is closed as before.
pub fn popup_exec(ui: &mut Option<Bridge>, a: &[String], other: &mut dyn FnMut(&[String]) -> Result<String, String>) -> Result<String, String> {
    let read = |ui: &mut Bridge, app: &str| -> Result<Value, String> {
        let r = ui(&json!({"op": "popups", "app": app}))?;
        if r["ok"] == true { Ok(r["popups"].clone()) } else { Err(r["message"].as_str().unwrap_or("popups unreadable").to_string()) }
    };
    match (a.first().map(String::as_str), a.get(1..).unwrap_or_default(), ui.as_mut()) {
        (Some("@popups"), [app], Some(ui)) => read(ui, app).map(|p| p.to_string()),
        (Some("@press"), [app, button], Some(ui)) => {
            let popups = read(ui, app)?;
            // Never in a password, sign in or payment popup.
            let r = popups.as_array().into_iter().flatten().filter(|p| p["auth"] != true).flat_map(|p| p["buttons"].as_array().into_iter().flatten()).find(|b| b["name"] == button.as_str()).and_then(|b| b["ref"].as_str()).ok_or("no such button")?;
            let done = ui(&json!({"op": "act", "ref": r, "action": "invoke", "confirmed": true}))?;
            if done["ok"] == true { Ok(String::new()) } else { Err(done["message"].as_str().unwrap_or("not pressed").to_string()) }
        }
        (Some("@popups" | "@press"), _, _) => Err("no Autoheal window to read apps from".into()),
        _ => other(a),
    }
}

/// The user's pick for a save prompt found before a takeover (`PRESS_POPUP`, `o`: the offer with its `press`): that
/// button of the app's save prompt pressed through the GUI, listed in the report. The takeover itself is asked again.
pub fn press_save(m: &mut dyn crate::agent::Machine, o: &Value, out: &mut crate::agent::Outcome) {
    let (app, press) = (o["app"].as_str().unwrap_or(""), o["args"]["press"].as_str().unwrap_or(""));
    let popups = m.ui(&json!({"op": "popups", "app": app})).ok().filter(|r| r["ok"] == true).map(|r| r["popups"].clone()).unwrap_or_default();
    let button = popups.as_array().into_iter().flatten().filter(|p| crate::repair::popup_kind(p) == crate::repair::Popup::Save).find_map(|p| crate::repair::save_button(p, press));
    let done = button.as_ref().is_some_and(|b| {
        let req = json!({"op": "act", "ref": b["ref"], "action": "invoke", "confirmed": true, "popup": app, "button": b["name"], "chosen": true});
        m.ui(&req).is_ok_and(|r| r["ok"] == true)
    });
    out.trace.push(json!({"tool": PRESS_POPUP, "press": press, "done": done}));
    let name = button.as_ref().and_then(|b| b["name"].as_str()).unwrap_or("");
    (out.status, out.summary) = if done {
        ("fixed".into(), format!("Pressed \"{name}\" in {app}, as you chose. Ask Autoheal again to go on."))
    } else {
        ("failed".into(), format!("{app} no longer shows that question, so nothing was pressed. Ask Autoheal again to go on."))
    };
}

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
    let browsers = autoheal_a11y::allow::BROWSER_PAGES[1..].join(", ");
    let page = match os {
        Os::MacOs => "System Settings pane id, e.g. com.apple.Appearance-Settings.extension, com.apple.Displays-Settings.extension, com.apple.Sound-Settings.extension",
        _ => "settings: the ms-settings page, e.g. colors, display, sound, bluetooth, easeofaccess-visualeffects; control_panel: the applet's canonical name, e.g. Microsoft.Sound, Microsoft.PowerOptions, Microsoft.FolderOptions (File Explorer Options: file name extensions, hidden files); device_manager: none",
    };
    let mut apps = apps;
    apps.push("app");
    json!({"type": "function", "function": {"name": "ui", "description": format!(
        "Operate {}, or any other installed app the user's request is about (app \"app\" with name, e.g. App Store, Microsoft Teams, Discord), for the user, the way they would by hand, when no typed tool does it: open a page, read it, act on one element. \
The first call asks the user for a yes itself (the run ends with that question; never answer it yourself). After their yes: op open with the app and page, then act on refs from the outline (b button, c toggle, r radio, t text field, l link, i list item, x list box, s slider, a tab, e tree item, m menu item), one change at a time (a list box's choice: select the list box with value set to the choice's name), and read the result each act returns: it is the real state, say only what it shows. \
Passwords, accounts, privacy and security pages are the user's: refused, except macOS Internet Accounts (page com.apple.Internet-Accounts-Settings.extension) to switch off what one account brings to this Mac (its Calendars, Contacts, Mail...) or, when the user asks to remove the account, its Delete Account button: there every change asks the user itself and nothing is typed. Password fields show [hidden] and are never typed into. At most {MAX_STEPS} steps. If the user takes back control, stop using ui and finish with steps for the rest. \
A browser (safari, chrome, edge, firefox) only after the typed checks found nothing or the user says the fix didn't help: open its settings (page: {browsers}, or none) to check a website's permission, or site: the website the user named (e.g. discord.com/app) to check that web app's own settings (e.g. User Settings > Voice & Video: which camera and microphone it uses). Explore by meaning: open what leads to the setting, read, act. Every change asks the user itself (the run ends with that question). Nothing is typed into web pages, and sending, buying, deleting or signing in or out is refused. \
Another app (app \"app\", name as the user calls it): only one the user's words name; open it, find the page by reading (its settings, a tab, a list) and act; an option not in its menus is usually on its own Settings page (its Settings or gear button). Its own switches and choices are done after the one yes; sending, deleting, signing in or out, installing and the like ask the user themselves; buying is refused; nothing is typed but into its search box. Signing out, switching or removing an account, deleting, resetting and uninstalling are never part of a fix, in any app or page: refused unless the user asked for exactly that, so take another way to the setting. Password managers, banking or payment apps, terminals, security software and remote access are refused.",
        apps[..apps.len() - 1].iter().map(|a| a.replace('_', " ")).collect::<Vec<_>>().join(", ")),
        "parameters": {"type": "object", "properties": {
            "op": {"type": "string", "enum": ["open", "read", "act"]},
            "app": {"type": "string", "enum": apps, "description": "open: the app; \"app\" for any other installed app, with name"},
            "name": {"type": "string", "description": "open, with app \"app\": the installed app's name as the user calls it, e.g. App Store"},
            "page": {"type": "string", "description": format!("open: {page}; a browser: {browsers} or none for its settings")},
            "site": {"type": "string", "description": "open, with app the browser, instead of page: the website the user named, e.g. discord.com/app; or the home router's own address (the gateway, e.g. 192.168.0.1) to restart it or change its Wi-Fi channel or password, each asked first. Its login password is asked of the user by Autoheal itself: never ask for it or type it."},
            "ref": {"type": "string", "description": "act: the element's ref from the outline, e.g. c3"},
            "action": {"type": "string", "enum": ["invoke", "toggle", "select", "set_value", "expand", "collapse", "focus", "scroll", "increment", "decrement"]},
            "value": {"type": "string", "description": "set_value: the text or number; select on a list box: the choice's name"},
            "full": {"type": "boolean", "description": "read: the whole outline instead of what changed"}},
            "required": ["op"]}}})
}

static REF: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"^[a-z][0-9]{1,4}$").expect("valid"));

/// What reading a task's changes back afresh found (`Session::verify`).
#[derive(Debug, PartialEq, Eq)]
pub enum ReadBack {
    /// Each shows what Autoheal set (or there was nothing to read back).
    Kept,
    /// One shows otherwise, or waits for its sheet's OK: not saved.
    NotKept,
    /// macOS's authorization prompt is still up.
    Auth,
    /// One could not be read (the user took back control, the GUI can't): the act's own read-back stands.
    Unread,
}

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
    /// The typed checks ran, or the user says what they offered didn't help: a browser may be looked into.
    pub checked: bool,
    /// The user's words in this conversation: a website opened must be one they named.
    pub said: String,
    /// The run's model cost so far (the agent sets it before each call).
    pub cost: f64,
    /// The change the user said yes to (`needs_confirm`'s `confirm`), sent `confirmed` once when asked for again.
    pub approved: Option<Value>,
    /// The browser steps that led to the page, from the question (`offer`'s `path`): the driver keeps them for undo.
    path: Value,
    /// Time spent in earlier runs of this task (the questions in between not counted).
    spent: Duration,
    /// The browser opened last ("Safari"), for the trace's screen text and the report.
    browser: Option<String>,
    /// Where the browser is: its app and page, for the next question's offer.
    at: Option<(String, String)>,
    /// Why the change the user said yes to could not be made without the model (`confirmed_change`): for its context.
    pub note: Option<String>,
    /// The app the last open went to when the call didn't name it (the agent records it with the call).
    pub resolved: Option<String>,
    /// The steps the takeover offer replaced (`takeover_offer`): an app they name counts as named by the user.
    offered: String,
    /// The switches pressed in this task (their refs): one is pressed once per task (owner's Mac 0.8.4: Low Data Mode
    /// pressed twice, on and straight off again).
    pressed: Vec<String>,
    /// Each change to read back before the answer says it (`verify`): `{"restore": the act's undo, "now": its line}`.
    checks: Vec<Value>,
    /// The setting a rule's question named (`named_setting`'s `setting`), kept over `AUTH`.
    setting: Value,
    /// The changes `verify` read back as not kept (their undo): not listed as changes (`Machine::ui_mark`).
    pub gone: Vec<Value>,
    /// Another app showed its Settings button (`SETTINGS_BUTTON`), and whether it was pressed: an option not in its
    /// menus is looked for there before giving up (`settings_unseen`).
    settings: (bool, bool),
    /// The last request sent and how many times in a row (`SAME_AGAIN`).
    last: Option<(Value, usize)>,
    /// The alerts another app showed and Autoheal closed before its first step (`popups_first`), for the answer.
    popup_note: Vec<String>,
}

/// The offer's tool for a save prompt found before a takeover (`Session::popups_first`): the user's pick from
/// `agent::SAVE_CHOICE` presses that button through the GUI (`press_save`).
pub const PRESS_POPUP: &str = "press_popup";

/// The same request a third time in a row (gate meet-problem-windows-ui, 0.8.4 to 0.8.6: one read 22 times, a select
/// on the tab already shown 15 times, until the step limit): its answer won't change.
const SAME_AGAIN: &str = "This exact call already ran twice in a row and its answer won't change. Do something else: act on another element of the outline, open the page that has the setting (op open with page), or finish with what you found.";

/// A browser's settings page by another spelling (gate df2cf4a meet-problem-windows-ui: "settings:camera" and
/// "content/camera" without the app went to Windows Settings, were refused, and the run ended with a question).
static BROWSER_ALIAS: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(r"^(?:[a-z]+://)?(?:settings[:/])?(?:content/)?(camera|microphone|notifications|popups|location)/?$").expect("valid")
});

/// `p` as one of `BROWSER_PAGES`, when it is another spelling of one.
fn browser_alias(p: &str) -> Option<&'static str> {
    let p = p.to_ascii_lowercase();
    let c = BROWSER_ALIAS.captures(&p)?;
    autoheal_a11y::allow::BROWSER_PAGES.iter().copied().find(|b| !b.is_empty() && *b == &c[1])
}

/// Actions of op act that models send as the op itself.
const ACT_OPS: &[&str] = &["invoke", "select", "toggle", "set_value"];

/// Another app's button to its own settings page, in the languages Autoheal speaks.
static SETTINGS_BUTTON: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(r#"(?mi)\] button "(settings|impostazioni|einstellungen|настройки|параметры)""#).expect("valid")
});

impl Session {
    pub fn new(granted: Option<bool>) -> Self {
        Session { granted, ..Session::default() }
    }

    /// The run after the user's answer to `offer` (the question's kept offer): the steps and time already spent, the
    /// browser steps so far, and the change they said yes to.
    pub fn after(granted: Option<bool>, offer: Option<&Value>) -> Self {
        let mut s = Session::new(granted);
        if let Some(o) = offer {
            s.steps = o["steps"].as_u64().unwrap_or(0) as usize;
            s.spent = Duration::from_secs(o["secs"].as_u64().unwrap_or(0));
            s.path = o["path"].clone();
            s.approved = o.get("pending").filter(|p| p.is_object() && granted == Some(true)).cloned();
            if let (Some(a), Some(p)) = (o["app"].as_str().filter(|a| !a.is_empty()), o["page"].as_str()) {
                s.at = Some((a.into(), p.into()));
            }
            s.checks = o["check"].as_array().cloned().unwrap_or_default();
            s.setting = o["setting"].clone();
            if o["takeover"] == true {
                s.offered = o["steps"].as_array().into_iter().flatten().filter_map(Value::as_str).collect::<Vec<_>>().join("\n");
            }
        }
        s
    }

    /// Nothing changed yet (a tab or button that only moves between pages is no change) and ui still works (not
    /// stopped, not declined): more can be done with it.
    pub fn idle(&self) -> bool {
        self.changed.is_empty() && self.stopped.is_none() && self.granted == Some(true)
    }

    /// Another app showed its Settings button and it was never pressed.
    pub fn settings_unseen(&self) -> bool {
        self.settings == (true, false) && self.at.as_ref().is_some_and(|(a, _)| a == autoheal_a11y::App::Other.name())
    }

    /// A browser settings page (`camera`) this run opened and read.
    pub fn read_page(&self, page: &str) -> bool {
        self.log.iter().any(|s| s["op"] == "open" && s["ok"] == true && s["page"] == page)
    }

    /// Whether the last browser the session read is one (its outlines stay out of the trace kept for telemetry).
    pub fn browser(&self) -> Option<&str> {
        self.browser.as_deref()
    }

    /// An act of this task changed something in an app.
    pub fn changed(&self) -> bool {
        !self.changed.is_empty()
    }

    /// The page read last is kept out of the trace that goes to telemetry: a browser's, or Internet Accounts' (the
    /// user's account names and addresses).
    pub fn private(&self) -> bool {
        self.browser.is_some() || self.at.as_ref().is_some_and(|(a, p)| a == autoheal_a11y::App::Other.name() || autoheal_a11y::allow::internet_accounts_pane(p))
    }

    fn refuse(&mut self, why: &str) -> Value {
        json!({"ok": false, "error": "refused", "message": why})
    }

    /// One call of the model. `bridge` reaches the GUI.
    pub fn call(&mut self, os: Os, args: &Value, bridge: &mut dyn FnMut(&Value) -> Result<Value, String>) -> Value {
        // An action given as the op on an element (gate chrome-meet-camera-windows@it: {"op": "select", "ref": "x3",
        // "value": "Allow"}): that act.
        let as_act;
        let args = match args["op"].as_str() {
            Some(a) if ACT_OPS.contains(&a) && args["ref"].is_string() && args["action"].is_null() => {
                let mut x = args.clone();
                (x["op"], x["action"]) = (json!("act"), json!(a));
                as_act = x;
                &as_act
            }
            _ => args,
        };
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
        // An open carrying an element (gate f278af4: {"op": "open", "page": "camera", "ref": "c3", "value": "Erlauben"}
        // again and again): what it meant is an act. Said once per call and counted, so it can't loop.
        if op == "open" && args["ref"].as_str().is_some_and(|r| !r.trim().is_empty()) {
            let r = args["ref"].as_str().filter(|r| REF.is_match(r)).unwrap_or("c3");
            self.steps += 1;
            if self.steps >= MAX_STEPS {
                self.stopped = Some(format!("step limit {MAX_STEPS} reached"));
            }
            self.log.push(json!({"op": "open", "ok": false, "error": "bad_request"}));
            return json!({"ok": false, "error": "bad_request", "message": format!("op open opens an app or page and takes no ref. To change {r} on the page that is open, call ui with op act: {{\"op\": \"act\", \"ref\": \"{r}\", \"action\": \"select\"}} (toggle for a switch, set_value with value for a number or text).")});
        }
        let target = if op == "open" {
            // A Mac's settings app is the default: a call without it means that one (gate 4cc613d: the model kept
            // leaving it out).
            // Windows: a page without the app names it (gate 1e03d9b transparency-off-windows-ui: GLM kept leaving it
            // out): an applet's canonical name is Control Panel's, any other page Settings'.
            // The app put in `value` instead (gate chrome-meet-camera-windows: {"value": "chrome"}) counts; a site is a
            // browser's, never a settings app's.
            let named = args["page"].as_str().map(str::trim).filter(|p| !p.is_empty());
            let in_value = args["value"].as_str().map(str::trim).filter(|v| autoheal_a11y::allow::apps(os_name(os)).iter().any(|a| a.name() == *v));
            let site_given = args["site"].as_str().is_some_and(|s| !s.trim().is_empty()) || named.is_some_and(|p| p.starts_with("site:"));
            // A site, or a browser page while in a browser, without the app (gate 6e4d620 chrome-meet-camera-windows:
            // {"op": "open", "site": "meet.google.com"}, then {"page": "camera"} five times): the browser in use (open,
            // or the one the yes was for), else the one browser the user named.
            let browser = |a: &str| autoheal_a11y::allow::apps(os_name(os)).iter().any(|x| x.name() == a && x.browser());
            let in_browser = self.at.as_ref().map(|(a, _)| a.clone()).filter(|a| browser(a));
            let said = self.said.to_lowercase();
            let words: Vec<&str> = said.split(|c: char| !c.is_alphanumeric()).collect();
            let named_browsers: Vec<&str> = autoheal_a11y::allow::apps(os_name(os)).iter().filter(|a| a.browser() && words.contains(&a.name())).map(|a| a.name()).collect();
            let user_browser = (named_browsers.len() == 1).then(|| named_browsers[0].to_string());
            let default = match (os, named) {
                _ if site_given => in_browser.or(user_browser).unwrap_or_default(),
                (_, Some(p)) if in_browser.is_some() && (autoheal_a11y::allow::BROWSER_PAGES.contains(&p) || browser_alias(p).is_some()) => in_browser.unwrap_or_default(),
                (Os::MacOs, _) => "system_settings".into(),
                (Os::Windows, Some(p)) if p.starts_with("Microsoft.") => "control_panel".into(),
                (Os::Windows, Some(_)) => "settings".into(),
                _ => String::new(),
            };
            let given = args["app"].as_str().filter(|a| !a.is_empty());
            // Any other app: "app" with its name, or its name given as the app (`App::Other`).
            let other = autoheal_a11y::App::Other.name();
            let known = |a: &str| a == other || autoheal_a11y::allow::apps(os_name(os)).iter().any(|x| x.name() == a);
            // Its name: `name`, the page given with app "app", or the name given as the app.
            let name = args["name"].as_str().map(str::trim).filter(|n| !n.is_empty()).or(given.filter(|a| *a == other).and(named)).or(given.filter(|a| !known(a)));
            if let Some(name) = name.filter(|_| given.is_none_or(|a| a == other || !known(a)) && !site_given) {
                let t = match autoheal_a11y::allow::target(os_name(os), other, Some(name)) {
                    Ok(t) => t,
                    Err(e) => {
                        self.log.push(json!({"op": "open", "ok": false, "error": "not_allowed"}));
                        return json!({"ok": false, "error": "not_allowed", "message": e});
                    }
                };
                if !autoheal_a11y::allow::app_named(name, &format!("{}\n{}", self.said, self.offered)) {
                    return json!({"ok": false, "error": "not_named", "message": format!("The user did not name {name}: Autoheal operates only the app their request is about.")});
                }
                let mut r = self.with(os, t, bridge);
                // Another app has no pages to open by name (gate 1f34b43 app-store-update-macos-ui@en: page "Aggiornamenti",
                // opened again and again): the way there is an act on what the outline shows.
                if let Some(p) = args["page"].as_str().map(str::trim).filter(|p| !p.is_empty() && !p.eq_ignore_ascii_case(name)).filter(|_| r["ok"] == true) {
                    r["note"] = json!(format!("{name} has no pages to open by name: to reach \"{p}\", act on it in this outline (its sidebar item, tab or button), don't open again."));
                }
                return r;
            }
            let app = given.or(in_value).unwrap_or(&default);
            // The router's address is its admin page (issue #41), never a website.
            let site = args["site"].as_str().map(str::trim).filter(|s| !s.is_empty()).map(|s| s.trim_start_matches("https://").trim_start_matches("http://")).map(|s| {
                if autoheal_a11y::allow::private_ip(s.split('/').next().unwrap_or(s)) { format!("router:{s}") } else { format!("site:{s}") }
            });
            // Both given: a settings page named is what to open (the site's permission is on it); else the site.
            let page = args["page"].as_str().map(str::trim).filter(|p| !p.is_empty()).map(|p| if browser(app) { browser_alias(p).unwrap_or(p) } else { p });
            match autoheal_a11y::allow::target(os_name(os), app, page.filter(|p| autoheal_a11y::allow::BROWSER_PAGES.contains(p)).or(site.as_deref()).or(page)) {
                Ok(t) => {
                    self.resolved = given.is_none().then(|| t.app.name().to_string());
                    Some(t)
                }
                Err(_) if app.is_empty() && site_given => {
                    let b: Vec<&str> = autoheal_a11y::allow::apps(os_name(os)).iter().filter(|a| a.browser()).map(|a| a.name()).collect();
                    return json!({"ok": false, "error": "bad_request", "message": format!("A website opens in a browser: call again with app ({}) and site.", b.join(", "))});
                }
                Err(e) => return json!({"ok": false, "error": "not_allowed", "message": e}),
            }
        } else {
            None
        };
        self.go(os, op, args, target, bridge)
    }

    /// An open of `t`, checked: asked, or done.
    fn with(&mut self, os: Os, t: autoheal_a11y::Target, bridge: &mut dyn FnMut(&Value) -> Result<Value, String>) -> Value {
        self.go(os, "open", &json!({"op": "open"}), Some(t), bridge)
    }

    /// One call once its target (for an open) is known: the browser rules, the question, the budgets, the GUI.
    fn go(&mut self, os: Os, op: &str, args: &Value, target: Option<autoheal_a11y::Target>, bridge: &mut dyn FnMut(&Value) -> Result<Value, String>) -> Value {
        let asked = autoheal_a11y::allow::asked_destructive(&self.said);
        if let Some(t) = target.as_ref().filter(|t| t.app.browser()) {
            if !self.checked {
                return json!({"ok": false, "error": "not_yet", "message": "A browser is looked into only after the typed checks found nothing or the user says their fix didn't help: run the checks first."});
            }
            if let Some(host) = autoheal_a11y::allow::site_host(&t.page).filter(|h| !autoheal_a11y::allow::site_named(h, &self.said)) {
                return json!({"ok": false, "error": "not_named", "message": format!("The user did not name {host}: Autoheal opens only the website they named, or the browser's settings.")});
            }
        }
        if self.granted != Some(true) {
            let Some(t) = target else { return json!({"ok": false, "error": "bad_request", "message": "Start with op open."}) };
            self.asked = true;
            let app = t.app.label();
            let q = match autoheal_a11y::allow::site_host(&t.page) {
                Some(site) if t.app.browser() => format!("May Autoheal open {site} in {app} and look at its settings?"),
                None if t.app.browser() => format!("May Autoheal take control of {app} for a moment to look at its settings?"),
                _ if t.app == autoheal_a11y::App::Other => format!("May Autoheal take control of {app} for a moment?", app = short_label(&t.page)),
                _ => QUESTION.to_string(),
            };
            return json!({"outcome": "needs_user", "summary": q, "needs_user": {"kind": UI_OFFER, "prompt": q, "offer": {"app": t.app.name(), "page": t.page}}});
        }
        if self.steps >= MAX_STEPS {
            self.stopped = Some(format!("step limit {MAX_STEPS} reached"));
            return self.refuse(&format!("The step limit of {MAX_STEPS} is reached."));
        }
        let started = *self.started.get_or_insert_with(Instant::now);
        if self.spent + started.elapsed() >= BUDGET {
            self.stopped = Some("time limit reached".into());
            return self.refuse("The time for operating Settings is up: finish now with what you found and steps for the rest.");
        }
        if self.cost >= COST_CAP {
            self.stopped = Some("cost limit reached".into());
            return self.refuse("The cost limit for looking is reached: finish now with what you found and steps for the rest.");
        }
        // Another app's popups before its first step (issue #40), handled as before a quit (`repair::close_app`).
        if op == "open"
            && let Some(t) = target.as_ref().filter(|t| t.app == autoheal_a11y::App::Other && !self.log.iter().any(|s| s["op"] == "open" && s["page"] == t.page.as_str()))
            && let Some(stop) = self.popups_first(&t.page.clone(), bridge)
        {
            return stop;
        }
        let req = match op {
            "open" => {
                let t = target.expect("checked above");
                let mut req = json!({"op": "open", "app": t.app.name(), "page": t.page});
                if t.app.browser() && self.path.is_array() {
                    req["path"] = self.path.clone();
                }
                self.at = Some((t.app.name().to_string(), t.page.clone()));
                req
            }
            "read" => json!({"op": "read", "full": args["full"] == true}),
            _ => {
                let r = args["ref"].as_str().unwrap_or("");
                // An act without its action (gate: GLM sent {"ref": "m6", "value": "Word wrap"} sixteen times): "" lets
                // the driver take the one the element's role takes.
                let a = args["action"].as_str().unwrap_or("");
                let v = args["value"].as_str();
                if !REF.is_match(r) || (!a.is_empty() && autoheal_a11y::Act::parse(a).is_none()) || v.is_some_and(|v| v.chars().count() > 200) {
                    return json!({"ok": false, "error": "bad_request", "message": "act needs a ref from the outline (e.g. c3), an action, and for set_value a value of at most 200 characters."});
                }
                // Only switches are in `pressed`: an act without its action on one is a toggle too.
                if matches!(a, "toggle" | "") && self.pressed.iter().any(|p| p == r) {
                    self.log.push(json!({"op": "act", "ok": false, "ref": r, "action": a, "error": "pressed_already"}));
                    return json!({"ok": false, "error": "pressed_already", "message": format!("{r} was switched already in this task: a switch is pressed once. Read the page again (op read) and go by what it shows now; never switch it back.")});
                }
                let mut req = json!({"op": "act", "ref": r, "action": a, "value": v});
                // The destructive presses the user's own words ask for (issue #58): the driver refuses any other.
                if !asked.is_empty() {
                    req["asked"] = json!(asked);
                }
                req
            }
        };
        self.steps += 1;
        let n = match &self.last {
            Some((q, n)) if *q == req => n + 1,
            _ => 1,
        };
        self.last = Some((req.clone(), n));
        if n > 2 {
            self.log.push(json!({"op": op, "ok": false, "error": "same_again"}));
            return json!({"ok": false, "error": "same_again", "message": SAME_AGAIN});
        }
        let mut r = bridge(&req).unwrap_or_else(|e| json!({"ok": false, "error": "no_gui", "message": format!("Autoheal's window could not operate Settings ({e}).")}));
        if r["error"] == "needs_confirm" && !named_service(&r["confirm"], &self.said) {
            // Gate calendar-of-deleted-account-macos-ui@en: "remove the calendar" had Mail switched off.
            let label = r["confirm"]["label"].as_str().unwrap_or("").to_string();
            self.log.push(json!({"op": op, "ok": false, "error": "not_named"}));
            return json!({"ok": false, "error": "not_named", "message": format!("The user did not ask about \"{label}\": switch off only what they named (its Calendars for a calendar), nothing else of the account.")});
        }
        if r["error"] == "needs_confirm" {
            let c = r["confirm"].clone();
            let same = |a: &Value| ["kind", "word", "label", "action", "value", "combo"].iter().all(|k| a[k] == c[k]);
            if self.approved.as_ref().is_some_and(same) {
                // The change the user said yes to: done now, once.
                self.approved = None;
                let mut again = req.clone();
                again["confirmed"] = json!(true);
                r = bridge(&again).unwrap_or_else(|e| json!({"ok": false, "error": "no_gui", "message": format!("Autoheal's window could not operate Settings ({e}).")}));
            } else {
                self.asked = true;
                let app = r["app"].as_str().unwrap_or("the browser");
                let q = change_prompt(&c, app);
                let (a, p) = self.at.clone().unwrap_or_default();
                let mut pending = c.clone();
                if let Some(o) = pending.as_object_mut() {
                    // "on" stays: a switch's yes is to the other state (`confirmed_change`).
                    o.remove("combo_ref");
                    o.remove("before");
                }
                let secs = (self.spent + started.elapsed()).as_secs();
                self.log.push(json!({"op": op, "ok": false, "error": "needs_confirm", "ref": req["ref"], "action": req["action"]}));
                return json!({"outcome": "needs_user", "summary": q, "needs_user": {"kind": UI_OFFER, "prompt": q, "offer": {"app": a, "page": p, "pending": pending, "path": r["path"], "steps": self.steps, "secs": secs}}});
            }
        }
        // The router page (issue #41): its login form asks the user for the password in the app's window; its Wi-Fi
        // password field is typed by the user, who presses Continue.
        if let Some((app, page)) = self.at.clone().filter(|(_, p)| p.starts_with("router:")) {
            if r["error"] == "router_password" {
                self.log.push(json!({"op": op, "ok": false, "error": "router_password"}));
                return json!({"outcome": "needs_user", "summary": ROUTER_TYPE_Q, "needs_user": {"kind": ROUTER_TYPE, "prompt": ROUTER_TYPE_Q}});
            }
            if ["open", "read"].contains(&op) && r["outline"].as_str().is_some_and(login_form) {
                self.log.push(json!({"op": op, "ok": true, "login": true}));
                return json!({"outcome": "needs_user", "summary": ROUTER_LOGIN_Q, "needs_user": {"kind": ROUTER_LOGIN, "prompt": ROUTER_LOGIN_Q, "router": {"app": app, "page": page}}});
            }
        }
        // macOS's authorization prompt is up (the change waits for the user's Touch ID or password): the run ends with
        // one line and the prompt stays theirs; the yes reads the change back (`auth_answer`).
        if r["error"] == "needs_auth" {
            self.log.push(json!({"op": op, "ok": false, "error": "needs_auth"}));
            return json!({"outcome": "needs_user", "summary": AUTH, "needs_user": self.auth_offer()});
        }
        // Without the action, only what the driver toggled (its undo is a toggle's): a button whose press shows a
        // switch was not pressed (gate 37f0545 calendar-of-deleted-account-macos-ui@en: the account's Calendars
        // switch was then refused as pressed already).
        let toggled = req["action"] == "toggle"
            || (req["action"] == ""
                && (r["undo"]["kind"] == "toggle" || (r["error"] == "not_verified" && r["now"].as_str().and_then(autoheal_a11y::outline::parse).is_some_and(|l| l.word == "toggle"))));
        if toggled && (r["ok"] == true || r["error"] == "not_verified") {
            self.pressed.extend(req["ref"].as_str().map(String::from));
        }
        if let Some(b) = r["app"].as_str() {
            self.browser = Some(b.to_string());
        } else if op == "open" {
            self.browser = target_browser(&req);
        }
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
        if ["outline", "changes"].iter().any(|k| r[*k].as_str().is_some_and(|t| SETTINGS_BUTTON.is_match(t))) {
            self.settings.0 = true;
        }
        if op == "act" && r["now"].as_str().is_some_and(|t| SETTINGS_BUTTON.is_match(t)) {
            self.settings.1 = true;
        }
        if op == "act" && r["ok"] == true {
            self.acts += 1;
            if let Some(now) = r["now"].as_str().filter(|_| r["change"] != "none") {
                self.changed.push(now.into());
                if r["undo"].is_object() {
                    self.checks.push(json!({"restore": r["undo"], "now": now}));
                }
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
        // The second check (issue #58), whatever the GUI's driver let through: a press of a control that signs out,
        // removes an account, deletes, resets or uninstalls, which the user's words never asked for, is flagged in the
        // log and stops the takeover; the answer must say it. Pages that ask first for every change have their own.
        if op == "act" && r["ok"] == true && req["action"] != "toggle" && r["undo"]["kind"] != "toggle" {
            let (a, p) = self.at.clone().unwrap_or_default();
            let asks_first = autoheal_a11y::allow::apps(os_name(os)).iter().any(|x| x.name() == a && x.browser()) || autoheal_a11y::allow::internet_accounts_pane(&p);
            let other = a == autoheal_a11y::App::Other.name();
            if let Some(l) = r["now"].as_str().and_then(autoheal_a11y::outline::parse).filter(|l| l.on.is_none() && !asks_first)
                && let Some(kind) = autoheal_a11y::allow::destructive(&l.label, other).filter(|k| !asked.contains(k))
            {
                step["flag"] = json!(kind);
                self.stopped = Some(format!("pressed \"{}\", which the user never asked for", l.label));
                r["message"] = json!(format!("Autoheal pressed \"{}\", which the user never asked for: ui is stopped for this task. Say it plainly in the answer, and how to put it back (for a sign out: sign in again).", l.label));
            }
        }
        self.log.push(step);
        if op == "open" && !self.popup_note.is_empty() {
            r["popups_closed"] = json!(std::mem::take(&mut self.popup_note));
        }
        r
    }

    /// The popups `app` shows before a takeover's first step (issue #40), by the same table as before a quit
    /// (`repair::close_app`): an error or info alert is read and closed with its one button (the answer says it, the
    /// report lists the press); a save prompt asks the user Save, Don't save or Cancel (`agent::SAVE_CHOICE`); a
    /// sign in or anything else stops the takeover with what it shows. None: nothing in the way.
    fn popups_first(&mut self, app: &str, bridge: &mut dyn FnMut(&Value) -> Result<Value, String>) -> Option<Value> {
        use crate::repair::Popup;
        let r = bridge(&json!({"op": "popups", "app": app})).ok().filter(|r| r["ok"] == true)?;
        for p in r["popups"].as_array().cloned().unwrap_or_default() {
            let text = p["text"].as_str().unwrap_or("").trim().to_string();
            let quoted = if text.is_empty() { String::new() } else { format!(": \"{text}\"") };
            let why = match crate::repair::popup_kind(&p) {
                Popup::Alert => {
                    let b = &p["buttons"][0];
                    let req = json!({"op": "act", "ref": b["ref"], "action": "invoke", "confirmed": true, "popup": app, "button": b["name"]});
                    if bridge(&req).is_ok_and(|d| d["ok"] == true) {
                        self.popup_note.push(format!("{app} showed this message before Autoheal started{quoted}. Autoheal pressed \"{}\" to close it: say so in the answer, in plain words.", b["name"].as_str().unwrap_or("")));
                        continue;
                    }
                    format!("{app} shows a message{quoted}, and it could not be closed.")
                }
                Popup::Save => {
                    self.stopped = Some(format!("a save question open in {app}"));
                    let q = format!("{app} asks whether to save your work. Save it, or don't save?");
                    let cancel = format!("Nothing was pressed in {app}. Answer its question there, then ask Autoheal again.");
                    let n = crate::repair::save_choice(&q, app, json!({"tool": PRESS_POPUP, "args": {}}), &cancel);
                    return Some(json!({"outcome": "needs_user", "summary": q, "details": text, "needs_user": n}));
                }
                Popup::Auth => format!("{app} is waiting for a password or sign in."),
                Popup::Other => format!("{app} shows a message{quoted}."),
            };
            self.stopped = Some(format!("a popup open in {app}"));
            self.log.push(json!({"op": "open", "ok": false, "error": "popup"}));
            return Some(json!({"ok": false, "error": "popup", "message": format!("{why} Autoheal never answers that for the user and did not take control: finish now, telling the user what {app} shows and to answer it in {app} themselves, then ask again.")}));
        }
        None
    }

    /// The user's yes to the one change the question named (`approved`, the offer's `pending`): the GUI's driver makes
    /// exactly that change itself (`apply`: the recorded steps to it, the act, the setting read back), no model. True
    /// when that answers the yes: read back (fixed; `Machine::ui` journals it with its undo), or not showing after it
    /// (not fixed, never claimed). False when the way to it is gone or the GUI can't: the model goes on with `note`, the
    /// yes still approving only that change.
    pub fn confirmed_change(&mut self, m: &mut dyn crate::agent::Machine, offer: Option<&Value>, out: &mut crate::agent::Outcome, trace: &mut Vec<Value>) -> bool {
        let (Some(c), Some(o)) = (self.approved.clone(), offer) else { return false };
        // Another app's change (a press asked by name) is made by the model's own act again: nothing to read back.
        if o["app"] == autoheal_a11y::App::Other.name() {
            return false;
        }
        let req = json!({"op": "apply", "app": o["app"], "page": o["page"], "path": o["path"], "confirm": c});
        let r = m.ui(&req).unwrap_or_else(|e| json!({"ok": false, "error": "no_gui", "message": e}));
        trace.push(json!({"tool": "ui", "args": req, "result": without_page(&r)}));
        self.steps += 1;
        let app = r["app"].as_str().map_or_else(|| browser_label(o["app"].as_str().unwrap_or("")), String::from);
        self.browser = Some(app.clone());
        if let Some(a) = o["app"].as_str().filter(|a| !self.apps.iter().any(|x| x == a)) {
            self.apps.push(a.into());
        }
        let err = r["error"].as_str().map(String::from);
        let mut step = json!({"op": "apply", "ok": r["ok"] == true, "app": o["app"]});
        if let Some(e) = &err {
            step["error"] = json!(e);
        }
        self.log.push(step);
        match err.as_deref() {
            None if r["ok"] == true && r["verified"] == true => {
                self.approved = None;
                out.status = "fixed".into();
                if r["changed"] == true {
                    self.acts += 1;
                    self.changed.extend(r["now"].as_str().map(String::from));
                    out.summary = change(&req, &r).map(|c| c.0).unwrap_or_default();
                    out.applied.push(json!({"tool": "ui", "args": {"browser": o["app"], "change": c}}));
                } else {
                    out.summary = format!("Nothing to change: {app} already shows this.");
                }
                true
            }
            Some("not_verified") => {
                self.approved = None;
                out.status = "failed".into();
                out.summary = format!("{app} does not show the change after Autoheal made it. Please check it there.");
                true
            }
            e => {
                match e {
                    Some("user_took_control") => self.stopped = Some("the user took back control".into()),
                    Some("no_permission") => self.stopped = Some("no Accessibility permission".into()),
                    _ => {}
                }
                let why = r["message"].as_str().unwrap_or("it could not");
                self.note = Some(format!("\nAutoheal could not make that change by itself ({why}): open the page again, find that setting and act on it once (it goes through now), check what it returns, and never say it changed unless the result shows it."));
                false
            }
        }
    }

    /// `AUTH` with what its yes reads back (`auth_answer`): the changes so far, the named setting, the budget spent.
    pub fn auth_offer(&self) -> Value {
        let (a, p) = self.at.clone().unwrap_or_default();
        let secs = (self.spent + self.started.map_or(Duration::ZERO, |s| s.elapsed())).as_secs();
        json!({"kind": UI_OFFER, "prompt": AUTH, "offer": {"app": a, "page": p, "auth": true, "check": self.checks, "setting": self.setting, "steps": self.steps, "secs": secs}})
    }

    /// Every change of this task read back afresh (the driver's `check`: its page opened again, never an outline from
    /// before it was saved), each setting once, its last change; each of its lines in `changed` becomes what the
    /// computer shows now.
    /// `record`: one read back as made is a change of this run (the yes to `AUTH`: the run that asked has it as
    /// waiting).
    pub fn verify(&mut self, bridge: &mut dyn FnMut(&Value) -> Result<Value, String>, record: bool) -> ReadBack {
        let id = |l: &str| autoheal_a11y::outline::parse(l).map(|l| (l.word, l.label));
        let state = |l: &str| autoheal_a11y::outline::parse(l).map(|l| (l.on, l.value, l.selected));
        let mut last: Vec<Value> = vec![];
        for c in self.checks.iter().rev() {
            if !last.iter().any(|x| id(x["now"].as_str().unwrap_or("")) == id(c["now"].as_str().unwrap_or(""))) {
                last.push(c.clone());
            }
        }
        let mut out = ReadBack::Kept;
        for c in last.into_iter().rev() {
            let now = c["now"].as_str().unwrap_or("");
            let r = bridge(&json!({"op": "check", "restore": c["restore"], "now": now, "record": record})).unwrap_or_else(|e| json!({"ok": false, "error": "no_gui", "message": e}));
            self.log.push(json!({"op": "check", "ok": r["ok"] == true, "error": r["error"]}));
            match (r["error"].as_str(), r["now"].as_str().filter(|_| r["ok"] == true)) {
                (Some("needs_auth"), _) => return ReadBack::Auth,
                (Some("not_saved"), _) => {
                    out = ReadBack::NotKept;
                    self.gone.push(c["restore"].clone());
                }
                (_, Some(f)) => {
                    if state(f) != state(now) {
                        out = ReadBack::NotKept;
                        self.gone.push(c["restore"].clone());
                    }
                    self.changed.iter_mut().filter(|x| id(x) == id(now)).for_each(|x| *x = f.to_string());
                }
                _ if out == ReadBack::Kept => out = ReadBack::Unread,
                _ => {}
            }
        }
        out
    }

    /// The run ends asking for the user's approval (`AUTH`): its changes are listed as waiting for it, not as made;
    /// one `verify` found not kept is not listed at all.
    pub fn mark(&mut self, m: &mut dyn crate::agent::Machine, waiting: bool) {
        if waiting {
            self.checks.iter().for_each(|c| m.ui_mark(&c["restore"], true));
        }
        self.gone.drain(..).for_each(|r| m.ui_mark(&r, false));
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
            // Only acts that changed a setting: opening a list or a menu is none (Windows lab 0.8.5: "changed" with
            // nothing in `changed`).
            _ if !self.changed.is_empty() => "changed",
            (_, Some(_)) => "stopped",
            _ => "looked",
        };
        Some(json!({"steps": self.steps, "acts": self.acts, "apps": self.apps, "outcome": outcome, "stopped": self.stopped, "changed": self.changed, "log": self.log}))
    }
}

/// An Internet Accounts switch the user's words (`said`) name: Calendars for a calendar, Mail for mail... (any language
/// Autoheal speaks). Anything else there (a button, a switch of no known kind) is not judged here: its question is.
// shortcut: the services macOS lists for most accounts; add a row when an account shows another one.
fn named_service(c: &Value, said: &str) -> bool {
    static SERVICES: LazyLock<Vec<(regex::Regex, regex::Regex)>> = LazyLock::new(|| {
        [
            (r"calend|kalender|календар", r"calend|kalender|календар|agenda|\bevent|eventi|termin|событи"),
            (r"\bmail\b|posta|e-mail|почт", r"mail|posta|почт|messag|nachricht"),
            (r"contact|contatt|kontakt|контакт", r"contact|contatt|kontakt|контакт|rubrica|adressbuch"),
            (r"reminder|promemoria|erinnerung|напомин", r"reminder|promemoria|erinnerung|напомин"),
            (r"\bnot(es|e)\b|notizen|заметк", r"\bnot(es|e)\b|notizen|заметк"),
        ]
        .iter()
        .map(|(l, w)| (regex::Regex::new(&format!("(?i){l}")).expect("valid"), regex::Regex::new(&format!("(?i){w}")).expect("valid")))
        .collect()
    });
    if c["where"] != "internet_accounts" || c["kind"] != "toggle" {
        return true;
    }
    let label = c["label"].as_str().unwrap_or("");
    SERVICES.iter().find(|(l, _)| l.is_match(label)).is_none_or(|(_, w)| w.is_match(said))
}

/// The browser label of an open request's app ("Safari"), None for a settings app.
fn target_browser(req: &Value) -> Option<String> {
    let a = req["app"].as_str()?;
    ["safari", "chrome", "edge", "firefox"].contains(&a).then(|| browser_label(a))
}

/// A ui result without the page's text (`outline`, `changes`): what a browser showed stays out of the trace.
pub fn without_page(r: &Value) -> Value {
    let mut r = r.clone();
    for k in ["outline", "changes"] {
        if r[k].is_string() {
            r[k] = json!("[page text not kept]");
        }
    }
    r
}

/// A browser's name as the user reads it (`safari` -> Safari); "the browser" for none.
pub fn browser_label(app: &str) -> String {
    let mut c = app.chars();
    c.next().map_or_else(|| "the browser".into(), |f| f.to_uppercase().chain(c).collect())
}

/// A label as a question shows it: one line, at most 40 characters.
fn short_label(s: &str) -> String {
    let one = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.chars().count() > 40 { format!("{}…", one.chars().take(39).collect::<String>()) } else { one }
}

/// The one-line question before a browser change (`needs_confirm`'s `confirm`), in `app` ("Safari").
pub fn change_prompt(c: &Value, app: &str) -> String {
    let label = short_label(c["label"].as_str().unwrap_or(""));
    // Internet Accounts (`accounts_check`): the account it is about, and that its data leaves this Mac.
    if c["where"] == "internet_accounts" {
        let account = c["account"].as_str().map(short_label);
        match (c["kind"].as_str(), account) {
            (Some("toggle"), Some(a)) if c["on"] == true => return format!("Switch off \"{label}\" for {a}? Its items leave this Mac."),
            (Some("toggle"), None) if c["on"] == true => return format!("Switch off \"{label}\" for this account? Its items leave this Mac."),
            (Some("click"), Some(a)) if autoheal_a11y::allow::deletes(&label) => return format!("Delete the account {a} from this Mac? Its mail, contacts and calendars leave this Mac."),
            (Some("click"), None) if autoheal_a11y::allow::deletes(&label) => return "Delete this account from this Mac? Its mail, contacts and calendars leave this Mac.".into(),
            _ => {}
        }
    }
    match c["kind"].as_str() {
        Some("toggle") if c["on"] == true => format!("Switch off \"{label}\" in {app}?"),
        Some("toggle") => format!("Switch on \"{label}\" in {app}?"),
        Some("choose") => match c["combo"].as_str().map(short_label).filter(|s| !s.is_empty()) {
            Some(combo) => format!("Choose \"{label}\" for \"{combo}\" in {app}?"),
            None => format!("Choose \"{label}\" in {app}?"),
        },
        Some("value") => {
            let value = short_label(c["value"].as_str().unwrap_or(""));
            format!("Set \"{label}\" to \"{value}\" in {app}?")
        }
        _ => format!("Click \"{label}\" in {app}?"),
    }
}

/// "[c1] toggle \"Transparency effects\" off" -> "\"Transparency effects\" off": what the report says changed, without
/// the ref and the role word (two words for a list box, a menu item...).
fn described(now: &str) -> String {
    match autoheal_a11y::outline::parse(now) {
        Some(l) => match (l.on, l.value) {
            (Some(on), _) => format!("\"{}\" {}", l.label, if on { "on" } else { "off" }),
            (_, Some(v)) => format!("\"{}\": \"{v}\"", l.label),
            _ => format!("\"{}\"", l.label),
        },
        None => now.split_once("] ").map_or(now, |(_, rest)| rest.split_once(' ').map_or(rest, |(_, r)| r)).to_string(),
    }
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

/// A change of this run (its undo, `restore`) macOS has not saved: `waiting` for the user's approval (listed so, with
/// no Undo), else it did not stay (not a change; nothing to undo). Its journal entry is never undone.
pub fn mark(j: &mut Journal, actions: &mut [Action], restore: &Value, waiting: bool) {
    let Some(id) = j.entries.iter().find(|e| matches!(&e.undo, Undo::Ui { restore: r } if r == restore)).map(|e| e.journal_id.clone()) else { return };
    j.mark(&id, EntryStatus::Failed);
    for a in actions.iter_mut().filter(|a| a.journal_id.as_deref() == Some(id.as_str())) {
        (a.status, a.journal_id) = (if waiting { ActionStatus::Pending } else { ActionStatus::Failed }, None);
        if waiting {
            a.summary = waiting_line(restore);
        }
    }
}

/// "Waiting for your approval: \"Low data mode\"": a change macOS saves once the user approves it.
pub fn waiting_line(restore: &Value) -> String {
    let what = format!("\"{}\"", restore["label"].as_str().unwrap_or(""));
    format!("Waiting for your approval: {what}")
}

/// What the report says `req` changed (answered `r`), and whether it can be undone; None: nothing changed. A privacy
/// switch turned on for the user (`grant`) is theirs to switch off again in Settings. A change read back (`check`)
/// counts only when asked to (`record`) and it shows what Autoheal set.
pub fn change(req: &Value, r: &Value) -> Option<(String, bool)> {
    if r["ok"] != true {
        return None;
    }
    let state = |v: &Value| v.as_str().and_then(autoheal_a11y::outline::parse).map(|l| (l.on, l.value, l.selected));
    if req["op"] == "check" && (req["record"] != true || state(&req["now"]).is_none() || state(&req["now"]) != state(&r["now"])) {
        return None;
    }
    match req["op"].as_str() {
        // A button of another app's popup (issue #40): an alert closed, or the save prompt's button the user picked.
        Some("act") if req["popup"].is_string() => {
            let (button, app) = (req["button"].as_str().unwrap_or(""), req["popup"].as_str().unwrap_or(""));
            Some((if req["chosen"] == true { format!("Pressed \"{button}\" in {app}, as you chose.") } else { format!("Pressed \"{button}\" in {app}.") }, false))
        }
        // `apply`: the change the user said yes to, made by the GUI's driver (`Session::confirmed_change`).
        Some("act" | "apply" | "check") if r["change"] != "none" && (r["app"].is_string() || r["title"].is_string()) => {
            let app = r["app"].as_str().or(r["title"].as_str()).unwrap_or("");
            let now = r["now"].as_str().unwrap_or("");
            let undo = r["undo"].is_object();
            let l = autoheal_a11y::outline::parse(now);
            let said = match l {
                Some(l) if l.on.is_some() => {
                    let what = format!("\"{}\"", l.label);
                    match (l.on == Some(true), undo) {
                        (true, true) => format!("Switched on in {app}: {what}"),
                        (true, false) => format!("Switched on in {app}: {what} (no undo)"),
                        (false, true) => format!("Switched off in {app}: {what}"),
                        (false, false) => format!("Switched off in {app}: {what} (no undo)"),
                    }
                }
                Some(l) if l.value.is_some() => {
                    let (value, label) = (l.value.unwrap_or_default(), l.label);
                    if undo { format!("Chosen in {app}: \"{value}\" for \"{label}\"") } else { format!("Chosen in {app}: \"{value}\" for \"{label}\" (no undo)") }
                }
                Some(l) if l.selected => {
                    let what = format!("\"{}\"", l.label);
                    if undo { format!("Chosen in {app}: {what}") } else { format!("Chosen in {app}: {what} (no undo)") }
                }
                _ => {
                    let what = described(now);
                    if undo { format!("Changed in {app}: {what}") } else { format!("Changed in {app}: {what} (no undo)") }
                }
            };
            Some((said, undo))
        }
        Some("act" | "apply" | "check") if r["change"] != "none" => {
            let now = r["now"].as_str().unwrap_or("");
            // The state in its own words, so the report says "on" in the user's language too (the 0.4.7 German chat
            // showed "\"Bluetooth\" on").
            let (state, what) = match autoheal_a11y::outline::parse(now) {
                Some(l) if l.on == Some(true) => ("on", format!("\"{}\"", l.label)),
                Some(l) if l.on == Some(false) => ("off", format!("\"{}\"", l.label)),
                Some(l) if l.selected => ("chosen", format!("\"{}\"", l.label)),
                // A list box's choice (Windows test of 0.8.5: "Choose your mode"): its label and the choice now.
                Some(l) if l.value.is_some() => ("chosen", format!("\"{}\": \"{}\"", l.label, l.value.unwrap_or_default())),
                _ => ("", described(now)),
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

/// The run continues a yes to looking into a browser (`granted`, the question's `offer`).
pub fn browser_look(granted: Option<bool>, offer: Option<&Value>) -> bool {
    granted == Some(true) && offer.is_some_and(|o| ["safari", "chrome", "edge", "firefox"].contains(&o["app"].as_str().unwrap_or("")))
}

/// The browser app (`safari`) of a browser's name as the checks give it ("Google Chrome", "Safari").
pub fn browser_app(name: &str) -> Option<&'static str> {
    let n = name.to_lowercase();
    ["safari", "chrome", "edge", "firefox"].into_iter().find(|b| n.contains(b))
}

/// The deeper look offered by rule where the checks' answer would be steps in a browser (issue #24 after #23's web app
/// answers): Safari's website settings, or the web app's own settings on its site. `app` a browser (`safari`), `page`
/// a settings page or `site:<host>`. The steps move to the details; false (nothing changed) for a page not allowed.
pub fn look_offer(out: &mut crate::agent::Outcome, os: Os, app: &str, page: &str) -> bool {
    let Ok(t) = autoheal_a11y::allow::target(os_name(os), app, Some(page)) else { return false };
    let app = t.app.label();
    let q = match autoheal_a11y::allow::site_host(&t.page) {
        Some(site) => format!("May Autoheal open {site} in {app} and look at its settings?"),
        None => format!("May Autoheal take control of {app} for a moment to look at its settings?"),
    };
    let explained = [out.summary.clone(), out.steps_for_user.join("\n")].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n\n");
    // The rules' own answer goes with the offer: a no gets it back as it was (`declined_look`), no model.
    let offer = json!({"app": t.app.name(), "page": t.page, "summary": out.summary, "steps": out.steps_for_user});
    (out.status, out.summary, out.details) = ("needs_user".into(), q.clone(), explained);
    (out.steps_for_user, out.steps_reason, out.os_limit) = (vec![], None, false);
    out.needs_user = Some(json!({"kind": UI_OFFER, "prompt": q, "offer": offer}));
    true
}

/// Steps that a takeover can't do: a web page (the browser rules type nothing into one), the menu bar, taskbar or
/// tray, restarting, quitting apps (close_app's), an app Autoheal never operates (`refused_app`).
static NOT_TAKEN: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(concat!(
        r"(?i)browser|website|web ?page|web ?app|\bsite\b|\bsito\b|webseite|сайт|https?:|www\.|\.(com|it|de|ru|org|net)\b|gmail|outlook\.com",
        r"|address bar|barra degli indirizzi|adressleiste|адресн\w* строк|lock icon|padlock|lucchetto|schloss|замок|reload|ricarica|neu laden|aktualisieren sie die seite|обновите страниц",
        r"|menu bar|barra dei menu|menüleiste|строк\w* меню|taskbar|barra delle applicazioni|taskleiste|панел\w* задач|notification area|area di notifica|infobereich|\btray\b",
        r"|control cent|centro di controllo|kontrollzentrum|пункт\w* управлени|near the clock|vicino all'orologio|neben der uhr|рядом с часами",
        r"|restart|reboot|riavvia|neu ?start|перезагруз|shut ?down|spegni|herunterfahr|выключи|\bquit\b|force quit|esci da|beenden|заверши",
    ))
    .expect("valid")
});

/// Steps an answer would give that a takeover of an app or a setting can do (`caps`' ui): not `NOT_TAKEN`.
pub fn takeable(text: &str) -> bool {
    // The answer's own words about Autoheal name no app.
    static SELF: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"(?i)autoheal").expect("valid"));
    !NOT_TAKEN.is_match(text) && autoheal_a11y::allow::refused_app(&SELF.replace_all(text, "")).is_none()
}

/// The answer's steps for something in an app or a setting become the one-line offer to take over instead (owner's
/// decision 2026-12-12: offer first, steps only after a no or a takeover that failed). The steps go with the offer: a
/// no gets them back as they were (`declined_look`), a yes gives them to the model as the task (an app they name counts
/// as named). False (nothing changed) without steps.
pub fn takeover_offer(out: &mut crate::agent::Outcome, follow_q: &str) -> bool {
    if out.steps_for_user.is_empty() {
        return false;
    }
    let summary = out.summary.trim_end_matches(follow_q).trim().to_string();
    let offer = json!({"takeover": true, "summary": summary, "steps": out.steps_for_user});
    let steps = out.steps_for_user.join("\n");
    let explained = [summary.as_str(), steps.as_str(), out.details.as_str()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n\n");
    (out.status, out.summary, out.details) = ("needs_user".into(), TAKEOVER.into(), explained);
    (out.steps_for_user, out.steps_reason, out.os_limit) = (vec![], None, false);
    out.needs_user = Some(json!({"kind": UI_OFFER, "prompt": TAKEOVER, "offer": offer}));
    true
}

/// A no to `look_offer`'s question: the rules' steps it replaced, as the answer (the user does it; Autoheal looked at
/// nothing). False for any other offer.
pub fn declined_look(offer: Option<&Value>, out: &mut crate::agent::Outcome) -> bool {
    let Some(steps) = offer.and_then(|o| o["steps"].as_array()).filter(|s| !s.is_empty()) else { return false };
    out.status = "needs_user".into();
    out.summary = offer.and_then(|o| o["summary"].as_str()).unwrap_or("").into();
    out.steps_for_user = steps.iter().filter_map(Value::as_str).map(String::from).collect();
    (out.steps_reason, out.os_limit, out.needs_user) = (Some("user_choice".into()), false, None);
    true
}

/// Autoheal's offer to switch Bluetooth on for the user on a Mac that can operate System Settings (the same line as
/// `bluetooth_on`'s on Windows and Linux). Asked as a `UI_OFFER`, so the GUI checks the Accessibility permission (its
/// guide) before a yes goes out; the yes runs the driver's `bluetooth_on`, never the model (`bluetooth_answer`).
pub const BT_QUESTION: &str = "Bluetooth is switched off. Switch it on?";
/// The offer again after a question about it typed instead of Yes/No ("Wie lange dauert das?"), once.
pub const BT_AGAIN: &str = "It takes a few seconds, and you can undo it. Switch Bluetooth on?";
/// The user's own way, without the offer (the step of `rules/macos/bluetooth.toml`'s `bluetooth.off`).
pub const BT_STEP: &str = "Click the {ui:control_center} Control Center icon in the menu bar (two small switches), then click {ui:bluetooth} Bluetooth and switch it on.";

/// The offer when the internet checks found an iPhone's hotspot the Mac can't join with Bluetooth off
/// (`wlan.hotspot_bluetooth_off`, issue #27): its yes also checks the connection again.
pub const HOTSPOT_QUESTION: &str = "Bluetooth is off; iPhone hotspots need it to connect. Switch it on?";
/// The internet checks' root cause that `HOTSPOT_QUESTION` answers.
pub const HOTSPOT_BT: &str = "wlan.hotspot_bluetooth_off";

/// The offer as the run's question (`needs_user`); what the answer had found moves to the details. For the internet
/// checks' `HOTSPOT_BT` (in `out.rules`) the hotspot's question, its yes checking the internet again.
pub fn bluetooth_offer(out: &mut crate::agent::Outcome) {
    let explained = [out.summary.as_str(), out.details.as_str()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n\n");
    let hotspot = out.rules["root_cause"] == HOTSPOT_BT;
    let (category, cause, q, offer) = if hotspot {
        ("internet", HOTSPOT_BT, HOTSPOT_QUESTION, json!({"bluetooth": "on", "then": "internet"}))
    } else {
        ("bluetooth", "bluetooth.off", BT_QUESTION, json!({"bluetooth": "on"}))
    };
    (out.status, out.category, out.root_cause) = ("needs_user".into(), category.into(), Some(cause.into()));
    (out.summary, out.details, out.steps_for_user, out.steps_reason, out.os_limit) = (q.into(), explained, vec![], None, false);
    out.needs_user = Some(json!({"kind": UI_OFFER, "prompt": q, "offer": offer}));
}

/// The user's answer to `BT_QUESTION` (or `HOTSPOT_QUESTION`: `offer` is the one kept with it). Yes: the GUI switches
/// Bluetooth on in System Settings (checked by reading the switch again; journaled with its undo, `record`); for the
/// hotspot the internet checks run again with their fixes, so the result says whether the Mac joined it. No, or a GUI
/// that can't: the step to do it by hand. Without the Accessibility permission (a typed yes skips the GUI's guide) the
/// same question again, so its Yes opens the guide.
pub fn bluetooth_answer(m: &mut dyn crate::agent::Machine, yes: bool, offer: &Value) -> crate::agent::Outcome {
    let hotspot = offer["then"] == "internet";
    let (category, cause) = if hotspot { ("internet", HOTSPOT_BT) } else { ("bluetooth", "bluetooth.off") };
    let mut out = crate::agent::Outcome { category: category.into(), root_cause: Some(cause.into()), ..Default::default() };
    out.trace.push(json!({"intent": UI_OFFER, "bluetooth": "on", "yes": yes, "then": offer["then"]}));
    if yes {
        let req = json!({"op": "bluetooth_on"});
        let r = m.ui(&req).unwrap_or_else(|e| json!({"ok": false, "error": "no_gui", "message": e}));
        out.trace.push(json!({"tool": "ui", "args": req, "result": r}));
        if r["ok"] == true {
            out.status = "fixed".into();
            out.summary = if r["changed"] == true { "Switched Bluetooth on." } else { "Bluetooth is already switched on." }.into();
            out.applied.push(json!({"tool": "ui", "args": {"bluetooth": "on"}}));
            if hotspot {
                hotspot_again(m, &mut out);
            }
            return out;
        }
        if r["error"] == "no_permission" {
            if hotspot {
                out.rules = json!({"root_cause": HOTSPOT_BT});
            }
            bluetooth_offer(&mut out);
            (out.details, out.rules) = (String::new(), Value::Null);
            return out;
        }
    }
    let line = if hotspot { HOTSPOT_OFF } else { "Bluetooth is switched off." };
    (out.status, out.summary, out.steps_for_user) = ("needs_user".into(), line.into(), vec![BT_STEP.into()]);
    if hotspot {
        out.steps_for_user.push(HOTSPOT_JOIN.into());
    }
    out.steps_reason = Some(if yes { "no_tool" } else { "user_choice" }.into());
    out
}

/// The hotspot's no (or a GUI that can't): why, then `BT_STEP` and choosing the hotspot.
const HOTSPOT_OFF: &str = "Bluetooth is switched off, and the Mac needs it to join the iPhone hotspot.";
/// The step of `rules/macos/internet.toml`'s `wlan.not_connected`, translated with the rules.
const HOTSPOT_JOIN: &str = "Click the {ui:wifi} Wi-Fi icon at the top right of the screen and choose your network.";

/// Bluetooth is on again for the iPhone's hotspot: the internet checks run with their fixes (joining the hotspot), and
/// the result says what they found: online, or the phone's own settings to check (never "fixed" while still offline).
fn hotspot_again(m: &mut dyn crate::agent::Machine, out: &mut crate::agent::Outcome) {
    let r = m.run_rules("internet", true);
    out.trace.push(json!({"tool": "run_rules", "category": "internet", "status": r["status"], "root_cause": r["root_cause"], "for": "hotspot after Bluetooth on"}));
    if matches!(r["status"].as_str(), Some("healthy" | "fixed")) {
        out.summary = "Switched Bluetooth on, and the Mac is connected to the hotspot now.".into();
        return;
    }
    out.status = "needs_user".into();
    out.summary = "Switched Bluetooth on, but the Mac still can't join the hotspot.".into();
    out.steps_for_user = r["steps_for_user"].as_array().into_iter().flatten().filter_map(Value::as_str).map(String::from).collect();
    out.steps_reason = Some("physical".into());
    out.rules = r;
}

/// The ui tool's intent for the capability registry: steps that walk the user through a settings app.
pub const INTENT: &str = concat!(
    r"open (the )?settings|windows settings|system settings|system preferences|control panel|device manager|apri (le )?impostazioni|impostazioni di (windows|sistema)|pannello di controllo|gestione dispositivi|einstellungen (öffnen|von windows)|öffnen sie (die )?einstellungen|systemeinstellungen|systemsteuerung|geräte-manager|открой\w* (параметры|настройки)|параметры windows|системные настройки|панел\w* управлени|диспетчер устройств",
    // Steps inside an app: a control named after a verb that operates it, in en/it/de/ru.
    r"|\b(open|click|tap|select|choose|tick|untick|uncheck|toggle|switch (it )?(on|off)|turn (it )?(on|off)|enable|disable|go to)\b.{0,80}\b(tab|menu|button|settings|preferences|options|sidebar|section|page|switch|checkbox|updates?|notifications?)\b",
    r"|\b(apri\w*|clicca|fai clic|tocca|seleziona|scegli|spunta|togli la spunta|attiva|disattiva|vai (su|a|in))\b.{0,80}\b(scheda|menu|pulsante|bottone|impostazioni|preferenze|opzioni|barra laterale|sezione|pagina|interruttore|casella|aggiornament\w*|notifiche)\b",
    r"|\b(öffnen|klicken|tippen|wählen|auswählen|aktivieren|deaktivieren|einschalten|ausschalten|gehen sie zu)\b.{0,80}\b(tab|registerkarte|menü|schaltfläche|taste|einstellungen|optionen|seitenleiste|abschnitt|seite|schalter|kästchen|updates?|aktualisierungen|mitteilungen|benachrichtigungen)\b",
    r"|(откройте|нажмите|коснитесь|выберите|отметьте|снимите|включите|отключите|выключите|перейдите)\w*.{0,80}(вкладк|меню|кнопк|настройк|параметр|боков\w* панел|раздел|страниц|переключател|флажок|обновлени|уведомлени)",
);

/// The answer to `AUTH` or `UNDO_AUTH` (`offer`, with the changes to read back): the yes reads them afresh, no
/// model. Each shows what Autoheal set: fixed, with the named setting's own line (`low_data_done`) or `SAVED`, and a
/// change of this answer; one doesn't: `NOT_KEPT`; the prompt still up: asked again (`STILL_WAITING`). An undo (`offer.undo`, the run
/// it undoes in `run`): `UNDONE` (that run's change marked undone) or `UNDO_NOT_KEPT`. The no: `AUTH_NO`, nothing read.
pub fn auth_answer(s: &mut Session, m: &mut dyn crate::agent::Machine, yes: bool, offer: &Value, out: &mut crate::agent::Outcome, trace: &mut Vec<Value>) {
    let undo = offer["undo"] == true;
    if !yes {
        (out.status, out.summary) = ("needs_user".into(), AUTH_NO.into());
        trace.push(json!({"intent": "auth", "yes": false, "undo": undo}));
        return;
    }
    s.changed = s.checks.iter().filter_map(|c| c["now"].as_str().map(String::from)).collect();
    let r = if s.checks.is_empty() { ReadBack::Unread } else { s.verify(&mut |req| m.ui(req), !undo) };
    trace.push(json!({"intent": "auth", "yes": true, "undo": undo, "read_back": format!("{r:?}"), "changed": s.changed}));
    match r {
        ReadBack::Auth => {
            (out.status, out.summary) = ("needs_user".into(), STILL_WAITING.into());
            out.needs_user = Some(json!({"kind": UI_OFFER, "prompt": STILL_WAITING, "offer": offer}));
        }
        ReadBack::Kept if undo => {
            (out.status, out.summary) = ("fixed".into(), UNDONE.into());
            undone(offer["run"].as_str().unwrap_or(""), &s.checks);
        }
        ReadBack::Kept => {
            (out.status, out.summary) = ("fixed".into(), SAVED.into());
            low_data_done(s, Some(offer), out);
        }
        ReadBack::NotKept => (out.status, out.summary) = ("failed".into(), if undo { UNDO_NOT_KEPT } else { NOT_KEPT }.into()),
        ReadBack::Unread => (out.status, out.summary) = ("failed".into(), UNREAD.into()),
    }
}

/// The run `run_id` whose change an approved undo put back: its journal entry and its report's action say undone, as
/// the service's rollback leaves them (History, a second Undo).
fn undone(run_id: &str, checks: &[Value]) {
    let dir = autoheal_core::data_dir();
    let Ok(mut j) = Journal::load(dir.join("journal"), run_id) else { return };
    let ids: Vec<String> = j.entries.iter().filter(|e| matches!(&e.undo, Undo::Ui { restore } if checks.iter().any(|c| &c["restore"] == restore))).map(|e| e.journal_id.clone()).collect();
    ids.iter().for_each(|id| j.mark(id, EntryStatus::RolledBack));
    let reports = autoheal_core::reports_dir();
    if let Ok(mut r) = autoheal_core::load_report(&reports, run_id) {
        r.actions.iter_mut().filter(|a| a.journal_id.as_ref().is_some_and(|id| ids.contains(id))).for_each(|a| a.status = ActionStatus::RolledBack);
        let _ = autoheal_core::save_report(&reports, &r);
    }
}

/// The yes to `AUTH` when the change could not be read back.
pub const UNREAD: &str = "Autoheal could not check the change, so please look at the setting yourself.";

/// `named_setting`'s question for an iPhone hotspot's data (Low Data Mode): what it does, then the take-over question.
pub const LOW_DATA_QUESTION: &str = "Low Data Mode makes the Mac use less hotspot data. May Autoheal take control for a moment to switch it on?";

/// `named_setting`'s setting for `LOW_DATA_QUESTION`, for the model (the Mac shows the label in its own language).
pub const LOW_DATA_SETTING: &str = "Low Data Mode, in the Details of the network the Mac is connected to: switch it on";
/// The answer once the yes to `LOW_DATA_QUESTION` switched it on: what it did and what waits (support.apple.com/102433:
/// automatic updates and iCloud Photos pause), no numbers.
pub const LOW_DATA_DONE: &str = "Low Data Mode is on for this hotspot, so updates and photo sync wait while the Mac is on it.";

/// The yes to `LOW_DATA_QUESTION` (`offer`) switched Low Data Mode on (`s`, read back by the act): `LOW_DATA_DONE` is
/// the answer, the model's own line and tips dropped. False otherwise (the model's answer stands).
pub fn low_data_done(s: &Session, offer: Option<&Value>, out: &mut crate::agent::Outcome) -> bool {
    // System Settings' label in the Mac's languages Autoheal has texts for.
    static ON: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r#"(?i)toggle "(low data mode|modalità dati ridotti|datensparmodus|[^"]*экономи\w* данных)" on$"#).expect("valid")
    });
    if offer.is_none_or(|o| o["setting"] != LOW_DATA_SETTING) || out.status != "fixed" || !s.changed.iter().any(|c| ON.is_match(c)) {
        return false;
    }
    (out.summary, out.steps_for_user, out.steps_reason) = (LOW_DATA_DONE.into(), vec![], None);
    true
}

/// `named_setting`'s Low Data Mode is already on (`Machine::low_data`, issue #37: the owner's Mac had it on for the
/// hotspot): the answer's first line, never the offer to switch it on.
pub const LOW_DATA_ALREADY: &str = "Low Data Mode is already on for this network.";
/// What used the network, per process (read only, one sample; `data_users`), run by rule when Low Data Mode is
/// already on: the model's shell would need the judge's yes for it (gate: refused 2 runs of 3).
pub const NETTOP: &str = "nettop -P -L 1 -x -t external -J bytes_in,bytes_out";

/// The fix model's task once `LOW_DATA_ALREADY` is the answer's first line: what else uses the data (`users`, from
/// `NETTOP`, most first).
pub fn low_data_hogs(users: &[String]) -> String {
    let found = if users.is_empty() { "nettop, read just now, shows nothing big using data at the moment".to_string() } else { format!("nettop, read just now, shows the most data went to: {}", users.join(", ")) };
    format!("low data mode already on: Low Data Mode is already on for the network this Mac uses (read from the system just now, nothing opened or changed). Autoheal starts the answer with that line itself: don't say it again, and never offer to switch Low Data Mode on. {found}. Name those in plain words with one short step each to pause or quit them while on the hotspot (no commands needed). Never quote byte counts.")
}

/// The apps that used the most data in `NETTOP`'s CSV (`name.pid,bytes_in,bytes_out,` after a header), most first, at
/// most three, by the names people know; system services that only keep the Mac online are left out, and so is
/// anything under 1 MB.
pub fn data_users(csv: &str) -> Vec<String> {
    fn known(p: &str) -> Option<&str> {
        Some(match p {
            "photolibraryd" | "cloudphotod" | "photoanalysisd" | "Photos" => "iCloud Photos",
            "bird" | "cloudd" | "fileproviderd" => "iCloud Drive",
            "softwareupdated" | "storedownloadd" | "appstoreagent" | "nsurlsessiond" => "background downloads and updates",
            "backupd" => "Time Machine",
            "mDNSResponder" | "kernel_task" | "WindowServer" => return None,
            // Other services of macOS (all lower case, a daemon's trailing d): keeping the Mac online, not using data.
            _ if p.starts_with("com.apple.") || (p.ends_with('d') && p.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')) => return None,
            _ => p,
        })
    }
    let mut by: Vec<(String, u64)> = vec![];
    for l in csv.lines().skip(1) {
        let f: Vec<&str> = l.split(',').collect();
        // The process column (`name.pid`), wherever it is (a time column comes first without -J).
        let pid = |x: &&str| x.rsplit_once('.').is_some_and(|(n, p)| !n.is_empty() && !n.contains(':') && !p.is_empty() && p.bytes().all(|c| c.is_ascii_digit()));
        let Some(i) = f.iter().position(|x| pid(x)) else { continue };
        let Some(name) = f[i].rsplit_once('.').map(|(n, _)| n.trim()).and_then(known) else { continue };
        let n: u64 = f.iter().skip(i + 1).take(2).filter_map(|b| b.trim().parse::<u64>().ok()).sum();
        match by.iter_mut().find(|(k, _)| k == name) {
            Some(e) => e.1 += n,
            None => by.push((name.to_string(), n)),
        }
    }
    by.retain(|(_, n)| *n >= 1_000_000);
    by.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    by.into_iter().take(3).map(|(k, _)| k).collect()
}

/// The answer when Low Data Mode was already on (`LOW_DATA_ALREADY` in the user's language, then the model's own
/// answer about what else uses the data), unless the answer already says Low Data Mode is on.
pub fn low_data_already(out: &mut crate::agent::Outcome) {
    static SAID: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"(?i)(low data mode|modalità dati ridotti|datensparmodus|экономи\w* данных)[^.]{0,40}\b(already|già|bereits|schon|уже)\b").expect("valid")
    });
    if !SAID.is_match(&out.summary) {
        let line = autoheal_core::i18n::tr(LOW_DATA_ALREADY, &out.language);
        out.summary = format!("{line} {}", out.summary).trim_end().to_string();
    }
}

/// A setting the user's words name unambiguously, with the page it is on (`app`, `page`) and its label in English
/// System Settings: the ui question goes to that page by rule, never a guess between look-alikes (gate 7fe5588
/// tint-off-macos-ui: "window tint" got "Dark Mode, Night Shift or transparency?"). None: the model decides as before.
// shortcut: one known setting (wallpaper tinting in windows); add a row when a gate case shows another word misread.
pub fn named_setting(os: Os, text: &str) -> Option<Value> {
    static TINT: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(concat!(
            r"(?i)\bwindows?\b.{0,20}\btint|\btint\w*\b.{0,20}\bwindows?\b|wallpaper\s+tint",
            r"|(colora|tinta|tonalit)\w*\s+(delle\s+|nelle\s+|alle\s+)?finestre|finestre\s+colorat",
            r"|fenster\w*\s*(tönung|färbung|einfärb)|(tönung|färbung|einfärbung)\s+(der\s+|in\s+(den\s+)?)?fenster|fensterhintergrund",
            r"|(оттен|окраш|тонир)\w*\s+(в\s+)?ок(он|нах|на)|ок(на|он)\w*\s+\w*\s*(оттен|окраш)",
        ))
        .expect("valid")
    });
    // Updating the store's apps (gate 2f50c6e app-store-update-macos-ui: "aggiorna le app dell'App Store" got the
    // Mac's own update check, "nothing to install from the App Store"): the store, by rule.
    static STORE: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"(?i)\b(update|updates|updating|aggiorn\w*|aktualisier\w*|обнов\w*)\b").expect("valid")
    });
    let store = |name: &str| autoheal_a11y::allow::app_named(name, text) && STORE.is_match(text);
    // "My Mac is eating my hotspot data": Low Data Mode for the network it is on (support.apple.com/guide/mac-help/mh11935,
    // Wi-Fi > the connected network's Details), asked with what it does.
    static HOTSPOT: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"(?i)hotspot|tethering|точк\w* доступа|хотспот|режим\w* модема").expect("valid"));
    static DATA: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"(?i)\b(data|usage|eat\w*|burn\w*|gigs?|dati|traffico|consum\w*|mangi\w*|daten\w*|verbrauch\w*)\b|трафик|данны|расход|жр[её]т|съеда").expect("valid")
    });
    match os {
        Os::MacOs if HOTSPOT.is_match(text) && DATA.is_match(text) => Some(json!({"app": "system_settings", "page": "com.apple.wifi-settings-extension", "prompt": LOW_DATA_QUESTION,
            "setting": LOW_DATA_SETTING})),
        Os::MacOs if TINT.is_match(text) => Some(json!({"app": "system_settings", "page": "com.apple.Appearance-Settings.extension", "setting": "Allow wallpaper tinting in windows"})),
        Os::MacOs if store("App Store") => Some(json!({"app": "app", "page": "App Store", "setting": "Updates in the sidebar, then Update All"})),
        Os::Windows if store("Microsoft Store") => Some(json!({"app": "app", "page": "Microsoft Store", "setting": "Library, then Get updates"})),
        Os::Windows if let Some((dark, scope)) = theme_request(text) => Some(json!({"app": "settings", "page": "colors", "setting": theme_setting(dark, scope), "theme": {"dark": dark, "scope": format!("{scope:?}")}})),
        _ => None,
    }
}

/// Which part dark or light mode is asked for (`theme_request`): the apps only, Windows itself only (taskbar, Start), or
/// both (Settings' "Choose your mode").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    Apps,
    Windows,
    Both,
}

impl Scope {
    /// From its name in an offer (`Apps`, `Windows`, `Both`).
    pub fn parse(s: &str) -> Option<Scope> {
        [Scope::Apps, Scope::Windows, Scope::Both].into_iter().find(|x| format!("{x:?}") == s)
    }
}

/// Dark or light mode the user's words ask for (true: dark), and for what (`Scope`); None when they name no mode, or
/// both colours ("from dark to light": the model reads that).
pub fn theme_request(text: &str) -> Option<(bool, Scope)> {
    static MODE: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"(?i)\bmode\b|\btheme\b|modalit|\btema\b|modus|\bdesign\b|режим|тем[аыуе]\b").expect("valid"));
    static DARK: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"(?i)\bdark\b|\bscur[oa]\b|dunkl|dunkel|тёмн|темн").expect("valid"));
    static LIGHT: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"(?i)\blight\b|\bchiar[oa]\b|\bhell(e[nrs]?)?\b|светл").expect("valid"));
    // Night light is another setting (its own page), not the colour mode.
    static NIGHT: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"(?i)night ?light|luce notturna|nachtmodus|nachtlicht|ночн").expect("valid"));
    static APPS: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"(?i)\bapps?\b|applicazion|anwendung|programm|приложени|программ").expect("valid"));
    static SYSTEM: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"(?i)\bwindows\b|\bsystem|\bsistema|taskbar|barra delle applicazioni|taskleiste|\bstart\b|систем|панел\w* задач").expect("valid"));
    if !MODE.is_match(text) || NIGHT.is_match(text) {
        return None;
    }
    let dark = match (DARK.is_match(text), LIGHT.is_match(text)) {
        (true, false) => true,
        (false, true) => false,
        _ => return None,
    };
    let scope = match (APPS.is_match(text), SYSTEM.is_match(text)) {
        (true, false) => Scope::Apps,
        (false, true) => Scope::Windows,
        _ => Scope::Both,
    };
    Some((dark, scope))
}

/// The control on Settings' Colors page for `theme_request` (Windows 11 labels): for the apps only their own list, so
/// Windows' mode stays as it is (Windows lab 0.8.5: "switch apps to light mode" switched both).
fn theme_setting(dark: bool, scope: Scope) -> String {
    let mode = if dark { "Dark" } else { "Light" };
    match scope {
        Scope::Apps => format!("Choose your default app mode: {mode}. Only the apps: when that list is not shown, first set Choose your mode to Custom, and leave Choose your default Windows mode as it is"),
        Scope::Windows => format!("Choose your default Windows mode: {mode}. Only Windows itself: when that list is not shown, first set Choose your mode to Custom, and leave Choose your default app mode as it is"),
        Scope::Both => format!("Choose your mode: {mode}"),
    }
}

/// The mode asked for is already set (`Machine::light_theme`: apps and Windows use light colours): the answer's line,
/// read from the registry, never the offer to change it. None: something to change.
pub fn theme_already(dark: bool, scope: Scope, (apps_light, windows_light): (bool, bool)) -> Option<&'static str> {
    let (apps, windows) = (apps_light != dark, windows_light != dark);
    match (scope, dark) {
        (Scope::Apps, true) if apps => Some(APPS_DARK),
        (Scope::Apps, false) if apps => Some(APPS_LIGHT),
        (Scope::Windows, true) if windows => Some(WINDOWS_DARK),
        (Scope::Windows, false) if windows => Some(WINDOWS_LIGHT),
        (Scope::Both, true) if apps && windows => Some(BOTH_DARK),
        (Scope::Both, false) if apps && windows => Some(BOTH_LIGHT),
        _ => None,
    }
}

/// The colour mode changed by rule (`theme_apply`) and read back from the registry.
pub const APPS_NOW_DARK: &str = "Your apps now use dark mode.";
pub const APPS_NOW_LIGHT: &str = "Your apps now use light mode.";
pub const WINDOWS_NOW_DARK: &str = "Windows now uses dark mode.";
pub const WINDOWS_NOW_LIGHT: &str = "Windows now uses light mode.";
pub const BOTH_NOW_DARK: &str = "Windows and your apps now use dark mode.";
pub const BOTH_NOW_LIGHT: &str = "Windows and your apps now use light mode.";

/// The yes to a colour-mode offer (`named_setting`'s `theme`) on Windows, by rule, no model (the Windows re-run:
/// the model opened Colors and made no act, twice): "Choose your mode" (the page's first list box) set to the
/// mode, or for the apps or Windows only to Custom and then their own list; each a list choice with its undo (the
/// service journals it as it does every ui change), then the registry read back. True: answered (fixed, or not kept);
/// false: nothing changed yet and the model goes on (a page or choice names it doesn't know).
pub fn theme_apply(s: &mut Session, m: &mut dyn crate::agent::Machine, dark: bool, scope: Scope, out: &mut crate::agent::Outcome, trace: &mut Vec<Value>) -> bool {
    // Windows 11's choices in the languages Autoheal speaks; another language leaves it to the model.
    static LIGHT: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"(?i)^(light|chiar|hell|светл)").expect("valid"));
    static DARK: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"(?i)^(dark|scur|dunkel|т[её]мн)").expect("valid"));
    static CUSTOM: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"(?i)^(custom|personaliz|benutzerdef|настраива|особ)").expect("valid"));
    static APP_LIST: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"(?i)app|приложени").expect("valid"));
    static WIN_LIST: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"(?i)windows").expect("valid"));
    let before = m.light_theme();
    let mut call = |s: &mut Session, m: &mut dyn crate::agent::Machine, args: Value| -> Value {
        let r = s.call(Os::Windows, &args, &mut |req| m.ui(req));
        trace.push(json!({"tool": "ui", "args": args, "result": without_page(&r), "by": "theme rule"}));
        r
    };
    let lists = |t: &str| t.lines().filter_map(autoheal_a11y::outline::parse).filter(|l| l.word == "list box").collect::<Vec<_>>();
    // A choice by its kind: the English name first; a list in another language says its choices, and the one of that
    // kind is picked.
    let choose = |s: &mut Session, m: &mut dyn crate::agent::Machine, call: &mut dyn FnMut(&mut Session, &mut dyn crate::agent::Machine, Value) -> Value, r: &str, kind: &regex::Regex, english: &str| -> Option<Value> {
        let a = call(s, m, json!({"op": "act", "ref": r, "action": "select", "value": english}));
        if a["ok"] == true {
            return Some(a);
        }
        let shown: Vec<String> = a["message"].as_str().unwrap_or("").split('"').skip(1).step_by(2).map(String::from).collect();
        let pick = shown.into_iter().skip(1).find(|c| kind.is_match(c))?;
        let a = call(s, m, json!({"op": "act", "ref": r, "action": "select", "value": pick}));
        (a["ok"] == true).then_some(a)
    };
    let opened = call(s, m, json!({"op": "open", "app": "settings", "page": "colors"}));
    let Some(mode) = lists(opened["outline"].as_str().unwrap_or("")).into_iter().next() else { return false };
    let want = if dark { &*DARK } else { &*LIGHT };
    let english = if dark { "Dark" } else { "Light" };
    let done = match scope {
        Scope::Both => choose(s, m, &mut call, &mode.r, want, english).is_some(),
        _ => {
            let custom = mode.value.as_deref().is_some_and(|v| CUSTOM.is_match(v)) || choose(s, m, &mut call, &mode.r, &CUSTOM, "Custom").is_some();
            let page = call(s, m, json!({"op": "read", "full": true}));
            let own = lists(page["outline"].as_str().unwrap_or("")).into_iter().filter(|l| l.r != mode.r).find(|l| match scope {
                Scope::Apps => APP_LIST.is_match(&l.label),
                _ => WIN_LIST.is_match(&l.label) && !APP_LIST.is_match(&l.label),
            });
            custom && own.is_some_and(|l| choose(s, m, &mut call, &l.r, want, english).is_some())
        }
    };
    let after = m.light_theme();
    trace.push(json!({"intent": "theme", "dark": dark, "scope": format!("{scope:?}"), "done": done, "before": before, "after": after}));
    if !done && s.changed.is_empty() {
        return false;
    }
    // The registry says what Windows uses now: the apps' and Windows' own value as asked, the other one as it was.
    let light = !dark;
    let kept = match (after, before) {
        (Some((apps, win)), Some((apps0, win0))) => match scope {
            Scope::Apps => apps == light && win == win0,
            Scope::Windows => win == light && apps == apps0,
            Scope::Both => apps == light && win == light,
        },
        _ => done,
    };
    out.status = if done && kept { "fixed" } else { "failed" }.into();
    out.summary = if done && kept {
        match (scope, dark) {
            (Scope::Apps, true) => APPS_NOW_DARK,
            (Scope::Apps, false) => APPS_NOW_LIGHT,
            (Scope::Windows, true) => WINDOWS_NOW_DARK,
            (Scope::Windows, false) => WINDOWS_NOW_LIGHT,
            (Scope::Both, true) => BOTH_NOW_DARK,
            (Scope::Both, false) => BOTH_NOW_LIGHT,
        }
    } else {
        NOT_KEPT
    }
    .into();
    out.category = "display".into();
    true
}

pub const APPS_DARK: &str = "Your apps already use dark mode.";
pub const APPS_LIGHT: &str = "Your apps already use light mode.";
pub const WINDOWS_DARK: &str = "Windows already uses dark mode.";
pub const WINDOWS_LIGHT: &str = "Windows already uses light mode.";
pub const BOTH_DARK: &str = "Windows and your apps already use dark mode.";
pub const BOTH_LIGHT: &str = "Windows and your apps already use light mode.";

/// A router page's login form: a hidden (password) field and a login button in its outline.
pub fn login_form(outline: &str) -> bool {
    let lines: Vec<autoheal_a11y::outline::Line> = outline.lines().filter_map(autoheal_a11y::outline::parse).collect();
    outline.contains("= [hidden]") && lines.iter().any(|l| l.word == "button" && autoheal_a11y::allow::router_login_button(&l.label))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_tint_is_the_appearance_setting() {
        for said in ["turn off the window tint", "disable window tinting", "togli la colorazione delle finestre", "Fenstertönung ausschalten", "убери оттенок окон"] {
            assert_eq!(named_setting(Os::MacOs, said).map(|s| s["page"].clone()), Some(json!("com.apple.Appearance-Settings.extension")), "{said}");
        }
        for not in ["turn off night shift", "the screen has a yellow tint", "my window won't close"] {
            assert!(named_setting(Os::MacOs, not).is_none(), "{not}");
        }
        assert!(named_setting(Os::Windows, "turn off the window tint").is_none());
        // Updating the store's apps: the store, by rule (gate 2f50c6e: the Mac's own update check answered instead).
        for said in ["aggiorna le app dell'App Store, fallo tu", "update my apps in the App Store, you do it", "Aktualisieren Sie die Apps im App Store", "обнови приложения в App Store"] {
            assert_eq!(named_setting(Os::MacOs, said).map(|s| (s["app"].clone(), s["page"].clone())), Some((json!("app"), json!("App Store"))), "{said}");
        }
        assert_eq!(named_setting(Os::Windows, "update my apps in the Microsoft Store").map(|s| s["page"].clone()), Some(json!("Microsoft Store")));
        for not in ["update macOS", "puoi controllarmi perche non funziona l´app store", "the app doesn't update"] {
            assert!(named_setting(Os::MacOs, not).is_none(), "{not}");
        }
        // A hotspot's data: Low Data Mode on the Wi-Fi page; a hotspot that won't connect or data on home Wi-Fi is not it.
        for said in ["my Mac is eating my hotspot data on the train", "il Mac mi sta mangiando i dati dell'hotspot", "Mein Mac verbraucht das Datenvolumen meines Hotspots", "Mac жрёт трафик через точку доступа"] {
            assert_eq!(named_setting(Os::MacOs, said).map(|s| s["page"].clone()), Some(json!("com.apple.wifi-settings-extension")), "{said}");
        }
        for not in ["my Mac won't connect to my iPhone hotspot", "my Mac uses a lot of data at home", "il mio Mac non si connette all'hotspot dell'iPhone"] {
            assert!(named_setting(Os::MacOs, not).is_none(), "{not}");
        }
        assert!(named_setting(Os::Windows, "my laptop is eating my hotspot data").is_none());
        // Its yes, Low Data Mode read back on: the plain line, never the model's tips; another switch: the model's answer.
        let offer = named_setting(Os::MacOs, "my Mac is eating my hotspot data");
        let ses = |line: &str| Session { changed: vec![line.into()], ..Session::new(Some(true)) };
        let fixed = || crate::agent::Outcome { status: "fixed".into(), summary: "Saved you 2 GB.".into(), steps_for_user: vec!["Check your data.".into()], ..Default::default() };
        let mut out = fixed();
        assert!(low_data_done(&ses("[c2] toggle \"Modalità dati ridotti\" on"), offer.as_ref(), &mut out));
        assert_eq!((out.summary.as_str(), out.steps_for_user.len()), (LOW_DATA_DONE, 0));
        for (line, o) in [("[c2] toggle \"Low Data Mode\" off", offer.clone()), ("[c3] toggle \"Limit IP address tracking\" on", offer.clone()), ("[c2] toggle \"Low Data Mode\" on", None)] {
            let mut out = fixed();
            assert!(!low_data_done(&ses(line), o.as_ref(), &mut out) && out.summary == "Saved you 2 GB.", "{line}");
        }
        // Already on: what used the data, by the names people know, most first; macOS's own services left out.
        let csv = ",bytes_in,bytes_out,\napsd.376,16811,4000000,\nphotolibraryd.612,48211,1903328112,\nDropbox.1203,402113871,98211,\nSafari.991,23113002,811201,\ncloudphotod.88,10,2000000,\nzen.26603,900,10,\n";
        assert_eq!(data_users(csv), ["iCloud Photos", "Dropbox", "Safari"]);
        assert_eq!(data_users("time,,bytes_in,bytes_out,\n17:20:01.512301,Dropbox.1203,402113871,98211,\n"), ["Dropbox"], "with a time column");
        assert!(data_users("").is_empty() && data_users(",bytes_in,bytes_out,\nmDNSResponder.491,9000000,10,\nsharingd.649,9000000,1,\n").is_empty());
        assert!(low_data_hogs(&[]).contains("nothing big") && low_data_hogs(&["Dropbox".into()]).contains("went to: Dropbox"));
        // Its question names the store; the yes opens it by name.
        let mut s = Session { said: "update my apps in the App Store".into(), ..Session::new(None) };
        let q = s.call(Os::MacOs, &json!({"op": "open", "app": "app", "page": "App Store"}), &mut |_: &Value| -> Result<Value, String> { panic!("nothing before the yes") });
        assert_eq!(q["needs_user"]["prompt"], "May Autoheal take control of App Store for a moment?");
    }

    fn ok_bridge(log: &mut Vec<Value>) -> impl FnMut(&Value) -> Result<Value, String> + '_ {
        |req: &Value| {
            log.push(req.clone());
            Ok(match req["op"].as_str() {
                Some("act") => json!({"ok": true, "changes": "- [c1] toggle \"Transparency effects\" on\n+ [c1] toggle \"Transparency effects\" off", "now": "[c1] toggle \"Transparency effects\" off"}),
                _ => json!({"ok": true, "outline": "window \"Settings\"\n[c1] toggle \"Transparency effects\" on\n"}),
            })
        }
    }

    /// Windows lab 0.8.5: opening a list (expand) and a menu answered `change: none`; the run's ui outcome said
    /// "changed" with an empty change list.
    #[test]
    fn acts_that_change_nothing_are_no_change() {
        let mut s = Session::new(Some(true));
        let mut b = |req: &Value| -> Result<Value, String> {
            Ok(match req["op"].as_str() {
                Some("act") => json!({"ok": true, "change": "none", "now": "[x1] list box \"Choose your mode\" expanded"}),
                _ => json!({"ok": true, "outline": "[x1] list box \"Choose your mode\" collapsed = \"Dark\""}),
            })
        };
        s.call(Os::Windows, &json!({"op": "open", "app": "settings", "page": "colors"}), &mut b);
        s.call(Os::Windows, &json!({"op": "act", "ref": "x1", "action": "expand"}), &mut b);
        let t = s.summary().unwrap();
        assert_eq!((t["acts"].as_u64(), t["outcome"].as_str(), t["changed"].clone()), (Some(1), Some("looked"), json!([])));
    }

    /// Issue #41: the router's login page asks the user for the password in the app (the page to log in on with it);
    /// its Wi-Fi password field asks them to type it there and press Continue.
    #[test]
    fn router_login_and_wifi_password_go_to_the_user() {
        let mut s = Session { checked: true, ..Session::new(Some(true)) };
        let mut b = |req: &Value| -> Result<Value, String> {
            Ok(match req["op"].as_str() {
                Some("act") => json!({"ok": false, "error": "router_password", "message": "the user types it"}),
                _ => json!({"ok": true, "app": "safari", "outline": "window \"Vodafone Station\"\n[t1] text field \"Password\" = [hidden]\n[b1] button \"Login\"\n"}),
            })
        };
        let r = s.call(Os::MacOs, &json!({"op": "open", "app": "safari", "page": "router:192.168.0.1"}), &mut b);
        assert_eq!(r["needs_user"]["kind"], ROUTER_LOGIN, "{r}");
        assert_eq!(r["needs_user"]["router"], json!({"app": "safari", "page": "router:192.168.0.1"}));
        let r = s.call(Os::MacOs, &json!({"op": "act", "ref": "t2", "action": "set_value", "value": "x"}), &mut b);
        assert_eq!(r["needs_user"]["kind"], ROUTER_TYPE, "{r}");
        assert!(login_form("[t1] text field \"Passwort\" = [hidden]\n[b1] button \"Anmelden\"") && !login_form("[t1] text field \"Wi-Fi password\" = [hidden]\n[b1] button \"Apply\""));
    }

    /// Another app's Settings button seen and never pressed: looked at before giving up; pressed, or not seen: no.
    #[test]
    fn an_apps_settings_page_is_looked_at_before_giving_up() {
        let mut b = |req: &Value| -> Result<Value, String> {
            Ok(match req["op"].as_str() {
                Some("act") => json!({"ok": true, "change": "none", "now": "[b1] button \"Settings\""}),
                _ => json!({"ok": true, "outline": "window \"Notepad\"\n[m1] menu item \"View\" collapsed\n[b1] button \"Settings\"\n"}),
            })
        };
        let mut s = Session { said: "turn on word wrap in Notepad".into(), ..Session::new(Some(true)) };
        assert!(!s.settings_unseen());
        s.call(Os::Windows, &json!({"op": "open", "app": "app", "name": "Notepad"}), &mut b);
        assert!(s.settings_unseen());
        s.call(Os::Windows, &json!({"op": "act", "ref": "b1", "action": "invoke"}), &mut b);
        assert!(!s.settings_unseen());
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
        assert_eq!(s.call(Os::Windows, &json!({"op": "open", "app": "notepad"}), &mut ok_bridge(&mut sent))["error"], "not_named", "not even asked for an app the user didn't name");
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
    fn an_act_without_its_action_is_a_press_only_when_it_toggled() {
        let mut s = Session::new(Some(true));
        let mut b = |req: &Value| -> Result<Value, String> {
            Ok(match (req["op"].as_str(), req["action"].as_str()) {
                (Some("open"), _) => json!({"ok": true, "outline": "window \"Settings\"\n[b2] button \"Calendars\"\n"}),
                // The driver took invoke: the press showed the account's switch, nothing toggled.
                (_, Some("")) => json!({"ok": true, "change": "none", "now": "[b2] toggle \"Calendars\" on", "undo": null}),
                _ => json!({"ok": true, "change": "reversible", "now": "[b2] toggle \"Calendars\" off", "undo": {"kind": "toggle", "label": "Calendars", "on": true}}),
            })
        };
        assert_eq!(s.call(Os::MacOs, &json!({"op": "open", "app": "system_settings", "page": "com.apple.Internet-Accounts-Settings.extension"}), &mut b)["ok"], true);
        assert_eq!(s.call(Os::MacOs, &json!({"op": "act", "ref": "b2"}), &mut b)["ok"], true);
        assert_eq!(s.call(Os::MacOs, &json!({"op": "act", "ref": "b2", "action": "toggle"}), &mut b)["ok"], true, "the switch is still to be pressed");
        assert_eq!(s.call(Os::MacOs, &json!({"op": "act", "ref": "b2", "action": "toggle"}), &mut b)["error"], "pressed_already");
    }

    #[test]
    fn the_same_call_a_third_time_in_a_row_is_refused() {
        let mut sent = vec![];
        let mut s = Session::new(Some(true));
        let mut b = ok_bridge(&mut sent);
        assert_eq!(s.call(Os::Windows, &json!({"op": "open", "app": "settings", "page": "ms-settings:colors"}), &mut b)["ok"], true);
        let read = json!({"op": "read", "page": "camera", "ref": "c1", "value": "meet.google.com"});
        assert_eq!(s.call(Os::Windows, &read, &mut b)["ok"], true);
        assert_eq!(s.call(Os::Windows, &read, &mut b)["ok"], true, "a second read may see a late change");
        assert_eq!(s.call(Os::Windows, &read, &mut b)["error"], "same_again");
        assert_eq!(s.call(Os::Windows, &json!({"op": "act", "ref": "a1", "action": "select"}), &mut b)["ok"], true, "another call goes through");
        assert_eq!(s.call(Os::Windows, &read, &mut b)["ok"], true, "not in a row any more");
        drop(b);
        assert_eq!(sent.len(), 5, "the refused call never reached the window");
        assert_eq!(s.summary().unwrap()["steps"].as_u64(), Some(6), "a refused repeat still counts toward the step limit");
    }

    #[test]
    fn after_the_yes_it_works_and_is_tagged() {
        let mut sent = vec![];
        let mut s = Session::new(Some(true));
        let mut b = ok_bridge(&mut sent);
        assert_eq!(s.call(Os::Windows, &json!({"op": "open", "app": "settings", "page": "ms-settings:colors"}), &mut b)["ok"], true);
        assert_eq!(s.call(Os::Windows, &json!({"op": "act", "ref": "c1", "action": "toggle"}), &mut b)["now"], "[c1] toggle \"Transparency effects\" off");
        assert_eq!(s.call(Os::Windows, &json!({"op": "act", "ref": "c1; rm", "action": "toggle"}), &mut b)["error"], "bad_request");
        // No action: sent as "", the driver takes the one the element's role takes.
        assert_eq!(s.call(Os::Windows, &json!({"op": "act", "ref": "m6", "value": "Word wrap"}), &mut b)["ok"], true);
        // A switch is pressed once also without the action (c1 was toggled); an act without the action whose answer
        // only shows a switch (no toggle's undo) pressed none.
        assert_eq!(s.call(Os::Windows, &json!({"op": "act", "ref": "c1"}), &mut b)["error"], "pressed_already");
        assert_eq!(s.call(Os::Windows, &json!({"op": "act", "ref": "m6"}), &mut b)["ok"], true);
        assert_eq!(s.call(Os::Windows, &json!({"op": "act", "ref": "t1", "action": "set_value", "value": "x".repeat(201)}), &mut b)["error"], "bad_request");
        drop(b);
        assert_eq!(sent[0], json!({"op": "open", "app": "settings", "page": "colors"}));
        assert_eq!(sent[1], json!({"op": "act", "ref": "c1", "action": "toggle", "value": null}));
        assert_eq!(sent[2], json!({"op": "act", "ref": "m6", "action": "", "value": "Word wrap"}));
        let t = s.summary().unwrap();
        assert_eq!((t["steps"].as_u64(), t["acts"].as_u64(), t["outcome"].as_str()), (Some(4), Some(3), Some("changed")));
        assert_eq!(t["apps"], json!(["settings"]));
        assert_eq!(t["log"][1], json!({"op": "act", "ok": true, "ref": "c1", "action": "toggle"}));
        assert!(!t.to_string().contains("window \\\"Settings\\\""), "no screen text in the tag");

        // An open without the app: a Mac's settings app; on Windows the app the page belongs to; no page: not allowed.
        let mut sent = vec![];
        let mut mac = Session::new(Some(true));
        assert_eq!(mac.call(Os::MacOs, &json!({"op": "open", "page": "com.apple.Displays-Settings.extension"}), &mut ok_bridge(&mut sent))["ok"], true);
        assert_eq!(sent[0]["app"], "system_settings");
        assert_eq!(Session::new(Some(true)).call(Os::Windows, &json!({"op": "open", "page": "colors"}), &mut ok_bridge(&mut sent))["ok"], true);
        assert_eq!(Session::new(Some(true)).call(Os::Windows, &json!({"op": "open", "page": "Microsoft.Sound"}), &mut ok_bridge(&mut sent))["ok"], true);
        assert_eq!((sent[1]["app"].as_str(), sent[2]["app"].as_str()), (Some("settings"), Some("control_panel")));
        assert_eq!(Session::new(Some(true)).call(Os::Windows, &json!({"op": "open"}), &mut ok_bridge(&mut sent))["error"], "not_allowed");
        // The browser named in value; a site with no app is no settings page.
        let mut b = Session { checked: true, said: "meet".into(), ..Session::new(None) };
        let q = b.call(Os::Windows, &json!({"op": "open", "page": "camera", "site": "meet.google.com", "value": "chrome"}), &mut ok_bridge(&mut sent));
        assert_eq!(q["needs_user"]["offer"]["app"], "chrome", "{q}");
        let r = Session::new(Some(true)).call(Os::Windows, &json!({"op": "open", "page": "camera", "site": "meet.google.com"}), &mut ok_bridge(&mut sent));
        assert!(r["error"] == "bad_request" && r["message"].as_str().unwrap().contains("app (chrome, edge, firefox)"), "no browser in use or named: {r}");
        // No app: the one browser the user named, then the one in use (gate 6e4d620 chrome-meet-camera-windows).
        let mut c = Session { checked: true, said: "Nobody can see me in Google Meet. I use Chrome.".into(), ..Session::new(None) };
        let q = c.call(Os::Windows, &json!({"op": "open", "site": "meet.google.com"}), &mut ok_bridge(&mut sent));
        assert_eq!((q["needs_user"]["offer"]["app"].as_str(), c.resolved.as_deref()), (Some("chrome"), Some("chrome")), "{q}");
        let offer = q["needs_user"]["offer"].clone();
        let mut yes = Session { checked: true, said: c.said.clone(), ..Session::after(Some(true), Some(&offer)) };
        let n = sent.len();
        assert_eq!(yes.call(Os::Windows, &json!({"op": "open", "page": "camera"}), &mut ok_bridge(&mut sent))["ok"], true);
        assert_eq!((sent[n]["app"].as_str(), sent[n]["page"].as_str()), (Some("chrome"), Some("camera")), "the browser the yes was for, not Settings");
        // Another spelling of a browser page, still without the app (gate df2cf4a): that page of the browser in use.
        for (alias, page) in [("settings:microphone", "microphone"), ("content/notifications", "notifications"), ("chrome://settings/content/location", "location")] {
            let n = sent.len();
            assert_eq!(yes.call(Os::Windows, &json!({"op": "open", "page": alias}), &mut ok_bridge(&mut sent))["ok"], true, "{alias}");
            assert_eq!((sent[n]["app"].as_str(), sent[n]["page"].as_str()), (Some("chrome"), Some(page)), "{alias}");
        }
        assert_eq!((browser_alias("ms-settings:camera"), browser_alias("camera")), (None, Some("camera")), "Windows' own camera page stays Settings'");
        let both = Session { checked: true, said: "chrome or edge, meet.google.com".into(), ..Session::new(None) }.call(Os::Windows, &json!({"op": "open", "site": "meet.google.com"}), &mut ok_bridge(&mut sent));
        assert_eq!(both["error"], "bad_request", "two browsers named: the model says which");
    }

    #[test]
    fn step_budget_and_taking_back_control() {
        let mut sent = vec![];
        let mut s = Session::new(Some(true));
        let mut b = ok_bridge(&mut sent);
        for i in 0..MAX_STEPS {
            // Alternating reads: the same one three times in a row is refused (`SAME_AGAIN`).
            assert_eq!(s.call(Os::MacOs, &json!({"op": "read", "full": i % 2 == 0}), &mut b)["ok"], true);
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

    /// A change macOS waits to save until the user approves its prompt is listed as waiting, with no Undo (its journal
    /// entry never undone); one that did not stay is not a change at all. A read-back counts as a change only when
    /// asked to and it shows what Autoheal set.
    #[test]
    fn a_change_waiting_for_approval_or_not_kept_is_no_made_change() {
        let tr = autoheal_core::i18n::tr;
        for waiting in [true, false] {
            let mut j = Journal::new("r1", None);
            let mut actions = vec![];
            let undo = json!({"kind": "toggle", "word": "toggle", "label": "Low data mode", "on": false, "app": "system_settings", "page": "com.apple.wifi-settings-extension", "commit": "OK"});
            record(&mut j, &mut actions, &json!({"op": "act", "ref": "c2", "action": "toggle"}), &json!({"ok": true, "now": "[c2] toggle \"Low data mode\" on", "change": "reversible", "undo": undo}));
            mark(&mut j, &mut actions, &undo, waiting);
            let a = &actions[0];
            if waiting {
                assert_eq!((a.status, a.summary.as_str(), a.journal_id.as_deref()), (ActionStatus::Pending, "Waiting for your approval: \"Low data mode\"", None));
                assert_eq!(tr(&a.summary, "it"), "In attesa della tua approvazione: \"Low data mode\"");
            } else {
                assert_eq!((a.status, a.journal_id.as_deref()), (ActionStatus::Failed, None));
            }
            assert!(j.undoable().is_empty(), "never undone");
        }
        let check = |record: bool, now: &str| change(&json!({"op": "check", "now": "[c2] toggle \"Low data mode\" on", "record": record}), &json!({"ok": true, "now": now, "undo": {}}));
        assert_eq!(check(true, "[c2] toggle \"Low data mode\" on").map(|c| c.0).as_deref(), Some("Switched on in Settings: \"Low data mode\""));
        assert_eq!(check(true, "[c2] toggle \"Low data mode\" off"), None, "not what Autoheal set");
        assert_eq!(check(false, "[c2] toggle \"Low data mode\" on"), None, "the answer's own read-back");
    }

    #[test]
    fn spec_lists_this_os_apps() {
        assert_eq!(spec(Os::Windows)["function"]["parameters"]["properties"]["app"]["enum"], json!(["settings", "control_panel", "device_manager", "chrome", "edge", "firefox", "app"]));
        assert_eq!(spec(Os::MacOs)["function"]["parameters"]["properties"]["app"]["enum"], json!(["system_settings", "safari", "chrome", "edge", "firefox", "app"]));
    }

    /// Any other app (owner's decision 2026-12-12): only one the user's words (or the steps the takeover replaced)
    /// name, never a refused one, one question naming it; after the yes it opens by name and its screen text stays out
    /// of the trace; a press asked by name is approved once and made by the model's own act again.
    #[test]
    fn any_app_the_user_named() {
        let mut sent = vec![];
        let mut s = Session { said: "aggiorna le app dell'App Store, fallo tu".into(), ..Session::new(None) };
        let q = s.call(Os::MacOs, &json!({"op": "open", "app": "app", "name": "App Store"}), &mut ok_bridge(&mut sent));
        assert_eq!((q["needs_user"]["kind"].as_str(), q["needs_user"]["prompt"].as_str()), (Some(UI_OFFER), Some("May Autoheal take control of App Store for a moment?")), "{q}");
        assert_eq!(q["needs_user"]["offer"], json!({"app": "app", "page": "App Store"}));
        assert_eq!(autoheal_core::i18n::tr("May Autoheal take control of App Store for a moment?", "de"), "Darf Autoheal kurz die Steuerung von App Store übernehmen?");
        // Its name given as the app counts too; one the user didn't name, a refused one, a browser by another name: no.
        assert_eq!(s.call(Os::MacOs, &json!({"op": "open", "app": "App Store"}), &mut ok_bridge(&mut sent))["needs_user"]["offer"]["page"], "App Store");
        assert_eq!(s.call(Os::MacOs, &json!({"op": "open", "app": "app", "name": "Discord"}), &mut ok_bridge(&mut sent))["error"], "not_named");
        let mut pw = Session { said: "1Password locks itself every minute".into(), ..Session::new(None) };
        let r = pw.call(Os::MacOs, &json!({"op": "open", "app": "app", "name": "1Password"}), &mut ok_bridge(&mut sent));
        assert!(r["error"] == "not_allowed" && r["message"].as_str().unwrap().contains("password"), "{r}");
        assert_eq!(pw.call(Os::Windows, &json!({"op": "open", "app": "app", "name": "Google Chrome"}), &mut ok_bridge(&mut sent))["error"], "not_allowed");
        assert!(sent.is_empty(), "nothing reaches the GUI before the yes");
        // The yes: opened by name; its outline is private (kept out of the trace for telemetry).
        let mut yes = Session { said: s.said.clone(), ..Session::after(Some(true), Some(&q["needs_user"]["offer"])) };
        assert_eq!(yes.call(Os::MacOs, &json!({"op": "open", "app": "app", "name": "App Store"}), &mut ok_bridge(&mut sent))["ok"], true);
        assert_eq!(sent[..2], [json!({"op": "popups", "app": "App Store"}), json!({"op": "open", "app": "app", "page": "App Store"})]);
        assert!(yes.private());
        let again = yes.call(Os::MacOs, &json!({"op": "open", "app": "app", "name": "App Store", "page": "Aggiornamenti"}), &mut ok_bridge(&mut sent));
        assert!(again["note"].as_str().unwrap().contains("act on it in this outline"), "{again}");
        // The takeover's own steps name the app: named.
        let offer = json!({"takeover": true, "summary": "", "steps": ["Open Discord, then User Settings."]});
        let mut t = Session { said: "it beeps at every message".into(), ..Session::after(Some(true), Some(&offer)) };
        assert_eq!(t.call(Os::Windows, &json!({"op": "open", "app": "app", "name": "Discord"}), &mut ok_bridge(&mut sent))["ok"], true);
        // A press asked by name: the yes goes back to the model (no GUI apply for another app).
        let pending = json!({"app": "app", "page": "Discord", "pending": {"kind": "click", "word": "button", "label": "Send", "action": "invoke", "value": null}});
        let mut a = Session::after(Some(true), Some(&pending));
        let mut m = Gui(json!({"ok": true}), vec![]);
        assert!(!a.confirmed_change(&mut m, Some(&pending), &mut crate::agent::Outcome::default(), &mut vec![]) && m.1.is_empty() && a.approved.is_some());
        assert_eq!(change_prompt(&pending["pending"], "Discord"), "Click \"Send\" in Discord?");
    }

    /// Issue #58: each act carries the destructive kinds the user's words ask for (none for a sound setting), so the
    /// driver refuses the rest; the second check flags a destructive press the GUI still made (an older driver) and
    /// stops the takeover, never one the user asked for, never a switch.
    #[test]
    fn destructive_presses_are_flagged_unless_asked() {
        let offer = json!({"app": "app", "page": "Microsoft Teams"});
        let pressed = |now: &'static str| {
            move |req: &Value| -> Result<Value, String> {
                Ok(match req["op"].as_str() {
                    Some("act") => json!({"ok": true, "app": "Microsoft Teams", "change": "irreversible", "now": now}),
                    _ => json!({"ok": true, "outline": "window\n"}),
                })
            }
        };
        let mut s = Session { said: "Teams makes a sound for every chat message, turn that off".into(), ..Session::after(Some(true), Some(&offer)) };
        s.call(Os::Windows, &json!({"op": "open", "app": "app", "name": "Teams"}), &mut pressed(""));
        let mut sent = vec![];
        let mut b = |req: &Value| {
            sent.push(req.clone());
            pressed("[b2] button \"Sign out\"")(req)
        };
        let r = s.call(Os::Windows, &json!({"op": "act", "ref": "b2", "action": "invoke"}), &mut b);
        assert!(sent[0].get("asked").is_none(), "{:?}", sent[0]);
        assert!(r["message"].as_str().unwrap().contains("never asked for"), "{r}");
        assert_eq!(s.log.last().unwrap()["flag"], "sign_out");
        assert_eq!(s.call(Os::Windows, &json!({"op": "act", "ref": "c1", "action": "toggle"}), &mut pressed(""))["error"], "refused", "stopped");
        // Asked for: sent along, nothing flagged; a switch named like one is never flagged.
        let mut ok = Session { said: "sign me out of Teams".into(), ..Session::after(Some(true), Some(&offer)) };
        ok.call(Os::Windows, &json!({"op": "open", "app": "app", "name": "Teams"}), &mut pressed(""));
        let mut sent = vec![];
        let mut b = |req: &Value| {
            sent.push(req.clone());
            pressed("[b2] button \"Sign out\"")(req)
        };
        let r = ok.call(Os::Windows, &json!({"op": "act", "ref": "b2", "action": "invoke"}), &mut b);
        assert_eq!(sent[0]["asked"], json!(["sign_out"]));
        assert!(r.get("message").is_none() && ok.log.last().unwrap().get("flag").is_none(), "{r}");
        let mut t = Session { said: "Teams makes a sound".into(), ..Session::after(Some(true), Some(&offer)) };
        t.call(Os::Windows, &json!({"op": "open", "app": "app", "name": "Teams"}), &mut pressed(""));
        t.call(Os::Windows, &json!({"op": "act", "ref": "c1", "action": "toggle"}), &mut pressed("[c1] toggle \"Delete chats on exit\" off"));
        assert!(t.log.last().unwrap().get("flag").is_none());
    }

    /// Issue #40: another app's popups before a takeover's first step. An error alert is closed with its one button
    /// (in the report, said to the model); a save prompt asks Save, Don't save or Cancel; a sign in stops it.
    #[test]
    fn a_takeover_handles_the_apps_popups_first() {
        fn gui(popups: Value, log: &mut Vec<Value>) -> impl FnMut(&Value) -> Result<Value, String> + '_ {
            let mut left = popups;
            move |req: &Value| {
                log.push(req.clone());
                Ok(match req["op"].as_str() {
                    Some("popups") => json!({"ok": true, "popups": left}),
                    Some("act") if req["popup"].is_string() => {
                        left = json!([]);
                        json!({"ok": true})
                    }
                    _ => json!({"ok": true, "outline": "window \"Audacity\"\n[c1] button \"Record\"\n"}),
                })
            }
        }
        let offer = json!({"takeover": true, "steps": ["Open Audacity, then Preferences."]});
        let open = json!({"op": "open", "app": "app", "name": "Audacity"});
        let alert = json!([{"title": "", "text": "Error opening recording device.", "buttons": [{"name": "OK", "ref": "p1"}], "auth": false}]);
        let mut log = vec![];
        let mut s = Session { said: "audacity can't record".into(), ..Session::after(Some(true), Some(&offer)) };
        let r = s.call(Os::MacOs, &open, &mut gui(alert, &mut log));
        assert_eq!(r["ok"], true, "{r}");
        assert!(r["popups_closed"][0].as_str().unwrap().contains("Error opening recording device"), "{r}");
        assert_eq!(log[1], json!({"op": "act", "ref": "p1", "action": "invoke", "confirmed": true, "popup": "Audacity", "button": "OK"}));
        assert_eq!(change(&log[1], &json!({"ok": true})), Some(("Pressed \"OK\" in Audacity.".to_string(), false)), "the report");
        // A second open: no second look.
        let mut log2 = vec![];
        s.call(Os::MacOs, &json!({"op": "open", "app": "app", "name": "Audacity", "page": "x"}), &mut gui(json!([]), &mut log2));
        assert!(log2.iter().all(|r| r["op"] != "popups"), "{log2:?}");
        // "Save changes?": the user's choice, nothing pressed.
        let save = json!([{"title": "", "text": "Save changes to Untitled?", "buttons": [{"name": "Save", "ref": "p2"}, {"name": "Don't Save", "ref": "p3"}, {"name": "Cancel", "ref": "p4"}], "auth": false}]);
        let (mut log, mut s) = (vec![], Session { said: "audacity can't record".into(), ..Session::after(Some(true), Some(&offer)) });
        let r = s.call(Os::MacOs, &open, &mut gui(save, &mut log));
        assert_eq!((r["needs_user"]["kind"].as_str(), r["needs_user"]["offer"]["tool"].as_str()), (Some(crate::agent::SAVE_CHOICE), Some(PRESS_POPUP)), "{r}");
        assert!(log.iter().all(|r| r["op"] == "popups"), "nothing pressed: {log:?}");
        // A sign in: stopped, never touched.
        let (mut log, mut s) = (vec![], Session { said: "audacity can't record".into(), ..Session::after(Some(true), Some(&offer)) });
        let r = s.call(Os::MacOs, &open, &mut gui(json!([{"auth": true, "buttons": []}]), &mut log));
        assert_eq!(r["error"], "popup", "{r}");
        assert_eq!(s.call(Os::MacOs, &open, &mut gui(json!([]), &mut log))["error"], "refused");
        assert!(log.iter().all(|r| r["op"] == "popups"), "{log:?}");
    }

    /// The GUI's driver for a browser change: asked first (`needs_confirm`), done when the request says confirmed.
    fn browser_bridge(log: &mut Vec<Value>) -> impl FnMut(&Value) -> Result<Value, String> + '_ {
        |req: &Value| {
            log.push(req.clone());
            Ok(match (req["op"].as_str(), req["confirmed"] == true) {
                (Some("act"), false) => json!({"ok": false, "error": "needs_confirm", "app": "Safari", "path": [{"word": "button", "label": "User Settings", "action": "invoke"}],
                    "confirm": {"kind": "choose", "word": "item", "label": "FaceTime HD Camera", "action": "select", "value": null, "combo": "Camera", "combo_ref": "x1", "before": "OBS Virtual Camera"}}),
                (Some("act"), true) => json!({"ok": true, "app": "Safari", "now": "[x1] list box \"Camera\" = \"FaceTime HD Camera\"", "change": "reversible", "undo": {"kind": "choose"}}),
                _ => json!({"ok": true, "outline": "window \"Discord\"\n"}),
            })
        }
    }

    /// A browser only after the checks, only the site the user named; the first question names the browser and site.
    #[test]
    fn browsers_only_after_checks_and_named_sites() {
        let mut sent = vec![];
        let mut s = Session::new(None);
        s.said = "macos erlaubt discord die Kamera nicht".into();
        let open = json!({"op": "open", "app": "safari", "site": "discord.com/app"});
        assert_eq!(s.call(Os::MacOs, &open, &mut browser_bridge(&mut sent))["error"], "not_yet");
        s.checked = true;
        assert_eq!(s.call(Os::MacOs, &json!({"op": "open", "app": "safari", "site": "evil.example"}), &mut browser_bridge(&mut sent))["error"], "not_named");
        assert_eq!(s.call(Os::Windows, &json!({"op": "open", "app": "safari"}), &mut browser_bridge(&mut sent))["error"], "not_allowed", "no Safari on Windows");
        let q = s.call(Os::MacOs, &open, &mut browser_bridge(&mut sent));
        assert_eq!(q["needs_user"]["prompt"], "May Autoheal open discord.com in Safari and look at its settings?");
        assert_eq!(q["needs_user"]["offer"], json!({"app": "safari", "page": "site:discord.com/app"}));
        let q = Session { checked: true, ..Session::new(None) }.call(Os::Windows, &json!({"op": "open", "app": "chrome", "page": "camera"}), &mut browser_bridge(&mut sent));
        assert_eq!(q["needs_user"]["prompt"], "May Autoheal take control of Chrome for a moment to look at its settings?");
        assert!(sent.is_empty(), "nothing reaches the GUI before the yes");
    }

    /// Every change in a browser is its own question; the yes to it lets exactly that change through once, and the
    /// steps spent carry over.
    #[test]
    fn each_browser_change_asks_and_the_yes_approves_only_it() {
        let mut sent = vec![];
        let mut s = Session { checked: true, said: "discord".into(), ..Session::new(Some(true)) };
        let mut b = browser_bridge(&mut sent);
        assert_eq!(s.call(Os::MacOs, &json!({"op": "open", "app": "safari", "site": "discord.com/app"}), &mut b)["ok"], true);
        let q = s.call(Os::MacOs, &json!({"op": "act", "ref": "i2", "action": "select"}), &mut b);
        let n = &q["needs_user"];
        assert_eq!((n["kind"].as_str(), n["prompt"].as_str()), (Some(UI_OFFER), Some("Choose \"FaceTime HD Camera\" for \"Camera\" in Safari?")));
        let offer = n["offer"].clone();
        assert_eq!((offer["app"].as_str(), offer["page"].as_str(), offer["steps"].as_u64()), (Some("safari"), Some("site:discord.com/app"), Some(2)));
        assert!(offer["pending"]["combo_ref"].is_null() && offer["path"].is_array());
        drop(b);
        assert!(sent.iter().all(|r| r["confirmed"].is_null()), "nothing confirmed before the yes");
        // The yes: the next run approves exactly that change.
        let mut sent = vec![];
        let mut yes = Session { checked: true, said: "discord".into(), ..Session::after(Some(true), Some(&offer)) };
        let mut b = browser_bridge(&mut sent);
        let o = yes.call(Os::MacOs, &json!({"op": "open", "app": "safari", "site": "discord.com/app"}), &mut b);
        assert_eq!(o["ok"], true);
        let done = yes.call(Os::MacOs, &json!({"op": "act", "ref": "i7", "action": "select"}), &mut b);
        assert_eq!((done["ok"].as_bool(), done["change"].as_str()), (Some(true), Some("reversible")), "{done}");
        // Another change after it is asked again.
        let again = yes.call(Os::MacOs, &json!({"op": "act", "ref": "i7", "action": "select"}), &mut b);
        assert_eq!(again["needs_user"]["kind"], UI_OFFER);
        drop(b);
        assert_eq!(sent[0]["path"], offer["path"], "the steps before go to the driver for undo");
        assert_eq!(sent.iter().filter(|r| r["confirmed"] == true).count(), 1);
        assert_eq!(yes.steps, 2 + 3, "steps carry over the question");
        let t = yes.summary().unwrap();
        assert_eq!(t["outcome"], "changed");
        // A no to a change: nothing more is done.
        let mut no = Session::after(Some(false), Some(&offer));
        assert_eq!(no.call(Os::MacOs, &json!({"op": "open", "app": "safari", "site": "discord.com/app"}), &mut browser_bridge(&mut vec![]))["error"], "refused");
        // Budgets: cost, and steps carried from earlier runs.
        let mut dear = Session { checked: true, cost: COST_CAP, ..Session::new(Some(true)) };
        assert_eq!(dear.call(Os::MacOs, &json!({"op": "read"}), &mut browser_bridge(&mut vec![]))["error"], "refused");
        let mut late = Session::after(Some(true), Some(&json!({"steps": MAX_STEPS, "secs": 0})));
        assert_eq!(late.call(Os::MacOs, &json!({"op": "read"}), &mut browser_bridge(&mut vec![]))["error"], "refused");
        let mut slow = Session::after(Some(true), Some(&json!({"steps": 0, "secs": BUDGET.as_secs()})));
        assert_eq!(slow.call(Os::MacOs, &json!({"op": "read"}), &mut browser_bridge(&mut vec![]))["error"], "refused");
    }

    /// The rules' Safari steps become the offer to look (#23's answer, then #24's deeper step); a page not allowed
    /// leaves the answer as it was.
    #[test]
    fn rules_offer_the_look_instead_of_steps() {
        let mut out = crate::agent::Outcome { summary: "Allow the camera for discord.com in Safari's settings:".into(), steps_for_user: vec!["Click Camera.".into()], os_limit: true, ..Default::default() };
        assert!(look_offer(&mut out, Os::MacOs, "safari", "camera"));
        assert_eq!((out.summary.as_str(), out.os_limit, out.steps_for_user.len()), ("May Autoheal take control of Safari for a moment to look at its settings?", false, 0));
        let offer = out.needs_user.as_ref().unwrap()["offer"].clone();
        assert_eq!((offer["app"].as_str(), offer["page"].as_str()), (Some("safari"), Some("camera")));
        assert!(out.details.contains("Click Camera."));
        // A no: the rules' steps back as they were, without the lock line.
        let mut no = crate::agent::Outcome::default();
        assert!(declined_look(Some(&offer), &mut no));
        assert_eq!((no.summary.as_str(), no.steps_for_user.clone(), no.os_limit), ("Allow the camera for discord.com in Safari's settings:", vec!["Click Camera.".to_string()], false));
        assert!(!declined_look(Some(&json!({"app": "settings", "page": "colors"})), &mut crate::agent::Outcome::default()));
        let mut site = crate::agent::Outcome::default();
        assert!(look_offer(&mut site, Os::MacOs, "safari", "site:discord.com"));
        assert_eq!(site.summary, "May Autoheal open discord.com in Safari and look at its settings?");
        let mut no = crate::agent::Outcome { summary: "x".into(), ..Default::default() };
        assert!(!look_offer(&mut no, Os::Windows, "safari", "camera"));
        assert_eq!((no.summary.as_str(), no.needs_user.is_none()), ("x", true));
        assert_eq!((browser_app("Google Chrome"), browser_app("Microsoft Edge"), browser_app("Opera")), (Some("chrome"), Some("edge"), None));
    }

    /// A Mac whose GUI answers `apply` with `answer`.
    struct Gui(Value, Vec<Value>);
    impl crate::agent::Machine for Gui {
        fn os(&self) -> Os {
            Os::MacOs
        }
        fn tools(&self) -> Vec<Value> {
            vec![]
        }
        fn run_rules(&mut self, _: &str, _: bool) -> Value {
            json!({})
        }
        fn call(&mut self, _: &str, _: &Value) -> Value {
            json!({})
        }
        fn powershell(&mut self, _: &str, _: Option<&str>) -> Value {
            json!({})
        }
        fn rollback(&mut self) -> Value {
            json!({})
        }
        fn ui(&mut self, req: &Value) -> Result<Value, String> {
            self.1.push(req.clone());
            Ok(self.0.clone())
        }
        fn ui_on(&self) -> bool {
            true
        }
    }

    /// The yes to a named change: sent to the GUI as that one change with its recorded steps; a setting that doesn't
    /// show it afterwards is not fixed; a way that is gone leaves it to the model, still approved, with a note.
    #[test]
    fn a_yes_is_applied_by_the_gui_and_read_back() {
        let pending = json!({"kind": "choose", "word": "item", "label": "Erlauben", "action": "select", "value": null, "combo": "discord.com"});
        let offer = json!({"app": "safari", "page": "camera", "pending": pending, "path": [{"word": "button", "label": "Websites", "action": "invoke"}], "steps": 4, "secs": 9});
        let run = |answer: Value| {
            let mut m = Gui(answer, vec![]);
            let mut s = Session::after(Some(true), Some(&offer));
            let (mut out, mut trace) = (crate::agent::Outcome::default(), vec![]);
            let done = s.confirmed_change(&mut m, Some(&offer), &mut out, &mut trace);
            (done, s, out, m.1)
        };
        let (done, s, out, sent) = run(json!({"ok": true, "verified": true, "changed": true, "app": "Safari", "now": "[x1] list box \"discord.com\" collapsed = \"Erlauben\"", "change": "reversible", "undo": {"kind": "choose"}}));
        assert!(done && s.approved.is_none());
        assert_eq!(sent, [json!({"op": "apply", "app": "safari", "page": "camera", "path": offer["path"], "confirm": pending})]);
        assert_eq!((out.status.as_str(), out.summary.as_str(), out.applied.len()), ("fixed", "Chosen in Safari: \"Erlauben\" for \"discord.com\"", 1));
        assert_eq!((s.steps, s.summary().unwrap()["outcome"].as_str()), (5, Some("changed")));
        let (done, _, out, _) = run(json!({"ok": true, "verified": true, "changed": false, "change": "none", "app": "Safari", "now": "[x1] list box \"discord.com\" = \"Erlauben\""}));
        assert!(done && out.status == "fixed" && out.applied.is_empty() && out.summary.contains("already"), "{out:?}");
        // Read back as something else: not fixed, never claimed.
        let (done, s, out, _) = run(json!({"ok": false, "error": "not_verified", "app": "Safari", "now": "[x1] list box \"discord.com\" = \"Fragen\""}));
        assert!(done && s.approved.is_none());
        assert_eq!((out.status.as_str(), out.applied.len()), ("failed", 0));
        assert!(!out.summary.starts_with("Chosen"), "{}", out.summary);
        // The way there is gone (or an older GUI): the model, with a note, the yes still approving that change.
        for gone in [json!({"ok": false, "error": "not_found", "message": "That setting is not where it was."}), json!({"ok": false, "error": "bad_request", "message": "Unknown op \"apply\"."})] {
            let (done, s, out, _) = run(gone);
            assert!(!done && s.approved.is_some() && out.status.is_empty());
            assert!(s.note.as_deref().unwrap().contains("could not make that change by itself"));
        }
        let (done, s, _, _) = run(json!({"ok": false, "error": "user_took_control", "message": "x"}));
        assert!(!done && s.stopped.is_some());
        // The yes keeps the switch's state before, so it is the other one that is made.
        let mut sent = vec![];
        let mut b = Session { checked: true, said: "discord".into(), ..Session::new(Some(true)) };
        let mut toggle = |req: &Value| -> Result<Value, String> {
            sent.push(req.clone());
            Ok(match req["op"].as_str() {
                Some("act") => json!({"ok": false, "error": "needs_confirm", "app": "Safari", "path": [], "confirm": {"kind": "toggle", "word": "toggle", "label": "Camera", "action": "toggle", "value": null, "on": true}}),
                _ => json!({"ok": true, "outline": "x"}),
            })
        };
        b.call(Os::MacOs, &json!({"op": "open", "app": "safari"}), &mut toggle);
        let q = b.call(Os::MacOs, &json!({"op": "act", "ref": "c1", "action": "toggle"}), &mut toggle);
        assert_eq!(q["needs_user"]["offer"]["pending"]["on"], true);
        assert_eq!(q["needs_user"]["prompt"], "Switch off \"Camera\" in Safari?");
    }

    /// Gate f278af4: an open carrying an element ({"op": "open", "page": "camera", "ref": "c3", "value": "Erlauben"}) is
    /// told the act it meant, reaches nothing, and counts toward the steps.
    #[test]
    fn an_open_with_a_ref_is_told_to_act() {
        let mut sent = vec![];
        let mut s = Session { checked: true, ..Session::new(Some(true)) };
        let bad = json!({"op": "open", "page": "camera", "ref": "c3", "value": "Erlauben"});
        let r = s.call(Os::MacOs, &bad, &mut ok_bridge(&mut sent));
        assert_eq!(r["error"], "bad_request");
        assert!(r["message"].as_str().unwrap().contains(r#"{"op": "act", "ref": "c3", "action": "select"}"#), "{r}");
        assert!(sent.is_empty());
        for _ in 1..MAX_STEPS {
            s.call(Os::MacOs, &bad, &mut ok_bridge(&mut sent));
        }
        assert_eq!(s.call(Os::MacOs, &bad, &mut ok_bridge(&mut sent))["error"], "refused", "the steps run out");
        assert_eq!(s.summary().unwrap()["outcome"], "stopped");
        let odd = s.call(Os::MacOs, &json!({"op": "open", "ref": "c3; rm -rf"}), &mut ok_bridge(&mut sent));
        assert!(!odd.to_string().contains("rm -rf"));
    }

    #[test]
    fn browser_questions_and_report_lines() {
        let c = |v: Value| change_prompt(&v, "Chrome");
        assert_eq!(c(json!({"kind": "toggle", "label": "Camera", "on": false})), "Switch on \"Camera\" in Chrome?");
        assert_eq!(c(json!({"kind": "toggle", "label": "Camera", "on": true})), "Switch off \"Camera\" in Chrome?");
        assert_eq!(c(json!({"kind": "choose", "label": "Allow", "combo": "meet.google.com"})), "Choose \"Allow\" for \"meet.google.com\" in Chrome?");
        assert_eq!(c(json!({"kind": "choose", "label": "Allow"})), "Choose \"Allow\" in Chrome?");
        assert_eq!(c(json!({"kind": "value", "label": "Volume", "value": "80"})), "Set \"Volume\" to \"80\" in Chrome?");
        assert_eq!(c(json!({"kind": "click", "label": "Allow"})), "Click \"Allow\" in Chrome?");
        let long = c(json!({"kind": "choose", "label": "x".repeat(300), "combo": "y".repeat(300)}));
        assert!(long.chars().count() <= autoheal_core::SHORT_LINE, "{long}");
        let act = json!({"op": "act", "ref": "i2", "action": "select"});
        let said = |now: &str, undo: Value| change(&act, &json!({"ok": true, "app": "Safari", "now": now, "change": "reversible", "undo": undo})).unwrap();
        assert_eq!(said("[x1] list box \"Camera\" collapsed = \"FaceTime HD Camera\"", json!({})), ("Chosen in Safari: \"FaceTime HD Camera\" for \"Camera\"".into(), true));
        assert_eq!(said("[c1] toggle \"Camera\" on", Value::Null), ("Switched on in Safari: \"Camera\" (no undo)".into(), false));
        let tr = autoheal_core::i18n::tr;
        assert_eq!(tr("Chosen in Safari: \"FaceTime HD Camera\" for \"Camera\"", "de"), "In Safari gewählt: \"FaceTime HD Camera\" für \"Camera\"");
        assert_eq!(tr("May Autoheal open discord.com in Safari and look at its settings?", "de"), "Darf Autoheal discord.com in Safari öffnen und sich die Einstellungen ansehen?");
        assert_eq!(without_page(&json!({"ok": true, "outline": "window \"Discord\"", "now": "x"})), json!({"ok": true, "outline": "[page text not kept]", "now": "x"}));
    }

    /// Gate meet-problem-windows-ui (0.8.4): Meet's own Settings button and Audio tab pressed, nothing changed, then
    /// steps. Moving between pages leaves ui idle, so the browser look's nudges still apply; a real change doesn't.
    #[test]
    fn moving_between_pages_is_no_change() {
        let mut s = Session::new(Some(true));
        let mut nav = |r: &Value| -> Result<Value, String> {
            Ok(match r["op"].as_str() {
                Some("act") => json!({"ok": true, "change": "none", "now": "[a1] tab \"Audio\""}),
                _ => json!({"ok": true, "outline": "window \"Google Meet\"\n[a1] tab \"Audio\"\n"}),
            })
        };
        s.call(Os::Windows, &json!({"op": "open", "app": "chrome", "site": "meet.google.com"}), &mut nav);
        let r = s.call(Os::Windows, &json!({"op": "act", "ref": "a1", "action": "select"}), &mut nav);
        assert_eq!(r["ok"], true, "{r}");
        assert!(s.idle(), "a tab is no change");
        let mut set = |_: &Value| -> Result<Value, String> { Ok(json!({"ok": true, "change": "reversible", "now": "[c1] toggle \"Camera\" on"})) };
        s.call(Os::Windows, &json!({"op": "act", "ref": "c1", "action": "toggle"}), &mut set);
        assert!(!s.idle(), "a switch is a change");
    }
}
