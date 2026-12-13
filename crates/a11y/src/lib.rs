//! Autoheal's own accessibility-based computer use (milestone 1): it reads a window of an allow-listed settings app
//! as a compact outline (`outline`), acts on one element by its ref (invoke, toggle, select, set a value, expand,
//! focus, scroll) and sends only what changed after the first read (`outline::diff`). It runs in the signed-in user's
//! session (the GUI), never in the SYSTEM/root service: the agent's `ui` tool reaches it through the service's pipe.
//!
//! The parts every OS shares (the outline, refs, diff, password redaction, the allowlist, the driver's protocol) are
//! plain Rust tested anywhere; the `platform` feature adds the OS layer: Windows UI Automation (`win`), macOS
//! Accessibility (`mac`); Linux AT-SPI is not supported yet.

pub mod allow;
pub mod driver;
pub mod outline;

#[cfg(all(feature = "platform", target_os = "macos"))]
pub mod mac;
#[cfg(all(feature = "platform", windows))]
pub mod win;

pub use allow::{App, Target};
pub use driver::Driver;
pub use outline::{Node, Role};

/// What can be done to one element. The model names them by these words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    Invoke,
    Toggle,
    Select,
    SetValue,
    Expand,
    Collapse,
    Focus,
    Scroll,
    Increment,
    Decrement,
}

impl Act {
    pub const ALL: &[Act] = &[
        Act::Invoke,
        Act::Toggle,
        Act::Select,
        Act::SetValue,
        Act::Expand,
        Act::Collapse,
        Act::Focus,
        Act::Scroll,
        Act::Increment,
        Act::Decrement,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Act::Invoke => "invoke",
            Act::Toggle => "toggle",
            Act::Select => "select",
            Act::SetValue => "set_value",
            Act::Expand => "expand",
            Act::Collapse => "collapse",
            Act::Focus => "focus",
            Act::Scroll => "scroll",
            Act::Increment => "increment",
            Act::Decrement => "decrement",
        }
    }

    pub fn parse(s: &str) -> Option<Act> {
        Act::ALL.iter().copied().find(|a| a.name() == s)
    }
}

/// Why something could not be done: a short machine `code` (the agent maps it) and a plain message for the model.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fail {
    pub code: &'static str,
    pub message: String,
}

impl Fail {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Fail {
            code,
            message: message.into(),
        }
    }
}

/// The OS layer the driver works through. One instance per run; it keeps the elements of its last snapshot so `act`
/// finds them by key.
pub trait Platform {
    /// The OS lets this process use accessibility (macOS: the Accessibility permission). Never prompts.
    fn trusted(&self) -> bool {
        true
    }
    /// Opens the target (a Settings page) without waiting for it.
    fn launch(&mut self, t: &Target) -> Result<(), Fail>;
    /// The target app's front window as a tree, or Err(no_window) while it has none. Refuses an elevated window or
    /// the secure desktop (`elevated`, `secure_desktop`).
    fn snapshot(&mut self, app: App) -> Result<Node, Fail>;
    /// Does `act` on the element with `key` from the last snapshot (`stale_ref` when it is gone).
    fn act(&mut self, key: &str, act: Act, value: Option<&str>) -> Result<(), Fail>;
    /// Where the pointer is (screen pixels): the user moving it takes back control.
    fn pointer(&self) -> Option<(f64, f64)>;
    /// Esc is held down now: the user takes back control.
    fn esc_down(&self) -> bool;
    /// The signed-in user's names (full name, account name) from the OS: outlines show them as `[account]`.
    fn identity(&self) -> Vec<String> {
        vec![]
    }
    /// The window the last snapshot read, as an id that stays valid while it is open (Windows: its handle): an undo
    /// comes back to that very window (Notepad keeps word wrap per window). None where windows have no such id.
    fn window(&self) -> Option<String> {
        None
    }
    /// The next snapshots read only the window `id` (from `window`) of `app`, never another one or a new one;
    /// `no_window` when it is closed.
    fn attach(&mut self, _app: App, _id: &str) -> Result<(), Fail> {
        Err(Fail::new("no_window", "That window can't be found again."))
    }
}

/// The OS layer of this computer (`platform` feature): UI Automation on Windows, Accessibility on macOS, and on Linux
/// one that says it is not supported.
#[cfg(feature = "platform")]
pub fn platform() -> Box<dyn Platform + Send> {
    #[cfg(windows)]
    return Box::new(win::Uia::new());
    #[cfg(target_os = "macos")]
    return Box::new(mac::Ax::default());
    #[cfg(not(any(windows, target_os = "macos")))]
    return Box::new(Unsupported);
}

/// Linux (AT-SPI) and anything else: every call says it is not supported yet.
pub struct Unsupported;

impl Platform for Unsupported {
    fn launch(&mut self, _: &Target) -> Result<(), Fail> {
        Err(unsupported())
    }
    fn snapshot(&mut self, _: App) -> Result<Node, Fail> {
        Err(unsupported())
    }
    fn act(&mut self, _: &str, _: Act, _: Option<&str>) -> Result<(), Fail> {
        Err(unsupported())
    }
    fn pointer(&self) -> Option<(f64, f64)> {
        None
    }
    fn esc_down(&self) -> bool {
        false
    }
}

fn unsupported() -> Fail {
    Fail::new(
        "not_supported",
        "Operating apps is not supported on this system yet.",
    )
}
