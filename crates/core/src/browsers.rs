//! Browser site permissions for the microphone and camera: which video-call websites a browser blocks, and the browser-wide
//! "sites can't ask" default. Pure file formats and edits (unit-tested on any OS); the OS side (whose folders, is the
//! browser running, closing and reopening it) is `win/browser.rs` and `linux/browser.rs`.
//!
//! - Chromium (Chrome, Edge, Brave, Vivaldi, Opera): the profile's `Preferences` JSON,
//!   `profile.content_settings.exceptions.media_stream_mic|media_stream_camera` (key "<primary pattern>,<secondary pattern>",
//!   value `{"setting": n, ...}`) and `profile.default_content_setting_values.<same>`; ContentSetting 1 allow, 2 block,
//!   3 ask (components/content_settings/core/common/content_settings.h). No exception / no default = ask.
//! - Firefox: `permissions.sqlite` table `moz_perms` (origin, type "microphone"|"camera", permission 1 allow / 2 deny,
//!   expireType 0 never / 1 session / 2 time) and `prefs.js` `permissions.default.microphone|camera` (2 = block).
//!
//! Reads never lock or change a file (Firefox's database is read from a copy). Edits need the browser closed: Chromium
//! and Firefox keep these settings in memory and write them back on exit.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Media {
    Mic,
    Camera,
}

impl Media {
    /// The fix found nothing left to do. Whole sentences per device, so each one translates as it is (i18n.rs).
    pub fn none_blocked(self) -> &'static str {
        match self {
            Media::Mic => "No browser blocks the microphone any more.",
            Media::Camera => "No browser blocks the camera any more.",
        }
    }
    /// What the fix did: the block removed for `sites` ("" = every website) in `browsers`.
    pub fn unblocked(self, sites: &str, browsers: &str) -> String {
        match (self, sites.is_empty()) {
            (Media::Mic, true) => format!("Removed the block on the microphone for websites in {browsers}. The next time a site asks to use the microphone, choose Allow."),
            (Media::Mic, false) => format!("Removed the block on the microphone for {sites} in {browsers}. The next time the site asks to use the microphone, choose Allow."),
            (Media::Camera, true) => format!("Removed the block on the camera for websites in {browsers}. The next time a site asks to use the camera, choose Allow."),
            (Media::Camera, false) => format!("Removed the block on the camera for {sites} in {browsers}. The next time the site asks to use the camera, choose Allow."),
        }
    }
    /// The offer to set an explicit Allow for `hosts` (`confirm_allow_site_media`), one short line (`SHORT_LINE`, issue
    /// #57): the call service's name for its hosts, the browser's short name. `open`: the browser must close for it.
    pub fn allow_question(kinds: &[Media], hosts: &[String], browser: &str, open: bool) -> String {
        let (sites, browser) = (site_names(hosts), browser.strip_prefix("Google ").or_else(|| browser.strip_prefix("Microsoft ")).unwrap_or(browser));
        let ask = match kinds {
            [Media::Mic] => format!("Allow the microphone for {sites} in {browser}?"),
            [Media::Camera] => format!("Allow the camera for {sites} in {browser}?"),
            _ => format!("Allow the camera and microphone for {sites} in {browser}?"),
        };
        if open { [ask, format!("{browser} will close and reopen.")].join(" ") } else { ask }
    }
    /// What the yes to `allow_question` did.
    pub fn allowed(kinds: &[Media], hosts: &[String], browser: &str) -> String {
        let sites = site_names(hosts);
        match kinds {
            [Media::Mic] => format!("Allowed the microphone for {sites} in {browser}. Reload the call page."),
            [Media::Camera] => format!("Allowed the camera for {sites} in {browser}. Reload the call page."),
            _ => format!("Allowed the camera and microphone for {sites} in {browser}. Reload the call page."),
        }
    }
    /// Chromium content-settings type.
    pub fn chromium(self) -> &'static str {
        match self {
            Media::Mic => "media_stream_mic",
            Media::Camera => "media_stream_camera",
        }
    }
    /// Firefox permission type (moz_perms.type, `permissions.default.<type>`).
    pub fn firefox(self) -> &'static str {
        match self {
            Media::Mic => "microphone",
            Media::Camera => "camera",
        }
    }
    /// Chromium policy that switches capture off for every site (0 = off).
    pub fn chromium_policy(self) -> &'static str {
        match self {
            Media::Mic => "AudioCaptureAllowed",
            Media::Camera => "VideoCaptureAllowed",
        }
    }
    /// Firefox policy key under Permissions.
    pub fn firefox_policy(self) -> &'static str {
        match self {
            Media::Mic => "Microphone",
            Media::Camera => "Camera",
        }
    }
}

/// Video-call websites, as (domain, name): a host matches its domain and every subdomain of it. The one list.
pub const CALL_SITES: &[(&str, &str)] = &[
    ("meet.google.com", "Google Meet"),
    ("teams.microsoft.com", "Microsoft Teams"),
    ("teams.live.com", "Microsoft Teams"),
    ("teams.cloud.microsoft", "Microsoft Teams"),
    ("zoom.us", "Zoom"),
    ("webex.com", "Webex"),
    ("meet.jit.si", "Jitsi Meet"),
    ("whereby.com", "Whereby"),
    ("discord.com", "Discord"),
    ("web.whatsapp.com", "WhatsApp"),
    ("messenger.com", "Messenger"),
    ("facebook.com", "Facebook"),
];

/// A call service's desktop app and its process names per system (case-insensitive).
pub struct CallApp {
    pub name: &'static str,
    pub windows: &'static [&'static str],
    pub macos: &'static [&'static str],
    pub linux: &'static [&'static str],
}

/// Desktop apps of call services; Meet, Whereby and Jitsi have none (browser only). Windows (any case): ms-teams.exe new Teams,
/// Teams.exe classic (MC1189656); CiscoCollabHost.exe the Webex App, webexhost.exe its meetings (help.webex.com dluqwo).
/// macOS: zoom.us.app/Contents/MacOS/zoom.us. Linux: teams-for-linux (the unofficial client; Microsoft has none).
pub const CALL_APPS: &[CallApp] = &[
    CallApp { name: "Zoom", windows: &["zoom.exe"], macos: &["zoom.us"], linux: &["zoom"] },
    CallApp { name: "Microsoft Teams", windows: &["ms-teams.exe", "teams.exe"], macos: &["MSTeams", "Microsoft Teams"], linux: &["teams-for-linux"] },
    CallApp { name: "Webex", windows: &["ciscocollabhost.exe", "webexhost.exe"], macos: &["Webex"], linux: &[] },
    CallApp { name: "Discord", windows: &["discord.exe"], macos: &["Discord"], linux: &["discord"] },
    CallApp { name: "Slack", windows: &["slack.exe"], macos: &["Slack"], linux: &["slack"] },
];

/// The call apps among the running processes `procs`, by this system's names (`names`, e.g. `|a| a.windows`).
pub fn call_apps_in(procs: &[String], names: fn(&CallApp) -> &'static [&'static str]) -> Vec<&'static str> {
    CALL_APPS.iter().filter(|a| names(a).iter().any(|n| procs.iter().any(|p| p.eq_ignore_ascii_case(n)))).map(|a| a.name).collect()
}

/// "Microsoft Edge", "Microsoft Edge and Google Chrome".
pub fn and(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// `hosts` by their call service's name ("teams.microsoft.com", "teams.live.com" -> "Microsoft Teams"), else as they are.
fn site_names(hosts: &[String]) -> String {
    let mut names: Vec<String> = vec![];
    for n in hosts.iter().map(|h| call_site(h, false).map_or_else(|| h.clone(), String::from)) {
        if !names.contains(&n) {
            names.push(n);
        }
    }
    and(&names)
}

/// The call site `host` belongs to; `wildcard`: the pattern covers every subdomain of `host` too (Chromium "[*.]").
pub fn call_site(host: &str, wildcard: bool) -> Option<&'static str> {
    let h = host.trim_end_matches('.').to_ascii_lowercase();
    CALL_SITES
        .iter()
        .find(|(d, _)| h == *d || h.ends_with(&format!(".{d}")) || (wildcard && !h.is_empty() && d.ends_with(&format!(".{h}"))))
        .map(|(_, n)| *n)
}

/// Which sites count: None = the video-call sites (by name), Some("*") = any site, Some(host) = that host (and, for a
/// wildcard pattern, any pattern covering it). The name is the site's name or host.
pub fn site_name(host: &str, wildcard: bool, only: Option<&str>) -> Option<String> {
    match only {
        None => call_site(host, wildcard).map(String::from),
        Some("*") => Some(host.to_string()),
        Some(o) => {
            let (o, h) = (o.trim_end_matches('.').to_ascii_lowercase(), host.trim_end_matches('.').to_ascii_lowercase());
            (h == o || h.ends_with(&format!(".{o}")) || (wildcard && o.ends_with(&format!(".{h}")))).then_some(o)
        }
    }
}

/// The plain host of a website the user or the AI names ("https://Meet.Google.com/abc" -> "meet.google.com"); None
/// unless it is a host name.
pub fn origin_host(s: &str) -> Option<String> {
    let h = host_of(s.trim()).0.to_ascii_lowercase();
    (!h.is_empty() && h.contains('.') && h.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')).then_some(h)
}

/// Host of a URL-ish pattern or origin ("https://[*.]zoom.us:443", "https://meet.google.com^userContextId=1"), and
/// whether it is a Chromium subdomain wildcard.
fn host_of(pattern: &str) -> (String, bool) {
    let p = pattern.split('^').next().unwrap_or("");
    let p = p.split_once("://").map_or(p, |(_, rest)| rest);
    let (p, wild) = p.strip_prefix("[*.]").map_or((p, false), |r| (r, true));
    (p.split([':', '/']).next().unwrap_or("").to_string(), wild)
}

const BLOCK: i64 = 2;

/// One blocked call site: the Chromium exception key or Firefox origin, and the site's name.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Block {
    pub key: String,
    pub site: String,
}

/// What a Chromium `Preferences` blocks for `m`: the browser-wide default, and call sites set to block.
pub fn chromium_blocks(prefs: &Value, m: Media, only: Option<&str>) -> (bool, Vec<Block>) {
    let all = prefs["profile"]["default_content_setting_values"][m.chromium()].as_i64() == Some(BLOCK);
    let sites = prefs["profile"]["content_settings"]["exceptions"][m.chromium()]
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(_, v)| v["setting"].as_i64() == Some(BLOCK))
        .filter_map(|(k, _)| {
            let (h, wild) = host_of(k.split(',').next().unwrap_or(""));
            Some(Block { key: k.clone(), site: site_name(&h, wild, only)? })
        })
        .collect();
    (all, sites)
}

/// Pointer paths (as segments: keys hold '/' and '.') of what unblocking `m` removes: the default and the blocked sites.
fn chromium_paths(all: bool, sites: &[Block], m: Media) -> Vec<Vec<String>> {
    let p = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let mut out: Vec<Vec<String>> = sites.iter().map(|b| p(&["profile", "content_settings", "exceptions", m.chromium(), &b.key])).collect();
    if all {
        out.push(p(&["profile", "default_content_setting_values", m.chromium()]));
    }
    out
}

fn get<'a>(v: &'a Value, path: &[String]) -> Option<&'a Value> {
    path.iter().try_fold(v, |v, k| v.get(k))
}

/// Sets (Some) or removes (None) the value at `path`, creating parent objects; false if a parent is not an object.
fn set(v: &mut Value, path: &[String], new: Option<Value>) -> bool {
    let Some((last, parents)) = path.split_last() else { return false };
    let mut cur = v;
    for k in parents {
        let Some(o) = cur.as_object_mut() else { return false };
        cur = o.entry(k.clone()).or_insert_with(|| json!({}));
    }
    let Some(o) = cur.as_object_mut() else { return false };
    match new {
        Some(x) => {
            o.insert(last.clone(), x);
        }
        None => {
            o.remove(last);
        }
    }
    true
}

/// A Firefox `moz_perms` row (what the undo puts back).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct PermRow {
    pub origin: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub permission: i64,
    pub expire_type: i64,
    pub expire_time: i64,
    pub modification_time: i64,
}

/// Rows of a Firefox permissions.sqlite. Read from a copy in `tmp` (with its -wal), so a running Firefox is never locked.
pub fn firefox_rows(db: &Path, tmp: &Path) -> Result<Vec<PermRow>, String> {
    let _ = std::fs::create_dir_all(tmp);
    let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
    let copy = tmp.join(format!("perms-{}-{n}.sqlite", std::process::id()));
    let wal = |p: &Path| PathBuf::from(format!("{}-wal", p.display()));
    let r = (|| {
        std::fs::write(&copy, std::fs::read(db).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        if let Ok(w) = std::fs::read(wal(db)) {
            std::fs::write(wal(&copy), w).map_err(|e| e.to_string())?;
        }
        rows_of(&rusqlite::Connection::open(&copy).map_err(|e| e.to_string())?)
    })();
    for p in [wal(&copy), PathBuf::from(format!("{}-shm", copy.display())), copy] {
        let _ = std::fs::remove_file(p);
    }
    r
}

fn rows_of(c: &rusqlite::Connection) -> Result<Vec<PermRow>, String> {
    let mut s = c.prepare("SELECT origin, type, permission, expireType, expireTime, modificationTime FROM moz_perms").map_err(|e| e.to_string())?;
    let rows = s
        .query_map([], |r| {
            Ok(PermRow { origin: r.get(0)?, kind: r.get(1)?, permission: r.get(2)?, expire_type: r.get(3)?, expire_time: r.get(4)?, modification_time: r.get(5)? })
        })
        .map_err(|e| e.to_string())?;
    rows.collect::<Result<_, _>>().map_err(|e| e.to_string())
}

/// Call sites a Firefox profile blocks for `m`: deny rows that have not expired (`now_ms`: expireTime is in ms).
pub fn firefox_blocks(rows: &[PermRow], m: Media, now_ms: i64, only: Option<&str>) -> Vec<Block> {
    rows.iter()
        .filter(|r| r.kind == m.firefox() && r.permission == BLOCK && !(r.expire_type == 2 && r.expire_time < now_ms))
        .filter_map(|r| Some(Block { key: r.origin.clone(), site: site_name(&host_of(&r.origin).0, false, only)? }))
        .collect()
}

/// prefs.js lines that set `permissions.default.<type>` to block.
pub fn firefox_default_lines(prefs_js: &str, m: Media) -> Vec<String> {
    let name = format!("\"permissions.default.{}\"", m.firefox());
    prefs_js
        .lines()
        .filter(|l| {
            let l = l.trim();
            l.strip_prefix("user_pref(").and_then(|r| r.strip_prefix(&name)).and_then(|r| r.trim_start().strip_prefix(',')).is_some_and(|v| v.trim().trim_end_matches(';').trim_end_matches(')').trim() == "2")
        })
        .map(String::from)
        .collect()
}

/// One browser profile and what it blocks.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Profile {
    pub browser: String,
    pub exe: String,
    pub profile: String,
    /// Chromium `Preferences`, or Firefox `permissions.sqlite`.
    pub file: PathBuf,
    /// Firefox `prefs.js`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefs_js: Option<PathBuf>,
    pub all_sites: bool,
    pub sites: Vec<Block>,
}

impl Profile {
    pub fn blocks(&self) -> bool {
        self.all_sites || !self.sites.is_empty()
    }
}

/// A browser Autoheal knows: where its profiles live (under LocalAppData or the roaming AppData) and its policy key.
pub struct Browser {
    pub name: &'static str,
    pub exe: &'static str,
    pub roaming: bool,
    pub dir: &'static str,
    pub firefox: bool,
    /// Under Software\Policies (HKLM and HKCU).
    pub policy: Option<&'static str>,
}

const fn b(name: &'static str, exe: &'static str, roaming: bool, dir: &'static str, policy: Option<&'static str>) -> Browser {
    Browser { name, exe, roaming, dir, firefox: false, policy }
}

pub const BROWSERS: &[Browser] = &[
    b("Google Chrome", "chrome.exe", false, r"Google\Chrome\User Data", Some(r"Google\Chrome")),
    b("Microsoft Edge", "msedge.exe", false, r"Microsoft\Edge\User Data", Some(r"Microsoft\Edge")),
    b("Brave", "brave.exe", false, r"BraveSoftware\Brave-Browser\User Data", Some(r"BraveSoftware\Brave")),
    b("Vivaldi", "vivaldi.exe", false, r"Vivaldi\User Data", None),
    b("Opera", "opera.exe", true, r"Opera Software\Opera Stable", None),
    b("Opera GX", "opera.exe", true, r"Opera Software\Opera GX Stable", None),
    Browser { name: "Firefox", exe: "firefox.exe", roaming: true, dir: r"Mozilla\Firefox", firefox: true, policy: Some(r"Mozilla\Firefox") },
];

/// Chromium profile folders in a user-data folder: the folder itself (Opera keeps its profile there) and each subfolder
/// with a `Preferences` file, except the internal System and Guest profiles.
fn chromium_profiles(dir: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.join("Preferences").is_file() && !matches!(p.file_name().and_then(|n| n.to_str()), Some("System Profile" | "Guest Profile")))
        .collect();
    out.sort();
    if dir.join("Preferences").is_file() {
        out.insert(0, dir.to_path_buf());
    }
    out
}

/// Profile folders listed in Firefox's profiles.ini (`Path=`, relative to `dir` when `IsRelative=1`).
pub fn firefox_profiles(ini: &str, dir: &Path) -> Vec<PathBuf> {
    let mut out = vec![];
    let (mut path, mut rel) = (None::<String>, true);
    let mut flush = |path: &mut Option<String>, rel: bool| {
        if let Some(p) = path.take() {
            // Relative paths use '/' on every OS; absolute ones the OS's own form.
            out.push(if rel { p.split('/').fold(dir.to_path_buf(), |d, s| d.join(s)) } else { PathBuf::from(p) });
        }
    };
    for l in ini.lines().map(str::trim) {
        if l.starts_with('[') {
            flush(&mut path, rel);
            rel = true;
        } else if let Some(v) = l.strip_prefix("Path=") {
            path = Some(v.to_string());
        } else if let Some(v) = l.strip_prefix("IsRelative=") {
            rel = v.trim() != "0";
        }
    }
    flush(&mut path, rel);
    out.dedup();
    out
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// Every profile of every browser installed for the user whose LocalAppData / roaming AppData are given, with what it
/// blocks for `m` (`only`: see `site_name`). Unreadable or unknown files are skipped (never guessed at).
pub fn scan(local: &Path, roaming: &Path, tmp: &Path, m: Media, only: Option<&str>) -> Vec<Profile> {
    let dirs: Vec<(&Browser, PathBuf)> = BROWSERS.iter().map(|b| (b, if b.roaming { roaming } else { local }.join(b.dir))).collect();
    scan_dirs(&dirs, tmp, m, only)
}

/// `scan` over (browser, its profile folder) pairs (Linux: folders under the user's home).
pub fn scan_dirs(dirs: &[(&Browser, PathBuf)], tmp: &Path, m: Media, only: Option<&str>) -> Vec<Profile> {
    let mut out = vec![];
    for &(br, ref dir) in dirs {
        let profile = |file: PathBuf, prefs_js, all_sites, sites| Profile {
            browser: br.name.into(),
            exe: br.exe.into(),
            profile: file.parent().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            file,
            prefs_js,
            all_sites,
            sites,
        };
        if br.firefox {
            let ini = std::fs::read_to_string(dir.join("profiles.ini")).unwrap_or_default();
            for p in firefox_profiles(&ini, &dir) {
                let db = p.join("permissions.sqlite");
                let sites = if db.is_file() { firefox_rows(&db, tmp).map(|r| firefox_blocks(&r, m, now_ms(), only)).unwrap_or_default() } else { vec![] };
                let js = p.join("prefs.js");
                // is_file: a FIFO or device put in its place would block the read.
                let all = js.is_file() && std::fs::read_to_string(&js).is_ok_and(|t| !firefox_default_lines(&t, m).is_empty());
                if db.is_file() || js.is_file() {
                    out.push(profile(db, Some(js), all, sites));
                }
            }
        } else {
            for p in chromium_profiles(&dir) {
                let file = p.join("Preferences");
                let Some(v) = std::fs::read(&file).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()).filter(|v| v["profile"].is_object()) else { continue };
                let (all, sites) = chromium_blocks(&v, m, only);
                out.push(profile(file, None, all, sites));
            }
        }
    }
    out
}

/// What unblocking changes, as it is before the change: the undo record. Chromium: the removed JSON values; Firefox:
/// the deleted rows and prefs.js lines.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Saved {
    pub file: PathBuf,
    #[serde(default)]
    pub json: Vec<(Vec<String>, Option<Value>)>,
    #[serde(default)]
    pub rows: Vec<PermRow>,
    #[serde(default)]
    pub prefs_js: Option<PathBuf>,
    #[serde(default)]
    pub lines: Vec<String>,
    /// What the change writes at each `json` path (`allow`); None = it removes them (`unblock`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub set: Option<Value>,
    /// Firefox rows the change adds (`allow`), deleted again by the undo.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub added: Vec<PermRow>,
}

const ALLOW: i64 = 1;

/// Microseconds since 1601 as a string: how Chromium stores a time (base/json/values_util.cc TimeToValue).
fn chromium_now() -> String {
    (now_ms() * 1000 + 11_644_473_600_000_000).to_string()
}

/// Reads, as it is now (browser closed), what an explicit Allow of `m` for `hosts` (https, default port) replaces in
/// `p`: the undo record, with the Allow to write. Chromium: the exception `https://<host>:443,*` = `{setting: 1}`;
/// Firefox: a never-expiring `moz_perms` row with permission 1 in place of any row for that origin and type.
pub fn allow_saved(p: &Profile, m: Media, hosts: &[String]) -> Result<Saved, String> {
    let mut s = Saved { file: p.file.clone(), ..Default::default() };
    if p.prefs_js.is_none() {
        let v = read_prefs(&p.file)?;
        s.json = hosts
            .iter()
            .map(|h| {
                let path: Vec<String> = ["profile", "content_settings", "exceptions", m.chromium(), &format!("https://{h}:443,*")].iter().map(|x| x.to_string()).collect();
                let old = get(&v, &path).cloned();
                (path, old)
            })
            .collect();
        s.set = Some(json!({"last_modified": chromium_now(), "setting": ALLOW}));
    } else {
        // A missing database is Firefox's to create (with its schema); opening it here would leave an empty file.
        if !p.file.is_file() {
            return Err("no permissions file in this Firefox profile yet".into());
        }
        let c = rusqlite::Connection::open(&p.file).map_err(|e| e.to_string())?;
        let origins: Vec<String> = hosts.iter().map(|h| format!("https://{h}")).collect();
        s.rows = rows_of(&c)?.into_iter().filter(|r| r.kind == m.firefox() && origins.contains(&r.origin)).collect();
        s.added = origins.into_iter().map(|origin| PermRow { origin, kind: m.firefox().into(), permission: ALLOW, expire_type: 0, expire_time: 0, modification_time: now_ms() }).collect();
    }
    Ok(s)
}

/// Writes what `allow_saved` recorded (browser closed).
pub fn allow(s: &Saved) -> Result<(), String> {
    apply(s, false)
}

fn read_prefs(file: &Path) -> Result<Value, String> {
    let v: Value = serde_json::from_slice(&std::fs::read(file).map_err(|e| e.to_string())?).map_err(|e| format!("not JSON: {e}"))?;
    if v["profile"].is_object() { Ok(v) } else { Err("not a browser profile's settings file".into()) }
}

/// Writes next to `file` and renames over it, so a failure never leaves a half-written file.
/// The new file keeps the replaced one's permissions and, on Unix, its owner and group: the browser must still be able to
/// write its own settings. If the owner can't be kept, nothing is replaced.
fn write_atomic(file: &Path, data: &[u8]) -> Result<(), String> {
    let tmp = PathBuf::from(format!("{}.autoheal-tmp", file.display()));
    let keep = |_| {
        let m = std::fs::metadata(file)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            std::os::unix::fs::chown(&tmp, Some(m.uid()), Some(m.gid()))?;
        }
        std::fs::set_permissions(&tmp, m.permissions())
    };
    std::fs::write(&tmp, data).and_then(keep).and_then(|_| std::fs::rename(&tmp, file)).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        e.to_string()
    })
}

/// Reads, as they are now (browser closed), the values `unblock` removes for what `p` found blocked: the journal's undo
/// record. Nothing is changed.
pub fn saved(p: &Profile, m: Media) -> Result<Saved, String> {
    let mut s = Saved { file: p.file.clone(), ..Default::default() };
    let keys: Vec<&String> = p.sites.iter().map(|b| &b.key).collect();
    if p.prefs_js.is_none() {
        let v = read_prefs(&p.file)?;
        let (all, sites) = chromium_blocks(&v, m, Some("*"));
        let sites: Vec<Block> = sites.into_iter().filter(|b| keys.contains(&&b.key)).collect();
        s.json = chromium_paths(all && p.all_sites, &sites, m).into_iter().map(|path| (path.clone(), get(&v, &path).cloned())).collect();
    } else {
        if p.file.is_file() && !keys.is_empty() {
            let c = rusqlite::Connection::open(&p.file).map_err(|e| e.to_string())?;
            let now: Vec<String> = firefox_blocks(&rows_of(&c)?, m, now_ms(), Some("*")).into_iter().map(|b| b.key).collect();
            s.rows = rows_of(&c)?.into_iter().filter(|r| r.kind == m.firefox() && r.permission == BLOCK && now.contains(&r.origin) && keys.contains(&&r.origin)).collect();
        }
        if let (Some(js), true) = (&p.prefs_js, p.all_sites) {
            s.lines = std::fs::read_to_string(js).map(|t| firefox_default_lines(&t, m)).unwrap_or_default();
            s.prefs_js = Some(js.clone());
        }
    }
    Ok(s)
}

/// Removes exactly what `s` recorded (browser closed): the sites go back to "ask", the browser asks again on next use.
pub fn unblock(s: &Saved) -> Result<(), String> {
    apply(s, false)
}

/// Puts back what `s` recorded (the journal's undo; browser closed).
pub fn restore(s: &Saved) -> Result<(), String> {
    apply(s, true)
}

fn apply(s: &Saved, back: bool) -> Result<(), String> {
    if !s.json.is_empty() {
        let mut v = read_prefs(&s.file)?;
        for (path, old) in &s.json {
            if !set(&mut v, path, if back { old.clone() } else { s.set.clone() }) {
                return Err("unexpected settings file layout".into());
            }
        }
        write_atomic(&s.file, &serde_json::to_vec(&v).map_err(|e| e.to_string())?)?;
    }
    if !s.rows.is_empty() || !s.added.is_empty() {
        let c = rusqlite::Connection::open(&s.file).map_err(|e| e.to_string())?;
        // The undo takes out what the change added before putting the old rows back.
        if back {
            for r in &s.added {
                c.execute("DELETE FROM moz_perms WHERE origin = ?1 AND type = ?2 AND permission = ?3", rusqlite::params![r.origin, r.kind, r.permission]).map_err(|e| e.to_string())?;
            }
        }
        for r in &s.rows {
            let res = if back {
                // Only when no row for that origin and type exists (the user may have chosen something since).
                c.execute(
                    "INSERT INTO moz_perms (origin, type, permission, expireType, expireTime, modificationTime) SELECT ?1, ?2, ?3, ?4, ?5, ?6 WHERE NOT EXISTS (SELECT 1 FROM moz_perms WHERE origin = ?1 AND type = ?2)",
                    rusqlite::params![r.origin, r.kind, r.permission, r.expire_type, r.expire_time, r.modification_time],
                )
            } else {
                c.execute("DELETE FROM moz_perms WHERE origin = ?1 AND type = ?2 AND permission = ?3", rusqlite::params![r.origin, r.kind, r.permission])
            };
            res.map_err(|e| e.to_string())?;
        }
        if !back {
            for r in &s.added {
                c.execute(
                    "INSERT INTO moz_perms (origin, type, permission, expireType, expireTime, modificationTime) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    rusqlite::params![r.origin, r.kind, r.permission, r.expire_type, r.expire_time, r.modification_time],
                )
                .map_err(|e| e.to_string())?;
            }
        }
    }
    if let (Some(js), false) = (&s.prefs_js, s.lines.is_empty()) {
        let text = std::fs::read_to_string(js).map_err(|e| e.to_string())?;
        let mut lines: Vec<&str> = text.lines().filter(|l| back || !s.lines.iter().any(|x| x == l)).collect();
        if back {
            lines.extend(s.lines.iter().filter(|x| !text.lines().any(|l| l == x.as_str())).map(String::as_str));
        }
        write_atomic(js, (lines.join("\n") + "\n").as_bytes())?;
    }
    Ok(())
}

/// One check of every browser for `m`: profiles that block it (the browser used most recently for calls first),
/// browsers whose policy blocks it, and the browsers found.
#[derive(Serialize, Debug, Default, Clone)]
pub struct Check {
    pub blocked: Vec<Profile>,
    pub policy: Vec<String>,
    pub browsers: Vec<String>,
}

/// `used`: Windows' record of desktop apps that used the device ([{name: "C:#...#msedge.exe", start, stop}]);
/// `policies`: [{browser, name, value, urls}] read from Software\Policies.
pub fn check(profiles: Vec<Profile>, policies: &Value, used: &Value, m: Media) -> Check {
    let last = |exe: &str| {
        crate::winlogic::ps_items(used).iter().filter(|u|u["name"].as_str().is_some_and(|n| n.to_ascii_lowercase().ends_with(&format!("#{exe}")))).filter_map(|u| u["start"].as_i64()).max().unwrap_or(0)
    };
    let mut browsers: Vec<String> = profiles.iter().map(|p| p.browser.clone()).collect();
    browsers.dedup();
    let mut blocked: Vec<Profile> = profiles.into_iter().filter(Profile::blocks).collect();
    blocked.sort_by_key(|p| std::cmp::Reverse(last(&p.exe)));
    let policy = policy_blocks(policies, m);
    Check { blocked, policy, browsers }
}

/// Browsers whose policy blocks `m` everywhere: Chromium `<Audio|Video>CaptureAllowed` = 0 with no allowed-URL list,
/// Firefox `Permissions\<Microphone|Camera>\BlockNewRequests` = 1.
pub fn policy_blocks(policies: &Value, m: Media) -> Vec<String> {
    let mut out: Vec<String> = crate::winlogic::ps_items(policies)
        .iter()
        .filter(|p| {
            let (name, value) = (p["name"].as_str().unwrap_or(""), p["value"].as_i64());
            (name == m.chromium_policy() && value == Some(0) && p["urls"].as_i64().unwrap_or(0) == 0) || (name == format!("{}\\BlockNewRequests", m.firefox_policy()) && value == Some(1))
        })
        .filter_map(|p| p["browser"].as_str().map(String::from))
        .collect();
    out.dedup();
    out
}

pub enum Verdict {
    /// The browser asks no site (browser-wide default set to block).
    AllSites,
    /// A video-call site is blocked.
    Site,
    /// A policy blocks it; Autoheal only reports.
    Policy,
    Ok,
}

impl Check {
    /// The finding to report (fixable ones first) and its evidence; `browser` and `site` fill the rule's text.
    pub fn verdict(&self) -> (Verdict, Value) {
        let all = self.blocked.iter().find(|p| p.all_sites);
        let site = self.blocked.iter().find(|p| !p.sites.is_empty());
        let mut ev = json!({"blocked": self.blocked, "policy": self.policy, "browsers": self.browsers});
        let (v, browser, name) = match (all, site, self.policy.first()) {
            (Some(p), ..) => (Verdict::AllSites, p.browser.clone(), String::new()),
            (None, Some(p), _) => (Verdict::Site, p.browser.clone(), p.sites[0].site.clone()),
            (None, None, Some(b)) => (Verdict::Policy, b.clone(), String::new()),
            _ => (Verdict::Ok, String::new(), String::new()),
        };
        ev["browser"] = json!(browser);
        ev["site"] = json!(name);
        (v, ev)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn call_apps_by_process_name() {
        let procs = |p: &[&str]| p.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(call_apps_in(&procs(&["ms-teams.exe", "chrome.exe"]), |a| a.windows), ["Microsoft Teams"], "the new Teams client");
        assert_eq!(call_apps_in(&procs(&["zoom.exe", "teams.exe"]), |a| a.windows), ["Zoom", "Microsoft Teams"], "any case; classic Teams");
        assert!(call_apps_in(&procs(&["msedge.exe", "zoom.us"]), |a| a.windows).is_empty(), "another system's name doesn't count");
        assert_eq!(call_apps_in(&procs(&["zoom.us", "MSTeams"]), |a| a.macos), ["Zoom", "Microsoft Teams"]);
    }

    /// A trimmed real-looking Chrome/Edge Preferences file (other settings kept, so edits must leave them alone).
    fn prefs(mic: Value, cam: Value, default: Value) -> Value {
        json!({
            "browser": {"has_seen_welcome_page": true, "window_placement": {"bottom": 1032, "left": 10, "maximized": true}},
            "profile": {
                "name": "Persona 1",
                "content_settings": {"exceptions": {
                    "media_stream_mic": mic, "media_stream_camera": cam,
                    "notifications": {"https://meet.google.com:443,*": {"last_modified": "13377777777777777", "setting": 2}},
                    "media_engagement": {"https://meet.google.com:443,*": {"expiration": "0", "last_modified": "13377777777777777", "model": 0, "setting": {"hasHighScore": false, "visits": 3}}}
                }},
                "default_content_setting_values": default,
                "exit_type": "Normal"
            },
            "session": {"restore_on_startup": 1}
        })
    }
    fn ex(setting: i64) -> Value {
        json!({"last_modified": "13377777777777777", "setting": setting})
    }

    /// A rewritten settings file keeps the owner, group and mode of the one it replaces.
    #[cfg(unix)]
    #[test]
    fn writes_keep_owner_and_mode() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let d = std::env::temp_dir().join(format!("autoheal-wa-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let f = d.join("Preferences");
        std::fs::write(&f, b"{}").unwrap();
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o600)).unwrap();
        let before = std::fs::metadata(&f).unwrap();
        write_atomic(&f, b"{\"x\":1}").unwrap();
        let after = std::fs::metadata(&f).unwrap();
        assert_eq!((after.uid(), after.gid(), after.mode() & 0o7777), (before.uid(), before.gid(), 0o600));
        assert_eq!(std::fs::read(&f).unwrap(), b"{\"x\":1}");
        assert!(!d.join("Preferences.autoheal-tmp").exists());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn sites_and_patterns() {
        assert_eq!(call_site("meet.google.com", false), Some("Google Meet"));
        assert_eq!(call_site("us02web.zoom.us", false), Some("Zoom"));
        assert_eq!(call_site("google.com", false), None);
        assert_eq!(call_site("google.com", true), Some("Google Meet"), "[*.]google.com covers meet.google.com");
        assert_eq!(call_site("notzoom.us", false), None);
        assert_eq!(host_of("https://[*.]zoom.us:443"), ("zoom.us".into(), true));
        assert_eq!(host_of("https://meet.google.com^userContextId=2"), ("meet.google.com".into(), false));
        assert_eq!(host_of("[*.]webex.com"), ("webex.com".into(), true));
        assert_eq!(origin_host("https://Meet.Google.com/abc-defg"), Some("meet.google.com".into()));
        assert_eq!(origin_host("meet.google.com"), Some("meet.google.com".into()));
        assert_eq!(origin_host("*"), None);
        assert_eq!(origin_host("evil.com\" ; x"), None);
    }

    #[test]
    fn chromium_block_allow_ask_and_default() {
        let mic = json!({"https://meet.google.com:443,*": ex(2), "https://app.zoom.us:443,*": ex(1), "https://teams.microsoft.com:443,*": ex(3), "https://example.com:443,*": ex(2)});
        let v = prefs(mic, json!({"https://meet.google.com:443,*": ex(1)}), json!({"geolocation": 2}));
        let (all, sites) = chromium_blocks(&v, Media::Mic, None);
        assert!(!all);
        assert_eq!(sites, vec![Block { key: "https://meet.google.com:443,*".into(), site: "Google Meet".into() }], "allow, ask and non-call sites don't count");
        assert_eq!(chromium_blocks(&v, Media::Camera, None), (false, vec![]));
        let off = prefs(json!({}), json!({}), json!({"media_stream_camera": 2, "media_stream_mic": 1}));
        assert_eq!(chromium_blocks(&off, Media::Camera, None), (true, vec![]));
        assert_eq!(chromium_blocks(&off, Media::Mic, None), (false, vec![]));
        assert_eq!(chromium_blocks(&json!({}), Media::Mic, None), (false, vec![]), "a fresh profile asks");
        assert_eq!(chromium_blocks(&v, Media::Mic, Some("*")).1.len(), 2, "any site");
        let only = chromium_blocks(&v, Media::Mic, Some("Example.com")).1;
        assert_eq!((only.len(), only[0].site.as_str()), (1, "example.com"));
    }

    fn tmpdir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("autoheal-browsers-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn chromium_profiles_unblock_and_undo() {
        let root = tmpdir("chromium");
        let (local, roaming) = (root.join("Local"), root.join("Roaming"));
        let edge = local.join(r"Microsoft\Edge\User Data");
        let mic = json!({"https://meet.google.com:443,*": ex(2), "https://[*.]zoom.us,*": ex(2), "https://example.com:443,*": ex(2)});
        let def = prefs(mic, json!({}), json!({"media_stream_mic": 2}));
        for (dir, v) in [("Default", def.clone()), ("Profile 2", prefs(json!({"https://web.whatsapp.com:443,*": ex(2)}), json!({}), json!({}))), ("Guest Profile", def.clone()), ("System Profile", def.clone())] {
            std::fs::create_dir_all(edge.join(dir)).unwrap();
            std::fs::write(edge.join(dir).join("Preferences"), serde_json::to_vec(&v).unwrap()).unwrap();
        }
        std::fs::write(edge.join("Local State"), b"{}").unwrap();
        let opera = roaming.join(r"Opera Software\Opera Stable");
        std::fs::create_dir_all(&opera).unwrap();
        std::fs::write(opera.join("Preferences"), b"not json").unwrap();

        let found = scan(&local, &roaming, &root.join("tmp"), Media::Mic, None);
        let names: Vec<(&str, &str)> = found.iter().map(|p| (p.browser.as_str(), p.profile.as_str())).collect();
        assert_eq!(names, [("Microsoft Edge", "Default"), ("Microsoft Edge", "Profile 2")], "guest/system profiles and unreadable files skipped");
        assert!(found[0].all_sites && found[0].sites.len() == 2 && found[1].sites[0].site == "WhatsApp");

        let s = saved(&found[0], Media::Mic).unwrap();
        assert_eq!(s.json.len(), 3);
        assert!(s.json.iter().all(|(_, old)| old.is_some()));
        unblock(&s).unwrap();
        let after: Value = serde_json::from_slice(&std::fs::read(&found[0].file).unwrap()).unwrap();
        assert_eq!(chromium_blocks(&after, Media::Mic, None), (false, vec![]));
        assert_eq!(after["profile"]["content_settings"]["exceptions"]["media_stream_mic"], json!({"https://example.com:443,*": ex(2)}), "only call sites go back to ask");
        assert_eq!(after["profile"]["content_settings"]["exceptions"]["notifications"], def["profile"]["content_settings"]["exceptions"]["notifications"]);
        assert_eq!(after["session"], def["session"]);
        restore(&s).unwrap();
        let back: Value = serde_json::from_slice(&std::fs::read(&found[0].file).unwrap()).unwrap();
        assert_eq!(back, def, "undo puts the exact values back");
        let _ = std::fs::remove_dir_all(root);
    }

    const MOZ_PERMS: &str = "CREATE TABLE moz_perms ( id INTEGER PRIMARY KEY,origin TEXT,type TEXT,permission INTEGER,expireType INTEGER,expireTime INTEGER,modificationTime INTEGER);";

    #[test]
    fn firefox_profiles_unblock_and_undo() {
        let root = tmpdir("firefox");
        let ff = root.join("Roaming").join(r"Mozilla\Firefox");
        let p = ff.join("Profiles").join("abcd1234.default-release");
        std::fs::create_dir_all(&p).unwrap();
        std::fs::write(ff.join("profiles.ini"), "[Install308046B0AF4A39CB]\nDefault=Profiles/abcd1234.default-release\nLocked=1\n\n[Profile0]\nName=default-release\nIsRelative=1\nPath=Profiles/abcd1234.default-release\nDefault=1\n\n[General]\nStartWithLastProfile=1\nVersion=2\n").unwrap();
        let db = p.join("permissions.sqlite");
        let c = rusqlite::Connection::open(&db).unwrap();
        c.execute_batch(MOZ_PERMS).unwrap();
        let far = now_ms() + 86_400_000;
        for (origin, kind, perm, et, t) in [
            ("https://meet.google.com", "microphone", 2, 0, 0),
            ("https://meet.google.com", "camera", 1, 0, 0),
            ("https://app.zoom.us", "microphone", 2, 2, 1000), // expired
            ("https://teams.microsoft.com", "microphone", 2, 2, far),
            ("https://example.com", "microphone", 2, 0, 0),
            ("https://meet.google.com", "desktop-notification", 2, 0, 0),
        ] {
            c.execute("INSERT INTO moz_perms (origin, type, permission, expireType, expireTime, modificationTime) VALUES (?1, ?2, ?3, ?4, ?5, 1700000000000)", rusqlite::params![origin, kind, perm, et, t]).unwrap();
        }
        drop(c);
        std::fs::write(p.join("prefs.js"), "// Mozilla User Preferences\n\nuser_pref(\"browser.startup.page\", 3);\nuser_pref(\"permissions.default.camera\", 2);\nuser_pref(\"permissions.default.microphone\", 0);\n").unwrap();

        let found = scan(&root.join("Local"), &root.join("Roaming"), &root.join("tmp"), Media::Mic, None);
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].browser.as_str(), found[0].all_sites), ("Firefox", false));
        let sites: Vec<&str> = found[0].sites.iter().map(|b| b.site.as_str()).collect();
        assert_eq!(sites, ["Google Meet", "Microsoft Teams"], "allow, expired and non-call rows don't count");
        let cam = scan(&root.join("Local"), &root.join("Roaming"), &root.join("tmp"), Media::Camera, None);
        assert!(cam[0].all_sites && cam[0].sites.is_empty());
        assert!(std::fs::read_dir(root.join("tmp")).unwrap().next().is_none(), "the read copy is removed");

        let s = saved(&found[0], Media::Mic).unwrap();
        assert_eq!(s.rows.len(), 2);
        unblock(&s).unwrap();
        let rows = rows_of(&rusqlite::Connection::open(&db).unwrap()).unwrap();
        assert!(firefox_blocks(&rows, Media::Mic, now_ms(), None).is_empty() && rows.len() == 4);
        restore(&s).unwrap();
        let back = rows_of(&rusqlite::Connection::open(&db).unwrap()).unwrap();
        assert_eq!(firefox_blocks(&back, Media::Mic, now_ms(), None).len(), 2);
        assert!(back.contains(&s.rows[0]) && back.contains(&s.rows[1]), "rows come back exactly");

        let sc = saved(&cam[0], Media::Camera).unwrap();
        assert_eq!(sc.lines, ["user_pref(\"permissions.default.camera\", 2);"]);
        unblock(&sc).unwrap();
        let js = std::fs::read_to_string(p.join("prefs.js")).unwrap();
        assert!(!js.contains("permissions.default.camera") && js.contains("browser.startup.page"));
        restore(&sc).unwrap();
        assert!(std::fs::read_to_string(p.join("prefs.js")).unwrap().contains("user_pref(\"permissions.default.camera\", 2);"));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn allow_sets_an_explicit_allow_and_undo_puts_back_exactly() {
        let root = tmpdir("allow");
        let chrome = root.join("Local").join(r"Google\Chrome\User Data").join("Default");
        std::fs::create_dir_all(&chrome).unwrap();
        // Meet set to ask (3), Teams never decided; the camera list doesn't exist yet.
        let mut before = prefs(json!({"https://meet.google.com:443,*": ex(3)}), Value::Null, json!({}));
        before["profile"]["content_settings"]["exceptions"].as_object_mut().unwrap().remove("media_stream_camera");
        std::fs::write(chrome.join("Preferences"), serde_json::to_vec(&before).unwrap()).unwrap();
        let found = scan(&root.join("Local"), &root.join("Roaming"), &root.join("tmp"), Media::Mic, Some("*"));
        let hosts = ["meet.google.com".to_string(), "teams.live.com".to_string()];
        let (mic, cam) = (allow_saved(&found[0], Media::Mic, &hosts).unwrap(), allow_saved(&found[0], Media::Camera, &hosts).unwrap());
        assert_eq!(mic.json.iter().map(|(_, o)| o.is_some()).collect::<Vec<_>>(), [true, false], "the old ask entry is kept for the undo");
        allow(&mic).unwrap();
        allow(&cam).unwrap();
        let after: Value = serde_json::from_slice(&std::fs::read(&found[0].file).unwrap()).unwrap();
        for k in ["media_stream_mic", "media_stream_camera"] {
            for h in &hosts {
                let e = &after["profile"]["content_settings"]["exceptions"][k][format!("https://{h}:443,*")];
                assert_eq!(e["setting"], 1, "{k} {h}");
                let t: i64 = e["last_modified"].as_str().unwrap().parse().unwrap();
                assert!(t > 13_300_000_000_000_000, "Chromium time: microseconds since 1601");
            }
        }
        assert_eq!(after["profile"]["content_settings"]["exceptions"]["notifications"], before["profile"]["content_settings"]["exceptions"]["notifications"]);
        restore(&cam).unwrap();
        restore(&mic).unwrap();
        let back: Value = serde_json::from_slice(&std::fs::read(&found[0].file).unwrap()).unwrap();
        assert_eq!(back["profile"]["content_settings"]["exceptions"]["media_stream_mic"], before["profile"]["content_settings"]["exceptions"]["media_stream_mic"]);
        assert_eq!(back["profile"]["content_settings"]["exceptions"]["media_stream_camera"], json!({}), "nothing allowed is left");
        assert_eq!(back["session"], before["session"]);

        // Firefox: an expired deny row is replaced by a never-expiring allow; the undo brings the old row back.
        let ff = root.join("Roaming").join(r"Mozilla\Firefox");
        let p = ff.join("Profiles").join("x.default");
        std::fs::create_dir_all(&p).unwrap();
        std::fs::write(ff.join("profiles.ini"), "[Profile0]\nIsRelative=1\nPath=Profiles/x.default\n").unwrap();
        let db = p.join("permissions.sqlite");
        let c = rusqlite::Connection::open(&db).unwrap();
        c.execute_batch(MOZ_PERMS).unwrap();
        c.execute("INSERT INTO moz_perms (origin, type, permission, expireType, expireTime, modificationTime) VALUES ('https://meet.google.com', 'camera', 2, 2, 1000, 1)", []).unwrap();
        c.execute("INSERT INTO moz_perms (origin, type, permission, expireType, expireTime, modificationTime) VALUES ('https://example.com', 'camera', 2, 0, 0, 1)", []).unwrap();
        drop(c);
        let fx = scan(&root.join("Local"), &root.join("Roaming"), &root.join("tmp"), Media::Camera, Some("*")).into_iter().find(|p| p.browser == "Firefox").unwrap();
        let s = allow_saved(&fx, Media::Camera, &hosts[..1]).unwrap();
        assert_eq!((s.rows.len(), s.added.len()), (1, 1));
        allow(&s).unwrap();
        let rows = rows_of(&rusqlite::Connection::open(&db).unwrap()).unwrap();
        let meet: Vec<&PermRow> = rows.iter().filter(|r| r.origin == "https://meet.google.com").collect();
        assert_eq!((meet.len(), meet[0].permission, meet[0].expire_type), (1, 1, 0));
        restore(&s).unwrap();
        let back = rows_of(&rusqlite::Connection::open(&db).unwrap()).unwrap();
        assert!(back.contains(&s.rows[0]) && back.len() == 2 && !back.iter().any(|r| r.permission == 1), "{back:?}");
        let gone = Profile { file: p.join("missing.sqlite"), ..fx };
        assert!(allow_saved(&gone, Media::Camera, &hosts).is_err() && !p.join("missing.sqlite").exists(), "no database is ever created");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn allow_texts() {
        let hosts = |v: &[&str]| v.iter().map(|h| h.to_string()).collect::<Vec<String>>();
        let teams = hosts(&["teams.microsoft.com", "teams.live.com"]);
        assert_eq!(Media::allow_question(&[Media::Camera], &teams, "Google Chrome", true), "Allow the camera for Microsoft Teams in Chrome? Chrome will close and reopen.");
        assert_eq!(Media::allow_question(&[Media::Camera, Media::Mic], &hosts(&["meet.google.com"]), "Microsoft Edge", true), "Allow the camera and microphone for Google Meet in Edge? Edge will close and reopen.");
        assert_eq!(Media::allow_question(&[Media::Mic], &hosts(&["app.zoom.us", "example.org"]), "Firefox", false), "Allow the microphone for Zoom and example.org in Firefox?");
        assert_eq!(Media::allowed(&[Media::Mic], &teams, "Google Chrome"), "Allowed the microphone for Microsoft Teams in Google Chrome. Reload the call page.");
        let it = crate::i18n::tr(&Media::allow_question(&[Media::Camera], &teams, "Microsoft Edge", true), "it");
        assert_eq!(it, "Vuoi che consenta io la fotocamera per Microsoft Teams in Edge? Edge si chiuderà e si riaprirà.");
        // Issue #57: every variant, with the longest call site name and every browser, one short line in every language.
        for kinds in [&[Media::Mic][..], &[Media::Camera], &[Media::Camera, Media::Mic]] {
            for (b, open) in BROWSERS.iter().flat_map(|b| [(b.name, true), (b.name, false)]) {
                let q = Media::allow_question(kinds, &teams, b, open);
                for l in crate::i18n::locales() {
                    let t = crate::i18n::tr(&q, l);
                    assert!(t.chars().count() <= crate::SHORT_LINE && (l == crate::i18n::BASE || t != q), "{l}: {t}");
                }
            }
        }
    }

    #[test]
    fn verdict_order_recent_browser_first_and_policies() {
        let prof = |browser: &str, exe: &str, all, site: Option<&str>| Profile {
            browser: browser.into(),
            exe: exe.into(),
            profile: "Default".into(),
            file: PathBuf::new(),
            prefs_js: None,
            all_sites: all,
            sites: site.map(|s| vec![Block { key: "k".into(), site: s.into() }]).unwrap_or_default(),
        };
        let used = json!([{"name": "C:#Program Files#Google#Chrome#Application#chrome.exe", "start": 100, "stop": 200}, {"name": "C:#Program Files (x86)#Microsoft#Edge#Application#msedge.exe", "start": 300, "stop": 0}]);
        let c = check(vec![prof("Google Chrome", "chrome.exe", false, Some("Zoom")), prof("Microsoft Edge", "msedge.exe", false, Some("Google Meet"))], &json!([]), &used, Media::Mic);
        let (v, ev) = c.verdict();
        assert!(matches!(v, Verdict::Site));
        assert_eq!((ev["browser"].as_str(), ev["site"].as_str()), (Some("Microsoft Edge"), Some("Google Meet")), "the browser used last for calls comes first");
        let c = check(vec![prof("Google Chrome", "chrome.exe", false, Some("Zoom")), prof("Firefox", "firefox.exe", true, None)], &json!([]), &used, Media::Mic);
        assert!(matches!(c.verdict().0, Verdict::AllSites));
        let pol = json!([{"browser": "Google Chrome", "name": "AudioCaptureAllowed", "value": 0, "urls": 0}, {"browser": "Microsoft Edge", "name": "AudioCaptureAllowed", "value": 0, "urls": 2}, {"browser": "Firefox", "name": "Camera\\BlockNewRequests", "value": 1}]);
        assert_eq!(policy_blocks(&pol, Media::Mic), ["Google Chrome"], "an allowed-URL list means sites can still be allowed");
        assert_eq!(policy_blocks(&pol, Media::Camera), ["Firefox"]);
        let c = check(vec![prof("Google Chrome", "chrome.exe", false, None)], &pol, &used, Media::Mic);
        assert!(matches!(c.verdict().0, Verdict::Policy) && c.blocked.is_empty() && c.browsers == ["Google Chrome"]);
        assert!(matches!(check(vec![], &json!([]), &json!(null), Media::Mic).verdict().0, Verdict::Ok));
        // PowerShell 5.1 shapes: nothing as null, {} or []; one policy or one used app as a bare object.
        for nothing in [json!({}), Value::Null, json!([])] {
            assert!(policy_blocks(&nothing, Media::Mic).is_empty());
            assert!(matches!(check(vec![prof("Google Chrome", "chrome.exe", false, Some("Zoom"))], &nothing, &nothing, Media::Mic).verdict().0, Verdict::Site));
        }
        assert_eq!(policy_blocks(&pol[0], Media::Mic), ["Google Chrome"], "one policy, unrolled");
        let edge = json!({"name": "C:#Program Files (x86)#Microsoft#Edge#Application#msedge.exe", "start": 300, "stop": 0});
        let c = check(vec![prof("Google Chrome", "chrome.exe", false, Some("Zoom")), prof("Microsoft Edge", "msedge.exe", false, Some("Google Meet"))], &json!([]), &edge, Media::Mic);
        assert_eq!(c.verdict().1["browser"], "Microsoft Edge", "one used app, unrolled, still orders the browsers");
    }

    #[test]
    fn firefox_ini_paths() {
        let d = Path::new(r"C:\Users\u\AppData\Roaming\Mozilla\Firefox");
        let l = firefox_profiles("[Profile1]\nName=work\nIsRelative=0\nPath=D:\\ff\\work\n[Profile0]\nPath=Profiles/x.default\n", d);
        assert_eq!(l, [PathBuf::from(r"D:\ff\work"), d.join("Profiles").join("x.default")]);
    }
}
