//! Per-app privacy permissions (TCC), read-only: the console user's `~/Library/Application Support/com.apple.TCC/TCC.db`,
//! table `access` (service, client, client_type 0 = bundle id / 1 = path, auth_value 0 denied / 2 allowed / 3 limited).
//! macOS lets only processes with Full Disk Access read it: without it the answer is Err (not checked), never a guess.
//! Changing these is the user's choice (System Settings > Privacy & Security), so nothing here writes.

use rusqlite::{Connection, OpenFlags};
use serde::Serialize;
use std::path::{Path, PathBuf};

pub const CAMERA: &str = "kTCCServiceCamera";
pub const MIC: &str = "kTCCServiceMicrophone";

/// Apps people make calls with (browsers included), by bundle id: a denial of one of them breaks calls.
pub const CALL_APPS: &[(&str, &str)] = &[
    ("com.google.Chrome", "Google Chrome"),
    ("com.microsoft.edgemac", "Microsoft Edge"),
    ("com.brave.Browser", "Brave"),
    ("company.thebrowser.Browser", "Arc"),
    ("com.vivaldi.Vivaldi", "Vivaldi"),
    ("com.operasoftware.Opera", "Opera"),
    ("org.chromium.Chromium", "Chromium"),
    ("org.mozilla.firefox", "Firefox"),
    ("app.zen-browser.zen", "Zen"),
    ("ai.perplexity.comet", "Comet"),
    ("com.apple.Safari", "Safari"),
    ("us.zoom.xos", "Zoom"),
    ("com.microsoft.teams2", "Microsoft Teams"),
    ("com.microsoft.teams", "Microsoft Teams"),
    ("com.cisco.webexmeetingsapp", "Webex"),
    ("Cisco-Systems.Spark", "Webex"),
    ("com.hnc.Discord", "Discord"),
    ("com.tinyspeck.slackmacgap", "Slack"),
    ("net.whatsapp.WhatsApp", "WhatsApp"),
    ("desktop.WhatsApp", "WhatsApp"),
    ("org.whispersystems.signal-desktop", "Signal"),
    ("ru.keepcoder.Telegram", "Telegram"),
    ("com.skype.skype", "Skype"),
    ("com.apple.FaceTime", "FaceTime"),
];

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct App {
    pub id: String,
    pub name: String,
    pub allowed: bool,
    /// One of CALL_APPS.
    pub call: bool,
}

/// The name people know an app by: CALL_APPS, the file name of a path client, else the bundle id's last part.
// shortcut: no LaunchServices lookup, so other apps show as "Powerpoint" from com.microsoft.Powerpoint; upgrade if that reads badly.
pub fn name(client: &str) -> String {
    if let Some((_, n)) = CALL_APPS.iter().find(|(id, _)| *id == client) {
        return n.to_string();
    }
    let last = client.rsplit(['/', '.']).next().unwrap_or(client);
    if client.starts_with('/') { client.rsplit('/').next().unwrap_or(client).trim_end_matches(".app").to_string() } else { last.to_string() }
}

/// (client, auth_value) rows of `service`. Err: not readable (no Full Disk Access) or not a TCC database.
pub fn rows(db: &Path, service: &str) -> Result<Vec<(String, i64)>, String> {
    let c = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX).map_err(|e| e.to_string())?;
    let mut s = c.prepare("SELECT client, auth_value FROM access WHERE service = ?1").map_err(|e| e.to_string())?;
    let r = s.query_map([service], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))).map_err(|e| e.to_string())?;
    r.collect::<Result<_, _>>().map_err(|e| e.to_string())
}

/// Apps with a recorded decision for `service` (allowed: 2 allowed or 3 limited).
pub fn apps_in(db: &Path, service: &str) -> Result<Vec<App>, String> {
    let mut v: Vec<App> = rows(db, service)?
        .into_iter()
        .map(|(id, auth)| App { name: name(&id), call: CALL_APPS.iter().any(|(c, _)| *c == id), allowed: auth >= 2, id })
        .collect();
    v.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(v)
}

/// The console user's TCC.db (the caller's own when nobody is at the screen).
fn db() -> Option<PathBuf> {
    let home = super::session::console().map(|s| s.home).or_else(|| std::env::var("HOME").ok())?;
    Some(Path::new(&home).join("Library/Application Support/com.apple.TCC/TCC.db"))
}

/// `apps_in` for the person at the screen.
pub fn apps(service: &str) -> Result<Vec<App>, String> {
    apps_in(&db().ok_or("no user folder")?, service)
}

/// Evidence for a permission that could not be read: where the user looks instead.
pub fn unreadable(service: &str, why: &str) -> serde_json::Value {
    let pane = if service == CAMERA { "Camera" } else { "Microphone" };
    serde_json::json!({"checked": false, "why": why, "where": format!("System Settings > Privacy & Security > {pane}")})
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A TCC.db with the real `access` columns Autoheal reads (a subset of macOS 26's table).
    fn fake_db(dir: &Path, rows: &[(&str, &str, i64)]) -> PathBuf {
        std::fs::create_dir_all(dir).unwrap();
        let p = dir.join("TCC.db");
        let _ = std::fs::remove_file(&p);
        let c = Connection::open(&p).unwrap();
        c.execute_batch("CREATE TABLE access (service TEXT NOT NULL, client TEXT NOT NULL, client_type INTEGER NOT NULL, auth_value INTEGER NOT NULL, auth_reason INTEGER NOT NULL DEFAULT 0, auth_version INTEGER NOT NULL DEFAULT 1, PRIMARY KEY (service, client, client_type))").unwrap();
        for (s, cl, v) in rows {
            c.execute("INSERT INTO access (service, client, client_type, auth_value) VALUES (?1, ?2, 0, ?3)", rusqlite::params![s, cl, v]).unwrap();
        }
        p
    }

    #[test]
    fn reads_decisions_and_names_apps() {
        let d = std::env::temp_dir().join(format!("autoheal-tcc-{}", std::process::id()));
        let db = fake_db(&d, &[(CAMERA, "com.hnc.Discord", 0), (CAMERA, "com.microsoft.Powerpoint", 0), (CAMERA, "us.zoom.xos", 2), (MIC, "us.zoom.xos", 0)]);
        let cam = apps_in(&db, CAMERA).unwrap();
        assert_eq!(cam.iter().map(|a| (a.name.as_str(), a.allowed, a.call)).collect::<Vec<_>>(), [("Discord", false, true), ("Powerpoint", false, false), ("Zoom", true, true)]);
        assert_eq!(apps_in(&db, MIC).unwrap().len(), 1);
        assert!(apps_in(&d.join("missing.db"), CAMERA).is_err(), "unreadable is an error, not 'nothing denied'");
        assert_eq!(name("/Applications/Some Tool.app"), "Some Tool");
        assert!(!CALL_APPS.iter().any(|(id, _)| *id == "com.microsoft.Powerpoint"), "PowerPoint is no call app: its denial is a choice");
        let _ = std::fs::remove_dir_all(d);
    }
}
