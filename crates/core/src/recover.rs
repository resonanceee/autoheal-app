//! "Recover a deleted file" (Windows service `win/recover.rs`, macOS and Linux `recover_unix.rs`): the parts that are
//! plain data or plain file copying, unit-tested on any OS. Search is read-only; a restore copies one file or folder the search (or "what's missing")
//! found. Results are kept per caller for a few minutes and the client only ever sees opaque ids (`Store`). A preview
//! (`preview_basic`) only reads.

use serde::Serialize;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Where a copy was found.
#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    #[default]
    RecycleBin,
    RestorePoint,
    FileHistory,
    DropboxCache,
    /// macOS and Linux: the user's Trash.
    Trash,
    /// macOS: a Time Machine local snapshot or backup.
    TimeMachine,
    /// Linux: a Snapper or Timeshift snapshot.
    Snapshot,
}

impl Source {
    /// An earlier copy of a whole folder (restore point, snapshot, backup): the same file is in many of them.
    pub fn earlier_copy(self) -> bool {
        matches!(self, Source::RestorePoint | Source::TimeMachine | Source::Snapshot)
    }
}

/// A file, or a whole folder (restored as a tree).
#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    #[default]
    File,
    Folder,
}

/// One copy of a file or folder that may be the deleted one.
#[derive(Serialize, Clone, Debug, PartialEq, Default)]
pub struct Hit {
    /// Opaque, given by `Store::put`; the client sends it back to restore.
    pub id: String,
    pub kind: Kind,
    pub name: String,
    /// The folder it was in.
    pub from: String,
    pub source: Source,
    /// UTC: when the restore point was made / the file was deleted / File History saved it / the cache got it.
    pub when: String,
    /// UTC: the file's own last change, when known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modified: Option<String>,
    /// A folder: the total of its files.
    pub size: u64,
    /// A folder: how many files it holds.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub files: Option<u64>,
    /// Service side only: the file or folder to copy.
    #[serde(skip)]
    pub path: PathBuf,
}

/// The typed part of a file name: 1-100 characters, no path or wildcard characters (a `*` the user types is dropped:
/// matching is "name contains" anyway).
pub fn query(q: &str) -> Result<String, String> {
    let q: String = q.trim().chars().filter(|c| *c != '*').collect();
    let n = q.chars().count();
    if n == 0 || n > 100 || q.chars().any(|c| c.is_control() || r#"\/:<>"|?"#.contains(c)) {
        return Err("Type part of the file or folder name, up to 100 characters.".into());
    }
    Ok(q)
}

/// Case-insensitive "name contains".
pub fn matches(name: &str, query: &str) -> bool {
    name.to_lowercase().contains(&query.to_lowercase())
}

/// A Recycle Bin `$I` file: (original size, deletion time as a FILETIME, original full path). Not documented by
/// Microsoft; the layout every forensic tool reads: version 1 (Vista-8.1) = i64 version, i64 size, FILETIME, 260 UTF-16
/// characters; version 2 (Windows 10+) = the same three, then an i32 length in characters (with the NUL), the path.
pub fn parse_i(b: &[u8]) -> Option<(u64, u64, String)> {
    let u64_at = |o: usize| Some(u64::from_le_bytes(b.get(o..o + 8)?.try_into().ok()?));
    let (version, size, deleted) = (u64_at(0)?, u64_at(8)?, u64_at(16)?);
    let (start, chars) = match version {
        1 => (24, 260),
        2 => (28, u32::from_le_bytes(b.get(24..28)?.try_into().ok()?) as usize),
        _ => return None,
    };
    if chars == 0 || chars > 32_768 {
        return None;
    }
    let raw = b.get(start..start + chars * 2)?;
    let wide: Vec<u16> = raw.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|&c| c != 0).collect();
    let path = String::from_utf16(&wide).ok().filter(|p| !p.is_empty())?;
    Some((size, deleted, path))
}

/// FILETIME (100 ns since 1601) → `YYYY-MM-DDTHH:MM:SSZ`.
pub fn filetime_utc(ft: u64) -> String {
    crate::utc((ft / 10_000_000).saturating_sub(11_644_473_600))
}

pub fn system_utc(t: SystemTime) -> String {
    crate::utc(t.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()))
}

/// A CIM date (`2026-11-28T16:49:10.0000000Z`, already UTC) cut to `YYYY-MM-DDTHH:MM:SSZ`.
pub fn cim_utc(s: &str) -> Option<String> {
    let s = s.get(..19)?;
    s.chars().enumerate().all(|(i, c)| if [4, 7].contains(&i) { c == '-' } else if i == 10 { c == 'T' } else if [13, 16].contains(&i) { c == ':' } else { c.is_ascii_digit() }).then(|| format!("{s}Z"))
}

/// A File History version: `Budget (2026_11_28 14_00_00 UTC).xlsx` → (`Budget.xlsx`, `2026-11-28T14:00:00Z`).
pub fn file_history_version(name: &str) -> Option<(String, String)> {
    let open = name.rfind(" (")?;
    let close = open + name[open..].find(" UTC)")?;
    let stamp = &name[open + 2..close];
    let b = stamp.as_bytes();
    let shape = stamp.len() == 19 && b.iter().enumerate().all(|(i, c)| match i {
        4 | 7 | 13 | 16 => *c == b'_',
        10 => *c == b' ',
        _ => c.is_ascii_digit(),
    });
    if !shape {
        return None;
    }
    let when = format!("{}-{}-{}T{}:{}:{}Z", &stamp[0..4], &stamp[5..7], &stamp[8..10], &stamp[11..13], &stamp[14..16], &stamp[17..19]);
    Some((format!("{}{}", &name[..open], &name[close + 5..]), when))
}

/// `name`, or `name (2).ext`, `name (3).ext`, … for the `n`th try (Explorer's style; 1 = the name itself).
pub fn numbered(name: &str, n: u32) -> String {
    if n <= 1 {
        return name.into();
    }
    let p = Path::new(name);
    let stem = p.file_stem().map_or(name.into(), |s| s.to_string_lossy().to_string());
    match p.extension() {
        Some(e) if !stem.is_empty() => format!("{stem} ({n}).{}", e.to_string_lossy()),
        _ => format!("{name} ({n})"),
    }
}

/// A date and time as written in a name or file: (year, month, day, hour, minute, second), zone as the writer had it.
pub type Stamp = [u32; 6];

/// `s` in the shape `pat` (`d` a digit, anything else itself, 14 digits) → its numbers, checked for range.
/// `dddd-dd-dd-dddddd` Time Machine, `dddd-dd-dd_dd-dd-dd` Timeshift, `dddd-dd-ddTdd:dd:dd` .trashinfo.
pub fn stamp(s: &str, pat: &str) -> Option<Stamp> {
    if s.len() != pat.len() || !s.bytes().zip(pat.bytes()).all(|(c, p)| if p == b'd' { c.is_ascii_digit() } else { c == p }) {
        return None;
    }
    let d: String = s.chars().filter(char::is_ascii_digit).collect();
    let n = |a: usize, b: usize| d.get(a..b)?.parse::<u32>().ok();
    let t = [n(0, 4)?, n(4, 6)?, n(6, 8)?, n(8, 10)?, n(10, 12)?, n(12, 14)?];
    ((1..=12).contains(&t[1]) && (1..=31).contains(&t[2]) && t[3] < 24 && t[4] < 60 && t[5] < 61).then_some(t)
}

/// A stamp already in UTC → `YYYY-MM-DDTHH:MM:SSZ`.
pub fn stamp_utc(t: Stamp) -> String {
    format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z", t[0], t[1], t[2], t[3], t[4], t[5])
}

pub const TM_STAMP: &str = "dddd-dd-dd-dddddd";
pub const TIMESHIFT_STAMP: &str = "dddd-dd-dd_dd-dd-dd";

/// URL %XX unescaping (a `.trashinfo` Path). None: a bad escape, or not UTF-8.
pub fn percent_decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let h = s.get(i + 1..i + 3).filter(|h| h.bytes().all(|c| c.is_ascii_hexdigit()))?;
            out.push(u8::from_str_radix(h, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// A freedesktop `.trashinfo` (Trash spec 1.0): the original path (absolute, or relative to the top directory of a
/// per-mount trash; percent-encoded) and the deletion time (local time, `YYYY-MM-DDThh:mm:ss`, None when missing).
pub fn parse_trashinfo(text: &str) -> Option<(String, Option<Stamp>)> {
    let (mut group, mut path, mut date) = (false, None, None);
    for l in text.lines().map(str::trim) {
        if l.starts_with('[') {
            group = l == "[Trash Info]";
        } else if !group {
        } else if let Some(v) = l.strip_prefix("Path=") {
            path = percent_decode(v.trim());
        } else if let Some(v) = l.strip_prefix("DeletionDate=") {
            date = v.trim().get(..19).and_then(|v| stamp(v, "dddd-dd-ddTdd:dd:dd"));
        }
    }
    Some((path.filter(|p| !p.is_empty())?, date))
}

/// `tmutil listlocalsnapshots <volume>`: the Time Machine snapshots (`com.apple.TimeMachine.2026-11-28-140000.local`)
/// and their local times; other lines (the "Snapshots for disk" heading, other apps' snapshots) are skipped.
pub fn tm_local_snapshots(out: &str) -> Vec<(String, Stamp)> {
    out.lines().map(str::trim).filter_map(|l| Some((l.to_string(), stamp(l.strip_prefix("com.apple.TimeMachine.")?.strip_suffix(".local")?, TM_STAMP)?))).collect()
}

/// `tmutil listbackups -m`: each backup's (mounted) path and its local time, from the path's last stamped part
/// (`…/2026-11-28-140000.backup/2026-11-28-140000.backup` on APFS, `…/Backups.backupdb/Mac/2026-11-28-140000` on HFS+).
pub fn tm_backups(out: &str) -> Vec<(PathBuf, Stamp)> {
    out.lines()
        .map(str::trim)
        .filter(|l| l.starts_with('/'))
        .filter_map(|l| {
            let p = PathBuf::from(l);
            let t = p.components().rev().find_map(|c| stamp(c.as_os_str().to_str()?.trim_end_matches(".backup"), TM_STAMP))?;
            Some((p, t))
        })
        .collect()
}

/// A Snapper snapshot's `info.xml`: its `<date>` (UTC, `YYYY-MM-DD hh:mm:ss`).
pub fn snapper_date(xml: &str) -> Option<String> {
    let i = xml.find("<date>")? + 6;
    let d = xml[i..].get(..19)?;
    stamp(d, "dddd-dd-dd dd:dd:dd").map(stamp_utc)
}

/// Finder's "Put Back" records in a Trash's `.DS_Store`, per name in the Trash: the folder it was in (`ptbL`, relative
/// to its volume's root: `System/Volumes/Data/Users/anna/Documents/`) and its name there (`ptbN`, when the Trash had to
/// rename it). Records are `[u32 name length][name, UTF-16BE][4-byte code][4-byte type][value]`, big-endian; each
/// `ptbLustr` / `ptbNustr` record is found without walking the file's B-tree (no name holds a NUL, so the name's length
/// field is the only one that fits).
pub fn put_back(b: &[u8]) -> HashMap<String, (Option<String>, Option<String>)> {
    let utf16 = |x: &[u8]| {
        let w: Vec<u16> = x.chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect();
        String::from_utf16(&w).ok().filter(|s| !s.is_empty() && !s.contains('\0'))
    };
    let be32 = |at: usize| Some(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?) as usize);
    let mut out: HashMap<String, (Option<String>, Option<String>)> = HashMap::new();
    for (i, w) in b.windows(8).enumerate() {
        let loc = match w {
            b"ptbLustr" => true,
            b"ptbNustr" => false,
            _ => continue,
        };
        let Some(value) = be32(i + 8).filter(|n| *n <= 4096).and_then(|n| b.get(i + 12..i + 12 + 2 * n)).and_then(utf16) else { continue };
        let Some(name) = (1..=1024).find_map(|n| {
            let start = i.checked_sub(2 * n + 4)?;
            (be32(start)? == n).then(|| utf16(&b[start + 4..i])).flatten()
        }) else {
            continue;
        };
        let e = out.entry(name).or_default();
        if loc { e.0 = Some(value) } else { e.1 = Some(value) }
    }
    out
}

/// `~/.config/user-dirs.dirs` (xdg-user-dirs): `XDG_DESKTOP_DIR="$HOME/Desktop"` → the folder for `key` (`DESKTOP`).
pub fn user_dir(text: &str, key: &str, home: &Path) -> Option<PathBuf> {
    let prefix = format!("XDG_{key}_DIR=");
    text.lines().find_map(|l| {
        let v = l.trim().strip_prefix(&prefix)?.trim().trim_matches('"');
        match v.strip_prefix("$HOME") {
            Some(rest) => Some(home.join(rest.trim_start_matches('/'))),
            None => v.starts_with('/').then(|| PathBuf::from(v)),
        }
    })
}

/// How much one search may do: a deadline, and caps on entries looked at and results kept.
pub struct Budget<'a> {
    pub until: Instant,
    pub entries: usize,
    pub cancel: &'a AtomicBool,
    /// Set when a cap or the deadline cut something short.
    pub cut: bool,
}

impl<'a> Budget<'a> {
    pub fn new(limit: Duration, entries: usize, cancel: &'a AtomicBool) -> Self {
        Budget { until: Instant::now() + limit, entries, cancel, cut: false }
    }

    /// False once out of time, entries or cancelled.
    pub fn go(&mut self) -> bool {
        if self.cancel.load(Ordering::SeqCst) {
            return false;
        }
        if self.entries == 0 || Instant::now() >= self.until {
            self.cut = true;
            return false;
        }
        self.entries -= 1;
        true
    }
}

/// Folder names never walked when searching a whole profile: programs' own data, huge and never where a user's
/// document was. shortcut: a fixed list; a file deleted from inside AppData is found only when that folder is given.
#[cfg(windows)]
pub const SKIP_IN_PROFILE: &[&str] = &["appdata", "$recycle.bin", "node_modules", ".git"];
#[cfg(target_os = "macos")]
pub const SKIP_IN_PROFILE: &[&str] = &["library", ".trash", "node_modules", ".git"];
#[cfg(not(any(windows, target_os = "macos")))]
pub const SKIP_IN_PROFILE: &[&str] = &[".local", ".cache", "node_modules", ".git"];

/// Walks `root` (never following links or junctions: `is_link`), calling `hit` for every file and folder whose name
/// matches `query`; for a folder, `hit` answers whether to go on inside it (a matched deleted folder is one result,
/// not one per file). `profile_root`: skip `SKIP_IN_PROFILE` folders at any depth.
pub fn walk(root: &Path, query: &str, profile_root: bool, b: &mut Budget, hit: &mut dyn FnMut(&Path, &std::fs::Metadata) -> bool) {
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            if !b.go() {
                return;
            }
            let Ok(m) = e.metadata() else { continue }; // not following links (DirEntry metadata)
            if is_link(&m) {
                continue;
            }
            let name = e.file_name().to_string_lossy().to_string();
            let found = matches(&name, query);
            if m.is_dir() {
                if !(profile_root && SKIP_IN_PROFILE.contains(&name.to_lowercase().as_str())) && (!found || hit(&e.path(), &m)) {
                    stack.push(e.path());
                }
            } else if found {
                hit(&e.path(), &m);
            }
        }
    }
}

/// A symbolic link, junction or other reparse point: never walked (it can lead outside what may be searched).
pub fn is_link(m: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        m.file_attributes() & 0x400 != 0 // FILE_ATTRIBUTE_REPARSE_POINT
    }
    #[cfg(not(windows))]
    m.file_type().is_symlink()
}

/// Newest first; copies of the same file (same original folder, name, size and change time) in several restore
/// points (snapshots, backups) are shown once, from the newest.
pub fn tidy(mut hits: Vec<Hit>, max: usize) -> (Vec<Hit>, bool) {
    hits.sort_by(|a, b| b.when.cmp(&a.when).then_with(|| a.name.cmp(&b.name)));
    let mut seen = std::collections::HashSet::new();
    hits.retain(|h| !h.source.earlier_copy() || seen.insert((h.from.to_lowercase(), h.name.to_lowercase(), h.size, h.modified.clone())));
    let cut = hits.len() > max;
    hits.truncate(max);
    (hits, cut)
}

/// `path` lies inside `root` (both already absolute and resolved; compared case-insensitively, as Windows does).
pub fn inside(path: &Path, root: &Path) -> bool {
    let norm = |p: &Path| p.to_string_lossy().to_lowercase().replace('/', "\\").trim_end_matches('\\').to_string();
    let (p, r) = (norm(path), norm(root));
    !r.is_empty() && (p == r || p.starts_with(&format!("{r}\\")))
}

/// What copying a folder means: its subfolders (parents first) and files, relative to it. In File History (`fh`)
/// every file is kept as stamped versions (`Budget (2026_11_28 14_00_00 UTC).xlsx`): only the newest of each is
/// taken, under its own name. Names that differ only in case are taken once (Windows can't hold both).
#[derive(Default, Debug, Clone, PartialEq)]
pub struct Plan {
    pub dirs: Vec<(PathBuf, Option<SystemTime>)>,
    /// (relative path, source file, size, last change)
    pub files: Vec<(PathBuf, PathBuf, u64, Option<SystemTime>)>,
    pub bytes: u64,
    /// UTC: the newest File History stamp (`fh`) or file change inside.
    pub newest: Option<String>,
}

pub fn plan(root: &Path, fh: bool, b: &mut Budget) -> Plan {
    let mut out = Plan::default();
    // Per (folder, name in lower case): (index in out.files, its stamp); a newer version replaces an older one.
    let mut seen: HashMap<(PathBuf, String), (usize, String)> = HashMap::new();
    let mut seen_dirs = std::collections::HashSet::new();
    let mut stack = vec![PathBuf::new()];
    while let Some(rel) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(root.join(&rel)) else { continue };
        for e in rd.flatten() {
            if !b.go() {
                out.bytes = out.files.iter().map(|f| f.2).sum();
                return out;
            }
            let Ok(m) = e.metadata() else { continue };
            if is_link(&m) {
                continue;
            }
            let raw = e.file_name().to_string_lossy().to_string();
            if m.is_dir() {
                let r = rel.join(&raw);
                if seen_dirs.insert(r.to_string_lossy().to_lowercase()) {
                    out.dirs.push((r.clone(), m.modified().ok()));
                    stack.push(r);
                }
                continue;
            }
            let (name, stamp) = match fh.then(|| file_history_version(&raw)).flatten() {
                Some((n, w)) => (n, w),
                None => (raw, m.modified().ok().map(system_utc).unwrap_or_default()),
            };
            let file = (rel.join(&name), e.path(), m.len(), m.modified().ok());
            match seen.get_mut(&(rel.clone(), name.to_lowercase())) {
                Some((i, w)) if stamp > *w => {
                    out.files[*i] = file;
                    *w = stamp.clone();
                }
                Some(_) => {}
                None => {
                    seen.insert((rel.clone(), name.to_lowercase()), (out.files.len(), stamp.clone()));
                    out.files.push(file);
                }
            }
            if out.newest.as_ref().is_none_or(|n| stamp > *n) {
                out.newest = Some(stamp);
            }
        }
    }
    out.bytes = out.files.iter().map(|f| f.2).sum();
    out
}

/// "What's missing here": the top-level items of a snapshot of a folder (`snap`: name as stored, is a folder) that
/// the folder no longer has (`live`: its names now, any case). In File History (`fh`) a file's versions are one item
/// under its own name (the newest version). Returns (index into `snap`, name), each name once.
pub fn missing(snap: &[(String, bool)], fh: bool, live: &[String]) -> Vec<(usize, String)> {
    let live: std::collections::HashSet<String> = live.iter().map(|n| n.to_lowercase()).collect();
    let mut out: Vec<(usize, String)> = vec![];
    let mut at: HashMap<String, (usize, String)> = HashMap::new(); // name → (place in out, stamp)
    for (i, (raw, dir)) in snap.iter().enumerate() {
        let (name, stamp) = match (fh && !dir).then(|| file_history_version(raw)).flatten() {
            Some((n, w)) => (n, w),
            None => (raw.clone(), String::new()),
        };
        let key = name.to_lowercase();
        if live.contains(&key) {
            continue;
        }
        match at.get_mut(&key) {
            Some((k, w)) if stamp > *w => {
                out[*k].0 = i;
                *w = stamp;
            }
            Some(_) => {}
            None => {
                at.insert(key, (out.len(), stamp));
                out.push((i, name));
            }
        }
    }
    out
}

/// Runs file operations as the user the copy is for (Windows: impersonating their session token). The source is
/// read by the caller as itself; everything made at the destination is made inside `run`.
pub trait AsUser {
    fn run<T>(&self, f: impl FnOnce() -> T) -> std::io::Result<T>;
}

/// Creates `parent/name`, or `name (2)`, `name (3)`, … when that exists (never into an existing folder), as the user;
/// `parent` too when missing.
pub fn new_dir<U: AsUser>(user: &U, parent: &Path, name: &str) -> std::io::Result<PathBuf> {
    user.run(|| {
        match std::fs::create_dir(parent) {
            Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => return Err(e),
            _ => {}
        }
        for n in 1..1000 {
            let p = parent.join(if n == 1 { name.to_string() } else { format!("{name} ({n})") });
            match std::fs::create_dir(&p) {
                Ok(()) => return Ok(p),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
        Err(std::io::ErrorKind::AlreadyExists.into())
    })?
}

/// Why a folder copy ended early.
#[derive(Debug, PartialEq)]
pub enum CopyErr {
    Stopped,
    Failed(String),
}

/// Copies `plan` into `dest` (a folder just made by `new_dir`, so empty), creating every folder and file as the user
/// (never over anything: a name already there is an error), keeping file and folder change times; `progress(done,
/// total)` after each file. On a stop or an error everything made so far is removed again (`remove_tree`): the
/// source is untouched, so a new try loses nothing, while a half copy would look like the whole folder.
pub fn copy_tree<U: AsUser>(user: &U, plan: &Plan, dest: &Path, cancel: &AtomicBool, progress: &mut dyn FnMut(usize, usize)) -> Result<(), CopyErr> {
    // Only what this copy made is removed on the way out, never a file that was there first.
    let mut made = Plan::default();
    let r = copy_all(user, plan, dest, cancel, progress, &mut made);
    if r.is_err() {
        let _ = remove_tree(user, dest, &made);
    }
    r
}

fn copy_all<U: AsUser>(user: &U, plan: &Plan, dest: &Path, cancel: &AtomicBool, progress: &mut dyn FnMut(usize, usize), made: &mut Plan) -> Result<(), CopyErr> {
    use std::io::Write;
    let fail = |e: std::io::Error| CopyErr::Failed(e.to_string());
    for d in &plan.dirs {
        user.run(|| std::fs::create_dir(dest.join(&d.0))).and_then(|r| r).map_err(fail)?;
        made.dirs.push(d.clone());
    }
    let total = plan.files.len();
    for (i, f) in plan.files.iter().enumerate() {
        let (rel, src, _, modified) = f;
        if cancel.load(Ordering::SeqCst) {
            return Err(CopyErr::Stopped);
        }
        let mut from = std::fs::File::open(src).map_err(fail)?;
        let mut to = user.run(|| std::fs::OpenOptions::new().write(true).create_new(true).open(dest.join(rel))).and_then(|r| r).map_err(fail)?;
        made.files.push(f.clone());
        std::io::copy(&mut from, &mut to).and_then(|_| to.flush()).map_err(fail)?;
        if let Some(t) = modified {
            let _ = to.set_modified(*t);
        }
        progress(i + 1, total);
    }
    // Deepest first, after the files: adding a file changes its folder's time.
    for (rel, t) in plan.dirs.iter().rev() {
        if let Some(t) = t {
            let _ = user.run(|| set_dir_modified(&dest.join(rel), *t));
        }
    }
    Ok(())
}

/// A folder's last change time (Windows: opening a folder needs FILE_FLAG_BACKUP_SEMANTICS, SetFileTime needs
/// FILE_WRITE_ATTRIBUTES).
fn set_dir_modified(p: &Path, t: SystemTime) -> std::io::Result<()> {
    let mut o = std::fs::OpenOptions::new();
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        o.access_mode(0x100).custom_flags(0x0200_0000); // FILE_WRITE_ATTRIBUTES, FILE_FLAG_BACKUP_SEMANTICS
    }
    #[cfg(not(windows))]
    o.read(true);
    o.open(p)?.set_modified(t)
}

/// Undo of a folder copy, as the user: deletes exactly the files and folders the copy made (`plan`, relative to
/// `dest`, and `dest`); anything the user put there since stays, and so do the folders holding it. Gone: fine.
pub fn remove_tree<U: AsUser>(user: &U, dest: &Path, plan: &Plan) -> Result<(), String> {
    user.run(|| {
        for (rel, ..) in &plan.files {
            match std::fs::remove_file(dest.join(rel)) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.to_string()),
                _ => {}
            }
        }
        for (rel, _) in plan.dirs.iter().rev() {
            let _ = std::fs::remove_dir(dest.join(rel)); // only succeeds when empty
        }
        let _ = std::fs::remove_dir(dest);
        Ok(())
    })
    .map_err(|e| e.to_string())?
}

/// How long a caller's results stay restorable.
pub const KEEP: Duration = Duration::from_secs(10 * 60);

/// Each caller's last search and last "what's missing" list, by their SID: ids are only good for that caller, and
/// only for `KEEP`.
#[derive(Default)]
pub struct Store {
    by_user: HashMap<(String, &'static str), (Instant, Vec<Hit>)>,
    next: u64,
}

impl Store {
    /// Gives every hit a fresh id and keeps them for `owner` as `list` ("search" or "missing"), replacing that list.
    pub fn put(&mut self, owner: &str, list: &'static str, mut hits: Vec<Hit>, now: Instant) -> Vec<Hit> {
        self.by_user.retain(|_, (t, _)| now.duration_since(*t) < KEEP);
        let salt = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.subsec_nanos() as u64) ^ u64::from(std::process::id()) << 32;
        for h in &mut hits {
            self.next += 1;
            h.id = format!("{:016x}", (self.next.wrapping_mul(0x9E37_79B9_7F4A_7C15)) ^ salt);
        }
        self.by_user.insert((owner.into(), list), (now, hits.clone()));
        hits
    }

    pub fn get(&self, owner: &str, id: &str, now: Instant) -> Option<Hit> {
        self.by_user.iter().filter(|((o, _), (t, _))| o == owner && now.duration_since(*t) < KEEP).find_map(|(_, (_, hits))| hits.iter().find(|h| h.id == id).cloned())
    }
}

/// Every caller's results, shared by the recovery screen (the service's `recover_*`) and Ask Autoheal (the agent's
/// `find_deleted` / `restore_deleted`): an id from either restores and previews through both.
static FOUND: LazyLock<Mutex<Store>> = LazyLock::new(Default::default);

pub fn found() -> MutexGuard<'static, Store> {
    FOUND.lock().unwrap_or_else(|e| e.into_inner())
}

/// A preview reads at most this much of an image or a PDF (shown whole by the app's web view).
pub const PREVIEW_MAX: u64 = 8 << 20;
/// A folder's preview names this many of its items.
const ITEMS: usize = 6;

fn ext(name: &str) -> String {
    Path::new(name).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

/// Images the app's web view shows itself on every OS (WebView2, WKWebView, WebKitGTK).
pub fn image_mime(name: &str) -> Option<&'static str> {
    Some(match ext(name).as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        _ => return None,
    })
}

/// Plain text by its extension: its first lines are the preview.
pub fn is_text(name: &str) -> bool {
    const TEXT: &[&str] = &["txt", "md", "csv", "tsv", "log", "json", "xml", "ini", "cfg", "conf", "yaml", "yml", "toml", "srt", "html", "htm", "css", "js", "ts", "py", "rs", "c", "h", "cpp", "java", "sh", "bat", "ps1", "sql", "tex"];
    TEXT.contains(&ext(name).as_str())
}

pub fn is_pdf(name: &str) -> bool {
    ext(name) == "pdf"
}

/// The first lines of a text (UTF-8, or UTF-16 with its byte order mark), at most 12 lines and 1200 characters.
/// None: not text (a NUL in UTF-8).
pub fn text_head(b: &[u8]) -> Option<String> {
    let wide = |r: &[u8], be: bool| String::from_utf16_lossy(&r.chunks_exact(2).map(|c| if be { u16::from_be_bytes([c[0], c[1]]) } else { u16::from_le_bytes([c[0], c[1]]) }).collect::<Vec<_>>());
    let s = if let Some(r) = b.strip_prefix(&[0xFF, 0xFE]) {
        wide(r, false)
    } else if let Some(r) = b.strip_prefix(&[0xFE, 0xFF]) {
        wide(r, true)
    } else {
        let r = b.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(b);
        if r.contains(&0) {
            return None;
        }
        String::from_utf8_lossy(r).into_owned()
    };
    let head: String = s.lines().take(12).collect::<Vec<_>>().join("\n").chars().take(1200).collect();
    Some(head.trim_end().to_string())
}

/// A folder's first items (folders first, then by name; File History versions of a file as one) and how many more.
pub fn folder_items(dir: &Path, fh: bool) -> Value {
    let mut items: Vec<(bool, String)> = vec![];
    let mut seen = std::collections::HashSet::new();
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten().take(5000) {
        let Ok(m) = e.metadata() else { continue };
        if is_link(&m) {
            continue;
        }
        let raw = e.file_name().to_string_lossy().to_string();
        let name = match (fh && !m.is_dir()).then(|| file_history_version(&raw)).flatten() {
            Some((n, _)) => n,
            None => raw,
        };
        if seen.insert(name.to_lowercase()) {
            items.push((m.is_dir(), name));
        }
    }
    items.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.to_lowercase().cmp(&b.1.to_lowercase())));
    let more = items.len().saturating_sub(ITEMS);
    json!({"kind": "folder", "items": items.iter().take(ITEMS).map(|(d, n)| json!({"name": n, "folder": d})).collect::<Vec<_>>(), "more": more})
}

/// At most `max` bytes of a file, opened only for reading. None: not a file, or unreadable.
fn head(p: &Path, max: u64) -> Option<Vec<u8>> {
    let f = std::fs::File::open(p).ok()?;
    if !f.metadata().ok()?.is_file() {
        return None;
    }
    let mut b = vec![];
    f.take(max).read_to_end(&mut b).ok()?;
    Some(b)
}

/// What the app shows of a find before it is restored, read-only (the copy is only opened for reading): a folder's
/// items, an image, a text's first lines, and with `pdf` a PDF whole for a web view that shows PDFs (WebView2).
/// `{"kind": "none"}`: the app shows the name, size, date and place only. `fh`: a File History folder.
pub fn preview_basic(hit: &Hit, fh: bool, pdf: bool) -> Value {
    if hit.kind == Kind::Folder {
        return folder_items(&hit.path, fh);
    }
    let small = std::fs::metadata(&hit.path).is_ok_and(|m| m.len() <= PREVIEW_MAX);
    if let Some(mime) = image_mime(&hit.name).filter(|_| small)
        && let Some(b) = head(&hit.path, PREVIEW_MAX)
    {
        return json!({"kind": "image", "mime": mime, "data": base64(&b)});
    }
    if is_text(&hit.name)
        && let Some(t) = head(&hit.path, 16 << 10).and_then(|b| text_head(&b))
    {
        return json!({"kind": "text", "text": t});
    }
    if pdf && small && is_pdf(&hit.name)
        && let Some(b) = head(&hit.path, PREVIEW_MAX)
    {
        return json!({"kind": "pdf", "data": base64(&b)});
    }
    json!({"kind": "none"})
}

/// Standard base64 (RFC 4648, padded): a preview's bytes in JSON.
pub fn base64(b: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::with_capacity(b.len().div_ceil(3) * 4);
    for c in b.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            s.push(if i <= c.len() { A[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn previews_read_only_what_they_show() {
        assert_eq!((base64(b"Man"), base64(b"Ma"), base64(b"M"), base64(b"")), ("TWFu".into(), "TWE=".into(), "TQ==".into(), String::new()));
        assert_eq!(text_head(b"\xEF\xBB\xBFone\ntwo\r\n").as_deref(), Some("one\ntwo"));
        assert_eq!(text_head(&[0xFF, 0xFE, b'h', 0, b'i', 0]).as_deref(), Some("hi"));
        assert_eq!(text_head(b"PK\x03\x04\0\0"), None, "binary");
        assert_eq!(text_head(&"x\n".repeat(40).into_bytes()).unwrap().lines().count(), 12);
        assert!(image_mime("Photo.JPG") == Some("image/jpeg") && image_mime("a.heic").is_none() && is_text("notes.TXT") && !is_text("a.docx") && is_pdf("x.PDF"));

        let root = std::env::temp_dir().join(format!("autoheal-preview-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("Taxes/2025")).unwrap();
        for (f, b) in [("Taxes/b.txt", "first\nsecond"), ("Taxes/A.pdf", "%PDF"), ("Taxes/c (2026_11_01 10_00_00 UTC).txt", "1"), ("Taxes/c (2026_11_20 10_00_00 UTC).txt", "2"), ("Taxes/x.png", "PNG")] {
            std::fs::write(root.join(f), b).unwrap();
        }
        let modified = std::fs::metadata(root.join("Taxes/b.txt")).unwrap().modified().unwrap();
        let hit = |name: &str, kind| Hit { name: name.into(), kind, path: root.join("Taxes").join(name), ..Default::default() };
        let v = preview_basic(&Hit { path: root.join("Taxes"), ..hit("Taxes", Kind::Folder) }, true, false);
        let names: Vec<_> = v["items"].as_array().unwrap().iter().map(|i| (i["name"].as_str().unwrap().to_string(), i["folder"] == true)).collect();
        assert_eq!(names, [("2025".into(), true), ("A.pdf".into(), false), ("b.txt".into(), false), ("c.txt".into(), false), ("x.png".into(), false)]);
        assert_eq!(v["more"], 0);
        assert_eq!(preview_basic(&hit("b.txt", Kind::File), false, false), json!({"kind": "text", "text": "first\nsecond"}));
        assert_eq!(preview_basic(&hit("x.png", Kind::File), false, false), json!({"kind": "image", "mime": "image/png", "data": "UE5H"}));
        assert_eq!(preview_basic(&hit("A.pdf", Kind::File), false, false)["kind"], "none");
        assert_eq!(preview_basic(&hit("A.pdf", Kind::File), false, true), json!({"kind": "pdf", "data": "JVBERg=="}));
        assert_eq!(preview_basic(&hit("gone.txt", Kind::File), false, false)["kind"], "none");
        assert_eq!(std::fs::metadata(root.join("Taxes/b.txt")).unwrap().modified().unwrap(), modified, "only read");
        std::fs::remove_dir_all(&root).unwrap();
    }

    fn i2(path: &str, size: u64, ft: u64) -> Vec<u8> {
        let w: Vec<u16> = path.encode_utf16().chain(Some(0)).collect();
        let mut b = Vec::new();
        b.extend(2u64.to_le_bytes());
        b.extend(size.to_le_bytes());
        b.extend(ft.to_le_bytes());
        b.extend((w.len() as u32).to_le_bytes());
        b.extend(w.iter().flat_map(|c| c.to_le_bytes()));
        b
    }

    #[test]
    fn recycle_bin_info_files() {
        // 2026-11-28T14:00:00Z = 1795874400 s since 1970.
        let ft = (1_795_874_400 +11_644_473_600) * 10_000_000;
        let (size, del, path) = parse_i(&i2(r"C:\Users\alice\Documents\Budget 2026.xlsx", 12345, ft)).unwrap();
        assert_eq!((size, path.as_str()), (12345, r"C:\Users\alice\Documents\Budget 2026.xlsx"));
        assert_eq!(filetime_utc(del), "2026-11-28T14:00:00Z");
        let mut v1 = vec![0u8; 24 + 520];
        v1[0] = 1;
        v1[8] = 7;
        for (i, c) in r"D:\a.txt".encode_utf16().enumerate() {
            v1[24 + i * 2..26 + i * 2].copy_from_slice(&c.to_le_bytes());
        }
        assert_eq!(parse_i(&v1).map(|x| x.2), Some(r"D:\a.txt".into()));
        assert_eq!(parse_i(&[0; 10]), None, "too short");
        assert_eq!(parse_i(&i2("", 1, 1)), None, "no path");
        let mut bad = i2("x", 1, 1);
        bad[24] = 200; // length past the end
        assert_eq!(parse_i(&bad), None);
    }

    #[test]
    fn trashinfo_files() {
        let t = "[Trash Info]\nPath=/home/anna/Documents/Taxes%202025\nDeletionDate=2026-11-28T14:05:09\n";
        assert_eq!(parse_trashinfo(t), Some(("/home/anna/Documents/Taxes 2025".into(), Some([2026, 11, 28, 14, 5, 9]))));
        // Per-mount trash: relative to the mount; a date with a zone or fraction keeps its first 19 characters.
        let t = "[Trash Info]\r\nPath=Fotos/%C3%A9t%C3%A9.jpg\r\nDeletionDate=2026-01-02T03:04:05.123+01:00\r\n";
        assert_eq!(parse_trashinfo(t), Some(("Fotos/été.jpg".into(), Some([2026, 1, 2, 3, 4, 5]))));
        assert_eq!(parse_trashinfo("[Trash Info]\nPath=/a\n").map(|x| x.1), Some(None), "no date");
        assert_eq!(parse_trashinfo("[Other]\nPath=/a\n"), None, "keys outside the group");
        assert_eq!(parse_trashinfo("[Trash Info]\nPath=/a%zz\n"), None, "bad escape");
        assert_eq!(parse_trashinfo("[Trash Info]\nDeletionDate=2026-01-02T03:04:05\n"), None, "no path");
        assert_eq!(percent_decode("a%2Fb%25"), Some("a/b%".into()));
        assert_eq!(percent_decode("a%+1"), None);
    }

    #[test]
    fn time_machine_listings() {
        let out = "Snapshots for disk /System/Volumes/Data:\ncom.apple.TimeMachine.2026-11-28-140000.local\ncom.apple.os.update-ABC\ncom.apple.TimeMachine.2026-11-27-090512.local\n";
        let s = tm_local_snapshots(out);
        assert_eq!(s, [("com.apple.TimeMachine.2026-11-28-140000.local".to_string(), [2026, 11, 28, 14, 0, 0]), ("com.apple.TimeMachine.2026-11-27-090512.local".to_string(), [2026, 11, 27, 9, 5, 12])]);
        assert!(tm_local_snapshots("Snapshots for disk /:\n").is_empty());
        let out = "/Volumes/.timemachine/0A1B2C3D-1234-5678-9012-345678901234/2026-11-28-140000.backup/2026-11-28-140000.backup\n\
                   /Volumes/Backup/Backups.backupdb/Anna’s Mac/2026-11-20-101010\nsomething else\n";
        let b = tm_backups(out);
        assert_eq!(b.len(), 2);
        assert_eq!(b[0].1, [2026, 11, 28, 14, 0, 0]);
        assert_eq!(b[1], (PathBuf::from("/Volumes/Backup/Backups.backupdb/Anna’s Mac/2026-11-20-101010"), [2026, 11, 20, 10, 10, 10]));
        assert_eq!(stamp("2026-13-01-000000", TM_STAMP), None, "month 13");
        assert_eq!(stamp("2026-11-28_14-00-01", TIMESHIFT_STAMP), Some([2026, 11, 28, 14, 0, 1]));
        assert_eq!(stamp_utc([2026, 1, 2, 3, 4, 5]), "2026-01-02T03:04:05Z");
    }

    #[test]
    fn snapper_info() {
        let x = "<?xml version=\"1.0\"?>\n<snapshot>\n  <type>single</type>\n  <num>42</num>\n  <date>2026-11-28 13:00:01</date>\n</snapshot>\n";
        assert_eq!(snapper_date(x).as_deref(), Some("2026-11-28T13:00:01Z"));
        assert_eq!(snapper_date("<snapshot/>"), None);
    }

    /// Finder's `.DS_Store` records as it writes them in the Trash (seen on macOS 26.7): name, code, `ustr`, value.
    fn ds_record(name: &str, code: &[u8; 4], value: &str) -> Vec<u8> {
        let w = |s: &str| {
            let u: Vec<u16> = s.encode_utf16().collect();
            let mut b = (u.len() as u32).to_be_bytes().to_vec();
            b.extend(u.iter().flat_map(|c| c.to_be_bytes()));
            b
        };
        [w(name), code.to_vec(), b"ustr".to_vec(), w(value)].concat()
    }

    #[test]
    fn finder_put_back_records() {
        let mut b = vec![0u8, 0, 0, 1, 0x42, 0x75, 0x64, 0x31]; // header-ish bytes before the first record
        b.extend(ds_record("Taxes 2", b"ptbL", "System/Volumes/Data/Users/anna/Documents/"));
        b.extend(ds_record("Taxes 2", b"ptbN", "Taxes"));
        b.extend(ds_record("a.txt", b"ptbL", "Projects/"));
        b.extend(ds_record("a.txt", b"Iloc", "ignored"));
        let m = put_back(&b);
        assert_eq!(m.get("Taxes 2"), Some(&(Some("System/Volumes/Data/Users/anna/Documents/".into()), Some("Taxes".into()))));
        assert_eq!(m.get("a.txt"), Some(&(Some("Projects/".into()), None)));
        assert_eq!(m.len(), 2);
        assert!(put_back(b"ptbLustr\0\0\0\x05ab").is_empty(), "cut short");
    }

    #[test]
    fn xdg_user_dirs() {
        let t = "# comment\nXDG_DESKTOP_DIR=\"$HOME/Scrivania\"\nXDG_DOWNLOAD_DIR=\"/data/dl\"\nXDG_MUSIC_DIR=\"music\"\n";
        let h = Path::new("/home/anna");
        assert_eq!(user_dir(t, "DESKTOP", h), Some(PathBuf::from("/home/anna/Scrivania")));
        assert_eq!(user_dir(t, "DOWNLOAD", h), Some(PathBuf::from("/data/dl")));
        assert_eq!(user_dir(t, "MUSIC", h), None, "relative: not valid");
        assert_eq!(user_dir(t, "PICTURES", h), None);
    }

    #[test]
    fn queries_and_names() {
        assert_eq!(query("  budget* ").unwrap(), "budget");
        for bad in ["", "   ", "a/b", r"..\x", "a:b", "x?", &"a".repeat(101), "a\u{0}b"] {
            assert!(query(bad).is_err(), "{bad:?}");
        }
        assert!(matches("Budget 2026.XLSX", "budget 2026") && !matches("notes.txt", "budget"));
        assert!(matches("ÉTÉ.docx", "été"));
        assert_eq!(numbered("a.txt", 1), "a.txt");
        assert_eq!(numbered("a.txt", 2), "a (2).txt");
        assert_eq!(numbered("archive.tar.gz", 3), "archive.tar (3).gz");
        assert_eq!(numbered("README", 2), "README (2)");
        assert_eq!(numbered(".profile", 2), ".profile (2)");
    }

    #[test]
    fn restore_summary_is_translated_and_keeps_the_folder_name() {
        let en = "Copied Budget 2026.xlsx to the folder Recovered by Autoheal on your Desktop.";
        assert_eq!(crate::i18n::tr(en, crate::i18n::locale("it-IT")), "Ho copiato Budget 2026.xlsx nella cartella Recovered by Autoheal sul Desktop.");
        assert_eq!(crate::i18n::tr("Copied 12 of 340 files", crate::i18n::locale("de-DE")), "12 von 340 Dateien kopiert");
    }

    #[test]
    fn dates() {
        assert_eq!(cim_utc("2026-11-28T16:49:10.0000000Z").as_deref(), Some("2026-11-28T16:49:10Z"));
        assert_eq!(cim_utc("garbage"), None);
        assert_eq!(file_history_version("Budget (2026_11_28 14_00_00 UTC).xlsx"), Some(("Budget.xlsx".into(), "2026-11-28T14:00:00Z".into())));
        assert_eq!(file_history_version("Notes (1) (2026_01_02 03_04_05 UTC)"), Some(("Notes (1)".into(), "2026-01-02T03:04:05Z".into())));
        assert_eq!(file_history_version("Budget (2).xlsx"), None);
    }

    #[test]
    fn inside_profile() {
        let p = Path::new(r"C:\Users\alice");
        assert!(inside(Path::new(r"c:\users\ALICE\Documents"), p) && inside(p, p));
        assert!(!inside(Path::new(r"C:\Users\alice2\Documents"), p), "a sibling with the same prefix");
        assert!(!inside(Path::new(r"C:\Users"), p));
    }

    #[test]
    fn tidy_dedupes_restore_points_newest_first() {
        let h = |src, when: &str, size| Hit { id: String::new(), name: "a.txt".into(), from: r"C:\U\Docs".into(), source: src, when: when.into(), modified: Some("m".into()), size, ..Default::default() };
        let (v, cut) = tidy(vec![h(Source::RestorePoint, "2026-11-01T00:00:00Z", 5), h(Source::RestorePoint, "2026-11-20T00:00:00Z", 5), h(Source::RecycleBin, "2026-11-28T00:00:00Z", 5), h(Source::RestorePoint, "2026-11-10T00:00:00Z", 6)], 10);
        let got: Vec<_> = v.iter().map(|h| (h.source, h.when.as_str())).collect();
        assert_eq!(got, [(Source::RecycleBin, "2026-11-28T00:00:00Z"), (Source::RestorePoint, "2026-11-20T00:00:00Z"), (Source::RestorePoint, "2026-11-10T00:00:00Z")]);
        assert!(!cut);
        assert!(tidy(vec![h(Source::RecycleBin, "1", 1), h(Source::RecycleBin, "2", 1)], 1).1);
    }

    #[test]
    fn store_is_per_caller_and_expires() {
        let mut s = Store::default();
        let now = Instant::now();
        let hit = Hit { id: String::new(), name: "a".into(), from: String::new(), source: Source::RecycleBin, when: String::new(), modified: None, size: 1, path: PathBuf::from("x"), ..Default::default() };
        let put = s.put("S-1-5-21-a", "search", vec![hit.clone(), hit.clone()], now);
        assert_ne!(put[0].id, put[1].id);
        let other = s.put("S-1-5-21-a", "missing", vec![hit], now);
        assert!(s.get("S-1-5-21-a", &put[0].id, now).is_some() && s.get("S-1-5-21-a", &other[0].id, now).is_some(), "a missing list keeps the search");
        let again = s.put("S-1-5-21-a", "search", vec![], now);
        assert!(again.is_empty() && s.get("S-1-5-21-a", &put[0].id, now).is_none() && s.get("S-1-5-21-a", &other[0].id, now).is_some(), "a new search replaces only the search");
        assert_eq!(s.get("S-1-5-21-a", &other[0].id, now).unwrap().path, PathBuf::from("x"));
        assert_eq!(s.get("S-1-5-21-b", &other[0].id, now), None, "another user's id");
        assert_eq!(s.get("S-1-5-21-a", "nope", now), None);
        assert_eq!(s.get("S-1-5-21-a", &other[0].id, now + KEEP), None, "expired");
    }

    #[test]
    fn walk_finds_files_skips_links_appdata_and_stops_on_budget() {
        let root = std::env::temp_dir().join(format!("autoheal-recover-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        // Programs' data (AppData, ~/Library, ~/.local by OS) is skipped.
        let data = SKIP_IN_PROFILE[0];
        for d in ["Documents/sub", &format!("{data}/Roaming"), "Desktop"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        for f in ["Documents/sub/Budget.xlsx", &format!("{data}/Roaming/budget.tmp"), "Desktop/notes.txt"] {
            std::fs::write(root.join(f), b"x").unwrap();
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink(root.join("Documents"), root.join("Desktop/link")).unwrap();
        let cancel = AtomicBool::new(false);
        let mut found = vec![];
        let mut b = Budget::new(Duration::from_secs(10), 1000, &cancel);
        walk(&root, "budget", true, &mut b, &mut |p, _| {
            found.push(p.file_name().unwrap().to_string_lossy().to_string());
            true
        });
        assert_eq!(found, ["Budget.xlsx"], "AppData skipped, the link not followed (no second copy)");
        assert!(!b.cut);
        // A matching folder is reported itself; answering false keeps its matching files out of the list.
        std::fs::create_dir_all(root.join("Documents/Budget 2025/inner")).unwrap();
        std::fs::write(root.join("Documents/Budget 2025/inner/budget q1.xlsx"), b"x").unwrap();
        let mut found = vec![];
        let mut b = Budget::new(Duration::from_secs(10), 1000, &cancel);
        walk(&root, "budget", true, &mut b, &mut |p, m| {
            found.push((p.file_name().unwrap().to_string_lossy().to_string(), m.is_dir()));
            !m.is_dir()
        });
        found.sort();
        assert_eq!(found, [("Budget 2025".to_string(), true), ("Budget.xlsx".to_string(), false)]);
        let mut b = Budget::new(Duration::from_secs(10), 2, &cancel);
        walk(&root, "budget", true, &mut b, &mut |_, _| true);
        assert!(b.cut, "entry cap");
        cancel.store(true, Ordering::SeqCst);
        let mut b = Budget::new(Duration::from_secs(10), 1000, &cancel);
        assert!(!b.go() && !b.cut, "cancelled is not 'cut'");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn missing_is_what_the_snapshot_has_and_the_folder_not() {
        let snap = |v: &[(&str, bool)]| v.iter().map(|(n, d)| (n.to_string(), *d)).collect::<Vec<_>>();
        let live = |v: &[&str]| v.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        // Restore point: plain names; case doesn't matter (Windows); a folder and a file both count.
        let s = snap(&[("Thesis", true), ("notes.txt", false), ("Taxes", true), ("desktop.ini", false), ("Old.docx", false)]);
        let got = missing(&s, false, &live(&["taxes", "DESKTOP.INI", "new.txt"]));
        assert_eq!(got, [(0, "Thesis".to_string()), (1, "notes.txt".to_string()), (4, "Old.docx".to_string())]);
        assert!(missing(&s, false, &live(&["thesis", "Notes.TXT", "taxes", "desktop.ini", "old.docx"])).is_empty(), "nothing gone");
        // File History: versions of one file are one item (the newest), a folder keeps its name even if it looks stamped.
        let s = snap(&[
            ("Budget (2026_11_01 10_00_00 UTC).xlsx", false),
            ("Budget (2026_11_20 10_00_00 UTC).xlsx", false),
            ("Budget (2026_11_10 10_00_00 UTC).xlsx", false),
            ("Kept (2026_11_10 10_00_00 UTC).txt", false),
            ("Trip (2026_11_10 10_00_00 UTC)", true),
        ]);
        let got = missing(&s, true, &live(&["kept.txt"]));
        assert_eq!(got, [(1, "Budget.xlsx".to_string()), (4, "Trip (2026_11_10 10_00_00 UTC)".to_string())]);
    }

    struct Me;
    impl AsUser for Me {
        fn run<T>(&self, f: impl FnOnce() -> T) -> std::io::Result<T> {
            Ok(f())
        }
    }

    #[test]
    fn folder_copy_never_overwrites_keeps_dates_and_undoes_only_itself() {
        let root = std::env::temp_dir().join(format!("autoheal-recover-tree-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let src = root.join("snap/Thesis");
        std::fs::create_dir_all(src.join("ch1/fig")).unwrap();
        std::fs::create_dir_all(src.join("empty")).unwrap();
        for (f, body) in [("a.txt", "A"), ("ch1/b.txt", "BB"), ("ch1/fig/c.png", "CCC")] {
            std::fs::write(src.join(f), body).unwrap();
        }
        let old = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        std::fs::File::options().write(true).open(src.join("ch1/b.txt")).unwrap().set_modified(old).unwrap();
        let cancel = AtomicBool::new(false);
        let p = plan(&src, false, &mut Budget::new(Duration::from_secs(10), 1000, &cancel));
        assert_eq!((p.files.len(), p.bytes, p.dirs.len()), (3, 6, 3));

        // The destination already has a "Thesis" (an earlier restore): the copy goes next to it, never into it.
        let desk = root.join("Desktop/Recovered by Autoheal");
        std::fs::create_dir_all(desk.join("Thesis")).unwrap();
        std::fs::write(desk.join("Thesis/a.txt"), "mine").unwrap();
        let dest = new_dir(&Me, &desk, "Thesis").unwrap();
        assert_eq!(dest, desk.join("Thesis (2)"));
        let mut seen = vec![];
        copy_tree(&Me, &p, &dest, &cancel, &mut |d, t| seen.push((d, t))).unwrap();
        assert_eq!(seen, [(1, 3), (2, 3), (3, 3)]);
        assert_eq!(std::fs::read_to_string(desk.join("Thesis/a.txt")).unwrap(), "mine", "the earlier one untouched");
        assert_eq!(std::fs::read_to_string(dest.join("ch1/fig/c.png")).unwrap(), "CCC");
        assert!(dest.join("empty").is_dir());
        assert_eq!(std::fs::metadata(dest.join("ch1/b.txt")).unwrap().modified().unwrap(), old, "file date kept");

        // Undo removes only what the copy made: a file the user added since stays, with its folder.
        std::fs::write(dest.join("ch1/mine.txt"), "x").unwrap();
        remove_tree(&Me, &dest, &p).unwrap();
        assert!(dest.join("ch1/mine.txt").is_file() && !dest.join("a.txt").exists() && !dest.join("ch1/fig").exists() && !dest.join("empty").exists());
        remove_tree(&Me, &dest, &p).unwrap(); // again: fine

        // A stop part-way removes the partial copy; a name already there is an error, not an overwrite.
        let dest = new_dir(&Me, &desk, "Thesis").unwrap();
        assert_eq!(dest, desk.join("Thesis (3)"));
        let stop = AtomicBool::new(false);
        let r = copy_tree(&Me, &p, &dest, &stop, &mut |d, _| if d == 2 { stop.store(true, Ordering::SeqCst) });
        assert_eq!(r, Err(CopyErr::Stopped));
        assert!(!dest.exists(), "partial copy removed");
        let dest = new_dir(&Me, &desk, "Thesis").unwrap();
        std::fs::create_dir(dest.join("ch1")).unwrap();
        std::fs::write(dest.join("ch1/b.txt"), "user's").unwrap();
        assert!(matches!(copy_tree(&Me, &p, &dest, &cancel, &mut |_, _| {}), Err(CopyErr::Failed(_))));
        assert_eq!(std::fs::read_to_string(dest.join("ch1/b.txt")).unwrap(), "user's", "never overwritten");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn file_history_plan_takes_the_newest_version_of_each_file() {
        let root = std::env::temp_dir().join(format!("autoheal-recover-fh-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("sub")).unwrap();
        for (f, body) in [("a (2026_11_01 10_00_00 UTC).txt", "old"), ("a (2026_11_20 10_00_00 UTC).txt", "newest"), ("sub/b (2026_11_05 10_00_00 UTC).txt", "b")] {
            std::fs::write(root.join(f), body).unwrap();
        }
        let cancel = AtomicBool::new(false);
        let p = plan(&root, true, &mut Budget::new(Duration::from_secs(10), 1000, &cancel));
        let mut files: Vec<_> = p.files.iter().map(|f| (f.0.clone(), std::fs::read_to_string(&f.1).unwrap())).collect();
        files.sort();
        assert_eq!(files, [(PathBuf::from("a.txt"), "newest".to_string()), (PathBuf::from("sub/b.txt"), "b".to_string())]);
        assert_eq!((p.bytes, p.newest.as_deref()), (7, Some("2026-11-20T10:00:00Z")));
        std::fs::remove_dir_all(&root).unwrap();
    }
}
