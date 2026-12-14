//! Browser site permissions for the microphone and camera, Windows side (file formats and edits: `crate::browsers`).
//! Runs as SYSTEM: the signed-in user's folders, browser policies and Windows' record of which desktop apps used the
//! device are read from their profile and hive; their browser files are read in place (never locked) and changed only
//! while that browser is closed. A browser that is open is closed only after the user's yes (`confirm_close_browser`),
//! by asking its windows to close (WM_CLOSE) in the user's session; ending it by force needs a second yes
//! (`confirm_force_close_browser`). Afterwards it is opened again with its last session.

use super::fixes::{as_user, user_code};
use super::slow::{for_requester, valid_sid};
use super::{ps, ps_json, q};
use crate::NeedsUser;
use crate::browsers::{self, BROWSERS, Check, Media, Profile, and};
use crate::engine::FixOutcome::{self, *};
use crate::journal::{Journal, Undo};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

fn store(m: Media) -> &'static str {
    match m {
        Media::Mic => "microphone",
        Media::Camera => "webcam",
    }
}

/// `@{sid; local; roaming; policies; used}` for the console user: LocalAppData and roaming AppData (User Shell Folders,
/// expanded against their own profile, not SYSTEM's), browser policies (HKLM and their HKCU), and the browsers in
/// Windows' consent store for `m` (NonPackaged: the exe path with `#` for `\`, LastUsedTimeStart/Stop FILETIMEs).
pub fn script(m: Media) -> String {
    let keys = BROWSERS.iter().filter_map(|b| Some(format!("@({},{})", q(b.name), q(b.policy?)))).collect::<Vec<_>>().join(",");
    let exes = BROWSERS.iter().map(|b| b.exe.trim_end_matches(".exe")).collect::<Vec<_>>().join("|");
    format!(
        r#"$sid = $null; $u = (Get-CimInstance Win32_ComputerSystem).UserName
if ($u) {{ $sid = ([Security.Principal.NTAccount]$u).Translate([Security.Principal.SecurityIdentifier]).Value }}
if (-not $sid) {{ return @{{sid=$null}} }}
$prof = (Get-ItemProperty "HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList\$sid" -EA SilentlyContinue).ProfileImagePath
$k = Get-Item "Registry::HKU\$sid\Software\Microsoft\Windows\CurrentVersion\Explorer\User Shell Folders" -EA SilentlyContinue
function F($n, $d) {{ $v = $null; if ($k) {{ $v = $k.GetValue($n, $null, 'DoNotExpandEnvironmentNames') }}; if (-not $v) {{ $v = $d }}; $v -replace '%USERPROFILE%', $prof }}
$pol = @(foreach ($root in 'HKLM:\SOFTWARE\Policies', "Registry::HKU\$sid\SOFTWARE\Policies") {{ foreach ($b in @({keys})) {{
  $key = "$root\$($b[1])"; $p = Get-ItemProperty $key -EA SilentlyContinue
  foreach ($n in 'AudioCaptureAllowed','VideoCaptureAllowed') {{ if ($p -and $null -ne $p.$n) {{ @{{browser=$b[0]; name=$n; value=[int]$p.$n; urls=@((Get-Item "$key\${{n}}Urls" -EA SilentlyContinue).Property).Count}} }} }}
  foreach ($n in 'Microphone','Camera') {{ $v = (Get-ItemProperty "$key\Permissions\$n" -EA SilentlyContinue).BlockNewRequests; if ($null -ne $v) {{ @{{browser=$b[0]; name="$n\BlockNewRequests"; value=[int]$v}} }} }}
}} }})
$used = @(Get-ChildItem "Registry::HKU\$sid\SOFTWARE\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\{store}\NonPackaged" -EA SilentlyContinue | ? {{ $_.PSChildName -match '#({exes})\.exe$' }} | % {{ $p = Get-ItemProperty $_.PSPath -EA SilentlyContinue; @{{name=$_.PSChildName; start=[int64]$p.LastUsedTimeStart; stop=[int64]$p.LastUsedTimeStop}} }})
@{{sid=$sid; local=(F 'Local AppData' "$prof\AppData\Local"); roaming=(F 'AppData' "$prof\AppData\Roaming"); policies=$pol; used=$used}}"#,
        store = store(m)
    )
}

/// Every browser profile of the user `v` (from `script`) describes; `only`: see `browsers::scan`.
pub fn check_of(v: &Value, m: Media, only: Option<&str>) -> Check {
    browsers::check(profiles(v, m, only), &v["policies"], &v["used"], m)
}

fn profiles(v: &Value, m: Media, only: Option<&str>) -> Vec<Profile> {
    let (Some(local), Some(roaming)) = (v["local"].as_str().filter(|s| !s.is_empty()), v["roaming"].as_str().filter(|s| !s.is_empty())) else {
        return vec![];
    };
    browsers::scan(Path::new(local), Path::new(roaming), &crate::data_dir().join("tmp"), m, only)
}

pub fn read(m: Media) -> Value {
    ps_json(&script(m)).unwrap_or_default()
}

/// A browser has this profile open: Chromium holds `<user data>\lockfile` and Firefox `<profile>\parent.lock` open
/// without write sharing while running, so opening it for writing fails (process_singleton_win.cc; nsProfileLock).
pub fn held(file: &Path) -> bool {
    let Some(dir) = file.parent() else { return false };
    [Some(dir.join("lockfile")), dir.parent().map(|d| d.join("lockfile")), Some(dir.join("parent.lock"))]
        .into_iter()
        .flatten()
        .any(|l| l.is_file() && std::fs::OpenOptions::new().write(true).open(&l).is_err())
}

/// The undo: puts the values back while that browser is closed (a running one keeps its own copy and writes it back).
pub fn undo(exe: &str, saved: &browsers::Saved) -> Result<(), String> {
    if held(&saved.file) {
        return Err(format!("{exe} is open; close it and undo again"));
    }
    browsers::restore(saved)
}

/// The user's running processes of these browsers, as `{exe: path}` (the path reopens it).
fn running(sid: &str, exes: &[&str]) -> HashMap<String, String> {
    let names = exes.iter().map(|e| q(e.trim_end_matches(".exe"))).collect::<Vec<_>>().join(",");
    let v = ps_json(&format!(
        r#"@{{l=@(Get-Process -Name {names} -IncludeUserName -EA SilentlyContinue | ? {{ $_.Path -and $_.UserName }} | ? {{ try {{ ([Security.Principal.NTAccount]$_.UserName).Translate([Security.Principal.SecurityIdentifier]).Value -eq {} }} catch {{ $false }} }} | % {{ @{{exe="$($_.ProcessName).exe".ToLower(); path=$_.Path}} }})}}"#,
        q(sid)
    ))
    .unwrap_or_default();
    crate::winlogic::ps_items(&v["l"]).iter().filter_map(|p| Some((p["exe"].as_str()?.to_string(), p["path"].as_str()?.to_string()))).collect()
}

/// In the user's session: posts WM_CLOSE to every visible top-level window of these browsers (what clicking X on each
/// does; never to their hidden helper windows). Exit code = windows asked to close.
fn close_script(exes: &[&str]) -> String {
    let names = exes.iter().map(|e| q(e.trim_end_matches(".exe"))).collect::<Vec<_>>().join(",");
    format!(
        r#"Add-Type -Namespace AH -Name W -MemberDefinition @'
public delegate bool EnumProc(System.IntPtr h, System.IntPtr l);
[System.Runtime.InteropServices.DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc f, System.IntPtr l);
[System.Runtime.InteropServices.DllImport("user32.dll")] public static extern bool IsWindowVisible(System.IntPtr h);
[System.Runtime.InteropServices.DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(System.IntPtr h, out uint pid);
[System.Runtime.InteropServices.DllImport("user32.dll")] public static extern bool PostMessage(System.IntPtr h, uint m, System.IntPtr w, System.IntPtr l);
'@
$s = (Get-Process -Id $PID).SessionId
$ids = @(Get-Process -Name {names} -EA SilentlyContinue | ? SessionId -eq $s | % Id)
$hw = New-Object Collections.Generic.List[IntPtr]
$null = [AH.W]::EnumWindows({{ param($h, $l) $p = [uint32]0; $null = [AH.W]::GetWindowThreadProcessId($h, [ref]$p); if ($ids -contains [int]$p -and [AH.W]::IsWindowVisible($h)) {{ $hw.Add($h) }}; $true }}, [IntPtr]::Zero)
foreach ($h in $hw) {{ $null = [AH.W]::PostMessage($h, 0x10, [IntPtr]::Zero, [IntPtr]::Zero) }}
exit $hw.Count"#
    )
}

/// Waits up to `secs` for every profile to be let go of.
fn wait_free(targets: &[Profile], secs: u64) -> bool {
    for _ in 0..secs {
        if !targets.iter().any(|p| held(&p.file)) {
            return true;
        }
        std::thread::sleep(Duration::from_secs(1));
    }
    !targets.iter().any(|p| held(&p.file))
}

fn record(j: &mut Journal, fix: &str, undo: Undo) -> Result<(), FixOutcome> {
    j.record(fix, undo).map(|_| ()).map_err(|e| Failed(format!("Could not save the undo record, so nothing was changed ({e}).")))
}

/// The confirm flow: Ok(true) = closed now (so reopen it afterwards), Ok(false) = nothing was open; Err = the outcome
/// (a question, the user's no, or it would not close). `agreed`: the user already said yes to a question that said the
/// browser closes (`confirm_allow_site_media`); it is closed without asking, never by force.
fn close(answers: &HashMap<String, String>, sid: &str, open: &[String], exes: &[&str], targets: &[Profile], agreed: bool) -> Result<bool, FixOutcome> {
    if open.is_empty() {
        return Ok(false);
    }
    let list = and(open);
    if !for_requester(sid, crate::run_user().as_deref()) {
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
        if c_no(answers, kind) {
            let _ = crate::take_question(kind);
            return Err(Skipped(format!("You chose to keep {list} open.")));
        }
    }
    if crate::approved(answers.get(FORCE), FORCE, &force) {
        let names = exes.iter().map(|e| q(e.trim_end_matches(".exe"))).collect::<Vec<_>>().join(",");
        let _ = ps(&format!(
            r#"Get-Process -Name {names} -IncludeUserName -EA SilentlyContinue | ? {{ $_.UserName -and $(try {{ ([Security.Principal.NTAccount]$_.UserName).Translate([Security.Principal.SecurityIdentifier]).Value -eq {} }} catch {{ $false }}) }} | Stop-Process -Force -EA SilentlyContinue"#,
            q(sid)
        ));
    } else if agreed || crate::approved(answers.get(CLOSE), CLOSE, &ask) {
        if user_code(&close_script(exes)).is_none() {
            return Err(Failed(format!("Could not ask {list} to close, so nothing was changed.")));
        }
        if !wait_free(targets, 20) {
            if agreed {
                return Err(Failed(format!("{list} did not close, so nothing was changed. Close it yourself, then ask Autoheal again.")));
            }
            crate::ask(FORCE, &force);
            return Err(NeedsUser(NeedsUser { router: None, kind: FORCE.into(), options: vec![], ssid: None, query: None, prompt: force }));
        }
    } else {
        crate::ask(CLOSE, &ask);
        return Err(NeedsUser(NeedsUser { router: None, kind: CLOSE.into(), options: vec![], ssid: None, query: None, prompt: ask }));
    }
    if wait_free(targets, 15) { Ok(true) } else { Err(Failed(format!("{list} is still running, so nothing was changed."))) }
}

fn c_no(answers: &HashMap<String, String>, kind: &str) -> bool {
    answers.get(kind).is_some_and(|a| !crate::is_yes(a))
}

/// Opens the closed browsers again as the user (not elevated) with their last session: Chromium's
/// `--restore-last-session` (chrome_switches.h), Firefox's documented `browser.sessionstore.resume_session_once`.
fn reopen(paths: &HashMap<String, String>, targets: &[Profile]) {
    for p in targets.iter().filter(|p| p.prefs_js.is_some() && paths.contains_key(&p.exe)) {
        if let Some(js) = &p.prefs_js
            && let Ok(t) = std::fs::read_to_string(js)
        {
            let _ = std::fs::write(js, format!("{}\nuser_pref(\"browser.sessionstore.resume_session_once\", true);\n", t.trim_end()));
        }
    }
    for (exe, path) in paths {
        let args = if exe == "firefox.exe" { String::new() } else { " -ArgumentList '--restore-last-session'".into() };
        let _ = ps(&unelevated(&as_user(&format!("Start-Process -FilePath {}{args}", q(path)))));
    }
}

/// `as_user` with the user's normal (not elevated) rights: a browser must never run as administrator.
fn unelevated(script: &str) -> String {
    script.replace("$d.Principal.RunLevel = 1", "$d.Principal.RunLevel = 0")
}

/// The fix: removes `m`'s blocks found now (call sites, or `only_host`, in every browser or the one named
/// `only_browser`), closing open browsers after the user's yes, and opens them again. Journals each file's old values.
pub fn unblock(answers: &HashMap<String, String>, j: &mut Journal, m: Media, fix: &str, only_browser: Option<&str>, only_host: Option<&str>) -> FixOutcome {
    let v = read(m);
    let Some(sid) = v["sid"].as_str().filter(|s| valid_sid(s)).map(String::from) else {
        return Skipped("Nobody is signed in to Windows, so the browsers were left alone.".into());
    };
    let wanted = |p: &Profile| only_browser.is_none_or(|b| p.browser.to_lowercase().contains(&b.to_lowercase()) || p.exe.eq_ignore_ascii_case(b));
    let targets: Vec<Profile> = check_of(&v, m, only_host).blocked.into_iter().filter(wanted).collect();
    if targets.is_empty() {
        return Skipped(m.none_blocked().into());
    }
    let mut names: Vec<String> = vec![];
    let mut exes: Vec<&str> = vec![];
    let mut open: Vec<String> = vec![];
    for p in &targets {
        if !names.contains(&p.browser) {
            names.push(p.browser.clone());
        }
        if held(&p.file) && !open.contains(&p.browser) {
            open.push(p.browser.clone());
            if !exes.contains(&p.exe.as_str()) {
                exes.push(&p.exe);
            }
        }
    }
    let paths = if open.is_empty() { HashMap::new() } else { running(&sid, &exes) };
    let closed = match close(answers, &sid, &open, &exes, &targets, false) {
        Ok(c) => c,
        Err(outcome) => return outcome,
    };
    for p in &targets {
        if held(&p.file) {
            return Failed(format!("{} was opened again, so it was left as it was.", p.browser));
        }
        let saved = match browsers::saved(p, m) {
            Ok(s) => s,
            Err(e) => return Failed(format!("{}'s settings could not be read safely ({e}), so they were left alone.", p.browser)),
        };
        if let Err(e) = record(j, fix, Undo::Browser { exe: p.exe.clone(), saved: saved.clone() }) {
            return e;
        }
        if let Err(e) = browsers::unblock(&saved) {
            return Failed(format!("Changing {}'s settings failed: {e}", p.browser));
        }
    }
    if closed {
        reopen(&paths, &targets);
    }
    let mut sites: Vec<String> = targets.iter().flat_map(|p| p.sites.iter().map(|b| b.site.clone())).collect();
    sites.dedup();
    Applied(m.unblocked(&and(&sites), &and(&names)))
}

/// The explicit Allow the user said yes to (`confirm_allow_site_media`): `kinds` for `hosts` in every profile of
/// `browser`, each file's old values journaled first. An open browser is closed only when the question said so
/// (`agreed`); otherwise the outcome is that question, now saying the browser closes. Opened again afterwards.
pub fn allow(j: &mut Journal, browser: &str, hosts: &[String], kinds: &[Media], agreed: bool) -> FixOutcome {
    let first = kinds.first().copied().unwrap_or(Media::Mic); // callers pass at least one
    let v = read(first);
    let Some(sid) = v["sid"].as_str().filter(|s| valid_sid(s)).map(String::from) else {
        return Skipped("Nobody is signed in to Windows, so the browsers were left alone.".into());
    };
    let b = browser.to_lowercase();
    let targets: Vec<Profile> = profiles(&v, first, Some("*")).into_iter().filter(|p| p.browser.to_lowercase() == b || p.exe.eq_ignore_ascii_case(browser)).collect();
    let Some(name) = targets.first().map(|p| p.browser.clone()) else {
        return Skipped(format!("{browser} was not found on this computer, so nothing was changed."));
    };
    let sites = and(hosts);
    let open = targets.iter().any(|p| held(&p.file));
    if open && !agreed {
        return NeedsUser(NeedsUser { router: None, kind: "confirm_allow_site_media".into(), options: vec![], ssid: None, query: None, prompt: Media::allow_question(kinds, &sites, &name, true) });
    }
    let exes = [targets[0].exe.as_str()];
    let paths = if open { running(&sid, &exes) } else { HashMap::new() };
    let closed = match close(&HashMap::new(), &sid, if open { std::slice::from_ref(&name) } else { &[] }, &exes, &targets, true) {
        Ok(c) => c,
        Err(outcome) => return outcome,
    };
    for p in &targets {
        if held(&p.file) {
            return Failed(format!("{} was opened again, so it was left as it was.", p.browser));
        }
        for &m in kinds {
            let saved = match browsers::allow_saved(p, m, hosts) {
                Ok(s) => s,
                Err(e) => return Failed(format!("{}'s settings could not be read safely ({e}), so they were left alone.", p.browser)),
            };
            if let Err(e) = record(j, "allow_site_media", Undo::Browser { exe: p.exe.clone(), saved: saved.clone() }) {
                return e;
            }
            if let Err(e) = browsers::allow(&saved) {
                return Failed(format!("Changing {}'s settings failed: {e}", p.browser));
            }
        }
    }
    if closed {
        reopen(&paths, &targets);
    }
    Applied(Media::allowed(kinds, &sites, &name))
}

/// Read-only summary for the AI agent: per device, what each browser blocks (any site, not only call sites), its
/// browser-wide default and policies, which browsers are open now, and which call apps (`call_apps`, desktop apps the
/// user has open: a call there needs no browser permission).
pub fn summary() -> Value {
    let mut out = json!({});
    let mut sid = None;
    for (k, m) in [("microphone", Media::Mic), ("camera", Media::Camera)] {
        let v = read(m);
        sid = sid.or_else(|| v["sid"].as_str().filter(|s| valid_sid(s)).map(String::from));
        let all = profiles(&v, m, Some("*"));
        let mut open: Vec<String> = all.iter().filter(|p| held(&p.file)).map(|p| p.browser.clone()).collect();
        open.dedup();
        let c = browsers::check(all, &v["policies"], &v["used"], m);
        let blocked: Vec<Value> = c
            .blocked
            .iter()
            .map(|p| json!({"browser": p.browser, "profile": p.profile, "blocks_all_sites": p.all_sites, "blocked_sites": p.sites.iter().map(|b| &b.site).collect::<Vec<_>>(), "open": held(&p.file)}))
            .collect();
        out[k] = json!({"browsers_found": c.browsers, "blocked": blocked, "policy_blocks": c.policy, "recent_use": v["used"], "open": open});
    }
    let exes: Vec<&str> = browsers::CALL_APPS.iter().flat_map(|a| a.windows.iter().copied()).collect();
    let procs: Vec<String> = sid.map(|s| running(&s, &exes).into_keys().collect()).unwrap_or_default();
    out["call_apps"] = json!(browsers::call_apps_in(&procs, |a| a.windows));
    out
}
