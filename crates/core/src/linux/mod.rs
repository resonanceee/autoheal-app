//! Linux probes/fixes. Data comes from sysfs, procfs, `ip -j` (JSON), `nmcli -t` (terse, fixed fields),
//! `systemctl show` / `loginctl show-*` (Key=Value) and `nft -j`, every tool run with LC_ALL=C: never localized text.
//! Internet: `probes.rs` + `fixes.rs` (NetworkManager gets the full fix set; other managers the generic fixes).
//! Every other category: one module each, listed in `categories.rs` (how to add one: docs/DESIGN.md).
//! The user at the screen (their programs, settings, Trash): `session.rs`.

pub mod audio;
pub mod battery;
pub mod bluetooth;
pub mod browser;
pub mod camera;
pub mod categories;
pub mod display;
pub mod driver;
pub mod fixes;
pub mod keyboard;
pub mod pointer;
pub mod printer;
pub mod probes;
pub mod session;
pub mod slow;

use crate::engine::{Engine, Host, Progress, Rules};
use crate::journal::{Journal, Undo};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::Duration;

pub const RULES: &str = include_str!("../../../../rules/linux/internet.toml");

/// Runs argv: Ok(stdout) on exit 0, Err("exit N: stderr") otherwise. Swapped for a fake in tests.
pub type Exec = Box<dyn FnMut(&[&str]) -> Result<String, String>>;

pub fn exec(argv: &[&str]) -> Result<String, String> {
    let out = Command::new(argv[0])
        .args(&argv[1..])
        .env("LC_ALL", "C")
        // sudo and non-login shells may lack the sbin directories (ip, nft, iptables, modprobe).
        .env("PATH", "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin")
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("{}: {e}", argv[0]))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        let err: String = String::from_utf8_lossy(&out.stderr).trim().chars().take(300).collect();
        Err(format!("exit {}: {err}", out.status.code().unwrap_or(-1)))
    }
}

/// Effective uid 0 (owner of /proc/self is the process's effective uid).
pub fn is_root() -> bool {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata("/proc/self").is_ok_and(|m| m.uid() == 0)
}

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub enum Manager {
    NetworkManager,
    Networkd,
    #[default]
    Other,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Net {
    pub ssid: String,
    pub secured: bool,
}

pub struct Ctx {
    /// `--iface`: only this interface is probed or modified.
    pub iface: Option<String>,
    pub answers: HashMap<String, String>,
    /// Filesystem root for /sys, /etc reads and writes ("/"; a temp tree in tests).
    pub root: PathBuf,
    /// Where backups go (data_dir).
    pub data: PathBuf,
    pub admin: bool,
    /// Wait between checks while DHCP or a service settles.
    pub settle: Duration,
    pub exec: Exec,
    // Filled by the probes each round.
    pub dev: Option<String>,
    pub wireless: bool,
    pub manager: Manager,
    /// NetworkManager connection profile the fixes act on.
    pub conn: Option<String>,
    pub target: Option<Net>,
    pub ip: Option<Ipv4Addr>,
    pub gateway: Option<Ipv4Addr>,
    pub resolved: Option<Ipv4Addr>,
    /// What a probe found that its rule's fixes act on (any category).
    pub bad: Value,
    /// The user at the screen, looked up once per run (`Ctx::session`).
    pub session: Option<Option<session::Session>>,
    /// What the speed check measured in this run (`speed::ASK`): the router check judges the WiFi by it.
    pub speed: Option<crate::speed::Speed>,
}

impl Ctx {
    pub fn new(iface: Option<String>, answers: HashMap<String, String>) -> Self {
        Ctx {
            iface,
            answers,
            root: "/".into(),
            data: crate::data_dir(),
            admin: is_root(),
            settle: Duration::from_secs(2),
            exec: Box::new(exec),
            dev: None,
            wireless: false,
            manager: Manager::Other,
            conn: None,
            target: None,
            ip: None,
            gateway: None,
            resolved: None,
            bad: Value::Null,
            session: None,
            speed: None,
        }
    }

    /// The active graphical session on seat0 (looked up once per run): whose programs, settings and Trash count.
    pub fn session(&mut self) -> Option<session::Session> {
        if self.session.is_none() {
            self.session = Some(session::active(self));
        }
        self.session.clone().flatten()
    }

    pub fn run(&mut self, argv: &[&str]) -> Result<String, String> {
        if std::env::var_os("AUTOHEAL_DEBUG").is_some() {
            eprintln!("$ {}", argv.join(" "));
        }
        (self.exec)(argv)
    }

    /// stdout of a command that prints JSON (`ip -j`, `nft -j`); Null when it fails.
    pub fn json(&mut self, argv: &[&str]) -> Value {
        self.run(argv).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }

    pub fn path(&self, p: &str) -> PathBuf {
        self.root.join(p.trim_start_matches('/'))
    }

    pub fn read(&self, p: &str) -> String {
        std::fs::read_to_string(self.path(p)).unwrap_or_default().trim_end().to_string()
    }

    pub fn sleep(&self, times: u32) {
        std::thread::sleep(self.settle * times);
    }

    /// Picks the interface and resets per-round state; called by the first probe.
    pub fn refresh(&mut self) {
        self.dev = self.iface.clone().or_else(|| self.pick_dev());
        self.wireless = self.dev.as_ref().is_some_and(|d| self.path(&format!("/sys/class/net/{d}/wireless")).exists() || self.path(&format!("/sys/class/net/{d}/phy80211")).exists());
        self.manager = Manager::Other;
        self.conn = None;
        self.target = None;
        self.ip = None;
        self.gateway = None;
        self.resolved = None;
        self.bad = Value::Null;
    }

    /// The physical interface carrying the default route (lowest metric), else the first WiFi
    /// interface, else the first physical one. Bridges, VPNs and containers have no `device` link.
    fn pick_dev(&mut self) -> Option<String> {
        let physical = |c: &Ctx, d: &str| c.path(&format!("/sys/class/net/{d}/device")).exists();
        let routes = self.json(&["ip", "-j", "-4", "route", "show", "default"]);
        let mut defaults: Vec<(u64, String)> =
            routes.as_array().into_iter().flatten().filter_map(|r| Some((r["metric"].as_u64().unwrap_or(0), r["dev"].as_str()?.to_string()))).collect();
        defaults.sort();
        if let Some((_, d)) = defaults.into_iter().find(|(_, d)| physical(self, d)) {
            return Some(d);
        }
        let mut names: Vec<String> = std::fs::read_dir(self.path("/sys/class/net")).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        let wifi = names.iter().find(|d| physical(self, d) && self.path(&format!("/sys/class/net/{d}/wireless")).exists());
        wifi.or_else(|| names.iter().find(|d| physical(self, d))).cloned()
    }
}

impl Host for Ctx {
    fn answer(&self, kind: &str) -> Option<String> {
        self.answers.get(kind).cloned()
    }
    fn answering(&self) -> bool {
        // The speed request is no answer to a question.
        self.answers.keys().any(|k| k != crate::speed::ASK)
    }
    fn undo(&mut self, undo: &Undo) -> Result<(), String> {
        match undo {
            Undo::Exec { cmds } => {
                for c in cmds {
                    let argv: Vec<&str> = c.iter().map(String::as_str).collect();
                    self.run(&argv)?;
                }
                Ok(())
            }
            Undo::File { path, backup } => std::fs::copy(backup, path).map(|_| ()).map_err(|e| e.to_string()),
            Undo::Browser { exe, saved } => browser::undo(self, exe, saved),
            Undo::UserFile { user, path } => crate::recover_unix::undo_copy(user, path),
            Undo::UserTree { user, path, files, dirs } => crate::recover_unix::undo_tree(user, path, files, dirs),
            Undo::Trash { user, items } => crate::trash::undo(user, items),
            _ => Err("not a Linux undo record".into()),
        }
    }
}

pub fn rules() -> Rules {
    let r = Rules::parse(RULES).expect("rules/linux/internet.toml is embedded and tested");
    r.check(fixes::FIXES).expect("rules reference registered fixes");
    r
}

/// One diagnose (`fix=false`) or diagnose+fix run; the report is saved for `report`/history.
pub fn run(fix: bool, iface: Option<String>, answers: HashMap<String, String>, progress: Progress) -> crate::Report {
    let rules = rules();
    let eng = Engine { rules: &rules, probes: probes::PROBES, fixes: fixes::FIXES };
    let mut ctx = Ctx::new(iface, answers);
    let run_id = crate::new_run_id();
    let r = if fix {
        let mut j = Journal::new(&run_id, Some(crate::data_dir().join("journal")));
        eng.fix(&mut ctx, &run_id, &mut j, progress)
    } else {
        eng.report_diagnosis(&mut ctx, &run_id, progress)
    };
    let _ = crate::save_report(&crate::reports_dir(), &r);
    r
}

/// The service's watcher: a fix run only when the diagnosis finds a cause (None: nothing to fix after all).
pub fn auto_heal(iface: Option<String>) -> Option<crate::Report> {
    let rules = rules();
    let eng = Engine { rules: &rules, probes: probes::PROBES, fixes: fixes::FIXES };
    let mut ctx = Ctx::new(iface.clone(), HashMap::new());
    // A state the user may have chosen (WiFi switched off, DNS servers or a proxy they set) is only flagged, never
    // changed in the background.
    if eng.cause(&mut ctx)?.maybe_deliberate {
        return Some(eng.report_diagnosis(&mut ctx, &crate::new_run_id(), &mut |_, _| {}));
    }
    // Nobody to ask in the background: a fix its re-check still flags is undone, never left for a question.
    let run_id = crate::new_run_id();
    let mut j = Journal::new(&run_id, Some(crate::data_dir().join("journal")));
    let r = eng.fix_unattended(&mut Ctx::new(iface, HashMap::new()), &run_id, &mut j, &mut |_, _| {});
    let _ = crate::save_report(&crate::reports_dir(), &r);
    Some(r)
}

/// Undo every applied change of a run, newest first; returns its report with those actions marked rolled_back.
pub fn rollback(run_id: &str) -> Result<crate::Report, String> {
    crate::engine::rollback(&mut Ctx::new(None, HashMap::new()), run_id)
}

pub use crate::net::online;

/// Requests from the service (`service.rs`) and from the CLI with `--local`.
pub fn dispatch(method: &str, p: &Value, progress: Progress) -> Result<Value, String> {
    let iface = p["iface"].as_str().map(String::from);
    let answers: HashMap<String, String> =
        p["answer"].as_object().into_iter().flatten().filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string()))).collect();
    let category = p["category"].as_str().unwrap_or("internet");
    let to_json = |r: crate::Report| serde_json::to_value(r).map_err(|e| e.to_string());
    match method {
        "report" => {
            let reports = crate::reports_dir();
            match p["run_id"].as_str() {
                Some(id) => to_json(crate::load_report(&reports, id)?),
                None => Ok(json!(crate::history(&reports, 50, |_| true))),
            }
        }
        "diagnose" | "fix" if category != "internet" && category != crate::health::CATEGORY && !categories::CATEGORIES.contains(&category) => to_json(crate::failed_report(
            category,
            "On Linux, Autoheal can't fix this kind of problem yet. Restarting the computer often helps.",
        )),
        "diagnose" if category != "internet" => to_json(categories::run(category, false, answers, progress).ok_or("unknown category")?),
        "diagnose" => to_json(run(false, iface, answers, progress)),
        "fix" | "rollback" if !is_root() => Err("Repairs need admin rights. Run the same command again with sudo in front.".into()),
        "fix" | "rollback" => {
            secure_data_dir()?;
            match method {
                "fix" if category != "internet" => to_json(categories::run(category, true, answers, progress).ok_or("unknown category")?),
                "fix" => to_json(run(true, iface, answers, progress)),
                _ => to_json(rollback(p["run_id"].as_str().ok_or("run_id missing")?)?),
            }
        }
        _ => Err(format!("unknown method {method}")),
    }
}

/// USB interfaces of class `class` (sysfs `bInterfaceClass`, hex) and subclass `sub` that no driver has taken: the
/// hardware is there, its driver isn't loaded.
pub fn usb_unbound(c: &Ctx, class: &str, sub: &str) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(c.path("/sys/bus/usb/devices"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.contains(':'))
        .filter(|n| {
            let d = format!("/sys/bus/usb/devices/{n}");
            c.read(&format!("{d}/bInterfaceClass")) == class && c.read(&format!("{d}/bInterfaceSubClass")) == sub && !c.path(&format!("{d}/driver")).exists()
        })
        .collect();
    v.sort();
    v
}

/// Loads the kernel module `module` for hardware no driver took (`usb_unbound`). Journaled: unloaded again on undo,
/// only when it wasn't loaded before.
pub fn load_module(c: &mut Ctx, j: &mut Journal, fix: &str, module: &str, what: &str) -> crate::engine::FixOutcome {
    use crate::engine::FixOutcome::*;
    if c.path(&format!("/sys/module/{module}")).exists() {
        return Skipped(format!("The {what} driver is loaded but doesn't take the hardware."));
    }
    if let Err(e) = j.record(fix, Undo::Exec { cmds: vec![vec!["modprobe".into(), "-r".into(), module.into()]] }) {
        return Failed(format!("Could not save the undo record, so nothing was changed ({e})."));
    }
    if let Err(e) = c.run(&["modprobe", module]) {
        return Failed(format!("The {what} driver could not be loaded: {e}"));
    }
    Ctx::sleep(c, 1);
    Applied(format!("Loaded the {what} driver."))
}

/// Journal undo commands run as root, so only root may write there.
pub fn secure_data_dir() -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let d = crate::data_dir();
    std::fs::create_dir_all(&d).map_err(|e| format!("{}: {e}", d.display()))?;
    std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700)).map_err(|e| format!("Could not protect {}: {e}", d.display()))
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    /// Fake machine: a temp filesystem root, canned command outputs (by joined argv), and a log of calls.
    pub struct Fake {
        pub dir: PathBuf,
        pub log: Rc<RefCell<Vec<String>>>,
        pub out: Rc<RefCell<HashMap<String, Result<String, String>>>>,
    }

    impl Fake {
        pub fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("autoheal-linux-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Fake { dir, log: Rc::default(), out: Rc::default() }
        }
        pub fn file(&self, p: &str, text: &str) -> &Self {
            let f = self.dir.join(p.trim_start_matches('/'));
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, text).unwrap();
            self
        }
        pub fn on(&self, cmd: &str, r: Result<&str, &str>) -> &Self {
            self.out.borrow_mut().insert(cmd.into(), r.map(String::from).map_err(String::from));
            self
        }
        pub fn ctx(&self) -> Ctx {
            let (log, out) = (self.log.clone(), self.out.clone());
            let mut c = Ctx::new(None, HashMap::new());
            c.root = self.dir.clone();
            c.data = self.dir.join("data");
            c.admin = true;
            c.settle = Duration::ZERO;
            c.exec = Box::new(move |argv| {
                let k = argv.join(" ");
                log.borrow_mut().push(k.clone());
                out.borrow().get(&k).cloned().unwrap_or(Err("not mocked".into()))
            });
            c
        }
        pub fn calls(&self) -> Vec<String> {
            self.log.borrow().clone()
        }
    }

    impl Drop for Fake {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn picks_physical_default_route_then_wifi() {
        let f = Fake::new("pick");
        f.file("/sys/class/net/eth0/device/x", "").file("/sys/class/net/wlan0/device/x", "").file("/sys/class/net/wlan0/wireless/x", "").file("/sys/class/net/tailscale0/x", "");
        f.on("ip -j -4 route show default", Ok(r#"[{"dst":"default","dev":"tailscale0","metric":5},{"dst":"default","gateway":"10.0.0.1","dev":"wlan0","metric":600}]"#));
        let mut c = f.ctx();
        c.refresh();
        assert_eq!((c.dev.as_deref(), c.wireless), (Some("wlan0"), true));
        f.on("ip -j -4 route show default", Ok("[]"));
        c.refresh();
        assert_eq!(c.dev.as_deref(), Some("wlan0"), "no default route: first WiFi");
        c.iface = Some("eth0".into());
        c.refresh();
        assert_eq!((c.dev.as_deref(), c.wireless), (Some("eth0"), false));
    }

    #[test]
    fn exec_undo_runs_commands_in_order() {
        let f = Fake::new("undo");
        f.on("a 1", Ok("")).on("b 2", Ok(""));
        let mut c = f.ctx();
        c.undo(&Undo::Exec { cmds: vec![vec!["a".into(), "1".into()], vec!["b".into(), "2".into()]] }).unwrap();
        assert_eq!(f.calls(), ["a 1", "b 2"]);
        assert!(c.undo(&Undo::Exec { cmds: vec![vec!["c".into()]] }).is_err());
    }

    #[test]
    fn rules_reference_real_fixes_and_probe_ids() {
        let rules = rules();
        let ids_after = |src: &str, marker: &str| -> Vec<String> {
            src.split(marker).skip(1).filter(|s| s.starts_with('"')).filter_map(|s| Some(s.split('"').nth(1)?.to_string())).collect()
        };
        let mut bad = ids_after(include_str!("probes.rs"), "Finding::bad(");
        bad.extend(crate::router::CAUSES.iter().chain(&["dns.unreachable"]).map(|s| s.to_string()));
        for id in &bad {
            assert!(rules.find(id).is_some(), "probe emits {id} but no rule handles it");
        }
        for r in &rules.rules {
            assert!(bad.contains(&r.id), "rule {} matches no probe finding", r.id);
            assert!(r.fixes.is_empty() || !r.fixed.is_empty(), "rule {} needs a `fixed` message", r.id);
            assert!(r.status == crate::Status::Failed || !r.steps.is_empty(), "rule {} ends with the user but gives no steps", r.id);
            assert!(!r.fixes.is_empty() || !r.steps.is_empty(), "rule {} can neither fix nor tell the user what to do", r.id);
        }
        // Causes that clear by themselves right after a repair (a reloaded driver has not scanned yet) are re-checked.
        // A cable port just switched on needs a few seconds to negotiate its link (seen on the Jetson's eno1).
        for id in ["link.no_carrier", "wlan.no_profile", "wlan.ssid_absent", "ip.dhcp_failed", "ip.gateway_unreachable", "dns.unreachable", "internet.unreachable"] {
            assert!(!rules.find(id).unwrap().wait.is_empty(), "{id} needs a wait line");
        }
    }
}
