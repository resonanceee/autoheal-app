//! Autoheal agentic phase: what the deterministic rules can't fix goes to an LLM agent whose
//! tools are the engine's typed probes/fixes (journaled), plus optional PowerShell gated by an
//! offline filter and an LLM judge.

pub mod agent;
pub mod appinfo;
pub mod claims;
pub mod convo;
pub mod intermittent;
pub mod judge;
pub mod media;
pub mod past;
pub mod photos;
pub mod provider;
pub mod caps;
pub mod phone_android;
pub mod psfilter;
pub mod recover;
pub mod repair;
pub mod routerlog;
pub mod shfilter;
pub mod sim;
pub mod space;
pub mod ui;
pub mod updates;
pub mod uptodate;
#[cfg(target_os = "linux")]
pub mod linux;
#[cfg(target_os = "macos")]
pub mod macos;
#[cfg(windows)]
pub mod win;

use autoheal_core::Finding;
use autoheal_core::engine::{Fix, FixOutcome, Rules};
use autoheal_core::journal::Journal;
use serde_json::{Value, json};

type Registry = (Vec<(String, String)>, Vec<(String, String)>);

/// `(name, description)` of probes or fixes in an engine source file.
fn pairs(src: &str, marker: &str) -> Vec<(String, String)> {
    src.split(marker)
        .skip(1)
        .filter_map(|s| {
            let mut q = s.split('"');
            let name = q.nth(1)?.to_string();
            let desc = q.nth(1)?.to_string();
            Some((name, desc))
        })
        .collect()
}

/// The engine's probes and fixes, read from their (Windows-only) sources so the simulator offers the model exactly
/// the tools the real machine does.
pub fn engine_registry() -> Registry {
    (pairs(include_str!("../../core/src/win/probes.rs"), "Probe { name: "), pairs(include_str!("../../core/src/win/fixes.rs"), "Fix { name: "))
}

/// The Linux engine's (internet) probes and fixes, the same way.
pub fn linux_registry() -> Registry {
    (pairs(include_str!("../../core/src/linux/probes.rs"), "Probe { name: "), pairs(include_str!("../../core/src/linux/fixes.rs"), "Fix { name: "))
}

/// The macOS engine's (internet) probes and fixes, the same way.
pub fn macos_registry() -> Registry {
    (pairs(include_str!("../../core/src/macos/probes.rs"), "Probe { name: "), pairs(include_str!("../../core/src/macos/fixes.rs"), "Fix { name: "))
}

fn spec(name: &str, desc: String, params: Value) -> Value {
    json!({"type": "function", "function": {"name": name, "description": desc, "parameters": params}})
}

/// run_probes and apply_fix over an engine's registry.
fn engine_tools((probes, fixes): Registry) -> [Value; 2] {
    let list = |v: &[(String, String)]| v.iter().map(|(n, d)| format!("{n}: {d}")).collect::<Vec<_>>().join("; ");
    let names = |v: &[(String, String)]| v.iter().map(|(n, _)| n.clone()).collect::<Vec<_>>();
    [
        spec("run_probes", format!("Read-only checks of the network stack, in layer order. Returns findings (ok/failed with evidence). Probes: {}", list(&probes)), json!({"type": "object", "properties": {"names": {"type": "array", "items": {"type": "string", "enum": names(&probes)}, "description": "Empty = all"}}})),
        spec("apply_fix", format!("Apply one tested, journaled (undoable) repair. One that would undo a setting the user may have chosen (a proxy, DNS servers typed in) asks the user first: the run then ends with that question. Fixes: {}", list(&fixes)), json!({"type": "object", "properties": {"name": {"type": "string", "enum": names(&fixes)}}, "required": ["name"]})),
    ]
}

/// `apply_fix` on every OS: the internet engine `fix` after its probes (`found`). One that may undo a setting the user
/// chose only asks (`Rules::ask_before`); the yes goes to the internet rules. Nothing the model sends reaches this, so
/// the model can never answer the question itself.
pub fn gated<C>(rules: &Rules, fix: &Fix<C>, found: &[Finding], ctx: &mut C, j: &mut Journal) -> FixOutcome {
    match rules.ask_before(fix.name, found) {
        Some(n) => FixOutcome::NeedsUser(n),
        None => (fix.run)(ctx, j),
    }
}

const ASKS_ITSELF: &str = "Called without the user's yes it only checks and asks them itself, in one line saying how long it takes, whether it needs the internet and whether it can be undone (the run ends with that question; never answer it yourself). After their yes Autoheal does it, journals what undoes it and checks that it worked.";

fn reinstall_spec(managers: &[&str], what: &str) -> Value {
    spec(
        "reinstall_package",
        format!("Reinstall one installed app or package whose files are damaged: it won't start, or stops at once ({what}). Only installed packages. {ASKS_ITSELF}"),
        json!({"type": "object", "properties": {
            "manager": {"type": "string", "enum": managers},
            "name": {"type": "string", "description": "The package name exactly as the package manager knows it (firefox; flatpak: its app id, e.g. org.mozilla.firefox)"}},
            "required": ["manager", "name"]}),
    )
}

/// The privileged repairs of a Linux computer (`repair`).
fn linux_repairs() -> Vec<Value> {
    vec![
        reinstall_spec(&["apt", "snap", "flatpak"], "apt, snap or flatpak; a snap app that can't start because the helper that starts snap apps lost its permission is repaired too"),
        spec("repair_package_system", format!("Finish interrupted installs and updates and repair broken package dependencies (dpkg, apt). Only when something is broken. {ASKS_ITSELF}"), json!({"type": "object", "properties": {}})),
        spec(
            "restart_service",
            format!("Restart one stuck or failed system service (a systemd service unit, e.g. cups). Never the login screen, remote access or the system's core. {ASKS_ITSELF}"),
            json!({"type": "object", "properties": {"unit": {"type": "string", "description": "Service name, e.g. cups or cups.service"}}, "required": ["unit"]}),
        ),
    ]
}

const HOSTS_REMOVE: &str ="Disable hosts-file lines that redirect one domain (and its subdomains). Backup kept, undoable.";

/// `close_app`, on every OS (`repair::close_app`).
fn close_app_spec() -> Value {
    spec(
        "close_app",
        "Close open apps of the signed-in user that are stuck or that the user wants closed: asks each to close, force quits it when it is still running after a few seconds, then checks it is gone. Never system parts or Autoheal. Several open apps match a name: it says which, ask the user. Called without the user's yes it only finds the apps and asks them itself in one question (the run ends with that question; never answer it yourself). Pass every app the user named in one call.".into(),
        json!({"type": "object", "properties": {
            "names": {"type": "array", "items": {"type": "string"}, "description": "Every app the user named, exactly as they wrote it, in their language too (it matches localized names: \"Notizen\" is Notes), e.g. [\"Notes\", \"Passwords\"]"},
            "name": {"type": "string", "description": "One app (older form of names)"},
            "stuck": {"type": "boolean", "description": "true only when the user says an app is frozen, stuck or not responding"}
        }}),
    )
}

/// `open_app`, on every OS (`repair::open_app`).
fn open_app_spec() -> Value {
    spec(
        "open_app",
        "Open (start) an installed app the user asks Autoheal to open, as the signed-in user: it finds the app by its name and starts it, or says it can't find it. Harmless, so it asks no question: call it right away for \"open Spotify\", \"apri Teams\", \"öffnen Sie Zoom\", one call per app. Never for a website, a file or a folder, and never an app the user didn't ask to open.".into(),
        json!({"type": "object", "properties": {
            "name": {"type": "string", "description": "The app as the user named it, e.g. Spotify, Microsoft Teams, Calculator"}
        }, "required": ["name"]}),
    )
}

/// `app_media_access`, on every OS (`media`).
fn app_media_spec() -> Value {
    spec(
        "app_media_access",
        "Let one app the user names use the microphone or the camera when the system doesn't (\"they can't hear me on Signal\", \"camera black in Zoom\"): on a Mac it resets the app's permission so it asks again and restarts the app (the user clicks Allow once); on Windows it allows that app and the privacy switches it needs; on Linux a Flatpak app's camera permission. Says when the app is already allowed or a policy decides. Called without the user's yes it only checks and asks them itself in one line (the run ends with that question; never answer it yourself); after their yes it asks them whether it works.".to_string(),
        json!({"type": "object", "properties": {
            "app": {"type": "string", "description": "The app as the user calls it, e.g. Signal"},
            "device": {"type": "string", "enum": ["mic", "camera"]}
        }, "required": ["app", "device"]}),
    )
}

/// `check_updates`, `start_updates` and `check_uptodate`, on every OS (`updates`, `uptodate`).
fn update_specs() -> [Value; 3] {
    [
        spec("check_updates", "Read-only: is this computer behind on updates (the rule updates.outdated: paused, switched off, updates waiting, or none installed in about 45 days), with the last install and check and what waits. Never say the computer is up to date or needs no update without it.".into(), json!({"type": "object", "properties": {}})),
        spec("start_updates", format!("Start installing the updates this computer is missing (Windows Update, apt, or Software Update on a Mac), resuming paused updates. Says when it is already up to date. {ASKS_ITSELF}"), json!({"type": "object", "properties": {}})),
        spec(
            uptodate::TOOL,
            "Read-only: is this computer's operating system still supported (security updates, with the end date), the BIOS/UEFI version and date with the maker's support page for this exact model, the key drivers (Windows: graphics, network, sound; a basic Windows driver), Secure Boot and the TPM, and where each update comes from (the maker's update tool when installed, Windows Update, fwupd, the maker's page). The verdicts (ok, old, unsupported, info) are the rules': repeat them. The BIOS is information only: never tell the user to update the BIOS or firmware unless they name a matching problem (sleep, USB, stability) or a security fix the maker lists; Autoheal never installs drivers or firmware.".into(),
            json!({"type": "object", "properties": {}}),
        ),
    ]
}

/// `wifi_speed`, on every OS: the internet rules with the speed measurement (`autoheal_core::speed`).
fn speed_spec() -> Value {
    spec(
        "wifi_speed",
        "Read-only: measure the internet speed over WiFi now (download Mbps and latency ms; uses up to about 21 MB of data, so only when the user asks how fast, or says the internet or WiFi is slow), together with the internet rules' WiFi checks: signal, band (2.4/5/6 GHz), channel crowding, whether the router also sends a faster 5 GHz WiFi, and the rules' one step for it (the report's tips). Your answer starts with its measured numbers (the speed.result finding). Measure again only when the user changed something (another network, closer to the router) and wants to compare; never for a plain \"ok\", thanks or a question about a result already measured: it downloads the data again.".into(),
        json!({"type": "object", "properties": {}}),
    )
}

/// `watch_connection` and `watch_result`, on every OS (issue #45, `autoheal_core::watch`).
fn watch_specs() -> [Value; 2] {
    [
        spec(
            WATCH,
            "Read-only: watch the internet connection in the background for up to an hour (every 5 s: the Wi-Fi link, the router, the internet line, name lookups, and the router's own status when it shares one) to find what drops when it comes and goes, or when the checks find nothing now but the user says it keeps failing. Not when the user asks for something else (restart the router): do that. Called without the user's yes it only asks them in one line (the run ends with that question; never answer it yourself). The result comes later: a notification and a report in History; watch_result reads it.".into(),
            json!({"type": "object", "properties": {}}),
        ),
        spec(
            "watch_result",
            "Read-only: what the connection watch saw (watch_connection): still running (how long, drops so far), or its result: what dropped (the Wi-Fi, the router hanging or restarting itself, its internet line), a timeline, and what to tell the provider. Use it before any advice about a connection that comes and goes once a watch ran.".into(),
            json!({"type": "object", "properties": {}}),
        ),
    ]
}

pub const WATCH: &str = "watch_connection";

/// `watch_connection` on a machine: with the user's yes (`agreed`) `start` starts the watch; without it, Autoheal's
/// one-line question (`agent::ACTION_OFFER`) whose yes calls it again with `agreed`.
pub fn watch_call(args: &Value, start: impl FnOnce() -> bool) -> Value {
    if args["agreed"] != true {
        let q = autoheal_core::watch::OFFER;
        return json!({"outcome": "needs_user", "summary": q, "needs_user": {"kind": crate::agent::ACTION_OFFER, "prompt": q, "offer": {"tool": WATCH, "args": {}}}});
    }
    if start() {
        json!({"outcome": "skipped", "summary": WATCHING})
    } else {
        json!({"outcome": "skipped", "summary": "I'm already watching the connection. I'll tell you what drops."})
    }
}

pub const WATCHING: &str = "I'm watching the connection now. Leave the computer on: I'll tell you what drops.";

/// `watch_result` on a real machine: the running watch, else the newest watch report of the user running this turn.
pub fn watch_result() -> Value {
    let s = autoheal_core::watch::status();
    if !s.is_null() {
        return s;
    }
    autoheal_core::watch::latest(autoheal_core::run_user().as_deref()).and_then(|r| serde_json::to_value(r).ok()).unwrap_or_else(|| json!({"running": false, "result": null}))
}

/// The request `wifi_speed` runs: the internet diagnosis with the speed answer (`autoheal_core::speed::ASK`).
pub fn speed_request(iface: &Option<String>) -> Value {
    json!({"category": "internet", "iface": iface, "answer": {"speed": "1"}})
}

/// Typed tools of the Linux machine (and its simulator): only those with a Linux equivalent.
pub fn linux_tools() -> Vec<Value> {
    engine_tools(linux_registry())
        .into_iter()
        .chain([
            spec("hosts_remove_entry", HOSTS_REMOVE.into(), json!({"type": "object", "properties": {"domain": {"type": "string"}}, "required": ["domain"]})),
            spec(
                "battery_report",
                "Read-only: the laptop battery as Linux sees it. Is it found, does it report sensible values (an incompatible or faulty battery reports impossible ones, e.g. 0 design capacity), its charge, how worn it is (full-charge vs design capacity, cycle count), its charging state and whether the charger is plugged in.".into(),
                json!({"type": "object", "properties": {}}),
            ),
        ])
        .chain(LINUX_ONE_SHOT.iter().map(|(n, d)| spec(n, d.to_string(), json!({"type": "object", "properties": {}}))))
        .chain(linux_repairs())
        .chain([close_app_spec(), open_app_spec(), app_media_spec(), recover::find_spec(), space::find_spec(), space::trash_spec(), speed_spec()])
        .chain(watch_specs())
        .chain(update_specs())
        .collect()
}

/// Typed tools of a Mac (and its simulator): its engine, the browsers' site permissions and the camera services.
pub fn macos_tools() -> Vec<Value> {
    engine_tools(macos_registry())
        .into_iter()
        .chain([
            spec(
                "browser_media_permissions",
                "Read-only: for the microphone and the camera, which websites each web browser (Chrome, Edge, Brave, Arc, Vivaldi, Opera, Firefox, and Safari when macOS lets Autoheal read it; every profile) blocks, whether a browser blocks them for every website, browser policies that block them, and whether macOS lets the call apps and browsers use them. Use for \"they can't hear/see me\" in a call held in a browser.".into(),
                json!({"type": "object", "properties": {}}),
            ),
            spec(
                "allow_site_media",
                "Remove one browser's block on one website's microphone or camera (and the browser-wide block for that device), setting it back to ask: the browser asks again and the user clicks Allow. With allow: true it instead sets an explicit Allow for that website in every profile of that browser; use that only when the user asks Autoheal to allow it. Not Safari (its settings are only changed in Safari). The browser must be closed to change it: if it is open, the user is asked first (the run ends with that question). Undoable.".into(),
                json!({"type": "object", "properties": {
                    "browser": {"type": "string", "description": "Browser name as browser_media_permissions shows it, e.g. Google Chrome"},
                    "origin": {"type": "string", "description": "Website, e.g. https://meet.google.com or meet.google.com"},
                    "kind": {"type": "string", "enum": ["microphone", "camera", "both"], "description": "both: only with allow"},
                    "allow": {"type": "boolean", "description": "true: set an explicit Allow instead of removing a block"}},
                    "required": ["browser", "origin", "kind"]}),
            ),
        ])
        .chain(MACOS_ONE_SHOT.iter().map(|(n, d)| spec(n, d.to_string(), json!({"type": "object", "properties": {}}))))
        .chain([reinstall_spec(&["brew"], "installed with Homebrew; an app from the App Store is reinstalled there by the user"), close_app_spec(), open_app_spec(), app_media_spec(), recover::find_spec(), space::find_spec(), space::trash_spec(), speed_spec()])
        .chain(watch_specs())
        .chain(update_specs())
        .collect()
}

/// Argument-free typed fixes on a Mac.
pub const MACOS_ONE_SHOT: &[(&str, &str)] =
    &[("restart_camera_service", "Restart the Mac's camera services (launchd starts them again on the next use): for a camera that is found but shows nothing, or a USB camera that isn't recognized. Changes no setting.")];

/// Argument-free typed fixes on Linux; each checks first and does nothing when nothing is wrong.
pub const LINUX_ONE_SHOT: &[(&str, &str)] = &[
    ("bluetooth_on", "Switch Bluetooth on when it is switched off in software (airplane mode or the Bluetooth switch, rfkill). Says when it is already on, or off by a switch or key on the computer the user must use. Undoable."),
    ("resync_clock", "Turn on automatic time (NTP) when it is off, so the clock is set from the internet. Wrong clocks break secure websites and sign-ins. Undoable."),
];

/// Plain-language progress line for a typed tool (shown to the user; never commands).
pub fn tool_step(name: &str) -> &'static str {
    match name {
        "hosts_remove_entry" => "Removing a website block",
        "firewall_disable_rule" => "Turning off a firewall rule that blocks a program",
        "fix_vpn_routes" => "Removing leftovers of a VPN connection",
        "allow_microphone" => "Allowing apps to use the microphone",
        "fix_dns_over_https" => "Repairing secure name lookup",
        "resync_clock" => "Setting the clock to the right time",
        "bluetooth_on" => "Switching Bluetooth on",
        "camera_on" => "Switching the camera on",
        "fix_rotation" => "Turning the screen the right way up",
        "reset_accessibility_toggle" => "Switching off a keyboard or screen helper",
        "rollback_driver" => "Going back to the previous driver",
        "battery_report" => "Reading the battery's health report",
        "antivirus_status" => "Checking the antivirus",
        "reset_battery_driver" => "Restarting the battery's driver",
        "browser_media_permissions" => "Checking which websites your browsers let use the microphone and camera",
        "allow_site_media" => "Removing a browser's block on a website's microphone or camera",
        "restart_camera_service" => "Restarting the camera services",
        "choose_default_printer" | "printer_report" => "Looking at the printers set up on this computer",
        "printer_default_mode" => "Changing how the default printer is chosen",
        "reinstall_package" | "repair_app" => "Repairing the app",
        "repair_package_system" => "Repairing how programs are installed",
        "restart_service" => "Restarting a stuck service",
        "system_file_repair" => "Repairing Windows system files (this can take up to an hour)",
        "close_app" => "Closing the app",
        "open_app" => "Opening the app",
        "app_media_access" => "Letting the app use the microphone or camera",
        "app_info" => "Looking the app up on this computer",
        "app_popups" => "Reading the messages the app shows",
        "find_deleted" => "Looking among deleted files and earlier copies",
        "restore_deleted" => "Copying it to your Desktop",
        "find_large_files" => "Looking for your biggest files",
        "trash_files" => "Moving the files",
        "wifi_speed" => "Measuring the internet speed",
        "watch_connection" => "Starting to watch the connection",
        "watch_result" => "Reading what the connection watch saw",
        "check_updates" => "Checking for updates",
        "start_updates" => "Starting the updates",
        "check_uptodate" => "Checking what is up to date on this computer",
        "ui" => "Changing the setting for you",
        _ => "Working on the problem",
    }
}

/// Typed tools shared by the real machine and the simulator.
pub fn typed_tools() -> Vec<Value> {
    let f = spec;
    engine_tools(engine_registry()).into_iter().chain([
        f("hosts_remove_entry", HOSTS_REMOVE.into(), json!({"type": "object", "properties": {"domain": {"type": "string"}}, "required": ["domain"]})),
        f("firewall_disable_rule", "Disable one Windows Firewall rule by its Name (the rule id, not DisplayName). Undoable.".into(), json!({"type": "object", "properties": {"name": {"type": "string"}}, "required": ["name"]})),
        f(
            "battery_report",
            "Read-only: the laptop battery as Windows sees it. Is it found and its driver working, does it report sensible values (an incompatible or faulty battery reports impossible ones, e.g. 0 design capacity), how worn it is (full-charge vs design capacity, cycle count), is it charging while plugged in, is battery saver always on.".into(),
            json!({"type": "object", "properties": {}}),
        ),
        f(
            "antivirus_status",
            "Read-only: the antivirus programs installed on this computer and whether each protects in real time (Windows Security's list without the entries uninstalled ones leave behind), and Microsoft Defender's last scans, how old its virus list is and any scan running now.".into(),
            json!({"type": "object", "properties": {}}),
        ),
        f(
            "rollback_driver",
            "Go back to the previous version of one device's driver, from the driver store already on this computer (offline; same maker, next older version). Use when the user says a device (sound, camera, touchpad, Bluetooth, screen) misbehaves since a recent update. Network devices are refused. Undoable.".into(),
            json!({"type": "object", "properties": {"device": {"type": "string", "description": "Device instance id, or one of: audio, camera, touchpad, bluetooth, display (the most recently updated device of that kind)"}}, "required": ["device"]}),
        ),
        f(
            "browser_media_permissions",
            "Read-only: for the microphone and the camera, which websites each installed web browser (Chrome, Edge, Brave, Vivaldi, Opera, Firefox; every profile) blocks, whether a browser blocks them for every website, browser policies that block them, which browsers Windows saw using them recently, and which call apps (Zoom, Teams, Webex, Discord, Slack) are open as desktop apps (call_apps). Use for \"they can't hear/see me\" in a call held in a browser.".into(),
            json!({"type": "object", "properties": {}}),
        ),
        f(
            "allow_site_media",
            "Remove one browser's block on one website's microphone or camera (and the browser-wide block for that device), setting it back to ask: the browser asks again and the user clicks Allow. With allow: true it instead sets an explicit Allow for that website in every profile of that browser; use that only when the user asks Autoheal to allow it. The browser must be closed to change it: if it is open, the user is asked first (the run ends with that question). Undoable.".into(),
            json!({"type": "object", "properties": {
                "browser": {"type": "string", "description": "Browser name as browser_media_permissions shows it, e.g. Microsoft Edge"},
                "origin": {"type": "string", "description": "Website, e.g. https://meet.google.com or meet.google.com"},
                "kind": {"type": "string", "enum": ["microphone", "camera", "both"], "description": "both: only with allow"},
                "allow": {"type": "boolean", "description": "true: set an explicit Allow instead of removing a block"}},
                "required": ["browser", "origin", "kind"]}),
        ),
        f(
            "printer_report",
            "Read-only: the printers set up on this computer (printers: the real ones; virtual: \"save as file\" ones such as Microsoft Print to PDF), which one documents go to by default, whether Windows picks the default by itself (legacy_mode 1: it doesn't; 0 or empty: it does), a decoy default the user chose, and the printers in use: switched on, paused, set to offline, documents waiting.".into(),
            json!({"type": "object", "properties": {}}),
        ),
        f(
            "printer_default_mode",
            "Change how the signed-in user's default printer is chosen. It asks the user for a yes itself, naming the printers (the run ends with that question; never answer it yourself), then journals the change (undoable). mode windows_manages: turn on \"Let Windows manage my default printer\": the default becomes the last printer used, and on a laptop the last one used at the place it is in; best for someone with a printer in each of several offices. mode decoy: a default that never prints by mistake: \"Microsoft Print to PDF\" (the XPS Document Writer if that is missing), so a forgotten choice only opens a Save window. With printer, an old real printer nobody uses becomes the decoy instead: offer that only as a second choice and say honestly that forgotten documents then wait silently in its queue and could print if it is ever switched on again. mode fixed: one default printer (printer; omit it to keep the current one), and Windows stops changing it.".into(),
            json!({"type": "object", "properties": {
                "mode": {"type": "string", "enum": ["windows_manages", "decoy", "fixed"]},
                "printer": {"type": "string", "description": "Printer name exactly as printer_report shows it; decoy: only an old real printer the user agreed to use as the decoy"}},
                "required": ["mode"]}),
        ),
        f(
            "repair_app",
            format!("Repair one installed app that won't start or is damaged, with winget (its own repair, or installing it again over itself). {ASKS_ITSELF}"),
            json!({"type": "object", "properties": {"id": {"type": "string", "description": "winget package id, e.g. Mozilla.Firefox"}}, "required": ["id"]}),
        ),
        f("system_file_repair", format!("Check and repair Windows' own system files (DISM, then sfc): for Windows parts that crash or are missing. Long: up to an hour. {ASKS_ITSELF}"), json!({"type": "object", "properties": {}})),
    ])
    .chain(ONE_SHOT.iter().map(|(n, d)| f(n, d.to_string(), json!({"type": "object", "properties": {}}))))
    .chain([close_app_spec(), open_app_spec(), app_media_spec(), recover::find_spec(), space::find_spec(), space::trash_spec(), speed_spec()])
    .chain(watch_specs())
    .chain(update_specs())
    .collect()
}

/// Typed fixes without arguments: each finds what is wrong itself, does nothing when nothing is, journals its undo first.
pub const ONE_SHOT: &[(&str, &str)] = &[
    ("fix_vpn_routes", "When the internet fails through the default route but works straight out of the WiFi/Ethernet adapter: remove default routes left on VPN/virtual adapters and set their interface metric back to automatic. Undoable."),
    ("allow_microphone", "Turn on the Windows microphone privacy switches that are off (all apps, and desktop apps such as Zoom or Teams), as the signed-in user. Undoable."),
    ("fix_dns_over_https", "For DNS-over-HTTPS servers set to encrypted-only whose DoH server does not answer: allow fallback to normal DNS. Undoable."),
    ("resync_clock", "Start the Windows Time service, resync the clock with internet time, and set it from the internet if it is still off by more than 2 minutes. Wrong clocks break secure websites and sign-ins."),
    ("camera_on", "Switch the camera on: turn on the Windows camera privacy switches that are off (as the signed-in user) and switch a camera that is off in Device Manager back on. Says when nothing was off. Undoable."),
    ("fix_rotation", "Turn the built-in screen back to its normal orientation when its picture is sideways or upside down (only while it is the one display in use). Undoable."),
    ("reset_accessibility_toggle", "Switch off Sticky Keys, Filter Keys, Toggle Keys, Mouse Keys, high contrast, Narrator or Magnifier when on. Ones that went on recently are switched off directly; for older ones the user must confirm first (then the run ends with that question). Undoable. Only for those helpers: never for other display or accessibility settings (transparency, animations, colors, text size)."),
    ("reset_battery_driver", "Restart the battery's driver (remove the Microsoft ACPI-Compliant Control Method Battery device and let Windows find it again): the one software repair for a battery that isn't detected, shows a stuck percentage or doesn't charge while plugged in. Only while the charger is plugged in. Undoable."),
    ("bluetooth_on", "Switch the computer's Bluetooth on (the Bluetooth switch in Settings and quick settings) when it is off, also while airplane mode stays on. Says when Bluetooth is already on or has no switch (then check its adapter and service with run_rules bluetooth). Undoable."),
    ("choose_default_printer", "For \"I want to print to the other printer\": ask the user which installed printer documents should go to (the run ends with that question, listing the printers); their answer makes it their default printer and stops Windows from changing it by itself. Says when only one printer is set up. Undoable."),
];

/// Tests: one scratch data folder (`AUTOHEAL_DATA`) for the whole test process, set once (questions asked go there).
#[cfg(test)]
pub(crate) fn test_data() -> std::path::PathBuf {
    static DIR: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        let d = std::env::temp_dir().join(format!("autoheal-agent-test-{}", std::process::id()));
        // SAFETY: set once, before any test of this crate reads AUTOHEAL_DATA (they all go through here).
        unsafe { std::env::set_var("AUTOHEAL_DATA", &d) };
        d
    })
    .clone()
}

#[cfg(test)]
mod tests {
    use super::*;
    use autoheal_core::Layer;
    use autoheal_core::engine::ASK;

    /// The model can never answer the question itself: `apply_fix` of a fix that may undo the user's own setting never
    /// runs it, whatever the call carries (the tool only takes the fix name), and ends with the internet rules'
    /// question. Wi-Fi switched off and the router's DNS servers don't ask: fixing them is the request.
    #[test]
    fn apply_fix_asks_before_undoing_a_setting_the_user_chose() {
        test_data();
        fn never(_: &mut (), _: &mut Journal) -> FixOutcome {
            panic!("ran without the user's yes")
        }
        fn ran(_: &mut (), _: &mut Journal) -> FixOutcome {
            FixOutcome::Applied("done".into())
        }
        let bad = |id: &str, ev: Value| vec![Finding::bad(id, Layer::Dns, "x", ev)];
        let mut j = Journal::new("t", None);
        for text in [include_str!("../../../rules/internet.toml"), include_str!("../../../rules/linux/internet.toml"), include_str!("../../../rules/macos/internet.toml")] {
            let rules = Rules::parse(text).unwrap();
            let manual = bad("dns.unreachable", json!({"manual": true}));
            for (fix, found) in [("disable_proxy", bad("proxy.dead", json!({}))), ("disable_proxy", vec![]), ("reset_dns", manual.clone()), ("use_public_dns", manual), ("use_public_dns", vec![])] {
                match gated(&rules, &Fix { name: fix, description: "", run: never }, &found, &mut (), &mut j) {
                    FixOutcome::NeedsUser(n) => assert!(n.kind == ASK && n.prompt.ends_with('?'), "{fix}: {n:?}"),
                    o => panic!("{fix}: {o:?}"),
                }
            }
            for (fix, found) in [("reset_dns", bad("dns.unreachable", json!({"manual": false}))), ("radio_on", bad("wlan.radio_off", json!({})))] {
                assert_eq!(gated(&rules, &Fix { name: fix, description: "", run: ran }, &found, &mut (), &mut j), FixOutcome::Applied("done".into()), "{fix}");
            }
        }
    }

    #[test]
    fn registry_matches_engine_sources() {
        let (p, f) = super::engine_registry();
        assert!(p.iter().any(|(n, d)| n == "firewall" && d.contains("firewall")), "{p:?}");
        assert!(f.iter().any(|(n, _)| n == "clean_hosts"));
        assert!(p.len() >= 10 && f.len() >= 15);
    }

    #[test]
    fn one_shot_tools_are_offered_with_plain_progress() {
        let tools = super::typed_tools();
        for (n, _) in super::ONE_SHOT {
            assert!(tools.iter().any(|t| t["function"]["name"] == *n), "{n} not offered");
            assert_ne!(super::tool_step(n), "Working on the problem", "{n} has no progress line");
        }
        let rb = tools.iter().find(|t| t["function"]["name"] == "rollback_driver").expect("rollback_driver offered");
        assert_eq!(rb["function"]["parameters"]["required"], serde_json::json!(["device"]));
        assert_ne!(super::tool_step("rollback_driver"), "Working on the problem");
        let br = tools.iter().find(|t| t["function"]["name"] == "battery_report").expect("battery_report offered");
        assert!(br["function"]["description"].as_str().unwrap().starts_with("Read-only"));
        assert_ne!(super::tool_step("battery_report"), "Working on the problem");
    }

    #[test]
    fn macos_tools_are_the_mac_engine_and_its_equivalents() {
        let (p, f) = super::macos_registry();
        assert!(!p.is_empty() && f.iter().any(|(n, _)| n == "clean_hosts"), "{p:?} {f:?}");
        let tools = super::macos_tools();
        let names: Vec<&str> = tools.iter().filter_map(|t| t["function"]["name"].as_str()).collect();
        assert_eq!(names, ["run_probes", "apply_fix", "browser_media_permissions", "allow_site_media", "restart_camera_service", "reinstall_package", "close_app", "open_app", "app_media_access", "find_deleted", "find_large_files", "trash_files", "wifi_speed", "watch_connection", "watch_result", "check_updates", "start_updates", "check_uptodate"]);
        for n in &names[2..] {
            assert_ne!(super::tool_step(n), "Working on the problem", "{n} has no progress line");
        }
    }

    /// `wifi_speed` asks the internet rules for the measurement the same way the GUI does.
    #[test]
    fn wifi_speed_runs_the_internet_rules_with_the_speed_answer() {
        let r = super::speed_request(&None);
        assert_eq!(r["category"], "internet");
        assert!(r["answer"].get(autoheal_core::speed::ASK).is_some(), "{r}");
        for tools in [super::typed_tools(), super::macos_tools(), super::linux_tools()] {
            let t = tools.iter().find(|t| t["function"]["name"] == "wifi_speed").expect("offered on every OS");
            assert!(t["function"]["description"].as_str().unwrap().starts_with("Read-only"));
        }
    }

    #[test]
    fn linux_tools_are_the_linux_engine_and_its_equivalents() {
        let (p, f) = super::linux_registry();
        assert!(p.iter().any(|(n, _)| n == "dns") && f.iter().any(|(n, _)| n == "clean_hosts"), "{p:?} {f:?}");
        let tools = super::linux_tools();
        let names: Vec<&str> = tools.iter().filter_map(|t| t["function"]["name"].as_str()).collect();
        assert_eq!(names, ["run_probes", "apply_fix", "hosts_remove_entry", "battery_report", "bluetooth_on", "resync_clock", "reinstall_package", "repair_package_system", "restart_service", "close_app", "open_app", "app_media_access", "find_deleted", "find_large_files", "trash_files", "wifi_speed", "watch_connection", "watch_result", "check_updates", "start_updates", "check_uptodate"]);
        let fixes = &tools[1]["function"]["parameters"]["properties"]["name"]["enum"];
        assert!(fixes.as_array().unwrap().iter().any(|n| n == "use_public_dns") && !fixes.as_array().unwrap().iter().any(|n| n == "enable_location"), "Linux fixes only");
        for n in &names[2..] {
            assert_ne!(super::tool_step(n), "Working on the problem", "{n} has no progress line");
        }
    }
}
