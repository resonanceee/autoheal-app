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
//!
//! A browser (`App::browser`) has stricter rules, here and not only in the prompt: only its web page is read (the
//! platform leaves out tabs and toolbars), through `outline::web` (conversations dropped, field values and payment
//! fields hidden, the user's names masked); a page of another site than the one opened, or of the browser's
//! passwords, payment or profile settings, is not read (`off_site`, `page_not_allowed`); controls that send, buy,
//! delete or sign in or out are never pressed (`denied`); nothing is typed but into the settings search box
//! (`no_typing`); and every change (a switch, a choice, a value, a button that commits) is answered
//! `{"ok":false,"error":"needs_confirm","confirm":{…}}` without doing it, until the request carries `"confirmed":true`,
//! which only the agent sets after the user's yes to that change. Moving between pages is no change; those steps are
//! kept (`path`) so an undo finds its way back to the setting.
//!
//! Any other app (`App::Other`) is read like a web page (`outline::web`), its window title left out of the outline;
//! a control that buys or pays is never pressed (`denied`), one that sends, deletes, signs in or out, installs and the
//! like answers `needs_confirm` until confirmed (`other_check`), anything else (moving between pages, its own
//! switches and choices) is done after the task's one yes; nothing is typed but into a search box (`no_typing`).
//!
//! In any app or settings page that doesn't ask first for every change, signing out, switching or removing an account,
//! deleting, resetting, uninstalling and forgetting every device (`allow::destructive`) are refused (`denied`) unless
//! the act carries that kind in `asked`, which the agent sets from the user's own words (issue #58).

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
    /// The tree of the last outline (a browser's after `outline::web`): what an element sits in.
    tree: Option<Node>,
    /// A browser: the steps between pages since it was opened (`{"word","label","action"}`), for undo.
    path: Vec<Value>,
    /// Internet Accounts: the user said yes to Delete Account and it was pressed, so the button of macOS's own "are
    /// you sure" after it is that same change, not asked again.
    deleting: bool,
    /// The button (OK, Done) that confirms the sheet a switch was just changed in (`commit`): pressing it is part of
    /// that change, and its undo presses it too.
    commit: Option<String>,
    /// The switch (word, label) `commit` confirms.
    committing: Option<(String, String)>,
    /// Switches (word, label) whose sheet closed on its OK with no authorization prompt: macOS saved them, and
    /// `read_back` reads them without opening their sheet again (owner's Mac, the takeover fix build: Details opened a second time).
    saved: Vec<(String, String)>,
    /// The list box opened last on a page that doesn't ask first (its ref, label and choice then): a choice picked
    /// next is checked against it (`chosen`).
    combo: Option<(String, String, Option<String>)>,
    /// The menus open now (labels, outermost first): a switch in one is undone by opening them again.
    menus: Vec<String>,
    /// A classic dialog (Control Panel) had a change applied: `finish` closes it with its OK.
    applied: Option<App>,
    /// Set when the user takes back control (mouse moved, Esc): every later request is refused.
    pub stop: Arc<AtomicBool>,
    /// The router log reader's session (issue #45, `open` with `read_only`): links, menu items, tabs and Refresh only.
    read_only: bool,
    /// The destructive kinds the user's own words asked for (`allow::asked_destructive`), sent by the agent with each
    /// act, never by the model: only those are pressed (`act`).
    asked: Vec<String>,
    /// Between two looks while waiting for a window or for it to settle.
    pub poll: Duration,
    pub open_timeout: Duration,
    pub settle_timeout: Duration,
}

/// The button that confirms a sheet (`Driver::commit`), in the languages Autoheal has texts for.
static COMMIT: std::sync::LazyLock<regex::Regex> =
    std::sync::LazyLock::new(|| regex::Regex::new(r"(?i)^(ok|done|fine|fatto|fertig|готово)$").expect("valid"));

/// A classic dialog's Apply (Windows property sheets save a change only with it or OK).
static APPLY: std::sync::LazyLock<regex::Regex> =
    std::sync::LazyLock::new(|| regex::Regex::new(r"(?i)^(apply|applica|übernehmen|применить)$").expect("valid"));

/// The buttons that apply, cancel or close a dialog: pressing one is no change of its own (the change is the switch or
/// choice before it; the Windows test of 0.8.5 listed "Apply" as a change with no undo). An OK is one only after a
/// change applied in that dialog (`applied`): alone it may commit something (a sheet's OK).
static DIALOG: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
    regex::Regex::new(r"(?i)^(apply|applica|übernehmen|применить|cancel|annulla|abbrechen|отмена|отменить|close|chiudi|schließen|закрыть)$").expect("valid")
});

/// Containers whose items are choices (a list box's or a menu's): picking one is a change.
static POPUP: std::sync::LazyLock<regex::Regex> =
    std::sync::LazyLock::new(|| regex::Regex::new(r"(?i)^(ax)?(list ?box|menu|popup|combobox)$").expect("valid"));

/// The nodes from `tree`'s root down to the one with `key`, that one last.
fn ancestors<'a>(tree: &'a Node, key: &str) -> Option<Vec<&'a Node>> {
    if tree.key == key {
        return Some(vec![tree]);
    }
    tree.children.iter().find_map(|c| ancestors(c, key)).map(|mut v| {
        v.insert(0, tree);
        v
    })
}

/// The browser change `c` (`browser_check`) is what `shown` already shows: a list box's choice its value (`before`),
/// another choice selected or on, a value the same. A switch always flips, a click always does something.
fn already_set(c: &Value, shown: &Shown) -> bool {
    let l = outline::parse(&shown.line);
    match c["kind"].as_str() {
        Some("choose") if c["combo"].is_string() => c["before"].is_string() && c["before"] == c["label"],
        Some("choose") => l.is_some_and(|l| l.selected || l.on == Some(true)),
        Some("value") => c["value"].is_string() && l.and_then(|l| l.value) == c["value"].as_str().map(String::from),
        _ => false,
    }
}

/// macOS asks for the user's Touch ID or password (`allow::auth_prompt`, or the platform sees its prompt window).
pub fn needs_auth() -> Fail {
    Fail::new("needs_auth", "macOS is asking for the user's Touch ID or password to allow this: Autoheal never reads or operates that prompt. It stays open for the user.")
}

/// How the setting an undo puts back (`u`) reads once it is back: `{"restore": u, "now": its line}` for `check`.
pub fn undo_check(u: &Value) -> Value {
    let (word, label) = (u["word"].as_str().unwrap_or(""), u["label"].as_str().unwrap_or(""));
    let now = match u["kind"].as_str() {
        Some("toggle") => format!("[c0] {word} \"{label}\" {}", if u["on"] == true { "on" } else { "off" }),
        Some("choose") | Some("value") => format!("[x0] {word} \"{label}\" = \"{}\"", u["value"].as_str().unwrap_or("")),
        _ => format!("[i0] {word} \"{label}\" selected"),
    };
    json!({"restore": u, "now": now})
}

/// The menus an undo opens to reach its switch (`menu`), outermost first.
fn menu_chain(u: &Value) -> Option<Vec<String>> {
    let m: Vec<String> = u["menu"].as_array()?.iter().filter_map(Value::as_str).map(String::from).collect();
    (!m.is_empty()).then_some(m)
}

/// Buttons that only lead to another page of the app (Windows 11's Notepad's Settings, where Word wrap now is: the Windows
/// re-run listed it as a change with no undo; Teams' Settings and more in a gate run): moving between pages, no change.
static NAV: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
    regex::Regex::new(r"(?i)^(settings|options|preferences|back|more|more options|settings and more|menu|open navigation|impostazioni|opzioni|preferenze|indietro|altro|altre opzioni|impostazioni e altro|einstellungen|optionen|zurück|mehr|weitere optionen|einstellungen und mehr|настройки|параметры|назад|ещё|еще|другие параметры|настройки и другое)$").expect("valid")
});

/// A dialog's OK.
static OK: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| regex::Regex::new(r"(?i)^ok$").expect("valid"));

/// The first button of `o` whose label matches `re` and that is not disabled.
fn enabled_button(o: &Outline, re: &regex::Regex) -> Option<Line> {
    o.text.lines().filter(|l| !l.trim_end().ends_with("(disabled)")).filter_map(outline::parse).find(|l| l.word == "button" && re.is_match(&l.label))
}

/// The window a change was made in is closed: nothing to put back or read there.
fn window_gone(t: &Target) -> Fail {
    Fail::new("window_gone", format!("The {} window the change was made in is closed, so that change went with it.", t.label()))
}

fn fail(f: Fail) -> Value {
    json!({"ok": false, "error": f.code, "message": f.message})
}

/// The choice selected among the items under `n` (an open list box that shows no value of its own).
fn chosen_under(n: &Node) -> Option<String> {
    let mut sel = vec![];
    n.children.iter().for_each(|c| selected(c, &mut sel));
    sel.into_iter().next()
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
            tree: None,
            path: vec![],
            deleting: false,
            commit: None,
            committing: None,
            saved: vec![],
            combo: None,
            menus: vec![],
            applied: None,
            stop: Arc::new(AtomicBool::new(false)),
            read_only: false,
            asked: vec![],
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
            "open" => {
                // Read-only: only for the router's own pages, and it stays on until another open.
                self.read_only = req["read_only"] == true;
                if self.read_only && !req["page"].as_str().is_some_and(|p| p.starts_with("router:")) {
                    Err(Fail::new("not_allowed", "Read-only pages are the home router's own (router:<its address>)."))
                } else {
                    self.open(req["app"].as_str().unwrap_or(""), req["page"].as_str(), &req["path"])
                }
            }
            "read" => self.read(req["full"] == true),
            "popups" => self.popups(req["app"].as_str().unwrap_or("")),
            "login" => self.login(req["secret"].as_str().unwrap_or("")),
            "act" => {
                self.asked = req["asked"].as_array().into_iter().flatten().filter_map(Value::as_str).map(String::from).collect();
                self.act(
                    req["ref"].as_str().unwrap_or(""),
                    req["action"].as_str().unwrap_or(""),
                    req["value"].as_str(),
                    req["confirmed"] == true,
                )
            }
            // Undo of an earlier run's change (the service's rollback): never from the model.
            // macOS asks for the user's approval to put it back (Low Data Mode on macOS 26): the prompt stays theirs,
            // and `check` says how to read the setting back once they have approved.
            "undo" => self.undo(&req["restore"]).or_else(|f| if f.code == "needs_auth" { Ok(json!({"ok": false, "error": f.code, "message": f.message, "check": undo_check(&req["restore"])})) } else { Err(f) }),
            // A change of this task read afresh for the answer (`read_back`): never from the model.
            "check" => self.read_back(&req["restore"], req["now"].as_str().unwrap_or("")),
            // The user's yes to one browser change Autoheal asked about (`needs_confirm`): never from the model.
            "apply" => self.apply(req["app"].as_str().unwrap_or(""), req["page"].as_str(), &req["path"], &req["confirm"]),
            // The user's yes to "Turn on Signal for you?" (app_media_access): never from the model.
            "grant" => self.grant(req["device"].as_str().unwrap_or(""), req["app"].as_str().unwrap_or("")),
            // The user's yes to "Bluetooth is switched off. Switch it on?" (a Mac): never from the model.
            "bluetooth_on" => self.bluetooth_on(),
            // The run is over (the GUI's `end`): a classic dialog changed and applied is closed with its OK.
            "finish" => Ok(self.finish()),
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
                Ok(tree) if allow::auth_prompt(&tree) => return Err(needs_auth()),
                Ok(tree) => {
                    let mut private = self.private.clone();
                    let tree = if app.browser() || app == App::Other { outline::web(tree, &mut private) } else { tree };
                    // Another app's window title may name a document or a conversation: checked, never shown.
                    let o = if app == App::Other {
                        outline::build(&Node { name: String::new(), ..tree.clone() }, &mut self.refs, Limits::default(), &private)
                    } else {
                        outline::build(&tree, &mut self.refs, Limits::default(), &private)
                    };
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

    /// The window may be read only when it isn't about passwords, accounts, privacy or security; a browser's only
    /// while it shows what `t` opened (the site, or its own settings).
    fn allowed(t: Option<&Target>, tree: &Node) -> Result<(), Fail> {
        let mut sel = vec![];
        selected(tree, &mut sel);
        let sel: Vec<&str> = sel.iter().map(String::as_str).collect();
        let ok = match t.filter(|t| t.app.browser()) {
            _ if t.is_some_and(|t| t.app == App::Other) => allow::other_page_allowed(&tree.name, &sel),
            Some(t) => {
                let here = match (&tree.url, allow::site_host(&t.page)) {
                    (Some(u), _) => allow::on_target(u, t),
                    // Safari's Settings window has no address; a site always has one.
                    (None, site) => t.app == App::Safari && site.is_none(),
                };
                if !here {
                    let what = allow::site_host(&t.page).map_or_else(|| format!("{}'s settings", t.app.label()), String::from);
                    return Err(Fail::new("off_site", format!("{} shows another page than {what}: Autoheal reads only the website the user named and the browser's settings. Open it again or give the user steps.", t.app.label())));
                }
                // A router page may be about its Wi-Fi password: what Autoheal may do there is decided per act.
                allow::router_host(&t.page).is_some() || allow::browser_page_allowed(tree.url.as_deref(), &tree.name, &sel)
            }
            None => allow::page_allowed_on(t, &tree.name, &sel),
        };
        if ok {
            Ok(())
        } else {
            Err(Fail::new(
                "page_not_allowed",
                "This page is about passwords, accounts, payment, privacy or security: Autoheal leaves it to the user. Go back or give the user steps.",
            ))
        }
    }

    /// Opens `t` and reads it. A browser already showing it (the user's yes to a change came in between) is read as it
    /// is, not opened again; `path`: the steps that led there before (the agent passes them on).
    fn enter(&mut self, t: &Target, path: &Value) -> Result<(Node, Outline), Fail> {
        if t.app.browser()
            && let Ok((tree, o)) = self.look(t.app, Duration::ZERO)
            && Self::allowed(Some(t), &tree).is_ok()
        {
            self.path = path.as_array().cloned().unwrap_or_default();
            return Ok((tree, o));
        }
        self.p.launch(t)?;
        self.path.clear();
        self.commit = None;
        // A browser shows the page it had until the new one loads: read until it is the one opened.
        let end = Instant::now() + self.open_timeout;
        loop {
            let (tree, o) = self.look(t.app, self.open_timeout)?;
            match Self::allowed(Some(t), &tree) {
                Err(f) if f.code == "off_site" && Instant::now() < end => std::thread::sleep(self.poll),
                Err(f) => return Err(f),
                Ok(()) => return Ok((tree, o)),
            }
        }
    }

    fn open(&mut self, app: &str, page: Option<&str>, path: &Value) -> Result<Value, Fail> {
        let t = allow::target(self.os, app, page).map_err(|e| Fail::new("not_allowed", e))?;
        let (tree, o) = self.enter(&t, path)?;
        self.app = Some(t.app);
        self.target = Some(t.clone());
        let text = o.text.clone();
        self.last = Some(o);
        self.tree = Some(tree);
        Ok(json!({"ok": true, "app": t.app.name(), "outline": text}))
    }

    /// The open popups (sheets, dialogs) of `app` (any other app, by its name), after opening it like `open`: each
    /// one's title, text and buttons (refs for `act`). `auth`: a password, sign-in or payment popup, which is never
    /// pressed (`allow::auth_prompt`).
    fn popups(&mut self, app: &str) -> Result<Value, Fail> {
        // By its name as another app: "Audacity" is no app of `allow::apps`, so `open` by that name was refused.
        let auth = match self.open(App::Other.name(), Some(app), &Value::Null) {
            Ok(_) => false,
            Err(f) if f.code == "needs_auth" => true,
            Err(f) => return Err(f),
        };
        if auth {
            return Ok(json!({"ok": true, "popups": [{"auth": true, "title": "", "text": "", "buttons": []}]}));
        }
        let tree = self.tree.clone().unwrap_or_default();
        Ok(json!({"ok": true, "popups": popups_in(&tree, &self.refs)}))
    }

    /// Types the router's password, which the user gave the app's own window (never the model, the journal or the
    /// report), into the router page's one password field and presses its login button (issue #41). Only on a router
    /// page; the answer is the page after it, never the password.
    fn login(&mut self, secret: &str) -> Result<Value, Fail> {
        if !self.router() {
            return Err(Fail::new("not_allowed", "Autoheal types a password only into the home router's login page."));
        }
        if secret.is_empty() || secret.len() > 128 {
            return Err(Fail::new("bad_request", "No router password given."));
        }
        let app = self.app.ok_or_else(|| Fail::new("not_open", "Open the router page first (op open)."))?;
        let (tree, _) = self.look(app, self.settle_timeout)?;
        let mut fields = vec![];
        find(&tree, &|n| n.secret, &mut fields);
        let [field] = fields.as_slice() else {
            return Err(Fail::new("no_login", "The router page shows no single password field to log in with."));
        };
        self.p.act(&field.key, Act::SetValue, Some(secret))?;
        let mut buttons = vec![];
        find(&tree, &|n| n.role == Role::Button && allow::router_login_button(&n.name), &mut buttons);
        if let Some(b) = buttons.first() {
            self.p.act(&b.key, Act::Invoke, None)?;
        }
        std::thread::sleep(self.settle_timeout.min(Duration::from_secs(3)));
        let (tree, o) = self.look(app, self.settle_timeout)?;
        let text = o.text.clone();
        // Logged in once the login field and its button are gone (a settings page may have password fields of its own).
        let mut left = vec![];
        find(&tree, &|n| n.key == field.key || (n.role == Role::Button && allow::router_login_button(&n.name)), &mut left);
        let logged_in = left.is_empty();
        self.last = Some(o);
        self.tree = Some(tree);
        Ok(json!({"ok": true, "logged_in": logged_in, "outline": text}))
    }

    fn read(&mut self, full: bool) -> Result<Value, Fail> {
        let app = self
            .app
            .ok_or_else(|| Fail::new("not_open", "Open an app first (op open)."))?;
        let (tree, o) = self.look(app, self.settle_timeout)?;
        Self::allowed(self.target.as_ref(), &tree)?;
        let text = match (&self.last, full) {
            (Some(prev), false) => outline::diff(&prev.text, &o.text),
            _ => o.text.clone(),
        };
        self.last = Some(o);
        self.tree = Some(tree);
        Ok(json!({"ok": true, "outline": text}))
    }

    fn act(&mut self, r: &str, action: &str, value: Option<&str>, confirmed: bool) -> Result<Value, Fail> {
        let app = self
            .app
            .ok_or_else(|| Fail::new("not_open", "Open an app first (op open)."))?;
        let named = match action {
            "" => None,
            a => Some(Act::parse(a).ok_or_else(|| Fail::new("bad_request", format!("Unknown action \"{a}\".")))?),
        };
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
        // An act without its action (gate: GLM sent {"ref": "m6", "value": "Word wrap"} sixteen times): the one its
        // role takes, never guessed from the ref's letter (a ref stays with its element's key: macOS's Low Data Mode
        // switch was x1, and "select" on it looped 10 times).
        let act = named.unwrap_or_else(|| {
            let by_role = match shown.role {
                Role::Toggle => Act::Toggle,
                Role::ComboBox | Role::ListItem | Role::Radio | Role::Tab | Role::TreeItem => Act::Select,
                _ => Act::Invoke,
            };
            match shown.acts.as_slice() {
                [only] if !shown.acts.contains(&by_role) => *only,
                _ => by_role,
            }
        });
        // The router log reader (issue #45): it goes from page to page and reads, nothing else.
        if self.read_only {
            let label = outline::parse(&shown.line).map(|l| l.label).unwrap_or_default();
            let nav = matches!(shown.role, Role::Link | Role::MenuItem | Role::Tab | Role::TreeItem) || (shown.role == Role::Button && allow::refresh(&label));
            if !matches!(act, Act::Invoke | Act::Select) || !nav || allow::read_only_denied(&label) {
                return Err(Fail::new("read_only", format!("Autoheal only reads the router's pages here: it never presses \"{label}\".")));
            }
        }
        let action = act.name();
        let other = self.other();
        // Issue #58 (a Teams takeover pressed Sign out): signing out, switching or removing an account, deleting,
        // resetting, uninstalling are never part of a fix, so refused unless the user asked for exactly that; then the
        // usual yes still applies. Pages that ask first for every change (a browser, Internet Accounts) have their own.
        if matches!(act, Act::Invoke | Act::Select)
            && !self.confirms()
            && let Some(l) = outline::parse(&shown.line)
            && let Some(kind) = allow::destructive(&l.label, other)
            && !self.asked.iter().any(|a| a == kind)
        {
            return Err(Fail::new("denied", format!("Autoheal never presses \"{}\": signing out, switching or removing accounts, deleting, resetting and uninstalling are no part of a fix unless the user asked for exactly that. Leave it and take another way to the setting (a tab, a menu, the app's Settings), or finish.", l.label)));
        }
        // The button that opened the sheet still open (macOS keeps the window under a sheet in its tree: Wi-Fi's
        // Details… next to the sheet's OK): never pressed again, the sheet is read where it is.
        if act == Act::Invoke
            && shown.role == Role::Button
            && let Some(l) = outline::parse(&shown.line)
            && self.path.last().is_some_and(|s| s["word"] == l.word.as_str() && s["label"] == l.label.as_str())
            && self.sheet_open()
        {
            return Ok(json!({"ok": true, "change": "none", "changes": "no change", "now": shown.line, "message": format!("{r} opened the sheet that is open now: its settings are in this outline already. Don't press it again; read (op read) if needed.")}));
        }
        // Another app's text fields are hidden like a web page's: only a search box takes words.
        if other && act == Act::SetValue && shown.role == Role::TextField && !outline::parse(&shown.line).is_some_and(|l| allow::search_field(&l.label)) {
            return Err(Fail::new("no_typing", "Autoheal types only into an app's search box: messages, documents, names and passwords are the user's."));
        }
        // A router page's password field (a new Wi-Fi password): the user types it there, Autoheal asks them to and
        // waits (issue #41); its login password goes through `login`, never through an act.
        if shown.secret && matches!(act, Act::SetValue | Act::Focus) && self.router() {
            return Err(Fail::new("router_password", "The user types this password in the router page: Autoheal asks them to and waits for their Continue."));
        }
        if shown.secret && matches!(act, Act::SetValue | Act::Focus) {
            return Err(Fail::new(
                "secret_field",
                "That is a password field: Autoheal never types or reads passwords. The user does it.",
            ));
        }
        // A choice named on a list box (the Windows test of 0.8.5: select on the closed "Choose your mode" failed, a
        // step lost): opened and picked in one act.
        if shown.role == Role::ComboBox && (act == Act::Select || (act == Act::SetValue && !shown.acts.contains(&Act::SetValue))) {
            return self.pick(r, value, confirmed);
        }
        // An invoke on what only takes select (a browser's site row, a tab, a radio) is the same click: done as the
        // select (gate chrome-meet-camera-windows: every run's first invoke on Chrome's site row was refused, and runs
        // that gave up there handed the user steps).
        let act = if act == Act::Invoke && !shown.acts.contains(&act) && shown.acts.contains(&Act::Select) { Act::Select } else { act };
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
        // Checked confirmed or not: a yes never lets a purchase through.
        if let Some(c) = if other { self.other_check(act, &shown)? } else { None }
            && !confirmed
        {
            let label = self.target.as_ref().map_or("the app", |t| t.label()).to_string();
            return Ok(json!({"ok": false, "error": "needs_confirm", "message": "This can't be taken back or reaches others: Autoheal asks the user first.", "confirm": c, "app": label, "path": self.path}));
        }
        let choice = if self.confirms() {
            let c = self.check(&key, act, value, &shown)?;
            // A choice or value the setting already shows is no change: never asked (gate 6e4d620
            // chrome-meet-camera-windows asked to choose "Permission needed", the list box's only and current value).
            if let Some(c) = c.as_ref().filter(|c| already_set(c, &shown)) {
                let now = c["combo"].as_str().map_or_else(|| shown.line.clone(), |cb| format!("\"{cb}\" = \"{}\"", c["label"].as_str().unwrap_or("")));
                return Ok(json!({"ok": true, "change": "none", "changed": false, "now": now, "message": format!("Already set: {now}. Nothing to change and nothing to ask; if the problem is still there, this is not the setting: look elsewhere or finish.")}));
            }
            if let Some(c) = c.as_ref().filter(|_| !confirmed) {
                return Ok(json!({"ok": false, "error": "needs_confirm", "message": "This is a change: Autoheal asks the user first.", "confirm": c, "app": app.label(), "path": self.path}));
            }
            c
        } else {
            None
        };
        // A choice in a list box: what it showed before, and its ref, to read it after.
        let combo = choice.as_ref().filter(|c| c["kind"] == "choose").and_then(|c| c["combo_ref"].as_str()).map(String::from);
        let (mut change, mut undo) = self.reverse(r, act, &shown);
        if let (Some(c), Some(_)) = (&choice, &combo) {
            (change, undo) = match c["before"].as_str() {
                Some(b) => ("reversible", json!({"kind": "choose", "word": "list box", "label": c["combo"], "value": b})),
                None => ("irreversible", Value::Null),
            };
        }
        // On a page that asks first only a choice changes anything; an app's Settings menu item (`mac`) only opens a
        // window.
        if (self.confirms() && choice.is_none()) || key == "menu:settings" {
            (change, undo) = ("none", Value::Null);
        }
        // The OK or Done of the sheet a switch was just changed in: part of that change, not another one.
        let folded = !self.confirms()
            && shown.role == Role::Button
            && self.commit.take().is_some_and(|c| outline::parse(&shown.line).is_some_and(|l| l.label == c));
        let committing = self.committing.take().filter(|_| folded);
        if folded {
            (change, undo) = ("none", Value::Null);
        }
        // A choice in a list box on a page that doesn't ask first (Windows Settings' "Choose your mode", the taskbar's
        // alignment): the list box is read again after the act, and its choice before is the undo (`chosen`).
        let in_combo = (!self.confirms() && combo.is_none() && matches!(act, Act::Select | Act::Invoke) && matches!(shown.role, Role::ListItem | Role::MenuItem | Role::Radio))
            .then(|| self.combo_of(&key))
            .flatten();
        let menu = self.menu_of(&key, &shown);
        let path = self.path.clone();
        // A prompt that came up since the last look (macOS's authorization sheet over the window): nothing is pressed
        // under it.
        match self.p.snapshot(app) {
            Ok(t) if allow::auth_prompt(&t) => return Err(needs_auth()),
            Err(f) if f.code == "needs_auth" => return Err(f),
            _ => {}
        }
        self.p.act(&key, act, value)?;
        if !app.browser() && confirmed && choice.as_ref().is_some_and(|c| c["kind"] == "click") {
            self.deleting = true;
        }
        let (mut tree, mut o) = match self.look(app, self.settle_timeout) {
            // A dialog's OK, Cancel or Close closed its window: done, nothing more to read.
            Err(f) if f.code == "no_window" && shown.role == Role::Button && outline::parse(&shown.line).is_some_and(|l| DIALOG.is_match(&l.label) || OK.is_match(&l.label)) => {
                (self.last, self.tree, self.applied, self.combo) = (None, None, None, None);
                self.menus.clear();
                return Ok(json!({"ok": true, "change": change, "changes": "the window closed", "now": shown.line, "undo": Value::Null, "message": "The window closed."}));
            }
            r => r?,
        };
        // A switch can show its new state only a moment after the press (macOS 26's Wi-Fi Details read the old one for
        // two looks: the owner's Mac 0.8.4 pressed Low Data Mode again and reported the reverse): read until it shows
        // the other state, else say so, never the old state as the result.
        if let Some(was) = (act == Act::Toggle).then(|| outline::parse(&shown.line).and_then(|l| l.on)).flatten() {
            let state = |o: &Outline| o.shown.get(r).and_then(|s| outline::parse(&s.line)).and_then(|l| l.on);
            let end = Instant::now() + self.open_timeout;
            while state(&o) == Some(was) && Instant::now() < end {
                std::thread::sleep(self.poll);
                (tree, o) = self.look(app, self.settle_timeout)?;
            }
            if state(&o) == Some(was) {
                Self::allowed(self.target.as_ref(), &tree)?;
                let now = o.shown.get(r).map(|s| s.line.clone());
                (self.last, self.tree) = (Some(o), Some(tree));
                return Ok(json!({"ok": false, "error": "not_verified", "now": now, "message": format!("{r} still shows its state from before the press: read again (op read) before anything else, and don't press it again in this task.")}));
            }
        }
        Self::allowed(self.target.as_ref(), &tree)?;
        let mut at_combo = combo.clone();
        if let Some((cr, cl, before)) = in_combo
            && let Some(after) = o.shown.get(&cr).and_then(|s| outline::parse(&s.line))
            && after.value.is_some()
        {
            (change, undo) = match before {
                _ if after.value == before => ("none", Value::Null),
                Some(b) => ("reversible", json!({"kind": "choose", "word": "list box", "label": cl, "value": b})),
                None => ("irreversible", Value::Null),
            };
            at_combo = Some(cr);
        }
        if let (Some(t), Some(u)) = (&self.target, undo.as_object_mut()) {
            u.insert("app".into(), json!(t.app.name()));
            u.insert("page".into(), json!(t.page));
            if t.confirms() || t.app == App::Other || !path.is_empty() {
                u.insert("path".into(), json!(path));
            }
            // A switch in a menu (Notepad's View > Word wrap): its undo opens the menu again.
            if u.get("kind").is_some_and(|k| k == "toggle") && shown.role == Role::MenuItem && !menu.is_empty() {
                u.insert("menu".into(), json!(menu));
            }
            // Another app keeps such a setting per window (Notepad): its undo goes to that very window.
            if t.app == App::Other
                && let Some(w) = self.p.window()
            {
                u.insert("window".into(), json!(w));
            }
        }
        // The sheet closed on its OK and no prompt came up (`look` fails with one): macOS saved the switch.
        if let Some(c) = committing.filter(|_| !o.text.lines().filter_map(outline::parse).any(|l| l.word == "button" && COMMIT.is_match(&l.label))) {
            self.saved.push(c);
        }
        let prev = self
            .last
            .as_ref()
            .map(|p| p.text.clone())
            .unwrap_or_default();
        let at = at_combo.as_deref().unwrap_or(r);
        let gone_line = || outline::parse(&shown.line).map_or_else(|| "it is no longer shown".to_string(), |l| format!("{} \"{}\" is no longer shown", l.word, l.label));
        let changes = outline::diff(&prev, &o.text);
        let now = match o.shown.get(at) {
            Some(s) => s.line.clone(),
            // A button that led to another page (Update All, Save), or a step to another page (a sidebar item): what
            // was pressed, it has no state to show.
            None if (shown.role == Role::Button || change == "none") && at_combo.is_none() => shown.line.clone(),
            // A switch in a menu that closed on the press: the menu opened again to read it, then closed.
            None if undo.get("menu").is_some() => match outline::parse(&shown.line) {
                Some(l) => {
                    (self.last, self.tree) = (Some(o.clone()), Some(tree.clone()));
                    self.menu_line(app, &menu, &l.word, &l.label)?.unwrap_or_else(gone_line)
                }
                None => gone_line(),
            },
            None => gone_line(),
        };
        // A button whose press shows no difference at all did nothing to report (Notepad's Settings in the gate: a
        // look around, listed as a change with no undo).
        if change == "irreversible" && shown.role == Role::Button && changes == "no change" && !confirmed
            && outline::parse(&shown.line).is_some_and(|l| !allow::sensitive(&l.label) && !allow::commits(&l.label))
        {
            (change, undo) = ("none", Value::Null);
        }
        // The menus open now: opened by this act, or closed by it.
        if shown.role == Role::MenuItem && (act == Act::Expand || (act == Act::Invoke && shown.acts.contains(&Act::Expand))) {
            let l = outline::parse(&shown.line).map(|l| l.label).unwrap_or_default();
            self.menus = self.menu_of(&key, &shown).into_iter().chain([l]).collect();
        } else if act != Act::Scroll && act != Act::Focus {
            self.menus.clear();
        }
        if shown.role == Role::ComboBox && matches!(act, Act::Expand | Act::Invoke) && !self.confirms() {
            let l = outline::parse(&shown.line);
            let in_tree = || ancestors(&tree, &key).and_then(|mut v| v.pop()).and_then(chosen_under);
            self.combo = l.map(|l| (r.to_string(), l.label, l.value.or_else(in_tree)));
        } else if !matches!(act, Act::Scroll | Act::Focus) {
            self.combo = None;
        }
        // A classic dialog (Control Panel: Folder Options) keeps a change only once applied: Apply right away, as part
        // of the change, and its OK when the run ends (`finish`). The Windows test of 0.8.5 left it open with Apply
        // pressed, and the next open of it found no window.
        if change == "reversible" && self.target.as_ref().is_some_and(|t| t.app == App::WinControlPanel) {
            if let Some(b) = enabled_button(&o, &APPLY)
                && let Some(k) = self.refs.key(&b.r).map(String::from)
            {
                self.p.act(&k, Act::Invoke, None)?;
                (tree, o) = self.look(app, self.settle_timeout)?;
                undo["apply"] = json!(b.label);
            }
            if undo["apply"].is_string() || enabled_button(&o, &OK).is_some() {
                self.applied = Some(app);
            }
        }
        // A step between pages is kept for undo (a switch or a choice is not a step): in Settings only one that changes
        // nothing (a sidebar item, "Details…"). Opening a list box or a menu is no step: the undo opens it itself.
        if (self.confirms() || other || change == "none")
            && !folded
            && choice.is_none()
            && matches!(act, Act::Invoke | Act::Select)
            && !matches!(shown.role, Role::ComboBox | Role::MenuItem)
            && self.path.len() < 12
            && let Some(l) = outline::parse(&shown.line).filter(|l| l.label != "[account]" && !(l.word == "button" && (DIALOG.is_match(&l.label) || OK.is_match(&l.label))))
        {
            // A dialog's Apply, Cancel or OK leads nowhere: never a step (gate: Apply pressed first became the undo's
            // way to the check box, and its read-back pressed Cancel).
            self.path.push(json!({"word": l.word, "label": l.label, "action": act.name()}));
        }
        // A switch changed in a sheet opened on the way (Wi-Fi's network Details): the sheet's OK or Done confirms it.
        if change == "reversible" && !self.confirms() && !self.path.is_empty() && self.target.as_ref().is_none_or(|t| t.app != App::WinControlPanel)
            && let Some(c) = o.text.lines().filter_map(outline::parse).find(|l| l.word == "button" && COMMIT.is_match(&l.label))
        {
            undo["commit"] = json!(c.label);
            self.commit = Some(c.label);
            self.committing = outline::parse(&now).map(|l| (l.word, l.label));
        }
        self.last = Some(o);
        self.tree = Some(tree);
        let mut out = json!({"ok": true, "changes": changes, "now": now, "change": change, "undo": undo});
        if self.confirms() || other {
            out["path"] = json!(self.path);
        }
        // A browser's or another app's name goes in its report line ("Switched off in Safari"); a settings app's is
        // "Settings".
        if app.browser() {
            out["app"] = json!(app.label());
        } else if let Some(t) = self.target.as_ref().filter(|_| other) {
            out["app"] = json!(t.label());
        } else if self.target.as_ref().is_some_and(|t| t.app == App::WinControlPanel)
            && let Some(title) = self.tree.as_ref().map(|t| t.name.trim().to_string()).filter(|n| !n.is_empty())
        {
            // A Control Panel window's own name ("File Explorer Options"), for its report line: not "Settings".
            out["title"] = json!(title);
        }
        Ok(out)
    }

    /// The list box `key` sits in (the last tree), else the one opened last (`combo`): its ref, label and choice now.
    fn combo_of(&self, key: &str) -> Option<(String, String, Option<String>)> {
        let ups = self.tree.as_ref().and_then(|t| ancestors(t, key)).unwrap_or_default();
        let found = ups.iter().rev().skip(1).find(|n| n.role == Role::ComboBox).and_then(|cb| {
            let cr = self.refs.of_key(&cb.key)?;
            let l = self.last.as_ref()?.shown.get(cr).and_then(|s| outline::parse(&s.line))?;
            Some((cr.to_string(), l.label, l.value.or_else(|| chosen_under(cb))))
        });
        found.or_else(|| self.combo.clone())
    }

    /// The menus `key` is in (labels of its menu item ancestors, outermost first), else those open now (`menus`).
    fn menu_of(&self, key: &str, shown: &Shown) -> Vec<String> {
        if shown.role != Role::MenuItem {
            return vec![];
        }
        let ups = self.tree.as_ref().and_then(|t| ancestors(t, key)).unwrap_or_default();
        let named: Vec<String> = ups.iter().rev().skip(1).rev().filter(|n| n.role == Role::MenuItem && !n.name.trim().is_empty()).map(|n| n.name.trim().to_string()).collect();
        if named.is_empty() { self.menus.clone() } else { named }
    }

    /// Opens the menus `chain` (labels, outermost first) of the window read last, each expanded (or pressed).
    fn open_menus(&mut self, app: App, chain: &[String]) -> Result<(), Fail> {
        for m in chain {
            let item = self.last.as_ref().and_then(|o| o.text.lines().filter_map(outline::parse).find(|l| l.word == "menu item" && &l.label == m));
            let item = item.ok_or_else(|| Fail::new("not_found", format!("The menu \"{m}\" is not there any more.")))?;
            let shown = self.last.as_ref().and_then(|o| o.shown.get(&item.r)).cloned().ok_or_else(|| Fail::new("stale_ref", "The menu is gone."))?;
            if !shown.line.contains(" expanded") {
                let key = self.refs.key(&item.r).ok_or_else(|| Fail::new("stale_ref", "The menu is gone."))?.to_string();
                self.p.act(&key, if shown.acts.contains(&Act::Expand) { Act::Expand } else { Act::Invoke }, None)?;
            }
            let (tree, o) = self.look(app, self.settle_timeout)?;
            (self.last, self.tree) = (Some(o), Some(tree));
        }
        self.menus = chain.to_vec();
        Ok(())
    }

    /// Closes the menus `chain` again, innermost first, where they can be (best effort: a menu left open closes with
    /// the next click).
    fn close_menus(&mut self, app: App, chain: &[String]) {
        for m in chain.iter().rev() {
            let item = self.last.as_ref().and_then(|o| o.text.lines().find(|l| l.contains(" expanded") && outline::parse(l).is_some_and(|p| p.word == "menu item" && &p.label == m)).and_then(outline::parse));
            let key = item.as_ref().and_then(|i| self.refs.key(&i.r)).map(String::from);
            let can = item.as_ref().and_then(|i| self.last.as_ref()?.shown.get(&i.r)).is_some_and(|s| s.acts.contains(&Act::Collapse));
            if let Some(k) = key.filter(|_| can) {
                let _ = self.p.act(&k, Act::Collapse, None);
                if let Ok((tree, o)) = self.look(app, self.settle_timeout) {
                    (self.last, self.tree) = (Some(o), Some(tree));
                }
            }
        }
        self.menus.clear();
    }

    /// The line of the element (`word`, `label`) in the menus `chain`: opened, read, closed again.
    fn menu_line(&mut self, app: App, chain: &[String], word: &str, label: &str) -> Result<Option<String>, Fail> {
        self.open_menus(app, chain)?;
        let line = self.last.as_ref().and_then(|o| {
            let l = o.text.lines().filter_map(outline::parse).find(|l| l.word == word && l.label == label)?;
            o.shown.get(&l.r).map(|s| s.line.clone())
        });
        self.close_menus(app, chain);
        Ok(line)
    }

    /// A choice by its name on the list box `r` (`value`), as the user picks it: the list box opened, the choice
    /// selected (an act of its own, so it is checked and recorded as a choice). Without a value the list box is only
    /// opened, and the model picks from what it shows.
    fn pick(&mut self, r: &str, value: Option<&str>, confirmed: bool) -> Result<Value, Fail> {
        let acts = self.last.as_ref().and_then(|o| o.shown.get(r)).map(|s| s.acts.clone()).unwrap_or_default();
        let open = if acts.contains(&Act::Expand) {
            "expand"
        } else if acts.contains(&Act::Invoke) {
            "invoke"
        } else {
            return Err(Fail::new("unsupported_action", format!("{r} can't be opened; set_value its choice instead.")));
        };
        let opened = self.act(r, open, None, confirmed)?;
        let Some(want) = value.map(str::trim).filter(|v| !v.is_empty()) else {
            return Ok(json!({"ok": true, "change": "none", "changes": opened["changes"], "now": opened["now"], "message": format!("{r} is open: select the choice you want from it, or select {r} again with value set to that choice's name.")}));
        };
        let items: Vec<Line> = self.last.as_ref().map(|o| o.text.lines().filter_map(outline::parse).filter(|l| ["item", "menu item", "radio"].contains(&l.word.as_str())).collect()).unwrap_or_default();
        let Some(item) = self.choice_of(r, |l| outline::fold(l) == outline::fold(want)) else {
            let names: Vec<String> = items.iter().map(|l| format!("\"{}\"", l.label)).collect();
            return Err(Fail::new("not_found", format!("{r} has no choice called \"{want}\"; it shows: {}.", if names.is_empty() { "none".into() } else { names.join(", ") })));
        };
        let how = self.last.as_ref().and_then(|o| o.shown.get(&item.r)).map_or(vec![], |s| s.acts.clone());
        let r2 = item.r.clone();
        self.act(&r2, if how.contains(&Act::Select) { "select" } else { "invoke" }, None, confirmed)
    }

    /// The choice of the open list box `combo` (a ref) whose label passes `is`: one under that list box, else one under
    /// no list box at all (its open list, shown apart), never another list box's (Windows' Colors page shows each
    /// closed list's choice under it: the Undo of the app mode picked "Dark" under "Choose your mode").
    fn choice_of(&self, combo: &str, is: impl Fn(&str) -> bool) -> Option<Line> {
        let o = self.last.as_ref()?;
        let mine = self.refs.key(combo).map(String::from);
        let under = |l: &Line| -> Option<Option<String>> {
            let k = self.refs.key(&l.r)?;
            let ups = self.tree.as_ref().and_then(|t| ancestors(t, k)).unwrap_or_default();
            Some(ups.iter().rev().skip(1).find(|n| n.role == Role::ComboBox).map(|n| n.key.clone()))
        };
        let items: Vec<Line> = o.text.lines().filter_map(outline::parse).filter(|l| ["item", "menu item", "radio"].contains(&l.word.as_str()) && is(&l.label)).collect();
        items.iter().find(|l| under(l).flatten().is_some_and(|k| Some(k) == mine)).or_else(|| items.iter().find(|l| under(l).is_some_and(|k| k.is_none()))).cloned()
    }

    /// The run is over: a classic dialog it changed and applied is closed with its OK (unless the user took back
    /// control: then it stays theirs). Answers whether it was.
    pub fn finish(&mut self) -> Value {
        let Some(app) = self.applied.take().filter(|_| !self.stop.load(Ordering::SeqCst)) else { return json!({"ok": true, "closed": false}) };
        let Ok((_, o)) = self.look(app, Duration::ZERO) else { return json!({"ok": true, "closed": false}) };
        let ok = enabled_button(&o, &OK).and_then(|b| self.refs.key(&b.r).map(String::from));
        let closed = ok.is_some_and(|k| self.p.act(&k, Act::Invoke, None).is_ok());
        json!({"ok": true, "closed": closed})
    }

    /// The last outline shows a sheet's OK or Done (`COMMIT`).
    fn sheet_open(&self) -> bool {
        self.last.as_ref().is_some_and(|o| o.text.lines().filter_map(outline::parse).any(|l| l.word == "button" && COMMIT.is_match(&l.label)))
    }

    /// Every change asks the user first here (`Target::confirms`): a browser, Internet Accounts.
    fn confirms(&self) -> bool {
        self.target.as_ref().is_some_and(Target::confirms)
    }

    /// Any other app is open (`App::Other`).
    /// The run operates the home router's own admin page (`allow::router_host`).
    fn router(&self) -> bool {
        self.target.as_ref().is_some_and(|t| allow::router_host(&t.page).is_some())
    }

    fn other(&self) -> bool {
        self.target.as_ref().is_some_and(|t| t.app == App::Other)
    }

    /// Another app's rules for one press (`App::Other`): buying or paying is refused; a control whose press can't be
    /// taken back or reaches others (sending, deleting, signing in or out, installing...) is a change asked first,
    /// by name (`confirm`, as a browser's); anything else (pages, the app's own switches and choices) goes on.
    fn other_check(&self, act: Act, shown: &Shown) -> Result<Option<Value>, Fail> {
        if !matches!(act, Act::Invoke | Act::Select | Act::Toggle) {
            return Ok(None);
        }
        let l = outline::parse(&shown.line);
        let (word, label) = l.as_ref().map_or(("", String::new()), |l| (l.word.as_str(), l.label.clone()));
        let label = if label == "[account]" { String::new() } else { label };
        if allow::purchase(&label) {
            return Err(Fail::new("denied", format!("Autoheal never presses \"{label}\": buying and paying are the user's. Give the user steps if it is needed.")));
        }
        if !allow::sensitive(&label) {
            return Ok(None);
        }
        let kind = if shown.role == Role::Toggle { "toggle" } else { "click" };
        Ok(Some(json!({"kind": kind, "word": word, "label": label, "action": act.name(), "value": null, "on": l.as_ref().and_then(|l| l.on), "where": "app"})))
    }

    /// What one act on a page that `confirms` would change (`browser_check`, `accounts_check`), or why it is refused.
    fn check(&self, key: &str, act: Act, value: Option<&str>, shown: &Shown) -> Result<Option<Value>, Fail> {
        if self.app.is_some_and(App::browser) { self.browser_check(key, act, value, shown) } else { self.accounts_check(act, shown) }
    }

    /// Internet Accounts' rules for one act: nothing is typed (passwords, sign-in), adding an account, signing in or
    /// out and passwords are refused; a switch (Calendars, Mail...), a choice and a button that commits or deletes
    /// (Delete Account…) is a change, asked first with the account it is about (`account`: the window's title when it
    /// names one). Opening an account's page is no change.
    fn accounts_check(&self, act: Act, shown: &Shown) -> Result<Option<Value>, Fail> {
        let l = outline::parse(&shown.line);
        let (word, label) = l.as_ref().map_or(("", String::new()), |l| (l.word.as_str(), l.label.clone()));
        if act == Act::SetValue {
            return Err(Fail::new("no_typing", "Autoheal types nothing in Internet Accounts: names, addresses and passwords are the user's."));
        }
        if matches!(act, Act::Invoke | Act::Select | Act::Toggle) && allow::account_denied(&label) {
            return Err(Fail::new("denied", format!("Autoheal never presses \"{label}\" in Internet Accounts: adding accounts, signing in or out and passwords are the user's.")));
        }
        // A switch applies at once, so Done, OK and Cancel change nothing (Sequoia's account sheet closes with Done;
        // its "are you sure" after Delete Account is OK, Apple's Mac User Guide mh35565).
        let kind = match (shown.role, act) {
            (_, Act::Expand | Act::Collapse | Act::Focus | Act::Scroll) => None,
            (Role::Toggle, _) => Some("toggle"),
            (Role::Radio | Role::MenuItem, _) => Some("choose"),
            (Role::Button, Act::Invoke) if allow::deletes(&label) && !self.deleting => Some("click"),
            _ => None,
        };
        let Some(kind) = kind else { return Ok(None) };
        let mut c = json!({"kind": kind, "word": word, "label": label, "action": act.name(), "value": null, "on": l.as_ref().and_then(|l| l.on), "where": "internet_accounts"});
        if let Some(a) = self.account() {
            c["account"] = json!(a);
        }
        Ok(Some(c))
    }

    /// The account an Internet Accounts change is about: the row opened to get there (Sequoia shows the account in a
    /// sheet over the "Internet Accounts" window; macOS 26 on its own page), else a window title that names it.
    fn account(&self) -> Option<String> {
        static NAV: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
            regex::Regex::new(r"(?i)^\W*(details|dettagli|informazioni|einzelheiten|details anzeigen|подробн\w*|info|back|indietro|zurück|назад|done|fine|fatto|fertig|готово|ok)\W*$").expect("valid")
        });
        let usable = |n: &str| !n.trim().is_empty() && !NAV.is_match(n) && !allow::internet_accounts_name(n) && !n.contains("[account]");
        let from_path = self.path.iter().rev().filter_map(|s| s["label"].as_str()).find(|l| usable(l));
        from_path.map(|l| l.trim().to_string()).or_else(|| self.tree.as_ref().map(|t| t.name.trim().to_string()).filter(|n| usable(n)))
    }

    /// A browser's rules for one act on `key` (shown as `shown`): refused when it presses a control that sends, buys,
    /// deletes or signs in or out, types anywhere but the settings search box, or follows a link to another site. Ok:
    /// None when it only moves between pages, or what it would change (`confirm`): `kind` toggle, choose, value or
    /// click, the element's `word`, `label`, the `action` and `value`, and for a choice in a list box that list box's
    /// `combo` label, `combo_ref` and the value it shows `before`.
    fn browser_check(&self, key: &str, act: Act, value: Option<&str>, shown: &Shown) -> Result<Option<Value>, Fail> {
        let l = outline::parse(&shown.line);
        let (word, label) = l.as_ref().map_or(("", String::new()), |l| (l.word.as_str(), l.label.clone()));
        let label = if label == "[account]" { String::new() } else { label };
        // The log reader's links ("Ereignisprotokoll" has "isp" in it) were checked by `read_only_denied` already.
        if self.router() && !self.read_only && matches!(act, Act::Invoke | Act::Select | Act::Toggle) && allow::router_denied(&label) {
            return Err(Fail::new("denied", format!("Autoheal never presses \"{label}\" on a router page: only restarting the router and its Wi-Fi channel and password are Autoheal's. Give the user steps if it is needed.")));
        }
        if matches!(act, Act::Invoke | Act::Select | Act::Toggle) && allow::denied_control(&label) {
            return Err(Fail::new("denied", format!("Autoheal never presses \"{label}\" in a browser: sending, buying, deleting, signing in or out and the like are the user's. Give the user steps if it is needed.")));
        }
        let settings = self.target.as_ref().is_some_and(|t| allow::site_host(&t.page).is_none());
        if act == Act::SetValue && shown.role == Role::TextField && !(settings && allow::search_field(&label)) {
            return Err(Fail::new("no_typing", "Autoheal types nothing into web pages: only the browser's settings search box takes words."));
        }
        let ups = self.tree.as_ref().and_then(|t| ancestors(t, key)).unwrap_or_default();
        let node = ups.last().copied();
        if shown.role == Role::Link
            && let (Some(u), Some(t)) = (node.and_then(|n| n.url.as_deref()), &self.target)
            && u.starts_with("http")
            && !allow::on_target(u, t)
        {
            return Err(Fail::new("off_site", "That link leads to another website: Autoheal stays on the site the user named."));
        }
        let combo = ups.iter().rev().skip(1).find(|n| n.role == Role::ComboBox).copied();
        let popup = combo.is_some() || ups.iter().rev().skip(1).any(|n| POPUP.is_match(&n.hint));
        let kind = match (shown.role, act) {
            (_, Act::Expand | Act::Collapse | Act::Focus | Act::Scroll) => None,
            // The log reader's menu items and refresh only move between the router's pages (`read_only_denied`).
            _ if self.read_only => None,
            (Role::Toggle, _) => Some("toggle"),
            (Role::Radio, _) | (Role::MenuItem, _) => Some("choose"),
            (Role::ListItem, Act::Select | Act::Invoke) if popup => Some("choose"),
            (Role::Slider | Role::ComboBox, Act::SetValue | Act::Increment | Act::Decrement) => Some("value"),
            (Role::Button, Act::Invoke) if allow::commits(&label) || (self.router() && allow::router_restart(&label)) => Some("click"),
            _ => None,
        };
        let Some(kind) = kind else { return Ok(None) };
        let mut c = json!({"kind": kind, "word": word, "label": label, "action": act.name(), "value": value, "on": l.as_ref().and_then(|l| l.on)});
        if kind == "choose"
            && let Some(cb) = combo
            && let Some(cr) = self.refs.of_key(&cb.key)
            && let Some(cl) = self.last.as_ref().and_then(|o| o.shown.get(cr)).and_then(|s| outline::parse(&s.line))
        {
            c["combo"] = json!(cl.label);
            c["combo_ref"] = json!(cr);
            c["before"] = json!(cl.value);
        }
        Ok(Some(c))
    }

    /// Puts a list box (`label`) back to the choice `value`: opens it, picks that choice, reads it to check.
    fn choose(&mut self, label: &str, value: &str) -> Result<(), Fail> {
        let combo = |d: &Self| d.last.as_ref().and_then(|o| o.text.lines().filter_map(outline::parse).find(|l| l.word == "list box" && l.label == label));
        let gone = || Fail::new("not_found", "That setting is not on its page any more: it has to be changed back by hand.");
        let c = combo(self).ok_or_else(gone)?;
        if c.value.as_deref() == Some(value) {
            return Ok(());
        }
        let acts = self.last.as_ref().and_then(|o| o.shown.get(&c.r)).map(|s| s.acts.clone()).unwrap_or_default();
        let open = if acts.contains(&Act::Expand) { "expand" } else { "invoke" };
        self.act(&c.r, open, None, true)?;
        let pick = self.choice_of(&c.r, |l| l == value).ok_or_else(gone)?;
        let how = self.last.as_ref().and_then(|o| o.shown.get(&pick.r)).map_or(vec![], |s| s.acts.clone());
        self.act(&pick.r, if how.contains(&Act::Select) { "select" } else { "invoke" }, None, true)?;
        // The list box may show its new choice a moment later (the Windows re-run: "Choose your default app
        // mode" read Light once more, and the Undo said it did not go back while it did).
        let app = self.app.ok_or_else(gone)?;
        let end = Instant::now() + self.open_timeout;
        loop {
            let (_, o) = self.look(app, self.settle_timeout)?;
            self.last = Some(o);
            if combo(self).and_then(|c| c.value).as_deref() == Some(value) {
                return Ok(());
            }
            if Instant::now() >= end {
                return Err(Fail::new("failed", "The setting did not go back."));
            }
            std::thread::sleep(self.poll);
        }
    }

    /// What an act changes and how to put it back: a toggle, a radio choice, a list box's or slider's value are
    /// reversible (`undo` restores the state before); a button runs something with no known reverse; opening,
    /// scrolling, focusing and moving between pages change no setting.
    fn reverse(&self, r: &str, act: Act, shown: &Shown) -> (&'static str, Value) {
        // A button ending in an ellipsis opens a window or sheet for more (Apple's and Microsoft's guidelines: Wi-Fi's
        // "Details…"); what is changed there is reported itself.
        if shown.role == Role::Button && outline::parse(&shown.line).is_some_and(|l| l.label.ends_with('…') || l.label.ends_with("...") || DIALOG.is_match(&l.label) || NAV.is_match(&l.label) || (self.applied.is_some() && OK.is_match(&l.label))) {
            return ("none", Value::Null);
        }
        // A menu that opens (Notepad's View): moving through menus, no change.
        if shown.role == Role::MenuItem && act == Act::Invoke && shown.acts.contains(&Act::Expand) {
            return ("none", Value::Null);
        }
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
            // A switch, a classic dialog's check box (Folder Options' tree), a menu's check mark (Notepad's Word wrap):
            // whatever shows on or off.
            (Act::Toggle, _) | (Act::Invoke, Role::Toggle | Role::MenuItem | Role::TreeItem | Role::ListItem) if before.on.is_some() => {
                before.on.map(|on| json!({"kind": "toggle", "word": before.word, "label": before.label, "on": on}))
            }
            (Act::Select | Act::Invoke, Role::Radio) => self.chosen_before(r).map(|label| json!({"kind": "select", "word": "radio", "label": label})),
            (Act::SetValue | Act::Increment | Act::Decrement, Role::Slider | Role::ComboBox) => before.value.clone().map(|v| json!({"kind": "value", "word": before.word, "label": before.label, "value": v})),
            // Opening a list box by invoke is no choice (gate 37f0545 taskbar-left-windows-ui: "Chosen: Center (no
            // undo)" listed before the real choice).
            (Act::Expand | Act::Collapse | Act::Focus | Act::Scroll, _) | (Act::Select, Role::ListItem | Role::Tab | Role::TreeItem) | (Act::Invoke, Role::ComboBox) => {
                return ("none", Value::Null)
            }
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
            Self::allowed(Some(&t), &tree)?;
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
        let mut r = self.act(&l.r, "toggle", None, true)?;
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

    /// Makes the one browser change the user said yes to (`c`: `needs_confirm`'s `confirm`): opens its page again, goes
    /// the recorded steps (`path`) to the setting when it isn't shown, asks the act as the model's would and goes on
    /// only when it is that very change, then reads the setting back. Answers the act's result (`now`, `undo` with the
    /// path, for the journal) plus `changed`; `not_verified` when the setting doesn't show the value afterwards. A
    /// click is not done here: nothing to read back.
    fn apply(&mut self, app: &str, page: Option<&str>, path: &Value, c: &Value) -> Result<Value, Fail> {
        let t = allow::target(self.os, app, page).map_err(|e| Fail::new("not_allowed", e))?;
        let kind = c["kind"].as_str().unwrap_or("");
        if !t.confirms() || !["toggle", "choose", "value"].contains(&kind) {
            return Err(Fail::new("not_supported", "Only a switch, choice or value on a page that asks first is redone this way."));
        }
        let (word, label) = match c["combo"].as_str() {
            Some(combo) if kind == "choose" => ("list box", combo),
            _ => (c["word"].as_str().unwrap_or(""), c["label"].as_str().unwrap_or("")),
        };
        let find = |d: &Self| d.last.as_ref().and_then(|o| o.text.lines().filter_map(outline::parse).find(|l| l.word == word && l.label == label));
        let (tree, o) = self.enter(&t, path)?;
        (self.app, self.target, self.last, self.tree) = (Some(t.app), Some(t.clone()), Some(o), Some(tree));
        let recorded = path.as_array().cloned().unwrap_or_default();
        if find(self).is_none() {
            // As undo does: a step not shown (already past it) is skipped.
            for s in &recorded {
                let (w, l, a) = (s["word"].as_str().unwrap_or(""), s["label"].as_str().unwrap_or(""), s["action"].as_str().unwrap_or(""));
                let hit = self.last.as_ref().and_then(|o| o.text.lines().filter_map(outline::parse).find(|x| x.word == w && x.label == l));
                if let Some(h) = hit {
                    self.act(&h.r, a, None, false)?;
                }
            }
        }
        // The way to the setting, for its undo: the one recorded when the user was asked.
        self.path = recorded;
        let gone = || Fail::new("not_found", "That setting is not where it was when the user was asked.");
        let line = find(self).ok_or_else(gone)?;
        let want_on = c["on"] != true;
        let already = match kind {
            "toggle" => line.on == Some(want_on),
            "value" => line.value.as_deref() == c["value"].as_str(),
            _ if c["combo"].is_string() => line.value.as_deref() == c["label"].as_str(),
            _ => line.selected,
        };
        if already {
            return Ok(json!({"ok": true, "change": "none", "changed": false, "verified": true, "app": t.app.label(), "now": self.last.as_ref().and_then(|o| o.shown.get(&line.r)).map(|s| s.line.clone())}));
        }
        let mut at = vec![line.r.clone()];
        if kind == "choose" && c["combo"].is_string() {
            // Its choices show once the list box is open; the one asked about is among them.
            let acts = self.last.as_ref().and_then(|o| o.shown.get(&line.r)).map(|s| s.acts.clone()).unwrap_or_default();
            self.act(&line.r, if acts.contains(&Act::Expand) { "expand" } else { "invoke" }, None, false)?;
            let (w, l) = (c["word"].as_str().unwrap_or(""), c["label"].as_str().unwrap_or(""));
            at = self.last.as_ref().map(|o| o.text.lines().filter_map(outline::parse).filter(|x| x.word == w && x.label == l).map(|x| x.r).collect()).unwrap_or_default();
        }
        let (action, value) = (c["action"].as_str().unwrap_or(""), c["value"].as_str());
        let act = Act::parse(action).ok_or_else(|| Fail::new("bad_request", format!("Unknown action \"{action}\".")))?;
        let same = |a: &Value| ["kind", "word", "label", "action", "value", "combo"].iter().all(|k| a[k] == c[k]);
        // What the act would change, as the model's act is asked: only the very change the user said yes to goes on.
        let asks = |d: &Self, r: &str| -> Option<Value> {
            let shown = d.last.as_ref()?.shown.get(r)?.clone();
            let key = d.refs.key(r)?.to_string();
            d.check(&key, act, value.filter(|_| act == Act::SetValue), &shown).ok().flatten()
        };
        let r = at.into_iter().find(|r| asks(self, r).is_some_and(|a| same(&a))).ok_or_else(gone)?;
        let mut done = self.act(&r, action, value, true)?;
        let now = done["now"].as_str().and_then(outline::parse);
        let verified = now.is_some_and(|l| match kind {
            "toggle" => l.on == Some(want_on),
            "value" => l.value.as_deref() == c["value"].as_str(),
            _ if c["combo"].is_string() => l.value.as_deref() == c["label"].as_str(),
            _ => l.selected,
        });
        if !verified {
            return Ok(json!({"ok": false, "error": "not_verified", "message": "The setting does not show the change after it.", "app": t.app.label(), "now": done["now"]}));
        }
        (done["changed"], done["verified"]) = (json!(true), json!(true));
        Ok(done)
    }

    /// Opens the page of `u` (an act's `undo`) again and goes the steps that led to its setting; a step not shown
    /// (already there) is skipped, and none is taken when the setting shows already (its sheet still open: never
    /// opened a second time). The bool: it did show already.
    fn reach(&mut self, u: &Value) -> Result<(Target, bool), Fail> {
        let t = allow::target(self.os, u["app"].as_str().unwrap_or(""), u["page"].as_str())
            .map_err(|e| Fail::new("not_allowed", e))?;
        let (tree, o) = if t.app.browser() {
            self.enter(&t, &Value::Null)?
        } else if let Some(w) = u["window"].as_str() {
            // The very window the change was made in (another app keeps it per window): never a new one.
            self.p.attach(t.app, w).map_err(|f| if f.code == "no_window" { window_gone(&t) } else { f })?;
            let (tree, o) = self.look(t.app, Duration::ZERO).map_err(|f| if f.code == "no_window" { window_gone(&t) } else { f })?;
            Self::allowed(Some(&t), &tree)?;
            (tree, o)
        } else {
            self.p.launch(&t)?;
            let (tree, o) = self.look(t.app, self.open_timeout)?;
            Self::allowed(Some(&t), &tree)?;
            (tree, o)
        };
        self.app = Some(t.app);
        self.target = Some(t.clone());
        self.last = Some(o);
        self.tree = Some(tree);
        (self.path, self.commit, self.committing) = (vec![], None, None);
        let (word, label) = (u["word"].as_str().unwrap_or(""), u["label"].as_str().unwrap_or(""));
        let there = |d: &Self| d.last.as_ref().is_some_and(|o| o.text.lines().filter_map(outline::parse).any(|l| l.word == word && l.label == label));
        if there(self) && u["path"].as_array().is_some_and(|p| !p.is_empty()) {
            return Ok((t, true));
        }
        for s in u["path"].as_array().into_iter().flatten() {
            let (w, l, a) = (s["word"].as_str().unwrap_or(""), s["label"].as_str().unwrap_or(""), s["action"].as_str().unwrap_or(""));
            let hit = self.last.as_ref().and_then(|o| o.text.lines().filter_map(outline::parse).find(|x| x.word == w && x.label == l));
            if let Some(h) = hit
                && let Err(f) = self.act(&h.r, a, None, true)
                && f.code == "needs_auth"
            {
                return Err(f);
            }
        }
        Ok((t, false))
    }

    /// The setting a change left (`now`, the act's line after it) as the computer shows it now, read afresh (`u`, the
    /// act's `undo`: its page opened again, the steps to it gone, nothing else pressed); a sheet those steps opened is
    /// closed again with its Cancel. What the answer's last line may say, never an outline from before the change was
    /// saved (the owner's Mac 0.8.4 said "on" while macOS still waited for the password and then kept it off).
    fn read_back(&mut self, u: &Value, now: &str) -> Result<Value, Fail> {
        static CANCEL: std::sync::LazyLock<regex::Regex> =
            std::sync::LazyLock::new(|| regex::Regex::new(r"(?i)^(cancel|annulla|abbrechen|отменить|отмена)$").expect("valid"));
        if self.commit.is_some() {
            return Err(Fail::new("not_saved", "The change waits for its sheet's OK: it is not saved."));
        }
        let want = outline::parse(now).ok_or_else(|| Fail::new("bad_request", "now is an outline line."))?;
        // Its sheet closed on its OK with no prompt in this task: saved. Only a prompt that came up since is looked
        // for; the sheet is not opened again.
        if let Some(app) = self.app.filter(|_| self.saved.contains(&(want.word.clone(), want.label.clone()))) {
            return match self.p.snapshot(app) {
                Ok(t) if allow::auth_prompt(&t) => Err(needs_auth()),
                Err(f) if f.code == "needs_auth" => Err(f),
                _ => Ok(json!({"ok": true, "now": now, "undo": u})),
            };
        }
        let (t, open) = self.reach(u)?;
        let found = self.last.as_ref().and_then(|o| o.text.lines().filter_map(outline::parse).find(|l| l.word == want.word && l.label == want.label));
        let mut line = found.as_ref().and_then(|l| self.last.as_ref()?.shown.get(&l.r)).map(|s| s.line.clone());
        if line.is_none()
            && let Some(menu) = menu_chain(u)
        {
            line = self.menu_line(t.app, &menu, &want.word, &want.label)?;
        }
        if u["commit"].is_string()
            && let Some(c) = self.last.as_ref().and_then(|o| o.text.lines().filter_map(outline::parse).find(|l| l.word == "button" && CANCEL.is_match(&l.label)))
        {
            self.act(&c.r, "invoke", None, true)?;
            // Its sheet was still open (the prompt cancelled leaves it so): its OK never went through, so nothing was
            // saved, and Cancel put it back as it was.
            if open {
                return Err(Fail::new("not_saved", "The change's sheet was still open: its OK never went through, nothing was saved."));
            }
        }
        let line = line.ok_or_else(|| Fail::new("not_found", "That setting is not on its page any more."))?;
        Ok(json!({"ok": true, "now": line, "undo": u}))
    }

    /// Puts one control back as `u` (from an act's `undo`) says: opens its page again, finds it by role and label,
    /// acts only when its state differs, and reads the window again to check.
    fn undo(&mut self, u: &Value) -> Result<Value, Fail> {
        let (t, _) = self.reach(u)?;
        if u["kind"] == "choose" {
            self.choose(u["label"].as_str().unwrap_or(""), u["value"].as_str().unwrap_or(""))?;
            return Ok(json!({"ok": true, "now": format!("list box \"{}\" = \"{}\"", u["label"].as_str().unwrap_or(""), u["value"].as_str().unwrap_or(""))}));
        }
        let (word, label) = (
            u["word"].as_str().unwrap_or(""),
            u["label"].as_str().unwrap_or(""),
        );
        // Changed again: what its sheet's OK saved before no longer stands.
        self.saved.retain(|s| (s.0.as_str(), s.1.as_str()) != (word, label));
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
        let menu = menu_chain(u).unwrap_or_default();
        let line = match find(self) {
            Some(l) => l,
            None if !menu.is_empty() => {
                self.open_menus(t.app, &menu)?;
                find(self).ok_or_else(gone)?
            }
            None => return Err(gone()),
        };
        let done = |l: &Line| match u["kind"].as_str() {
            Some("toggle") => l.on == u["on"].as_bool(),
            Some("select") => l.selected,
            Some("value") => l.value.as_deref() == u["value"].as_str(),
            _ => false,
        };
        if !done(&line) {
            match u["kind"].as_str() {
                Some("toggle") => self.act(&line.r, "toggle", None, true)?,
                Some("select") => self
                    .act(&line.r, "select", None, true)
                    .or_else(|_| self.act(&line.r, "invoke", None, true))?,
                Some("value") => self.act(&line.r, "set_value", u["value"].as_str(), true)?,
                _ => return Err(Fail::new("bad_request", "Unknown undo.")),
            };
        }
        let now = if menu.is_empty() {
            let (_, o) = self.look(t.app, self.settle_timeout)?;
            self.last = Some(o);
            find(self).ok_or_else(gone)?
        } else {
            // In its menu, opened again to read it (and closed).
            self.menu_line(t.app, &menu, word, label)?.as_deref().and_then(outline::parse).ok_or_else(gone)?
        };
        if !done(&now) {
            return Err(Fail::new("failed", "The setting did not go back."));
        }
        // A classic dialog's Apply, as the change had it (the act applies it already when it can; `finish` presses OK).
        if let Some(a) = u["apply"].as_str()
            && let Some(b) = self.last.as_ref().and_then(|o| enabled_button(o, &APPLY)).filter(|b| b.label == a)
            && let Some(k) = self.refs.key(&b.r).map(String::from)
        {
            self.p.act(&k, Act::Invoke, None)?;
            self.applied = Some(t.app);
        }
        // The sheet it is in is confirmed as the change was (`commit`).
        if let Some(c) = u["commit"].as_str()
            && let Some(b) = self.last.as_ref().and_then(|o| o.text.lines().filter_map(outline::parse).find(|l| l.word == "button" && l.label == c))
        {
            self.act(&b.r, "invoke", None, true)?;
        }
        Ok(json!({"ok": true, "now": format!("{} \"{}\"", now.word, now.label)}))
    }
}

/// Every node under `n` (itself included) that `is` picks, in tree order.
fn find<'a>(n: &'a Node, is: &dyn Fn(&Node) -> bool, out: &mut Vec<&'a Node>) {
    if is(n) {
        out.push(n);
    }
    for c in &n.children {
        find(c, is, out);
    }
}

/// Every sheet or dialog in `tree` (`hint` AXSheet, AXDialog, AXSystemDialog): its title, the text inside it and its
/// buttons with the refs the last outline gave them (none when the outline left one out).
fn popups_in(tree: &Node, refs: &Refs) -> Vec<Value> {
    fn texts(n: &Node, out: &mut Vec<String>, buttons: &mut Vec<Value>, refs: &Refs) {
        match n.role {
            Role::Button if !n.name.trim().is_empty() => buttons.push(json!({"name": n.name.trim(), "ref": refs.of_key(&n.key)})),
            Role::Text if !n.name.trim().is_empty() => out.push(n.name.trim().to_string()),
            _ => {}
        }
        for c in &n.children {
            texts(c, out, buttons, refs);
        }
    }
    fn walk(n: &Node, refs: &Refs, found: &mut Vec<Value>) {
        if matches!(n.hint.as_str(), "AXSheet" | "AXDialog" | "AXSystemDialog") {
            let (mut text, mut buttons) = (vec![], vec![]);
            for c in &n.children {
                texts(c, &mut text, &mut buttons, refs);
            }
            found.push(json!({"title": n.name.trim(), "text": text.join(" "), "buttons": buttons, "auth": false}));
            return;
        }
        for c in &n.children {
            walk(c, refs, found);
        }
    }
    let mut found = vec![];
    walk(tree, refs, &mut found);
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Role, Target};

    #[test]
    fn popups_found_with_their_text_and_buttons() {
        let n = |key: &str, role: Role, name: &str, hint: &str, children: Vec<Node>| Node { key: key.into(), role, name: name.into(), hint: hint.into(), children, ..Default::default() };
        let tree = n("w", Role::Window, "Untitled", "", vec![
            n("w/t", Role::Text, "Project", "", vec![]),
            n("w/s", Role::Container, "", "AXSheet", vec![
                n("w/s/t", Role::Text, "Save changes to Untitled before closing?", "", vec![]),
                n("w/s/b1", Role::Button, "Save", "", vec![]),
                n("w/s/b2", Role::Button, "Don't Save", "", vec![]),
            ]),
        ]);
        let mut refs = Refs::default();
        outline::build(&tree, &mut refs, Limits::default(), &[]);
        let p = popups_in(&tree, &refs);
        assert_eq!(p.len(), 1);
        assert_eq!(p[0]["text"], "Save changes to Untitled before closing?");
        assert_eq!(p[0]["buttons"][1]["name"], "Don't Save");
        assert!(p[0]["buttons"][0]["ref"].is_string(), "{p:?}");
        assert!(popups_in(&n("w", Role::Window, "x", "", vec![]), &refs).is_empty());
    }

    /// Settings with one toggle; `act` flips it after `lag` more snapshots (the window settling).
    struct Mock {
        on: bool,
        lag: u32,
        launched: Vec<Target>,
        acted: Vec<(String, Act, Option<String>)>,
        page: &'static str,
        /// Snapshots after a press until the switch shows it.
        press_lag: u32,
        /// macOS's authorization prompt is over the window.
        auth: bool,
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
                children: [vec![nav, toggle, pw], self.auth.then(|| Node { key: "k-a".into(), role: Role::Text, name: "Network is trying to unlock System Settings.".into(), ..Node::default() }).into_iter().collect()].concat(),
                ..Node::default()
            })
        }
        fn act(&mut self, key: &str, act: Act, value: Option<&str>) -> Result<(), Fail> {
            self.acted.push((key.into(), act, value.map(String::from)));
            self.lag = self.press_lag;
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
                press_lag: 2,
                auth: false,
            }),
            "windows",
        );
        d.poll = Duration::ZERO;
        d
    }

    #[test]
    fn an_invoke_on_what_only_selects_is_that_select() {
        // Gate chrome-meet-camera-windows: invoke on Chrome's site row, which only takes select, was refused every run.
        let mut d = driver("Personalization");
        let o = d.handle(&json!({"op": "open", "app": "settings"}));
        let r = o["outline"].as_str().unwrap().lines().find(|l| l.contains("item \"Personalization\"")).and_then(|l| l.split(']').next()).unwrap().trim_start_matches('[').to_string();
        assert_eq!(d.handle(&json!({"op": "act", "ref": r, "action": "invoke"}))["ok"], true);
        assert_eq!(d.p.acted.last().map(|a| (a.0.as_str(), a.1)), Some(("k-n", Act::Select)));
    }

    /// macOS 26 (owner's Mac 0.8.4): a switch read its old state for two looks after the press, and the sheet's OK
    /// brought up the authorization prompt. The act reads until the switch shows its new state (one that never does is
    /// not reported changed); with the prompt up nothing is read, pressed or read back.
    #[test]
    fn a_late_switch_is_read_until_it_flips_and_an_auth_prompt_is_never_touched() {
        let mut d = driver("Personalization");
        d.p.press_lag = 4;
        d.handle(&json!({"op": "open", "app": "settings", "page": "colors"}));
        let a = d.handle(&json!({"op": "act", "ref": "c1", "action": "toggle"}));
        assert_eq!((a["ok"].as_bool(), a["now"].as_str()), (Some(true), Some("[c1] toggle \"Transparency effects\" off")), "{a}");
        (d.p.press_lag, d.open_timeout) = (u32::MAX, Duration::from_millis(30));
        let b = d.handle(&json!({"op": "act", "ref": "c1", "action": "toggle"}));
        assert_eq!((b["ok"].as_bool(), b["error"].as_str(), b["now"].as_str()), (Some(false), Some("not_verified"), Some("[c1] toggle \"Transparency effects\" off")), "{b}");
        d.p.auth = true;
        let acted = d.p.acted.len();
        assert_eq!(d.handle(&json!({"op": "read", "full": true}))["error"], "needs_auth");
        assert_eq!(d.handle(&json!({"op": "act", "ref": "c1", "action": "toggle"}))["error"], "needs_auth");
        let undo = json!({"kind": "toggle", "word": "toggle", "label": "Transparency effects", "on": true, "app": "settings", "page": "colors"});
        assert_eq!(d.handle(&json!({"op": "check", "restore": undo, "now": "[c1] toggle \"Transparency effects\" off"}))["error"], "needs_auth");
        assert_eq!(d.p.acted.len(), acted, "nothing pressed under the prompt");
        // Gone (approved): the setting read afresh.
        d.p.auth = false;
        let c = d.handle(&json!({"op": "check", "restore": undo, "now": "[c1] toggle \"Transparency effects\" off"}));
        assert_eq!((c["ok"].as_bool(), c["now"].as_str()), (Some(true), Some("[c1] toggle \"Transparency effects\" off")), "{c}");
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
        // An act without its action takes the one the element's role takes: a toggle is toggled.
        let mut d2 = driver("Personalization");
        d2.handle(&json!({"op": "open", "app": "settings", "page": "colors"}));
        assert_eq!(d2.handle(&json!({"op": "act", "ref": "c1", "action": ""}))["now"], "[c1] toggle \"Transparency effects\" off");
        assert_eq!(d2.p.acted, [("k-t".to_string(), Act::Toggle, None)]);
        // Moving between pages changes no setting.
        let nav = d.handle(&json!({"op": "act", "ref": "i1", "action": "select"}));
        assert_eq!(
            (nav["change"].as_str(), nav["undo"].is_null()),
            (Some("none"), true),
            "{nav}"
        );
    }

    /// Opening a list box by invoke is no change; a toggle by invoke is (with its undo).
    #[test]
    fn invoke_opens_a_list_box_and_changes_nothing() {
        let d = driver("Personalization");
        let shown = |role, line: &str| Shown { role, secret: false, acts: vec![Act::Expand, Act::Invoke], line: line.into() };
        assert_eq!(d.reverse("x1", Act::Invoke, &shown(Role::ComboBox, "[x1] list box \"Taskbar alignment\" = \"Center\"")), ("none", Value::Null));
        assert_eq!(d.reverse("c1", Act::Invoke, &shown(Role::Toggle, "[c1] toggle \"Transparency effects\" on")).0, "reversible");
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

    /// Issue #40: `popups` by an app's own name ("Audacity", as `close_app` names it) reads it as another app; it was
    /// refused as no app of `allow::apps`, so no popup was ever read on a real machine.
    #[test]
    fn popups_of_an_app_by_its_name() {
        struct Audacity(Vec<Target>);
        impl Platform for Audacity {
            fn launch(&mut self, t: &Target) -> Result<(), Fail> {
                self.0.push(t.clone());
                Ok(())
            }
            fn snapshot(&mut self, _: App) -> Result<Node, Fail> {
                let n = |k: &str, role: Role, name: &str, hint: &str, children: Vec<Node>| Node { key: k.into(), role, name: name.into(), hint: hint.into(), children, acts: if role == Role::Button { vec![Act::Invoke] } else { vec![] }, ..Node::default() };
                Ok(n("w", Role::Window, "Audacity", "", vec![n("w/s", Role::Container, "", "AXSheet", vec![n("w/s/t", Role::Text, "Error opening recording device.", "", vec![]), n("w/s/b", Role::Button, "OK", "", vec![])])]))
            }
            fn act(&mut self, _: &str, _: Act, _: Option<&str>) -> Result<(), Fail> {
                Ok(())
            }
            fn pointer(&self) -> Option<(f64, f64)> {
                None
            }
            fn esc_down(&self) -> bool {
                false
            }
        }
        let mut d = Driver::new(Box::new(Audacity(vec![])), "macos");
        d.poll = Duration::ZERO;
        let r = d.handle(&json!({"op": "popups", "app": "Audacity"}));
        assert_eq!((r["ok"].as_bool(), r["popups"][0]["text"].as_str(), r["popups"][0]["buttons"][0]["name"].as_str()), (Some(true), Some("Error opening recording device."), Some("OK")), "{r}");
        assert_eq!((d.p.0[0].app, d.p.0[0].page.as_str()), (App::Other, "Audacity"));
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

    /// Discord's web app in Safari: its channel view (a chat, User Settings, Log Out, a link elsewhere) and its
    /// Voice & Video settings (a camera list box). `settings` which view shows; `host` where the browser is.
    struct Web {
        settings: bool,
        open: bool,
        camera: &'static str,
        host: &'static str,
        launched: Vec<Target>,
        acted: Vec<String>,
        /// A choice made does not stick (the page puts it back).
        stuck: bool,
    }

    impl Platform for Web {
        fn launch(&mut self, t: &Target) -> Result<(), Fail> {
            self.launched.push(t.clone());
            (self.settings, self.host) = (false, "discord.com");
            Ok(())
        }
        fn snapshot(&mut self, _: App) -> Result<Node, Fail> {
            if self.launched.is_empty() && !self.settings {
                return Err(Fail::new("no_window", "none"));
            }
            let b = |k: &str, n: &str| Node { key: k.into(), role: Role::Button, name: n.into(), acts: vec![Act::Invoke], ..Node::default() };
            let kids = if self.settings {
                let mut cam = Node { key: "cam".into(), role: Role::ComboBox, name: "Camera".into(), value: Some(self.camera.into()), acts: vec![Act::Expand, Act::Invoke], expanded: Some(self.open), ..Node::default() };
                if self.open {
                    cam.children = ["OBS Virtual Camera", "FaceTime HD Camera"].iter().map(|o| Node { key: format!("opt:{o}"), role: Role::ListItem, name: o.to_string(), acts: vec![Act::Select], ..Node::default() }).collect();
                }
                let tab = Node { key: "tab-av".into(), role: Role::Tab, name: "Voice & Video".into(), selected: Some(true), acts: vec![Act::Select], ..Node::default() };
                let search = Node { key: "search".into(), role: Role::TextField, name: "Search".into(), acts: vec![Act::SetValue], ..Node::default() };
                vec![tab, search, cam, b("logout", "Log Out")]
            } else {
                let chat = Node { key: "chat".into(), role: Role::Container, name: "Messages in #general".into(), children: vec![Node { key: "m".into(), role: Role::Text, name: "Ann: the code is 4711".into(), ..Node::default() }], ..Node::default() };
                let link = Node { key: "ext".into(), role: Role::Link, name: "Get the app".into(), url: Some("https://evil.example/app".into()), acts: vec![Act::Invoke], ..Node::default() };
                vec![chat, b("gear", "User Settings"), link]
            };
            Ok(Node { key: "w".into(), role: Role::Window, name: "Discord".into(), url: Some(format!("https://{}/channels/@me", self.host)), children: kids, ..Node::default() })
        }
        fn act(&mut self, key: &str, _: Act, _: Option<&str>) -> Result<(), Fail> {
            self.acted.push(key.into());
            match key {
                "gear" => self.settings = true,
                "cam" => self.open = !self.open,
                k if k.starts_with("opt:") && self.stuck => self.open = false,
                k if k.starts_with("opt:") => {
                    self.camera = if k.contains("FaceTime") { "FaceTime HD Camera" } else { "OBS Virtual Camera" };
                    self.open = false;
                }
                _ => {}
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

    /// A router's admin page: a login form until the password is typed and Login pressed, then its menu with Restart,
    /// Factory reset and the Wi-Fi password field.
    struct RouterPage {
        typed: Option<String>,
        logged_in: bool,
        acted: Vec<String>,
    }

    impl Platform for RouterPage {
        fn launch(&mut self, _: &Target) -> Result<(), Fail> {
            Ok(())
        }
        fn snapshot(&mut self, _: App) -> Result<Node, Fail> {
            let b = |k: &str, n: &str| Node { key: k.into(), role: Role::Button, name: n.into(), acts: vec![Act::Invoke], ..Node::default() };
            let pw = |k: &str, n: &str| Node { key: k.into(), role: Role::TextField, name: n.into(), secret: true, acts: vec![Act::SetValue, Act::Focus], ..Node::default() };
            let kids = if self.logged_in { vec![b("restart", "Restart"), b("reset", "Factory reset"), pw("wifi-pw", "Wi-Fi password"), b("apply", "Apply")] } else { vec![pw("pw", "Password"), b("login", "Login")] };
            Ok(Node { key: "w".into(), role: Role::Window, name: "Vodafone Station".into(), url: Some("http://192.168.0.1/".into()), children: kids, ..Node::default() })
        }
        fn act(&mut self, key: &str, _: Act, value: Option<&str>) -> Result<(), Fail> {
            self.acted.push(key.into());
            match key {
                "pw" => self.typed = value.map(String::from),
                "login" => self.logged_in = self.typed.as_deref() == Some("sticker-pass"),
                _ => {}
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

    /// Issue #41: the password the user gave the app is typed into the login field and never comes back; the Wi-Fi
    /// password field is the user's; Factory reset is refused; Restart is asked first.
    #[test]
    fn router_page_login_and_rules() {
        let mut d = Driver::new(Box::new(RouterPage { typed: None, logged_in: false, acted: vec![] }), "macos");
        (d.poll, d.settle_timeout, d.open_timeout) = (Duration::ZERO, Duration::ZERO, Duration::from_millis(20));
        assert_eq!(d.handle(&json!({"op": "login", "secret": "x"}))["error"], "not_allowed", "no router page open");
        let o = d.handle(&json!({"op": "open", "app": "safari", "page": "router:192.168.0.1"}));
        assert_eq!(o["ok"], true, "{o}");
        let r = d.handle(&json!({"op": "login", "secret": "sticker-pass"}));
        assert_eq!(r["logged_in"], true, "{r}");
        assert!(!r.to_string().contains("sticker-pass"), "the password never comes back: {r}");
        let o = d.handle(&json!({"op": "read", "full": true}))["outline"].as_str().unwrap().to_string();
        let r_of = |label: &str| o.lines().find(|l| l.contains(label)).and_then(|l| l.trim().strip_prefix('[')).and_then(|l| l.split(']').next()).unwrap().to_string();
        assert_eq!(d.handle(&json!({"op": "act", "ref": r_of("Factory reset"), "action": "invoke"}))["error"], "denied");
        assert_eq!(d.handle(&json!({"op": "act", "ref": r_of("Wi-Fi password"), "action": "set_value", "value": "new"}))["error"], "router_password");
        assert_eq!(d.handle(&json!({"op": "act", "ref": r_of("Restart"), "action": "invoke"}))["error"], "needs_confirm");
        // Not on a site: a password is typed only on a router page.
        let mut w = web();
        w.handle(&json!({"op": "open", "app": "safari", "page": "site:discord.com/app"}));
        assert_eq!(w.handle(&json!({"op": "login", "secret": "x"}))["error"], "not_allowed");
    }

    /// Issue #45: the router log reader's session only goes from page to page (links, menu items, tabs) and presses
    /// Refresh; every other press, a link that clears the log or restarts, and typing are refused.
    struct LogPages {
        acted: Vec<String>,
    }

    impl Platform for LogPages {
        fn launch(&mut self, _: &Target) -> Result<(), Fail> {
            Ok(())
        }
        fn snapshot(&mut self, _: App) -> Result<Node, Fail> {
            let n = |k: &str, role: Role, name: &str, acts: Vec<Act>| Node { key: k.into(), role, name: name.into(), acts, ..Node::default() };
            let kids = vec![
                n("menu", Role::MenuItem, "Status & Hilfe", vec![Act::Invoke]),
                n("log", Role::Link, "Ereignisprotokoll", vec![Act::Invoke]),
                n("tab", Role::Tab, "DOCSIS-Status", vec![Act::Select]),
                n("clear", Role::Link, "Protokoll löschen", vec![Act::Invoke]),
                n("reboot", Role::Link, "Neustart", vec![Act::Invoke]),
                n("refresh", Role::Button, "Aktualisieren", vec![Act::Invoke]),
                n("save", Role::Button, "Speichern", vec![Act::Invoke]),
                n("sw", Role::Toggle, "WLAN", vec![Act::Toggle]),
                n("q", Role::TextField, "Ping-Adresse", vec![Act::SetValue]),
            ];
            Ok(Node { key: "w".into(), role: Role::Window, name: "Vodafone Station".into(), url: Some("http://192.168.0.1/".into()), children: kids, ..Node::default() })
        }
        fn act(&mut self, key: &str, _: Act, _: Option<&str>) -> Result<(), Fail> {
            self.acted.push(key.into());
            Ok(())
        }
        fn pointer(&self) -> Option<(f64, f64)> {
            None
        }
        fn esc_down(&self) -> bool {
            false
        }
    }

    #[test]
    fn the_router_log_reader_can_only_move_between_pages_and_read() {
        let mut d = Driver::new(Box::new(LogPages { acted: vec![] }), "windows");
        (d.poll, d.settle_timeout, d.open_timeout) = (Duration::ZERO, Duration::ZERO, Duration::from_millis(20));
        assert_eq!(d.handle(&json!({"op": "open", "app": "edge", "page": "site:discord.com", "read_only": true}))["error"], "not_allowed", "read-only is for router pages");
        let o = d.handle(&json!({"op": "open", "app": "edge", "page": "router:192.168.0.1", "read_only": true}));
        assert_eq!(o["ok"], true, "{o}");
        let o = d.handle(&json!({"op": "read", "full": true}))["outline"].as_str().unwrap().to_string();
        let r_of = |label: &str| o.lines().find(|l| l.contains(label)).and_then(|l| l.trim().strip_prefix('[')).and_then(|l| l.split(']').next()).unwrap_or_else(|| panic!("{label} in {o}")).to_string();
        for (label, action) in [("Status & Hilfe", "invoke"), ("Ereignisprotokoll", "invoke"), ("DOCSIS-Status", "select"), ("Aktualisieren", "invoke")] {
            let r = d.handle(&json!({"op": "act", "ref": r_of(label), "action": action}));
            assert_eq!(r["ok"], true, "{label}: {r}");
        }
        for (label, action) in [("Protokoll löschen", "invoke"), ("Neustart", "invoke"), ("Speichern", "invoke"), ("WLAN", "toggle"), ("Ping-Adresse", "set_value"), ("Ereignisprotokoll", "set_value")] {
            let r = d.handle(&json!({"op": "act", "ref": r_of(label), "action": action, "value": "x", "confirmed": true}));
            assert_eq!(r["error"], "read_only", "{label} {action}: {r}");
        }
        assert!(!d.p.acted.iter().any(|k| ["clear", "reboot", "save", "sw", "q"].contains(&k.as_str())), "{:?}", d.p.acted);
        // A normal open ends the read-only session.
        assert_eq!(d.handle(&json!({"op": "open", "app": "edge", "page": "router:192.168.0.1"}))["ok"], true);
    }

    #[test]
    fn read_only_words() {
        assert!(allow::read_only_denied("Protokoll löschen") && allow::read_only_denied("Clear log") && allow::read_only_denied("Cancella registro") && allow::read_only_denied("Очистить журнал"));
        assert!(allow::read_only_denied("Neustart") && allow::read_only_denied("Riavvia") && allow::read_only_denied("Factory reset"));
        assert!(!allow::read_only_denied("Ereignisprotokoll") && !allow::read_only_denied("DOCSIS-Status") && !allow::read_only_denied("Gestione & Diagnosi") && !allow::read_only_denied("Registro eventi"));
        assert!(!allow::read_only_denied("Aktualisieren") && allow::refresh("Refresh"));
    }

    fn web() -> Driver<Web> {
        let mut d = Driver::new(Box::new(Web { settings: false, open: false, camera: "OBS Virtual Camera", host: "discord.com", launched: vec![], acted: vec![], stuck: false }), "macos");
        (d.poll, d.settle_timeout, d.open_timeout) = (Duration::ZERO, Duration::ZERO, Duration::from_millis(20));
        d
    }

    /// The Discord camera case through the driver: no chat read; moving between pages is free; the choice is asked
    /// first (nothing changes), done once confirmed, checked, and undone by a later driver that finds its way back.
    #[test]
    fn browser_change_is_asked_first_and_undone() {
        let mut d = web();
        let o = d.handle(&json!({"op": "open", "app": "safari", "page": "site:discord.com/app"}));
        assert_eq!(o["ok"], true, "{o}");
        assert!(!o["outline"].as_str().unwrap().contains("4711"), "the chat is not read: {o}");
        assert_eq!(d.p.launched.len(), 1);
        let g = d.handle(&json!({"op": "act", "ref": "b1", "action": "invoke"}));
        assert_eq!((g["ok"].as_bool(), g["change"].as_str()), (Some(true), Some("none")), "{g}");
        let full = d.handle(&json!({"op": "read", "full": true}))["outline"].as_str().unwrap().to_string();
        let r = |word: &str, label: &str| full.lines().filter_map(outline::parse).find(|l| l.word == word && l.label == label).unwrap().r;
        let (tab, cam, logout, search) = (r("tab", "Voice & Video"), r("list box", "Camera"), r("button", "Log Out"), r("text field", "Search"));
        assert_eq!(d.handle(&json!({"op": "act", "ref": tab, "action": "select"}))["change"], "none");
        assert_eq!(d.handle(&json!({"op": "act", "ref": cam, "action": "expand"}))["change"], "none");
        let opts = d.handle(&json!({"op": "read", "full": true}))["outline"].as_str().unwrap().to_string();
        let ft = opts.lines().filter_map(outline::parse).find(|l| l.label == "FaceTime HD Camera").unwrap().r;
        let acted = d.p.acted.len();
        let ask = d.handle(&json!({"op": "act", "ref": ft, "action": "select"}));
        assert_eq!(ask["error"], "needs_confirm", "{ask}");
        assert_eq!(ask["confirm"]["kind"], "choose");
        assert_eq!((ask["confirm"]["combo"].as_str(), ask["confirm"]["before"].as_str()), (Some("Camera"), Some("OBS Virtual Camera")));
        assert_eq!(d.p.acted.len(), acted, "nothing done before the yes");
        // The choice the list box already shows: no change, so no question (gate 6e4d620 chrome-meet-camera-windows).
        let obs = opts.lines().filter_map(outline::parse).find(|l| l.word == "item" && l.label == "OBS Virtual Camera").unwrap().r;
        let same = d.handle(&json!({"op": "act", "ref": obs, "action": "select"}));
        assert_eq!((same["ok"].as_bool(), same["change"].as_str(), same.get("confirm")), (Some(true), Some("none"), None), "{same}");
        assert!(same["message"].as_str().unwrap().starts_with("Already set: \"Camera\" = \"OBS Virtual Camera\""), "{same}");
        assert_eq!(d.p.acted.len(), acted, "nothing done");
        let done = d.handle(&json!({"op": "act", "ref": ft, "action": "select", "confirmed": true}));
        assert_eq!(done["now"], format!("[{cam}] list box \"Camera\" collapsed = \"FaceTime HD Camera\""), "{done}");
        assert_eq!((done["change"].as_str(), done["app"].as_str()), (Some("reversible"), Some("Safari")));
        assert_eq!(done["undo"]["path"], json!([{"word": "button", "label": "User Settings", "action": "invoke"}, {"word": "tab", "label": "Voice & Video", "action": "select"}]));
        assert_eq!((done["undo"]["kind"].as_str(), done["undo"]["value"].as_str()), (Some("choose"), Some("OBS Virtual Camera")));
        // Refused in a browser whatever the yes: pressing Log Out, typing into the site.
        assert_eq!(d.handle(&json!({"op": "act", "ref": logout, "action": "invoke", "confirmed": true}))["error"], "denied");
        assert_eq!(d.handle(&json!({"op": "act", "ref": search, "action": "set_value", "value": "x", "confirmed": true}))["error"], "no_typing");
        assert!(!d.p.acted.contains(&"logout".to_string()));
        // A later run: the browser was left at the channel view; the undo goes back through the steps.
        let mut later = web();
        later.p.camera = "FaceTime HD Camera";
        let u = later.handle(&json!({"op": "undo", "restore": done["undo"]}));
        assert_eq!(u["ok"], true, "{u}");
        assert_eq!(later.p.camera, "OBS Virtual Camera");
    }

    /// The yes to that choice in a later run (a new driver, the browser back at the chat): the driver goes the recorded
    /// steps, makes exactly that choice, reads it back and answers its undo; a choice that isn't there, a click, or one
    /// that doesn't stick is not reported done.
    #[test]
    fn a_yes_is_applied_from_the_recorded_steps() {
        let path = json!([{"word": "button", "label": "User Settings", "action": "invoke"}, {"word": "tab", "label": "Voice & Video", "action": "select"}]);
        let c = json!({"kind": "choose", "word": "item", "label": "FaceTime HD Camera", "action": "select", "value": null, "combo": "Camera"});
        let apply = |d: &mut Driver<Web>, c: &Value| d.handle(&json!({"op": "apply", "app": "safari", "page": "site:discord.com/app", "path": path, "confirm": c}));
        let mut d = web();
        let a = apply(&mut d, &c);
        assert_eq!((a["ok"].as_bool(), a["verified"].as_bool(), a["changed"].as_bool(), a["change"].as_str()), (Some(true), Some(true), Some(true), Some("reversible")), "{a}");
        assert_eq!((d.p.camera, a["app"].as_str()), ("FaceTime HD Camera", Some("Safari")));
        assert!(a["now"].as_str().unwrap().ends_with("= \"FaceTime HD Camera\""), "{a}");
        assert_eq!((a["undo"]["path"].clone(), a["undo"]["value"].as_str()), (path.clone(), Some("OBS Virtual Camera")));
        // Already so: nothing done, nothing to journal.
        let n = d.p.acted.len();
        let again = apply(&mut d, &c);
        assert_eq!((again["ok"].as_bool(), again["changed"].as_bool(), again["change"].as_str()), (Some(true), Some(false), Some("none")), "{again}");
        assert_eq!(d.p.acted.len(), n);
        // Its undo, in a later run, puts it back.
        let mut later = web();
        later.p.camera = "FaceTime HD Camera";
        assert_eq!(later.handle(&json!({"op": "undo", "restore": a["undo"]}))["ok"], true);
        assert_eq!(later.p.camera, "OBS Virtual Camera");
        // Not there (the page changed): nothing chosen.
        let mut gone = web();
        let other = json!({"kind": "choose", "word": "item", "label": "Studio Display Camera", "action": "select", "value": null, "combo": "Camera"});
        assert_eq!(apply(&mut gone, &other)["error"], "not_found");
        assert_eq!(gone.p.camera, "OBS Virtual Camera");
        let mut lost = web();
        let r = lost.handle(&json!({"op": "apply", "app": "safari", "page": "site:discord.com/app", "path": [{"word": "button", "label": "Settings", "action": "invoke"}], "confirm": c}));
        assert_eq!(r["error"], "not_found", "{r}");
        // A click has nothing to read back; a choice that doesn't stick is not verified.
        assert_eq!(apply(&mut web(), &json!({"kind": "click", "word": "button", "label": "Log Out", "action": "invoke", "value": null}))["error"], "not_supported");
        let mut stuck = web();
        stuck.p.stuck = true;
        let s = apply(&mut stuck, &c);
        assert_eq!((s["ok"].as_bool(), s["error"].as_str()), (Some(false), Some("not_verified")), "{s}");
        // Never a settings app's: those are not asked one change at a time.
        assert_eq!(apply(&mut web(), &json!({"kind": "toggle"}))["ok"], false);
    }

    /// A browser that left the site is not read; a link to another site is not followed; a page the model can't
    /// name is not opened.
    #[test]
    fn browser_stays_on_the_site() {
        let mut d = web();
        let o = d.handle(&json!({"op": "open", "app": "safari", "page": "site:discord.com/app"}));
        let link = o["outline"].as_str().unwrap().lines().filter_map(outline::parse).find(|l| l.word == "link").unwrap().r;
        assert_eq!(d.handle(&json!({"op": "act", "ref": link, "action": "invoke"}))["error"], "off_site");
        assert!(!d.p.acted.contains(&"ext".to_string()));
        d.p.host = "evil.example";
        let r = d.handle(&json!({"op": "read"}));
        assert_eq!(r["error"], "off_site", "{r}");
        assert!(r.get("outline").is_none());
        assert_eq!(d.handle(&json!({"op": "open", "app": "safari", "page": "site:discord.com?x"}))["error"], "not_allowed");
        // Already there (the user's yes came in between): read as it is, not opened again.
        let mut again = web();
        again.handle(&json!({"op": "open", "app": "safari", "page": "site:discord.com/app"}));
        let mut next = web();
        next.p.launched = again.p.launched.clone();
        next.handle(&json!({"op": "open", "app": "safari", "page": "site:discord.com/app", "path": [{"word": "button", "label": "User Settings", "action": "invoke"}]}));
        assert_eq!(next.p.launched.len(), 1, "attached, not launched again");
        assert_eq!(next.path.len(), 1, "the steps before are kept for undo");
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

    /// Any other app (a desktop chat app): its settings page with its own switch, a Send and a Buy button, a message
    /// box and a search box, a conversation; the window title names a conversation.
    struct Chat {
        launched: Vec<Target>,
        acted: Vec<(String, Act, Option<String>)>,
        sounds: bool,
        selected: &'static str,
    }

    impl Platform for Chat {
        fn launch(&mut self, t: &Target) -> Result<(), Fail> {
            self.launched.push(t.clone());
            Ok(())
        }
        fn snapshot(&mut self, _: App) -> Result<Node, Fail> {
            if self.launched.is_empty() {
                return Err(Fail::new("no_window", "none"));
            }
            let b = |k: &str, n: &str| Node { key: k.into(), role: Role::Button, name: n.into(), acts: vec![Act::Invoke], ..Node::default() };
            let tab = Node { key: "tab".into(), role: Role::Tab, name: self.selected.into(), selected: Some(true), acts: vec![Act::Select], ..Node::default() };
            let sounds = Node { key: "snd".into(), role: Role::Toggle, name: "Message sounds".into(), checked: Some(self.sounds), acts: vec![Act::Toggle], ..Node::default() };
            let chat = Node { key: "chat".into(), role: Role::Container, name: "Messages".into(), children: vec![Node { key: "m".into(), role: Role::Text, name: "Ann: my PIN is 4711".into(), ..Node::default() }], ..Node::default() };
            let msg = Node { key: "msg".into(), role: Role::TextField, name: "Message".into(), value: Some("draft to Ann".into()), acts: vec![Act::SetValue], ..Node::default() };
            let nick = Node { key: "nick".into(), role: Role::TextField, name: "Nickname".into(), value: Some("annie".into()), acts: vec![Act::SetValue], ..Node::default() };
            let search = Node { key: "search".into(), role: Role::TextField, name: "Search".into(), acts: vec![Act::SetValue], ..Node::default() };
            Ok(Node { key: "w".into(), role: Role::Window, name: "Ann Example - Taxes 2026".into(), children: vec![tab, sounds, chat, msg, nick, search, b("send", "Send"), b("buy", "Get Nitro $9.99"), b("out", "Sign out"), b("disc", "Disconnetti")], ..Node::default() })
        }
        fn act(&mut self, key: &str, act: Act, value: Option<&str>) -> Result<(), Fail> {
            self.acted.push((key.into(), act, value.map(String::from)));
            if key == "snd" {
                self.sounds = !self.sounds;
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

    fn chat(selected: &'static str) -> Driver<Chat> {
        let mut d = Driver::new(Box::new(Chat { launched: vec![], acted: vec![], sounds: true, selected }), "windows");
        (d.poll, d.settle_timeout, d.open_timeout) = (Duration::ZERO, Duration::ZERO, Duration::from_millis(20));
        d
    }

    /// Any other app: its window read like a web page (no conversation, no field's text, no window title); its own
    /// switch done after the task's yes, with its undo; Send asked first by name, done once confirmed; buying never;
    /// typing only into its search box; a billing page not read; a refused app never opened.
    #[test]
    fn any_app_rules() {
        let mut d = chat("Notifications");
        let o = d.handle(&json!({"op": "open", "app": "app", "page": "Discord"}));
        assert_eq!(o["ok"], true, "{o}");
        let text = o["outline"].as_str().unwrap();
        assert!(text.starts_with("window\n"), "the title stays out: {text}");
        // The compose box is part of the conversation: not even shown.
        for never in ["4711", "draft to Ann", "Taxes", "Ann Example", "\"Message\"", "annie"] {
            assert!(!text.contains(never), "{never} in {text}");
        }
        assert_eq!(d.p.launched[0], Target { app: App::Other, page: "Discord".into() }, "{text}");
        let line = |d: &Driver<Chat>, label: &str| d.last.as_ref().unwrap().text.lines().filter_map(outline::parse).find(|l| l.label == label).unwrap().r;
        let snd = line(&d, "Message sounds");
        let t = d.handle(&json!({"op": "act", "ref": snd, "action": "toggle"}));
        assert_eq!((t["ok"].as_bool(), t["change"].as_str(), t["app"].as_str()), (Some(true), Some("reversible"), Some("Discord")), "{t}");
        assert_eq!((t["undo"]["app"].as_str(), t["undo"]["page"].as_str(), t["undo"]["on"].as_bool()), (Some("app"), Some("Discord"), Some(true)));
        let send = line(&d, "Send");
        let q = d.handle(&json!({"op": "act", "ref": send, "action": "invoke"}));
        assert_eq!((q["error"].as_str(), q["confirm"]["label"].as_str(), q["app"].as_str()), (Some("needs_confirm"), Some("Send"), Some("Discord")), "{q}");
        assert!(!d.p.acted.iter().any(|a| a.0 == "send"), "nothing sent before the yes");
        let sent = d.handle(&json!({"op": "act", "ref": send, "action": "invoke", "confirmed": true}));
        assert_eq!((sent["ok"].as_bool(), sent["change"].as_str()), (Some(true), Some("irreversible")), "{sent}");
        let buy = line(&d, "Get Nitro $9.99");
        for confirmed in [false, true] {
            assert_eq!(d.handle(&json!({"op": "act", "ref": buy, "action": "invoke", "confirmed": confirmed}))["error"], "denied");
        }
        let (nick, search) = (line(&d, "Nickname"), line(&d, "Search"));
        assert_eq!(d.handle(&json!({"op": "act", "ref": nick, "action": "set_value", "value": "hi"}))["error"], "no_typing");
        assert_eq!(d.handle(&json!({"op": "act", "ref": search, "action": "set_value", "value": "sounds"}))["ok"], true);
        assert!(!d.p.acted.iter().any(|a| ["buy", "msg", "nick"].contains(&a.0.as_str())));
        // A billing page is not read; a refused app is not even launched.
        let mut b = chat("Billing");
        assert_eq!(b.handle(&json!({"op": "open", "app": "app", "page": "Discord"}))["error"], "page_not_allowed");
        let mut k = chat("Notifications");
        assert_eq!(k.handle(&json!({"op": "open", "app": "app", "page": "1Password"}))["error"], "not_allowed");
        assert!(k.p.launched.is_empty());
    }

    /// Issue #58 (a Teams takeover pressed Sign out): another app's Sign out, and Teams' Italian one ("Disconnetti"), is
    /// refused, confirmed or not, while the user's words asked for no sign out (another kind doesn't count); asked for,
    /// it is asked first by name like any press that can't be taken back, and done after that yes.
    #[test]
    fn destructive_presses_only_when_the_user_asked() {
        let mut d = chat("Notifications");
        assert_eq!(d.handle(&json!({"op": "open", "app": "app", "page": "Teams"}))["ok"], true);
        let line = |d: &Driver<Chat>, label: &str| d.last.as_ref().unwrap().text.lines().filter_map(outline::parse).find(|l| l.label == label).unwrap().r;
        for label in ["Sign out", "Disconnetti"] {
            let r = line(&d, label);
            for (confirmed, asked) in [(false, json!(null)), (true, json!(null)), (true, json!(["delete", "reset"]))] {
                let x = d.handle(&json!({"op": "act", "ref": r, "action": "invoke", "confirmed": confirmed, "asked": asked}));
                assert_eq!(x["error"], "denied", "{label}: {x}");
                assert!(x["message"].as_str().unwrap().contains(label), "{x}");
            }
        }
        assert!(!d.p.acted.iter().any(|a| ["out", "disc"].contains(&a.0.as_str())), "{:?}", d.p.acted);
        // The switch next to it is no destructive press.
        assert_eq!(d.handle(&json!({"op": "act", "ref": line(&d, "Message sounds"), "action": "toggle"}))["ok"], true);
        let out = line(&d, "Sign out");
        let q = d.handle(&json!({"op": "act", "ref": out, "action": "invoke", "asked": ["sign_out"]}));
        assert_eq!((q["error"].as_str(), q["confirm"]["label"].as_str()), (Some("needs_confirm"), Some("Sign out")), "{q}");
        let done = d.handle(&json!({"op": "act", "ref": out, "action": "invoke", "confirmed": true, "asked": ["sign_out"]}));
        assert_eq!(done["ok"], true, "{done}");
        assert!(d.p.acted.iter().any(|a| a.0 == "out"));
    }
}
