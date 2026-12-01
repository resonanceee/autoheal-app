//! Category "driver" on macOS. A Mac has no driver installs to repair: Apple's own drivers come with macOS, and a
//! device maker's driver is a system extension (DriverKit, camera, network or endpoint-security extension) or, on older
//! setups, a kernel extension (kext). What goes wrong with those is approval, which only the user can give:
//! - a system extension waiting for the user's approval, or switched off (`systemextensionsctl list`; its output is
//!   not localized, and it has no machine-readable form, so only the bracketed state and the tab columns are read);
//! - a third-party kext that macOS blocked (`/var/db/SystemPolicyConfiguration/KextPolicy`, readable by root only;
//!   `allowed` 0 = not approved), counted only while the kext is still installed.
//!
//! No fixes: approving software that runs inside macOS is the user's decision by design, so the rules give steps.

use super::Ctx;
use crate::engine::{Fix, Probe};
use crate::{Finding, Layer};
use serde::Serialize;
use serde_json::json;
use std::path::Path;

pub const RULES: &str = include_str!("../../../../rules/macos/driver.toml");

pub const PROBES: &[Probe<Ctx>] = &[
    Probe { name: "system_extensions", description: "Checking that device software (system extensions) is allowed to run", run: extensions },
    Probe { name: "kernel_extensions", description: "Checking that macOS did not block a device driver", run: kexts },
];

pub const FIXES: &[Fix<Ctx>] = &[];

/// Both checks read one small listing and, as root, one small database: well under a second.
pub fn quick(c: &mut Ctx) -> Vec<Finding> {
    [extensions(c), kexts(c)].concat()
}

#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct Ext {
    pub bundle: String,
    pub name: String,
    pub state: String,
}

/// Rows of `systemextensionsctl list`: "enabled\tactive\tteamID\tbundleID (version)\tname\t[state]".
pub fn parse_extensions(out: &str) -> Vec<Ext> {
    out.lines()
        .filter_map(|l| {
            let state = l.rsplit_once('[')?.1.strip_suffix(']')?.trim().to_string();
            let cols: Vec<&str> = l.split('\t').collect();
            if cols.len() < 6 || cols[2] == "teamID" {
                return None;
            }
            let bundle = cols[3].split(" (").next()?.trim().to_string();
            let name = cols[4].trim();
            // Some extensions are just called "Extension": the bundle id says more.
            let name = if name.is_empty() || name.eq_ignore_ascii_case("extension") { bundle.clone() } else { name.to_string() };
            Some(Ext { bundle, name, state })
        })
        .collect()
}

fn extensions(_: &mut Ctx) -> Vec<Finding> {
    let l = Layer::Local;
    let list = match super::run("/usr/bin/systemextensionsctl", &["list"]) {
        Ok(o) => parse_extensions(&o),
        Err(e) => return vec![Finding::ok("driver.extensions", l, "The Mac did not list its system extensions.", json!({"checked": false, "why": e}))],
    };
    let names = |want: &str| list.iter().filter(|e| e.state == want).map(|e| e.name.clone()).collect::<Vec<_>>();
    let (waiting, off) = (names("activated waiting for user"), names("activated disabled"));
    let ev = |n: &[String]| json!({"names": n.join(", "), "extensions": list});
    if !waiting.is_empty() {
        vec![Finding::bad("driver.extension_waiting", l, &format!("Device software waits for your approval: {}.", waiting.join(", ")), ev(&waiting))]
    } else if !off.is_empty() {
        vec![Finding::bad("driver.extension_disabled", l, &format!("Device software is switched off: {}.", off.join(", ")), ev(&off))]
    } else {
        vec![Finding::ok("driver.extensions", l, "All device software (system extensions) is allowed to run.", ev(&[]))]
    }
}

/// (bundle id, developer) of kexts the user never approved; Err when the database can't be read (not root).
pub fn blocked_kexts(db: &Path) -> Result<Vec<(String, String)>, String> {
    let c = rusqlite::Connection::open_with_flags(db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX).map_err(|e| e.to_string())?;
    let mut s = c.prepare("SELECT bundle_id, IFNULL(developer_name, '') FROM kext_policy WHERE allowed = 0").map_err(|e| e.to_string())?;
    let r = s.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))).map_err(|e| e.to_string())?;
    r.collect::<Result<_, _>>().map_err(|e| e.to_string())
}

/// Bundle ids of the kexts installed in `dir` (/Library/Extensions).
pub fn installed_kexts(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path().join("Contents/Info.plist"))
        .filter(|p| p.is_file())
        .filter_map(|p| super::run("/usr/bin/plutil", &["-extract", "CFBundleIdentifier", "raw", "-o", "-", &p.to_string_lossy()]).ok())
        .map(|s| s.trim().to_string())
        .collect();
    v.sort();
    v
}

fn kexts(_: &mut Ctx) -> Vec<Finding> {
    let l = Layer::Local;
    let blocked = match blocked_kexts(Path::new("/var/db/SystemPolicyConfiguration/KextPolicy")) {
        Ok(b) => b,
        Err(e) => return vec![Finding::ok("driver.kexts", l, "Only an administrator can see whether the Mac blocked a driver.", json!({"checked": false, "why": e}))],
    };
    let installed = installed_kexts(Path::new("/Library/Extensions"));
    let mut names: Vec<String> = blocked.iter().filter(|(b, _)| installed.contains(b)).map(|(b, d)| if d.is_empty() { b.clone() } else { d.clone() }).collect();
    names.dedup();
    let ev = json!({"names": names.join(", "), "blocked": blocked, "installed": installed});
    if names.is_empty() {
        vec![Finding::ok("driver.kexts", l, "The Mac did not block any installed driver.", ev)]
    } else {
        vec![Finding::bad("driver.kext_blocked", l, &format!("The Mac blocked a driver from {}.", names.join(", ")), ev)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// This Mac's real output (macOS 26.7), plus a row waiting for approval and a switched-off one.
    const LIST: &str = "3 extension(s)
--- com.apple.system_extension.cmio (Go to 'System Settings > General > Login Items & Extensions > Camera Extensions' to modify these system extension(s))
enabled\tactive\tteamID\tbundleID (version)\tname\t[state]
*\t*\t2MMRE5MTB8\tcom.obsproject.obs-studio.mac-camera-extension (31.0.4/15937230878)\tOBS Virtual Camera\t[activated enabled]
\t\t73DCGAWHM5\tcom.displaylink.driver.extension (1.0/1)\tDisplayLink Driver\t[activated waiting for user]
--- com.apple.system_extension.network_extension (Go to 'System Settings > General > Login Items & Extensions > Network Extensions' to modify these system extension(s))
enabled\tactive\tteamID\tbundleID (version)\tname\t[state]
\t*\tVBG97UB4TA\tcom.objective-see.lulu.extension (3.1.3/3.1.3)\tExtension\t[activated disabled]
";

    #[test]
    fn extension_states() {
        let v = parse_extensions(LIST);
        assert_eq!(v.len(), 3, "headers are skipped");
        assert_eq!((v[1].name.as_str(), v[1].state.as_str()), ("DisplayLink Driver", "activated waiting for user"));
        assert_eq!((v[2].name.as_str(), v[2].state.as_str()), ("com.objective-see.lulu.extension", "activated disabled"));
    }

    #[test]
    fn blocked_kexts_from_the_policy_database() {
        let d = std::env::temp_dir().join(format!("autoheal-kext-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let db = d.join("KextPolicy");
        let c = rusqlite::Connection::open(&db).unwrap();
        c.execute_batch("CREATE TABLE kext_policy (team_id TEXT, bundle_id TEXT, allowed BOOLEAN, developer_name TEXT, flags INTEGER, PRIMARY KEY (team_id, bundle_id)); INSERT INTO kext_policy VALUES ('X', 'com.maker.audio', 0, 'Maker Audio', 1), ('Y', 'com.ok.kext', 1, 'OK', 1);").unwrap();
        assert_eq!(blocked_kexts(&db).unwrap(), [("com.maker.audio".to_string(), "Maker Audio".to_string())]);
        assert!(blocked_kexts(&d.join("none")).is_err());
        let _ = std::fs::remove_dir_all(d);
    }
}
