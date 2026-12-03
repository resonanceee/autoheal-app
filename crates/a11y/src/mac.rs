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
/// Elements read per snapshot at most: System Settings panes have a few hundred.
const MAX_ELEMENTS: usize = 1500;
const MAX_DEPTH: usize = 40;

/// The elements of the last snapshot by key.
#[derive(Default)]
pub struct Ax {
    last: HashMap<String, CFRetained<AXUIElement>>,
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

impl Ax {
    fn pid() -> Option<libc::pid_t> {
        let id = objc2_foundation::NSString::from_str(SETTINGS);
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
        let hint = [text(&e, "AXIdentifier"), sub.clone()]
            .into_iter()
            .find(|s| !s.is_empty())
            .unwrap_or_default();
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
        if role == Role::ListItem && settable(&e, "AXSelected") && !acts.contains(&Act::Select) {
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
        }
    }
}

impl Platform for Ax {
    fn trusted(&self) -> bool {
        unsafe { AXIsProcessTrusted() }
    }

    fn launch(&mut self, t: &Target) -> Result<(), Fail> {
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
        if app != App::MacSystemSettings {
            return Err(Fail::new(
                "not_supported",
                "Only System Settings is operated on a Mac.",
            ));
        }
        let pid =
            Self::pid().ok_or_else(|| Fail::new("no_window", "System Settings is not open."))?;
        let a = unsafe { AXUIElement::new_application(pid) };
        unsafe { a.set_messaging_timeout(2.0) };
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
                    Fail::new("no_window", "System Settings has no window open.")
                } else {
                    ax_fail(AXError::APIDisabled, "reading")
                }
            })?;
        self.last.clear();
        let mut seen = 0;
        let mut root = self.node(w, "w".into(), 0, &mut seen);
        root.role = Role::Window;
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
