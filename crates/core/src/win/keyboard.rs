//! Category "keyboard": keyboard and accessibility toggles. Sticky Keys, Filter Keys, Toggle Keys, Mouse Keys and high
//! contrast (SystemParametersInfo, per user: read from the values they persist in the signed-in user's hive, so this
//! works as SYSTEM; switched in the user's session), Narrator and Magnifier (their processes), and the input language
//! of the foreground window vs the user's first keyboard layout (read in the user's session).
//!
//! Someone may need an accessibility feature: a feature is only switched off without asking when it went on recently
//! (its settings key was written within winlogic::RECENT_DAYS, or the screen reader was started that recently and is
//! not set to start at sign-in). Anything older needs a yes to `confirm_accessibility_off`, and the quick check only
//! flags the recent ones.

use super::categories::Part;
use super::fixes::{as_user, signed_in, user_code};
use super::slow::{for_requester, valid_sid};
use super::{Ctx, ps_json};
use crate::engine::{Fix, FixOutcome, Probe};
use crate::journal::{Journal, Undo};
use crate::winlogic::{self, OnFeature};
use crate::{Finding, Layer, NeedsUser};
use FixOutcome::*;
use serde_json::{Value, json};
use windows::Win32::Foundation::FILETIME;
use windows::Win32::System::Registry::{HKEY, HKEY_USERS, KEY_READ, RegCloseKey, RegOpenKeyExW, RegQueryInfoKeyW};
use windows::core::HSTRING;

pub const RULES: &str = include_str!("../../../../rules/keyboard.toml");

pub const PROBES: &[Probe<Ctx>] = &[
    Probe { name: "accessibility_recent", description: "Checking for keyboard and screen helpers switched on by accident", run: recent },
    Probe { name: "keyboard_layout", description: "Checking the keyboard language", run: layout },
    Probe { name: "accessibility", description: "Checking keyboard and screen helpers (Sticky Keys, Narrator, ...)", run: all },
];

/// Quick check: helpers that went on recently (the layout probe needs the user's session: seconds; long-standing
/// helpers may be needed on purpose).
pub fn quick_parts() -> Vec<Part> {
    vec![("state", state_script(), false)]
}

pub fn quick_of(c: &mut Ctx, v: &Value) -> Vec<Finding> {
    recent_of(c, state_of(v["state"].clone()))
}

pub const FIXES: &[Fix<Ctx>] = &[
    Fix { name: "reset_accessibility_toggle", description: "Switch off Sticky Keys, Filter Keys, Narrator and similar helpers that are on (asks first unless they just went on)", run: reset },
    Fix { name: "switch_keyboard_layout", description: "Switch the keyboard back to the user's usual language", run: switch_layout },
];

/// The console user's SID, accessibility flags, Narrator/Magnifier processes and the ATs set to start at sign-in.
fn state_script() -> String {
    let keys = winlogic::TOGGLES.iter().map(|(id, key, _)| format!("{id}='{key}'")).collect::<Vec<_>>().join("; ");
    format!(
        r#"$sid = $null; $u = (Get-CimInstance Win32_ComputerSystem).UserName
if ($u) {{ $sid = ([Security.Principal.NTAccount]$u).Translate([Security.Principal.SecurityIdentifier]).Value }}
if (-not $sid) {{ return @{{sid=$null}} }}
$t = @{{}}; $k = @{{{keys}}}
foreach ($id in $k.Keys) {{ $t[$id] = @{{flags="$((Get-ItemProperty "Registry::HKU\$sid\Control Panel\Accessibility\$($k[$id])" -EA SilentlyContinue).Flags)"}} }}
$cfg = "$((Get-ItemProperty "Registry::HKU\$sid\Software\Microsoft\Windows NT\CurrentVersion\Accessibility" -EA SilentlyContinue).Configuration)".ToLower()
function At($name, $tag) {{ $p = Get-Process $name -EA SilentlyContinue | ? SessionId -ne 0 | select -First 1
  if ($p) {{ @{{start=([DateTimeOffset]$p.StartTime).ToUnixTimeSeconds(); at_signin=$cfg.Contains($tag)}} }} }}
@{{sid=$sid; toggles=$t; narrator=At Narrator 'narrator'; magnifier=At Magnify 'magnifier'; preload="$((Get-ItemProperty "Registry::HKU\$sid\Keyboard Layout\Preload" -EA SilentlyContinue).'1')"}}"#
    )
}

/// Last time a key under HKEY_USERS was written (RegQueryInfoKey), unix seconds.
fn key_written(path: &str) -> Option<i64> {
    unsafe {
        let mut k = HKEY::default();
        if RegOpenKeyExW(HKEY_USERS, &HSTRING::from(path), None, KEY_READ, &mut k).is_err() {
            return None;
        }
        let mut ft = FILETIME::default();
        let r = RegQueryInfoKeyW(k, None, None, None, None, None, None, None, None, None, None, Some(&mut ft));
        let _ = RegCloseKey(k);
        r.is_ok().then(|| ((((ft.dwHighDateTime as u64) << 32 | ft.dwLowDateTime as u64) / 10_000_000) as i64) - 11_644_473_600)
    }
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// State with each toggle's key write time filled in, and the features that are on.
fn state() -> (Value, Vec<OnFeature>) {
    state_of(ps_json(&state_script()).unwrap_or_default())
}

fn state_of(mut v: Value) -> (Value, Vec<OnFeature>) {
    if let Some(sid) = v["sid"].as_str().filter(|s| valid_sid(s)).map(String::from) {
        for (id, key, _) in winlogic::TOGGLES {
            // Only into a toggle PowerShell read (an object): indexing into any other shape would panic.
            if let Some(t) = v.get_mut("toggles").and_then(|t| t.get_mut(id)).and_then(Value::as_object_mut) {
                t.insert("changed".into(), json!(key_written(&format!(r"{sid}\Control Panel\Accessibility\{key}"))));
            }
        }
    }
    let on = winlogic::features_on(&v, now());
    (v, on)
}

fn evidence(v: &Value, on: &[OnFeature]) -> Value {
    json!({"sid": v["sid"], "on": on.iter().map(|f| json!({"id": f.id, "name": f.name, "recent": f.recent})).collect::<Vec<_>>()})
}

fn recent(c: &mut Ctx) -> Vec<Finding> {
    recent_of(c, state())
}

fn recent_of(c: &mut Ctx, (v, on): (Value, Vec<OnFeature>)) -> Vec<Finding> {
    let on: Vec<OnFeature> = on.into_iter().filter(|f| f.recent).collect();
    c.bad = evidence(&v, &on);
    if on.is_empty() {
        vec![Finding::ok("keyboard.no_recent_helper", Layer::Local, "No keyboard or screen helper was switched on recently.", c.bad.clone())]
    } else {
        vec![Finding::bad("keyboard.accessibility_recent", Layer::Local, &format!("{} went on recently.", winlogic::names(&on)), c.bad.clone())]
    }
}

fn all(c: &mut Ctx) -> Vec<Finding> {
    let (v, on) = state();
    c.bad = evidence(&v, &on);
    if on.is_empty() {
        vec![Finding::ok("keyboard.helpers_off", Layer::Local, "Sticky Keys, Filter Keys, Narrator and the other helpers are off.", c.bad.clone())]
    } else {
        vec![Finding::bad("keyboard.accessibility_on", Layer::Local, &format!("{} is switched on.", winlogic::names(&on)), c.bad.clone())]
    }
}

const LAYOUT_API: &str = r#"Add-Type -Namespace AhK -Name U -MemberDefinition '[DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
[DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, IntPtr p);
[DllImport("user32.dll")] public static extern IntPtr GetKeyboardLayout(uint t);
[DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr LoadKeyboardLayoutW(string klid, uint f);
[DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr h, uint m, IntPtr w, IntPtr l);'
"#;

/// The foreground window's keyboard layout (HKL, low 32 bits), read in the user's session.
fn foreground_hkl() -> Option<u32> {
    let code = user_code(&format!(
        "{LAYOUT_API}$h = [AhK.U]::GetKeyboardLayout([AhK.U]::GetWindowThreadProcessId([AhK.U]::GetForegroundWindow(), [IntPtr]::Zero)).ToInt64() -band 0xFFFFFFFFL\nexit [BitConverter]::ToInt32([BitConverter]::GetBytes([uint32]$h), 0)"
    ))?;
    // Task errors are small HRESULT-like values; a layout handle always has a language id in its low word.
    u32::try_from(code).ok().filter(|h| *h > 0xffff && *h & 0xffff != 0)
}

fn layout(c: &mut Ctx) -> Vec<Finding> {
    let klid = ps_json(&state_script()).unwrap_or_default()["preload"].as_str().unwrap_or("").to_string();
    let hkl = if klid.is_empty() { None } else { foreground_hkl() };
    c.bad = json!({"usual": klid, "active": hkl.map(|h| format!("{h:08x}"))});
    match hkl {
        Some(h) if winlogic::wrong_layout(h, &klid) => vec![Finding::bad("keyboard.wrong_layout", Layer::Local, "The keyboard is set to a different language than usual.", c.bad.clone())],
        _ => vec![Finding::ok("keyboard.layout", Layer::Local, "The keyboard uses its usual language.", c.bad.clone())],
    }
}

/// SPI_GET* action and struct size in DWORDs of each toggle (STICKYKEYS 8 bytes, FILTERKEYS 24, TOGGLEKEYS 8,
/// MOUSEKEYS 28, HIGHCONTRASTW 16 on 64-bit); SPI_SET* = GET + 1, the ON bit is 0x1 in every one.
fn spi(id: &str) -> Option<(u32, u32)> {
    Some(match id {
        "sticky_keys" => (0x3A, 2),
        "filter_keys" => (0x32, 6),
        "toggle_keys" => (0x34, 2),
        "mouse_keys" => (0x36, 7),
        "high_contrast" => (0x42, 4),
        _ => return None,
    })
}

/// Script for the user's session that switches the given features on or off (SPIF_UPDATEINIFILE | SPIF_SENDCHANGE).
fn switch_script(ids: &[String], on: bool) -> String {
    let mut s = String::from(
        "Add-Type -Namespace AhA -Name U -MemberDefinition '[DllImport(\"user32.dll\")] public static extern bool SystemParametersInfoW(uint a, uint p, [In, Out] uint[] v, uint w);'\n\
         function Spi($get, $n, $on) { $v = New-Object UInt32[] $n; $v[0] = 4 * $n\n\
           if (-not [AhA.U]::SystemParametersInfoW($get, 4 * $n, $v, 0)) { exit 2 }\n\
           $v[1] = [uint32]$(if ($on) { $v[1] -bor 1 } else { $v[1] -band 4294967294 })\n\
           if (-not [AhA.U]::SystemParametersInfoW($get + 1, 4 * $n, $v, 3)) { exit 3 } }\n",
    );
    for id in ids {
        match (id.as_str(), spi(id)) {
            (_, Some((get, n))) => s.push_str(&format!("Spi {get} {n} ${on}\n")),
            ("narrator", _) if on => s.push_str("Start-Process \"$env:SystemRoot\\System32\\Narrator.exe\"\n"),
            ("magnifier", _) if on => s.push_str("Start-Process \"$env:SystemRoot\\System32\\Magnify.exe\"\n"),
            ("narrator", _) => s.push_str("Get-Process Narrator -EA SilentlyContinue | Stop-Process -Force\n"),
            ("magnifier", _) => s.push_str("Get-Process Magnify -EA SilentlyContinue | Stop-Process -Force\n"),
            _ => {}
        }
    }
    s + "exit 0"
}

fn record(j: &mut Journal, fix: &str, undo: Undo) -> Result<(), FixOutcome> {
    j.record(fix, undo).map(|_| ()).map_err(|e| Failed(format!("Could not save the undo record, so nothing was changed ({e}).")))
}

/// Also the AI agent's `reset_accessibility_toggle`.
fn reset(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let on: Vec<OnFeature> = c.bad["on"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|f| OnFeature { id: f["id"].as_str().unwrap_or("").into(), name: f["name"].as_str().unwrap_or("").into(), recent: f["recent"] == true })
        .collect();
    if on.is_empty() {
        return Skipped("No keyboard or screen helper is switched on.".into());
    }
    let names = winlogic::names(&on);
    let Some(sid) = c.bad["sid"].as_str().filter(|s| valid_sid(s)).map(String::from) else {
        return Skipped("Nobody is signed in to Windows.".into());
    };
    if !for_requester(&sid, crate::run_user().as_deref()) || !signed_in() {
        return Skipped(format!("{names} belongs to the person signed in at this computer; only they can switch it off."));
    }
    if on.iter().any(|f| !f.recent) {
        const KIND: &str = "confirm_accessibility_off";
        // Whole sentences, not grammar pieces: each one is translated as it is (i18n.rs).
        let prompt = if on.len() > 1 {
            format!("{names} are switched on. Switch them off? If you use them on purpose, choose No.")
        } else {
            format!("{names} is switched on. Switch it off? If you use it on purpose, choose No.")
        };
        let question = format!("{sid} {prompt}");
        if c.answers.get(KIND).is_some_and(|a| !crate::is_yes(a)) {
            let _ = crate::take_question(KIND);
            return Skipped(format!("You chose to keep {names} on."));
        }
        if !crate::approved(c.answers.get(KIND), KIND, &question) {
            crate::ask(KIND, &question);
            return NeedsUser(NeedsUser { router: None, kind: KIND.into(), options: vec![], ssid: None, query: None, prompt });
        }
    }
    let ids: Vec<String> = on.iter().map(|f| f.id.clone()).collect();
    if let Err(e) = record(j, "reset_accessibility_toggle", Undo::Ps { script: as_user(&switch_script(&ids, true)) }) {
        return e;
    }
    match user_code(&switch_script(&ids, false)) {
        Some(0) => {}
        other => return Failed(format!("Switching {names} off failed (helper result {other:?}).")),
    }
    std::thread::sleep(std::time::Duration::from_secs(2));
    let left = state().1;
    if on.iter().any(|f| left.iter().any(|l| l.id == f.id)) {
        return Failed(format!("Tried to switch {names} off, but Windows still has it on."));
    }
    Applied(format!("Switched {names} off."))
}

fn post_layout(target: &str) -> String {
    format!("{LAYOUT_API}$k = {target}\nif (-not [AhK.U]::PostMessageW([AhK.U]::GetForegroundWindow(), 0x50, [IntPtr]::Zero, $k)) {{ exit 4 }}\nStart-Sleep 1\nexit 0")
}

fn switch_layout(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let (Some(usual), Some(active)) = (c.bad["usual"].as_str().map(String::from), c.bad["active"].as_str().map(String::from)) else {
        return Skipped("The keyboard language is unknown (nobody signed in?).".into());
    };
    if !usual.chars().all(|ch| ch.is_ascii_hexdigit()) || !active.chars().all(|ch| ch.is_ascii_hexdigit()) {
        return Skipped("The keyboard layout ids look wrong, so nothing was changed.".into());
    }
    // WM_INPUTLANGCHANGEREQUEST (0x50) to the foreground window; the old HKL is put back the same way.
    if let Err(e) = record(j, "switch_keyboard_layout", Undo::Ps { script: as_user(&post_layout(&format!("[IntPtr]0x{active}L"))) }) {
        return e;
    }
    // KLF_ACTIVATE = 1
    if user_code(&post_layout(&format!("[AhK.U]::LoadKeyboardLayoutW('{usual}', 1)"))) != Some(0) {
        return Failed("Switching the keyboard language failed.".into());
    }
    match foreground_hkl() {
        Some(h) if !winlogic::wrong_layout(h, &usual) => Applied("Switched the keyboard back to its usual language.".into()),
        _ => Failed("Tried to switch the keyboard language back, but it did not change.".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The state in every shape PowerShell 5.1 gives it: nobody signed in, nothing read ({} or null), "no Narrator"
    /// as {} (45d7f59), and a Narrator that just started.
    #[test]
    fn quick_takes_every_powershell_shape() {
        let mut c = Ctx::new(None, Default::default());
        for nothing in [json!({}), Value::Null, json!([])] {
            assert!(quick_of(&mut c, &winlogic::ps_clean(json!({"state": nothing})))[0].ok);
            let v = winlogic::ps_clean(json!({"state": {"sid": "S-1-5-21-1", "toggles": nothing, "narrator": nothing, "magnifier": nothing}}));
            assert!(quick_of(&mut c, &v)[0].ok);
        }
        let v = json!({"state": {"sid": "S-1-5-21-1", "toggles": {}, "narrator": {"start": now() - 60, "at_signin": false}, "magnifier": {}}});
        assert_eq!(quick_of(&mut c, &winlogic::ps_clean(v))[0].id, "keyboard.accessibility_recent");
    }

    #[test]
    fn switch_script_covers_each_feature() {
        let ids: Vec<String> = ["sticky_keys", "high_contrast", "narrator"].iter().map(|s| s.to_string()).collect();
        let off = super::switch_script(&ids, false);
        assert!(off.contains("Spi 58 2 $false") && off.contains("Spi 66 4 $false") && off.contains("Stop-Process"));
        assert!(super::switch_script(&ids, true).contains("Narrator.exe"));
    }
}
