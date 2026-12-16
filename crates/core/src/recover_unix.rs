//! Recover a deleted file on macOS and Linux (Windows: `win/recover.rs`; shared parts: `recover.rs`). The service runs
//! as root and the caller is a uid (the socket's peer credentials). Search is read-only and looks, for that user, in:
//! - their Trash. macOS: `~/.Trash` and each volume's `.Trashes/<uid>`, the original folder from Finder's Put Back
//!   records (`recover::put_back`). Linux: the freedesktop Trash in the home and on each mount (`.trashinfo`).
//! - earlier copies of the searched folder. macOS: Time Machine local snapshots (mounted read-only for the one call,
//!   then unmounted) and backups on a connected Time Machine disk (`tmutil listbackups -m`). Linux: Snapper or
//!   Timeshift snapshots when present (read as they are, nothing mounted).
//! - Dropbox's local cache (`.dropbox.cache` in its folder; files only).
//!
//! macOS: the Trash, Desktop, Documents, Downloads and Time Machine backups are readable only with Full Disk Access
//! (TCC), root or not; without it the search says so (`full_disk_access: false`) and finds what it can.
//! A restore copies one result to `Desktop/Recovered by Autoheal` with the user's own file rights (per-thread
//! credentials: the copy is theirs, and a link they planted can't make root write anywhere else); Undo deletes only
//! that copy, the same way. Sources are never written.

use crate::journal::{EntryStatus, Journal, Undo};
use crate::recover::{self as r, AsUser, Budget, Hit, Kind, Source};
use crate::{Action, ActionStatus, Report, Status};
use serde_json::{Value, json};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// The folder on the user's Desktop that restored copies go to.
pub const FOLDER: &str = "Recovered by Autoheal";
/// One search: at most this long, this many folder entries, this many results.
const LIMIT: Duration = Duration::from_secs(45);
const ENTRIES: usize = 500_000;
const MAX_RESULTS: usize = 200;

/// The user a call is for: from the directory service by uid.
pub struct User {
    pub uid: u32,
    pub gid: u32,
    pub home: PathBuf,
}

impl User {
    pub fn of(sid: &str) -> Result<User, String> {
        let uid: u32 = sid.parse().map_err(|_| "Autoheal could not tell which user is asking.")?;
        let mut pw: libc::passwd = unsafe { std::mem::zeroed() };
        let mut out = std::ptr::null_mut();
        let mut buf = vec![0 as libc::c_char; 4096];
        let rc = unsafe { libc::getpwuid_r(uid, &mut pw, buf.as_mut_ptr(), buf.len(), &mut out) };
        if rc != 0 || out.is_null() || pw.pw_dir.is_null() {
            return Err("Autoheal could not find your user folder.".into());
        }
        let home = PathBuf::from(unsafe { std::ffi::CStr::from_ptr(pw.pw_dir) }.to_string_lossy().into_owned());
        Ok(User { uid, gid: pw.pw_gid, home })
    }

    /// One of the user's folders by name (macOS: in the home; Linux: xdg-user-dirs, else in the home).
    pub(crate) fn named(&self, name: &str) -> PathBuf {
        let (key, dir) = match name {
            "desktop" => ("DESKTOP", "Desktop"),
            "documents" => ("DOCUMENTS", "Documents"),
            "downloads" => ("DOWNLOAD", "Downloads"),
            "videos" => ("VIDEOS", if cfg!(target_os = "macos") { "Movies" } else { "Videos" }),
            "music" => ("MUSIC", "Music"),
            _ => ("PICTURES", "Pictures"),
        };
        if cfg!(target_os = "linux")
            && let Some(p) = std::fs::read_to_string(self.home.join(".config/user-dirs.dirs")).ok().and_then(|t| r::user_dir(&t, key, &self.home))
        {
            return p;
        }
        self.home.join(dir)
    }

    fn desktop(&self) -> PathBuf {
        self.named("desktop")
    }
}

/// Runs `f` with the user's file rights, on this thread only (macOS: pthread_setugid_np, the per-thread credentials
/// AFP and SMB servers use; Linux: setfsuid/setfsgid). Not root (a test, a dev run): only as that same user.
impl r::AsUser for User {
    fn run<T>(&self, f: impl FnOnce() -> T) -> std::io::Result<T> {
        if unsafe { libc::geteuid() } != 0 {
            return if unsafe { libc::geteuid() } == self.uid { Ok(f()) } else { Err(std::io::ErrorKind::PermissionDenied.into()) };
        }
        #[cfg(target_os = "macos")]
        {
            unsafe extern "C" {
                fn pthread_setugid_np(uid: libc::uid_t, gid: libc::gid_t) -> libc::c_int;
            }
            // KAUTH_UID_NONE / KAUTH_GID_NONE (sys/kauth.h): back to the process's own credentials.
            const NONE: u32 = !0 - 100;
            if unsafe { pthread_setugid_np(self.uid, self.gid) } != 0 {
                return Err(std::io::Error::last_os_error());
            }
            let out = f();
            // A thread left as the user would go on with their rights: never continue then.
            if unsafe { pthread_setugid_np(NONE, NONE) } != 0 {
                std::process::abort();
            }
            Ok(out)
        }
        #[cfg(not(target_os = "macos"))]
        {
            let old = unsafe { (libc::setfsgid(self.gid), libc::setfsuid(self.uid)) };
            let out = f();
            unsafe {
                libc::setfsuid(old.1 as libc::uid_t);
                libc::setfsgid(old.0 as libc::gid_t);
            }
            Ok(out)
        }
    }
}

fn real(p: &Path) -> Option<PathBuf> {
    std::fs::canonicalize(p).ok().filter(|p| p.is_dir())
}

/// `"desktop"` etc., or a path (inside the caller's home; elsewhere only for root). (folder, whole home).
fn root_for(u: &User, folder: Option<&str>, admin: bool) -> Result<(PathBuf, bool), String> {
    let home = real(&u.home).ok_or("Autoheal could not find your user folder.")?;
    let Some(folder) = folder.map(str::trim).filter(|x| !x.is_empty()) else { return Ok((home, true)) };
    let path = match folder {
        "desktop" | "documents" | "downloads" | "pictures" => u.named(folder),
        _ => PathBuf::from(folder),
    };
    if path.as_os_str().len() > 1024 || !path.is_absolute() {
        return Err("That folder doesn't exist.".into());
    }
    let p = real(&path).ok_or("That folder doesn't exist.")?;
    if !r::inside(&p, &home) && !admin {
        return Err("Autoheal can only search your own folders.".into());
    }
    Ok((p, false))
}

fn mtime(m: &std::fs::Metadata) -> Option<String> {
    m.modified().ok().map(r::system_utc)
}

fn parent(p: &Path) -> String {
    p.parent().map(|x| x.to_string_lossy().to_string()).unwrap_or_default()
}

fn name_of(p: &Path) -> String {
    p.file_name().map(|x| x.to_string_lossy().to_string()).unwrap_or_default()
}

fn hit(name: String, from: String, source: Source, when: String, m: &std::fs::Metadata, path: &Path) -> Hit {
    let kind = if m.is_dir() { Kind::Folder } else { Kind::File };
    Hit { kind, name, from, source, when, modified: mtime(m), size: if m.is_dir() { 0 } else { m.len() }, path: path.to_path_buf(), ..Default::default() }
}

/// Counts the files and size of every folder result.
fn summarize(hits: &mut [Hit], b: &mut Budget) {
    for h in hits.iter_mut().filter(|h| h.kind == Kind::Folder) {
        let p = r::plan(&h.path, false, b);
        (h.files, h.size) = (Some(p.files.len() as u64), p.bytes);
    }
}

/// A local date and time → UTC (`mktime`: this computer's time zone and its summer time).
fn local_utc(t: r::Stamp) -> String {
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    (tm.tm_year, tm.tm_mon, tm.tm_mday, tm.tm_hour, tm.tm_min, tm.tm_sec, tm.tm_isdst) = (t[0] as i32 - 1900, t[1] as i32 - 1, t[2] as i32, t[3] as i32, t[4] as i32, t[5] as i32, -1);
    let s = unsafe { libc::mktime(&mut tm) };
    crate::utc(s.max(0) as u64)
}

/// Runs a tool in the C locale, killed after `secs`. Ok(stdout) on exit 0.
fn tool(argv: &[&str], secs: u64) -> Result<String, String> {
    let argv: Vec<String> = argv.iter().map(|s| s.to_string()).collect();
    #[cfg(target_os = "macos")]
    return crate::macos::session::run_for(&argv, Duration::from_secs(secs));
    #[cfg(not(target_os = "macos"))]
    {
        let _ = secs;
        let out = std::process::Command::new(&argv[0]).args(&argv[1..]).env("LC_ALL", "C").output().map_err(|e| e.to_string())?;
        if out.status.success() { Ok(String::from_utf8_lossy(&out.stdout).into_owned()) } else { Err(String::from_utf8_lossy(&out.stderr).into_owned()) }
    }
}

// ------------------------------------------------------------------------------------------------------------ Trash

/// One item in a Trash: where it was (its full original path), when it was deleted (UTC), the data.
struct Trashed {
    orig: PathBuf,
    when: String,
    data: PathBuf,
}

/// macOS: when the item was moved into the Trash (ATTR_CMN_ADDEDTIME: "created or renamed into its containing
/// directory", getattrlist(2)); else its status change time.
#[cfg(target_os = "macos")]
fn added(p: &Path, m: &std::fs::Metadata) -> String {
    use std::os::unix::ffi::OsStrExt;
    let fallback = || crate::utc(m.ctime().max(0) as u64);
    let Ok(c) = std::ffi::CString::new(p.as_os_str().as_bytes()) else { return fallback() };
    let mut al: libc::attrlist = unsafe { std::mem::zeroed() };
    al.bitmapcount = libc::ATTR_BIT_MAP_COUNT;
    al.commonattr = libc::ATTR_CMN_ADDEDTIME;
    #[repr(C, packed(4))]
    struct Buf {
        len: u32,
        t: libc::timespec,
    }
    let mut buf: Buf = unsafe { std::mem::zeroed() };
    let rc = unsafe { libc::getattrlist(c.as_ptr(), (&mut al as *mut libc::attrlist).cast(), (&mut buf as *mut Buf).cast(), size_of::<Buf>(), libc::FSOPT_NOFOLLOW) };
    let secs = buf.t.tv_sec;
    if rc != 0 || buf.len as usize != size_of::<Buf>() || secs <= 0 { fallback() } else { crate::utc(secs as u64) }
}

/// macOS Trashes of the user: `~/.Trash` (on the startup disk) and `<volume>/.Trashes/<uid>`, with the volume's root
/// (Put Back folders are relative to it). Err: macOS refuses the home Trash (no Full Disk Access).
#[cfg(target_os = "macos")]
fn trash_items(u: &User) -> (Vec<Trashed>, bool) {
    let mut bins = vec![(u.home.join(".Trash"), PathBuf::from("/"))];
    for e in std::fs::read_dir("/Volumes").into_iter().flatten().flatten() {
        // The startup disk is a link to / there.
        if e.file_type().is_ok_and(|t| t.is_dir()) {
            bins.push((e.path().join(".Trashes").join(u.uid.to_string()), e.path()));
        }
    }
    let mut out = vec![];
    let mut fda = true;
    for (i, (bin, vol)) in bins.iter().enumerate() {
        let rd = match std::fs::read_dir(bin) {
            Ok(rd) => rd,
            Err(e) => {
                if i == 0 && e.raw_os_error() == Some(libc::EPERM) {
                    fda = false;
                }
                continue;
            }
        };
        let back = std::fs::read(bin.join(".DS_Store")).map(|b| r::put_back(&b)).unwrap_or_default();
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().to_string();
            if n == ".DS_Store" {
                continue;
            }
            let Ok(m) = std::fs::symlink_metadata(e.path()) else { continue };
            if r::is_link(&m) {
                continue;
            }
            let (loc, orig_name) = back.get(&n).cloned().unwrap_or_default();
            // `System/Volumes/Data/Users/…` on the startup disk is `/Users/…` (a firmlink).
            let from = loc.map(|l| {
                let l = l.trim_end_matches('/');
                let l = if i == 0 { l.strip_prefix("System/Volumes/Data").unwrap_or(l).trim_start_matches('/') } else { l };
                vol.join(l)
            });
            let name = orig_name.unwrap_or(n);
            // Unknown original folder: shown as from the Trash itself.
            let orig = from.unwrap_or_else(|| bin.clone()).join(&name);
            out.push(Trashed { orig, when: added(&e.path(), &m), data: e.path() });
        }
    }
    (out, fda)
}

/// Linux: the freedesktop Trash in the home (`~/.local/share/Trash`) and on each mount (`$topdir/.Trash/$uid` when
/// `.Trash` is a sticky folder and not a link, and `$topdir/.Trash-$uid`).
#[cfg(not(target_os = "macos"))]
fn trash_items(u: &User) -> (Vec<Trashed>, bool) {
    let mut bins: Vec<(PathBuf, Option<PathBuf>)> = vec![(u.home.join(".local/share/Trash"), None)];
    let mounts = std::fs::read_to_string("/proc/self/mounts").unwrap_or_default();
    for top in mount_points(&mounts) {
        let shared = top.join(".Trash");
        if std::fs::symlink_metadata(&shared).is_ok_and(|m| m.is_dir() && m.mode() & 0o1000 != 0) {
            bins.push((shared.join(u.uid.to_string()), Some(top.clone())));
        }
        bins.push((top.join(format!(".Trash-{}", u.uid)), Some(top)));
    }
    let mut out = vec![];
    for (bin, top) in bins {
        for e in std::fs::read_dir(bin.join("info")).into_iter().flatten().flatten() {
            let n = e.file_name().to_string_lossy().to_string();
            let Some(stem) = n.strip_suffix(".trashinfo") else { continue };
            let Some((path, date)) = std::fs::read_to_string(e.path()).ok().and_then(|t| r::parse_trashinfo(&t)) else { continue };
            let orig = match &top {
                Some(t) if !path.starts_with('/') => t.join(&path),
                _ => PathBuf::from(&path),
            };
            if !orig.is_absolute() || orig.components().any(|c| c == std::path::Component::ParentDir) {
                continue;
            }
            let data = bin.join("files").join(stem);
            let when = date.map(local_utc).or_else(|| e.metadata().ok().and_then(|m| mtime(&m))).unwrap_or_default();
            out.push(Trashed { orig, when, data });
        }
    }
    (out, true)
}

/// Mount points in `/proc/self/mounts` (spaces and other characters octal-escaped: `\040`), the root and the
/// pseudo file systems left out.
#[cfg(not(target_os = "macos"))]
fn mount_points(text: &str) -> Vec<PathBuf> {
    let unescape = |s: &str| {
        let mut out = String::new();
        let mut it = s.chars().peekable();
        while let Some(c) = it.next() {
            if c == '\\' {
                let o: String = it.by_ref().take(3).collect();
                out.push(u8::from_str_radix(&o, 8).map(char::from).unwrap_or('?'));
            } else {
                out.push(c);
            }
        }
        out
    };
    text.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            let (mp, fs) = (unescape(f.get(1).copied()?), *f.get(2)?);
            let pseudo = ["proc", "sysfs", "tmpfs", "devtmpfs", "devpts", "cgroup", "cgroup2", "securityfs", "debugfs", "tracefs", "pstore", "bpf", "mqueue", "hugetlbfs", "configfs", "fusectl", "autofs", "squashfs", "overlay", "nsfs", "efivarfs", "binfmt_misc", "ramfs", "rpc_pipefs"];
            (mp != "/" && !pseudo.contains(&fs) && !mp.starts_with("/proc") && !mp.starts_with("/sys") && !mp.starts_with("/snap/")).then(|| PathBuf::from(mp))
        })
        .collect()
}

// -------------------------------------------------------------------------------------------- earlier copies

/// An earlier copy of a file system: `root` holds what `mount` held at `when` (UTC).
#[derive(Clone, Debug)]
struct Snap {
    root: PathBuf,
    mount: PathBuf,
    source: Source,
    when: String,
    /// macOS local snapshot: its name, mounted at `root` only while a call uses it.
    local: Option<String>,
}

impl Snap {
    /// Where `live` (a path under `mount`) is in this copy.
    fn of(&self, live: &Path) -> Option<PathBuf> {
        Some(self.root.join(live.strip_prefix(&self.mount).ok()?))
    }
    /// Where a path in this copy lives now.
    fn live(&self, p: &Path) -> Option<PathBuf> {
        Some(self.mount.join(p.strip_prefix(&self.root).ok()?))
    }
}

/// Snapshot mounts made for one call: one call at a time uses them (`MOUNTING`), all unmounted at its end.
#[derive(Default)]
struct Mounts(Vec<PathBuf>);

static MOUNTING: Mutex<()> = Mutex::new(());

impl Drop for Mounts {
    fn drop(&mut self) {
        for d in &self.0 {
            #[cfg(target_os = "macos")]
            let _ = tool(&["/sbin/umount", &d.to_string_lossy()], 30);
            let _ = std::fs::remove_dir(d); // only when empty, so never a mounted snapshot's contents
        }
    }
}

/// Where local snapshots are mounted (root only: inside the service's data folder).
#[cfg(target_os = "macos")]
fn mount_dir() -> PathBuf {
    crate::data_dir().join("snapshots")
}

/// The data volume (`/System/Volumes/Data` since macOS 10.15): where the user's files and Time Machine's local
/// snapshots of them are.
#[cfg(target_os = "macos")]
fn data_volume() -> &'static str {
    if Path::new("/System/Volumes/Data/Users").is_dir() { "/System/Volumes/Data" } else { "/" }
}

/// Mounts a local snapshot read-only at its `root` (only root can; nothing for a test run as a user). False: not
/// readable now.
fn mount(s: &Snap, m: &mut Mounts) -> bool {
    let Some(_name) = &s.local else { return true };
    #[cfg(target_os = "macos")]
    {
        if m.0.contains(&s.root) {
            return true;
        }
        if unsafe { libc::geteuid() } != 0 || std::fs::create_dir_all(&s.root).is_err() {
            return false;
        }
        m.0.push(s.root.clone());
        // mount_apfs(8): `-s snapshot pathname directory`, pathname = the mounted root of the snapshot's volume.
        let ok = tool(&["/sbin/mount_apfs", "-o", "ro,nobrowse", "-s", _name, data_volume(), &s.root.to_string_lossy()], 60).is_ok();
        ok || s.root.join("Users").is_dir() // mounted already (an earlier call that was killed)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = m;
        false
    }
}

/// The earlier copies there are of `root`, newest first, and Time Machine's state (macOS: "on" | "off" |
/// "unreachable"; Linux: None).
fn snaps(root: &Path) -> (Vec<Snap>, Option<&'static str>) {
    #[cfg(target_os = "macos")]
    {
        let _ = root;
        let mut v: Vec<Snap> = vec![];
        let vol = data_volume();
        for (name, t) in tool(&["/usr/bin/tmutil", "listlocalsnapshots", vol], 30).map(|o| r::tm_local_snapshots(&o)).unwrap_or_default() {
            v.push(Snap { root: mount_dir().join(&name), mount: "/".into(), source: Source::TimeMachine, when: local_utc(t), local: Some(name) });
        }
        // Backups on a connected Time Machine disk (`-m`: mounted by Time Machine itself, read-only). Each backup holds a
        // folder per backed-up volume ("Macintosh HD - Data"): the one with the user folders.
        let listed = tool(&["/usr/bin/tmutil", "listbackups", "-m"], 120).map(|o| r::tm_backups(&o)).unwrap_or_default();
        for (p, t) in listed {
            let vols: Vec<PathBuf> = std::fs::read_dir(&p).into_iter().flatten().flatten().map(|e| e.path()).collect();
            if let Some(store) = vols.iter().find(|d| d.join("Users").is_dir()).or(vols.first()) {
                v.push(Snap { root: store.clone(), mount: "/".into(), source: Source::TimeMachine, when: local_utc(t), local: None });
            }
        }
        v.sort_by(|a, b| b.when.cmp(&a.when));
        let state = if !v.is_empty() {
            "on"
        } else if tool(&["/usr/bin/tmutil", "destinationinfo"], 30).is_ok_and(|o| o.contains("ID")) {
            "unreachable"
        } else {
            "off"
        };
        (v, Some(state))
    }
    #[cfg(not(target_os = "macos"))]
    {
        let mut v: Vec<Snap> = vec![];
        // Snapper: `<subvolume>/.snapshots/<n>/snapshot`, dated by its info.xml (UTC); the subvolume that holds `root`.
        let mounts = std::fs::read_to_string("/proc/self/mounts").unwrap_or_default();
        let mut tops: Vec<PathBuf> = mount_points(&mounts).into_iter().chain([PathBuf::from("/")]).filter(|m| root.starts_with(m) && m.join(".snapshots").is_dir()).collect();
        tops.sort_by_key(|m| std::cmp::Reverse(m.as_os_str().len()));
        if let Some(top) = tops.first() {
            for e in std::fs::read_dir(top.join(".snapshots")).into_iter().flatten().flatten() {
                let Some(when) = std::fs::read_to_string(e.path().join("info.xml")).ok().and_then(|x| r::snapper_date(&x)) else { continue };
                let s = e.path().join("snapshot");
                if s.is_dir() {
                    v.push(Snap { root: s, mount: top.clone(), source: Source::Snapshot, when, local: None });
                }
            }
        }
        // Timeshift (rsync mode, on the system disk): `/timeshift/snapshots/<local time>/localhost`. It leaves homes
        // out unless set to keep them.
        for e in std::fs::read_dir("/timeshift/snapshots").into_iter().flatten().flatten() {
            let Some(t) = r::stamp(&e.file_name().to_string_lossy(), r::TIMESHIFT_STAMP) else { continue };
            let s = e.path().join("localhost");
            if s.is_dir() {
                v.push(Snap { root: s, mount: "/".into(), source: Source::Snapshot, when: local_utc(t), local: None });
            }
        }
        v.sort_by(|a, b| b.when.cmp(&a.when));
        (v, None)
    }
}

/// Dropbox folders of the user (`~/.dropbox/info.json`, help.dropbox.com "locate-dropbox-folder"; else `~/Dropbox`).
fn dropbox_folders(home: &Path) -> Vec<PathBuf> {
    let v = std::fs::read_to_string(home.join(".dropbox/info.json")).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).unwrap_or_default();
    let mut out: Vec<PathBuf> = v.as_object().into_iter().flatten().filter_map(|(_, a)| a["path"].as_str()).map(PathBuf::from).collect();
    out.push(home.join("Dropbox"));
    out.dedup();
    out.into_iter().filter(|p| p.join(".dropbox.cache").is_dir()).collect()
}

/// `{results (without ids), disk, drive, onedrive…, dropbox, google_drive, icloud, time_machine, full_disk_access,
/// restore_points, truncated}`. Files and folders whose name matches; a matched deleted folder is one result (with
/// its file count and size), the matching files inside it are not listed again.
pub fn search(sid: &str, admin: bool, query: &str, folder: Option<&str>, cancel: &AtomicBool) -> Result<(Vec<Hit>, Value), String> {
    let query = r::query(query)?;
    let u = User::of(sid)?;
    let (root, whole) = root_for(&u, folder, admin)?;
    let mut b = Budget::new(LIMIT, ENTRIES, cancel);
    let mut hits = vec![];
    let in_root = |orig: &Path| whole || r::inside(orig.parent().unwrap_or(orig), &root);

    let (trash, fda) = trash_items(&u);
    for t in trash {
        if !b.go() {
            break;
        }
        let Ok(m) = std::fs::symlink_metadata(&t.data) else { continue };
        if r::is_link(&m) {
            continue;
        }
        let name = name_of(&t.orig);
        if r::matches(&name, &query) {
            if in_root(&t.orig) {
                hits.push(hit(name, parent(&t.orig), Source::Trash, t.when, &m, &t.data));
            }
            continue;
        }
        if m.is_dir() {
            // A deleted folder whose own name doesn't match: what matches inside it, where it was.
            r::walk(&t.data, &query, false, &mut b, &mut |p, pm| {
                let Ok(sub) = p.strip_prefix(&t.data) else { return false };
                let o = t.orig.join(sub);
                if in_root(&o) {
                    hits.push(hit(name_of(p), parent(&o), Source::Trash, t.when.clone(), pm, p));
                }
                false
            });
        }
    }

    // Earlier copies of the same folder, newest first: what they have that isn't there now (or changed since).
    let (snaps, tm) = snaps(&root);
    let _one = MOUNTING.lock().unwrap_or_else(|e| e.into_inner());
    let mut mounts = Mounts::default();
    for s in &snaps {
        if cancel.load(Ordering::SeqCst) || !mount(s, &mut mounts) {
            continue;
        }
        let Some(base) = s.of(&root) else { continue };
        r::walk(&base, &query, whole, &mut b, &mut |p, m| {
            let Some(live) = s.live(p) else { return false };
            if m.is_dir() {
                // Still there: not deleted, look inside. Gone: one result for the folder.
                if live.is_dir() {
                    return true;
                }
                hits.push(hit(name_of(p), parent(&live), s.source, s.when.clone(), m, p));
                return false;
            }
            // Still there and unchanged: not deleted, so not worth listing.
            if !std::fs::metadata(&live).is_ok_and(|l| l.len() == m.len() && l.modified().ok() == m.modified().ok()) {
                hits.push(hit(name_of(p), parent(&live), s.source, s.when.clone(), m, p));
            }
            false
        });
    }

    // Dropbox keeps files deleted on this computer for a few days in `.dropbox.cache` in its folder (files only).
    let dropbox = dropbox_folders(&u.home);
    for d in &dropbox {
        let cache = d.join(".dropbox.cache");
        r::walk(&cache, &query, false, &mut b, &mut |p, m| {
            if !m.is_dir() {
                hits.push(hit(name_of(p), d.to_string_lossy().to_string(), Source::DropboxCache, mtime(m).unwrap_or_default(), m, p));
            }
            true
        });
    }
    summarize(&mut hits, &mut b);
    drop(mounts);
    let (hits, cut) = r::tidy(hits, MAX_RESULTS);
    let mut meta = json!({
        // shortcut: every Mac Autoheal supports starts from an SSD; a Mac with a hard disk still reads "unlikely".
        "disk": if cfg!(target_os = "macos") { "ssd" } else { "unknown" },
        "drive": "",
        "onedrive": false,
        "onedrive_business": false,
        "google_drive": cloud(&u.home, "GoogleDrive-"),
        "dropbox": !dropbox.is_empty() || u.home.join("Library/CloudStorage/Dropbox").is_dir(),
        "file_history": "off",
        "restore_points": snaps.len(),
        "truncated": cut || b.cut,
    });
    mac_meta(&mut meta, &u, fda, tm);
    Ok((hits, meta))
}

/// A provider folder in `~/Library/CloudStorage` (macOS File Provider: `GoogleDrive-<account>`).
fn cloud(home: &Path, prefix: &str) -> bool {
    std::fs::read_dir(home.join("Library/CloudStorage")).into_iter().flatten().flatten().any(|e| e.file_name().to_string_lossy().starts_with(prefix))
}

/// macOS only: `full_disk_access`, `time_machine`, `icloud` (iCloud Drive in use: its deleted files are on iCloud.com).
fn mac_meta(v: &mut Value, u: &User, fda: bool, tm: Option<&str>) {
    if cfg!(target_os = "macos") {
        v["full_disk_access"] = json!(fda);
        v["time_machine"] = json!(tm);
        v["icloud"] = json!(u.home.join("Library/Mobile Documents/com~apple~CloudDocs").is_dir());
    }
}

/// The earlier copies of a folder that "what's missing" can compare with: `{points: [{source, when}…], file_history,
/// full_disk_access?, time_machine?}`, newest first.
pub fn points(sid: &str, admin: bool, folder: Option<&str>) -> Result<Value, String> {
    let u = User::of(sid)?;
    let (root, _) = root_for(&u, folder, admin)?;
    let (snaps, tm) = snaps(&root);
    let points: Vec<Value> = snaps.iter().map(|s| json!({"source": s.source, "when": s.when})).collect();
    let mut v = json!({"points": points, "file_history": "off"});
    mac_meta(&mut v, &u, fda(&u), tm);
    Ok(v)
}

/// macOS: the service may read the user's Trash (Full Disk Access). Elsewhere always.
fn fda(u: &User) -> bool {
    !cfg!(target_os = "macos") || std::fs::read_dir(u.home.join(".Trash")).err().and_then(|e| e.raw_os_error()) != Some(libc::EPERM)
}

/// "What's missing here": the top-level files and folders an earlier copy (`source`, `when` as `points` gives them)
/// has of the folder and the folder no longer has, newest first. (results, truncated).
pub fn missing(sid: &str, admin: bool, folder: Option<&str>, source: &str, when: Option<&str>, cancel: &AtomicBool) -> Result<(Vec<Hit>, bool), String> {
    const GONE: &str = "That earlier copy isn't there any more.";
    let u = User::of(sid)?;
    let (root, _) = root_for(&u, folder, admin)?;
    let (snaps, _) = snaps(&root);
    let s = snaps.into_iter().find(|s| serde_json::to_value(s.source).ok().and_then(|v| v.as_str().map(String::from)).as_deref() == Some(source) && Some(s.when.as_str()) == when).ok_or(GONE)?;
    let _one = MOUNTING.lock().unwrap_or_else(|e| e.into_inner());
    let mut mounts = Mounts::default();
    if !mount(&s, &mut mounts) {
        return Err(GONE.into());
    }
    let base = s.of(&root).ok_or(GONE)?;
    let mut b = Budget::new(LIMIT, ENTRIES, cancel);
    let snap: Vec<(PathBuf, std::fs::Metadata)> = std::fs::read_dir(&base)
        .map_err(|_| GONE)?
        .flatten()
        .filter_map(|e| Some((e.path(), e.metadata().ok().filter(|m| !r::is_link(m))?)))
        .take_while(|_| b.go())
        .collect();
    let live: Vec<String> = std::fs::read_dir(&root).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect();
    let names: Vec<(String, bool)> = snap.iter().map(|(p, m)| (name_of(p), m.is_dir())).collect();
    let from = root.to_string_lossy().to_string();
    let mut hits: Vec<Hit> = r::missing(&names, false, &live).into_iter().map(|(i, name)| hit(name, from.clone(), s.source, s.when.clone(), &snap[i].1, &snap[i].0)).collect();
    summarize(&mut hits, &mut b);
    let (hits, cut) = r::tidy(hits, MAX_RESULTS);
    Ok((hits, cut || b.cut))
}

// ---------------------------------------------------------------------------------------------------------- restore

/// A result in a macOS local snapshot is read from its mount, made again for the copy.
fn mounted_for(hit: &Hit, m: &mut Mounts) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    if let Ok(rest) = hit.path.strip_prefix(mount_dir()) {
        let name = rest.components().next().map(|c| c.as_os_str().to_string_lossy().to_string()).unwrap_or_default();
        let s = Snap { root: mount_dir().join(&name), mount: "/".into(), source: Source::TimeMachine, when: String::new(), local: Some(name.clone()) };
        if r::tm_local_snapshots(&name).is_empty() || !mount(&s, m) {
            return Err("Autoheal could not read that copy any more. Search again.".into());
        }
    }
    let _ = (hit, m);
    Ok(())
}

/// Copies `hit` to `Desktop/Recovered by Autoheal/<name>` (never over an existing file or folder: " (2)" etc.) as the
/// user `sid`, journals the undo (delete that copy) and saves the run to the user's history. A folder is copied whole,
/// with `progress` per file; `cancel` stops it and removes what was copied. Returns (the copy's path, run id).
pub fn restore(sid: &str, hit: &Hit, cancel: &AtomicBool, progress: crate::engine::Progress) -> Result<(PathBuf, String), String> {
    let run_id = crate::new_run_id();
    let mut j = Journal::new(&run_id, Some(crate::data_dir().join("journal")));
    let (path, jid) = restore_in(sid, hit, cancel, progress, &mut j)?;
    save_run(sid, &run_id, jid, &hit.name);
    Ok((path, run_id))
}

/// The copy itself, journaled in `j` (Ask Autoheal: its run's own journal, so that run's Undo removes the copy).
/// Returns (the copy's path, journal id).
pub fn restore_in(sid: &str, hit: &Hit, cancel: &AtomicBool, progress: crate::engine::Progress, j: &mut Journal) -> Result<(PathBuf, String), String> {
    let u = User::of(sid)?;
    let _one = MOUNTING.lock().unwrap_or_else(|e| e.into_inner());
    let mut mounts = Mounts::default();
    mounted_for(hit, &mut mounts)?;
    if hit.kind == Kind::Folder { restore_folder(&u, sid, hit, cancel, progress, j) } else { restore_file(&u, sid, hit, j) }
}

/// Quick Look (macOS) or pdftoppm (Linux) pictures of files up to this size.
const THUMB_MAX: u64 = 100 << 20;

/// What the app shows of a find before it is restored (`recover::preview_basic`). Anything else on a Mac gets Quick
/// Look's picture of it (PDF, Office, Pages, HEIC, video...), a PDF on Linux its first page (pdftoppm, when
/// installed). Both run as the user on a copy in a new folder only they can read, never on the deleted copy, which
/// is only read.
pub fn preview(sid: &str, hit: &Hit) -> Result<Value, String> {
    let u = User::of(sid)?;
    let _one = MOUNTING.lock().unwrap_or_else(|e| e.into_inner());
    let mut mounts = Mounts::default();
    mounted_for(hit, &mut mounts)?;
    let v = r::preview_basic(hit, false, false);
    if v["kind"] != "none" || hit.kind == Kind::Folder || std::fs::metadata(&hit.path).map_or(true, |m| !m.is_file() || m.len() > THUMB_MAX) {
        return Ok(v);
    }
    Ok(thumbnail(&u, hit).map(|png| json!({"kind": "image", "mime": "image/png", "data": r::base64(&png)})).unwrap_or(v))
}

/// A PNG of the file's first page or frame, made as the user. The folder is made by the service (mode 0700, a new
/// name, so nobody else can put anything in it before the copy is in) and then given to the user; what the user's
/// tool wrote there is read back as the user, so a link they plant there can't make the service read another file.
fn thumbnail(u: &User, hit: &Hit) -> Option<Vec<u8>> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    let ext = Path::new(&hit.name).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    if cfg!(target_os = "linux") && ext != "pdf" {
        return None;
    }
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let dir = PathBuf::from("/tmp").join(format!("autoheal-preview-{}-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst), crate::new_run_id()));
    std::fs::DirBuilder::new().mode(0o700).create(&dir).ok()?;
    let copy = dir.join(if ext.is_empty() { "preview".to_string() } else { format!("preview.{ext}") });
    let made = std::fs::copy(&hit.path, &copy).is_ok() && std::fs::set_permissions(&copy, std::fs::Permissions::from_mode(0o600)).is_ok();
    let root = unsafe { libc::geteuid() } == 0;
    let given = !root || [&dir, &copy].iter().all(|p| std::os::unix::fs::chown(p, Some(u.uid), Some(u.gid)).is_ok());
    let png = (made && given).then(|| thumb_tool(u, &dir, &copy)).flatten().and_then(|out| u.run(|| std::fs::read(out)).ok()?.ok());
    let _ = u.run(|| std::fs::remove_dir_all(&dir));
    let _ = std::fs::remove_dir_all(&dir); // made by the service and never given: its own
    png.filter(|b| b.starts_with(b"\x89PNG"))
}

/// macOS: `qlmanage -t` in the user's login session (Quick Look needs it) writes `<file>.png` next to the file.
#[cfg(target_os = "macos")]
fn thumb_tool(u: &User, dir: &Path, copy: &Path) -> Option<PathBuf> {
    let s = crate::macos::session::console().filter(|s| s.uid == u.uid)?;
    let (d, c) = (dir.to_string_lossy(), copy.to_string_lossy());
    s.run(&["/usr/bin/qlmanage", "-t", "-s", "480", "-o", &d, &c], 30).ok()?;
    Some(dir.join(format!("{}.png", copy.file_name()?.to_string_lossy())))
}

/// Linux: `pdftoppm` (poppler-utils) as the user, the first page only.
#[cfg(not(target_os = "macos"))]
fn thumb_tool(u: &User, dir: &Path, copy: &Path) -> Option<PathBuf> {
    use std::os::unix::process::CommandExt;
    let bin = ["/usr/bin/pdftoppm", "/bin/pdftoppm"].into_iter().find(|b| Path::new(b).is_file())?;
    let mut c = std::process::Command::new(bin);
    c.args(["-png", "-singlefile", "-f", "1", "-l", "1", "-scale-to", "480"]).arg(copy).arg(dir.join("page")).env_clear().stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    // As root: the user's uid and gid (std also drops root's supplementary groups when it sets the uid).
    if unsafe { libc::geteuid() } == 0 {
        c.uid(u.uid).gid(u.gid);
    }
    let mut child = c.spawn().ok()?;
    let end = std::time::Instant::now() + Duration::from_secs(30);
    loop {
        match child.try_wait() {
            Ok(Some(st)) if st.success() => return Some(dir.join("page.png")),
            Ok(None) if std::time::Instant::now() < end => std::thread::sleep(Duration::from_millis(50)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

/// Saves a restore to the user's history (History, Undo there).
fn save_run(sid: &str, run_id: &str, jid: String, name: &str) {
    let line = format!("Copied {} to the folder {FOLDER} on your Desktop.", name);
    let rep = Report {
        run_id: run_id.into(),
        category: "recover".into(),
        status: Status::Fixed,
        summary: line.clone(),
        root_cause: None,
        findings: vec![],
        actions: vec![Action { fix: "recover_copy".into(), status: ActionStatus::Applied, journal_id: Some(jid), summary: line }],
        needs_user: None,
        steps_for_user: vec![],
        tips: vec![],
        os_limit: false,
        user: Some(sid.into()),
        stopped: false,
        details: String::new(),
        steps_reason: None,
    };
    let _ = crate::save_report(&crate::reports_dir(), &rep);
}

/// A whole folder into `Desktop/Recovered by Autoheal/<name>` (or `<name> (2)`…), every folder and file made as the
/// user. Journaled before the first file with the exact list it will make, so Undo removes that and nothing the user
/// adds later. A stop or a failure removes the partial copy (the source is untouched, so trying again loses nothing).
fn restore_folder(u: &User, sid: &str, hit: &Hit, cancel: &AtomicBool, progress: crate::engine::Progress, j: &mut Journal) -> Result<(PathBuf, String), String> {
    const STOPPED: &str = "Stopped. Autoheal removed the partial copy.";
    let mut b = Budget::new(Duration::from_secs(120), 2_000_000, cancel);
    let plan = r::plan(&hit.path, false, &mut b);
    if cancel.load(Ordering::SeqCst) {
        return Err(STOPPED.into());
    }
    if b.cut {
        return Err("That folder is too big to copy in one go.".into());
    }
    if !hit.path.is_dir() {
        return Err("Autoheal could not read that copy any more. Search again.".into());
    }
    let dest = r::new_dir(u, &u.desktop().join(FOLDER), &hit.name).map_err(|_| "Autoheal could not create the copy on your Desktop.")?;
    let rel = |p: &Path| p.to_string_lossy().to_string();
    let undo = Undo::UserTree { user: sid.into(), path: rel(&dest), files: plan.files.iter().map(|f| rel(&f.0)).collect(), dirs: plan.dirs.iter().map(|d| rel(&d.0)).collect() };
    let jid = match j.record("recover_copy", undo) {
        Ok(id) => id,
        Err(e) => {
            let _ = u.run(|| std::fs::remove_dir(&dest));
            return Err(e);
        }
    };
    progress(&format!("Copied {} of {} files", 0, plan.files.len()), Some(0));
    let mut last = std::time::Instant::now();
    let copied = r::copy_tree(u, &plan, &dest, cancel, &mut |done, total| {
        if done == total || last.elapsed() >= Duration::from_millis(250) {
            last = std::time::Instant::now();
            progress(&format!("Copied {} of {} files", done, total), Some((done * 100 / total.max(1)) as u8));
        }
    });
    if let Err(e) = copied {
        j.mark(&jid, EntryStatus::RolledBack);
        return Err(match e {
            r::CopyErr::Stopped => STOPPED.into(),
            r::CopyErr::Failed(_) => "Autoheal could not copy the folder. Is the disk full?".into(),
        });
    }
    j.mark(&jid, EntryStatus::Applied);
    Ok((dest, jid))
}

fn restore_file(u: &User, sid: &str, hit: &Hit, j: &mut Journal) -> Result<(PathBuf, String), String> {
    use std::io::Write;
    // Read as the service (the Trash or a snapshot); written only as the user.
    let mut src = std::fs::File::open(&hit.path).map_err(|_| "Autoheal could not read that copy any more. Search again.")?;
    let meta = src.metadata().map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Err("Autoheal could not read that copy any more. Search again.".into());
    }
    let dir = u.desktop().join(FOLDER);
    let made = u
        .run(|| -> std::io::Result<(std::fs::File, PathBuf)> {
            match std::fs::create_dir(&dir) {
                Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => return Err(e),
                _ => {}
            }
            for n in 1..1000 {
                let path = dir.join(r::numbered(&hit.name, n));
                match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
                    Ok(f) => return Ok((f, path)),
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                    Err(e) => return Err(e),
                }
            }
            Err(std::io::ErrorKind::AlreadyExists.into())
        })
        .and_then(|x| x)
        .map_err(|_| "Autoheal could not create the copy on your Desktop.")?;
    let (mut dst, path) = made;
    let jid = match j.record("recover_copy", Undo::UserFile { user: sid.into(), path: path.to_string_lossy().to_string() }) {
        Ok(id) => id,
        Err(e) => {
            drop(dst);
            let _ = u.run(|| std::fs::remove_file(&path));
            return Err(e);
        }
    };
    if std::io::copy(&mut src, &mut dst).and_then(|_| dst.flush()).is_err() {
        drop(dst);
        let _ = u.run(|| std::fs::remove_file(&path));
        j.mark(&jid, EntryStatus::RolledBack);
        return Err("Autoheal could not copy the file. Is the disk full?".into());
    }
    if let Ok(t) = meta.modified() {
        let _ = dst.set_modified(t);
    }
    j.mark(&jid, EntryStatus::Applied);
    Ok((path, jid))
}

/// Undo of a restore: deletes that copy as its user (gone already: fine), and the folder when it is left empty.
pub fn undo_copy(user: &str, path: &str) -> Result<(), String> {
    let u = User::of(user)?;
    let p = PathBuf::from(path);
    u.run(|| match std::fs::remove_file(&p) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
        _ => {
            let _ = p.parent().map(std::fs::remove_dir); // only succeeds when empty
            Ok(())
        }
    })
    .map_err(|e| e.to_string())?
}

/// Undo of a folder restore: deletes, as its user, exactly the files and folders that copy made, then `Recovered by
/// Autoheal` when it is left empty.
pub fn undo_tree(user: &str, path: &str, files: &[String], dirs: &[String]) -> Result<(), String> {
    let u = User::of(user)?;
    let plan = r::Plan {
        files: files.iter().map(|f| (PathBuf::from(f), PathBuf::new(), 0, None)).collect(),
        dirs: dirs.iter().map(|d| (PathBuf::from(d), None)).collect(),
        ..Default::default()
    };
    let p = PathBuf::from(path);
    r::remove_tree(&u, &p, &plan)?;
    let _ = u.run(|| p.parent().map(std::fs::remove_dir));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn mount_points_unescape_and_skip_pseudo() {
        let t = "/dev/sda2 / ext4 rw 0 0\nproc /proc proc rw 0 0\n/dev/sdb1 /media/anna/USB\\040Stick vfat rw 0 0\ntmpfs /run tmpfs rw 0 0\n/dev/sda3 /home btrfs rw 0 0\n";
        assert_eq!(mount_points(t), [PathBuf::from("/media/anna/USB Stick"), PathBuf::from("/home")]);
    }

    #[test]
    fn local_time_round_trips() {
        let utc = local_utc([2026, 7, 1, 12, 0, 0]);
        assert!(utc.starts_with("2026-07-01T") && utc.ends_with(":00:00Z"), "{utc}");
    }

    #[test]
    fn snap_maps_paths_both_ways() {
        let s = Snap { root: "/snap/5/snapshot".into(), mount: "/home".into(), source: Source::Snapshot, when: String::new(), local: None };
        assert_eq!(s.of(Path::new("/home/anna/Documents")), Some(PathBuf::from("/snap/5/snapshot/anna/Documents")));
        assert_eq!(s.live(Path::new("/snap/5/snapshot/anna/Documents/Taxes")), Some(PathBuf::from("/home/anna/Documents/Taxes")));
        assert_eq!(s.of(Path::new("/etc")), None);
    }

    /// Linux, for real (gio, pdftoppm; run by hand as the desktop user): a PDF and a folder put in the Trash with `gio
    /// trash` are found, previewed (the PDF's first page, the folder's items) without changing them, the PDF restored
    /// into a journal as Ask Autoheal does and that journal's undo removing it. Everything it made is removed.
    /// `cargo test -p autoheal-core gio_trash_preview -- --ignored`
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore]
    fn gio_trash_preview_and_journaled_restore() {
        use crate::engine::Host;
        let data = std::env::temp_dir().join(format!("autoheal-trash-pv-{}", std::process::id()));
        crate::TEST_DATA.with_borrow_mut(|d| *d = Some(data.clone()));
        let me = unsafe { libc::geteuid() }.to_string();
        let u = User::of(&me).unwrap();
        let tag = format!("AutohealPreviewTest{}", std::process::id());
        let dir = u.home.join(format!(".autoheal-trash-test-{}", std::process::id()));
        std::fs::create_dir_all(dir.join(format!("{tag} folder/inner"))).unwrap();
        let pdf = "%PDF-1.4\n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj\n2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj\n3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 200]>>endobj\ntrailer<</Root 1 0 R>>\n%%EOF\n";
        std::fs::write(dir.join(format!("{tag} scan.pdf")), pdf).unwrap();
        std::fs::write(dir.join(format!("{tag} folder/a.txt")), "A").unwrap();
        for n in ["scan.pdf", "folder"] {
            assert!(std::process::Command::new("gio").arg("trash").arg(dir.join(format!("{tag} {n}"))).status().unwrap().success(), "gio trash {n}");
        }
        let cancel = AtomicBool::new(false);
        let (hits, _) = search(&me, false, &tag, None, &cancel).unwrap();
        let get = |suffix: &str| hits.iter().find(|h| h.name.ends_with(suffix) && h.source == Source::Trash).cloned();
        let (pdf_hit, folder) = (get("scan.pdf"), get("folder"));
        let stamp = |h: &Option<Hit>| h.as_ref().and_then(|h| std::fs::metadata(&h.path).ok()).and_then(|m| m.modified().ok());
        let before = [stamp(&pdf_hit), stamp(&folder)];
        let pv: Vec<Value> = [&pdf_hit, &folder].iter().map(|h| h.as_ref().map_or(Value::Null, |h| preview(&me, h).unwrap_or_default())).collect();
        let mut j = Journal::new("trash-pv", Some(data.join("journal")));
        let copy = pdf_hit.as_ref().map(|h| restore_in(&me, h, &cancel, &mut |_, _| {}, &mut j));
        let copied = copy.as_ref().and_then(|c| c.as_ref().ok()).map(|(p, _)| (p.clone(), std::fs::read_to_string(p).unwrap_or_default()));
        let mut ctx = crate::linux::Ctx::new(None, Default::default());
        let undone: Vec<bool> = j.undoable().iter().map(|e| ctx.undo(&e.undo).is_ok()).collect();
        let after = [stamp(&pdf_hit), stamp(&folder)];
        let from = pdf_hit.as_ref().map(|h| h.from.clone());
        // Clean up first, then judge: the Trash items (data and .trashinfo) and everything made here.
        for h in [&pdf_hit, &folder].into_iter().flatten() {
            let _ = if h.kind == Kind::Folder { std::fs::remove_dir_all(&h.path) } else { std::fs::remove_file(&h.path) };
            if let (Some(bin), Some(n)) = (h.path.parent().and_then(Path::parent), h.path.file_name()) {
                let _ = std::fs::remove_file(bin.join("info").join(format!("{}.trashinfo", n.to_string_lossy())));
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&data);
        assert_eq!(from.as_deref(), Some(dir.to_string_lossy().as_ref()), "original folder from .trashinfo");
        let (dest, text) = copied.expect("restored");
        assert!(text == pdf && !dest.exists() && undone == [true], "restored, then undone: {dest:?} {undone:?}");
        assert!(before == after && before.iter().all(Option::is_some), "previews and the restore only read the Trash copies");
        let shown = pv[0].to_string();
        assert!(pv[0]["kind"] == "image" && pv[0]["mime"] == "image/png", "pdftoppm picture: {}", &shown[..80.min(shown.len())]);
        assert_eq!(pv[1]["items"], json!([{"name": "inner", "folder": true}, {"name": "a.txt", "folder": false}]));
    }

    /// This Mac, for real (Finder, Quick Look, a Desktop; run by hand with Full Disk Access for the terminal): a text
    /// file, an RTF and a folder put in the Trash by Finder are found, previewed (first lines, Quick Look's picture, the
    /// folder's items) without changing them, the folder restored into a journal as Ask Autoheal does and that journal's
    /// undo removing it again. Everything it made is removed. `cargo test -p autoheal-core finder_trash_preview -- --ignored`
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore]
    fn finder_trash_preview_and_journaled_restore() {
        use crate::engine::Host;
        let data = std::env::temp_dir().join(format!("autoheal-trash-pv-{}", std::process::id()));
        crate::TEST_DATA.with_borrow_mut(|d| *d = Some(data.clone()));
        let me = unsafe { libc::geteuid() }.to_string();
        let u = User::of(&me).unwrap();
        let tag = format!("AutohealPreviewTest{}", std::process::id());
        let dir = u.home.join(format!(".autoheal-trash-test-{}", std::process::id()));
        std::fs::create_dir_all(dir.join(format!("{tag} folder/inner"))).unwrap();
        std::fs::write(dir.join(format!("{tag} notes.txt")), "rent 950\npower 64\n").unwrap();
        std::fs::write(dir.join(format!("{tag} letter.rtf")), r"{\rtf1\ansi{\fonttbl\f0 Helvetica;}\f0\fs48 Dear Anna, the taxes are done.}").unwrap();
        std::fs::write(dir.join(format!("{tag} folder/a.txt")), "A").unwrap();
        std::fs::write(dir.join(format!("{tag} folder/inner/b.txt")), "BB").unwrap();
        for n in ["notes.txt", "letter.rtf", "folder"] {
            let script = format!("tell application \"Finder\" to delete POSIX file \"{}\"", dir.join(format!("{tag} {n}")).display());
            assert!(std::process::Command::new("osascript").args(["-e", &script]).output().unwrap().status.success(), "Finder moved {n} to the Trash");
        }
        std::thread::sleep(Duration::from_secs(2));
        let cancel = AtomicBool::new(false);
        let (hits, _) = search(&me, false, &tag, None, &cancel).unwrap();
        let get = |suffix: &str| hits.iter().find(|h| h.name.ends_with(suffix) && h.source == Source::Trash).cloned();
        let (txt, rtf, folder) = (get("notes.txt"), get("letter.rtf"), get("folder"));
        let stamp = |h: &Option<Hit>| h.as_ref().and_then(|h| std::fs::metadata(&h.path).ok()).and_then(|m| m.modified().ok());
        let before = [stamp(&txt), stamp(&rtf), stamp(&folder)];
        let pv: Vec<Value> = [&txt, &rtf, &folder].iter().map(|h| h.as_ref().map_or(Value::Null, |h| preview(&me, h).unwrap_or_default())).collect();
        // The folder restored as Ask Autoheal does: into a journal, undone by that journal.
        let mut j = Journal::new("trash-pv", Some(data.join("journal")));
        let copy = folder.as_ref().map(|h| restore_in(&me, h, &cancel, &mut |_, _| {}, &mut j));
        let copied = copy.as_ref().and_then(|c| c.as_ref().ok()).map(|(p, _)| (p.clone(), p.join("inner/b.txt").is_file()));
        let mut ctx = crate::macos::Ctx::new(None, Default::default());
        let undone: Vec<bool> = j.undoable().iter().map(|e| ctx.undo(&e.undo).is_ok()).collect();
        let after = [stamp(&txt), stamp(&rtf), stamp(&folder)];
        let still = [&txt, &rtf, &folder].iter().all(|h| h.as_ref().is_some_and(|h| h.path.exists()));
        // Clean up first, then judge: the Trash items and everything made here.
        for h in [&txt, &rtf, &folder].into_iter().flatten() {
            let _ = if h.kind == Kind::Folder { std::fs::remove_dir_all(&h.path) } else { std::fs::remove_file(&h.path) };
        }
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&data);
        let (dest, deep) = copied.expect("folder restored");
        assert!(deep && !dest.exists() && undone == [true], "restored whole, then undone: {dest:?} {undone:?}");
        assert!(still && before == after && before.iter().all(Option::is_some), "previews and the restore only read the Trash copies");
        assert_eq!(pv[0], json!({"kind": "text", "text": "rent 950\npower 64"}));
        let shown = pv[1].to_string();
        assert!(pv[1]["kind"] == "image" && pv[1]["mime"] == "image/png" && pv[1]["data"].as_str().is_some_and(|d| d.len() > 1000), "Quick Look picture: {}", &shown[..80.min(shown.len())]);
        assert_eq!(pv[2]["items"], json!([{"name": "inner", "folder": true}, {"name": "a.txt", "folder": false}]));
    }

    /// This Mac, for real (needs Finder and a Desktop; run by hand): a file put in the Trash by Finder is found by the
    /// search with its original folder, restored as a copy to the Desktop, and the copy undone. Everything it made is
    /// removed afterwards. `cargo test -p autoheal-core finder_trash -- --ignored`
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore]
    fn finder_trash_round_trip() {
        let data = std::env::temp_dir().join(format!("autoheal-trash-data-{}", std::process::id()));
        crate::TEST_DATA.with_borrow_mut(|d| *d = Some(data.clone()));
        let me = unsafe { libc::geteuid() }.to_string();
        let u = User::of(&me).unwrap();
        // Inside the home (a search only looks where the user may), never in a place the user keeps things.
        let dir = u.home.join(format!(".autoheal-trash-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let name = format!("AutohealTrashTest {}.txt", std::process::id());
        std::fs::write(dir.join(&name), "taxes 2025").unwrap();
        let script = format!("tell application \"Finder\" to delete POSIX file \"{}\"", dir.join(&name).display());
        assert!(std::process::Command::new("osascript").args(["-e", &script]).output().unwrap().status.success(), "Finder moved it to the Trash");
        // Finder writes its Put Back record into the Trash's .DS_Store some seconds later.
        let ds = u.home.join(".Trash/.DS_Store");
        for _ in 0..60 {
            if std::fs::read(&ds).is_ok_and(|b| r::put_back(&b).contains_key(&name)) {
                break;
            }
            std::thread::sleep(Duration::from_millis(500));
        }

        let cancel = AtomicBool::new(false);
        let found = search(&me, false, "AutohealTrashTest", None, &cancel);
        let (hits, meta) = found.as_ref().unwrap();
        let h = hits.iter().find(|h| h.name == name && h.source == Source::Trash).cloned();
        let trashed = h.as_ref().map(|h| h.path.clone());
        let copy = h.as_ref().map(|h| restore(&me, h, &cancel, &mut |_, _| {}));
        // Clean up first, then judge.
        if let Some(t) = &trashed {
            let _ = std::fs::remove_file(t);
        }
        let _ = std::fs::remove_dir_all(&dir);
        let copied = copy.as_ref().and_then(|c| c.as_ref().ok()).map(|c| (std::fs::read_to_string(&c.0).unwrap_or_default(), c.0.clone()));
        if let Some((_, p)) = &copied {
            undo_copy(&me, &p.to_string_lossy()).unwrap();
            assert!(!p.exists(), "undo removed the copy");
        }
        let _ = std::fs::remove_dir_all(&data);
        assert_eq!(meta["full_disk_access"], true, "this test needs Full Disk Access for the terminal");
        let h = h.expect("found in the Trash");
        assert_eq!(h.from, dir.to_string_lossy(), "original folder from the Put Back record");
        assert!(h.when.starts_with(&crate::utc(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs())[..10]), "deleted today: {}", h.when);
        let (text, path) = copied.expect("restored");
        assert_eq!(text, "taxes 2025");
        assert_eq!(path, u.desktop().join(FOLDER).join(&name));
    }
}
