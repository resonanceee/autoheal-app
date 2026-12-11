//! macOS probes/fixes. Data comes from SystemConfiguration, CoreWLAN, CoreAudio, libcups and sysctl;
//! the few tools used run with LC_ALL=C and only their stable, unlocalized output (or exit code) is read.
//! Fixes need root (the future launchd daemon, or `sudo autoheal fix --local`).

pub mod audio;
pub mod battery;
pub mod bluetooth;
pub mod browser;
pub mod camera;
pub mod categories;
pub mod dispatch;
pub mod display;
pub mod driver;
pub mod fixes;
pub mod keyboard;
pub mod net;
pub mod pointer;
pub mod printer;
pub mod probes;
pub mod read;
pub mod sc;
pub mod session;
pub mod slow;
pub mod tcc;
pub mod wifi;

use crate::engine::{Engine, Host, Rules};
use crate::journal::{EntryStatus, Journal, Undo};
use serde_json::Value;
use std::collections::HashMap;
use std::net::Ipv4Addr;
use std::process::Command;

pub const RULES: &str = include_str!("../../../../rules/macos/internet.toml");

/// Runs a tool in the C locale. Ok(stdout) on exit 0, Err(stderr or exit code) otherwise (evidence only).
pub fn run(prog: &str, args: &[&str]) -> Result<String, String> {
    let out = Command::new(prog).args(args).env("LC_ALL", "C").env("LANG", "C").output().map_err(|e| format!("{prog}: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        let err: String = String::from_utf8_lossy(&out.stderr).trim().chars().take(300).collect();
        Err(if err.is_empty() { format!("{prog} exit {:?}", out.status.code()) } else { err })
    }
}

/// argv lists, run in order (journal undo records).
pub fn run_all(cmds: &[Vec<String>]) -> Result<(), String> {
    for c in cmds {
        let (prog, args) = c.split_first().ok_or("empty command")?;
        run(prog, &args.iter().map(String::as_str).collect::<Vec<_>>())?;
    }
    Ok(())
}

pub fn argv(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|s| s.to_string()).collect()
}

pub fn is_root() -> bool {
    unsafe { libc::geteuid() == 0 }
}

/// The Wi-Fi interface and the network service (Network settings entry) on it.
#[derive(Debug, Clone)]
pub struct Wifi {
    pub name: String,
    pub service: Option<sc::Service>,
}

pub struct Ctx {
    /// `--iface`: only this interface is probed or modified.
    pub iface: Option<String>,
    pub answers: HashMap<String, String>,
    pub wifi: Option<Wifi>,
    pub ip: Option<Ipv4Addr>,
    pub gateway: Option<Ipv4Addr>,
    pub resolved: Option<Ipv4Addr>,
    /// SSID the association fixes act on, chosen by the probe.
    pub target: Option<String>,
    pub bad: Value,
    /// What the speed check measured in this run (`speed::ASK`): the router check judges the WiFi by it.
    pub speed: Option<crate::speed::Speed>,
}

impl Ctx {
    pub fn new(iface: Option<String>, answers: HashMap<String, String>) -> Self {
        Ctx { iface, answers, wifi: None, ip: None, gateway: None, resolved: None, target: None, bad: Value::Null, speed: None }
    }

    /// Re-reads the Wi-Fi interface and its service; called at the start of every diagnose round.
    pub fn refresh(&mut self) {
        self.wifi = wifi::info(self.iface.as_deref()).map(|i| Wifi { service: sc::service_for(&i.name), name: i.name });
        self.ip = None;
        self.gateway = None;
        self.resolved = None;
        self.target = None;
        self.bad = Value::Null;
    }

    /// The Wi-Fi interface, only if CoreWLAN knows it as one: keeps every fix off Ethernet.
    pub fn wifi(&self) -> Result<&Wifi, String> {
        self.wifi.as_ref().ok_or_else(|| "Wi-Fi interface not found".into())
    }

    pub fn service(&self) -> Result<&sc::Service, String> {
        self.wifi()?.service.as_ref().ok_or_else(|| "Wi-Fi has no network service".into())
    }

    /// Probe sockets leave through Wi-Fi from its own address.
    pub fn via(&self) -> Option<net::Via> {
        Some(net::Via { ifindex: net::ifindex(&self.wifi.as_ref()?.name)?, src: self.ip? })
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
            Undo::Exec { cmds } => run_all(cmds),
            Undo::File { path, backup } => std::fs::copy(backup, path).map(|_| ()).map_err(|e| e.to_string()),
            Undo::Radio { iface, on } => wifi::set_power(iface, *on),
            Undo::Audio { endpoint, muted, volume } => audio::set_endpoint(endpoint, *muted, *volume),
            Undo::Browser { exe, saved } => browser::undo(exe, saved),
            Undo::UserFile { user, path } => crate::recover_unix::undo_copy(user, path),
            Undo::UserTree { user, path, files, dirs } => crate::recover_unix::undo_tree(user, path, files, dirs),
            Undo::Ps { .. } | Undo::WlanProfile { .. } | Undo::Driver { .. } => Err("not a macOS undo record".into()),
            Undo::Ui { .. } => Err("a setting changed in an app is put back through Autoheal's window".into()),
        }
    }
}

pub fn engine(rules: &Rules) -> Engine<'_, Ctx> {
    Engine { rules, probes: probes::PROBES, fixes: fixes::FIXES }
}

pub fn rules() -> Rules {
    let r = Rules::parse(RULES).expect("rules/macos/internet.toml is embedded and tested");
    r.check(fixes::FIXES).expect("rules reference registered fixes");
    r
}

/// One diagnose (`fix=false`) or diagnose+fix run; the report is saved for `report`/history.
pub fn run_internet(fix: bool, iface: Option<String>, answers: HashMap<String, String>, progress: crate::engine::Progress) -> crate::Report {
    let rules = rules();
    let eng = engine(&rules);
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

pub use crate::net::online;

/// The service's watcher: a fix run only when the diagnosis finds a cause (None: nothing to fix after all).
pub fn auto_heal(iface: Option<String>) -> Option<crate::Report> {
    let rules = rules();
    let eng = engine(&rules);
    let mut ctx = Ctx::new(iface.clone(), HashMap::new());
    // A state the user may have chosen (Wi-Fi switched off, DNS servers or a proxy they set) is only flagged, never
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
    let mut j = Journal::load(crate::data_dir().join("journal"), run_id).map_err(|_| "That repair made no changes that can be undone.".to_string())?;
    let mut ctx = Ctx::new(None, HashMap::new());
    let mut errors = vec![];
    for e in j.undoable() {
        match ctx.undo(&e.undo) {
            Ok(()) => j.mark(&e.journal_id, EntryStatus::RolledBack),
            Err(err) => errors.push(format!("{}: {err}", e.journal_id)),
        }
    }
    let dir = crate::reports_dir();
    let saved = crate::load_report(&dir, run_id).ok();
    let mut r = saved.clone().unwrap_or_else(|| {
        let mut r = crate::failed_report("internet", "Undid the changes of this run.");
        r.run_id = run_id.into();
        r.actions = j.entries.iter().map(|e| crate::Action { fix: e.fix.clone(), status: crate::ActionStatus::Applied, journal_id: Some(e.journal_id.clone()), summary: String::new() }).collect();
        r
    });
    for a in &mut r.actions {
        if j.entries.iter().any(|e| Some(&e.journal_id) == a.journal_id.as_ref() && e.status == EntryStatus::RolledBack) {
            a.status = crate::ActionStatus::RolledBack;
        }
    }
    if !errors.is_empty() {
        r.summary = format!("{} Autoheal put back what it could, but some changes could not be undone.", r.summary);
    }
    if saved.is_some() {
        let _ = crate::save_report(&dir, &r);
    }
    Ok(r)
}

#[cfg(test)]
mod tests {
    #[test]
    fn rules_reference_real_fixes() {
        super::rules();
    }

    /// `auto_heal` only flags these (never switches Wi-Fi back on in the background): the user may have turned it off.
    #[test]
    fn wifi_off_states_are_maybe_deliberate() {
        let r = super::rules();
        for id in ["wlan.radio_off", "adapter.disabled"] {
            assert!(r.find(id).unwrap().maybe_deliberate, "{id}");
        }
        assert!(r.find("proxy.dead").unwrap().maybe_deliberate, "a proxy is always set by someone");
        let dns = r.find("dns.unreachable").unwrap();
        assert!(!dns.maybe_deliberate && dns.filled(&serde_json::json!({"manual": true})).maybe_deliberate, "only servers typed in");
        assert!(!dns.filled(&serde_json::json!({"manual": false})).maybe_deliberate);
    }

    #[test]
    fn run_reports_exit_status() {
        assert_eq!(super::run("/bin/echo", &["hi"]).unwrap(), "hi\n");
        assert!(super::run("/usr/bin/false", &[]).is_err());
        assert!(super::run_all(&[super::argv(&["/usr/bin/true"]), super::argv(&["/usr/bin/false"])]).is_err());
    }
}
