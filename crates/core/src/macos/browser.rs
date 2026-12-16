//! Browser site permissions for the microphone and camera, macOS side (file formats and edits: `crate::browsers`). The
//! profiles of the person at the screen under ~/Library/Application Support, Safari's PerSitePreferences.db (read only,
//! and only when readable: it needs Full Disk Access), the browsers' managed policies (/Library/Managed Preferences)
//! and, for the AI agent's summary, whether macOS itself lets the browser app use the device (TCC, `tcc.rs`).
//!
//! A browser is open while a process of the user runs its app's main executable (`<App>.app/Contents/MacOS/`). Files
//! are changed only while that browser is closed, with the profile owner's own file rights (per-thread credentials,
//! pthread_setugid_np, in a thread of their own), never as root. An open browser is closed only after the user's yes
//! (`confirm_close_browser`: SIGTERM, on which Chromium and Firefox quit cleanly and save the session; no Apple Event,
//! which would need Automation permission), by force after a second yes (`confirm_force_close_browser`: SIGKILL), then
//! opened again in the user's session with its last session (`open -b`).

use super::session::{self, Session};
use super::tcc;
use crate::NeedsUser;
use crate::browsers::{self, Block, Browser, Check, Media, Profile, Verdict};
use crate::engine::FixOutcome::{self, *};
use crate::journal::{Journal, Undo};
use serde_json::{Value, json};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

const fn br(name: &'static str, bundle: &'static str, dir: &'static str, firefox: bool, policy: Option<&'static str>) -> Browser {
    Browser { name, exe: bundle, roaming: false, dir, firefox, policy }
}

/// `exe` is the app's bundle id (reopens it, names it in TCC), `dir` is under the home folder, `policy` the managed
/// preferences domain.
pub const BROWSERS: &[Browser] = &[
    br("Google Chrome", "com.google.Chrome", "Library/Application Support/Google/Chrome", false, Some("com.google.Chrome")),
    br("Microsoft Edge", "com.microsoft.edgemac", "Library/Application Support/Microsoft Edge", false, Some("com.microsoft.Edge")),
    br("Brave", "com.brave.Browser", "Library/Application Support/BraveSoftware/Brave-Browser", false, Some("com.brave.Browser")),
    br("Arc", "company.thebrowser.Browser", "Library/Application Support/Arc/User Data", false, None),
    br("Vivaldi", "com.vivaldi.Vivaldi", "Library/Application Support/Vivaldi", false, None),
    br("Opera", "com.operasoftware.Opera", "Library/Application Support/com.operasoftware.Opera", false, None),
    br("Chromium", "org.chromium.Chromium", "Library/Application Support/Chromium", false, Some("org.chromium.Chromium")),
    br("Comet", "ai.perplexity.comet", "Library/Application Support/Comet", false, None),
    br("Firefox", "org.mozilla.firefox", "Library/Application Support/Firefox", true, Some("org.mozilla.firefox")),
    br("Zen", "app.zen-browser.zen", "Library/Application Support/zen", true, None),
];

/// Bundle id -> the app's folder name without ".app": its main executable runs from `<App>.app/Contents/MacOS/`.
const APPS: &[(&str, &str)] = &[
    ("com.google.Chrome", "Google Chrome"),
    ("com.microsoft.edgemac", "Microsoft Edge"),
    ("com.brave.Browser", "Brave Browser"),
    ("company.thebrowser.Browser", "Arc"),
    ("com.vivaldi.Vivaldi", "Vivaldi"),
    ("com.operasoftware.Opera", "Opera"),
    ("org.chromium.Chromium", "Chromium"),
    ("ai.perplexity.comet", "Comet"),
    ("org.mozilla.firefox", "Firefox"),
    ("app.zen-browser.zen", "Zen"),
];

const SAFARI: &str = "com.apple.Safari";
/// Safari's per-site value for Deny (Jamf community script; no Apple documentation): 0 and 2 are ask/allow.
// shortcut: value taken from one community source, not seen on a real profile yet; confirm in the lab with a site set to Deny.
const SAFARI_DENY: i64 = 1;

/// Plist -> JSON (`plutil` prints its own format, not localized).
fn plist(file: &Path) -> Value {
    if !file.is_file() {
        return Value::Null;
    }
    super::run("/usr/bin/plutil", &["-convert", "json", "-o", "-", &file.to_string_lossy()]).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

/// Managed policies as `[{browser, name, value, urls}]` (`browsers::policy_blocks`): Chromium
/// `AudioCaptureAllowed`/`VideoCaptureAllowed` with their `*Urls` lists, Firefox `Permissions.Microphone|Camera.BlockNewRequests`,
/// from the machine's and the user's managed preferences (what an MDM profile installs).
pub fn policies(root: &Path, user: Option<&str>) -> Value {
    let mut out = vec![];
    for b in BROWSERS {
        let Some(domain) = b.policy else { continue };
        let base = root.join("Library/Managed Preferences");
        let files = [Some(base.join(format!("{domain}.plist"))), user.map(|u| base.join(u).join(format!("{domain}.plist")))];
        for v in files.into_iter().flatten().map(|f| plist(&f)) {
            if b.firefox {
                for n in ["Microphone", "Camera"] {
                    if v["Permissions"][n]["BlockNewRequests"] == true {
                        out.push(json!({"browser": b.name, "name": format!("{n}\\BlockNewRequests"), "value": 1}));
                    }
                }
                continue;
            }
            for n in ["AudioCaptureAllowed", "VideoCaptureAllowed"] {
                if let Some(allowed) = v[n].as_bool() {
                    out.push(json!({"browser": b.name, "name": n, "value": allowed as i64, "urls": v[format!("{n}Urls")].as_array().map_or(0, Vec::len)}));
                }
            }
        }
    }
    json!(out)
}

/// Safari's blocks for `m` from a copy of PerSitePreferences.db (with its -wal). Err: not readable (Full Disk Access).
pub fn safari(home: &Path, tmp: &Path, m: Media, only: Option<&str>) -> Result<Option<Profile>, String> {
    let db = home.join("Library/Safari/PerSitePreferences.db");
    if !db.exists() {
        return Ok(None);
    }
    let pref = match m {
        Media::Mic => "PerSitePreferencesMicrophone",
        Media::Camera => "PerSitePreferencesCamera",
    };
    let _ = std::fs::create_dir_all(tmp);
    let copy = tmp.join(format!("safari-{}.db", std::process::id()));
    let wal = |p: &Path| PathBuf::from(format!("{}-wal", p.display()));
    let r = (|| {
        std::fs::copy(&db, &copy).map_err(|e| e.to_string())?;
        if wal(&db).exists() {
            std::fs::copy(wal(&db), wal(&copy)).map_err(|e| e.to_string())?;
        }
        let c = rusqlite::Connection::open(&copy).map_err(|e| e.to_string())?;
        let all = c.query_row("SELECT default_value FROM default_preferences WHERE preference = ?1", [pref], |r| r.get::<_, i64>(0)).ok() == Some(SAFARI_DENY);
        let mut s = c.prepare("SELECT domain FROM preference_values WHERE preference = ?1 AND preference_value = ?2").map_err(|e| e.to_string())?;
        let domains: Vec<String> = s.query_map(rusqlite::params![pref, SAFARI_DENY], |r| r.get(0)).map_err(|e| e.to_string())?.collect::<Result<_, _>>().map_err(|e| e.to_string())?;
        // Safari keys sites by host; `browsers::origin_host` normalizes the way the rest of the code does.
        let sites: Vec<Block> = domains.iter().filter_map(|d| Some(Block { key: d.clone(), site: browsers::site_name(&browsers::origin_host(d)?, false, only)? })).collect();
        Ok(Profile { browser: "Safari".into(), exe: SAFARI.into(), profile: "Safari".into(), file: db.clone(), prefs_js: None, all_sites: all, sites })
    })();
    for p in [wal(&copy), PathBuf::from(format!("{}-shm", copy.display())), copy] {
        let _ = std::fs::remove_file(p);
    }
    r.map(Some)
}

/// Every browser profile in `home` and what it blocks for `m` (`only`: see `browsers::scan`), Safari included when its
/// file is readable (`safari_err` says why it was not).
pub fn check_in(home: &Path, root: &Path, user: Option<&str>, m: Media, only: Option<&str>) -> (Check, Option<String>) {
    let tmp = crate::data_dir().join("tmp");
    let dirs: Vec<(&Browser, PathBuf)> = BROWSERS.iter().map(|b| (b, home.join(b.dir))).collect();
    let mut profiles = browsers::scan_dirs(&dirs, &tmp, m, only);
    let safari_err = match safari(home, &tmp, m, only) {
        Ok(p) => {
            profiles.extend(p);
            None
        }
        Err(e) => Some(e),
    };
    // No record of which browser used the device last: profiles keep the table's order.
    (browsers::check(profiles, &policies(root, user), &Value::Null, m), safari_err)
}

fn tcc_service(m: Media) -> &'static str {
    match m {
        Media::Mic => tcc::MIC,
        Media::Camera => tcc::CAMERA,
    }
}

/// The probe's verdict (Ok when nobody is signed in at the screen); its evidence also goes to `bad`. Whether macOS lets
/// the browser app itself use the device is the privacy probe's (`tcc.rs`: browsers are call apps).
pub fn verdict(m: Media, bad: &mut Value) -> (Verdict, Value) {
    let Some(s) = session::console() else { return (Verdict::Ok, json!({})) };
    let (ch, safari_err) = check_in(Path::new(&s.home), Path::new("/"), Some(&s.user), m, None);
    let (v, mut ev) = ch.verdict();
    if let Some(e) = safari_err {
        ev["safari"] = json!({"checked": false, "why": e});
    }
    *bad = ev.clone();
    (v, ev)
}

/// (pid, uid, path) of every process (`ps` in the C locale; the path may hold spaces, so it comes last).
pub fn parse_ps(out: &str) -> Vec<(u32, u32, String)> {
    out.lines()
        .filter_map(|l| {
            let l = l.trim_start();
            let (pid, rest) = l.split_once(char::is_whitespace)?;
            let (uid, path) = rest.trim_start().split_once(char::is_whitespace)?;
            Some((pid.parse().ok()?, uid.parse().ok()?, path.trim_start().to_string()))
        })
        .collect()
}

/// Main processes of browser `bundle` that `uid` runs (helpers live under Contents/Frameworks, so they don't count).
pub fn pids_in(ps: &[(u32, u32, String)], bundle: &str, uid: u32) -> Vec<u32> {
    let Some((_, app)) = APPS.iter().find(|(b, _)| *b == bundle) else { return vec![] };
    let mark = format!("/{app}.app/Contents/MacOS/");
    ps.iter().filter(|(_, u, p)| *u == uid && p.contains(&mark)).map(|(pid, ..)| *pid).collect()
}

fn running(bundle: &str, uid: u32) -> Vec<u32> {
    pids_in(&parse_ps(&super::run("/bin/ps", &["-axo", "pid=,uid=,comm="]).unwrap_or_default()), bundle, uid)
}

/// Owner (uid, gid) of the profile folder (not followed if it is a link).
fn owner(file: &Path) -> Option<(u32, u32)> {
    let m = std::fs::symlink_metadata(file.parent()?).ok()?;
    m.is_dir().then(|| (m.uid(), m.gid()))
}

unsafe extern "C" {
    /// Per-thread credentials (unistd.h; deprecated, still the only per-thread way): file access as uid/gid.
    fn pthread_setugid_np(uid: libc::uid_t, gid: libc::gid_t) -> libc::c_int;
}

/// Runs `f` with the file rights of uid/gid: as root in a thread of its own whose credentials are switched (they go
/// with the thread), so a link planted in the user's home can't make root write anywhere else and replaced files
/// belong to the user. Not root: the caller's own rights already are the user's.
fn as_owner<T: Send>(uid: u32, gid: u32, f: impl FnOnce() -> Result<T, String> + Send) -> Result<T, String> {
    if !super::is_root() {
        return f();
    }
    std::thread::scope(|s| {
        s.spawn(|| {
            // SAFETY: plain syscall on this thread only; the thread ends right after `f`.
            if unsafe { pthread_setugid_np(uid, gid) } != 0 {
                return Err(format!("could not act as the profile's owner ({})", std::io::Error::last_os_error()));
            }
            f()
        })
        .join()
        .unwrap_or_else(|_| Err("the change stopped unexpectedly".into()))
    })
}

/// The journal's undo: puts the values back while that browser is closed, with the profile owner's file rights.
pub fn undo(exe: &str, saved: &browsers::Saved) -> Result<(), String> {
    let (uid, gid) = owner(&saved.file).ok_or("the browser profile folder is gone")?;
    if !running(exe, uid).is_empty() {
        return Err(format!("{exe} is open; close it and undo again"));
    }
    as_owner(uid, gid, || browsers::restore(saved))
}

/// "Google Chrome", "Google Chrome and Firefox".
fn and(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

fn signal(sig: &str, pids: &[u32]) -> Result<String, String> {
    let mut a = vec![format!("-{sig}")];
    a.extend(pids.iter().map(u32::to_string));
    super::run("/bin/kill", &a.iter().map(String::as_str).collect::<Vec<_>>())
}

/// Waits up to `secs` seconds for every browser in `exes` to be gone.
fn wait_closed(exes: &[String], uid: u32, secs: u32) -> bool {
    for _ in 0..secs * 2 {
        if exes.iter().all(|e| running(e, uid).is_empty()) {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
    exes.iter().all(|e| running(e, uid).is_empty())
}

/// The confirm flow: Ok(true) = closed now (reopen afterwards), Ok(false) = nothing was open; Err = the outcome (a
/// question, the user's no, or it would not close).
fn close(answers: &std::collections::HashMap<String, String>, s: &Session, open: &[String], exes: &[String], pids: &[u32]) -> Result<bool, FixOutcome> {
    if open.is_empty() {
        return Ok(false);
    }
    let list = and(open);
    if crate::run_user().is_some_and(|u| u != s.uid.to_string()) {
        return Err(Skipped(format!("{list} is open for the person signed in at this computer; only they can choose to close it.")));
    }
    const CLOSE: &str = "confirm_close_browser";
    const FORCE: &str = "confirm_force_close_browser";
    let ask = if open.len() > 1 {
        format!("To fix this, Autoheal needs to close {list}. Your tabs will come back when they open again.")
    } else {
        format!("To fix this, Autoheal needs to close {list}. Your tabs will come back when it opens again.")
    };
    let force = format!("{list} did not close. Close it anyway? Anything not saved in it, like a message you were typing, will be lost.");
    for kind in [CLOSE, FORCE] {
        if answers.get(kind).is_some_and(|a| !crate::is_yes(a)) {
            let _ = crate::take_question(kind);
            return Err(Skipped(format!("You chose to keep {list} open.")));
        }
    }
    let (q_close, q_force) = (format!("{} {ask}", s.uid), format!("{} {force}", s.uid));
    if crate::approved(answers.get(FORCE), FORCE, &q_force) {
        let _ = signal("KILL", pids);
    } else if crate::approved(answers.get(CLOSE), CLOSE, &q_close) {
        if let Err(e) = signal("TERM", pids) {
            return Err(Failed(format!("Could not ask {list} to close ({e}), so nothing was changed.")));
        }
        if !wait_closed(exes, s.uid, 20) {
            crate::ask(FORCE, &q_force);
            return Err(NeedsUser(NeedsUser { router: None, kind: FORCE.into(), options: vec![], ssid: None, query: None, prompt: force }));
        }
    } else {
        crate::ask(CLOSE, &q_close);
        return Err(NeedsUser(NeedsUser { router: None, kind: CLOSE.into(), options: vec![], ssid: None, query: None, prompt: ask }));
    }
    if wait_closed(exes, s.uid, 16) { Ok(true) } else { Err(Failed(format!("{list} is still running, so nothing was changed."))) }
}

/// Opens the closed browsers again in the user's session with their last session: Chromium's `--restore-last-session`,
/// Firefox's `browser.sessionstore.resume_session_once`.
fn reopen(s: &Session, targets: &[Profile], exes: &[String]) {
    for p in targets.iter().filter(|p| exes.contains(&p.exe)) {
        if let (Some(js), Some((uid, gid))) = (&p.prefs_js, owner(&p.file)) {
            let _ = as_owner(uid, gid, || {
                let t = std::fs::read_to_string(js).map_err(|e| e.to_string())?;
                std::fs::write(js, format!("{}\nuser_pref(\"browser.sessionstore.resume_session_once\", true);\n", t.trim_end())).map_err(|e| e.to_string())
            });
        }
    }
    for exe in exes {
        let firefox = BROWSERS.iter().any(|b| b.exe == exe && b.firefox);
        let mut cmd = vec!["/usr/bin/open", "-b", exe.as_str()];
        if !firefox {
            cmd.extend(["--args", "--restore-last-session"]);
        }
        let _ = s.run(&cmd, session::TIMEOUT_SECS);
    }
}

/// The fix: removes `m`'s blocks found now (call sites, or `only_host`, in every browser or the one named
/// `only_browser`), closing open browsers after the user's yes and opening them again. Journals each file's old values
/// first. Safari's file is protected and Safari keeps it itself: it gets steps, never an edit.
pub fn unblock(answers: &std::collections::HashMap<String, String>, j: &mut Journal, m: Media, fix: &str, only_browser: Option<&str>, only_host: Option<&str>) -> FixOutcome {
    let Some(s) = session::console() else { return Skipped("Nobody is signed in at the screen, so the browsers were left alone.".into()) };
    let wanted = |p: &Profile| only_browser.is_none_or(|b| p.browser.to_lowercase().contains(&b.to_lowercase()) || p.exe.eq_ignore_ascii_case(b));
    let blocked: Vec<Profile> = check_in(Path::new(&s.home), Path::new("/"), Some(&s.user), m, only_host).0.blocked.into_iter().filter(wanted).collect();
    let safari = blocked.iter().any(|p| p.exe == SAFARI);
    // A profile folder another account owns is never edited (it would be root's or someone else's file).
    let foreign: Vec<String> = blocked.iter().filter(|p| p.exe != SAFARI && !owner(&p.file).is_some_and(|(u, _)| u == s.uid)).map(|p| p.browser.clone()).collect();
    let targets: Vec<Profile> = blocked.into_iter().filter(|p| p.exe != SAFARI && owner(&p.file).is_some_and(|(u, _)| u == s.uid)).collect();
    if targets.is_empty() {
        return Skipped(match (foreign.first(), safari) {
            (Some(b), _) => format!("{b}'s settings belong to another account on this Mac, so they were left alone."),
            (None, true) => "Safari's own website settings can only be changed in Safari.".into(),
            (None, false) => m.none_blocked().into(),
        });
    }
    let (mut names, mut open, mut exes, mut pids) = (vec![], vec![], vec![], vec![]);
    for p in &targets {
        if !names.contains(&p.browser) {
            names.push(p.browser.clone());
        }
        let now = running(&p.exe, s.uid);
        if !now.is_empty() && !exes.contains(&p.exe) {
            open.push(p.browser.clone());
            exes.push(p.exe.clone());
            pids.extend(now);
        }
    }
    let closed = match close(answers, &s, &open, &exes, &pids) {
        Ok(x) => x,
        Err(outcome) => return outcome,
    };
    let mut failed = None;
    for p in &targets {
        let Some((uid, gid)) = owner(&p.file).filter(|_| running(&p.exe, s.uid).is_empty()) else {
            failed = Some(Failed(format!("{} was opened again, so it was left as it was.", p.browser)));
            break;
        };
        let saved = match as_owner(uid, gid, || browsers::saved(p, m)) {
            Ok(x) => x,
            Err(e) => {
                failed = Some(Failed(format!("{}'s settings could not be read safely ({e}), so they were left alone.", p.browser)));
                break;
            }
        };
        if let Err(e) = j.record(fix, Undo::Browser { exe: p.exe.clone(), saved: saved.clone() }) {
            failed = Some(Failed(format!("Could not save the undo record, so nothing was changed ({e}).")));
            break;
        }
        if let Err(e) = as_owner(uid, gid, || browsers::unblock(&saved)) {
            failed = Some(Failed(format!("Changing {}'s settings failed: {e}", p.browser)));
            break;
        }
    }
    if closed {
        reopen(&s, &targets, &exes);
    }
    if let Some(f) = failed {
        return f;
    }
    let mut sites: Vec<String> = targets.iter().flat_map(|p| p.sites.iter().map(|b| b.site.clone())).collect();
    sites.dedup();
    Applied(m.unblocked(&and(&sites), &and(&names)))
}

/// The explicit Allow the user said yes to (`confirm_allow_site_media`): `kinds` for `hosts` in every profile of
/// `browser` the person at the screen owns, each file's old values journaled first, written with the owner's file
/// rights. An open browser is closed (SIGTERM, never by force) only when the question said so (`agreed`); otherwise the
/// outcome is that question, now saying the browser closes. Opened again afterwards. Safari: never.
pub fn allow(j: &mut Journal, browser: &str, hosts: &[String], kinds: &[Media], agreed: bool) -> FixOutcome {
    if browser.eq_ignore_ascii_case("Safari") || browser == SAFARI {
        return Skipped("Safari's own website settings can only be changed in Safari.".into());
    }
    let Some(s) = session::console() else { return Skipped("Nobody is signed in at the screen, so the browsers were left alone.".into()) };
    let first = kinds.first().copied().unwrap_or(Media::Mic); // callers pass at least one
    let dirs: Vec<(&Browser, PathBuf)> = BROWSERS.iter().filter(|b| b.name.eq_ignore_ascii_case(browser) || b.exe.eq_ignore_ascii_case(browser)).map(|b| (b, Path::new(&s.home).join(b.dir))).collect();
    // A profile folder another account owns is never edited.
    let targets: Vec<Profile> = browsers::scan_dirs(&dirs, &crate::data_dir().join("tmp"), first, Some("*")).into_iter().filter(|p| owner(&p.file).is_some_and(|(u, _)| u == s.uid)).collect();
    let Some(list) = targets.first().map(|p| p.browser.clone()) else {
        return Skipped(format!("{browser} was not found on this computer, so nothing was changed."));
    };
    let exes = vec![targets[0].exe.clone()];
    let pids = running(&exes[0], s.uid);
    if !pids.is_empty() {
        if crate::run_user().is_some_and(|u| u != s.uid.to_string()) {
            return Skipped(format!("{list} is open for the person signed in at this computer; only they can choose to close it."));
        }
        if !agreed {
            return NeedsUser(NeedsUser { router: None, kind: "confirm_allow_site_media".into(), options: vec![], ssid: None, query: None, prompt: Media::allow_question(kinds, hosts, &list, true) });
        }
        if signal("TERM", &pids).is_err() || !wait_closed(&exes, s.uid, 20) {
            return Failed(format!("{list} did not close, so nothing was changed. Close it yourself, then ask Autoheal again."));
        }
    }
    let mut failed = None;
    'profiles: for p in &targets {
        let Some((uid, gid)) = owner(&p.file).filter(|_| running(&p.exe, s.uid).is_empty()) else {
            failed = Some(Failed(format!("{} was opened again, so it was left as it was.", p.browser)));
            break;
        };
        for &m in kinds {
            let saved = match as_owner(uid, gid, || browsers::allow_saved(p, m, hosts)) {
                Ok(x) => x,
                Err(e) => {
                    failed = Some(Failed(format!("{}'s settings could not be read safely ({e}), so they were left alone.", p.browser)));
                    break 'profiles;
                }
            };
            if let Err(e) = j.record("allow_site_media", Undo::Browser { exe: p.exe.clone(), saved: saved.clone() }) {
                failed = Some(Failed(format!("Could not save the undo record, so nothing was changed ({e}).")));
                break 'profiles;
            }
            if let Err(e) = as_owner(uid, gid, || browsers::allow(&saved)) {
                failed = Some(Failed(format!("Changing {}'s settings failed: {e}", p.browser)));
                break 'profiles;
            }
        }
    }
    if !pids.is_empty() {
        reopen(&s, &targets, &exes);
    }
    failed.unwrap_or_else(|| Applied(Media::allowed(kinds, hosts, &list)))
}

/// Read-only summary for the AI agent: per device, what each browser blocks (any site), its browser-wide default,
/// policies, which browsers are open now, and whether macOS lets the browser app use the device.
pub fn summary() -> Value {
    let Some(s) = session::console() else { return json!({"error": "Nobody is signed in at the screen."}) };
    let ps = parse_ps(&super::run("/bin/ps", &["-axo", "pid=,uid=,comm="]).unwrap_or_default());
    let mut open: Vec<&str> = BROWSERS.iter().filter(|b| !pids_in(&ps, b.exe, s.uid).is_empty()).map(|b| b.name).collect();
    // Safari too, so "the open one" is never another browser while the call runs in Safari (issue #43).
    if ps.iter().any(|(_, u, p)| *u == s.uid && p.contains("/Safari.app/Contents/MacOS/")) {
        open.push("Safari");
    }
    // The user's desktop call apps (Zoom, Teams …): their executable name is the last part of the path.
    let names: Vec<String> = ps.iter().filter(|(_, u, _)| *u == s.uid).filter_map(|(_, _, p)| p.rsplit('/').next().map(str::to_string)).collect();
    let mut out = json!({"call_apps": crate::browsers::call_apps_in(&names, |a| a.macos)});
    for (k, m) in [("microphone", Media::Mic), ("camera", Media::Camera)] {
        let (c, safari_err) = check_in(Path::new(&s.home), Path::new("/"), Some(&s.user), m, Some("*"));
        let blocked: Vec<Value> = c
            .blocked
            .iter()
            .map(|p| json!({"browser": p.browser, "profile": p.profile, "blocks_all_sites": p.all_sites, "blocked_sites": p.sites.iter().map(|b| &b.site).collect::<Vec<_>>(), "open": !running(&p.exe, s.uid).is_empty(), "changeable": p.exe != SAFARI}))
            .collect();
        let macos = match tcc::apps(tcc_service(m)) {
            Ok(a) => json!(a.into_iter().filter(|a| a.call).collect::<Vec<_>>()),
            Err(e) => tcc::unreadable(tcc_service(m), &e),
        };
        out[k] = json!({"browsers_found": c.browsers, "blocked": blocked, "policy_blocks": c.policy, "open": open, "macos_permission_of_call_apps": macos, "safari_unreadable": safari_err});
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn home(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("autoheal-macbr-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    fn chrome_blocking(home: &Path, kind: &str) -> PathBuf {
        let prefs = json!({"profile": {"content_settings": {"exceptions": {kind: {"https://meet.google.com:443,*": {"last_modified": "1", "setting": 2}}}}}, "browser": {"x": 1}});
        let f = home.join("Library/Application Support/Google/Chrome/Default/Preferences");
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(&f, prefs.to_string()).unwrap();
        f
    }

    /// The Allow as `allow` writes it: every profile of the named browser only, as the profile owner, owner and mode
    /// kept, undone by its saved values.
    #[test]
    fn an_allow_is_written_as_the_owner_and_undone() {
        use std::os::unix::fs::PermissionsExt;
        let h = home("allow");
        let file = chrome_blocking(&h, "media_stream_mic");
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
        let firefox = h.join("Library/Application Support/Firefox/Profiles/x.default");
        std::fs::create_dir_all(&firefox).unwrap();
        let before = std::fs::read(&file).unwrap();
        let dirs: Vec<(&Browser, PathBuf)> = BROWSERS.iter().filter(|b| b.name.eq_ignore_ascii_case("google chrome")).map(|b| (b, h.join(b.dir))).collect();
        let targets = browsers::scan_dirs(&dirs, &h.join("tmp"), Media::Mic, Some("*"));
        assert_eq!(targets.len(), 1, "Chrome's profile only: {targets:?}");
        let (uid, gid) = owner(&targets[0].file).unwrap();
        let hosts = ["meet.google.com".to_string()];
        let saved = as_owner(uid, gid, || browsers::allow_saved(&targets[0], Media::Mic, &hosts)).unwrap();
        as_owner(uid, gid, || browsers::allow(&saved)).unwrap();
        let m = std::fs::metadata(&file).unwrap();
        assert_eq!((m.uid(), m.gid(), m.mode() & 0o7777), (uid, gid, 0o600), "owner and mode kept");
        let v: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        assert_eq!(v["profile"]["content_settings"]["exceptions"]["media_stream_mic"]["https://meet.google.com:443,*"]["setting"], 1, "{v}");
        as_owner(uid, gid, || browsers::restore(&saved)).unwrap();
        assert_eq!(serde_json::from_slice::<Value>(&std::fs::read(&file).unwrap()).unwrap(), serde_json::from_slice::<Value>(&before).unwrap());
        assert!(matches!(allow(&mut Journal::new("t", None), "Safari", &hosts, &[Media::Mic], true), Skipped(_)), "Safari: never");
        let _ = std::fs::remove_dir_all(h);
    }

    #[test]
    fn finds_mac_profiles_and_undoes_an_unblock() {
        let h = home("scan");
        let file = chrome_blocking(&h, "media_stream_camera");
        let before = std::fs::read(&file).unwrap();
        let (ch, safari_err) = check_in(&h, &h, None, Media::Camera, None);
        assert!(safari_err.is_none(), "no Safari file is not an error");
        let (v, ev) = ch.verdict();
        assert!(matches!(v, Verdict::Site) && ev["browser"] == "Google Chrome" && ev["site"] == "Google Meet");
        assert_eq!(ch.blocked[0].exe, "com.google.Chrome");
        // The edit and its undo as the fix does them (closed browser, the owner's rights).
        let saved = browsers::saved(&ch.blocked[0], Media::Camera).unwrap();
        browsers::unblock(&saved).unwrap();
        assert!(check_in(&h, &h, None, Media::Camera, None).0.blocked.is_empty());
        let (uid, gid) = owner(&file).unwrap();
        as_owner(uid, gid, || browsers::restore(&saved)).unwrap();
        assert_eq!(serde_json::from_slice::<Value>(&std::fs::read(&file).unwrap()).unwrap(), serde_json::from_slice::<Value>(&before).unwrap());
        let _ = std::fs::remove_dir_all(h);
    }

    #[test]
    fn safari_denies_are_read_from_a_copy() {
        let h = home("safari");
        let db = h.join("Library/Safari/PerSitePreferences.db");
        std::fs::create_dir_all(db.parent().unwrap()).unwrap();
        let c = rusqlite::Connection::open(&db).unwrap();
        c.execute_batch(
            "CREATE TABLE default_preferences (id INTEGER PRIMARY KEY AUTOINCREMENT,preference TEXT NOT NULL UNIQUE,default_value NUMERIC,sync_data BLOB NULL);
             CREATE TABLE preference_values (id INTEGER PRIMARY KEY AUTOINCREMENT,domain TEXT NOT NULL,preference TEXT NOT NULL,preference_value NUMERIC,timestamp TEXT NULL,sync_data BLOB NULL,record_name TEXT NULL,UNIQUE(domain, preference));
             INSERT INTO preference_values (domain, preference, preference_value) VALUES ('meet.google.com', 'PerSitePreferencesMicrophone', 1), ('zoom.us', 'PerSitePreferencesMicrophone', 2), ('example.com', 'PerSitePreferencesMicrophone', 1);",
        )
        .unwrap();
        drop(c);
        let p = safari(&h, &h.join("tmp"), Media::Mic, None).unwrap().unwrap();
        assert_eq!((p.browser.as_str(), p.all_sites, p.sites.iter().map(|b| b.site.as_str()).collect::<Vec<_>>()), ("Safari", false, vec!["Google Meet"]));
        assert!(safari(&h, &h.join("tmp"), Media::Camera, None).unwrap().unwrap().sites.is_empty());
        let _ = std::fs::remove_dir_all(h);
    }

    #[test]
    fn open_browsers_are_main_processes_of_the_user() {
        let ps = parse_ps(
            "  501   501 /Applications/Google Chrome.app/Contents/MacOS/Google Chrome\n  502   501 /Applications/Google Chrome.app/Contents/Frameworks/Google Chrome Framework.framework/Versions/1/Helpers/Google Chrome Helper.app/Contents/MacOS/Google Chrome Helper\n  600   502 /Applications/Google Chrome.app/Contents/MacOS/Google Chrome\n  700   501 /Applications/Firefox.app/Contents/MacOS/firefox\n",
        );
        assert_eq!(pids_in(&ps, "com.google.Chrome", 501), [501], "the helper and another user's Chrome don't count");
        assert_eq!(pids_in(&ps, "org.mozilla.firefox", 501), [700]);
        assert!(pids_in(&ps, "com.apple.Safari", 501).is_empty());
        assert_eq!(and(&["A".into(), "B".into(), "C".into()]), "A, B and C");
    }

    #[test]
    fn managed_policies() {
        let h = home("pol");
        let d = h.join("Library/Managed Preferences");
        std::fs::create_dir_all(d.join("anna")).unwrap();
        // XML plists as an MDM profile leaves them.
        std::fs::write(d.join("com.google.Chrome.plist"), r#"<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><dict><key>VideoCaptureAllowed</key><false/></dict></plist>"#).unwrap();
        std::fs::write(d.join("anna/org.mozilla.firefox.plist"), r#"<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><dict><key>Permissions</key><dict><key>Microphone</key><dict><key>BlockNewRequests</key><true/></dict></dict></dict></plist>"#).unwrap();
        let p = policies(&h, Some("anna"));
        assert_eq!(browsers::policy_blocks(&p, Media::Camera), ["Google Chrome"]);
        assert_eq!(browsers::policy_blocks(&p, Media::Mic), ["Firefox"]);
        let _ = std::fs::remove_dir_all(h);
    }
}
