//! Windows UI Automation: reads the allowed app's window as a `Node` tree and acts on one element through its UIA
//! pattern (Invoke, Toggle, Value...), never by synthesizing mouse or keyboard input.
//!
//! COM pointers are not `Send` and Microsoft's threading guidance is to make UIA calls from a thread that owns no
//! windows, so every UIA call runs on one worker thread (MTA) that `Uia` talks to over a channel; the GUI's own threads
//! never call UIA. `pointer` and `esc_down` are plain Win32 and run on the caller's thread (the driver polls them).
//!
//! A window is read only when it belongs to the app: Settings (SystemSettings.exe, usually inside an
//! ApplicationFrameHost frame), Device Manager (mmc.exe), or, for Control Panel, a window of its possible hosts that is
//! new since the launch, so a File Explorer window the user had open is never read. Windows of elevated processes and
//! the secure desktop (UAC prompt, Ctrl+Alt+Del) are refused: Windows does not let a normal app operate them. Any
//! other app (`App::Other`) is the Start menu's app by that name, started through its AppsFolder id; its windows are
//! those whose program or title say that app (`allow::window_of`), never a browser's, the shell's or a refused app's.

// The windows crate's constants keep their C names, and matching on them is clearer than chains of ==.
#![allow(non_upper_case_globals)]

use crate::allow::{App, Launch};
use crate::{Act, Fail, Node, Platform, Role, Target};
use std::collections::{HashMap, HashSet};
use std::sync::mpsc;
use windows::Win32::Foundation::{CloseHandle, E_ACCESSDENIED, HANDLE, HWND, POINT};
use windows::Win32::Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, COINIT_MULTITHREADED,
    CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::Win32::System::StationsAndDesktops::{
    CloseDesktop, DESKTOP_CONTROL_FLAGS, DESKTOP_READOBJECTS, GetUserObjectInformationW,
    OpenInputDesktop, UOI_NAME,
};
use windows::Win32::System::Threading::{
    OpenProcess, OpenProcessToken, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    QueryFullProcessImageNameW,
};
use windows::Win32::System::Variant::{VARENUM, VT_ARRAY, VT_BOOL, VT_I4};
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_ESCAPE};
use windows::Win32::UI::Shell::{
    SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, GetCursorPos, GetForegroundWindow, GetWindowThreadProcessId, IsIconic, SW_RESTORE,
    SW_SHOWNORMAL, SetForegroundWindow, ShowWindow,
};
use windows::core::{BSTR, HRESULT, HSTRING, Interface, PCWSTR, PWSTR, w};

/// Caps of one tree read: Settings pages have a few hundred elements.
const MAX_DEPTH: usize = 40;
const MAX_NODES: usize = 1500;

/// Control Panel windows this process read, by applet (`control.exe /name …`): opening the applet again while one is
/// open brings that window forward instead of a new one (Folder Options), and it is read again.
static PANELS: std::sync::Mutex<Vec<(String, isize)>> = std::sync::Mutex::new(Vec::new());

/// Processes that may host a Control Panel applet (some applets open Settings instead).
const PANEL_HOSTS: &[&str] = &[
    "explorer.exe",
    "rundll32.exe",
    "control.exe",
    "mmc.exe",
    "systemsettings.exe",
];

type Job = Box<dyn FnOnce(&mut Worker) + Send>;

/// The Windows `Platform`: a handle to the UIA worker thread.
pub struct Uia {
    /// The worker's queue, or why it did not start.
    jobs: Result<mpsc::Sender<Job>, String>,
}

impl Default for Uia {
    fn default() -> Self {
        Self::new()
    }
}

impl Uia {
    /// Starts the worker thread and waits until it has UI Automation (or failed to get it).
    pub fn new() -> Self {
        let (tx, rx) = mpsc::channel::<Job>();
        let (ready_tx, ready_rx) = mpsc::channel::<Result<(), String>>();
        let spawned = std::thread::Builder::new()
            .name("uia".into())
            .spawn(move || {
                let com = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
                // The worker (and its COM pointers) must be gone before CoUninitialize.
                match Worker::new() {
                    Ok(mut w) => {
                        let _ = ready_tx.send(Ok(()));
                        for job in rx {
                            job(&mut w);
                        }
                    }
                    Err(e) => {
                        let _ = ready_tx.send(Err(e.message()));
                    }
                }
                if com {
                    unsafe { CoUninitialize() };
                }
            });
        let jobs = match spawned
            .map_err(|e| e.to_string())
            .and_then(|_| ready_rx.recv().map_err(|e| e.to_string()))
        {
            Ok(Ok(())) => Ok(tx),
            Ok(Err(e)) | Err(e) => Err(e),
        };
        Uia { jobs }
    }

    /// Runs `f` on the worker and waits for its answer.
    fn call<T: Send + 'static>(
        &self,
        f: impl FnOnce(&mut Worker) -> Result<T, Fail> + Send + 'static,
    ) -> Result<T, Fail> {
        let jobs = self.jobs.as_ref().map_err(|e| {
            Fail::new(
                "failed",
                format!("Windows UI Automation is not available: {e}"),
            )
        })?;
        let gone = || Fail::new("failed", "Windows UI Automation stopped working.");
        let (tx, rx) = mpsc::channel();
        jobs.send(Box::new(move |w| {
            let _ = tx.send(f(w));
        }))
        .map_err(|_| gone())?;
        rx.recv().map_err(|_| gone())?
    }
}

impl Platform for Uia {
    fn launch(&mut self, t: &Target) -> Result<(), Fail> {
        let l = t.launch();
        self.call(move |w| w.launch(l))
    }

    fn snapshot(&mut self, app: App) -> Result<Node, Fail> {
        self.call(move |w| w.snapshot(app))
    }

    fn act(&mut self, key: &str, act: Act, value: Option<&str>) -> Result<(), Fail> {
        let (key, value) = (key.to_string(), value.map(String::from));
        self.call(move |w| w.act(&key, act, value.as_deref()))
    }

    fn window(&self) -> Option<String> {
        self.call(|w| Ok(w.read)).ok().flatten().map(|h| h.to_string())
    }

    fn attach(&mut self, _app: App, id: &str) -> Result<(), Fail> {
        let h: isize = id.parse().map_err(|_| Fail::new("bad_request", "Not a window id."))?;
        self.call(move |w| {
            let tops = w.tops()?;
            if !tops.iter().any(|t| t.hwnd == h) {
                return Err(Fail::new("no_window", "That window is closed."));
            }
            w.before = tops.iter().map(|t| t.hwnd).collect();
            (w.pinned, w.prefer) = (Some(h), None);
            forward(h);
            Ok(())
        })
    }

    fn pointer(&self) -> Option<(f64, f64)> {
        let mut p = POINT::default();
        unsafe { GetCursorPos(&mut p) }.ok()?;
        Some((p.x as f64, p.y as f64))
    }

    fn esc_down(&self) -> bool {
        unsafe { GetAsyncKeyState(VK_ESCAPE.0 as i32) < 0 }
    }

    fn identity(&self) -> Vec<String> {
        use windows::Win32::Security::Authentication::Identity::{GetUserNameExW, NameDisplay};
        let mut buf = [0u16; 256];
        let mut len = buf.len() as u32;
        let display =
            unsafe { GetUserNameExW(NameDisplay, Some(PWSTR(buf.as_mut_ptr())), &mut len) }
                .then(|| String::from_utf16_lossy(&buf[..len as usize]));
        display
            .into_iter()
            .chain(std::env::var("USERNAME").ok())
            .filter(|s| !s.trim().is_empty())
            .collect()
    }
}

/// A top-level window, as UIA listed it.
struct Top {
    e: IUIAutomationElement,
    hwnd: isize,
    pid: u32,
    class: String,
    /// The window's title.
    name: String,
}

/// Lives on the worker thread: UIA, its cache requests, and the elements of the last snapshot by key.
struct Worker {
    uia: IUIAutomation,
    all: IUIAutomationCondition,
    /// What a top-level window needs to be matched to an app.
    top: IUIAutomationCacheRequest,
    /// The whole control-view subtree of a window in one cross-process call. Never a value: those are fetched per
    /// element after checking it is not a password field.
    tree: IUIAutomationCacheRequest,
    elements: HashMap<String, IUIAutomationElement>,
    /// Top-level windows that existed before the last launch.
    before: HashSet<isize>,
    /// The app the last `Launch::App` started (`App::Other`): its name as the Start menu shows it.
    other: Option<String>,
    /// The foreground window when the last launch started.
    fg_launch: isize,
    /// The Control Panel applet the last launch opened (`/name` argument).
    applet: Option<String>,
    /// `attach`: only this window (and an untitled popup of its process in front, its open menu) is read.
    pinned: Option<isize>,
    /// The app's window already open that the last launch brought forward instead of starting another (`App::Other`).
    prefer: Option<isize>,
    /// The titled window the last snapshot read (`Platform::window`).
    read: Option<isize>,
}

impl Worker {
    fn new() -> windows::core::Result<Self> {
        unsafe {
            let uia: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
            let all = uia.CreateTrueCondition()?;
            let top = uia.CreateCacheRequest()?;
            for p in [
                UIA_NativeWindowHandlePropertyId,
                UIA_ProcessIdPropertyId,
                UIA_ClassNamePropertyId,
                UIA_NamePropertyId,
            ] {
                top.AddProperty(p)?;
            }
            let tree = uia.CreateCacheRequest()?;
            tree.SetTreeScope(TreeScope_Subtree)?;
            tree.SetTreeFilter(&uia.ControlViewCondition()?)?;
            for p in [
                UIA_RuntimeIdPropertyId,
                UIA_ControlTypePropertyId,
                UIA_NamePropertyId,
                UIA_AutomationIdPropertyId,
                UIA_HelpTextPropertyId,
                UIA_IsEnabledPropertyId,
                UIA_IsPasswordPropertyId,
                UIA_IsKeyboardFocusablePropertyId,
                UIA_ToggleToggleStatePropertyId,
                UIA_ExpandCollapseExpandCollapseStatePropertyId,
                UIA_SelectionItemIsSelectedPropertyId,
                UIA_ValueIsReadOnlyPropertyId,
                UIA_RangeValueIsReadOnlyPropertyId,
                UIA_AriaRolePropertyId,
                UIA_WindowIsModalPropertyId,
            ] {
                tree.AddProperty(p)?;
            }
            for p in [
                UIA_InvokePatternId,
                UIA_TogglePatternId,
                UIA_ValuePatternId,
                UIA_RangeValuePatternId,
                UIA_SelectionItemPatternId,
                UIA_ExpandCollapsePatternId,
                UIA_ScrollItemPatternId,
            ] {
                tree.AddPattern(p)?;
            }
            Ok(Worker {
                uia,
                all,
                top,
                tree,
                elements: HashMap::new(),
                before: HashSet::new(),
                other: None,
                fg_launch: 0,
                applet: None,
                pinned: None,
                prefer: None,
                read: None,
            })
        }
    }

    /// The desktop's top-level windows (the root's children only: never its descendants).
    fn tops(&self) -> Result<Vec<Top>, Fail> {
        unsafe {
            let root = self.uia.GetRootElement().map_err(err)?;
            let found = root
                .FindAllBuildCache(TreeScope_Children, &self.all, &self.top)
                .map_err(err)?;
            let mut out = vec![];
            for i in 0..found.Length().map_err(err)? {
                let Ok(e) = found.GetElement(i) else { continue };
                let (Ok(h), Ok(pid)) = (e.CachedNativeWindowHandle(), e.CachedProcessId()) else {
                    continue;
                };
                let class = e
                    .CachedClassName()
                    .map(|c| c.to_string())
                    .unwrap_or_default();
                let name = e.CachedName().map(|n| n.to_string()).unwrap_or_default();
                out.push(Top {
                    e,
                    hwnd: h.0 as isize,
                    pid: pid as u32,
                    class,
                    name,
                });
            }
            Ok(out)
        }
    }

    fn launch(&mut self, l: Launch) -> Result<(), Fail> {
        let tops = self.tops()?;
        self.before = tops.iter().map(|t| t.hwnd).collect();
        self.fg_launch = unsafe { GetForegroundWindow() }.0 as isize;
        (self.pinned, self.prefer, self.applet) = (None, None, None);
        match l {
            Launch::Uri(u) => open_uri(&u),
            Launch::App(name) => {
                let (id, shown) = start_app(&name)?;
                if let Some(why) = crate::allow::refused_app(&id).or_else(|| crate::allow::refused_app(&shown)) {
                    return Err(Fail::new("not_allowed", why));
                }
                // Its window already open (the topmost one) is the one the user means: brought forward, never a new
                // one (the Windows test of 0.8.5: each "open Notepad" started another window, and word wrap is per
                // window).
                let open = tops.iter().find(|t| !t.name.trim().is_empty() && crate::allow::window_of(&shown, &exe_name(t.pid).unwrap_or_default(), &t.name)).map(|t| t.hwnd);
                self.other = Some(shown);
                if let Some(h) = open {
                    self.prefer = Some(h);
                    forward(h);
                    return Ok(());
                }
                open_uri(&format!("shell:AppsFolder\\{id}"))
            }
            Launch::Browser(app, url) => {
                let exe = match app {
                    App::Chrome => "chrome.exe",
                    App::Edge => "msedge.exe",
                    App::Firefox => "firefox.exe",
                    _ => return Err(Fail::new("not_supported", format!("{} is not on Windows.", app.label()))),
                };
                // The URL is checked by the allowlist (an https site or the browser's own settings): no spaces, quotes
                // or options. The shell finds the browser by its App Paths entry.
                let url = url.filter(|u| !u.starts_with('-') && !u.contains([' ', '"'])).unwrap_or_default();
                if open_with(exe, &url).is_ok() {
                    return Ok(());
                }
                // No App Paths entry (Edge's EdgeCore\<version> layout has none): where the browsers install.
                let found = browser_exe(exe).ok_or_else(|| Fail::new("failed", format!("{} is not installed.", app.label())))?;
                use std::process::Stdio;
                std::process::Command::new(found)
                    .arg(&url)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                    .map(|_| ())
                    .map_err(|e| Fail::new("failed", format!("{} did not open: {e}", app.label())))
            }
            Launch::System32(exe, args) => {
                let root = std::env::var_os("SystemRoot").ok_or_else(|| {
                    Fail::new(
                        "failed",
                        "Windows' folder is not known (SystemRoot is not set).",
                    )
                })?;
                let mut c = std::process::Command::new(
                    std::path::Path::new(&root).join("System32").join(exe),
                );
                c.args(&args);
                if exe == "control.exe" {
                    self.applet = Some(args.join(" "));
                }
                if exe == "mmc.exe" {
                    // Device Manager opens without a UAC prompt, read-only for changes that need an administrator.
                    c.env("__COMPAT_LAYER", "RunAsInvoker");
                }
                match c.spawn() {
                    Ok(_) => Ok(()),
                    // ERROR_ELEVATION_REQUIRED
                    Err(e) if e.raw_os_error() == Some(740) => Err(elevated()),
                    Err(e) => Err(Fail::new("failed", format!("Could not start {exe}: {e}"))),
                }
            }
        }
    }

    /// Whether `t` is a window of `app` (`exe`: its process image name, lowercase; `fg`: the foreground window).
    fn is_app(&self, app: App, t: &Top, exe: &str, fg: isize) -> bool {
        match app {
            App::WinSettings => exe == "systemsettings.exe" || settings_frame(t, exe),
            App::WinDeviceManager => exe == "mmc.exe",
            // A new window; or, the applet open already, the one the launch brought forward or Autoheal read before.
            App::WinControlPanel => {
                let again = (t.hwnd == fg && fg != self.fg_launch)
                    || self.applet.as_ref().is_some_and(|a| PANELS.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|(x, h)| x == a && *h == t.hwnd));
                (!self.before.contains(&t.hwnd) || again)
                    && (PANEL_HOSTS.contains(&exe) || settings_frame(t, exe))
            }
            App::Chrome => exe == "chrome.exe",
            App::Edge => exe == "msedge.exe",
            App::Firefox => exe == "firefox.exe",
            App::Other => self.other.as_deref().is_some_and(|n| crate::allow::window_of(n, exe, &t.name)),
            App::MacSystemSettings | App::Safari => false,
        }
    }

    fn snapshot(&mut self, app: App) -> Result<Node, Fail> {
        if secure_desktop() {
            return Err(secure());
        }
        let fg = unsafe { GetForegroundWindow() }.0 as isize;
        let mut exes: HashMap<u32, String> = HashMap::new();
        let tops = self.tops()?;
        let pinned = self.pinned.and_then(|h| tops.iter().find(|t| t.hwnd == h).map(|t| (h, t.pid)));
        if self.pinned.is_some() && pinned.is_none() {
            return Err(Fail::new("no_window", format!("The {} window is closed.", app.label())));
        }
        let t = tops
            .into_iter()
            .filter(|t| match pinned {
                // shortcut: an untitled window of its process in front is its open menu or popup; a second titled
                // window of the same process (Notepad's) never is. Upgrade if an app shows untitled windows of its own.
                Some((h, pid)) => t.hwnd == h || (t.pid == pid && t.hwnd == fg && t.name.trim().is_empty()),
                None => {
                    let exe = exes
                        .entry(t.pid)
                        .or_insert_with(|| exe_name(t.pid).unwrap_or_default());
                    self.is_app(app, t, exe, fg)
                }
            })
            .max_by_key(|t| (t.hwnd == fg, Some(t.hwnd) == self.prefer, !self.before.contains(&t.hwnd)))
            .ok_or_else(|| {
                Fail::new(
                    "no_window",
                    format!("{} has no window open yet.", app.label()),
                )
            })?;
        if elevated_pid(t.pid) {
            return Err(elevated());
        }
        if !t.name.trim().is_empty() {
            self.read = Some(t.hwnd);
            if app == App::WinControlPanel
                && let Some(a) = &self.applet
            {
                let mut p = PANELS.lock().unwrap_or_else(|e| e.into_inner());
                p.retain(|(x, _)| x != a);
                p.push((a.clone(), t.hwnd));
            }
        }
        let closed = |e| match err(e) {
            f if f.code == "stale_ref" => {
                Fail::new("no_window", format!("The {} window closed.", app.label()))
            }
            f => f,
        };
        let mut elements = HashMap::new();
        let mut count = 0;
        if app.browser() {
            // Only the page: never the tabs, the address bar or the bookmarks.
            let doc = unsafe {
                let is_doc = self.uia.CreatePropertyCondition(UIA_ControlTypePropertyId, &windows::Win32::System::Variant::VARIANT::from(UIA_DocumentControlTypeId.0)).map_err(err)?;
                // None found comes back as an error with S_OK: the page is not there yet (read again).
                t.e.FindFirstBuildCache(TreeScope_Descendants, &is_doc, &self.tree).map_err(|e| {
                    if e.code().is_ok() { Fail::new("no_window", format!("{} shows no page yet.", app.label())) } else { closed(e) }
                })?
            };
            // The page's own title: the window's adds the profile's name (a person's, often) and the other tabs' count.
            let title = unsafe { doc.CachedName() }.map(|s| s.to_string()).unwrap_or_default();
            let url = unsafe { doc.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId).and_then(|v| v.CurrentValue()) }.ok().map(|s| s.to_string());
            let mut page = node(&doc, 1, &mut count, &mut elements, true)
                .ok_or_else(|| Fail::new("no_window", format!("{} shows no page yet.", app.label())))?;
            (page.role, page.value) = (Role::Container, None);
            page.name.clear();
            self.elements = elements;
            return Ok(Node { key: "w".into(), role: Role::Window, name: title, url, children: vec![page], ..Node::default() });
        }
        let root = unsafe { t.e.BuildUpdatedCache(&self.tree) }.map_err(closed)?;
        let mut tree = node(&root, 0, &mut count, &mut elements, false).ok_or_else(|| {
            Fail::new(
                "failed",
                format!("Could not read the {} window.", app.label()),
            )
        })?;
        tree.role = Role::Window;
        self.elements = elements;
        Ok(tree)
    }

    fn act(&mut self, key: &str, act: Act, value: Option<&str>) -> Result<(), Fail> {
        let e = self.elements.get(key).ok_or_else(stale)?;
        if secure_desktop() {
            return Err(secure());
        }
        unsafe {
            if matches!(act, Act::SetValue | Act::Focus)
                && e.CurrentIsPassword().map_err(err)?.as_bool()
            {
                return Err(Fail::new(
                    "secret_field",
                    "That is a password field: Autoheal never types or reads passwords. The user does it.",
                ));
            }
            match act {
                Act::Invoke => {
                    pattern::<IUIAutomationInvokePattern>(e, UIA_InvokePatternId)?.Invoke()
                }
                Act::Toggle => {
                    pattern::<IUIAutomationTogglePattern>(e, UIA_TogglePatternId)?.Toggle()
                }
                Act::Select => {
                    pattern::<IUIAutomationSelectionItemPattern>(e, UIA_SelectionItemPatternId)?
                        .Select()
                }
                Act::Expand => {
                    pattern::<IUIAutomationExpandCollapsePattern>(e, UIA_ExpandCollapsePatternId)?
                        .Expand()
                }
                Act::Collapse => {
                    pattern::<IUIAutomationExpandCollapsePattern>(e, UIA_ExpandCollapsePatternId)?
                        .Collapse()
                }
                Act::Scroll => {
                    pattern::<IUIAutomationScrollItemPattern>(e, UIA_ScrollItemPatternId)?
                        .ScrollIntoView()
                }
                Act::Focus => e.SetFocus(),
                Act::SetValue => {
                    let v = value
                        .ok_or_else(|| Fail::new("bad_request", "set_value needs a value."))?;
                    let range = e
                        .GetCurrentPatternAs::<IUIAutomationRangeValuePattern>(
                            UIA_RangeValuePatternId,
                        )
                        .ok();
                    match (range, v.trim().parse::<f64>()) {
                        // A number for a slider or spin box goes through RangeValue; text through Value.
                        (Some(r), Ok(n)) => writable_range(r)?.SetValue(n),
                        _ => {
                            let p = pattern::<IUIAutomationValuePattern>(e, UIA_ValuePatternId)?;
                            if p.CurrentIsReadOnly().map_err(err)?.as_bool() {
                                return Err(read_only());
                            }
                            p.SetValue(&BSTR::from(v))
                        }
                    }
                }
                Act::Increment | Act::Decrement => {
                    let r = writable_range(pattern::<IUIAutomationRangeValuePattern>(
                        e,
                        UIA_RangeValuePatternId,
                    )?)?;
                    let (now, min, max) = (
                        r.CurrentValue().map_err(err)?,
                        r.CurrentMinimum().map_err(err)?,
                        r.CurrentMaximum().map_err(err)?,
                    );
                    let (small, large) = (
                        r.CurrentSmallChange().unwrap_or(0.0),
                        r.CurrentLargeChange().unwrap_or(0.0),
                    );
                    let step = if small > 0.0 {
                        small
                    } else if large > 0.0 {
                        large
                    } else {
                        1.0
                    };
                    let next = if act == Act::Increment {
                        now + step
                    } else {
                        now - step
                    };
                    r.SetValue(next.max(min).min(max))
                }
            }
            .map_err(err)
        }
    }
}

/// One element of the cached tree and its children, within the caps; None when it has no runtime id (no key).
/// `web`: an element of a browser's page: a text field's value is not even read, a link's target is, and the ARIA role
/// is its hint.
fn node(
    e: &IUIAutomationElement,
    depth: usize,
    count: &mut usize,
    elements: &mut HashMap<String, IUIAutomationElement>,
    web: bool,
) -> Option<Node> {
    *count += 1;
    unsafe {
        let key = runtime_id(e)?;
        let ct = e.CachedControlType().unwrap_or_default();
        let secret = e.CachedIsPassword().is_ok_and(|b| b.as_bool());
        let invoke = e
            .GetCachedPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)
            .ok();
        let toggle = e
            .GetCachedPatternAs::<IUIAutomationTogglePattern>(UIA_TogglePatternId)
            .ok();
        let value = e
            .GetCachedPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
            .ok();
        let range = e
            .GetCachedPatternAs::<IUIAutomationRangeValuePattern>(UIA_RangeValuePatternId)
            .ok();
        let sel = e
            .GetCachedPatternAs::<IUIAutomationSelectionItemPattern>(UIA_SelectionItemPatternId)
            .ok();
        let exp = e
            .GetCachedPatternAs::<IUIAutomationExpandCollapsePattern>(UIA_ExpandCollapsePatternId)
            .ok();
        let scroll = e
            .GetCachedPatternAs::<IUIAutomationScrollItemPattern>(UIA_ScrollItemPatternId)
            .ok();

        let checked = toggle
            .as_ref()
            .and_then(|p| p.CachedToggleState().ok())
            .and_then(|s| match s {
                ToggleState_On => Some(true),
                ToggleState_Off => Some(false),
                _ => None,
            });
        let exp_state = exp
            .as_ref()
            .and_then(|p| p.CachedExpandCollapseState().ok());
        let expanded = exp_state.and_then(|s| match s {
            ExpandCollapseState_Expanded | ExpandCollapseState_PartiallyExpanded => Some(true),
            ExpandCollapseState_Collapsed => Some(false),
            _ => None,
        });
        let value_rw = value
            .as_ref()
            .is_some_and(|p| p.CachedIsReadOnly().is_ok_and(|b| !b.as_bool()));
        let range_rw = range
            .as_ref()
            .is_some_and(|p| p.CachedIsReadOnly().is_ok_and(|b| !b.as_bool()));

        let mut acts = vec![];
        if invoke.is_some() {
            acts.push(Act::Invoke);
        }
        if toggle.is_some() {
            acts.push(Act::Toggle);
        }
        if sel.is_some() {
            acts.push(Act::Select);
        }
        if value_rw || range_rw {
            acts.push(Act::SetValue);
        }
        if exp_state.is_some_and(|s| s != ExpandCollapseState_LeafNode) {
            acts.extend([Act::Expand, Act::Collapse]);
        }
        if e.CachedIsKeyboardFocusable().is_ok_and(|b| b.as_bool()) {
            acts.push(Act::Focus);
        }
        if scroll.is_some() {
            acts.push(Act::Scroll);
        }
        if range_rw {
            acts.extend([Act::Increment, Act::Decrement]);
        }

        let mut n = Node {
            key: key.clone(),
            role: role(ct, toggle.is_some(), sel.is_some(), invoke.is_some()),
            // Its own label: Name, then the element that labels it (LabeledBy, read live: rare), then HelpText.
            name: e
                .CachedName()
                .ok()
                .map(|s| s.to_string())
                .filter(|s| !s.trim().is_empty())
                .or_else(|| {
                    e.CurrentLabeledBy()
                        .ok()
                        .and_then(|l| l.CurrentName().ok())
                        .map(|s| s.to_string())
                        .filter(|s| !s.trim().is_empty())
                })
                .or_else(|| {
                    e.CachedHelpText()
                        .ok()
                        .map(|s| s.to_string())
                        .filter(|s| !s.trim().is_empty())
                })
                .map(|s| s.trim().to_string())
                .unwrap_or_default(),
            hint: {
                let aria = e.CachedAriaRole().map(|b| b.to_string()).unwrap_or_default();
                let id = e.CachedAutomationId().map(|s| s.to_string()).unwrap_or_default();
                // A modal window inside the app's window ("Save changes?", an error box): what `driver::popups` and
                // `allow::auth_prompt` look in, as AXDialog on a Mac.
                if ct == UIA_WindowControlTypeId && modal(e) {
                    "AXDialog".to_string()
                } else if web && !aria.is_empty() { aria } else { id }
            },
            url: (web && ct == UIA_HyperlinkControlTypeId).then(|| value.as_ref().and_then(|v| v.CurrentValue().ok()).map(|s| s.to_string())).flatten(),
            // Read live, and only after IsPassword said it is not a password field; a web page's fields not at all.
            value: if secret || (web && matches!(ct, UIA_EditControlTypeId | UIA_DocumentControlTypeId | UIA_HyperlinkControlTypeId)) {
                None
            } else if let Some(v) = value.as_ref().and_then(|v| v.CurrentValue().ok()).map(|s| s.to_string()).filter(|v| !v.trim().is_empty()) {
                Some(v)
            } else if ct == UIA_ComboBoxControlTypeId {
                // A list box without a value of its own (WinUI's ComboBox): the choice it has selected.
                e.GetCurrentPatternAs::<IUIAutomationSelectionPattern>(UIA_SelectionPatternId)
                    .and_then(|p| p.GetCurrentSelection())
                    .and_then(|a| a.GetElement(0))
                    .and_then(|x| x.CurrentName())
                    .ok()
                    .map(|s| s.to_string())
                    .filter(|s| !s.trim().is_empty())
            } else if value.is_some() {
                None
            } else {
                range
                    .as_ref()
                    .and_then(|r| r.CurrentValue().ok())
                    .map(|f| f.to_string())
            },
            checked,
            expanded,
            selected: sel
                .as_ref()
                .and_then(|p| p.CachedIsSelected().ok())
                .map(|b| b.as_bool()),
            disabled: e.CachedIsEnabled().is_ok_and(|b| !b.as_bool()),
            secret,
            acts,
            children: vec![],
        };
        if depth < MAX_DEPTH
            && let Ok(kids) = e.GetCachedChildren()
        {
            for i in 0..kids.Length().unwrap_or(0) {
                if *count >= MAX_NODES {
                    break;
                }
                if let Some(c) = kids
                    .GetElement(i)
                    .ok()
                    .and_then(|k| node(&k, depth + 1, count, elements, web))
                {
                    n.children.push(c);
                }
            }
        }
        elements.insert(key, e.clone());
        Some(n)
    }
}

/// The outline's role of a UIA control type; generic containers that act like a control get that control's role.
fn role(ct: UIA_CONTROLTYPE_ID, toggle: bool, select: bool, invoke: bool) -> Role {
    match ct {
        // Windows 11 toggle switches are buttons with a Toggle pattern.
        UIA_ButtonControlTypeId | UIA_SplitButtonControlTypeId if toggle => Role::Toggle,
        UIA_ButtonControlTypeId | UIA_SplitButtonControlTypeId => Role::Button,
        UIA_CheckBoxControlTypeId => Role::Toggle,
        UIA_RadioButtonControlTypeId => Role::Radio,
        UIA_EditControlTypeId => Role::TextField,
        UIA_HyperlinkControlTypeId => Role::Link,
        UIA_ListItemControlTypeId | UIA_DataItemControlTypeId => Role::ListItem,
        UIA_ComboBoxControlTypeId => Role::ComboBox,
        UIA_SliderControlTypeId => Role::Slider,
        UIA_TabItemControlTypeId => Role::Tab,
        UIA_TreeItemControlTypeId => Role::TreeItem,
        UIA_MenuItemControlTypeId => Role::MenuItem,
        UIA_TextControlTypeId => Role::Text,
        UIA_WindowControlTypeId => Role::Window,
        _ if toggle => Role::Toggle,
        _ if select => Role::ListItem,
        _ if invoke => Role::Button,
        _ => Role::Container,
    }
}

/// Brings window `h` to the front (restored when minimized): best effort, Windows may refuse the focus.
fn forward(h: isize) {
    unsafe {
        let w = HWND(h as _);
        if IsIconic(w).as_bool() {
            let _ = ShowWindow(w, SW_RESTORE);
        }
        let _ = SetForegroundWindow(w);
    }
}

/// The cached WindowPattern.IsModal of a window.
fn modal(e: &IUIAutomationElement) -> bool {
    unsafe {
        e.GetCachedPropertyValue(UIA_WindowIsModalPropertyId)
            .is_ok_and(|v| v.vt() == VT_BOOL && v.Anonymous.Anonymous.Anonymous.boolVal.0 != 0)
    }
}

/// The cached runtime id joined with '.': stable while the element exists.
fn runtime_id(e: &IUIAutomationElement) -> Option<String> {
    unsafe {
        let v = e.GetCachedPropertyValue(UIA_RuntimeIdPropertyId).ok()?;
        if v.vt() != VARENUM(VT_ARRAY.0 | VT_I4.0) {
            return None;
        }
        let sa = v.Anonymous.Anonymous.Anonymous.parray;
        if sa.is_null() || (*sa).cDims != 1 || (*sa).pvData.is_null() {
            return None;
        }
        let ids = std::slice::from_raw_parts(
            (*sa).pvData as *const i32,
            (*sa).rgsabound[0].cElements as usize,
        );
        Some(ids.iter().map(i32::to_string).collect::<Vec<_>>().join("."))
    }
}

/// The current pattern `T` of `e`; a missing one is `unsupported_action`.
fn pattern<T: Interface>(e: &IUIAutomationElement, id: UIA_PATTERN_ID) -> Result<T, Fail> {
    unsafe { e.GetCurrentPatternAs::<T>(id) }.map_err(err)
}

fn writable_range(
    r: IUIAutomationRangeValuePattern,
) -> Result<IUIAutomationRangeValuePattern, Fail> {
    if unsafe { r.CurrentIsReadOnly() }.map_err(err)?.as_bool() {
        Err(read_only())
    } else {
        Ok(r)
    }
}

/// A UIA error as the driver's codes. A missing pattern is an empty error (S_OK), not a failure of UIA.
fn err(e: windows::core::Error) -> Fail {
    let c = e.code();
    if c == HRESULT(UIA_E_ELEMENTNOTAVAILABLE as i32) {
        stale()
    } else if c == E_ACCESSDENIED {
        elevated()
    } else if c.is_ok() || c == HRESULT(UIA_E_NOTSUPPORTED as i32) {
        Fail::new("unsupported_action", "That element can't do that.")
    } else {
        Fail::new(
            "failed",
            format!("Windows UI Automation failed: {}", e.message()),
        )
    }
}

fn stale() -> Fail {
    Fail::new("stale_ref", "That element is gone: read again.")
}

fn read_only() -> Fail {
    Fail::new("unsupported_action", "That element is read-only.")
}

fn elevated() -> Fail {
    Fail::new(
        "elevated",
        "This window runs as administrator, and Windows doesn't let apps operate a window that runs as administrator. Give the user steps instead.",
    )
}

fn secure() -> Fail {
    Fail::new(
        "secure_desktop",
        "Windows is showing a secure screen (a permission prompt or the Ctrl+Alt+Del screen) that apps can't read or operate. The user has to answer it first.",
    )
}

/// Whether `t` is an ApplicationFrameHost frame showing Settings (SystemSettings.exe's CoreWindow is its child).
fn settings_frame(t: &Top, exe: &str) -> bool {
    if exe != "applicationframehost.exe" || t.class != "ApplicationFrameWindow" {
        return false;
    }
    let Ok(core) = (unsafe {
        FindWindowExW(
            Some(HWND(t.hwnd as _)),
            None,
            w!("Windows.UI.Core.CoreWindow"),
            PCWSTR::null(),
        )
    }) else {
        return false;
    };
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(core, Some(&mut pid)) };
    exe_name(pid).as_deref() == Some("systemsettings.exe")
}

/// The file name of a process's image, lowercase.
fn exe_name(pid: u32) -> Option<String> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let r =
            QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len);
        let _ = CloseHandle(h);
        r.ok()?;
        String::from_utf16_lossy(&buf[..len as usize])
            .rsplit('\\')
            .next()
            .map(str::to_lowercase)
    }
}

/// Whether a process runs elevated; one that can't be queried counts as elevated (refused).
fn elevated_pid(pid: u32) -> bool {
    unsafe {
        let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return true;
        };
        let mut tok = HANDLE::default();
        let mut el = TOKEN_ELEVATION::default();
        let mut len = 0;
        let ok = OpenProcessToken(h, TOKEN_QUERY, &mut tok).is_ok();
        let got = ok
            && GetTokenInformation(
                tok,
                TokenElevation,
                Some(&mut el as *mut _ as *mut _),
                size_of::<TOKEN_ELEVATION>() as u32,
                &mut len,
            )
            .is_ok();
        if ok {
            let _ = CloseHandle(tok);
        }
        let _ = CloseHandle(h);
        !got || el.TokenIsElevated != 0
    }
}

/// Whether the input desktop is not the user's ("Default"): a UAC prompt, Ctrl+Alt+Del, the lock screen.
fn secure_desktop() -> bool {
    unsafe {
        let Ok(d) = OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_READOBJECTS) else {
            return true;
        };
        let mut buf = [0u16; 64];
        let ok = GetUserObjectInformationW(
            HANDLE(d.0),
            UOI_NAME,
            Some(buf.as_mut_ptr() as *mut _),
            (buf.len() * 2) as u32,
            None,
        )
        .is_ok();
        let _ = CloseDesktop(d);
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        !ok || !String::from_utf16_lossy(&buf[..end]).eq_ignore_ascii_case("Default")
    }
}

/// `exe` where browsers install it: Program Files (both), the user's local programs, and Edge's versioned EdgeCore
/// folders (the newest first).
fn browser_exe(exe: &str) -> Option<std::path::PathBuf> {
    let env = |k: &str| std::env::var_os(k).map(std::path::PathBuf::from);
    let mut dirs = vec![];
    for root in [env("ProgramFiles"), env("ProgramFiles(x86)"), env("LOCALAPPDATA")].into_iter().flatten() {
        for sub in ["Google\\Chrome\\Application", "Microsoft\\Edge\\Application", "Mozilla Firefox"] {
            dirs.push(root.join(sub));
        }
        if let Ok(rd) = std::fs::read_dir(root.join("Microsoft\\EdgeCore")) {
            let mut v: Vec<_> = rd.flatten().map(|e| e.path()).collect();
            v.sort();
            dirs.extend(v.into_iter().rev());
        }
    }
    dirs.into_iter().map(|d| d.join(exe)).find(|p| p.is_file())
}

/// The Start menu's app called `name` (exactly, then starting with it, then containing it; the shortest wins), as
/// `Get-StartApps` lists it for this user: its AppsFolder id and the name it shows. The name goes in through the
/// environment, never into the script's text (which has no double quotes, so the command line keeps it whole).
fn start_app(name: &str) -> Result<(String, String), Fail> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    if !crate::allow::valid_app_name(name) {
        return Err(Fail::new("bad_request", "That is not an app's name."));
    }
    let script = "[Console]::OutputEncoding = [Text.Encoding]::UTF8\n$n = $env:AUTOHEAL_APP\n$all = @(Get-StartApps)\n\
$a = $all | ? { $_.Name -eq $n } | select -First 1\n\
if (-not $a) { $a = $all | ? { $_.Name -like ($n + '*') } | sort { $_.Name.Length } | select -First 1 }\n\
if (-not $a) { $a = $all | ? { $_.Name -like ('*' + $n + '*') } | sort { $_.Name.Length } | select -First 1 }\n\
if (-not $a) { exit 3 }\n$a.AppID\n$a.Name\nexit 0";
    let root = std::env::var_os("SystemRoot").ok_or_else(|| Fail::new("failed", "Windows' folder is not known (SystemRoot is not set)."))?;
    let ps = std::path::Path::new(&root).join("System32").join("WindowsPowerShell").join("v1.0").join("powershell.exe");
    let out = std::process::Command::new(ps)
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .env("AUTOHEAL_APP", name.trim())
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| Fail::new("failed", format!("The Start menu's apps could not be listed: {e}")))?;
    if out.status.code() == Some(3) {
        return Err(Fail::new("not_found", format!("No app called {name} is installed.")));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty());
    match (lines.next(), lines.next()) {
        (Some(id), Some(shown)) if out.status.success() => Ok((id.to_string(), shown.to_string())),
        _ => Err(Fail::new("failed", format!("The Start menu's apps could not be listed (exit {:?}).", out.status.code()))),
    }
}

/// Starts `exe` (found by the shell through App Paths) with `params`, on its own STA thread like `open_uri`.
fn open_with(exe: &'static str, params: &str) -> Result<(), ()> {
    let (file, params) = (HSTRING::from(exe), HSTRING::from(params));
    let ok = std::thread::spawn(move || unsafe {
        let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).is_ok();
        let mut info = SHELLEXECUTEINFOW {
            cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
            lpVerb: w!("open"),
            lpFile: PCWSTR(file.as_ptr()),
            lpParameters: PCWSTR(params.as_ptr()),
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };
        let ok = ShellExecuteExW(&mut info).is_ok();
        if com {
            CoUninitialize();
        }
        ok
    })
    .join()
    .unwrap_or(false);
    if ok { Ok(()) } else { Err(()) }
}

/// Opens a URI (ms-settings:) through the shell, on its own STA thread: shell handlers may need STA, and
/// SEE_MASK_NOASYNC because that thread ends right after.
fn open_uri(uri: &str) -> Result<(), Fail> {
    let uri = HSTRING::from(uri);
    let ok = std::thread::spawn(move || unsafe {
        let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).is_ok();
        let mut info = SHELLEXECUTEINFOW {
            cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
            lpVerb: w!("open"),
            lpFile: PCWSTR(uri.as_ptr()),
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };
        let ok = ShellExecuteExW(&mut info).is_ok();
        if com {
            CoUninitialize();
        }
        ok
    })
    .join()
    .unwrap_or(false);
    if ok {
        Ok(())
    } else {
        Err(Fail::new(
            "failed",
            "Windows could not open that Settings page.",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roles() {
        assert_eq!(
            role(UIA_ButtonControlTypeId, false, false, true),
            Role::Button
        );
        assert_eq!(
            role(UIA_ButtonControlTypeId, true, false, true),
            Role::Toggle,
            "a Windows 11 switch"
        );
        assert_eq!(
            role(UIA_CheckBoxControlTypeId, true, false, false),
            Role::Toggle
        );
        assert_eq!(
            role(UIA_DataItemControlTypeId, false, true, false),
            Role::ListItem
        );
        assert_eq!(
            role(UIA_GroupControlTypeId, false, false, false),
            Role::Container
        );
        assert_eq!(
            role(UIA_CustomControlTypeId, false, true, false),
            Role::ListItem
        );
        assert_eq!(
            role(UIA_PaneControlTypeId, false, false, true),
            Role::Button
        );
    }

    /// On Windows: UIA starts, reads some window's tree, and the pointer is known.
    #[test]
    fn worker_starts() {
        let u = Uia::new();
        assert!(u.jobs.is_ok(), "{:?}", u.jobs.as_ref().err());
        assert!(u.call(|w| w.tops().map(|t| t.len())).is_ok_and(|n| n > 0));
        assert!(u.pointer().is_some());
    }
}
