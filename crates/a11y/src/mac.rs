//! macOS Accessibility (AXUIElement) layer: System Settings' front window as a tree, and actions on its elements
//! through AX actions and settable attributes (never synthetic clicks or keys). Needs the Accessibility permission for
//! the GUI (TCC; `trusted`); the app shows the guide to grant it before the first use.
//!
//! Keys are paths of (role, identifier or name, index among siblings like it) from the window, so the same element has
//! the same key in the next snapshot. Secure text fields (subrole AXSecureTextField) are never read: their value is
//! not even asked for.

use crate::allow::{App, Launch, Target};
use crate::outline::{Node, Role};
use crate::{Act, Fail, Platform};
use objc2_application_services::{AXError, AXIsProcessTrusted, AXUIElement};
use objc2_core_foundation::{CFArray, CFBoolean, CFNumber, CFRetained, CFString, CFType};
use std::collections::HashMap;
use std::ptr::NonNull;

const SETTINGS: &str = "com.apple.systempreferences";

/// The app's bundle id.
fn bundle(app: App) -> &'static str {
    match app {
        App::Safari => "com.apple.Safari",
        App::Chrome => "com.google.Chrome",
        App::Edge => "com.microsoft.edgemac",
        App::Firefox => "org.mozilla.firefox",
        _ => SETTINGS,
    }
}

/// A URL attribute's text (`AXURL` of a web area or a link): a CFURL, or a string.
fn url_of(e: &AXUIElement) -> Option<String> {
    unsafe extern "C" {
        fn CFURLGetTypeID() -> usize;
        fn CFURLGetString(url: *const CFType) -> *const CFString;
        fn CFGetTypeID(cf: *const CFType) -> usize;
    }
    let v = attr(e, "AXURL")?;
    if let Some(s) = v.downcast_ref::<CFString>() {
        return Some(s.to_string());
    }
    let p: *const CFType = &*v;
    // SAFETY: a CFURL's string is owned by the URL (Get rule), which `v` keeps alive while it is read.
    unsafe {
        if CFGetTypeID(p) != CFURLGetTypeID() {
            return None;
        }
        CFURLGetString(p).as_ref().map(|s| s.to_string())
    }
}

/// The first web page area under `e` (a browser window's page), a few levels down.
fn web_area(e: &AXUIElement, depth: usize) -> Option<CFRetained<AXUIElement>> {
    for c in children(e) {
        if text(&c, "AXRole") == "AXWebArea" {
            return Some(c);
        }
        if depth > 0
            && let Some(w) = web_area(&c, depth - 1)
        {
            return Some(w);
        }
    }
    None
}
/// Elements read per snapshot at most: System Settings panes have a few hundred.
const MAX_ELEMENTS: usize = 1500;
const MAX_DEPTH: usize = 40;

/// The elements of the last snapshot by key.
#[derive(Default)]
pub struct Ax {
    last: HashMap<String, CFRetained<AXUIElement>>,
    /// The bundle id of the app the last `Launch::App` opened (`App::Other`): what its snapshots read.
    other: Option<String>,
}

// SAFETY: the AX client API may be called from any thread (it messages the target app over IPC) and CF objects are
// retained/released atomically; one `Ax` is used by one thread at a time (the driver's).
unsafe impl Send for Ax {}

fn cfstr(s: &'static str) -> CFRetained<CFString> {
    CFString::from_static_str(s)
}

/// An attribute's value (None: missing, unsupported, no value).
fn attr(e: &AXUIElement, name: &'static str) -> Option<CFRetained<CFType>> {
    let mut out: *const CFType = std::ptr::null();
    let err = unsafe { e.copy_attribute_value(&cfstr(name), NonNull::from(&mut out)) };
    if err != AXError::Success {
        return None;
    }
    // SAFETY: a Copy function's result is ours to release.
    NonNull::new(out as *mut CFType).map(|p| unsafe { CFRetained::from_raw(p) })
}

fn text(e: &AXUIElement, name: &'static str) -> String {
    attr(e, name)
        .and_then(|v| v.downcast_ref::<CFString>().map(|s| s.to_string()))
        .unwrap_or_default()
}

fn flag(e: &AXUIElement, name: &'static str) -> Option<bool> {
    let v = attr(e, name)?;
    v.downcast_ref::<CFBoolean>()
        .map(|b| b.as_bool())
        .or_else(|| {
            v.downcast_ref::<CFNumber>()
                .and_then(|n| n.as_i64())
                .map(|n| n != 0)
        })
}

fn number(v: &CFType) -> Option<f64> {
    v.downcast_ref::<CFNumber>().and_then(|n| n.as_f64())
}

fn children(e: &AXUIElement) -> Vec<CFRetained<AXUIElement>> {
    let Some(v) = attr(e, "AXChildren") else {
        return vec![];
    };
    let Some(a) = v.downcast_ref::<CFArray>() else {
        return vec![];
    };
    // SAFETY: AXChildren is an array of AXUIElements; each is checked by downcast anyway.
    let a: &CFArray<CFType> = unsafe { a.cast_unchecked() };
    a.iter()
        .filter_map(|c| c.downcast::<AXUIElement>().ok())
        .collect()
}

fn actions(e: &AXUIElement) -> Vec<String> {
    let mut out: *const CFArray = std::ptr::null();
    if unsafe { e.copy_action_names(NonNull::from(&mut out)) } != AXError::Success {
        return vec![];
    }
    let Some(p) = NonNull::new(out as *mut CFArray) else {
        return vec![];
    };
    let a = unsafe { CFRetained::from_raw(p) };
    let a: &CFArray<CFType> = unsafe { a.cast_unchecked() };
    a.iter()
        .filter_map(|s| s.downcast_ref::<CFString>().map(|s| s.to_string()))
        .collect()
}

fn settable(e: &AXUIElement, name: &'static str) -> bool {
    let mut b: u8 = 0;
    let err = unsafe { e.is_attribute_settable(&cfstr(name), NonNull::from(&mut b)) };
    err == AXError::Success && b != 0
}

fn role_of(role: &str, subrole: &str) -> Role {
    match (role, subrole) {
        ("AXCheckBox", _) => Role::Toggle,
        ("AXRadioButton", _) => Role::Radio,
        ("AXButton" | "AXMenuButton" | "AXDisclosureTriangle", _) => Role::Button,
        ("AXPopUpButton" | "AXComboBox", _) => Role::ComboBox,
        ("AXTextField" | "AXTextArea", _) => Role::TextField,
        ("AXLink", _) => Role::Link,
        ("AXRow" | "AXCell", _) => Role::ListItem,
        ("AXSlider" | "AXIncrementor", _) => Role::Slider,
        ("AXMenuItem", _) => Role::MenuItem,
        ("AXStaticText", _) => Role::Text,
        ("AXHeading", _) => Role::Heading,
        ("AXWindow", _) => Role::Window,
        _ => Role::Container,
    }
}

/// The first words under `e` (a row's label), a few levels down.
fn inner_text(e: &AXUIElement, depth: usize) -> String {
    for c in children(e) {
        let r = text(&c, "AXRole");
        if r == "AXStaticText" {
            let v = text(&c, "AXValue");
            if !v.trim().is_empty() {
                return v;
            }
        }
        if depth > 0 {
            let t = inner_text(&c, depth - 1);
            if !t.is_empty() {
                return t;
            }
        }
    }
    String::new()
}

/// macOS's own authorization prompt has a window on screen: SecurityAgent's (an administrator's name and password)
/// or LocalAuthentication's (Touch ID or the password: coreautha, its UI services). Its owner's name is readable
/// without Screen Recording, and says it whatever the prompt's words.
fn auth_window() -> bool {
    use std::ffi::c_void;
    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        static kCGWindowOwnerName: *const c_void;
        fn CGWindowListCopyWindowInfo(option: u32, relative_to: u32) -> *const c_void;
    }
    unsafe extern "C" {
        fn CFArrayGetCount(a: *const c_void) -> isize;
        fn CFArrayGetValueAtIndex(a: *const c_void, i: isize) -> *const c_void;
        fn CFDictionaryGetValue(d: *const c_void, k: *const c_void) -> *const c_void;
        fn CFRelease(cf: *const c_void);
    }
    const ON_SCREEN_ONLY: u32 = 1;
    const NO_DESKTOP: u32 = 1 << 4;
    // SAFETY: a Copy result is ours to release; its values (dictionaries, the owner's CFString) live while it does.
    unsafe {
        let list = CGWindowListCopyWindowInfo(ON_SCREEN_ONLY | NO_DESKTOP, 0);
        if list.is_null() {
            return false;
        }
        let found = (0..CFArrayGetCount(list)).any(|i| {
            let owner = CFDictionaryGetValue(CFArrayGetValueAtIndex(list, i), kCGWindowOwnerName) as *const CFString;
            owner.as_ref().is_some_and(|o| matches!(o.to_string().as_str(), "SecurityAgent" | "coreautha" | "LocalAuthenticationUIService" | "LocalAuthenticationRemoteService"))
        });
        CFRelease(list);
        found
    }
}

fn ax_fail(err: AXError, what: &str) -> Fail {
    match err {
        AXError::InvalidUIElement => Fail::new("stale_ref", "That element is gone: read again."),
        AXError::APIDisabled => Fail::new(
            "no_permission",
            "Autoheal does not have the Accessibility permission.",
        ),
        AXError::CannotComplete => Fail::new(
            "failed",
            format!("System Settings did not answer ({what})."),
        ),
        e => Fail::new("failed", format!("{what} failed (AXError {}).", e.0)),
    }
}

/// An installed app by the name the user calls it (`allow::best_app` over each .app's file name and its localized
/// name, "Rechner" for Calculator), in the folders apps install to: its bundle id. Refused apps, the settings app and
/// the browsers (their own rules) are not opened this way.
fn find_app(name: &str) -> Result<String, Fail> {
    let home = std::env::var("HOME").unwrap_or_default();
    let roots = ["/Applications".to_string(), "/Applications/Utilities".into(), "/System/Applications".into(), "/System/Applications/Utilities".into(), format!("{home}/Applications")];
    let is_app = |p: &std::path::Path| p.extension().is_some_and(|e| e == "app");
    let list = |d: &std::path::Path| std::fs::read_dir(d).into_iter().flatten().flatten().map(|e| e.path()).collect::<Vec<_>>();
    let fm = objc2_foundation::NSFileManager::defaultManager();
    let apps: Vec<(String, Vec<String>)> = roots
        .iter()
        .flat_map(|r| list(std::path::Path::new(r)))
        // An app, or a vendor's folder of apps ("Microsoft Office").
        .flat_map(|p| if is_app(&p) { vec![p] } else if p.is_dir() { list(&p).into_iter().filter(|q| is_app(q)).collect() } else { vec![] })
        .map(|p| {
            let path = p.to_string_lossy().into_owned();
            let stem = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            let shown = fm.displayNameAtPath(&objc2_foundation::NSString::from_str(&path)).to_string();
            (path, vec![stem, shown.trim_end_matches(".app").to_string()])
        })
        .collect();
    let path = crate::allow::best_app(&apps, name).ok_or_else(|| Fail::new("not_found", format!("No app called {name} is installed.")))?;
    let names = apps.iter().find(|(p, _)| p == path).map(|(_, n)| n.join(" ")).unwrap_or_default();
    let id = objc2_foundation::NSBundle::bundleWithPath(&objc2_foundation::NSString::from_str(path))
        .and_then(|b| b.bundleIdentifier())
        .map(|i| i.to_string())
        .ok_or_else(|| Fail::new("failed", format!("{name} has no bundle id.")))?;
    if let Some(why) = crate::allow::refused_app(&id).or_else(|| crate::allow::refused_app(&names)) {
        return Err(Fail::new("not_allowed", why));
    }
    if [SETTINGS, "com.apple.Safari", "com.google.Chrome", "com.microsoft.edgemac", "org.mozilla.firefox"].contains(&id.as_str()) {
        return Err(Fail::new("not_allowed", format!("{name} is opened by its own app name (system_settings, safari, chrome, edge, firefox).")));
    }
    Ok(id)
}

impl Ax {
    fn pid(bundle: &str) -> Option<libc::pid_t> {
        let id = objc2_foundation::NSString::from_str(bundle);
        let apps =
            objc2_app_kit::NSRunningApplication::runningApplicationsWithBundleIdentifier(&id);
        apps.iter().map(|a| a.processIdentifier()).find(|p| *p > 0)
    }

    /// One element and what is under it; `seen` counts elements read.
    fn node(
        &mut self,
        e: CFRetained<AXUIElement>,
        key: String,
        depth: usize,
        seen: &mut usize,
    ) -> Node {
        *seen += 1;
        let (role_s, sub) = (text(&e, "AXRole"), text(&e, "AXSubrole"));
        let role = role_of(&role_s, &sub);
        // Asked before anything else, so a secure field's value is never requested.
        let secret = sub == "AXSecureTextField";
        // Its own label first: title, description, help, then the element that titles it.
        let titled = || {
            attr(&e, "AXTitleUIElement")
                .and_then(|v| v.downcast::<AXUIElement>().ok())
                .map(|t| {
                    [text(&t, "AXValue"), text(&t, "AXTitle")]
                        .into_iter()
                        .find(|s| !s.trim().is_empty())
                        .unwrap_or_default()
                })
        };
        let mut name = [
            text(&e, "AXTitle"),
            text(&e, "AXDescription"),
            text(&e, "AXHelp"),
        ]
        .into_iter()
        .find(|s| !s.trim().is_empty())
        .or_else(titled)
        .unwrap_or_default();
        // A web page's conversation and list roles show in the subrole or role (AXApplicationLog, AXMenu): those first.
        let hint = if sub.starts_with("AXApplication") || sub.starts_with("AXDocument") {
            sub.clone()
        } else if role_s == "AXSheet" || matches!(sub.as_str(), "AXDialog" | "AXSystemDialog") {
            // A sheet or dialog over the window: what `allow::auth_prompt` looks in.
            if role_s == "AXSheet" { role_s.clone() } else { sub.clone() }
        } else if matches!(role_s.as_str(), "AXMenu" | "AXList" | "AXListBox") {
            role_s.clone()
        } else {
            [text(&e, "AXIdentifier"), sub.clone()].into_iter().find(|s| !s.is_empty()).unwrap_or_default()
        };
        let mut value = None;
        let mut checked = None;
        let mut selected = flag(&e, "AXSelected");
        if !secret {
            let v = attr(&e, "AXValue");
            match role {
                Role::Text if name.is_empty() => {
                    name = v
                        .and_then(|v| v.downcast_ref::<CFString>().map(|s| s.to_string()))
                        .unwrap_or_default()
                }
                Role::Toggle => checked = v.as_deref().and_then(number).map(|n| n != 0.0),
                Role::Radio => selected = v.as_deref().and_then(number).map(|n| n != 0.0),
                Role::TextField | Role::ComboBox => {
                    value = v.and_then(|v| v.downcast_ref::<CFString>().map(|s| s.to_string()))
                }
                Role::Slider => value = v.as_deref().and_then(number).map(|n| format!("{n}")),
                _ => {}
            }
        }
        if name.is_empty() && role == Role::ListItem {
            name = inner_text(&e, 3);
        }
        let names = actions(&e);
        let has = |a: &str| names.iter().any(|n| n == a);
        let mut acts = vec![];
        if has("AXPress") {
            acts.push(match role {
                Role::Toggle => Act::Toggle,
                Role::Radio | Role::ListItem => Act::Select,
                _ => Act::Invoke,
            });
        }
        // A table's row selects through the row, or else through its table's selected rows (Safari's Settings).
        if role == Role::ListItem && (settable(&e, "AXSelected") || role_s == "AXRow") && !acts.contains(&Act::Select) {
            acts.push(Act::Select);
        }
        if !secret
            && matches!(role, Role::TextField | Role::ComboBox | Role::Slider)
            && settable(&e, "AXValue")
        {
            acts.push(Act::SetValue);
        }
        if has("AXIncrement") {
            acts.push(Act::Increment);
        }
        if has("AXDecrement") {
            acts.push(Act::Decrement);
        }
        let expanded = flag(&e, "AXExpanded");
        if expanded.is_some() && settable(&e, "AXExpanded") {
            acts.extend([Act::Expand, Act::Collapse]);
        }
        if has("AXScrollToVisible") {
            acts.push(Act::Scroll);
        }
        if !matches!(
            role,
            Role::Text | Role::Heading | Role::Container | Role::Window
        ) && settable(&e, "AXFocused")
            && !secret
        {
            acts.push(Act::Focus);
        }
        let disabled = flag(&e, "AXEnabled") == Some(false);
        let url = if matches!(role, Role::Link) || role_s == "AXWebArea" { url_of(&e) } else { None };
        let mut kids = vec![];
        if depth < MAX_DEPTH {
            let mut count: HashMap<String, u32> = HashMap::new();
            for c in children(&e) {
                if *seen >= MAX_ELEMENTS {
                    break;
                }
                let id = [
                    text(&c, "AXIdentifier"),
                    text(&c, "AXTitle"),
                    text(&c, "AXDescription"),
                ]
                .into_iter()
                .find(|s| !s.is_empty())
                .unwrap_or_default();
                let base = format!("{}:{}", text(&c, "AXRole"), id);
                let n = count.entry(base.clone()).or_insert(0);
                *n += 1;
                let ck = format!("{key}/{base}#{n}");
                kids.push(self.node(c, ck, depth + 1, seen));
            }
        }
        self.last.insert(key.clone(), e);
        Node {
            key,
            role,
            name,
            value,
            checked,
            expanded,
            selected,
            disabled,
            secret,
            acts,
            children: kids,
            hint,
            url,
        }
    }

    /// An app's Settings item in its app menu: the item with the ⌘, shortcut (its name differs by language and
    /// version: Settings…, Preferences…, Einstellungen…).
    fn settings_item(a: &AXUIElement) -> Option<CFRetained<AXUIElement>> {
        let bar = attr(a, "AXMenuBar").and_then(|v| v.downcast::<AXUIElement>().ok())?;
        // The app menu is the bar's second item (the Apple menu is the first).
        let app_menu = children(&bar).into_iter().nth(1)?;
        children(&app_menu)
            .into_iter()
            .flat_map(|m| children(&m))
            .find(|i| text(i, "AXMenuItemCmdChar") == "," && attr(i, "AXMenuItemCmdModifiers").as_deref().and_then(number) == Some(0.0))
    }

    /// Safari's Settings window, from its app menu (`settings_item`).
    fn safari_settings(pid: libc::pid_t) -> Result<(), Fail> {
        let a = unsafe { AXUIElement::new_application(pid) };
        unsafe { a.set_messaging_timeout(2.0) };
        let item = Self::settings_item(&a).ok_or_else(|| Fail::new("failed", "Safari's menu has no Settings item."))?;
        match unsafe { item.perform_action(&cfstr("AXPress")) } {
            AXError::Success => Ok(()),
            err => Err(ax_fail(err, "Settings")),
        }
    }
}

impl Platform for Ax {
    fn trusted(&self) -> bool {
        unsafe { AXIsProcessTrusted() }
    }

    fn launch(&mut self, t: &Target) -> Result<(), Fail> {
        if let Launch::App(name) = t.launch() {
            let id = find_app(&name)?;
            let ok = std::process::Command::new("/usr/bin/open").args(["-b", &id]).status().is_ok_and(|s| s.success());
            if !ok {
                return Err(Fail::new("failed", format!("{name} did not open.")));
            }
            self.other = Some(id);
            return Ok(());
        }
        if let Launch::Browser(app, url) = t.launch() {
            let mut c = std::process::Command::new("/usr/bin/open");
            c.args(["-b", bundle(app)]);
            // Checked by the allowlist: an https site or the browser's own settings, never an option for `open`.
            c.args(url.iter().filter(|u| !u.starts_with('-')));
            if !c.status().is_ok_and(|s| s.success()) {
                return Err(Fail::new("failed", format!("{} did not open.", app.label())));
            }
            if url.is_none() {
                let end = std::time::Instant::now() + std::time::Duration::from_secs(8);
                let pid = loop {
                    if let Some(p) = Self::pid(bundle(app)) {
                        break p;
                    }
                    if std::time::Instant::now() >= end {
                        return Err(Fail::new("failed", "Safari did not start."));
                    }
                    std::thread::sleep(std::time::Duration::from_millis(200));
                };
                // Just started, its menu bar may not be there yet.
                let mut last = Fail::new("failed", "Safari's Settings did not open.");
                for _ in 0..10 {
                    match Self::safari_settings(pid) {
                        Ok(()) => return Ok(()),
                        Err(f) => last = f,
                    }
                    std::thread::sleep(std::time::Duration::from_millis(300));
                }
                return Err(last);
            }
            return Ok(());
        }
        let Launch::Uri(uri) = t.launch() else {
            return Err(Fail::new(
                "not_supported",
                "Only System Settings opens on a Mac.",
            ));
        };
        let ok = std::process::Command::new("/usr/bin/open")
            .arg(&uri)
            .status()
            .is_ok_and(|s| s.success());
        if ok {
            Ok(())
        } else {
            Err(Fail::new("failed", "System Settings did not open."))
        }
    }

    fn snapshot(&mut self, app: App) -> Result<Node, Fail> {
        if !matches!(app, App::MacSystemSettings | App::Other) && !app.browser() {
            return Err(Fail::new(
                "not_supported",
                "This app is not operated on a Mac.",
            ));
        }
        if auth_window() {
            return Err(crate::driver::needs_auth());
        }
        let id = match (app, &self.other) {
            (App::Other, Some(id)) => id.as_str(),
            (App::Other, None) => return Err(Fail::new("not_open", "Open the app first (op open).")),
            _ => bundle(app),
        };
        let pid = Self::pid(id)
            .ok_or_else(|| Fail::new("no_window", format!("{} is not open.", app.label())))?;
        let a = unsafe { AXUIElement::new_application(pid) };
        unsafe { a.set_messaging_timeout(2.0) };
        // Apps built on Chromium (Electron: Teams, Discord, Slack) build their accessibility only when asked, too.
        if matches!(app, App::Chrome | App::Edge | App::Firefox | App::Other) {
            // Chromium and Firefox build their web pages' accessibility only for a client that asks for it.
            let yes: &CFType = CFBoolean::new(true);
            let name = if app == App::Firefox { "AXEnhancedUserInterface" } else { "AXManualAccessibility" };
            unsafe { a.set_attribute_value(&cfstr(name), yes) };
        }
        let w = ["AXFocusedWindow", "AXMainWindow"]
            .into_iter()
            .find_map(|n| attr(&a, n).and_then(|v| v.downcast::<AXUIElement>().ok()))
            .or_else(|| {
                children(&a)
                    .into_iter()
                    .find(|c| text(c, "AXRole") == "AXWindow")
            })
            .ok_or_else(|| {
                if self.trusted() {
                    Fail::new("no_window", format!("{} has no window open.", app.label()))
                } else {
                    ax_fail(AXError::APIDisabled, "reading")
                }
            })?;
        self.last.clear();
        let mut seen = 0;
        // A browser: only its page (never the tabs, bookmarks or address bar), or a window with no page (Safari's
        // Settings) whole.
        if app.browser()
            && let Some(page) = web_area(&w, 12)
        {
            let title = text(&w, "AXTitle");
            let mut area = self.node(page, "w/page".into(), 1, &mut seen);
            let url = area.url.take();
            area.role = Role::Container;
            area.name.clear();
            return Ok(Node { key: "w".into(), role: Role::Window, name: title, url, children: vec![area], ..Node::default() });
        }
        if app.browser() && app != App::Safari {
            return Err(Fail::new("no_window", format!("{} shows no page yet.", app.label())));
        }
        let mut root = self.node(w, "w".into(), 0, &mut seen);
        root.role = Role::Window;
        // Any other app: its Settings window opens from its app menu (Mail, Zoom, Spotify...), shown as one button.
        if app == App::Other
            && let Some(item) = Self::settings_item(&a)
        {
            let name = text(&item, "AXTitle");
            root.children.push(Node { key: "menu:settings".into(), role: Role::Button, name, acts: vec![Act::Invoke], ..Node::default() });
            self.last.insert("menu:settings".into(), item);
        }
        Ok(root)
    }

    fn act(&mut self, key: &str, act: Act, value: Option<&str>) -> Result<(), Fail> {
        let e = self
            .last
            .get(key)
            .ok_or_else(|| Fail::new("stale_ref", "That element is gone: read again."))?;
        if text(e, "AXSubrole") == "AXSecureTextField" && matches!(act, Act::SetValue | Act::Focus)
        {
            return Err(Fail::new(
                "secret_field",
                "That is a password field: Autoheal never types or reads passwords.",
            ));
        }
        let press = |a: &'static str| match unsafe { e.perform_action(&cfstr(a)) } {
            AXError::Success => Ok(()),
            err => Err(ax_fail(err, a)),
        };
        let set = |name: &'static str, v: &CFType| match unsafe {
            e.set_attribute_value(&cfstr(name), v)
        } {
            AXError::Success => Ok(()),
            err => Err(ax_fail(err, name)),
        };
        let yes: &CFType = CFBoolean::new(true);
        match act {
            Act::Invoke | Act::Toggle => press("AXPress"),
            Act::Select if settable(e, "AXSelected") => set("AXSelected", yes),
            Act::Select if !actions(e).iter().any(|a| a == "AXPress") => {
                if set("AXSelected", yes).is_ok() {
                    return Ok(());
                }
                // The table (or outline) holding the row, a few levels up, selects it.
                let row: &CFType = e;
                let rows = CFArray::from_objects(&[row]);
                let mut up = attr(e, "AXParent").and_then(|v| v.downcast::<AXUIElement>().ok());
                for _ in 0..3 {
                    let Some(t) = up else { break };
                    if unsafe { t.set_attribute_value(&cfstr("AXSelectedRows"), &rows) } == AXError::Success {
                        return Ok(());
                    }
                    up = attr(&t, "AXParent").and_then(|v| v.downcast::<AXUIElement>().ok());
                }
                Err(Fail::new("failed", "That row could not be selected."))
            }
            Act::Select => press("AXPress"),
            Act::Increment => press("AXIncrement"),
            Act::Decrement => press("AXDecrement"),
            Act::Scroll => press("AXScrollToVisible"),
            Act::Focus => set("AXFocused", yes),
            Act::Expand | Act::Collapse => set("AXExpanded", CFBoolean::new(act == Act::Expand)),
            Act::SetValue => {
                let v = value.unwrap_or("");
                if text(e, "AXRole") == "AXSlider" {
                    let n: f64 = v
                        .trim()
                        .parse()
                        .map_err(|_| Fail::new("bad_request", "A slider takes a number."))?;
                    set("AXValue", &CFNumber::new_f64(n))
                } else {
                    set("AXValue", &CFString::from_str(v))
                }
            }
        }
    }

    fn identity(&self) -> Vec<String> {
        [
            objc2_foundation::NSFullUserName().to_string(),
            objc2_foundation::NSUserName().to_string(),
        ]
        .into_iter()
        .filter(|s| !s.trim().is_empty())
        .collect()
    }

    fn pointer(&self) -> Option<(f64, f64)> {
        let p = objc2_app_kit::NSEvent::mouseLocation();
        Some((p.x, p.y))
    }

    fn esc_down(&self) -> bool {
        // shortcut: CGEventSourceKeyState may need Input Monitoring on some macOS versions (then it stays false and
        // only the mouse takes back control); upgrade to a global key monitor if Esc must always work.
        unsafe extern "C" {
            fn CGEventSourceKeyState(state: i32, key: u16) -> bool;
        }
        const COMBINED_SESSION: i32 = 0;
        const ESCAPE: u16 = 53;
        unsafe { CGEventSourceKeyState(COMBINED_SESSION, ESCAPE) }
    }
}
