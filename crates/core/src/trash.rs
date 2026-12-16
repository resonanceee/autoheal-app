//! Big files in the user's own folders, and moving them to the Trash with an Undo (issue #48). Ask Autoheal offers to
//! free space with the exact files (name, folder, size, date); the user ticks which. They go to the user's Trash
//! (macOS `~/.Trash`, the freedesktop Trash on Linux, the Recycle Bin on Windows) as that user, journaled first, so
//! Undo puts each one back. Nothing here deletes a user's file: emptying the Trash stays the user's own act.
//! "Copy first" copies them to a folder the user picked (a USB drive, iCloud Drive) as that user and checks every copy's
//! size before removal is offered.

use crate::journal::{EntryStatus, Journal, Trashed, Undo};
use crate::recover::{AsUser, Budget};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// Files from this size are offered: smaller ones free too little to matter.
pub const MIN: u64 = 100 << 20;
/// At most this many, the biggest.
pub const MOST: usize = 8;
const GB: f64 = 1024.0 * 1024.0 * 1024.0;

/// Nearly full: under 10 GB or under 5% free (the slow rules' `disk_full`, the same on every OS).
pub fn nearly_full(free: u64, size: u64) -> bool {
    (free as f64) < (10.0 * GB).max(0.05 * size as f64)
}

/// Whole GB, as the slow rules write free space ("4 GB").
pub fn gb(b: u64) -> String {
    format!("{:.0} GB", (b as f64 / GB).max(1.0))
}

/// A file's size as the app writes it (`found.ts` sizeText): "12 GB", "5.7 GB", "650 MB".
pub fn size(b: u64) -> String {
    let g = b as f64 / GB;
    if b < 1 << 30 { format!("{} MB", (b >> 20).max(1)) } else if g < 10.0 { format!("{g:.1} GB") } else { format!("{g:.0} GB") }
}

const VIDEO: &[&str] = &["mov", "mp4", "m4v", "avi", "mkv", "wmv", "mts", "m2ts", "3gp", "webm", "mpg", "mpeg", "flv", "vob"];

pub fn is_video(name: &str) -> bool {
    Path::new(name).extension().is_some_and(|e| VIDEO.contains(&e.to_string_lossy().to_lowercase().as_str()))
}

/// Folders that are one thing to the user (an app, a Photos or iMovie library, a disk image bundle): never opened, so
/// nothing inside one is ever offered.
const PACKAGES: &[&str] = &["app", "photoslibrary", "photolibrary", "migratedphotolibrary", "aplibrary", "imovielibrary", "fcpbundle", "logicx", "band", "musiclibrary", "tvlibrary", "bundle", "framework", "sparsebundle", "pkg"];
/// Folders never walked: programs' own data and other trashes.
const SKIP: &[&str] = &["node_modules", "$recycle.bin", "appdata", "library", "trash"];

fn package(name: &str) -> bool {
    Path::new(name).extension().is_some_and(|e| PACKAGES.contains(&e.to_string_lossy().to_lowercase().as_str()))
}

/// A cloud file that is only a placeholder here (iCloud's dataless file, OneDrive's online-only file): moving it frees
/// nothing on this disk.
fn placeholder(m: &std::fs::Metadata) -> bool {
    #[cfg(target_os = "macos")]
    {
        use std::os::macos::fs::MetadataExt;
        m.st_flags() & 0x4000_0000 != 0 // SF_DATALESS
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        m.file_attributes() & (0x1000 | 0x4_0000 | 0x40_0000) != 0 // OFFLINE, RECALL_ON_OPEN, RECALL_ON_DATA_ACCESS
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = m;
        false
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Big {
    pub path: PathBuf,
    pub size: u64,
    pub modified: Option<SystemTime>,
}

/// The `most` biggest files of at least `min` bytes under `roots` (links, hidden files and packages left out).
pub fn largest(roots: &[PathBuf], min: u64, most: usize, b: &mut Budget) -> Vec<Big> {
    let mut all: Vec<Big> = vec![];
    let mut stack: Vec<PathBuf> = roots.to_vec();
    'walk: while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            if !b.go() {
                break 'walk;
            }
            let name = e.file_name().to_string_lossy().to_string();
            let Ok(m) = std::fs::symlink_metadata(e.path()) else { continue };
            if name.starts_with('.') || crate::recover::is_link(&m) {
                continue;
            }
            if m.is_dir() {
                if !package(&name) && !SKIP.contains(&name.to_lowercase().as_str()) {
                    stack.push(e.path());
                }
            } else if m.is_file() && m.len() >= min && !placeholder(&m) {
                all.push(Big { path: e.path(), size: m.len(), modified: m.modified().ok() });
            }
        }
    }
    all.sort_by(|a, b| b.size.cmp(&a.size).then_with(|| a.path.cmp(&b.path)));
    all.dedup_by(|a, b| a.path == b.path);
    all.truncate(most);
    all
}

/// The scan's answer: the disk's free and total bytes, whether it is nearly full, and the biggest files.
fn answer(free: u64, total: u64, found: &[Big], denied: bool) -> Value {
    let files: Vec<Value> = found
        .iter()
        .map(|f| {
            let name = f.path.file_name().map_or(String::new(), |n| n.to_string_lossy().to_string());
            let from = f.path.parent().map_or(String::new(), |p| p.to_string_lossy().to_string());
            json!({"path": f.path, "name": name, "from": from, "size": f.size, "when": f.modified.map(crate::recover::system_utc), "video": is_video(&name)})
        })
        .collect();
    let mut v = json!({"free": free, "size": total, "nearly_full": nearly_full(free, total), "files": files});
    if denied {
        v["full_disk_access"] = json!(false);
    }
    v
}

/// Copies `files` into `dest` as the user (never over an existing file: "name (2).ext"), each copy's size checked
/// against its file. Any failure removes the copies this call made. Ok: the bytes copied.
pub fn copy_checked<U: AsUser>(u: &U, files: &[PathBuf], dest: &Path) -> Result<u64, String> {
    const FAILED: &str = "Autoheal could not copy every file there. Nothing was removed.";
    let mut made: Vec<PathBuf> = vec![];
    let mut total = 0;
    for f in files {
        let name = f.file_name().map(|n| n.to_string_lossy().to_string()).ok_or(FAILED)?;
        let one = u.run(|| -> std::io::Result<(PathBuf, u64)> {
            use std::io::Write;
            let mut from = std::fs::File::open(f)?;
            let want = from.metadata()?.len();
            let (mut to, path) = (1..1000)
                .find_map(|n| {
                    let p = dest.join(crate::recover::numbered(&name, n));
                    match std::fs::OpenOptions::new().write(true).create_new(true).open(&p) {
                        Ok(t) => Some(Ok((t, p))),
                        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => None,
                        Err(e) => Some(Err(e)),
                    }
                })
                .unwrap_or_else(|| Err(std::io::ErrorKind::AlreadyExists.into()))?;
            let got = std::io::copy(&mut from, &mut to).and_then(|_| to.flush()).and_then(|_| to.sync_all()).and_then(|_| std::fs::metadata(&path)).map(|m| m.len());
            match got {
                Ok(n) if n == want => Ok((path, n)),
                other => {
                    drop(to);
                    let _ = std::fs::remove_file(&path);
                    Err(other.err().unwrap_or_else(|| std::io::Error::other("the copy's size differs")))
                }
            }
        });
        match one.and_then(|r| r) {
            Ok((p, n)) => {
                made.push(p);
                total += n;
            }
            Err(_) => {
                for p in &made {
                    let _ = u.run(|| std::fs::remove_file(p));
                }
                return Err(FAILED.into());
            }
        }
    }
    Ok(total)
}

/// Moves `files` to the user's Trash, journaled in `j` before the first one moves (Undo puts back each that moved).
/// Ok: the files that moved (with their sizes) and the journal id; files that could not move stay where they are.
pub fn to_trash(sid: &str, files: &[PathBuf], j: &mut Journal) -> Result<(Vec<(PathBuf, u64)>, String), String> {
    let u = os::user(sid)?;
    let mut plan = vec![];
    for f in files {
        let m = std::fs::symlink_metadata(f).map_err(|_| "That file is no longer there.")?;
        if !m.is_file() {
            return Err("Autoheal only moves files to the Trash.".into());
        }
        plan.push((os::plan(&u, sid, f)?, m.len()));
    }
    let jid = j.record("trash_files", Undo::Trash { user: sid.into(), items: plan.iter().map(|p| p.0.clone()).collect() })?;
    let moved: Vec<(PathBuf, u64)> = plan.iter().filter(|(t, n)| os::put(&u, t, *n).is_ok()).map(|(t, n)| (PathBuf::from(&t.from), *n)).collect();
    j.mark(&jid, if moved.is_empty() { EntryStatus::Failed } else { EntryStatus::Applied });
    if moved.is_empty() {
        return Err(os::CANT.into());
    }
    Ok((moved, jid))
}

/// Undo of `to_trash`: each file back where it was (that name taken by now: "name (2).ext"), as its user. One no
/// longer in the Trash (emptied since) is an error; one that never moved or is back already is fine.
pub fn undo(user: &str, items: &[Trashed]) -> Result<(), String> {
    let u = os::user(user)?;
    let gone: Vec<&str> = items.iter().filter(|t| put_back(&u, t).is_err()).map(|t| t.from.as_str()).collect();
    if gone.is_empty() { Ok(()) } else { Err(format!("Not in the Trash any more: {}", gone.join(", "))) }
}

fn put_back<U: AsUser>(u: &U, t: &Trashed) -> std::io::Result<()> {
    let (at, from) = (Path::new(&t.at), Path::new(&t.from));
    u.run(|| {
        if std::fs::symlink_metadata(at).is_err() {
            return if from.exists() { Ok(()) } else { Err(std::io::ErrorKind::NotFound.into()) };
        }
        let name = from.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let dir = from.parent().ok_or(std::io::ErrorKind::NotFound)?;
        // shortcut: exists-then-rename; a race only with the user's own folder at that moment.
        let to = (1..1000).map(|n| dir.join(crate::recover::numbered(&name, n))).find(|p| std::fs::symlink_metadata(p).is_err()).ok_or(std::io::ErrorKind::AlreadyExists)?;
        std::fs::rename(at, &to)?;
        if let Some(i) = &t.info {
            let _ = std::fs::remove_file(i);
        }
        Ok(())
    })?
}

/// The first free name for `name` in `dir` (also free as `<name>.trashinfo` in `info`, Linux).
fn free_name(dir: &Path, name: &str, info: Option<&Path>) -> Option<String> {
    (1..1000).map(|n| crate::recover::numbered(name, n)).find(|n| std::fs::symlink_metadata(dir.join(n)).is_err() && info.is_none_or(|i| std::fs::symlink_metadata(i.join(format!("{n}.trashinfo"))).is_err()))
}

/// A freedesktop `.trashinfo` (Trash spec 1.0) for `path` deleted at `when` (`YYYY-MM-DDThh:mm:ss`).
pub fn trashinfo(path: &str, when: &str) -> String {
    let enc: String = path.bytes().map(|c| if c.is_ascii_alphanumeric() || b"/-_.~".contains(&c) { (c as char).to_string() } else { format!("%{c:02X}") }).collect();
    format!("[Trash Info]\nPath={enc}\nDeletionDate={when}\n")
}

/// A Recycle Bin `$I` record, version 2 (Windows 10+; `recover::parse_i` reads it): size, deletion FILETIME, path.
pub fn i_record(size: u64, deleted: u64, path: &str) -> Vec<u8> {
    let wide: Vec<u16> = path.encode_utf16().chain([0]).collect();
    let mut b = Vec::with_capacity(28 + wide.len() * 2);
    b.extend(2u64.to_le_bytes());
    b.extend(size.to_le_bytes());
    b.extend(deleted.to_le_bytes());
    b.extend((wide.len() as u32).to_le_bytes());
    b.extend(wide.iter().flat_map(|c| c.to_le_bytes()));
    b
}

/// The scan for `sid`: free space of the disk their home is on and their biggest files (Desktop, Documents,
/// Downloads, Movies or Videos, Music, Pictures).
pub fn scan(sid: &str, cancel: &std::sync::atomic::AtomicBool) -> Result<Value, String> {
    let (roots, (free, total), denied) = os::roots(sid)?;
    let mut b = Budget::new(Duration::from_secs(20), 300_000, cancel);
    let found = largest(&roots, MIN, MOST, &mut b);
    Ok(answer(free, total, &found, denied))
}

/// Files the user named (the model's `trash_files`), as a scan answers: each must be a plain file (no link) inside
/// one of the folders a scan looks at, so nothing of the system or another user's is ever offered.
pub fn checked(sid: &str, paths: &[PathBuf]) -> Result<Value, String> {
    const NOT: &str = "Autoheal only moves files from your own folders (Desktop, Documents, Downloads, pictures, music, videos) to the Trash.";
    let (roots, (free, total), _) = os::roots(sid)?;
    let roots: Vec<PathBuf> = roots.iter().filter_map(|r| std::fs::canonicalize(r).ok()).collect();
    let mut found = vec![];
    for p in paths {
        let m = std::fs::symlink_metadata(p).map_err(|_| "That file is no longer there.")?;
        let real = std::fs::canonicalize(p).map_err(|_| "That file is no longer there.")?;
        if !m.is_file() || crate::recover::is_link(&m) || !roots.iter().any(|r| crate::recover::inside(&real, r)) {
            return Err(NOT.into());
        }
        found.push(Big { path: p.clone(), size: m.len(), modified: m.modified().ok() });
    }
    if found.is_empty() {
        return Err("That file is no longer there.".into());
    }
    Ok(answer(free, total, &found, false))
}

/// Folders a copy can go to before removal: connected drives (not the system disk) and, on a Mac, iCloud Drive.
pub fn destinations(sid: &str) -> Vec<Value> {
    os::destinations(sid)
}

/// "Copy first": `files` copied into `dest` as `sid`, checked. Ok: the bytes copied.
pub fn copy_for(sid: &str, files: &[PathBuf], dest: &Path) -> Result<u64, String> {
    let u = os::user(sid)?;
    if !dest.is_absolute() || !dest.is_dir() {
        return Err("That folder is not there any more.".into());
    }
    copy_checked(&u, files, dest)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod os {
    use super::*;
    use crate::recover_unix::User;
    use std::os::unix::fs::MetadataExt;

    pub const CANT: &str = "Autoheal could not move those files to the Trash.";

    pub fn user(sid: &str) -> Result<User, String> {
        User::of(sid)
    }

    fn space(p: &Path) -> Option<(u64, u64)> {
        let c = std::ffi::CString::new(p.to_string_lossy().as_bytes()).ok()?;
        let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
        (unsafe { libc::statvfs(c.as_ptr(), &mut s) } == 0).then(|| (s.f_bavail as u64 * s.f_frsize as u64, s.f_blocks as u64 * s.f_frsize as u64))
    }

    pub fn roots(sid: &str) -> Result<(Vec<PathBuf>, (u64, u64), bool), String> {
        let u = User::of(sid)?;
        let roots: Vec<PathBuf> = ["desktop", "documents", "downloads", "videos", "music", "pictures"].iter().map(|n| u.named(n)).collect();
        // macOS: Desktop, Documents and Downloads are readable only with Full Disk Access (TCC), root or not.
        let denied = roots.iter().any(|r| std::fs::read_dir(r).is_err_and(|e| e.kind() == std::io::ErrorKind::PermissionDenied));
        let sp = space(&u.home).ok_or("Autoheal could not read the free disk space.")?;
        Ok((roots, sp, denied))
    }

    /// macOS: `~/.Trash`. Linux: `~/.local/share/Trash` (shortcut: not $XDG_DATA_HOME, which the service can't see).
    fn trash(u: &User) -> PathBuf {
        if cfg!(target_os = "macos") { u.home.join(".Trash") } else { u.home.join(".local/share/Trash") }
    }

    pub fn plan(u: &User, _sid: &str, from: &Path) -> Result<Trashed, String> {
        const OTHER_DISK: &str = "Autoheal only moves files on the main disk to the Trash.";
        let t = trash(u);
        let (files, info) = if cfg!(target_os = "macos") { (t.clone(), None) } else { (t.join("files"), Some(t.join("info"))) };
        u.run(|| {
            for d in [Some(&files), info.as_ref()].into_iter().flatten() {
                let _ = std::fs::create_dir_all(d);
            }
        })
        .map_err(|_| CANT)?;
        let same = |a: &Path, b: &Path| std::fs::metadata(a).ok().zip(std::fs::metadata(b).ok()).is_some_and(|(a, b)| a.dev() == b.dev());
        if !same(from, &files) {
            return Err(OTHER_DISK.into());
        }
        let name = from.file_name().map(|n| n.to_string_lossy().to_string()).ok_or(CANT)?;
        let n = free_name(&files, &name, info.as_deref()).ok_or(CANT)?;
        Ok(Trashed { from: from.to_string_lossy().into(), at: files.join(&n).to_string_lossy().into(), info: info.map(|i| i.join(format!("{n}.trashinfo")).to_string_lossy().into()) })
    }

    pub fn put(u: &User, t: &Trashed, _size: u64) -> std::io::Result<()> {
        u.run(|| {
            if let Some(i) = &t.info {
                use std::io::Write;
                // shortcut: the deletion time in UTC, written as local; only file managers' "Deleted" column shows it.
                let now = crate::recover::system_utc(SystemTime::now());
                std::fs::OpenOptions::new().write(true).create_new(true).open(i)?.write_all(trashinfo(&t.from, now.trim_end_matches('Z')).as_bytes())?;
            }
            if std::fs::symlink_metadata(&t.at).is_ok() {
                return Err(std::io::ErrorKind::AlreadyExists.into());
            }
            std::fs::rename(&t.from, &t.at).inspect_err(|_| {
                if let Some(i) = &t.info {
                    let _ = std::fs::remove_file(i);
                }
            })
        })?
    }

    pub fn destinations(sid: &str) -> Vec<Value> {
        let Ok(u) = User::of(sid) else { return vec![] };
        let root = std::fs::metadata("/").map(|m| m.dev()).ok();
        let mut out = vec![];
        let user = u.home.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let bases = if cfg!(target_os = "macos") { vec![PathBuf::from("/Volumes")] } else { vec![PathBuf::from("/media").join(&user), PathBuf::from("/run/media").join(&user)] };
        for e in bases.iter().flat_map(std::fs::read_dir).flatten().flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            let Ok(m) = std::fs::symlink_metadata(e.path()) else { continue };
            // macOS: the startup disk is a link to / in /Volumes; snapshots and system volumes are hidden or on /.
            if name.starts_with('.') || !m.is_dir() || Some(m.dev()) == root || name.starts_with("com.apple") {
                continue;
            }
            out.push(json!({"name": name, "path": e.path(), "kind": "drive"}));
        }
        let icloud = u.home.join("Library/Mobile Documents/com~apple~CloudDocs");
        if cfg!(target_os = "macos") && icloud.is_dir() {
            out.push(json!({"name": "iCloud Drive", "path": icloud, "kind": "icloud"}));
        }
        out
    }
}

#[cfg(windows)]
mod os {
    use super::*;
    use crate::win::recover::{self as wr, User};

    pub const CANT: &str = "Autoheal could not move those files to the Recycle Bin.";

    pub fn user(sid: &str) -> Result<User, String> {
        wr::session_token(sid).map(User).ok_or_else(|| wr::SIGN_IN.to_string())
    }

    /// Local disks (`DriveType` 2 removable, 3 fixed) with their free and total bytes and label.
    fn disks() -> Vec<Value> {
        let v = crate::win::ps_json("@(Get-CimInstance Win32_LogicalDisk -EA SilentlyContinue | ? { $_.DriveType -in 2,3 } | % { @{id=$_.DeviceID; type=[int]$_.DriveType; label=[string]$_.VolumeName; free=[uint64]$_.FreeSpace; size=[uint64]$_.Size} })").unwrap_or_default();
        match v {
            Value::Array(a) => a,
            Value::Null => vec![],
            one => vec![one],
        }
    }

    fn drive_of(p: &str) -> String {
        p.get(..2).unwrap_or("").to_uppercase()
    }

    pub fn roots(sid: &str) -> Result<(Vec<PathBuf>, (u64, u64), bool), String> {
        let f = wr::facts(sid)?;
        let profile = f["profile"].as_str().filter(|p| !p.is_empty()).ok_or("Autoheal could not find your user folder.")?;
        let mut roots: Vec<PathBuf> = ["desktop", "documents", "downloads", "pictures"].iter().filter_map(|k| f[*k].as_str()).map(PathBuf::from).collect();
        roots.extend([Path::new(profile).join("Videos"), Path::new(profile).join("Music")]);
        let d = disks().into_iter().find(|d| d["id"].as_str().is_some_and(|id| id.eq_ignore_ascii_case(&drive_of(profile)))).ok_or("Autoheal could not read the free disk space.")?;
        Ok((roots, (d["free"].as_u64().unwrap_or(0), d["size"].as_u64().unwrap_or(0)), false))
    }

    /// Explorer's names: `$R` + 6 random letters or digits + the extension, and the `$I` record with the same tail.
    fn tail(from: &Path) -> String {
        use std::hash::{BuildHasher, Hasher};
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write(from.to_string_lossy().as_bytes());
        h.write_u128(SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_nanos());
        let mut n = h.finish();
        let id: String = (0..6).map(|_| { let c = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789"[(n % 36) as usize]; n /= 36; c as char }).collect();
        let ext = from.extension().map_or(String::new(), |e| format!(".{}", e.to_string_lossy()));
        format!("{id}{ext}")
    }

    pub fn plan<U: AsUser>(_u: &U, sid: &str, from: &Path) -> Result<Trashed, String> {
        let from = wr::plain(from);
        let s = from.to_string_lossy().to_string();
        if !crate::win::slow::valid_sid(sid) || s.as_bytes().get(1) != Some(&b':') {
            return Err(CANT.into());
        }
        let bin = PathBuf::from(format!(r"{}\$Recycle.Bin\{sid}", drive_of(&s)));
        let t = (0..10).map(|_| tail(&from)).find(|t| !bin.join(format!("$R{t}")).exists() && !bin.join(format!("$I{t}")).exists()).ok_or(CANT)?;
        Ok(Trashed { from: s, at: bin.join(format!("$R{t}")).to_string_lossy().into(), info: Some(bin.join(format!("$I{t}")).to_string_lossy().into()) })
    }

    pub fn put(u: &User, t: &Trashed, size: u64) -> std::io::Result<()> {
        put_as(u, t, size)
    }

    /// The move itself, as `u`: the user's own Recycle Bin folder (made when missing: Explorer makes it the same way,
    /// as the user), the `$I` record, then the file renamed to `$R`. Explorer lists it and its Restore works.
    pub(super) fn put_as<U: AsUser>(u: &U, t: &Trashed, size: u64) -> std::io::Result<()> {
        let info = t.info.as_deref().ok_or(std::io::ErrorKind::InvalidInput)?;
        u.run(|| {
            use std::io::Write;
            if let Some(bin) = Path::new(info).parent() {
                match std::fs::create_dir(bin) {
                    Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => return Err(e),
                    _ => {}
                }
            }
            if Path::new(&t.at).exists() {
                return Err(std::io::ErrorKind::AlreadyExists.into());
            }
            // FILETIME: 100 ns since 1601.
            let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default();
            let ft = (now.as_secs() + 11_644_473_600) * 10_000_000 + u64::from(now.subsec_nanos() / 100);
            std::fs::OpenOptions::new().write(true).create_new(true).open(info)?.write_all(&i_record(size, ft, &t.from))?;
            std::fs::rename(&t.from, &t.at).inspect_err(|_| {
                let _ = std::fs::remove_file(info);
            })
        })?
    }

    pub fn destinations(sid: &str) -> Vec<Value> {
        let system = wr::facts(sid).ok().and_then(|f| f["profile"].as_str().map(drive_of)).unwrap_or_else(|| "C:".into());
        disks()
            .into_iter()
            .filter_map(|d| {
                let id = d["id"].as_str()?.to_uppercase();
                let label = d["label"].as_str().filter(|l| !l.trim().is_empty());
                (id != system).then(|| json!({"name": label.map_or(id.clone(), |l| format!("{l} ({id})")), "path": format!(r"{id}\"), "kind": "drive"}))
            })
            .collect()
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
mod os {
    use super::*;
    pub const CANT: &str = "Autoheal could not move those files to the Trash.";
    pub struct User;
    impl AsUser for User {
        fn run<T>(&self, f: impl FnOnce() -> T) -> std::io::Result<T> {
            Ok(f())
        }
    }
    pub fn user(_: &str) -> Result<User, String> {
        Err(CANT.into())
    }
    pub fn roots(_: &str) -> Result<(Vec<PathBuf>, (u64, u64), bool), String> {
        Err(CANT.into())
    }
    pub fn plan(_: &User, _: &str, _: &Path) -> Result<Trashed, String> {
        Err(CANT.into())
    }
    pub fn put(_: &User, _: &Trashed, _: u64) -> std::io::Result<()> {
        Err(std::io::ErrorKind::Unsupported.into())
    }
    pub fn destinations(_: &str) -> Vec<Value> {
        vec![]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;

    /// The test runs as itself: file operations as "the user" are just done.
    struct Me;
    impl AsUser for Me {
        fn run<T>(&self, f: impl FnOnce() -> T) -> std::io::Result<T> {
            Ok(f())
        }
    }

    fn dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("autoheal-trash-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn nearly_full_matches_the_slow_rules() {
        assert!(nearly_full(9 << 30, 100 << 30) && nearly_full(40 << 30, 1000 << 30));
        assert!(!nearly_full(60 << 30, 1000 << 30) && !nearly_full(200 << 30, 256 << 30));
        assert_eq!((gb(4 << 30), size(12_455_000_000), size(650 << 20)), ("4 GB".into(), "12 GB".into(), "650 MB".into()));
    }

    #[test]
    fn largest_skips_small_hidden_linked_and_packaged_files() {
        let d = dir("scan");
        for (p, n) in [("Movies/clip.mov", 300), ("Documents/a.pdf", 5), ("Documents/.hidden.mov", 400), ("Movies/Lib.photoslibrary/x.mov", 500), ("Downloads/big.dmg", 200)] {
            let p = d.join(p);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::File::create(&p).unwrap().set_len(n).unwrap();
        }
        let cancel = AtomicBool::new(false);
        let mut b = Budget::new(Duration::from_secs(10), 10_000, &cancel);
        let got = largest(&[d.join("Movies"), d.join("Documents"), d.join("Downloads")], 100, 5, &mut b);
        assert_eq!(got.iter().map(|f| f.path.strip_prefix(&d).unwrap().to_path_buf()).collect::<Vec<_>>(), [PathBuf::from("Movies/clip.mov"), PathBuf::from("Downloads/big.dmg")]);
        let v = answer(4 << 30, 256 << 30, &got, false);
        assert_eq!((v["nearly_full"].as_bool(), v["files"][0]["name"].as_str(), v["files"][0]["video"].as_bool(), v["files"][1]["video"].as_bool()), (Some(true), Some("clip.mov"), Some(true), Some(false)));
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn copies_are_checked_and_never_overwrite() {
        let d = dir("copy");
        let (src, dest) = (d.join("src"), d.join("usb"));
        std::fs::create_dir_all(&src).unwrap();
        std::fs::create_dir_all(&dest).unwrap();
        std::fs::write(src.join("a.mov"), b"aaaa").unwrap();
        std::fs::write(src.join("b.mp4"), b"bb").unwrap();
        std::fs::write(dest.join("a.mov"), b"older").unwrap();
        assert_eq!(copy_checked(&Me, &[src.join("a.mov"), src.join("b.mp4")], &dest), Ok(6));
        assert_eq!((std::fs::read(dest.join("a.mov")).unwrap(), std::fs::read(dest.join("a (2).mov")).unwrap()), (b"older".to_vec(), b"aaaa".to_vec()));
        // One missing: what this call copied is removed again, nothing else.
        assert!(copy_checked(&Me, &[src.join("b.mp4"), src.join("gone.mov")], &dest).is_err());
        assert!(!dest.join("b (2).mp4").exists() && dest.join("b.mp4").exists());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn trash_records_round_trip() {
        let (size, ft, path) = (12_455_000_000u64, 134_087_000_000_000_000u64, r"C:\Users\anna\Documents\Clip 1.mov");
        assert_eq!(crate::recover::parse_i(&i_record(size, ft, path)), Some((size, ft, path.to_string())));
        let info = trashinfo("/home/anna/Videos/Mein Film #1.mkv", "2026-12-15T10:00:00");
        let (p, when) = crate::recover::parse_trashinfo(&info).unwrap();
        assert_eq!((p.as_str(), when), ("/home/anna/Videos/Mein Film #1.mkv", Some([2026, 12, 15, 10, 0, 0])));
    }

    /// The real move and its Undo, in a temporary folder standing in for the home (macOS and Linux trash layouts;
    /// Windows: the Recycle Bin of the test's own drive and SID in the lab).
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn trash_and_undo_in_a_temp_home() {
        let d = dir("home");
        let u = crate::recover_unix::User { uid: unsafe { libc::geteuid() }, gid: unsafe { libc::getegid() }, home: d.clone() };
        let docs = d.join("Documents");
        std::fs::create_dir_all(&docs).unwrap();
        let f = docs.join("clip.mov");
        std::fs::write(&f, b"video").unwrap();
        let t = os::plan(&u, "", &f).unwrap();
        os::put(&u, &t, 5).unwrap();
        assert!(!f.exists() && Path::new(&t.at).exists());
        if cfg!(target_os = "linux") {
            assert!(std::fs::read_to_string(t.info.as_ref().unwrap()).unwrap().contains("Path=") && t.at.ends_with(".local/share/Trash/files/clip.mov"));
        } else {
            assert!(t.at.ends_with(".Trash/clip.mov"));
        }
        // A second file of that name gets its own Trash name; the first one's place was taken again by then.
        std::fs::write(&f, b"new").unwrap();
        let t2 = os::plan(&u, "", &f).unwrap();
        os::put(&u, &t2, 3).unwrap();
        assert!(t2.at.ends_with("clip (2).mov"));
        put_back(&Me, &t).unwrap();
        std::fs::write(d.join("x"), b"").unwrap();
        put_back(&Me, &t2).unwrap();
        assert_eq!((std::fs::read(&f).unwrap(), std::fs::read(docs.join("clip (2).mov")).unwrap()), (b"video".to_vec(), b"new".to_vec()));
        assert!(t.info.as_ref().is_none_or(|i| !Path::new(i).exists()));
        // Emptied from the Trash since: Undo says so; back already: fine.
        assert!(put_back(&Me, &Trashed { from: docs.join("gone.mov").to_string_lossy().into(), at: d.join("nope").to_string_lossy().into(), info: None }).is_err());
        put_back(&Me, &t).unwrap();
        std::fs::remove_dir_all(d).unwrap();
    }

    /// The user's real Trash, for a file made only for this (`AUTOHEAL_TRASH_TEST_DIR`, a scratch folder on the home's
    /// disk): journaled move, then Undo through the journal's own record. Manual: `cargo test -- --ignored real_trash`.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    #[ignore]
    fn real_trash_round_trip() {
        let dir = PathBuf::from(std::env::var("AUTOHEAL_TRASH_TEST_DIR").expect("a scratch folder"));
        let f = dir.join(format!("autoheal-trash-test-{}.mov", std::process::id()));
        std::fs::write(&f, b"not a real video").unwrap();
        let sid = unsafe { libc::geteuid() }.to_string();
        let jdir = dir.join("journal");
        let mut j = Journal::new("trash-test", Some(jdir.clone()));
        let (moved, _) = to_trash(&sid, std::slice::from_ref(&f), &mut j).unwrap();
        let Undo::Trash { items, .. } = &j.entries[0].undo else { panic!() };
        println!("moved {} to {}", f.display(), items[0].at);
        assert!(moved.len() == 1 && !f.exists() && Path::new(&items[0].at).exists());
        undo(&sid, items).unwrap();
        assert!(f.exists() && !Path::new(&items[0].at).exists());
        std::fs::remove_file(&f).unwrap();
        std::fs::remove_dir_all(jdir).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn recycle_and_undo_in_a_temp_folder() {
        // The test's own SID: `whoami /user /fo csv /nh`.
        let out = std::process::Command::new("whoami").args(["/user", "/fo", "csv", "/nh"]).output().unwrap();
        let sid = String::from_utf8_lossy(&out.stdout).trim().rsplit(',').next().unwrap().trim_matches('"').to_string();
        let d = dir("bin");
        let f = d.join("clip.mov");
        std::fs::write(&f, b"video").unwrap();
        let t = os::plan(&Me, &sid, &f).unwrap();
        os::put_as(&Me, &t, 5).unwrap();
        assert!(!f.exists() && Path::new(&t.at).exists());
        assert_eq!(crate::recover::parse_i(&std::fs::read(t.info.as_ref().unwrap()).unwrap()).map(|x| x.2), Some(t.from.clone()));
        // Explorer's own Recycle Bin (shell namespace 10) lists it under its name and original folder.
        let shell = r"$b = (New-Object -ComObject Shell.Application).NameSpace(10); $b.Items() | % { $b.GetDetailsOf($_, 0) + '|' + $b.GetDetailsOf($_, 1) }";
        let seen = std::process::Command::new("powershell").args(["-NoProfile", "-Command", shell]).output().unwrap();
        let seen = String::from_utf8_lossy(&seen.stdout);
        println!("recycle bin lists: {}", seen.lines().filter(|l| l.contains("clip")).collect::<Vec<_>>().join("; "));
        // shortcut: CI runners may have no shell (Explorer) to ask; the lab laptop checks it.
        assert!(std::env::var_os("CI").is_some() || seen.lines().any(|l| l.starts_with("clip") && l.contains(&d.to_string_lossy().to_string())), "{seen}");
        put_back(&Me, &t).unwrap();
        assert!(f.exists() && !Path::new(t.info.as_ref().unwrap()).exists());
        std::fs::remove_dir_all(d).unwrap();
    }
}
