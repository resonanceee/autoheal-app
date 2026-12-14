//! Browser site permissions for the microphone and camera, Linux side (file formats and edits: `crate::browsers`). The
//! profiles of the person at the screen (~/.config/<browser>, ~/.mozilla/firefox, Ubuntu's snap folders) and the
//! browsers' managed policies (JSON under /etc). A browser has a profile open while its lock symlink names a live
//! process: Chromium `SingletonLock` -> "<host>-<pid>" in the user-data folder, Firefox `lock` -> "<ip>:+<pid>" in the
//! profile. Files are changed only while that browser is closed, and with the user's own file rights (fsuid), never as
//! root. An open browser is closed only after the user's yes (`confirm_close_browser`: SIGTERM, which both quit cleanly
//! on, saving the session), by force after a second yes (`confirm_force_close_browser`: SIGKILL), then opened again
//! with its last session in the user's systemd session (`systemd-run --user`).

use super::Ctx;
use super::session::{self, Session};
use crate::NeedsUser;
use crate::browsers::{self, Browser, Check, Media, Profile, Verdict};
use crate::engine::FixOutcome::{self, *};
use crate::journal::{Journal, Undo};
use serde_json::{Value, json};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

const fn br(name: &'static str, exe: &'static str, dir: &'static str, firefox: bool, policy: Option<&'static str>) -> Browser {
    Browser { name, exe, roaming: false, dir, firefox, policy }
}

/// `exe` reopens the browser, `dir` is under the home folder, `policy` is the managed-policy folder (Chromium: the
/// JSON files in it) or file (Firefox).
pub const BROWSERS: &[Browser] = &[
    br("Google Chrome", "google-chrome", ".config/google-chrome", false, Some("/etc/opt/chrome/policies/managed")),
    br("Chromium", "chromium", ".config/chromium", false, Some("/etc/chromium/policies/managed")),
    br("Chromium", "/snap/bin/chromium", "snap/chromium/common/chromium", false, Some("/etc/chromium-browser/policies/managed")),
    br("Microsoft Edge", "microsoft-edge", ".config/microsoft-edge", false, Some("/etc/opt/edge/policies/managed")),
    br("Brave", "brave-browser", ".config/BraveSoftware/Brave-Browser", false, Some("/etc/brave/policies/managed")),
    br("Vivaldi", "vivaldi", ".config/vivaldi", false, None),
    br("Opera", "opera", ".config/opera", false, None),
    br("Firefox", "firefox", ".mozilla/firefox", true, Some("/etc/firefox/policies/policies.json")),
    br("Firefox", "/snap/bin/firefox", "snap/firefox/common/.mozilla/firefox", true, Some("/etc/firefox/policies/policies.json")),
];

/// Managed policies as `[{browser, name, value, urls}]`, the form `browsers::policy_blocks` reads: Chromium
/// `AudioCaptureAllowed`/`VideoCaptureAllowed` (false = 0) with their `*Urls` lists, Firefox
/// `Permissions.Microphone|Camera.BlockNewRequests`.
pub fn policies(c: &Ctx) -> Value {
    let mut out = vec![];
    for b in BROWSERS {
        let Some(p) = b.policy else { continue };
        if b.firefox {
            let v: Value = serde_json::from_str(&c.read(p)).unwrap_or_default();
            for n in ["Microphone", "Camera"] {
                if v["policies"]["Permissions"][n]["BlockNewRequests"] == true {
                    out.push(json!({"browser": b.name, "name": format!("{n}\\BlockNewRequests"), "value": 1}));
                }
            }
            continue;
        }
        let mut files: Vec<PathBuf> =
            std::fs::read_dir(c.path(p)).into_iter().flatten().flatten().map(|e| e.path()).filter(|f| f.extension().is_some_and(|x| x == "json") && f.is_file()).collect();
        files.sort();
        for f in files {
            let v: Value = std::fs::read_to_string(&f).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
            for n in ["AudioCaptureAllowed", "VideoCaptureAllowed"] {
                if let Some(allowed) = v[n].as_bool() {
                    out.push(json!({"browser": b.name, "name": n, "value": allowed as i64, "urls": v[format!("{n}Urls")].as_array().map_or(0, Vec::len)}));
                }
            }
        }
    }
    json!(out)
}

/// Every browser profile of the person at the screen and what it blocks for `m` (`only`: see `browsers::scan`).
pub fn check(c: &Ctx, s: &Session, m: Media, only: Option<&str>) -> Check {
    let home = c.path(&s.home);
    let dirs: Vec<(&Browser, PathBuf)> = BROWSERS.iter().map(|b| (b, home.join(b.dir))).collect();
    // No record of which browser used the device last on Linux: profiles keep the table's order.
    browsers::check(browsers::scan_dirs(&dirs, &c.data.join("tmp"), m, only), &policies(c), &Value::Null, m)
}

/// The probe's verdict (Ok when nobody is signed in at the screen); its evidence also goes to `c.bad`.
pub fn verdict(c: &mut Ctx, m: Media) -> (Verdict, Value) {
    let ch = c.session().map(|s| check(c, &s, m, None)).unwrap_or_default();
    let (v, ev) = ch.verdict();
    c.bad = ev.clone();
    (v, ev)
}

/// Pid of the live process a lock symlink names ("<host>-<pid>", "<ip>:+<pid>"); None: no lock, or a stale one.
fn lock_pid(c: &Ctx, link: &Path) -> Option<u32> {
    let t = std::fs::read_link(link).ok()?;
    let pid: u32 = t.to_str()?.rsplit(['-', ':', '+']).next()?.parse().ok()?;
    c.path(&format!("/proc/{pid}")).is_dir().then_some(pid)
}

/// The running browser that has this profile open. Chromium's lock is in its user-data folder (the profile's parent,
/// or the profile itself for Opera), Firefox's in the profile.
pub fn holder(c: &Ctx, file: &Path) -> Option<u32> {
    let dir = file.parent()?;
    [Some(dir.join("SingletonLock")), dir.parent().map(|d| d.join("SingletonLock")), Some(dir.join("lock"))].into_iter().flatten().find_map(|l| lock_pid(c, &l))
}

/// Owner (uid, gid) of the profile folder (not followed if it is a link).
fn owner(file: &Path) -> Option<(u32, u32)> {
    let m = std::fs::symlink_metadata(file.parent()?).ok()?;
    m.is_dir().then(|| (m.uid(), m.gid()))
}

/// Runs `f` with the file rights of uid/gid (Linux fsuid/fsgid, per thread; setfsuid(2)): a link planted in the user's
/// home can't make root write anywhere else, and replaced files belong to the user. Elsewhere (tests on the Mac) it
/// just runs `f`.
fn as_owner<T>(uid: u32, gid: u32, f: impl FnOnce() -> T) -> T {
    // SAFETY: plain syscalls; each returns the previous id, which is put back right after `f`.
    #[cfg(target_os = "linux")]
    let old = unsafe { (libc::setfsgid(gid), libc::setfsuid(uid)) };
    #[cfg(not(target_os = "linux"))]
    let _ = (uid, gid);
    let r = f();
    #[cfg(target_os = "linux")]
    unsafe {
        libc::setfsuid(old.1 as libc::uid_t);
        libc::setfsgid(old.0 as libc::gid_t);
    }
    r
}

/// The journal's undo: puts the values back while that browser is closed, with the profile owner's file rights.
pub fn undo(c: &Ctx, exe: &str, saved: &browsers::Saved) -> Result<(), String> {
    if holder(c, &saved.file).is_some() {
        return Err(format!("{exe} is open; close it and undo again"));
    }
    let (uid, gid) = owner(&saved.file).ok_or("the browser profile folder is gone")?;
    as_owner(uid, gid, || browsers::restore(saved))
}

fn uid_of(c: &Ctx, pid: u32) -> Option<u32> {
    c.read(&format!("/proc/{pid}/status")).lines().find_map(|l| l.strip_prefix("Uid:")?.split_whitespace().next()?.parse().ok())
}

/// "Google Chrome", "Google Chrome and Firefox".
fn and(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

fn signal(c: &mut Ctx, sig: &str, pids: &[u32]) -> Result<String, String> {
    let argv: Vec<String> = ["kill".to_string(), format!("-{sig}")].into_iter().chain(pids.iter().map(u32::to_string)).collect();
    c.run(&argv.iter().map(String::as_str).collect::<Vec<_>>())
}

/// Waits (`rounds` × the settle time, 2 s) for every profile to be let go of.
fn wait_free(c: &Ctx, targets: &[Profile], rounds: u32) -> bool {
    for _ in 0..rounds {
        if !targets.iter().any(|p| holder(c, &p.file).is_some()) {
            return true;
        }
        c.sleep(1);
    }
    !targets.iter().any(|p| holder(c, &p.file).is_some())
}

/// The confirm flow: Ok(true) = closed now (reopen afterwards), Ok(false) = nothing was open; Err = the outcome (a
/// question, the user's no, or it would not close).
fn close(c: &mut Ctx, s: &Session, open: &[String], pids: &[u32], targets: &[Profile]) -> Result<bool, FixOutcome> {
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
        if c.answers.get(kind).is_some_and(|a| !crate::is_yes(a)) {
            let _ = crate::take_question(kind);
            return Err(Skipped(format!("You chose to keep {list} open.")));
        }
    }
    let (q_close, q_force) = (format!("{} {ask}", s.uid), format!("{} {force}", s.uid));
    if crate::approved(c.answers.get(FORCE), FORCE, &q_force) {
        let _ = signal(c, "KILL", pids);
    } else if crate::approved(c.answers.get(CLOSE), CLOSE, &q_close) {
        if let Err(e) = signal(c, "TERM", pids) {
            return Err(Failed(format!("Could not ask {list} to close ({e}), so nothing was changed.")));
        }
        if !wait_free(c, targets, 10) {
            crate::ask(FORCE, &q_force);
            return Err(NeedsUser(NeedsUser { router: None, kind: FORCE.into(), options: vec![], ssid: None, query: None, prompt: force }));
        }
    } else {
        crate::ask(CLOSE, &q_close);
        return Err(NeedsUser(NeedsUser { router: None, kind: CLOSE.into(), options: vec![], ssid: None, query: None, prompt: ask }));
    }
    if wait_free(c, targets, 8) { Ok(true) } else { Err(Failed(format!("{list} is still running, so nothing was changed."))) }
}

/// Opens the closed browsers again as the user, with their last session: Chromium's `--restore-last-session`, Firefox's
/// `browser.sessionstore.resume_session_once`. Through the user's systemd manager, so the browser gets the desktop's
/// environment (language, display) and outlives this run.
fn reopen(c: &mut Ctx, s: &Session, targets: &[Profile], exes: &[String]) {
    for p in targets.iter().filter(|p| exes.contains(&p.exe)) {
        if let (Some(js), Some((uid, gid))) = (&p.prefs_js, owner(&p.file)) {
            as_owner(uid, gid, || {
                if let Ok(t) = std::fs::read_to_string(js) {
                    let _ = std::fs::write(js, format!("{}\nuser_pref(\"browser.sessionstore.resume_session_once\", true);\n", t.trim_end()));
                }
            });
        }
    }
    for exe in exes {
        let firefox = BROWSERS.iter().any(|b| b.exe == exe && b.firefox);
        let mut cmd = vec!["systemd-run", "--user", "--collect", "--quiet", "--", exe.as_str()];
        if !firefox {
            cmd.push("--restore-last-session");
        }
        let _ = session::run_as(c, s, &cmd);
    }
}

/// The fix: removes `m`'s blocks of call sites in every browser profile of the person at the screen, closing open
/// browsers after their yes and opening them again. Journals each file's old values first.
pub fn unblock(c: &mut Ctx, j: &mut Journal, m: Media, fix: &str) -> FixOutcome {
    let Some(s) = c.session() else { return Skipped("Nobody is signed in at the screen, so the browsers were left alone.".into()) };
    let targets: Vec<Profile> = check(c, &s, m, None).blocked.into_iter().filter(|p| owner(&p.file).is_some_and(|(u, _)| u == s.uid)).collect();
    if targets.is_empty() {
        return Skipped(m.none_blocked().into());
    }
    let (mut names, mut open, mut exes, mut pids) = (vec![], vec![], vec![], vec![]);
    for p in &targets {
        if !names.contains(&p.browser) {
            names.push(p.browser.clone());
        }
        if let Some(pid) = holder(c, &p.file).filter(|pid| uid_of(c, *pid) == Some(s.uid) && !pids.contains(pid)) {
            pids.push(pid);
            if !open.contains(&p.browser) {
                open.push(p.browser.clone());
            }
            if !exes.contains(&p.exe) {
                exes.push(p.exe.clone());
            }
        }
    }
    let closed = match close(c, &s, &open, &pids, &targets) {
        Ok(x) => x,
        Err(outcome) => return outcome,
    };
    let mut failed = None;
    for p in &targets {
        let Some((uid, gid)) = owner(&p.file).filter(|_| holder(c, &p.file).is_none()) else {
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
        reopen(c, &s, &targets, &exes);
    }
    if let Some(f) = failed {
        return f;
    }
    let mut sites: Vec<String> = targets.iter().flat_map(|p| p.sites.iter().map(|b| b.site.clone())).collect();
    sites.dedup();
    Applied(m.unblocked(&and(&sites), &and(&names)))
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::engine::Host;
    use crate::linux::tests::Fake;

    /// The person at the screen, owning the fake home (the test's own uid, so the ownership check passes).
    pub fn me(f: &Fake, c: &mut Ctx) -> Session {
        let uid = std::fs::metadata(&f.dir).unwrap().uid();
        let s = Session { id: "2".into(), uid, user: "me".into(), home: "/home/me".into(), kind: "x11".into(), display: Some(":0".into()), xauthority: None };
        c.session = Some(Some(s.clone()));
        s
    }

    /// A Chrome profile whose Preferences block `kind` (media_stream_mic|camera) for Google Meet.
    pub fn chrome_blocking(f: &Fake, kind: &str) -> PathBuf {
        let prefs = json!({"profile": {"content_settings": {"exceptions": {kind: {"https://meet.google.com:443,*": {"last_modified": "1", "setting": 2}}}}}, "browser": {"x": 1}});
        f.file("/home/me/.config/google-chrome/Default/Preferences", &prefs.to_string());
        f.dir.join("home/me/.config/google-chrome/Default/Preferences")
    }

    #[test]
    fn locks_name_live_processes_only() {
        let f = Fake::new("br-lock");
        let file = chrome_blocking(&f, "media_stream_mic");
        let c = f.ctx();
        assert_eq!(holder(&c, &file), None);
        std::os::unix::fs::symlink("nvidia-desktop-4242", f.dir.join("home/me/.config/google-chrome/SingletonLock")).unwrap();
        assert_eq!(holder(&c, &file), None, "stale lock: no such process");
        f.file("/proc/4242/status", "Name:\tchrome\nUid:\t1000\t1000\t1000\t1000\n");
        assert_eq!((holder(&c, &file), uid_of(&c, 4242)), (Some(4242), Some(1000)));
        let ff = f.dir.join("home/me/.mozilla/firefox/x.default/permissions.sqlite");
        std::fs::create_dir_all(ff.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink("127.0.1.1:+4242", ff.parent().unwrap().join("lock")).unwrap();
        assert_eq!(holder(&c, &ff), Some(4242));
    }

    #[test]
    fn managed_policies() {
        let f = Fake::new("br-pol");
        f.file("/etc/opt/chrome/policies/managed/corp.json", r#"{"AudioCaptureAllowed": false, "VideoCaptureAllowed": false, "VideoCaptureAllowedUrls": ["https://meet.google.com"]}"#);
        f.file("/etc/firefox/policies/policies.json", r#"{"policies": {"Permissions": {"Camera": {"BlockNewRequests": true}}}}"#);
        let p = policies(&f.ctx());
        assert_eq!(browsers::policy_blocks(&p, Media::Mic), ["Google Chrome"]);
        assert_eq!(browsers::policy_blocks(&p, Media::Camera), ["Firefox"], "an allowed-URL list keeps Chrome's camera usable");
    }

    #[test]
    fn unblocks_a_closed_browser_and_undoes_it() {
        let f = Fake::new("br-unblock");
        let file = chrome_blocking(&f, "media_stream_mic");
        let before = std::fs::read(&file).unwrap();
        let mut c = f.ctx();
        me(&f, &mut c);
        let (v, ev) = verdict(&mut c, Media::Mic);
        assert!(matches!(v, Verdict::Site) && ev["browser"] == "Google Chrome" && ev["site"] == "Google Meet");
        let mut j = Journal::new("t", None);
        assert!(matches!(unblock(&mut c, &mut j, Media::Mic, "unblock_site_microphone"), Applied(_)));
        assert!(matches!(verdict(&mut c, Media::Mic).0, Verdict::Ok));
        assert!(f.calls().iter().all(|k| !k.starts_with("kill")), "nothing was running, nothing closed");
        let Undo::Browser { exe, .. } = &j.entries[0].undo else { panic!() };
        assert_eq!(exe, "google-chrome");
        c.undo(&j.entries[0].undo).unwrap();
        let back: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        assert_eq!(back, serde_json::from_slice::<Value>(&before).unwrap(), "undo puts the block back");
    }

    #[test]
    fn an_open_browser_is_left_alone_when_the_user_says_no() {
        let f = Fake::new("br-open");
        let file = chrome_blocking(&f, "media_stream_camera");
        let before = std::fs::read(&file).unwrap();
        let mut c = f.ctx();
        let s = me(&f, &mut c);
        std::os::unix::fs::symlink("host-77", f.dir.join("home/me/.config/google-chrome/SingletonLock")).unwrap();
        f.file("/proc/77/status", &format!("Uid:\t{}\t0\t0\t0\n", s.uid));
        c.answers.insert("confirm_close_browser".into(), "no".into());
        let mut j = Journal::new("t", None);
        assert_eq!(unblock(&mut c, &mut j, Media::Camera, "unblock_site_camera"), Skipped("You chose to keep Google Chrome open.".into()));
        assert!(j.entries.is_empty() && f.calls().is_empty());
        assert_eq!(std::fs::read(&file).unwrap(), before);
        assert!(c.undo(&Undo::Browser { exe: "google-chrome".into(), saved: browsers::Saved { file: file.clone(), ..Default::default() } }).is_err(), "no undo while it runs");
    }
}
