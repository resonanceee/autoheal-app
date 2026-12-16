//! Recover a deleted file (DESIGN.md "Recover a deleted file"). Search is read-only and looks, for one user (the
//! caller's SID), in their Recycle Bin on every local NTFS drive, the volume shadow copies (restore points / System
//! Protection) of the searched folder's drive, File History and Dropbox's local cache. A restore copies one file to
//! `Desktop\Recovered by Autoheal` as that user (impersonating their session token: the copy is theirs, and a link
//! they planted in their own folders can't make SYSTEM write anywhere else); Undo deletes only that copy, as them.

use super::ps_json;
use crate::journal::{EntryStatus, Journal, Undo};
use crate::recover::{self as r, AsUser, Budget, Hit, Kind, Source};
use crate::{Action, ActionStatus, Report, Status};
use serde_json::{Value, json};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::Duration;

/// The folder on the user's Desktop that restored copies go to.
pub const FOLDER: &str = "Recovered by Autoheal";
/// One search: at most this long, this many folder entries, this many results.
const LIMIT: Duration = Duration::from_secs(45);
const ENTRIES: usize = 500_000;
const MAX_RESULTS: usize = 200;

/// What the registry and CIM say about the user and the machine, in one PowerShell run (no localized text: paths,
/// GUIDs, numbers).
pub(crate) fn facts(sid: &str) -> Result<Value, String> {
    if !super::slow::valid_sid(sid) {
        return Err("Autoheal could not tell which user is asking.".into());
    }
    ps_json(&format!(
        r#"$sid = '{sid}'
$prof = (Get-ItemProperty "HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList\$sid" -EA SilentlyContinue).ProfileImagePath
$k = Get-Item "Registry::HKU\$sid\Software\Microsoft\Windows\CurrentVersion\Explorer\User Shell Folders" -EA SilentlyContinue
function F($n, $d) {{ $v = $null; if ($k) {{ $v = $k.GetValue($n, $null, 'DoNotExpandEnvironmentNames') }}; if (-not $v) {{ $v = $d }}; $v -replace '%USERPROFILE%', $prof }}
$local = F 'Local AppData' "$prof\AppData\Local"
$roaming = F 'AppData' "$prof\AppData\Roaming"
$od = @(Get-ChildItem "Registry::HKU\$sid\Software\Microsoft\OneDrive\Accounts" -EA SilentlyContinue | % {{ $f = (Get-ItemProperty $_.PSPath -EA SilentlyContinue).UserFolder; if ($f) {{ @{{account=$_.PSChildName; folder=$f}} }} }})
$gd = (Test-Path "Registry::HKU\$sid\Software\Google\DriveFS") -or (Test-Path "$local\Google\DriveFS")
$acct = try {{ ([Security.Principal.SecurityIdentifier]$sid).Translate([Security.Principal.NTAccount]).Value }} catch {{ $null }}
$vols = @(Get-CimInstance Win32_Volume -Filter 'DriveType=3' -EA SilentlyContinue | ? {{ $_.DriveLetter -and $_.FileSystem -eq 'NTFS' }} | % {{ @{{id=$_.DeviceID; letter=$_.DriveLetter}} }})
$sc = @(Get-CimInstance Win32_ShadowCopy -EA SilentlyContinue | % {{ @{{device=$_.DeviceObject; volume=$_.VolumeName; created=$_.InstallDate.ToUniversalTime().ToString('o')}} }})
$parts = @(Get-CimInstance -Namespace root/Microsoft/Windows/Storage MSFT_Partition -EA SilentlyContinue | ? {{ [int][char]$_.DriveLetter -gt 0 }} | % {{ @{{letter=[string]$_.DriveLetter; disk=[string]$_.DiskNumber}} }})
$phys = @(Get-CimInstance -Namespace root/Microsoft/Windows/Storage MSFT_PhysicalDisk -EA SilentlyContinue | % {{ @{{id=[string]$_.DeviceId; media=[int]$_.MediaType}} }})
@{{profile=$prof; desktop=(F 'Desktop' "$prof\Desktop"); documents=(F 'Personal' "$prof\Documents"); downloads=(F '{{374DE290-123F-4565-9164-39C4925E467B}}' "$prof\Downloads"); pictures=(F 'My Pictures' "$prof\Pictures"); local=$local; roaming=$roaming; onedrive=$od; google_drive=$gd; account=$acct; vols=$vols; shadows=$sc; parts=$parts; phys=$phys}}"#
    ))
}

fn s(v: &Value) -> &str {
    v.as_str().unwrap_or("")
}

/// A path as Windows prints it: `\\?\C:\x` → `C:\x` (canonicalize adds the prefix).
pub(crate) fn plain(p: &Path) -> PathBuf {
    let t = p.to_string_lossy();
    PathBuf::from(t.strip_prefix(r"\\?\").filter(|r| r.as_bytes().get(1) == Some(&b':')).unwrap_or(&t).to_string())
}

fn real(p: &Path) -> Option<PathBuf> {
    std::fs::canonicalize(p).ok().filter(|p| p.is_dir()).map(|p| plain(&p))
}

/// `"desktop"` etc., or a path (inside the caller's profile; elsewhere only for an elevated administrator).
fn root_for(f: &Value, folder: Option<&str>, admin: bool) -> Result<(PathBuf, bool), String> {
    let profile = real(Path::new(s(&f["profile"]))).ok_or("Autoheal could not find your user folder.")?;
    let Some(folder) = folder.map(str::trim).filter(|x| !x.is_empty()) else { return Ok((profile, true)) };
    let named = match folder {
        "desktop" | "documents" | "downloads" | "pictures" => Some(s(&f[folder]).to_string()),
        _ => None,
    };
    let path = named.unwrap_or_else(|| folder.to_string());
    if path.len() > 1024 || !Path::new(&path).is_absolute() {
        return Err("That folder doesn't exist.".into());
    }
    let p = real(Path::new(&path)).ok_or("That folder doesn't exist.")?;
    if !r::inside(&p, &profile) && !admin {
        return Err("Autoheal can only search your own folders.".into());
    }
    Ok((p, false))
}

fn letter(p: &Path) -> Option<String> {
    let t = p.to_string_lossy();
    (t.as_bytes().get(1) == Some(&b':')).then(|| t[..2].to_ascii_uppercase())
}

/// "ssd" | "hdd" | "unknown" for a drive letter (MSFT_Partition.DiskNumber → MSFT_PhysicalDisk.DeviceId; MediaType
/// 3 HDD, 4 SSD, 5 SCM).
fn disk(f: &Value, drive: &str) -> &'static str {
    let l = drive.trim_end_matches(':');
    let num = f["parts"].as_array().into_iter().flatten().find(|p| s(&p["letter"]).eq_ignore_ascii_case(l)).map(|p| s(&p["disk"]).to_string());
    match num.and_then(|n| f["phys"].as_array().into_iter().flatten().find(|d| s(&d["id"]) == n)).and_then(|d| d["media"].as_i64()) {
        Some(3) => "hdd",
        Some(4 | 5) => "ssd",
        _ => "unknown",
    }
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

fn file_hit(name: String, from: String, source: Source, when: String, m: &std::fs::Metadata, path: &Path) -> Hit {
    Hit { name, from, source, when, modified: mtime(m), size: m.len(), path: path.to_path_buf(), ..Default::default() }
}

/// A deleted folder; its file count and size come later (`summarize`, within the search's budget).
fn folder_hit(name: String, from: String, source: Source, when: String, m: &std::fs::Metadata, path: &Path) -> Hit {
    Hit { kind: Kind::Folder, name, from, source, when, modified: mtime(m), path: path.to_path_buf(), ..Default::default() }
}

/// Counts the files and size of every folder result (File History: of the newest versions, dated by the newest).
fn summarize(hits: &mut [Hit], b: &mut Budget) {
    for h in hits.iter_mut().filter(|h| h.kind == Kind::Folder) {
        let p = r::plan(&h.path, h.source == Source::FileHistory, b);
        (h.files, h.size) = (Some(p.files.len() as u64), p.bytes);
        if h.source == Source::FileHistory {
            h.when = p.newest.unwrap_or_default();
        }
    }
}

/// The restore points (shadow copies) of a volume `drive` is on, newest first: (device path, created UTC).
fn shadows_of<'a>(f: &'a Value, drive: &str) -> Vec<(&'a str, String)> {
    let vol = f["vols"].as_array().into_iter().flatten().find(|v| s(&v["letter"]).eq_ignore_ascii_case(drive)).map(|v| s(&v["id"]).to_lowercase());
    let mut shadows: Vec<(&str, String)> = f["shadows"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|x| vol.as_deref() == Some(s(&x["volume"]).to_lowercase().as_str()))
        .filter_map(|x| Some((s(&x["device"]), r::cim_utc(s(&x["created"]))?)))
        .filter(|(d, _)| d.starts_with(r"\\?\GLOBALROOT\Device\HarddiskVolumeShadowCopy"))
        .collect();
    shadows.sort_by(|a, b| b.1.cmp(&a.1));
    shadows
}

/// `D:\x` → `x` (the folder's path on its drive).
fn on_drive(root: &Path, drive: &str) -> String {
    root.to_string_lossy()[drive.len()..].trim_start_matches('\\').to_string()
}

/// A path in File History's `Data` folder (`Data\C\Users\x`) → where it was (`C:\Users\x`).
fn fh_live(data: &Path, p: &Path) -> Option<PathBuf> {
    let t = p.strip_prefix(data).ok()?.to_string_lossy().to_string();
    let (l, rest) = t.split_once('\\').unwrap_or((&t, ""));
    Some(PathBuf::from(format!(r"{l}:\{rest}")))
}

/// `{results (without ids), disk, drive, onedrive, onedrive_business, google_drive, dropbox, file_history,
/// restore_points, truncated}`. Files and folders whose name matches; a matched deleted folder is one result (with
/// its file count and size), the matching files inside it are not listed again.
pub fn search(sid: &str, admin: bool, query: &str, folder: Option<&str>, cancel: &AtomicBool) -> Result<(Vec<Hit>, Value), String> {
    let query = r::query(query)?;
    let f = facts(sid)?;
    let (root, whole) = root_for(&f, folder, admin)?;
    let drive = letter(&root).unwrap_or_else(|| "C:".into());
    let mut b = Budget::new(LIMIT, ENTRIES, cancel);
    let mut hits = vec![];
    let in_root = |orig: &Path| whole || r::inside(orig.parent().unwrap_or(orig), &root);

    // Recycle Bin: the caller's own folder on every local NTFS drive ($I = name and time, $R = the file, or the
    // whole deleted folder).
    for v in f["vols"].as_array().into_iter().flatten() {
        let bin = PathBuf::from(format!(r"{}\$Recycle.Bin\{sid}", s(&v["letter"])));
        for e in std::fs::read_dir(&bin).into_iter().flatten().flatten() {
            let n = e.file_name().to_string_lossy().to_string();
            let Some(rest) = n.strip_prefix("$I") else { continue };
            if !b.go() {
                break;
            }
            let Some((_, deleted, orig)) = std::fs::read(e.path()).ok().and_then(|x| r::parse_i(&x)) else { continue };
            let (orig, when) = (PathBuf::from(orig), r::filetime_utc(deleted));
            let name = name_of(&orig);
            let data = bin.join(format!("$R{rest}"));
            let Ok(m) = std::fs::symlink_metadata(&data) else { continue };
            if r::is_link(&m) {
                continue;
            }
            if r::matches(&name, &query) {
                if in_root(&orig) {
                    let make = if m.is_dir() { folder_hit } else { file_hit };
                    hits.push(make(name, parent(&orig), Source::RecycleBin, when, &m, &data));
                }
                continue;
            }
            if m.is_dir() {
                // A deleted folder whose own name doesn't match: what matches inside it, where it was.
                r::walk(&data, &query, false, &mut b, &mut |p, pm| {
                    let Ok(sub) = p.strip_prefix(&data) else { return false };
                    let o = orig.join(sub);
                    if in_root(&o) {
                        let make = if pm.is_dir() { folder_hit } else { file_hit };
                        hits.push(make(name_of(p), parent(&o), Source::RecycleBin, when.clone(), pm, p));
                    }
                    false
                });
            }
        }
    }

    // Restore points: the same folder inside each shadow copy of its drive, newest first.
    let shadows = shadows_of(&f, &drive);
    let rel = on_drive(&root, &drive);
    for (dev, created) in &shadows {
        let base = PathBuf::from(format!(r"{dev}\{rel}"));
        r::walk(&base, &query, whole, &mut b, &mut |p, m| {
            let Ok(sub) = p.strip_prefix(dev) else { return false };
            let live = PathBuf::from(format!(r"{drive}\")).join(sub.to_string_lossy().trim_start_matches('\\'));
            if m.is_dir() {
                // Still there: not deleted, look inside. Gone: one result for the folder.
                if live.is_dir() {
                    return true;
                }
                hits.push(folder_hit(name_of(p), parent(&live), Source::RestorePoint, created.clone(), m, p));
                return false;
            }
            // Still there and unchanged: not deleted, so not worth listing.
            if !std::fs::metadata(&live).is_ok_and(|l| l.len() == m.len() && l.modified().ok() == m.modified().ok()) {
                hits.push(file_hit(name_of(p), parent(&live), Source::RestorePoint, created.clone(), m, p));
            }
            false
        });
    }

    // File History: its target from the user's configuration, then the same folder under Data\<drive letter>.
    let local = PathBuf::from(s(&f["local"]));
    let fh = file_history(&local, s(&f["account"]));
    if let Some(data) = fh.as_ref().ok().and_then(|d| d.clone()) {
        let base = data.join(drive.trim_end_matches(':')).join(&rel);
        r::walk(&base, &query, whole, &mut b, &mut |p, m| {
            let live = fh_live(&data, p).unwrap_or_default();
            if m.is_dir() {
                if live.is_dir() {
                    return true;
                }
                hits.push(folder_hit(name_of(p), parent(&live), Source::FileHistory, String::new(), m, p));
                return false;
            }
            let n = name_of(p);
            let (name, when) = r::file_history_version(&n).unwrap_or_else(|| (n.clone(), mtime(m).unwrap_or_default()));
            hits.push(file_hit(name, parent(&live), Source::FileHistory, when, m, p));
            false
        });
    }

    // Dropbox keeps files deleted on this computer for a few days in `.dropbox.cache` in its folder (files only).
    let mut dropbox = dropbox_folders(&local);
    for d in dropbox_folders(Path::new(s(&f["roaming"]))) {
        if !dropbox.contains(&d) {
            dropbox.push(d);
        }
    }
    for d in &dropbox {
        let cache = d.join(".dropbox.cache");
        r::walk(&cache, &query, false, &mut b, &mut |p, m| {
            if !m.is_dir() {
                hits.push(file_hit(name_of(p), d.to_string_lossy().to_string(), Source::DropboxCache, mtime(m).unwrap_or_default(), m, p));
            }
            true
        });
    }
    summarize(&mut hits, &mut b);

    // OneDrive: Desktop / Documents / Pictures moved into it (Known Folder Move), or the searched folder is in it.
    let accounts: Vec<(String, PathBuf)> = f["onedrive"].as_array().into_iter().flatten().map(|a| (s(&a["account"]).to_string(), PathBuf::from(s(&a["folder"])))).collect();
    let known: Vec<PathBuf> = ["desktop", "documents", "pictures"].iter().map(|k| PathBuf::from(s(&f[*k]))).chain(Some(root.clone())).collect();
    let in_od = |biz: bool| accounts.iter().any(|(a, dir)| a.starts_with("Business") == biz && known.iter().any(|k| r::inside(k, dir)));
    let (hits, cut) = r::tidy(hits, MAX_RESULTS);
    let meta = json!({
        "disk": disk(&f, &drive),
        "drive": drive,
        "onedrive": in_od(false) || in_od(true),
        "onedrive_business": in_od(true),
        "google_drive": f["google_drive"] == true,
        "dropbox": !dropbox.is_empty(),
        "file_history": match fh { Ok(Some(_)) => "on", Ok(None) => "off", Err(()) => "unreachable" },
        "restore_points": shadows.len(),
        "truncated": cut || b.cut,
    });
    Ok((hits, meta))
}

/// The earlier copies of a folder that "what's missing" can compare with: `{points: [{source: "restore_point", when}…,
/// {source: "file_history"}], file_history}`, restore points newest first.
pub fn points(sid: &str, admin: bool, folder: Option<&str>) -> Result<Value, String> {
    let f = facts(sid)?;
    let (root, _) = root_for(&f, folder, admin)?;
    let drive = letter(&root).unwrap_or_else(|| "C:".into());
    let mut points: Vec<Value> = shadows_of(&f, &drive).into_iter().map(|(_, when)| json!({"source": "restore_point", "when": when})).collect();
    let fh = file_history(Path::new(s(&f["local"])), s(&f["account"]));
    if let Ok(Some(_)) = fh {
        points.push(json!({"source": "file_history"}));
    }
    Ok(json!({"points": points, "file_history": match fh { Ok(Some(_)) => "on", Ok(None) => "off", Err(()) => "unreachable" }}))
}

/// "What's missing here": the top-level files and folders a restore point (`when`: its creation time, as `points`
/// gives it) or File History has of the folder and the folder no longer has, newest first. (results, truncated).
pub fn missing(sid: &str, admin: bool, folder: Option<&str>, source: &str, when: Option<&str>, cancel: &AtomicBool) -> Result<(Vec<Hit>, bool), String> {
    const GONE: &str = "That earlier copy isn't there any more.";
    let f = facts(sid)?;
    let (root, _) = root_for(&f, folder, admin)?;
    let drive = letter(&root).unwrap_or_else(|| "C:".into());
    let rel = on_drive(&root, &drive);
    // `taken`: the restore point's creation (every item's `when`); File History dates each item by its versions.
    let (base, src, taken) = match source {
        "restore_point" => {
            let shadows = shadows_of(&f, &drive);
            let (dev, created) = shadows.into_iter().find(|(_, c)| Some(c.as_str()) == when).ok_or(GONE)?;
            (PathBuf::from(format!(r"{dev}\{rel}")), Source::RestorePoint, Some(created))
        }
        "file_history" => {
            let data = file_history(Path::new(s(&f["local"])), s(&f["account"])).ok().flatten().ok_or(GONE)?;
            (data.join(drive.trim_end_matches(':')).join(&rel), Source::FileHistory, None)
        }
        _ => return Err(GONE.into()),
    };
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
    let mut hits: Vec<Hit> = r::missing(&names, src == Source::FileHistory, &live)
        .into_iter()
        .map(|(i, name)| {
            let (p, m) = &snap[i];
            let stamp = r::file_history_version(&name_of(p)).map(|x| x.1);
            let when = taken.clone().or(stamp).or_else(|| mtime(m)).unwrap_or_default();
            if m.is_dir() { folder_hit(name, from.clone(), src, when, m, p) } else { file_hit(name, from.clone(), src, when, m, p) }
        })
        .collect();
    summarize(&mut hits, &mut b);
    let (hits, cut) = r::tidy(hits, MAX_RESULTS);
    Ok((hits, cut || b.cut))
}

/// The user's File History `Data` folder: Ok(None) = not set up, Err = set up but its drive or share can't be
/// reached. Configuration: `%LOCALAPPDATA%\Microsoft\Windows\FileHistory\Configuration\Config1.xml`, `<TargetUrl>`;
/// versions under `<target>\FileHistory\<user>\<computer>\Data\<drive letter>\…`.
fn file_history(local: &Path, account: &str) -> Result<Option<PathBuf>, ()> {
    let cfg = local.join(r"Microsoft\Windows\FileHistory\Configuration\Config1.xml");
    let Ok(bytes) = std::fs::read(&cfg) else { return Ok(None) };
    let text = text_of(&bytes);
    let Some(target) = between(&text, "<TargetUrl>", "</TargetUrl>").map(str::trim).filter(|t| !t.is_empty()) else { return Ok(None) };
    let user = account.rsplit('\\').next().unwrap_or(account);
    let pc = std::env::var("COMPUTERNAME").unwrap_or_default();
    let t = PathBuf::from(target);
    [t.join("Data"), t.join(user).join(&pc).join("Data"), t.join("FileHistory").join(user).join(&pc).join("Data")].into_iter().find(|d| d.is_dir()).map(Some).ok_or(())
}

/// UTF-16 (with BOM) or UTF-8.
fn text_of(b: &[u8]) -> String {
    if b.starts_with(&[0xFF, 0xFE]) {
        let w: Vec<u16> = b[2..].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        return String::from_utf16_lossy(&w);
    }
    String::from_utf8_lossy(b).to_string()
}

fn between<'a>(t: &'a str, a: &str, b: &str) -> Option<&'a str> {
    let i = t.find(a)? + a.len();
    Some(&t[i..i + t[i..].find(b)?])
}

/// Dropbox folders of the user (`%LOCALAPPDATA%` or `%APPDATA%` `\Dropbox\info.json`: `{"personal": {"path": …},
/// "business": …}`, help.dropbox.com "locate-dropbox-folder").
fn dropbox_folders(appdata: &Path) -> Vec<PathBuf> {
    let Some(v) = std::fs::read_to_string(appdata.join(r"Dropbox\info.json")).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) else { return vec![] };
    v.as_object().into_iter().flatten().filter_map(|(_, a)| a["path"].as_str()).map(PathBuf::from).filter(|p| p.is_dir()).collect()
}

/// A token of `sid`'s Windows session (WTSQueryUserToken: LocalSystem only). None: that user isn't signed in.
pub(crate) fn session_token(sid: &str) -> Option<OwnedHandle> {
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::RemoteDesktop::{WTS_SESSION_INFOW, WTSEnumerateSessionsW, WTSFreeMemory, WTSQueryUserToken};
    let (mut p, mut n): (*mut WTS_SESSION_INFOW, u32) = (std::ptr::null_mut(), 0);
    unsafe { WTSEnumerateSessionsW(None, 0, 1, &mut p, &mut n) }.ok()?;
    let ids: Vec<u32> = (0..n as usize).map(|i| unsafe { (*p.add(i)).SessionId }).collect();
    unsafe { WTSFreeMemory(p.cast()) };
    ids.into_iter().find_map(|id| {
        let mut h = HANDLE::default();
        unsafe { WTSQueryUserToken(id, &mut h) }.ok()?;
        let t = unsafe { OwnedHandle::from_raw_handle(h.0) };
        (token_sid(&t)? == sid).then_some(t)
    })
}

fn token_sid(t: &OwnedHandle) -> Option<String> {
    use windows::Win32::Foundation::{HANDLE, HLOCAL, LocalFree};
    use windows::Win32::Security::Authorization::ConvertSidToStringSidW;
    use windows::Win32::Security::{GetTokenInformation, TOKEN_USER, TokenUser};
    let mut buf = [0u64; 64];
    let mut len = 0;
    unsafe { GetTokenInformation(HANDLE(t.as_raw_handle()), TokenUser, Some(buf.as_mut_ptr().cast()), size_of_val(&buf) as u32, &mut len) }.ok()?;
    let user = unsafe { &*buf.as_ptr().cast::<TOKEN_USER>() };
    let mut s = windows::core::PWSTR::null();
    unsafe { ConvertSidToStringSidW(user.User.Sid, &mut s) }.ok()?;
    let out = unsafe { s.to_string() }.ok();
    unsafe { LocalFree(Some(HLOCAL(s.0.cast()))) };
    out
}

/// Runs `f` as the user of `t`. A thread left impersonating would go on with their identity: never continue then.
pub(crate) fn as_user<T>(t: &OwnedHandle, f: impl FnOnce() -> T) -> Result<T, String> {
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Security::{ImpersonateLoggedOnUser, RevertToSelf};
    unsafe { ImpersonateLoggedOnUser(HANDLE(t.as_raw_handle())) }.map_err(|e| e.to_string())?;
    let out = f();
    if unsafe { RevertToSelf() }.is_err() {
        std::process::abort();
    }
    Ok(out)
}

/// The user's Desktop (known-folder API with their token: the real, possibly moved or localized folder).
fn desktop(t: &OwnedHandle) -> Option<PathBuf> {
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{FOLDERID_Desktop, KF_FLAG_DEFAULT, SHGetKnownFolderPath};
    let p = unsafe { SHGetKnownFolderPath(&FOLDERID_Desktop, KF_FLAG_DEFAULT, Some(HANDLE(t.as_raw_handle()))) }.ok()?;
    let out = unsafe { p.to_string() }.ok().map(PathBuf::from);
    unsafe { CoTaskMemFree(Some(p.0 as _)) };
    out
}

pub(crate) const SIGN_IN: &str = "Autoheal can only do this while you are signed in to Windows.";

/// The signed-in user a folder copy is made as.
pub(crate) struct User(pub(crate) OwnedHandle);

impl r::AsUser for User {
    fn run<T>(&self, f: impl FnOnce() -> T) -> std::io::Result<T> {
        as_user(&self.0, f).map_err(std::io::Error::other)
    }
}

/// Copies `hit` to `Desktop\Recovered by Autoheal\<name>` (never over an existing file or folder: " (2)" etc.) as
/// `sid`, journals the undo (delete that copy) and saves the run to the user's history. A folder is copied whole,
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
    if hit.kind == Kind::Folder {
        return restore_folder(sid, hit, cancel, progress, j);
    }
    restore_file(sid, hit, j)
}

/// What the app shows of a find before it is restored, read-only (`recover::preview_basic`): a folder's items, an
/// image, a text's first lines, a PDF for the app's web view (WebView2 shows PDFs). Windows' own preview handlers are
/// not used: they would parse a file the user chose with the service's rights.
pub fn preview(_sid: &str, hit: &Hit) -> Result<Value, String> {
    Ok(r::preview_basic(hit, hit.source == Source::FileHistory, true))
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

/// A whole folder (Recycle Bin, restore point or File History: the newest version of each file) into
/// `Desktop\Recovered by Autoheal\<name>` (or `<name> (2)`…), every folder and file made as the user so they own it
/// and it inherits the Desktop's permissions. Journaled before the first file with the exact list it will make, so
/// Undo removes that and nothing the user adds later. A stop or a failure removes the partial copy (the source is
/// untouched, so trying again loses nothing; a half folder would look complete).
fn restore_folder(sid: &str, hit: &Hit, cancel: &AtomicBool, progress: crate::engine::Progress, j: &mut Journal) -> Result<(PathBuf, String), String> {
    const STOPPED: &str = "Stopped. Autoheal removed the partial copy.";
    let user = User(session_token(sid).ok_or(SIGN_IN)?);
    let desk = desktop(&user.0).ok_or(SIGN_IN)?;
    // Listed again (as the service: it may be a restore point or the Recycle Bin): what is there now is copied.
    let mut b = Budget::new(Duration::from_secs(120), 2_000_000, cancel);
    let plan = r::plan(&hit.path, hit.source == Source::FileHistory, &mut b);
    if cancel.load(std::sync::atomic::Ordering::SeqCst) {
        return Err(STOPPED.into());
    }
    if b.cut {
        return Err("That folder is too big to copy in one go.".into());
    }
    if !hit.path.is_dir() {
        return Err("Autoheal could not read that copy any more. Search again.".into());
    }
    let dest = r::new_dir(&user, &desk.join(FOLDER), &hit.name).map_err(|_| "Autoheal could not create the copy on your Desktop.")?;
    let rel = |p: &Path| p.to_string_lossy().to_string();
    let undo = Undo::UserTree { user: sid.into(), path: rel(&dest), files: plan.files.iter().map(|f| rel(&f.0)).collect(), dirs: plan.dirs.iter().map(|d| rel(&d.0)).collect() };
    let jid = match j.record("recover_copy", undo) {
        Ok(id) => id,
        Err(e) => {
            let _ = user.run(|| std::fs::remove_dir(&dest));
            return Err(e);
        }
    };
    // At once, so the GUI shows the count (and its Stop) before the first file is in.
    progress(&format!("Copied {} of {} files", 0, plan.files.len()), Some(0));
    let mut last = std::time::Instant::now();
    let copied = r::copy_tree(&user, &plan, &dest, cancel, &mut |done, total| {
        // A few updates a second are enough for the GUI.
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

/// Undo of a folder restore: deletes, as its user, exactly the files and folders that copy made (`path`: the copy,
/// `files` / `dirs` relative to it), then `Recovered by Autoheal` when it is left empty.
pub fn undo_tree(user: &str, path: &str, files: &[String], dirs: &[String]) -> Result<(), String> {
    let u = User(session_token(user).ok_or(SIGN_IN)?);
    let plan = r::Plan {
        files: files.iter().map(|f| (PathBuf::from(f), PathBuf::new(), 0, None)).collect(),
        dirs: dirs.iter().map(|d| (PathBuf::from(d), None)).collect(),
        ..Default::default()
    };
    let p = PathBuf::from(path);
    r::remove_tree(&u, &p, &plan)?;
    let _ = u.run(|| p.parent().map(std::fs::remove_dir)); // only succeeds when empty
    Ok(())
}

fn restore_file(sid: &str, hit: &Hit, j: &mut Journal) -> Result<(PathBuf, String), String> {
    use std::io::Write;
    let token = session_token(sid).ok_or(SIGN_IN)?;
    let desk = desktop(&token).ok_or(SIGN_IN)?;
    // Read as the service (it may be a restore point or the Recycle Bin); written only as the user.
    let mut src = std::fs::File::open(&hit.path).map_err(|_| "Autoheal could not read that copy any more. Search again.")?;
    let meta = src.metadata().map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Err("Autoheal could not read that copy any more. Search again.".into());
    }
    let dir = desk.join(FOLDER);
    let made = as_user(&token, || -> std::io::Result<(std::fs::File, PathBuf)> {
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
    })?
    .map_err(|_| "Autoheal could not create the copy on your Desktop.")?;
    let (mut dst, path) = made;
    let jid = match j.record("recover_copy", Undo::UserFile { user: sid.into(), path: path.to_string_lossy().to_string() }) {
        Ok(id) => id,
        Err(e) => {
            drop(dst);
            let _ = as_user(&token, || std::fs::remove_file(&path));
            return Err(e);
        }
    };
    let copied = std::io::copy(&mut src, &mut dst).and_then(|_| dst.flush());
    if copied.is_err() {
        drop(dst);
        let _ = as_user(&token, || std::fs::remove_file(&path));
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
    let token = session_token(user).ok_or(SIGN_IN)?;
    let p = PathBuf::from(path);
    as_user(&token, || match std::fs::remove_file(&p) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
        _ => {
            let _ = p.parent().map(std::fs::remove_dir); // only succeeds when empty
            Ok(())
        }
    })?
}
