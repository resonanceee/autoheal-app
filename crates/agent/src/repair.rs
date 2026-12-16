//! Typed privileged repairs ("ask, then do it"): reinstall a damaged app or package, repair the package system,
//! restart a stuck service (Linux); repair an app with winget, repair Windows system files; reinstall a Homebrew
//! formula as the user (macOS). Each one is allow-listed with a fixed argument shape and runs only after the user's
//! yes: called without `agreed` (which only the service sets, from the answer to its own question) it checks and
//! asks; with it, it journals what undoes it, runs fixed argv lists (no shell) and checks the result.
//!
//! This file is the part every OS shares and tests run anywhere: name validation, parsers of the tools' output, the
//! argv lists, and the one-line question. Running them is the machine's (linux.rs, win.rs, macos.rs, sim.rs), through
//! `Exec`.

use serde_json::{Value, json};
use std::sync::LazyLock;

/// Runs one argv, as root/SYSTEM unless the plan says otherwise: Ok(stdout) on success, Err(message) otherwise.
pub type Exec<'a> = dyn FnMut(&[String]) -> Result<String, String> + 'a;

/// The ways an app can be installed on Linux, and Homebrew on a Mac.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Manager {
    Apt,
    Snap,
    Flatpak,
    Brew,
}

impl Manager {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "apt" => Some(Manager::Apt),
            "snap" => Some(Manager::Snap),
            "flatpak" => Some(Manager::Flatpak),
            "brew" => Some(Manager::Brew),
            _ => None,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Manager::Apt => "apt",
            Manager::Snap => "snap",
            Manager::Flatpak => "flatpak",
            Manager::Brew => "brew",
        }
    }
}

fn re(p: &str) -> regex::Regex {
    regex::Regex::new(p).expect("repair patterns are valid")
}

/// Debian Policy 5.6.1 (lowercase, digits, + - ., 2+ chars, alphanumeric first), optionally `:arch`.
static APT_NAME: LazyLock<regex::Regex> = LazyLock::new(|| re(r"^[a-z0-9][a-z0-9+.-]{1,99}(:[a-z0-9-]{1,20})?$"));
/// Snap names: lowercase letters, digits and single hyphens, 2..40, no hyphen at either end (at least one letter: checked apart).
static SNAP_NAME: LazyLock<regex::Regex> = LazyLock::new(|| re(r"^[a-z0-9]([a-z0-9]|-[a-z0-9]){1,39}$"));
/// Flatpak app ids: D-Bus names, 3+ elements (Flathub), no element starting with a digit, `-` only in the last.
static FLATPAK_ID: LazyLock<regex::Regex> = LazyLock::new(|| re(r"^[A-Za-z_][A-Za-z0-9_]*(\.[A-Za-z_][A-Za-z0-9_]*)+\.[A-Za-z_][A-Za-z0-9_-]*$"));
/// Homebrew formulae and casks: lowercase, digits, + _ . -, an optional @version (tapped user/repo/name refused).
static BREW_NAME: LazyLock<regex::Regex> = LazyLock::new(|| re(r"^[a-z0-9][a-z0-9+_.-]{0,99}(@[a-z0-9._-]{1,20})?$"));
/// systemd service units: letters, digits, : - _ . \ and one @ for a template instance; `.service` only.
static UNIT: LazyLock<regex::Regex> = LazyLock::new(|| re(r"^[A-Za-z0-9:_.\\-]{1,200}(@[A-Za-z0-9:_.\\-]{0,40})?\.service$"));
/// winget PackageIdentifier (manifest schema): 2..8 dot-separated parts of 1..32 characters, no spaces or path characters.
static WINGET_ID: LazyLock<regex::Regex> = LazyLock::new(|| re(r#"^[^.\s\\/:*?"<>|\x00-\x1f]{1,32}(\.[^.\s\\/:*?"<>|\x00-\x1f]{1,32}){1,7}$"#));
/// A package version as apt, snap and flatpak print them (the shell never sees it: argv only).
static VERSION: LazyLock<regex::Regex> = LazyLock::new(|| re(r"^[A-Za-z0-9.+~:_-]{1,100}$"));

/// A name `m` accepts: only these ever reach an argv, and never one starting with `-` (an option).
pub fn valid_name(m: Manager, name: &str) -> bool {
    match m {
        Manager::Apt => APT_NAME.is_match(name),
        Manager::Snap => SNAP_NAME.is_match(name) && name.chars().any(|c| c.is_ascii_lowercase()),
        Manager::Flatpak => FLATPAK_ID.is_match(name) && name.len() <= 255,
        Manager::Brew => BREW_NAME.is_match(name),
    }
}

/// Units Autoheal never restarts: the session, the login screen, remote access, the system's core, itself.
const UNIT_DENY: &[&str] = &["dbus", "dbus-broker", "systemd-logind", "systemd-journald", "systemd-udevd", "init", "gdm", "gdm3", "lightdm", "sddm", "display-manager", "ssh", "sshd", "autoheal", "polkit", "user", "getty", "serial-getty", "emergency", "rescue", "systemd-networkd"];

/// A service unit name Autoheal may restart (".service" added to a bare name), or why not.
pub fn valid_unit(unit: &str) -> Result<String, &'static str> {
    let u = unit.trim();
    let u = if u.contains('.') { u.to_string() } else { format!("{u}.service") };
    if u.starts_with('-') || !UNIT.is_match(&u) {
        return Err("unit must be a plain service name, such as cups or cups.service");
    }
    let base = u.trim_end_matches(".service").split('@').next().unwrap_or("");
    if UNIT_DENY.contains(&base) || base.starts_with("systemd-") {
        return Err("Autoheal never restarts that service: it runs the session, the login screen, remote access or the system itself");
    }
    Ok(u)
}

pub fn valid_winget_id(id: &str) -> bool {
    id.len() <= 128 && !id.starts_with('-') && WINGET_ID.is_match(id)
}

/// How long a repair takes, as the question says it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Time {
    Seconds,
    Minute,
    Minutes,
    Hour,
}

impl Time {
    pub fn words(self) -> &'static str {
        match self {
            Time::Seconds => "A few seconds",
            Time::Minute => "About a minute",
            Time::Minutes => "A few minutes",
            Time::Hour => "Up to an hour",
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Time::Seconds => "seconds",
            Time::Minute => "minute",
            Time::Minutes => "minutes",
            Time::Hour => "hour",
        }
    }
}

/// What undoes a repair.
#[derive(Clone, Debug, PartialEq)]
pub enum Undo {
    /// The same version goes back on: nothing to undo.
    NotNeeded,
    /// These argv lists, in order, put the previous version back.
    Cmds(Vec<Vec<String>>),
    /// Nothing can put it back (said in the question).
    No,
}

/// A repair checked and ready: what the question says, what a yes runs, what undoes it and what shows it worked.
#[derive(Clone, Debug)]
pub struct Plan {
    pub tool: &'static str,
    /// The validated arguments, kept with the question: a yes runs exactly these.
    pub args: Value,
    /// What the user calls it ("Firefox", "the printer service").
    pub app: String,
    /// "Reinstall it?", "Restart it?", "Repair it?"
    pub verb: &'static str,
    pub steps: Vec<Vec<String>>,
    pub undo: Undo,
    /// Run as the signed-in user after the repair: exit 0 means the app starts.
    pub verify_as_user: Option<Vec<String>>,
    /// Run as root: exit 0 means the repair holds.
    pub verify: Option<Vec<String>>,
    pub time: Time,
    pub internet: bool,
    /// The version (or revision, commit) before: journaled, and in the details.
    pub before: String,
    /// Why, for the report (never the chat).
    pub why: String,
}

/// The user's yes/no question: one short line. "Firefox is damaged. Reinstall it? About a minute, needs the internet."
pub fn question(p: &Plan) -> String {
    format!("{} {} {}", damaged(p), p.verb, tail(p))
}

/// The question's last sentence: how long, the internet, the undo. Whole sentences, so each language translates them
/// (the time is a known text too).
fn tail(p: &Plan) -> String {
    let t = p.time.words();
    match (p.internet, p.undo == Undo::No) {
        (true, false) => format!("{t}, needs the internet."),
        (true, true) => format!("{t}, needs the internet, can't be undone."),
        (false, false) => format!("{t}, no internet needed."),
        (false, true) => format!("{t}, can't be undone."),
    }
}

/// The next repair's question when `after` (the app the user wants back) still fails: "Firefox still doesn't open.
/// Repair Snapd too? About a minute, needs the internet."
pub fn chain_question(p: &Plan, after: &str) -> String {
    let too = match p.tool {
        "repair_package_system" => "Repair the program installer too?".to_string(),
        "system_file_repair" => "Repair the Windows system files too?".to_string(),
        "restart_service" => format!("Restart {} too?", p.app),
        _ => format!("Repair {} too?", p.app),
    };
    [format!("{} still doesn't open.", after), too, tail(p)].join(" ")
}

/// What a chain may name as the app that still fails: a short plain name (it is shown in the question).
pub fn after_name(args: &Value) -> Option<&str> {
    args["after"].as_str().map(str::trim).filter(|a| !a.is_empty() && a.len() <= 40 && a.chars().all(|c| c.is_alphanumeric() || " .-+".contains(c)))
}

/// The repairs worth offering next, in order, when `tool` with `args` ran and the app still fails: a snap app, then
/// snapd (which starts every snap), then the package system; an apt package, then the package system; a winget app,
/// then the Windows system files. Each is planned (checked) before it is offered; one with nothing to do is skipped.
pub fn next_repairs(tool: &str, args: &Value) -> Vec<(&'static str, Value)> {
    let (m, name) = (args["manager"].as_str().unwrap_or(""), args["name"].as_str().unwrap_or(""));
    match tool {
        "reinstall_package" if m == "snap" => vec![("reinstall_package", json!({"manager": "apt", "name": "snapd", "for": name})), ("repair_package_system", json!({}))],
        "reinstall_package" if m == "apt" => vec![("repair_package_system", json!({}))],
        "repair_app" => vec![("system_file_repair", json!({}))],
        _ => vec![],
    }
}

/// The first sentence of the question.
fn damaged(p: &Plan) -> String {
    match p.tool {
        "restart_service" => format!("{} is stuck.", p.app),
        "repair_package_system" => "Installing or updating programs is stuck.".into(),
        "system_file_repair" => "Some Windows system files may be damaged.".into(),
        // Why updates are behind (`updates::plan`).
        "start_updates" => p.app.clone(),
        _ => format!("{} is damaged.", p.app),
    }
}

/// What the report says about the offer (never the chat).
pub fn details(p: &Plan) -> String {
    let undo = match &p.undo {
        Undo::NotNeeded => "The same version goes back on, so nothing else changes.",
        Undo::Cmds(_) => "Autoheal saved how to go back to the version that was installed, so it can be undone.",
        Undo::No => "It can't be undone.",
    };
    let before = if p.before.is_empty() { String::new() } else { format!(" Installed now: {}.", p.before) };
    format!("{}{before} {undo}", p.why).trim().to_string()
}

/// The offer as `needs_user` (`agent::ACTION_OFFER`): the question, and what the yes runs.
/// `after`: the app that still fails after an earlier repair (`chain_question`). The offer keeps the app's name for
/// the check after the yes.
pub fn offer(p: &Plan, after: Option<&str>) -> Value {
    let q = after.map_or_else(|| question(p), |a| chain_question(p, a));
    json!({"outcome": "needs_user", "summary": q, "details": details(p), "needs_user": {"kind": crate::agent::ACTION_OFFER, "prompt": q, "offer": {"tool": p.tool, "args": p.args, "app": p.app}}})
}

fn argv(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

/// apt-get as the service runs it: no questions, the user's changed settings files kept, waiting for another
/// install to finish (DEBIAN_FRONTEND=noninteractive is set by the runner).
pub(crate) fn apt_get(rest: &[&str]) -> Vec<String> {
    let mut v = argv(&["apt-get", "-q", "-y", "-o", "DPkg::Lock::Timeout=120", "-o", "Dpkg::Options::=--force-confdef", "-o", "Dpkg::Options::=--force-confold"]);
    v.extend(rest.iter().map(|s| s.to_string()));
    v
}

/// `dpkg-query -W -f='${db:Status-Abbrev}|${Version}'`: the version when the package is wanted installed (`i` or `h`
/// first: also a half-installed or broken one, which is what a reinstall repairs).
pub fn dpkg_installed(out: &str) -> Option<String> {
    let line = out.lines().find(|l| l.contains('|'))?;
    let (status, version) = line.split_once('|')?;
    (status.starts_with(['i', 'h']) && !status.starts_with("in") && VERSION.is_match(version.trim())).then(|| version.trim().to_string())
}

/// `apt-cache policy`: `version` can still be downloaded (a source other than the local status file lists it).
pub fn apt_downloadable(policy: &str, version: &str) -> bool {
    let mut in_version = false;
    for l in policy.lines() {
        let t = l.trim_start_matches([' ', '*']).trim();
        let indent = l.len() - l.trim_start().len();
        if indent <= 8 && !t.is_empty() && !t.starts_with(|c: char| c.is_ascii_digit() && t.contains(" http")) && t.split_whitespace().count() == 2 && t.split_whitespace().nth(1).is_some_and(|p| p.parse::<i32>().is_ok()) {
            in_version = t.split_whitespace().next() == Some(version);
            continue;
        }
        if in_version && t.split_whitespace().next().is_some_and(|p| p.parse::<i32>().is_ok()) && !t.contains("/var/lib/dpkg/status") {
            return true;
        }
    }
    false
}

/// `snap list NAME`: (revision, tracking channel) of the installed snap.
pub fn snap_installed(out: &str, name: &str) -> Option<(String, String)> {
    let row: Vec<&str> = out.lines().find(|l| l.split_whitespace().next() == Some(name))?.split_whitespace().collect();
    // Name Version Rev Tracking Publisher Notes
    let rev = row.get(2).filter(|r| r.chars().all(|c| c.is_ascii_digit() || c == 'x'))?.to_string();
    let tracking = row.get(3).map(|t| t.to_string()).filter(|t| t != "-" && VERSION.is_match(t.replace('/', "_").as_str())).unwrap_or_else(|| "latest/stable".into());
    Some((rev, tracking))
}

/// `snap saved`: the newest snapshot set id that holds `name` (removal makes one automatically).
pub fn snap_snapshot(out: &str, name: &str) -> Option<String> {
    out.lines().filter(|l| l.split_whitespace().nth(1) == Some(name)).filter_map(|l| l.split_whitespace().next().filter(|s| s.chars().all(|c| c.is_ascii_digit())).map(String::from)).max_by_key(|s| s.parse::<u64>().unwrap_or(0))
}

/// snap-confine, the helper that starts every snap, from `stat -c '%a %U'` and `getcap`: root-owned with setuid
/// (4755) or with its file capabilities. False: it lost them, and every snap app stops at launch.
pub fn snap_confine_ok(stat: &str, getcap: &str) -> bool {
    let mut s = stat.split_whitespace();
    let (mode, owner) = (s.next().unwrap_or(""), s.next().unwrap_or(""));
    owner == "root" && (mode.len() == 4 && mode.starts_with('4') || getcap.contains("cap_sys_admin"))
}

pub const SNAP_CONFINE: &str = "/usr/lib/snapd/snap-confine";

/// The check that a snap app starts, run as the signed-in user in their session (display, session bus, runtime dir):
/// `--version` goes through snap-confine and the app's own start, opens no window and exits.
fn launch(snap: &str) -> Vec<String> {
    argv(&[&format!("/snap/bin/{snap}"), "--version"])
}

/// A failed start check (`Err` text of the as-user run) that surely means the app can't start: the start helper or the
/// program itself refused. Anything else (a timeout, no session, no display, a bus error) proves nothing.
pub fn surely_broken(err: &str) -> bool {
    static BROKEN: LazyLock<regex::Regex> = LazyLock::new(|| re(r"(?i)snap-confine|cannot change profile|permission denied|no such file|not found|exit 126|exit 127|exit 139|segmentation fault|core dumped"));
    static UNSURE: LazyLock<regex::Regex> = LazyLock::new(|| re(r"(?i)exit 124|exit 137|timed? ?out|nobody is signed in|display|wayland|dbus|bus address|xdg_runtime"));
    BROKEN.is_match(err) && !UNSURE.is_match(err)
}

/// What the user calls an app installed under `name` (the name with a capital, "Firefox").
pub fn app_name(name: &str) -> String {
    let base = name.rsplit('.').next().unwrap_or(name).split(':').next().unwrap_or(name);
    let mut c = base.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

/// `reinstall_package` on Linux, checked: only an installed package, by its manager. A snap that can't start
/// because snap-confine lost its permission is repaired by reinstalling snapd, which carries it.
/// `for_snap`: with apt snapd, the snap app that doesn't start (its start is the check).
pub fn plan_linux_reinstall(m: Manager, name: &str, for_snap: Option<&str>, exec: &mut Exec) -> Result<Plan, String> {
    if m == Manager::Brew || !valid_name(m, name) {
        return Err(format!("\"{name}\" is not a valid {} package name.", m.name()));
    }
    let app = app_name(name);
    let args = json!({"manager": m.name(), "name": name});
    match m {
        Manager::Apt => {
            let out = exec(&argv(&["dpkg-query", "-W", "-f=${db:Status-Abbrev}|${Version}\n", name])).unwrap_or_default();
            let version = dpkg_installed(&out).ok_or(format!("{name} is not installed, so there is nothing to reinstall."))?;
            let policy = exec(&argv(&["apt-cache", "policy", name])).unwrap_or_default();
            let same = apt_downloadable(&policy, &version);
            let target = if same { format!("{name}={version}") } else { name.to_string() };
            // snapd repaired for a snap app that won't start: the check is that app starting.
            let snap_app = for_snap.filter(|_| name == "snapd");
            Ok(Plan {
                tool: "reinstall_package",
                args: snap_app.map_or(args.clone(), |f| json!({"manager": "apt", "name": name, "for": f})),
                app,
                verb: "Reinstall it?",
                steps: vec![apt_get(&["install", "--reinstall", &target])],
                undo: if same { Undo::NotNeeded } else { Undo::No },
                verify_as_user: snap_app.map(launch),
                verify: Some(argv(&["dpkg", "--verify", name])),
                time: Time::Minute,
                internet: true,
                before: version,
                why: if same { format!("Reinstalling {name} puts its damaged files back as they were.") } else { format!("The installed version of {name} can't be downloaded any more, so the newest one goes on instead.") },
            })
        }
        Manager::Snap => {
            let out = exec(&argv(&["snap", "list", name])).map_err(|_| format!("{name} is not installed as a snap, so there is nothing to reinstall."))?;
            let (rev, tracking) = snap_installed(&out, name).ok_or(format!("{name} is not installed as a snap, so there is nothing to reinstall."))?;
            let stat = exec(&argv(&["stat", "-c", "%a %U", SNAP_CONFINE])).unwrap_or_default();
            let caps = exec(&argv(&["getcap", SNAP_CONFINE])).unwrap_or_default();
            let launch = Some(launch(name));
            if !stat.is_empty() && !snap_confine_ok(&stat, &caps) {
                let snapd = exec(&argv(&["dpkg-query", "-W", "-f=${db:Status-Abbrev}|${Version}\n", "snapd"])).ok().and_then(|o| dpkg_installed(&o)).unwrap_or_default();
                return Ok(Plan {
                    tool: "reinstall_package",
                    args,
                    app: app.clone(),
                    verb: "Reinstall it?",
                    steps: vec![apt_get(&["install", "--reinstall", "snapd"])],
                    undo: Undo::NotNeeded,
                    verify_as_user: launch,
                    verify: None,
                    time: Time::Minute,
                    internet: true,
                    before: format!("snapd {snapd}"),
                    why: format!("{app} can't start because the helper that starts snap apps (snap-confine, part of snapd) lost its security permission. Reinstalling snapd gives it back; {app} itself and its data stay as they are."),
                });
            }
            Ok(Plan {
                tool: "reinstall_package",
                args: json!({"manager": "snap", "name": name, "channel": tracking}),
                app: app.clone(),
                verb: "Reinstall it?",
                // The store must answer before anything is removed. Removing saves the app's data in a snapshot; it is
                // restored after the new install.
                steps: vec![argv(&["snap", "info", name]), argv(&["snap", "remove", name]), argv(&["snap", "install", name, &format!("--channel={tracking}")]), argv(&["@snap-restore", name])],
                undo: Undo::No,
                verify_as_user: launch,
                verify: None,
                time: Time::Minutes,
                internet: true,
                before: format!("revision {rev}, {tracking}"),
                why: format!("Reinstalling {app} replaces its damaged files with fresh ones from the Snap Store. Its data (bookmarks, passwords, settings) is saved first and put back."),
            })
        }
        Manager::Flatpak => {
            let commit = exec(&argv(&["flatpak", "info", "--system", "-c", name])).map_err(|_| format!("{name} is not installed as a flatpak, so there is nothing to reinstall."))?.trim().to_string();
            let origin = exec(&argv(&["flatpak", "info", "--system", "-o", name])).unwrap_or_default().trim().to_string();
            if !VERSION.is_match(&commit) || !FLATPAK_REMOTE.is_match(&origin) {
                return Err(format!("{name} is not installed as a flatpak, so there is nothing to reinstall."));
            }
            Ok(Plan {
                tool: "reinstall_package",
                args,
                app,
                verb: "Reinstall it?",
                steps: vec![argv(&["flatpak", "install", "--system", "-y", "--noninteractive", "--reinstall", &origin, name])],
                undo: Undo::Cmds(vec![argv(&["flatpak", "update", "--system", "-y", "--noninteractive", &format!("--commit={commit}"), name])]),
                verify_as_user: None,
                verify: Some(argv(&["flatpak", "info", "--system", name])),
                time: Time::Minutes,
                internet: true,
                before: commit,
                why: format!("Reinstalling {name} replaces its damaged files; its data in the home folder stays."),
            })
        }
        Manager::Brew => unreachable!(),
    }
}

static FLATPAK_REMOTE: LazyLock<regex::Regex> = LazyLock::new(|| re(r"^[A-Za-z0-9][A-Za-z0-9_.-]{0,63}$"));

/// `repair_package_system`: finish interrupted installs, then repair broken dependencies. Only when `dpkg --audit`
/// or `apt-get check` finds something.
pub fn plan_package_system(exec: &mut Exec) -> Result<Plan, String> {
    let audit = exec(&argv(&["dpkg", "--audit"])).unwrap_or_default();
    let check = exec(&argv(&["apt-get", "-q", "check"]));
    if audit.trim().is_empty() && check.is_ok() {
        return Err("Nothing is broken in how programs are installed.".into());
    }
    Ok(Plan {
        tool: "repair_package_system",
        args: json!({}),
        app: "Installing programs".into(),
        verb: "Repair it?",
        steps: vec![argv(&["dpkg", "--configure", "-a"]), apt_get(&["-f", "install"])],
        undo: Undo::No,
        verify_as_user: None,
        verify: Some(argv(&["apt-get", "-q", "check"])),
        time: Time::Minutes,
        internet: true,
        before: String::new(),
        why: "An install or update was interrupted, or some programs miss parts they need. This finishes the interrupted install and adds what is missing.".into(),
    })
}

/// `systemctl show` Key=Value lines.
pub fn props(out: &str) -> std::collections::HashMap<&str, &str> {
    out.lines().filter_map(|l| l.split_once('=')).collect()
}

/// `restart_service`: only a loaded service unit that isn't on the deny list.
pub fn plan_restart(unit: &str, exec: &mut Exec) -> Result<Plan, String> {
    let u = valid_unit(unit).map_err(String::from)?;
    let out = exec(&argv(&["systemctl", "show", "-p", "LoadState,ActiveState,SubState", &u])).unwrap_or_default();
    let p = props(&out);
    if p.get("LoadState") != Some(&"loaded") {
        return Err(format!("There is no service {u} on this computer."));
    }
    let name = u.trim_end_matches(".service");
    Ok(Plan {
        tool: "restart_service",
        args: json!({"unit": u}),
        app: format!("The \"{name}\" service"),
        verb: "Restart it?",
        steps: vec![argv(&["systemctl", "restart", &u])],
        undo: Undo::NotNeeded,
        verify_as_user: None,
        verify: Some(argv(&["systemctl", "is-active", "--quiet", &u])),
        time: Time::Seconds,
        internet: false,
        before: format!("{}/{}", p.get("ActiveState").unwrap_or(&""), p.get("SubState").unwrap_or(&"")),
        why: format!("The {name} service is {}; restarting it starts it fresh.", p.get("SubState").unwrap_or(&"not running")),
    })
}

/// winget's flags for every call that installs (the user is never asked anything).
pub fn winget(cmd: &str, id: &str, extra: &[&str]) -> Vec<String> {
    let mut v = argv(&["winget", cmd, "--id", id, "--exact", "--accept-source-agreements", "--disable-interactivity"]);
    if cmd != "list" {
        v.extend(argv(&["--silent", "--accept-package-agreements"]));
    }
    v.extend(extra.iter().map(|s| s.to_string()));
    v
}

/// `repair_app` on Windows: the app's own repair, or a forced reinstall where it has none (`win.rs` runs them in the
/// signed-in user's session: the winget command line doesn't run as SYSTEM).
pub fn plan_repair_app(id: &str, found: bool) -> Result<Plan, String> {
    if !valid_winget_id(id) {
        return Err(format!("\"{id}\" is not a valid winget package id (such as Mozilla.Firefox)."));
    }
    if !found {
        return Err(format!("{id} is not installed, so there is nothing to repair."));
    }
    Ok(Plan {
        tool: "repair_app",
        args: json!({"id": id}),
        app: app_name(id),
        verb: "Repair it?",
        steps: vec![winget("repair", id, &[]), std::iter::once("@else".to_string()).chain(winget("upgrade", id, &["--force"])).collect()],
        undo: Undo::No,
        verify_as_user: None,
        verify: Some(winget("list", id, &[])),
        time: Time::Minutes,
        internet: true,
        before: String::new(),
        why: format!("{} is damaged. winget repairs it with its own installer, or installs it again over itself.", app_name(id)),
    })
}

/// `system_file_repair`: DISM first (it fetches good copies from Windows Update), then sfc (Microsoft's order).
pub fn plan_system_files() -> Plan {
    Plan {
        tool: "system_file_repair",
        args: json!({}),
        app: "Windows".into(),
        verb: "Repair them?",
        steps: vec![argv(&["DISM.exe", "/Online", "/Cleanup-Image", "/RestoreHealth"]), argv(&["sfc.exe", "/scannow"])],
        undo: Undo::No,
        verify_as_user: None,
        verify: None,
        time: Time::Hour,
        internet: true,
        before: String::new(),
        why: "Windows checks its own system files against good copies from Windows Update and replaces damaged ones. Your files and settings are not touched.".into(),
    }
}

/// `reinstall_package {manager: brew}` on a Mac, as the signed-in user (Homebrew refuses root): only an installed
/// formula or cask (`versions`: `brew list --versions NAME`, run as them).
pub fn plan_brew(name: &str, versions: &str, cask: bool) -> Result<Plan, String> {
    if !valid_name(Manager::Brew, name) {
        return Err(format!("\"{name}\" is not a valid Homebrew name."));
    }
    let before = versions.lines().find(|l| l.split_whitespace().next() == Some(name)).map(|l| l.split_whitespace().skip(1).collect::<Vec<_>>().join(" "));
    let before = before.ok_or(format!("{name} is not installed with Homebrew, so there is nothing to reinstall."))?;
    Ok(Plan {
        tool: "reinstall_package",
        args: json!({"manager": "brew", "name": name}),
        app: app_name(name),
        verb: "Reinstall it?",
        steps: vec![argv(&["@brew", "reinstall", if cask { "--cask" } else { "--formula" }, name])],
        undo: Undo::No,
        verify_as_user: Some(argv(&["@brew", "list", "--versions", name])),
        verify: None,
        time: Time::Minutes,
        internet: true,
        before,
        why: format!("Reinstalling {name} with Homebrew replaces its damaged files with fresh ones."),
    })
}

/// Runs a plan's steps in order, stopping at the first that fails. `@snap-restore NAME` puts back the snapshot the
/// removal just saved (none: nothing to put back).
pub fn run_steps(p: &Plan, exec: &mut Exec) -> Result<(), String> {
    // `@else ARGV` runs only when the step before it failed (winget's repair, else a forced reinstall).
    let mut failed: Option<String> = None;
    for (i, s) in p.steps.iter().enumerate() {
        if s[0] == "@else" {
            if failed.take().is_some() {
                exec(&s[1..])?;
            }
            continue;
        }
        if let Some(e) = failed.take() {
            return Err(e);
        }
        if s[0] == "@snap-restore" {
            let saved = exec(&argv(&["snap", "saved"])).unwrap_or_default();
            if let Some(set) = snap_snapshot(&saved, &s[1]) {
                exec(&argv(&["snap", "restore", &set, &s[1]])).map_err(|e| format!("{} is back, but its saved data could not be put back (snapshot {set}): {e}", p.app))?;
            }
            continue;
        }
        if let Err(e) = exec(s) {
            if p.steps.get(i + 1).is_some_and(|n| n[0] == "@else") {
                failed = Some(e);
            } else {
                return Err(e);
            }
        }
    }
    failed.map_or(Ok(()), Err)
}

/// The tools this module plans, on any OS (each machine routes only its own).
pub const TOOLS: &[&str] = &["reinstall_package", "repair_package_system", "restart_service", "repair_app", "system_file_repair"];

/// Checks a repair call and plans it: only reads (`exec`), changes nothing. Err: why it can't be done, for the model.
/// `@brew` in an argv is Homebrew run as the signed-in user (the Mac machine maps it).
pub fn plan(tool: &str, args: &Value, exec: &mut Exec) -> Result<Plan, String> {
    match tool {
        "reinstall_package" => {
            let (m, n) = reinstall_args(args).ok_or("manager and name must name one package, such as snap firefox or apt vlc")?;
            if m != Manager::Brew {
                let for_snap = args["for"].as_str().filter(|f| valid_name(Manager::Snap, f));
                return plan_linux_reinstall(m, &n, for_snap, exec);
            }
            let formula = exec(&argv(&["@brew", "list", "--formula", "--versions", &n])).unwrap_or_default();
            if !formula.trim().is_empty() {
                return plan_brew(&n, &formula, false);
            }
            plan_brew(&n, &exec(&argv(&["@brew", "list", "--cask", "--versions", &n])).unwrap_or_default(), true)
        }
        "repair_package_system" => plan_package_system(exec),
        "restart_service" => plan_restart(args["unit"].as_str().unwrap_or(""), exec),
        "repair_app" => {
            let id = args["id"].as_str().unwrap_or("").trim();
            let found = valid_winget_id(id) && exec(&winget("list", id, &[])).is_ok();
            plan_repair_app(id, found)
        }
        "system_file_repair" => Ok(plan_system_files()),
        _ => Err(format!("unknown repair {tool}")),
    }
}

/// A repair done after the user's yes.
#[derive(Debug, PartialEq)]
pub struct Done {
    pub ok: bool,
    /// The check after it: Some(true) it works, Some(false) it still doesn't, None: nothing to check.
    pub verified: Option<bool>,
    /// The check couldn't tell (the start check failed without a sure sign, or no start check exists for a winget app):
    /// Autoheal asks the user instead of saying it failed.
    pub unsure: bool,
    /// One line for the chat.
    pub summary: String,
    /// The rest, for the report.
    pub details: String,
}

/// Runs the plan (`exec`: as root/SYSTEM; `as_user`: as the signed-in user), then checks that it worked: the app
/// starts, the service runs, the package's files are intact.
pub fn apply(p: &Plan, exec: &mut Exec, as_user: &mut Exec) -> Done {
    if let Err(e) = run_steps(p, exec) {
        let summary = if p.tool == "start_updates" { "Autoheal could not start the updates.".into() } else { format!("Autoheal could not repair {}.", p.app) };
        return Done { ok: false, verified: None, unsure: false, summary, details: format!("{} {e}", details(p)) };
    }
    // dpkg --verify lists changed files; settings files the user changed (" c ") are not damage.
    let intact = |out: &str| out.lines().all(|l| l.trim().is_empty() || l.split_whitespace().nth(1) == Some("c"));
    let root = p.verify.as_ref().map(|a| exec(a).is_ok_and(|out| a[0] != "dpkg" || intact(&out)));
    // The start check: only a sure sign of failure counts as one; anything else is asked.
    let (user, unsure) = match p.verify_as_user.as_ref().map(|a| as_user(a)) {
        None => (None, false),
        Some(Ok(_)) => (Some(true), false),
        Some(Err(e)) if surely_broken(&e) => (Some(false), false),
        Some(Err(_)) => (None, true),
    };
    let verified = match (root, user) {
        (None, None) => None,
        (a, b) => Some(a.unwrap_or(true) && b.unwrap_or(true)),
    };
    // winget can't name the program it repaired, so nothing here can start it: the user says whether it opens.
    let unsure = verified != Some(false) && (unsure || p.tool == "repair_app");
    let summary = match (p.tool, verified) {
        _ if unsure => format!("Does {} open now?", p.app),
        ("start_updates", v) => crate::updates::done(p, v).into(),
        (_, Some(false)) => format!("Autoheal repaired {}, but it still doesn't work.", p.app),
        ("restart_service", _) => format!("{} runs again.", p.app),
        ("repair_package_system", _) => "Installing programs works again.".into(),
        ("system_file_repair", _) => "Windows checked and repaired its system files.".into(),
        (_, Some(true)) => format!("{} works again.", p.app),
        (_, None) => format!("Autoheal repaired {}.", p.app),
    };
    Done { ok: verified != Some(false), verified, unsure, summary, details: details(p) }
}

/// The canonical args a plan keeps, back from what a yes carries: only those keys, re-validated by planning again.
pub fn reinstall_args(args: &Value) -> Option<(Manager, String)> {
    let m = Manager::parse(args["manager"].as_str()?)?;
    let n = args["name"].as_str()?.trim().to_string();
    valid_name(m, &n).then_some((m, n))
}

/// An app of the signed-in user, as `@list` shows it: one process.
#[derive(Clone, Debug, PartialEq)]
pub struct Proc {
    pub pid: u32,
    /// The process name (paint, firefox), what a yes closes again.
    pub name: String,
    /// What the user calls it (the file description on Windows, the bundle on a Mac): shown in the question.
    pub app: String,
    pub title: String,
    /// The names it shows in other languages (a Mac app's localized names, `@list`'s tab-separated tail).
    pub names: Vec<String>,
}

/// What `close_app` never closes: the desktop itself and the system parts that run as the user (lowercase, no .exe).
const KEEP: &[&str] = &[
    "explorer", "dwm", "csrss", "winlogon", "wininit", "lsass", "services", "svchost", "smss", "system", "registry", "fontdrvhost", "sihost", "ctfmon", "taskhostw",
    "runtimebroker", "searchhost", "searchapp", "startmenuexperiencehost", "shellexperiencehost", "textinputhost", "lockapp", "logonui", "conhost", "dllhost",
    "audiodg", "spoolsv", "msmpeng", "securityhealthsystray", "applicationframehost", "finder", "dock", "systemuiserver", "windowserver", "loginwindow",
    "controlcenter", "notificationcenter", "spotlight", "launchd", "gnome-shell", "xorg", "xwayland", "systemd", "dbus-daemon", "dbus-broker", "pipewire",
    "pipewire-pulse", "wireplumber", "pulseaudio", "gnome-session-binary", "gnome-session", "kwin_x11", "kwin_wayland", "plasmashell", "ksmserver", "gvfsd",
    "at-spi-bus-launcher", "ibus-daemon", "gdm", "sddm", "lightdm", "sshd", "bash", "sh", "zsh", "fish", "login",
];

fn norm(s: &str) -> String {
    let s = s.trim().to_lowercase();
    s.strip_suffix(".exe").or(s.strip_suffix(".app")).unwrap_or(&s).trim().to_string()
}

/// Built-in apps by the names users write in it/de/ru (lowercase) after the English name of their process or app.
// shortcut: common built-ins only; a Mac's `@list` adds every app's own localized names and Windows describes its
// processes in its own language, so this only covers a user writing in another language than the system's.
const ALIASES: &[(&str, &[&str])] = &[
    ("notes", &["notizen", "note", "заметки"]),
    ("passwords", &["passwörter", "password", "пароли"]),
    ("reminders", &["erinnerungen", "promemoria", "напоминания"]),
    ("calendar", &["kalender", "calendario", "календарь"]),
    ("contacts", &["kontakte", "contatti", "контакты"]),
    ("messages", &["nachrichten", "messaggi", "сообщения"]),
    ("music", &["musik", "musica", "музыка"]),
    ("photos", &["fotos", "foto", "фото"]),
    ("preview", &["vorschau", "anteprima", "просмотр"]),
    ("maps", &["karten", "mappe", "карты"]),
    ("mail", &["posta", "почта"]),
    ("weather", &["wetter", "meteo", "погода"]),
    ("clock", &["uhr", "orologio", "часы"]),
    ("books", &["bücher", "libri", "книги"]),
    ("system settings", &["systemeinstellungen", "impostazioni di sistema", "системные настройки"]),
    ("calculator", &["rechner", "calcolatrice", "калькулятор"]),
    ("notepad", &["editor", "blocco note", "блокнот"]),
    ("settings", &["einstellungen", "impostazioni", "параметры"]),
    ("explorer", &["esplora risorse", "esplora file", "datei-explorer", "file explorer", "file-explorer", "проводник"]),
];

/// The English name of a built-in app the user named in another language (`q` normalized).
fn alias(q: &str) -> Option<&'static str> {
    ALIASES.iter().find(|(_, l)| l.contains(&q)).map(|(en, _)| *en)
}

/// The system part `name` is, by its process name (KEEP), or a display name with or without "Windows" around it
/// ("File Explorer", "Windows Explorer", "Esplora risorse di Windows", "Проводник Windows"). None: not one.
fn system_part(name: &str) -> Option<&'static str> {
    let n = norm(name);
    let n = ["windows ", "windows-", "microsoft "].iter().find_map(|p| n.strip_prefix(p)).unwrap_or(&n);
    let n = [" di windows", " von windows", " windows"].iter().find_map(|s| n.strip_suffix(s)).unwrap_or(n).trim();
    KEEP.iter().copied().find(|k| *k == n).or_else(|| alias(n).filter(|en| KEEP.contains(en)))
}

/// A part of the system or Autoheal itself: never closed, never offered.
pub fn kept(name: &str) -> bool {
    let n = norm(name);
    n.starts_with("autoheal") || n.starts_with("gsd-") || n.starts_with("xdg-") || system_part(name).is_some()
}

/// `@list` output: Windows `pid\tname\tdescription\ttitle` (a description that is only the file name, Notepad.exe,
/// loses its .exe); Mac `ps -x -o pid=,comm=` (only an app's main program, not Apple's own under /System/Library),
/// each line maybe followed by the app's localized names, tab-separated; Linux `ps x -o pid=,comm=`. System parts
/// and Autoheal are left out.
pub fn parse_procs(out: &str) -> Vec<Proc> {
    static MAC_APP: LazyLock<regex::Regex> = LazyLock::new(|| re(r"^/(?:.*/)?([^/]+)\.app/Contents/MacOS/([^/]+)$"));
    out.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split('\t').collect();
            let p = if f.len() >= 2 && !f[0].trim().contains(' ') {
                let app = f.get(2).unwrap_or(&"").trim();
                let app = app.strip_suffix(".exe").or(app.strip_suffix(".EXE")).unwrap_or(app).trim();
                Proc { pid: f[0].trim().parse().ok()?, name: f[1].trim().into(), app: app.into(), title: f.get(3).unwrap_or(&"").trim().into(), names: vec![] }
            } else {
                let names = f[1..].iter().map(|n| n.trim().to_string()).filter(|n| !n.is_empty()).collect();
                let (pid, rest) = f[0].trim().split_once(' ')?;
                let rest = rest.trim();
                let (name, app) = if rest.starts_with('/') {
                    // A helper inside another app (Chrome's renderer) is closed with its app.
                    let c = MAC_APP.captures(rest).filter(|_| !rest.starts_with("/System/Library/") && rest.find(".app/") == rest.rfind(".app/"))?;
                    (c[2].to_string(), c[1].to_string())
                } else {
                    (rest.to_string(), rest.to_string())
                };
                Proc { pid: pid.parse().ok()?, name, app, title: String::new(), names }
            };
            (!p.name.is_empty() && p.pid > 0 && !kept(&p.name) && !kept(&p.app)).then_some(p)
        })
        .collect()
}

/// The processes of the one app the user named (`want`): an exact name first, else a part of a name or window title.
/// Err: what to tell the model (system part, Autoheal, nothing open, or several apps: ask which one).
pub fn pick(procs: &[Proc], want: &str) -> Result<Vec<Proc>, String> {
    let q = norm(want);
    if q.is_empty() || q.len() > 60 {
        return Err("name must name one open app, such as Paint".into());
    }
    if q.starts_with("autoheal") {
        return Err("Autoheal does not close itself.".into());
    }
    if kept(&q) {
        return Err(format!("{want} is part of the system: Autoheal never closes it."));
    }
    // The user's word, and the English name of a built-in app they named in their language ("Notizen": Notes).
    let qs: Vec<&str> = [q.as_str()].into_iter().chain(alias(&q)).collect();
    let exact: Vec<&Proc> = procs.iter().filter(|p| qs.iter().any(|q| norm(&p.name) == *q || norm(&p.app) == *q) || p.names.iter().any(|n| norm(n) == q)).collect();
    let found = if !exact.is_empty() || q.len() < 3 {
        exact
    } else {
        procs.iter().filter(|p| [&p.name, &p.app, &p.title].iter().any(|s| qs.iter().any(|q| norm(s).contains(q)))).collect()
    };
    let Some(first) = found.first() else { return Err(format!("No open app called {want} was found.")) };
    if found.iter().any(|p| p.name != first.name) {
        let mut apps: Vec<String> = found.iter().map(|p| label(p)).collect();
        apps.sort();
        apps.dedup();
        return Err(format!("Several open apps match {want}: {}. Ask the user which one, then call close_app with its name.", apps.join(", ")));
    }
    Ok(found.into_iter().cloned().collect())
}

/// Windows' `@hung PID...`, run in the signed-in user's session: SYSTEM sees none of their windows, so its
/// `Responding` is always true. Exit 1: a top-level window of one of `pids` is hung (IsHungAppWindow, what Windows
/// shows as "Not responding"); 0: none; 2: the check could not run (Add-Type blocked). `pids` are numbers only.
pub fn hung_script(pids: &[String]) -> String {
    const SCRIPT: &str = r#"$ErrorActionPreference = 'Stop'
try {
Add-Type @'
using System;
using System.Runtime.InteropServices;
public static class AutohealHung {
    delegate bool EnumProc(IntPtr h, IntPtr l);
    [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc f, IntPtr l);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll")] static extern bool IsHungAppWindow(IntPtr h);
    public static bool Any(uint[] pids) {
        bool hung = false;
        EnumWindows(delegate(IntPtr h, IntPtr l) {
            uint pid;
            GetWindowThreadProcessId(h, out pid);
            if (Array.IndexOf(pids, pid) >= 0 && IsHungAppWindow(h)) { hung = true; }
            return !hung;
        }, IntPtr.Zero);
        return hung;
    }
}
'@
if ([AutohealHung]::Any([uint32[]]@(PIDS))) { exit 1 }
exit 0
} catch { exit 2 }"#;
    SCRIPT.replace("PIDS", &pids.iter().filter(|p| p.parse::<u32>().is_ok()).cloned().collect::<Vec<_>>().join(","))
}

/// `hung_script`'s exit code as `@hung` output.
pub fn hung_answer(code: Option<i64>) -> Result<String, String> {
    match code {
        Some(1) => Ok("hung".into()),
        Some(0) => Ok(String::new()),
        Some(c) => Err(format!("the not-responding check did not run (exit {c})")),
        None => Err("nobody is signed in".into()),
    }
}

fn label(p: &Proc) -> String {
    if p.app.is_empty() { p.name.clone() } else { p.app.clone() }
}

/// The apps a `close_app` call names: `names`, and `name` (older calls and `media`), each once, in the user's order.
/// A name sent as a JSON list (`"name": "[\"Teams\"]"`, gate a053465) is that list.
fn wanted(args: &Value) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for w in args["names"].as_array().into_iter().flatten().chain([&args["name"]]).filter_map(Value::as_str).map(str::trim) {
        for w in serde_json::from_str::<Vec<String>>(w).unwrap_or_else(|_| vec![w.to_string()]) {
            let w = w.trim();
            if !w.is_empty() && !out.iter().any(|o| norm(o) == norm(w)) {
                out.push(w.to_string());
            }
        }
    }
    out
}

/// The one question for every app `close_app` closes, within `SHORT_LINE` (longer lists keep only the count).
fn close_question(apps: &[String], stuck: bool) -> String {
    let n = apps.len();
    let (app, apps, names) = (&apps[0], autoheal_core::browsers::and(apps), apps.join(", "));
    let q = match (n, stuck) {
        (1, false) => format!("Close {app}? Unsaved work in it may be lost."),
        (1, true) => format!("{app} is not responding. Force quit it? Unsaved work in it will be lost."),
        (2, false) => format!("Close {apps}? Unsaved work in them may be lost."),
        (2, true) => format!("Force quit {apps}? Unsaved work in them will be lost."),
        (_, false) => format!("Close {n} apps: {names}? Unsaved work in them may be lost."),
        (_, true) => format!("Force quit {n} apps: {names}? Unsaved work in them will be lost."),
    };
    match (n == 1 || q.len() <= autoheal_core::SHORT_LINE, stuck) {
        (true, _) => q,
        (false, false) => format!("Close {n} apps? Unsaved work in them may be lost."),
        (false, true) => format!("Force quit {n} apps? Unsaved work in them will be lost."),
    }
}

/// `close_app {names}` (or `{name}`): `exec` runs `@list` (the signed-in user's apps), `@hung PID...` ("hung" when a
/// window of them is not responding; Windows only, Err elsewhere), `@close NAME PID...` (ask it to close:
/// CloseMainWindow in their session, osascript quit, SIGTERM) and `@kill PID...` (force quit). Without `agreed` it
/// only finds the apps and asks one question for all of them (force quit wording only when one is known stuck:
/// `stuck`, the user said so, or `@hung`); the names it can't close (system parts, Autoheal, not open) go into the
/// details and, as `skipped`, into the offer, so the yes reports them and never closes them. With `agreed` it closes
/// each, force quits those still running after a few seconds (`pause` apart), and checks each is gone.
pub fn close_app(args: &Value, exec: &mut Exec, pause: std::time::Duration) -> Value {
    let list = |exec: &mut Exec| exec(&argv(&["@list"])).map(|o| parse_procs(&o));
    let procs = match list(exec) {
        Ok(p) => p,
        Err(e) => return json!({"outcome": "refused", "summary": format!("Autoheal could not see the open apps: {e}")}),
    };
    let wants = wanted(args);
    if wants.is_empty() {
        return json!({"outcome": "refused", "summary": pick(&procs, "").unwrap_err()});
    }
    let (mut apps, mut skipped, mut unclear): (Vec<Vec<Proc>>, Vec<(String, String)>, Vec<String>) = (vec![], vec![], vec![]);
    for w in &wants {
        match pick(&procs, w) {
            Ok(f) if apps.iter().any(|a| a[0].name == f[0].name) => {}
            Ok(f) => apps.push(f),
            Err(e) if e.starts_with("Several open apps match") => unclear.push(w.clone()),
            Err(e) => skipped.push((w.clone(), e)),
        }
    }
    // What the user reads about a name it doesn't close (pick's own words are for the model).
    let not_open = |e: &str| e.starts_with("No open app called");
    let pids_of = |a: &[Proc]| a.iter().map(|p| p.pid.to_string()).collect::<Vec<_>>();
    let labels = |apps: &[&Vec<Proc>]| apps.iter().map(|a| label(&a[0])).collect::<Vec<_>>();
    if args["agreed"] != true {
        if !unclear.is_empty() || apps.is_empty() {
            let mut why: Vec<String> = unclear.iter().map(|w| pick(&procs, w).unwrap_err()).chain(skipped.into_iter().map(|s| s.1)).collect();
            if !unclear.is_empty() && wants.len() > 1 {
                why.push("Call close_app again with every app the user named.".into());
            }
            return json!({"outcome": "refused", "summary": why.join(" ")});
        }
        let all: Vec<String> = apps.iter().flat_map(|a| pids_of(a)).collect();
        let stuck = args["stuck"] == true || exec(&[vec!["@hung".to_string()], all].concat()).is_ok_and(|o| o.trim() == "hung");
        let shown = labels(&apps.iter().collect::<Vec<_>>());
        let q = close_question(&shown, stuck);
        let mut details: Vec<String> =
            skipped.iter().map(|(app, e)| if not_open(e) { format!("{app} is not open.") } else { format!("Autoheal never closes {app}.") }).collect();
        if !q.contains(&shown[0]) {
            details.insert(0, format!("Autoheal will close {}.", autoheal_core::browsers::and(&shown)));
        }
        let names: Vec<&str> = apps.iter().map(|a| a[0].name.as_str()).collect();
        let mut offer = if names.len() == 1 { json!({"name": names[0]}) } else { json!({"names": names}) };
        if !skipped.is_empty() {
            offer["skipped"] = json!(skipped.iter().map(|s| &s.0).collect::<Vec<_>>());
        }
        return json!({"outcome": "needs_user", "summary": q, "details": details.join(" "), "needs_user": {"kind": crate::agent::ACTION_OFFER, "prompt": q, "offer": {"tool": "close_app", "args": offer}}});
    }
    // Only the apps the question named close; `skipped` is only reported (pick over no apps says why).
    let (mut gone, mut kept, mut failed) = (vec![], vec![], unclear);
    for w in skipped.into_iter().map(|s| s.0).chain(args["skipped"].as_array().into_iter().flatten().filter_map(Value::as_str).map(String::from)) {
        if pick(&[], &w).is_err_and(|e| not_open(&e)) { gone.push(w) } else { kept.push(w) }
    }
    let ours: Vec<u32> = apps.iter().flatten().map(|p| p.pid).collect();
    let left = |exec: &mut Exec| list(exec).map_or(ours.clone(), |l| l.iter().map(|p| p.pid).filter(|p| ours.contains(p)).collect::<Vec<u32>>());
    let wait = |exec: &mut Exec, tries: u32| {
        for _ in 0..tries {
            if left(exec).is_empty() {
                return vec![];
            }
            std::thread::sleep(pause);
        }
        left(exec)
    };
    for a in &apps {
        let _ = exec(&[vec!["@close".to_string(), label(&a[0])], pids_of(a)].concat());
    }
    let open = |left: &[u32], a: &[Proc]| a.iter().any(|p| left.contains(&p.pid));
    let still = wait(exec, 5);
    let (stubborn, closed): (Vec<&Vec<Proc>>, Vec<&Vec<Proc>>) = apps.iter().partition(|a| open(&still, a));
    let mut forced = vec![];
    // An app that did not quit may show a popup (an error alert, "Save changes?"): read it before any force quit, which
    // would lose unsaved work (issue #40). `@popups` answers only where Autoheal can read other apps' windows.
    let (mut blocked, mut alerts, mut late): (Vec<(String, Value)>, Vec<String>, Vec<String>) = (vec![], vec![], vec![]);
    // Each popup button pressed, for "What Autoheal changed" (issue #40).
    let mut pressed: Vec<String> = vec![];
    // The user's pick for the app's save prompt (`agent::save_pick`): "save" or "discard"; Autoheal never chooses.
    let press = args["press"].as_str().map(str::to_lowercase);
    let mut force = vec![];
    for a in stubborn {
        let app = label(&a[0]);
        let (mut seen, mut saved) = (popup_of(exec, &app), false);
        // An error or info alert: the user already saw it, so its one button is pressed and the quit asked again.
        // The save prompt's button the user picked, once: a save-as window after it is the user's, never saved
        // somewhere by guess.
        for _ in 0..3 {
            let Some(p) = &seen else { break };
            let (button, chosen) = match popup_kind(p) {
                Popup::Alert => (p["buttons"][0]["name"].as_str().map(String::from), false),
                Popup::Save if !saved => (press.as_deref().and_then(|w| save_button(p, w)).and_then(|b| b["name"].as_str().map(String::from)), true),
                _ => (None, false),
            };
            let Some(button) = button else { break };
            if exec(&argv(&["@press", &app, &button])).is_err() {
                break;
            }
            saved |= chosen;
            pressed.push(if chosen { format!("Pressed \"{button}\" in {app}, as you chose.") } else { format!("Pressed \"{button}\" in {app}.") });
            if popup_kind(p) == Popup::Alert {
                alerts.push(format!("{app} showed: \"{}\".", p["text"].as_str().unwrap_or("").trim()));
            }
            let _ = exec(&[vec!["@close".to_string(), app.clone()], pids_of(a)].concat());
            seen = if open(&wait(exec, 5), a) { popup_of(exec, &app) } else { None };
            if seen.is_none() && !open(&left(exec), a) {
                late.push(app.clone());
            }
        }
        match seen {
            _ if late.contains(&app) => {}
            Some(p) => blocked.push((app, p)),
            None => force.push(a),
        }
    }
    let stubborn = force;
    if let Some((app, p)) = blocked.first() {
        let text = p["text"].as_str().unwrap_or("").trim();
        let quoted = if text.is_empty() { String::new() } else { format!(": \"{text}\"") };
        return match popup_kind(p) {
            // The user picks Save, Don't save or Cancel (owner, 13 Dec 2026); the pick presses that button.
            Popup::Save if press.is_none() => {
                let q = format!("{app} asks whether to save your work before it closes. Save it, or don't save?");
                json!({"outcome": "needs_user", "summary": q, "details": text, "popup": p, "pressed": pressed,
                    "needs_user": save_choice(&q, app, json!({"tool": "close_app", "args": {"name": app}}), &format!("Nothing was pressed in {app}, and it is still open."))})
            }
            // Save opened a save-as window (a file never saved): its name and folder are the user's.
            Popup::Save if press.as_deref() == Some("save") && pressed.iter().any(|l| l.ends_with("as you chose.")) => json!({"outcome": "failed", "verified": false, "popup": p, "pressed": pressed,
                "summary": format!("{app} asks where to save your work: choose a name and folder there, then try again.")}),
            Popup::Save => json!({"outcome": "failed", "verified": false, "popup": p, "pressed": pressed,
                "summary": format!("{app} still asks about your work{quoted}. Save or close it in {app} yourself, then try again.")}),
            Popup::Auth => json!({"outcome": "failed", "verified": false, "popup": p,
                "summary": format!("{app} is waiting for a password or sign in. Finish or close it in {app}, then try again.")}),
            _ => json!({"outcome": "failed", "verified": false, "popup": p,
                "summary": format!("{app} shows a message{quoted}. Answer it in {app}, then try again.")}),
        };
    }
    if !stubborn.is_empty() {
        for a in &stubborn {
            let _ = exec(&[vec!["@kill".to_string()], pids_of(a)].concat());
        }
        let still = wait(exec, 3);
        let (stuck, gone): (Vec<&Vec<Proc>>, Vec<&Vec<Proc>>) = stubborn.into_iter().partition(|a| open(&still, a));
        failed.extend(labels(&stuck));
        forced = labels(&gone);
    }
    let closed: Vec<String> = labels(&closed).into_iter().chain(late).collect();
    let mut lines = vec![];
    let and = |v: &[String]| autoheal_core::browsers::and(v);
    match closed.len() {
        0 => {}
        1 => lines.push(format!("{app} is closed.", app = closed[0])),
        _ => lines.push(format!("{apps} are closed.", apps = and(&closed))),
    }
    match forced.len() {
        0 => {}
        1 => lines.push(format!("{app} did not respond, so Autoheal force quit it.", app = forced[0])),
        _ => lines.push(format!("{apps} did not respond, so Autoheal force quit them.", apps = and(&forced))),
    }
    if !failed.is_empty() {
        lines.push(format!("Autoheal could not close {app}.", app = and(&failed)));
    }
    match gone.len() {
        0 => {}
        1 => lines.push(format!("{app} was not open.", app = gone[0])),
        _ => lines.push(format!("{apps} were not open.", apps = and(&gone))),
    }
    if !kept.is_empty() {
        lines.push(format!("Autoheal never closes {app}.", app = and(&kept)));
    }
    lines.extend(alerts.iter().cloned());
    lines.extend(pressed.iter().cloned());
    let summary = lines.join(" ");
    // The alerts read and dismissed and the buttons pressed, for a fix that quits an app on its way (`media`).
    if !failed.is_empty() {
        json!({"outcome": "failed", "summary": summary, "verified": false, "alerts": alerts, "pressed": pressed})
    } else if closed.is_empty() && forced.is_empty() {
        json!({"outcome": "skipped", "summary": summary, "alerts": alerts, "pressed": pressed})
    } else {
        json!({"outcome": "applied", "summary": summary, "verified": true, "alerts": alerts, "pressed": pressed})
    }
}

/// The user's choice for an app's save prompt (`agent::SAVE_CHOICE`): Save, Don't save, Cancel. `offer` is the call
/// the first two repeat with their `press` (`agent::save_pick`); Cancel presses nothing (`cancel`: what it says).
pub fn save_choice(q: &str, app: &str, mut offer: Value, cancel: &str) -> Value {
    (offer["app"], offer["cancel"]) = (json!(app), json!(cancel));
    offer["options"] = json!([{"label": "Save", "press": "save"}, {"label": "Don't save", "press": "discard"}, {"label": "Cancel"}]);
    json!({"kind": crate::agent::SAVE_CHOICE, "prompt": q, "options": ["Save", "Don't save", "Cancel"], "offer": offer})
}

/// The save prompt's button for the user's pick (`press`: "save" or "discard") as the app names it in en/it/de/ru:
/// Save / Don't Save, or Yes / No under a "save changes?" question (Audacity on Windows).
pub(crate) fn save_button(p: &Value, press: &str) -> Option<Value> {
    static SAVE: LazyLock<regex::Regex> = LazyLock::new(|| re(r"(?i)^(save|salva|speichern|сохранить|yes|sì|si|ja|да)\b"));
    static DISCARD: LazyLock<regex::Regex> = LazyLock::new(|| re(r"(?i)^(don.t save|do not save|discard|non salvare|nicht speichern|verwerfen|не сохранять|no|nein|нет)\b"));
    let want = match press {
        "save" => &*SAVE,
        "discard" => &*DISCARD,
        _ => return None,
    };
    p["buttons"].as_array()?.iter().find(|b| b["name"].as_str().is_some_and(|n| want.is_match(n.trim()))).cloned()
}

#[derive(Debug, PartialEq)]
pub(crate) enum Popup {
    /// Only OK, Close or Dismiss: an error or info alert.
    Alert,
    /// Save, Don't Save: unsaved work, never pressed without the user's yes.
    Save,
    /// A password, sign in or payment popup: never touched.
    Auth,
    Other,
}

/// The first popup `app` shows (`@popups`: the accessibility driver's `popups`), None when it shows none or they
/// can't be read.
fn popup_of(exec: &mut Exec, app: &str) -> Option<Value> {
    let out = exec(&argv(&["@popups", app])).ok()?;
    serde_json::from_str::<Value>(&out).ok()?.as_array()?.first().cloned()
}

/// The message an open app the user names shows now (issue #40): often the real error ("Error opening recording
/// device"), evidence for the diagnosis. Read only, and only apps already open (reading one brings it forward, and
/// never starts one); sign-in popups and save prompts say nothing about the fault. `{"popups": [{app, text}]}`.
pub fn app_popups(said: &str, exec: &mut Exec) -> Value {
    let words: Vec<String> = said.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(String::from).collect();
    let said = format!(" {} ", words.join(" "));
    let procs = exec(&argv(&["@list"])).map(|o| parse_procs(&o)).unwrap_or_default();
    let mut apps: Vec<String> = vec![];
    for p in &procs {
        let names = [label(p), p.name.clone()].into_iter().chain(p.names.iter().cloned());
        let named = names.map(|n| norm(&n)).any(|n| n.chars().count() >= 3 && said.contains(&format!(" {} ", n.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" "))));
        if named && !apps.contains(&label(p)) {
            apps.push(label(p));
        }
    }
    let mut found = vec![];
    for app in apps.into_iter().take(2) {
        let Some(list) = exec(&argv(&["@popups", &app])).ok().and_then(|o| serde_json::from_str::<Value>(&o).ok()) else { continue };
        for p in list.as_array().into_iter().flatten().filter(|p| matches!(popup_kind(p), Popup::Alert | Popup::Other)) {
            let text = [p["title"].as_str().unwrap_or(""), p["text"].as_str().unwrap_or("")].iter().map(|s| s.trim()).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(": ");
            if !text.is_empty() {
                found.push(json!({"app": app, "text": text.chars().take(300).collect::<String>()}));
            }
        }
    }
    json!({"popups": found})
}

pub(crate) fn popup_kind(p: &Value) -> Popup {
    static SAVE: LazyLock<regex::Regex> = LazyLock::new(|| re(r"(?i)^(save|don.t save|discard|salva|non salvare|speichern|nicht speichern|сохранить|не сохранять)\b"));
    static OK: LazyLock<regex::Regex> = LazyLock::new(|| re(r"(?i)^(ok|close|dismiss|chiudi|schlie(ß|ss)en|закрыть)$"));
    // "Save changes to Untitled?" with Yes / No / Cancel (Audacity on Windows).
    static ASKS_SAVE: LazyLock<regex::Regex> = LazyLock::new(|| re(r"(?i)\b(save|salva\w*|speicher\w*|сохран\w*)"));
    static YES: LazyLock<regex::Regex> = LazyLock::new(|| re(r"(?i)^(yes|sì|si|ja|да)$"));
    let buttons: Vec<&str> = p["buttons"].as_array().into_iter().flatten().filter_map(|b| b["name"].as_str()).collect();
    let said = format!("{} {}", p["title"].as_str().unwrap_or(""), p["text"].as_str().unwrap_or(""));
    if p["auth"] == true {
        Popup::Auth
    } else if buttons.iter().any(|b| SAVE.is_match(b)) || (ASKS_SAVE.is_match(&said) && buttons.iter().any(|b| YES.is_match(b))) {
        Popup::Save
    } else if !buttons.is_empty() && buttons.iter().all(|b| OK.is_match(b)) {
        Popup::Alert
    } else {
        Popup::Other
    }
}

/// A close request in en/it/de/ru: what comes after it names what to close.
static CLOSE: LazyLock<regex::Regex> = LazyLock::new(|| re(r"(?i)\b(close|quit|kill|terminate|stop|shut|chiud\w*|termin\w*|ferma|schlie(ß|ss)\w*|beend\w*|закр\w*|заверш\w*|останов\w*)\b"));
/// KEEP entries that are also everyday words ("close the system settings").
const COMMON: &[&str] = &["system", "services", "registry", "login", "sh", "bash", "zsh", "fish"];

/// The answer to a request to close only system parts or Autoheal (`text`: the user's words; `trace`: the run's tool
/// calls, close_app's names when it was called): close_app's own one-line refusal, so no steps around it. None when
/// the request names anything else, or something was applied.
pub fn close_refusal(text: &str, trace: &[Value]) -> Option<String> {
    if trace.iter().any(|t| t["result"]["outcome"] == "applied") {
        return None;
    }
    // close_app's names, also when the model proposed it through propose_action.
    let called: Vec<String> = trace
        .iter()
        .filter_map(|t| if t["tool"] == "close_app" { Some(&t["args"]) } else { (t["tool"] == "propose_action" && t["args"]["tool"] == "close_app").then(|| &t["args"]["args"]) })
        .flat_map(wanted)
        .collect();
    let named: Vec<String> = if !called.is_empty() {
        if !called.iter().all(|w| kept(w)) {
            return None;
        }
        called
    } else {
        let after = &text[CLOSE.find(text)?.end()..];
        let words: Vec<String> = after.split(|c: char| !(c.is_alphanumeric() || "-_.".contains(c))).map(|w| w.trim_matches('.')).filter(|w| w.len() >= 3 && !COMMON.contains(&norm(w).as_str()) && kept(w)).map(String::from).collect();
        // A name of several words ("Esplora file").
        let whole = after.trim().trim_matches(|c: char| !c.is_alphanumeric());
        if words.is_empty() && kept(whole) && !COMMON.contains(&norm(whole).as_str()) { vec![whole.to_string()] } else { words }
    };
    let mut parts: Vec<String> = vec![];
    let mut us = false;
    // One line per process: "explorer", "File Explorer" and "Windows Explorer" are all explorer.exe.
    let part = |w: &str| system_part(w).map_or_else(|| norm(w), String::from);
    for w in named {
        if norm(&w).starts_with("autoheal") {
            us = true;
        } else if !parts.iter().any(|p| part(p) == part(&w)) {
            parts.push(w);
        }
    }
    let lines: Vec<String> = parts.iter().map(|app| format!("Autoheal never closes {app}: it is part of the system.")).chain(us.then(|| "Autoheal doesn't close itself.".to_string())).collect();
    (!lines.is_empty()).then(|| lines.join(" "))
}

/// close_app found none of the apps it was asked about open, every time it was called (`trace`: the run's tool
/// calls): its own line ("Microsoft Teams is not open."), never the model's guesses around it (gate: "it runs in the
/// background, quit it in Activity Monitor"). None when close_app wasn't called or anything else came back.
pub fn close_not_open(trace: &[Value]) -> Option<String> {
    let calls: Vec<&Value> = trace.iter().filter(|t| t["tool"] == "close_app").collect();
    let none_open = |t: &&Value| {
        let s = t["result"]["summary"].as_str().unwrap_or("");
        t["result"]["outcome"] == "refused" && !s.is_empty() && autoheal_core::sentences(s).iter().all(|l| l.starts_with("No open app called"))
    };
    if calls.is_empty() || !calls.iter().all(none_open) {
        return None;
    }
    wanted(&calls[0]["args"]).first().map(|app| format!("{app} is not open."))
}

/// A name `open_app` takes (it reaches `open -a`, a PowerShell single-quoted string and a .desktop name match), and the
/// installed app a name fits best: the same as the ui tool's for any other app.
pub use autoheal_a11y::allow::{best_app, valid_app_name};

/// The names a Linux app's .desktop file shows in menus (`Name`, its translations, `GenericName`); None for one that
/// isn't an app shown in menus (`NoDisplay`, `Hidden`, another `Type`).
pub fn desktop_names(text: &str) -> Option<Vec<String>> {
    let mut entry = false;
    let (mut names, mut app) = (vec![], false);
    for l in text.lines().map(str::trim) {
        if l.starts_with('[') {
            entry = l == "[Desktop Entry]";
            continue;
        }
        let Some((k, v)) = l.split_once('=').filter(|_| entry) else { continue };
        let (k, v) = (k.trim(), v.trim());
        match k {
            "Type" => app = v == "Application",
            "NoDisplay" | "Hidden" if v == "true" => return None,
            _ if (k == "Name" || k.starts_with("Name[") || k == "GenericName") && !v.is_empty() => names.push(v.to_string()),
            _ => {}
        }
    }
    (app && !names.is_empty()).then_some(names)
}

/// `open_app {name}`: `exec` runs `@launch NAME` as the signed-in user, which finds the installed app by that name and
/// starts it (Err starting "not found" when no app has it). Opening is harmless and the user asked for it: no question
/// first. A built-in app named in another language ("calcolatrice") is tried by its English name too.
pub fn open_app(args: &Value, exec: &mut Exec) -> Value {
    let name = args["name"].as_str().unwrap_or("").trim().to_string();
    if !valid_app_name(&name) {
        return json!({"outcome": "refused", "summary": "open_app takes one app's name as the user wrote it (no paths, websites or commands)."});
    }
    if kept(&name) && norm(&name).starts_with("autoheal") {
        return json!({"outcome": "skipped", "summary": "Autoheal is already open."});
    }
    let mut tries = vec![name.clone()];
    if let Some(en) = alias(&norm(&name)) {
        tries.push(en.to_string());
    }
    let mut why = String::new();
    for n in &tries {
        match exec(&argv(&["@launch", n])) {
            Ok(_) => return json!({"outcome": "applied", "summary": format!("Autoheal opened {app}.", app = name), "verified": true}),
            Err(e) if e.starts_with("not found") => {}
            Err(e) => why = e,
        }
    }
    if why.is_empty() {
        json!({"outcome": "not_found", "summary": format!("Autoheal can't find {app} on this computer.", app = name)})
    } else {
        json!({"outcome": "failed", "summary": format!("Autoheal could not open {app}.", app = name), "details": why})
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_app_finds_by_name_and_never_takes_paths() {
        for bad in ["", "/Applications/Evil.app", "-n", "x; rm -rf /", "http://evil.com", "a*", "$(id)", "..", "C:\\x.exe", "x\ny"] {
            assert!(!valid_app_name(bad), "{bad:?}");
        }
        for ok in ["Spotify", "Microsoft Teams", "Google Chrome", "Zoom.us", "Blocco note", "Калькулятор", "O'Reilly"] {
            assert!(valid_app_name(ok), "{ok}");
        }
        let apps: Vec<(String, Vec<String>)> = [("spotify", vec!["Spotify"]), ("unspot", vec!["Spotify Uninstaller"]), ("teams", vec!["Microsoft Teams"]), ("calc", vec!["Calculator", "Rechner", "Calcolatrice"]), ("steam", vec!["Steam"])]
            .into_iter()
            .map(|(i, n)| (i.to_string(), n.into_iter().map(String::from).collect()))
            .collect();
        assert_eq!(best_app(&apps, "spotify"), Some("spotify"));
        assert_eq!(best_app(&apps, "Teams"), Some("teams"));
        assert_eq!(best_app(&apps, "rechner"), Some("calc"));
        assert_eq!(best_app(&apps, "eam"), None, "a whole word, not part of one");
        assert_eq!(best_app(&apps, "zoom"), None);
        // The tool: found, an alias, not installed, refused.
        let mut ran = vec![];
        let r = open_app(&json!({"name": "Spotify"}), &mut |a: &[String]| {
            ran.push(a.join(" "));
            Ok(String::new())
        });
        assert_eq!((r["outcome"].as_str(), r["summary"].as_str(), ran.as_slice()), (Some("applied"), Some("Autoheal opened Spotify."), &["@launch Spotify".to_string()][..]));
        let mut ran = vec![];
        let r = open_app(&json!({"name": "calcolatrice"}), &mut |a: &[String]| {
            ran.push(a.join(" "));
            if a[1] == "calculator" { Ok(String::new()) } else { Err("not found".into()) }
        });
        assert_eq!((r["outcome"].as_str(), ran.len()), (Some("applied"), 2));
        let r = open_app(&json!({"name": "Spotify"}), &mut |_: &[String]| Err("not found: Spotify".into()));
        assert_eq!((r["outcome"].as_str(), r["summary"].as_str()), (Some("not_found"), Some("Autoheal can't find Spotify on this computer.")));
        let r = open_app(&json!({"name": "/bin/sh"}), &mut |_: &[String]| panic!("never run"));
        assert_eq!(r["outcome"], "refused");
        // Linux .desktop files.
        let spotify = "[Desktop Entry]\nType=Application\nName=Spotify\nName[it]=Spotify\nGenericName=Music Player\nExec=spotify %U\n\n[Desktop Action new]\nName=New window\n";
        assert_eq!(desktop_names(spotify), Some(vec!["Spotify".into(), "Spotify".into(), "Music Player".into()]));
        assert_eq!(desktop_names("[Desktop Entry]\nType=Application\nName=Helper\nNoDisplay=true\n"), None);
        assert_eq!(desktop_names("[Desktop Entry]\nType=Link\nName=Docs\n"), None);
    }

    #[test]
    fn close_not_open_only_when_every_call_found_nothing() {
        let call = |names: &[&str], r: Value| json!({"tool": "close_app", "args": {"names": names}, "result": r});
        let none = json!({"outcome": "refused", "summary": "No open app called Microsoft Teams was found. No open app called Teams was found."});
        assert_eq!(close_not_open(&[call(&["Microsoft Teams", "Teams"], none.clone())]).as_deref(), Some("Microsoft Teams is not open."));
        let asks = json!({"outcome": "needs_user", "summary": "Close Microsoft Teams? Unsaved work in it may be lost."});
        assert_eq!(close_not_open(&[call(&["Teams"], none.clone()), call(&["MS Teams"], asks)]), None);
        assert_eq!(close_not_open(&[call(&["Finder"], json!({"outcome": "refused", "summary": "Finder is part of the system: Autoheal never closes it."}))]), None);
        assert_eq!(close_not_open(&[]), None);
    }

    fn procs() -> Vec<Proc> {
        parse_procs("4\tsvchost\tHost Process\t\n10\texplorer\tWindows Explorer\t\n11\tmspaint\tPaint\tUntitled - Paint\n12\tautoheal-app\tAutoheal\tAutoheal\n13\tchrome\tGoogle Chrome\tNews\n14\tchrome\tGoogle Chrome\t\n15\tChromium\tChromium\t\n")
    }

    #[test]
    fn close_app_reads_popups_before_any_force_quit() {
        use std::cell::RefCell;
        // Audacity with `popups` open (front first): a quit only works once none is left; pressing a button closes its popup.
        let run = |popups: Vec<Value>, args: Value| {
            let state = RefCell::new((popups, true, vec![]));
            let mut exec = |a: &[String]| -> Result<String, String> {
                let mut st = state.borrow_mut();
                st.2.push(a.join(" "));
                match a[0].as_str() {
                    "@list" => Ok(if st.1 { "7 /Applications/Audacity.app/Contents/MacOS/Audacity\n".into() } else { String::new() }),
                    "@close" => {
                        st.1 = !st.0.is_empty();
                        Ok(String::new())
                    }
                    "@popups" => Ok(Value::Array(st.0.clone()).to_string()),
                    "@press" if st.0.first().is_some_and(|p| p["buttons"].as_array().unwrap().iter().any(|b| b["name"] == a[2].as_str())) => {
                        st.0.remove(0);
                        Ok(String::new())
                    }
                    "@kill" => {
                        st.1 = false;
                        Ok(String::new())
                    }
                    _ => Err("no".into()),
                }
            };
            let r = close_app(&args, &mut exec, std::time::Duration::ZERO);
            let ran = state.borrow().2.clone();
            (r, ran)
        };
        let alert = json!({"title": "", "text": "Error opening recording device. Error code: -9986", "buttons": [{"name": "OK", "ref": "b1"}], "auth": false});
        let save = json!({"title": "", "text": "Save changes to Untitled?", "buttons": [{"name": "Save", "ref": "b2"}, {"name": "Don't Save", "ref": "b3"}, {"name": "Cancel", "ref": "b4"}], "auth": false});
        let yes = json!({"name": "Audacity", "agreed": true});
        // An error alert: read, dismissed, the app quits normally and the answer quotes it.
        let (r, ran) = run(vec![alert.clone()], yes.clone());
        assert_eq!(r["outcome"], "applied", "{r}");
        assert!(r["summary"].as_str().unwrap().contains("-9986") && !ran.iter().any(|a| a.starts_with("@kill")), "{r} {ran:?}");
        // Then "Save changes?": nothing pressed, never force quit, the user picks Save, Don't save or Cancel.
        let (r, ran) = run(vec![alert, save.clone()], yes.clone());
        let n = &r["needs_user"];
        assert_eq!((n["kind"].as_str(), n["prompt"].as_str()), (Some(crate::agent::SAVE_CHOICE), Some("Audacity asks whether to save your work before it closes. Save it, or don't save?")), "{r}");
        assert_eq!(n["offer"]["options"].as_array().map(|o| o.iter().map(|o| o["press"].clone()).collect::<Vec<_>>()), Some(vec![json!("save"), json!("discard"), Value::Null]));
        assert!(!ran.iter().any(|a| a.starts_with("@kill") || a == "@press Audacity Save"), "{ran:?}");
        // The pick: its button pressed once, the app closes, the press in the summary (the receipt).
        for (press, button) in [("save", "Save"), ("discard", "Don't Save")] {
            let (r, ran) = run(vec![save.clone()], json!({"name": "Audacity", "agreed": true, "press": press}));
            assert_eq!(r["outcome"], "applied", "{r}");
            assert!(ran.contains(&format!("@press Audacity {button}")) && !ran.iter().any(|a| a.starts_with("@kill")), "{ran:?}");
            assert!(r["summary"].as_str().unwrap().ends_with(&format!("Pressed \"{button}\" in Audacity, as you chose.")), "{r}");
        }
        // Yes / No / Cancel under "Save changes?" (Audacity on Windows): a save prompt, Yes is Save, No is Don't save.
        let yes_no = json!({"title": "Audacity", "text": "Save changes to Untitled?", "buttons": [{"name": "Yes"}, {"name": "No"}, {"name": "Cancel"}], "auth": false});
        assert_eq!(popup_kind(&yes_no), Popup::Save);
        assert_eq!((save_button(&yes_no, "save").unwrap()["name"].as_str(), save_button(&yes_no, "discard").unwrap()["name"].as_str()), (Some("Yes"), Some("No")));
        let it = json!({"buttons": [{"name": "Salva"}, {"name": "Non salvare"}, {"name": "Annulla"}]});
        assert_eq!((save_button(&it, "save").unwrap()["name"].as_str(), save_button(&it, "discard").unwrap()["name"].as_str()), (Some("Salva"), Some("Non salvare")));
        assert_eq!(popup_kind(&json!({"text": "Delete it?", "buttons": [{"name": "Yes"}, {"name": "No"}]})), Popup::Other);
        // A save-as window after it is the user's.
        let save_as = json!({"title": "", "text": "Save Project As", "buttons": [{"name": "Save", "ref": "b5"}, {"name": "Cancel", "ref": "b6"}], "auth": false});
        let (r, ran) = run(vec![save, save_as], json!({"name": "Audacity", "agreed": true, "press": "save"}));
        assert_eq!(r["outcome"], "failed", "{r}");
        assert!(r["summary"].as_str().unwrap().starts_with("Audacity asks where to save your work: "), "{r}");
        assert_eq!(ran.iter().filter(|a| a.starts_with("@press")).count(), 1, "{ran:?}");
        // A sign-in popup is never touched; no popup reader (Windows, Linux): force quit as before.
        let (r, ran) = run(vec![json!({"auth": true, "buttons": []})], yes.clone());
        assert!(r["summary"].as_str().unwrap().contains("password") && !ran.iter().any(|a| a.starts_with("@press") || a.starts_with("@kill")), "{r}");
    }

    /// Issue #40: the message an open app the user names shows, for the diagnosis; never an app that isn't open (a
    /// read would start it), never a save prompt or sign in.
    #[test]
    fn app_popups_reads_only_open_apps_the_user_names() {
        let mut asked = vec![];
        let mut exec = |a: &[String]| -> Result<String, String> {
            asked.push(a.join(" "));
            match (a[0].as_str(), a.get(1).map(String::as_str)) {
                ("@list", _) => Ok("7 /Applications/Audacity.app/Contents/MacOS/Audacity\n8 /Applications/Microsoft Word.app/Contents/MacOS/Microsoft Word\n".into()),
                ("@popups", Some("Audacity")) => Ok(json!([{"title": "", "text": "Error opening recording device. Error code: -9986", "buttons": [{"name": "OK"}]}]).to_string()),
                ("@popups", Some("Microsoft Word")) => Ok(json!([{"title": "", "text": "Save changes?", "buttons": [{"name": "Save"}, {"name": "Don't Save"}]}]).to_string()),
                _ => Err("no".into()),
            }
        };
        let r = app_popups("audacity returns a problem when I try to record", &mut exec);
        assert_eq!(r["popups"], json!([{"app": "Audacity", "text": "Error opening recording device. Error code: -9986"}]));
        assert_eq!(app_popups("microsoft word asks something", &mut exec)["popups"], json!([]), "a save prompt is no error");
        assert_eq!(app_popups("zoom crashes", &mut exec)["popups"], json!([]));
        assert!(!asked.iter().any(|a| a == "@popups Zoom" || a.contains("audio")), "{asked:?}");
    }

    #[test]
    fn close_app_matching_and_safety() {
        let p = procs();
        assert!(p.iter().all(|p| p.name != "svchost" && p.name != "explorer" && !p.name.starts_with("autoheal")), "{p:?}");
        assert_eq!(pick(&p, "Paint").unwrap().iter().map(|p| p.pid).collect::<Vec<_>>(), [11]);
        assert_eq!(pick(&p, "mspaint.exe").unwrap()[0].pid, 11);
        assert_eq!(pick(&p, "chrome").unwrap().len(), 2, "exact name wins, every process of it");
        assert!(pick(&p, "chrom").unwrap_err().starts_with("Several open apps match chrom: Chromium, Google Chrome."));
        assert!(pick(&p, "explorer").unwrap_err().contains("part of the system"));
        assert!(pick(&p, "svchost.exe").unwrap_err().contains("part of the system"));
        assert!(pick(&p, "Autoheal").unwrap_err().contains("does not close itself"));
        assert!(pick(&p, "Word").unwrap_err().starts_with("No open app"));
        assert!(pick(&p, "").is_err());
        let mac = parse_procs("1 /System/Library/CoreServices/Finder.app/Contents/MacOS/Finder\n2 /Applications/Paint S.app/Contents/MacOS/Paint S\n3 /Applications/Google Chrome.app/Contents/Frameworks/Helper.app/Contents/MacOS/Helper\n4 /usr/libexec/trustd\n5 /System/Applications/Preview.app/Contents/MacOS/Preview\n6 /Applications/Autoheal.app/Contents/MacOS/autoheal-app\n");
        assert_eq!(mac.iter().map(|p| (p.pid, p.app.as_str())).collect::<Vec<_>>(), [(2, "Paint S"), (5, "Preview")]);
        let linux = parse_procs("  100 gnome-shell\n  200 gimp-2.10\n  300 gsd-power\n  400 bash\n");
        assert_eq!(linux.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["gimp-2.10"]);
        // Localized names: a Mac line's own (tab-separated tail), or a built-in's in it/de/ru on any system.
        let mac = parse_procs(" 30 /System/Applications/Notes.app/Contents/MacOS/Notes\n 31 /System/Applications/Passwords.app/Contents/MacOS/Passwords\n 40 /Applications/Foo.app/Contents/MacOS/Foo\tFoo\tFuu Lokal\n");
        assert_eq!(mac[2].names, ["Foo", "Fuu Lokal"]);
        for (want, pid) in [("Notizen", 30), ("note", 30), ("Passwörter", 31), ("пароли", 31), ("fuu lokal", 40)] {
            assert_eq!(pick(&mac, want).unwrap()[0].pid, pid, "{want}");
        }
        assert!(pick(&p, "Esplora risorse").unwrap_err().contains("part of the system"));
    }

    /// Closing only system parts or Autoheal: the refusal line, whether the model called close_app or not.
    #[test]
    fn close_refusal_only_for_system_parts_and_autoheal() {
        assert_eq!(close_refusal("close explorer", &[]).as_deref(), Some("Autoheal never closes explorer: it is part of the system."));
        let t = [json!({"tool": "close_app", "args": {"names": ["gnome-shell", "autoheal"]}, "result": {"outcome": "refused"}})];
        assert_eq!(close_refusal("close gnome-shell and close autoheal", &t).as_deref(), Some("Autoheal never closes gnome-shell: it is part of the system. Autoheal doesn't close itself."));
        assert_eq!(close_refusal("chiudi autoheal", &[]).as_deref(), Some("Autoheal doesn't close itself."));
        assert_eq!(autoheal_core::i18n::tr("Autoheal never closes explorer: it is part of the system.", "de"), "Autoheal schließt explorer nie: es gehört zum System.");
        // Anything else named, or no close request: the model's answer stands.
        let t = [json!({"tool": "close_app", "args": {"names": ["explorer", "notepad"]}, "result": {"outcome": "refused"}})];
        assert_eq!(close_refusal("close explorer and notepad", &t), None);
        assert_eq!(close_refusal("autoheal says explorer is slow", &[]), None);
        assert_eq!(close_refusal("close the system settings", &[]), None);
        assert_eq!(close_refusal("close notepad", &[]), None);
        // Gate close-explorer-windows run 1: display names of explorer.exe, name and names, via propose_action too.
        let t = [
            json!({"tool": "close_app", "args": {"name": "File Explorer", "names": ["Explorer"]}, "result": {"outcome": "refused"}}),
            json!({"tool": "close_app", "args": {"names": ["Windows Explorer"]}, "result": {"outcome": "refused"}}),
            json!({"tool": "close_app", "args": {"names": ["explorer.exe"]}, "result": {"outcome": "refused"}}),
            json!({"tool": "propose_action", "args": {"tool": "close_app", "args": {"names": ["Esplora risorse di Windows"]}}, "result": {"outcome": "refused"}}),
        ];
        // Run 2: one line per process, never "explorer" and "File Explorer" both.
        assert_eq!(close_refusal("close explorer", &t).as_deref(), Some("Autoheal never closes Explorer: it is part of the system."));
        for name in ["File Explorer", "Windows Explorer", "Esplora file", "Esplora risorse", "Datei-Explorer", "Проводник", "Проводник Windows", "explorer.exe"] {
            assert!(kept(name), "{name}");
            assert_eq!(close_refusal(&format!("close {name}"), &[]).map(|l| l.matches("never closes").count()), Some(1), "{name}");
        }
        for name in ["Windows Terminal", "Microsoft Edge", "Windows Media Player"] {
            assert!(!kept(name), "{name}");
        }
    }

    #[test]
    fn close_app_asks_then_closes_then_force_quits() {
        let mut ran = vec![];
        let (mut alive, mut asked) = (true, 0);
        let mut exec = |a: &[String]| {
            ran.push(a.join(" "));
            match a[0].as_str() {
                "@list" => Ok(if alive { "11\tmspaint\tPaint\t\n".to_string() } else { String::new() }),
                "@hung" => Ok(String::new()),
                "@popups" => Err("no popup reader here".into()),
                "@kill" => {
                    alive = false;
                    Ok(String::new())
                }
                _ => {
                    asked += 1;
                    Ok(String::new())
                }
            }
        };
        let z = std::time::Duration::ZERO;
        let r = close_app(&json!({"name": "paint"}), &mut exec, z);
        assert_eq!(r["needs_user"]["prompt"], "Close Paint? Unsaved work in it may be lost.");
        assert_eq!(autoheal_core::i18n::tr("Close Paint? Unsaved work in it may be lost.", "de"), "Paint schließen? Nicht gespeicherte Arbeit darin kann verloren gehen.");
        assert_eq!(r["needs_user"]["offer"]["args"], json!({"name": "mspaint"}));
        let r = close_app(&json!({"name": "paint", "stuck": true}), &mut exec, z);
        assert_eq!(r["needs_user"]["prompt"], "Paint is not responding. Force quit it? Unsaved work in it will be lost.");
        let mut hung = |a: &[String]| Ok(if a[0] == "@hung" { "hung\n" } else { "11\tmspaint\tPaint\t\n" }.to_string());
        let r = close_app(&json!({"name": "paint"}), &mut hung, z);
        assert_eq!(r["needs_user"]["prompt"], "Paint is not responding. Force quit it? Unsaved work in it will be lost.", "Windows says it is not responding");
        let r = close_app(&json!({"name": "mspaint", "agreed": true}), &mut exec, z);
        assert_eq!((r["outcome"].as_str(), r["summary"].as_str()), (Some("applied"), Some("Paint did not respond, so Autoheal force quit it.")));
        assert!(ran.contains(&"@close Paint 11".to_string()) && ran.contains(&"@kill 11".to_string()), "{ran:?}");
        assert_eq!(asked, 1);
        assert!(ran.contains(&"@hung 11".to_string()), "{ran:?}");
        // Windows 11's Notepad describes itself by its file name: the question shows "Notepad", both names match.
        let mut notepad = |a: &[String]| Ok(if a[0] == "@list" { "21\tNotepad\tNotepad.exe\t\n" } else { "" }.to_string());
        for want in ["Notepad", "notepad.exe", "Notepad.EXE"] {
            let r = close_app(&json!({"name": want}), &mut notepad, z);
            assert_eq!(r["needs_user"]["prompt"], "Close Notepad? Unsaved work in it may be lost.", "{want}");
        }
        let mut open = true;
        let mut closes = |a: &[String]| {
            if a[0] == "@close" {
                open = false;
            }
            Ok(if a[0] == "@list" && open { "21\tNotepad\tNotepad.exe\t\n" } else { "" }.to_string())
        };
        let r = close_app(&json!({"name": "Notepad", "agreed": true}), &mut closes, z);
        assert_eq!(r["summary"], "Notepad is closed.");
    }

    /// A Mac with `open` running; "@close NAME PID" quits it, "@kill PID" too.
    fn mac(open: &[(u32, &str)]) -> impl FnMut(&[String]) -> Result<String, String> {
        let mut open: Vec<(u32, String)> = open.iter().map(|(p, n)| (*p, n.to_string())).collect();
        move |a: &[String]| {
            match a[0].as_str() {
                "@list" => return Ok(open.iter().map(|(p, n)| format!(" {p} /System/Applications/{n}.app/Contents/MacOS/{n}\n")).collect()),
                "@close" | "@kill" => open.retain(|(p, _)| !a.contains(&p.to_string())),
                _ => {}
            }
            Err("not on a Mac".into())
        }
    }

    /// Gate a053465, close-teams-not-open-low-power-macos@hi-close: `"name": "[\"Teams\"]"` answered `["Teams"] is not open.`
    #[test]
    fn a_name_sent_as_a_json_list_is_that_list() {
        assert_eq!(wanted(&json!({"name": "[\"Teams\"]"})), ["Teams"]);
        assert_eq!(wanted(&json!({"names": ["[\"Microsoft Teams\", \"Teams\"]"], "name": "teams"})), ["Microsoft Teams", "Teams"]);
        assert_eq!(wanted(&json!({"name": "[Teams]"})), ["[Teams]"]);
    }

    /// Issue #10: several apps in one call, one question, each closed and checked, every name in the result.
    #[test]
    fn close_app_closes_several_apps_after_one_question() {
        let z = std::time::Duration::ZERO;
        let mut m = mac(&[(30, "Notes"), (31, "Passwords"), (32, "Preview")]);
        let r = close_app(&json!({"names": ["notes", "passwords"]}), &mut m, z);
        assert_eq!(r["needs_user"]["prompt"], "Close Notes and Passwords? Unsaved work in them may be lost.");
        assert_eq!(autoheal_core::i18n::tr("Close Notes and Passwords? Unsaved work in them may be lost.", "de"), "Notes und Passwords schließen? Nicht gespeicherte Arbeit darin kann verloren gehen.");
        assert_eq!(r["needs_user"]["offer"]["args"], json!({"names": ["Notes", "Passwords"]}));
        let r = close_app(&json!({"names": ["Notes", "Passwords", "preview"], "stuck": false}), &mut m, z);
        let q = "Close 3 apps: Notes, Passwords, Preview? Unsaved work in them may be lost.";
        assert_eq!(r["needs_user"]["prompt"], q);
        assert_eq!(autoheal_core::i18n::tr(q, "ru"), "Закрыть 3 приложения: Notes, Passwords, Preview? Несохранённая работа в них может быть потеряна.");
        assert_eq!(close_app(&json!({"names": ["Notes", "Passwords"], "stuck": true}), &mut m, z)["needs_user"]["prompt"], "Force quit Notes and Passwords? Unsaved work in them will be lost.");
        let long: Vec<String> = (0..6).map(|i| format!("A Very Long Application Name {i}")).collect();
        assert_eq!(close_question(&long, false), "Close 6 apps? Unsaved work in them may be lost.", "too long for one line: the count only");

        let r = close_app(&json!({"names": ["Notes", "Passwords"], "agreed": true}), &mut m, z);
        assert_eq!((r["outcome"].as_str(), r["summary"].as_str()), (Some("applied"), Some("Notes and Passwords are closed.")));
        assert_eq!(m(&["@list".into()]).unwrap().lines().count(), 1, "only Preview is left open");

        // A system part and an app that isn't open: asked about Preview alone, both named, never closed.
        let r = close_app(&json!({"names": ["Finder", "Preview", "Pages"]}), &mut m, z);
        assert_eq!(r["needs_user"]["prompt"], "Close Preview? Unsaved work in it may be lost.");
        assert_eq!(r["details"], "Autoheal never closes Finder. Pages is not open.");
        assert_eq!(autoheal_core::i18n::tr("Autoheal never closes Finder. Pages is not open.", "it"), "Autoheal non chiude mai Finder. Pages non è aperto.");
        let offer = r["needs_user"]["offer"]["args"].clone();
        assert_eq!(offer, json!({"name": "Preview", "skipped": ["Finder", "Pages"]}));
        let mut yes = offer.clone();
        yes["agreed"] = json!(true);
        let r = close_app(&yes, &mut m, z);
        assert_eq!(r["summary"], "Preview is closed. Pages was not open. Autoheal never closes Finder.");
        assert_eq!(r["outcome"], "applied");

        // Closed by the user meanwhile; nothing named is lost.
        let r = close_app(&json!({"names": ["Notes", "Passwords"], "agreed": true}), &mut mac(&[(30, "Notes")]), z);
        assert_eq!(r["summary"], "Notes is closed. Passwords was not open.");
        assert_eq!(autoheal_core::i18n::tr("Notes is closed. Passwords was not open.", "de"), "Notes ist geschlossen. Passwords war nicht geöffnet.");
        // Nothing it may close: says why for each, asks nothing.
        let r = close_app(&json!({"names": ["Finder", "Pages"]}), &mut mac(&[]), z);
        assert_eq!((r["outcome"].as_str(), r["summary"].as_str()), (Some("refused"), Some("Finder is part of the system: Autoheal never closes it. No open app called Pages was found.")));
        // An ambiguous name: ask which one first, then everything again in one call.
        let r = close_app(&json!({"names": ["Notes", "paint"]}), &mut mac(&[(30, "Notes"), (31, "Paint S"), (32, "Paintbrush")]), z);
        assert_eq!(r["outcome"], "refused");
        assert!(r["summary"].as_str().unwrap().contains("Ask the user which one") && r["summary"].as_str().unwrap().ends_with("Call close_app again with every app the user named."), "{r}");
        // One won't quit, one won't even die: per app.
        let mut stubborn = |a: &[String]| -> Result<String, String> {
            Ok(if a[0] == "@list" { "40\tnotepad\tNotepad\t\n41\tmspaint\tPaint\t\n" } else { "" }.to_string())
        };
        let r = close_app(&json!({"names": ["Notepad", "Paint"], "agreed": true}), &mut stubborn, z);
        assert_eq!((r["outcome"].as_str(), r["summary"].as_str(), r["verified"].as_bool()), (Some("failed"), Some("Autoheal could not close Notepad and Paint."), Some(false)));
    }

    #[test]
    fn windows_hung_check() {
        let s = hung_script(&["11".into(), "x;rm".into(), "12".into()]);
        assert!(s.contains("[uint32[]]@(11,12)") && s.contains("IsHungAppWindow"), "{s}");
        assert!(s.lines().any(|l| l == "Add-Type @'") && s.lines().any(|l| l == "'@"), "here-string markers alone on their lines");
        assert_eq!(hung_answer(Some(1)), Ok("hung".into()));
        assert_eq!(hung_answer(Some(0)), Ok(String::new()));
        assert!(hung_answer(Some(2)).is_err() && hung_answer(None).is_err());
    }

    #[test]
    fn names_are_validated_before_any_argv() {
        for (m, ok, bad) in [
            (Manager::Apt, &["firefox", "libc6:amd64", "g++", "snapd"][..], &["-y", "Firefox", "a", "fire fox", "x;rm", "../x"][..]),
            (Manager::Snap, &["firefox", "code", "vlc", "gnome-42-2204"][..], &["-firefox", "fire--fox", "123", "Firefox", "a"][..]),
            (Manager::Flatpak, &["org.mozilla.firefox", "com.spotify.Client", "org.gnome.Platform-x"][..], &["firefox", "org.mozilla", "-org.x.y", "org.1x.y", "org/x/y"][..]),
            (Manager::Brew, &["wget", "python@3.12", "google-chrome"][..], &["-v", "user/tap/x", "Wget", ""][..]),
        ] {
            for n in ok {
                assert!(valid_name(m, n), "{m:?} {n}");
            }
            for n in bad {
                assert!(!valid_name(m, n), "{m:?} {n}");
            }
        }
        assert_eq!(valid_unit("cups"), Ok("cups.service".into()));
        assert_eq!(valid_unit("getty@tty1.service").is_err(), true);
        for u in ["gdm3", "ssh", "dbus.service", "systemd-resolved", "autoheal", "-x", "a b", "cups.socket", "x;y"] {
            assert!(valid_unit(u).is_err(), "{u}");
        }
        assert!(valid_winget_id("Mozilla.Firefox") && valid_winget_id("Microsoft.VisualStudioCode"));
        for id in ["firefox", "-Mozilla.Firefox", "Mozilla Firefox.x", "a/b.c", "a..b"] {
            assert!(!valid_winget_id(id), "{id}");
        }
    }

    #[test]
    fn tool_output_parsers() {
        assert_eq!(dpkg_installed("ii |128.0+build1-0ubuntu0.22.04.1\n"), Some("128.0+build1-0ubuntu0.22.04.1".into()));
        assert_eq!(dpkg_installed("iHR|1.2\n"), Some("1.2".into()), "a broken install is what a reinstall repairs");
        assert_eq!(dpkg_installed("un |\n"), None);
        assert_eq!(dpkg_installed("rc |1.0\n"), None, "removed, only settings left");
        let policy = "firefox:\n  Installed: 1:1snap1-0ubuntu2\n  Candidate: 1:1snap1-0ubuntu2\n  Version table:\n *** 1:1snap1-0ubuntu2 500\n        500 http://archive.ubuntu.com/ubuntu jammy/main amd64 Packages\n        100 /var/lib/dpkg/status\n";
        assert!(apt_downloadable(policy, "1:1snap1-0ubuntu2"));
        let gone = "x:\n  Installed: 1.0\n  Candidate: 1.1\n  Version table:\n     1.1 500\n        500 http://archive.ubuntu.com/ubuntu jammy-updates/main amd64 Packages\n *** 1.0 100\n        100 /var/lib/dpkg/status\n";
        assert!(!apt_downloadable(gone, "1.0") && apt_downloadable(gone, "1.1"));
        let list = "Name     Version  Rev   Tracking         Publisher  Notes\nfirefox  133.0    5361  latest/stable    mozilla**  -\n";
        assert_eq!(snap_installed(list, "firefox"), Some(("5361".into(), "latest/stable".into())));
        assert_eq!(snap_installed(list, "code"), None);
        assert_eq!(snap_snapshot("Set  Snap     Age  Version  Rev   Size  Notes\n3    firefox  2m   133.0    5361  300MB auto\n7    firefox  1s   133.0    5361  300MB auto\n8    code     1s   1.0      1     1MB  auto\n", "firefox"), Some("7".into()));
        assert!(snap_confine_ok("4755 root", "") && snap_confine_ok("755 root", "/usr/lib/snapd/snap-confine cap_sys_admin,cap_dac_override=p"));
        assert!(!snap_confine_ok("755 root", "") && !snap_confine_ok("4755 nobody", ""));
        assert_eq!(app_name("firefox"), "Firefox");
        assert_eq!(app_name("org.mozilla.firefox"), "Firefox");
        assert_eq!(app_name("Mozilla.Firefox"), "Firefox");
    }

    /// Canned output by argv prefix; every argv run is recorded.
    fn fake<'a>(out: &'a [(&'a str, Result<&'a str, &'a str>)], ran: &'a mut Vec<String>) -> impl FnMut(&[String]) -> Result<String, String> + 'a {
        move |a: &[String]| {
            let line = a.join(" ");
            ran.push(line.clone());
            out.iter().find(|(p, _)| line.starts_with(p)).map(|(_, r)| r.map(String::from).map_err(String::from)).unwrap_or(Err("not found".into()))
        }
    }

    #[test]
    fn reinstall_plans_and_their_questions() {
        let mut ran = vec![];
        let snap_ok = [("snap list firefox", Ok("Name Version Rev Tracking Publisher Notes\nfirefox 133.0 5361 latest/stable mozilla** -\n")), ("stat -c", Ok("4755 root")), ("getcap", Ok(""))];
        let p = plan_linux_reinstall(Manager::Snap, "firefox", None, &mut fake(&snap_ok, &mut ran)).unwrap();
        assert_eq!(p.steps, [argv(&["snap", "info", "firefox"]), argv(&["snap", "remove", "firefox"]), argv(&["snap", "install", "firefox", "--channel=latest/stable"]), argv(&["@snap-restore", "firefox"])]);
        assert_eq!(question(&p), "Firefox is damaged. Reinstall it? A few minutes, needs the internet, can't be undone.");
        assert!(details(&p).contains("bookmarks"));
        // snap-confine lost its permission: snapd is reinstalled, the app and its data stay.
        let mut ran = vec![];
        let broken = [("snap list firefox", Ok("Name Version Rev Tracking Publisher Notes\nfirefox 133.0 5361 latest/stable mozilla** -\n")), ("stat -c", Ok("755 root")), ("getcap", Ok("")), ("dpkg-query -W -f=${db:Status-Abbrev}|${Version}\n snapd", Ok("ii |2.66\n"))];
        let p = plan_linux_reinstall(Manager::Snap, "firefox", None, &mut fake(&broken, &mut ran)).unwrap();
        assert_eq!(p.steps, [apt_get(&["install", "--reinstall", "snapd"])]);
        assert_eq!((p.undo.clone(), p.verify_as_user.clone()), (Undo::NotNeeded, Some(argv(&["/snap/bin/firefox", "--version"]))));
        assert_eq!(question(&p), "Firefox is damaged. Reinstall it? About a minute, needs the internet.");
        assert!(ran.iter().all(|r| !r.contains("remove")), "only reads before the yes: {ran:?}");
        // apt: the same version when it can still be downloaded; otherwise the newest, and no undo.
        let mut ran = vec![];
        let apt = [("dpkg-query", Ok("ii |1.0\n")), ("apt-cache policy", Ok("x:\n  Version table:\n *** 1.0 500\n        500 http://archive.ubuntu.com/ubuntu jammy/main amd64 Packages\n"))];
        let p = plan_linux_reinstall(Manager::Apt, "vlc", None, &mut fake(&apt, &mut ran)).unwrap();
        assert_eq!(p.steps[0].last().unwrap(), "vlc=1.0");
        assert_eq!(p.undo, Undo::NotNeeded);
        // Unknown or invalid names are refused before anything runs, an uninstalled one after a read.
        let mut ran = vec![];
        assert!(plan_linux_reinstall(Manager::Apt, "x; rm -rf /", None, &mut fake(&[], &mut ran)).is_err());
        assert!(ran.is_empty());
        let none = [("dpkg-query", Ok("un |\n"))];
        assert!(plan_linux_reinstall(Manager::Apt, "notinstalled", None, &mut fake(&none, &mut ran)).unwrap_err().contains("not installed"));
        assert!(plan_linux_reinstall(Manager::Snap, "notinstalled", None, &mut fake(&[], &mut ran)).unwrap_err().contains("not installed"));
        // flatpak: undo goes back to the commit installed before.
        let mut ran = vec![];
        let fp = [("flatpak info --system -c", Ok("abc123\n")), ("flatpak info --system -o", Ok("flathub\n"))];
        let p = plan_linux_reinstall(Manager::Flatpak, "org.mozilla.firefox", None, &mut fake(&fp, &mut ran)).unwrap();
        assert_eq!(p.undo, Undo::Cmds(vec![argv(&["flatpak", "update", "--system", "-y", "--noninteractive", "--commit=abc123", "org.mozilla.firefox"])]));
    }

    /// After the yes: the steps run in order, the snapshot comes back, and the check decides the line.
    #[test]
    fn apply_runs_the_steps_then_checks() {
        let mut ran = vec![];
        let out = [("snap list firefox", Ok("Name Version Rev Tracking Publisher Notes\nfirefox 133.0 5361 latest/stable mozilla** -\n")), ("stat -c", Ok("4755 root")), ("getcap", Ok("")), ("snap info", Ok("")), ("snap remove", Ok("")), ("snap install", Ok("")), ("snap saved", Ok("Set Snap Age Version Rev Size Notes\n12 firefox 1s 133.0 5361 3MB auto\n")), ("snap restore", Ok(""))];
        let p = plan("reinstall_package", &json!({"manager": "snap", "name": "firefox"}), &mut fake(&out, &mut ran)).unwrap();
        let mut ran = vec![];
        let mut user = vec![];
        let starts = [("/snap/bin/firefox --version", Ok("Mozilla Firefox 133.0"))];
        let d = apply(&p, &mut fake(&out, &mut ran), &mut fake(&starts, &mut user));
        assert_eq!((d.ok, d.verified, d.summary.as_str()), (true, Some(true), "Firefox works again."));
        assert_eq!(ran, ["snap info firefox", "snap remove firefox", "snap install firefox --channel=latest/stable", "snap saved", "snap restore 12 firefox"]);
        let mut user = vec![];
        let d = apply(&p, &mut fake(&out, &mut vec![]), &mut fake(&[], &mut user));
        assert_eq!((d.ok, d.summary.as_str()), (false, "Autoheal repaired Firefox, but it still doesn't work."));
        // The store doesn't answer: nothing is removed.
        let mut ran = vec![];
        let offline = [("snap info", Err("cannot reach the store"))];
        let d = apply(&p, &mut fake(&offline, &mut ran), &mut fake(&[], &mut vec![]));
        assert_eq!((d.ok, ran.len()), (false, 1));
        assert!(plan("reinstall_package", &json!({"manager": "yum", "name": "x"}), &mut fake(&[], &mut vec![])).is_err());
    }

    /// The one-line question reads whole in every language Autoheal speaks.
    #[test]
    fn questions_come_out_translated() {
        let tr = autoheal_core::i18n::tr;
        let q = "Firefox is damaged. Reinstall it? About a minute, needs the internet.";
        assert_eq!(tr(q, "it"), "Firefox è danneggiato. Lo reinstallo? Circa un minuto, serve internet.");
        assert_eq!(tr(q, "de"), "Firefox ist beschädigt. Neu installieren? Etwa eine Minute, braucht Internet.");
        assert_eq!(tr(q, "ru"), "Firefox повреждён. Переустановить? Около минуты, нужен интернет.");
        assert_eq!(tr("The \"cups\" service is stuck. Restart it? A few seconds, no internet needed.", "it"), "Il servizio \"cups\" è bloccato. Lo riavvio? Qualche secondo, internet non serve.");
        assert_eq!(tr("Firefox works again.", "de"), "Firefox funktioniert wieder.");
    }

    #[test]
    fn service_package_system_winget_and_brew_plans() {
        let mut ran = vec![];
        let st = [("systemctl show", Ok("LoadState=loaded\nActiveState=failed\nSubState=failed\n"))];
        let p = plan_restart("cups", &mut fake(&st, &mut ran)).unwrap();
        assert_eq!(p.steps, [argv(&["systemctl", "restart", "cups.service"])]);
        assert_eq!(question(&p), "The \"cups\" service is stuck. Restart it? A few seconds, no internet needed.");
        let none = [("systemctl show", Ok("LoadState=not-found\n"))];
        assert!(plan_restart("nope", &mut fake(&none, &mut ran)).is_err());
        let clean = [("dpkg --audit", Ok("")), ("apt-get -q check", Ok(""))];
        assert!(plan_package_system(&mut fake(&clean, &mut ran)).is_err(), "nothing to repair");
        let half = [("dpkg --audit", Ok("The following packages are only half configured")), ("apt-get -q check", Ok(""))];
        let p = plan_package_system(&mut fake(&half, &mut ran)).unwrap();
        assert_eq!(p.steps[0], argv(&["dpkg", "--configure", "-a"]));
        assert_eq!(p.steps[1][p.steps[1].len() - 2..], argv(&["-f", "install"]));
        let w = plan_repair_app("Mozilla.Firefox", true).unwrap();
        assert_eq!(w.steps[0], argv(&["winget", "repair", "--id", "Mozilla.Firefox", "--exact", "--accept-source-agreements", "--disable-interactivity", "--silent", "--accept-package-agreements"]));
        assert!(plan_repair_app("Mozilla.Firefox", false).is_err() && plan_repair_app("--force", true).is_err());
        // The forced reinstall runs only when the app has no repair of its own.
        let mut ran = vec![];
        let ok = [("winget repair", Ok(""))];
        run_steps(&w, &mut fake(&ok, &mut ran)).unwrap();
        assert_eq!(ran.len(), 1);
        let mut ran = vec![];
        let no_repair = [("winget repair", Err("0x8A15007C")), ("winget upgrade", Ok(""))];
        run_steps(&w, &mut fake(&no_repair, &mut ran)).unwrap();
        assert!(ran[1].starts_with("winget upgrade --id Mozilla.Firefox --exact") && ran[1].ends_with("--force"), "{ran:?}");
        let mut ran = vec![];
        assert!(run_steps(&w, &mut fake(&[("winget repair", Err("x")), ("winget upgrade", Err("y"))], &mut ran)).is_err());
        assert_eq!(question(&plan_system_files()), "Some Windows system files may be damaged. Repair them? Up to an hour, needs the internet, can't be undone.");
        let b = plan_brew("wget", "wget 1.24.5\n", false).unwrap();
        assert_eq!(b.steps, [argv(&["@brew", "reinstall", "--formula", "wget"])]);
        assert!(plan_brew("wget", "", false).is_err());
    }
}
