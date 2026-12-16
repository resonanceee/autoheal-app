//! Decisions of the Windows categories driver, camera, display, keyboard, battery and printer, kept apart from the Windows calls
//! so they compile, and their unit tests run, on any OS. The probes in `win/` gather the facts; these functions judge them.

use serde::{Deserialize, Serialize};
use serde_json::Value;

const DAY: i64 = 86_400;
/// "Recently": a driver changed, or an accessibility feature switched on, within this many days.
pub const RECENT_DAYS: i64 = 3;
/// Driver changes this recent are suspects when a device now has a problem.
pub const DRIVER_RECENT_DAYS: i64 = 14;

// ---------- quick check ----------

/// One PowerShell script that runs several read-only probe scripts and emits `{key: output}` (one process start
/// instead of one per probe: the quick check's budget). `list` parts are always arrays (ConvertTo-Json would unroll a
/// one-element one); each script runs in its own scope, so their helper functions and variables can't collide, and a
/// part that fails is null (a list part: what it emitted before failing) without taking the other parts with it.
pub fn batch_script(parts: &[(&str, &str, bool)]) -> String {
    let body: Vec<String> = parts
        .iter()
        .map(|(k, s, list)| if *list { format!("{k}=@(& {{ try {{\n{s}\n}} catch {{}} }})") } else { format!("{k}=(& {{ try {{\n{s}\n}} catch {{ $null }} }})") })
        .collect();
    format!("@{{\n{}\n}}", body.join("\n"))
}

/// The quick-check round: every category's `batch_script` in one PowerShell process (one start instead of one per
/// category), each in its own runspace of a pool so they run side by side. Each category gets `budget_ms` from the
/// start; one that isn't done by then is left running and reported as `timeout` (the process exits without waiting
/// for it). Prints `{<category>: {ms, at, v} | {at, timeout: true} | {at, error}, _round: {started, open, end}}`: `ms`
/// its own run time, `at` when the round had it, `v` its output (`ConvertTo-Json`, null when it printed nothing);
/// `_round` the ms from the process start to the script's, the pool's start, and the categories' total.
pub fn round_script(categories: &[(&str, String)], budget_ms: u64) -> String {
    let scripts: Vec<String> = categories.iter().map(|(c, s)| format!("{}={}", crate::q(c), crate::q(s))).collect();
    format!(
        r#"$started = [int]((Get-Date) - (Get-Process -Id $PID).StartTime).TotalMilliseconds
$scripts = [ordered]@{{
{}
}}
$open = [Diagnostics.Stopwatch]::StartNew()
$pool = [runspacefactory]::CreateRunspacePool(1, {n})
$pool.ApartmentState = 'STA'
$pool.Open()
$open = $open.ElapsedMilliseconds
$clock = [Diagnostics.Stopwatch]::StartNew()
$jobs = [ordered]@{{}}
foreach ($c in $scripts.Keys) {{
  $p = [powershell]::Create(); $p.RunspacePool = $pool
  [void]$p.AddScript("`$ErrorActionPreference='Stop';`$ProgressPreference='SilentlyContinue'`n`$sw = [Diagnostics.Stopwatch]::StartNew()`n`$j = & {{`n" + $scripts[$c] + "`n}} | ConvertTo-Json -Depth 6 -Compress`n@{{ms=`$sw.ElapsedMilliseconds; json=`$j}}")
  $jobs[$c] = @{{p=$p; h=$p.BeginInvoke()}}
}}
$parts = foreach ($c in $jobs.Keys) {{
  $j = $jobs[$c]
  $done = $j.h.AsyncWaitHandle.WaitOne([int][math]::Max(0, {budget_ms} - $clock.ElapsedMilliseconds))
  $at = $clock.ElapsedMilliseconds
  if (-not $done) {{ '"' + $c + '":{{"at":' + $at + ',"timeout":true}}'; continue }}
  try {{
    $o = @($j.p.EndInvoke($j.h)) | select -Last 1
    $v = if ($o.json) {{ "$($o.json)" }} else {{ 'null' }}
    '"' + $c + '":{{"ms":' + $o.ms + ',"at":' + $at + ',"v":' + $v + '}}'
  }} catch {{ '"' + $c + '":{{"at":' + $at + ',"error":' + (ConvertTo-Json "$_") + '}}' }}
}}
$parts = @($parts) + ('"_round":{{"started":' + $started + ',"open":' + $open + ',"end":' + $clock.ElapsedMilliseconds + '}}')
[Console]::Out.WriteLine('{{' + ($parts -join ',') + '}}')
[Console]::Out.Flush()
[Environment]::Exit(0)"#,
        scripts.join("\n"),
        n = categories.len().max(1),
    )
}

/// What a round (`round_script`) read for each category that finished: its batch output, cleaned (`ps_clean`).
/// Categories that timed out or failed are left out (their quick check reads on its own).
pub fn round_results(v: &Value) -> std::collections::HashMap<String, Value> {
    v.as_object().into_iter().flatten().filter_map(|(c, r)| Some((c.clone(), ps_clean(r.as_object()?.get("v")?.clone())))).collect()
}

/// PowerShell 5.1's ConvertTo-Json writes "no output" (AutomationNull: a hashtable value from a command or `$(...)`
/// that printed nothing, e.g. `@{k=(& {})}`) as `{}`, not null (PowerShell/PowerShell#9231, fixed only in 7). So every
/// empty object from PowerShell means nothing: it becomes null, at any depth. ps_json applies this to all its output.
pub fn ps_clean(v: Value) -> Value {
    match v {
        Value::Object(o) if o.is_empty() => Value::Null,
        Value::Object(o) => Value::Object(o.into_iter().map(|(k, v)| (k, ps_clean(v))).collect()),
        Value::Array(a) => Value::Array(a.into_iter().map(ps_clean).collect()),
        v => v,
    }
}

/// A PowerShell value meant as a list, whatever shape ConvertTo-Json gave it: an array; null (nothing, or `{}`
/// before ps_clean) = none; one object or value = a one-element list (a pipeline of one isn't an array); 5.1's
/// `{"value": [...], "Count": n}` (an array wrapped in a PSObject) = its items.
pub fn ps_items(v: &Value) -> Vec<Value> {
    match v {
        Value::Array(a) => a.clone(),
        Value::Null => vec![],
        Value::Object(o) if o.is_empty() => vec![],
        Value::Object(o) if o.len() == 2 && o.contains_key("Count") && o.get("value").is_some_and(Value::is_array) => o["value"].as_array().cloned().unwrap_or_default(),
        v => vec![v.clone()],
    }
}

/// PowerShell helpers for leftovers of uninstalled programs (issue #52: an uninstalled Kaspersky and PowerDVD were
/// reported as installed). `gone $cmd $prof`: true only when the program a command line, path or shortcut target
/// starts is a full local path that is not there; `$prof` is the profile folder its user's %APPDATA% and the like
/// stand for (SYSTEM's own would point elsewhere). Anything it can't tell (a bare name, a URI, a share) is not gone.
/// `lnkgone $file`: a shortcut whose target is gone. `left $e`: an Uninstall entry whose InstallLocation is gone, or
/// without one, whose icon and uninstaller (not msiexec) are all gone. A path Test-Path can't read counts as there.
pub const GONE: &str = r#"function there($p) { try { Test-Path -LiteralPath $p } catch { $true } }
function gone($c, $prof) {
  $c = "$c".Trim(); if (!$c) { return $false }
  if ($prof) { $c = $c -replace '(?i)%USERPROFILE%', $prof -replace '(?i)%APPDATA%', "$prof\AppData\Roaming" -replace '(?i)%LOCALAPPDATA%', "$prof\AppData\Local" }
  if ($c -match '(?i)%(USERPROFILE|APPDATA|LOCALAPPDATA|TEMP|TMP|HOMEPATH)%') { return $false }
  $c = [Environment]::ExpandEnvironmentVariables($c)
  $p = if ($c -match '^"([^"]+)"') { $matches[1] } elseif ($c -match '^(.+?\.(exe|com|bat|cmd|ico|dll|lnk|msc|vbs|ps1))(\s|,|$)') { $matches[1] } elseif ($c -notmatch '\s') { $c } else { return $false }
  $p = $p.Trim()
  ($p -match '^[a-z]:\\') -and ($p -notmatch '%|\\systemprofile\\') -and -not (there $p) -and -not (there $c)
}
function lnkgone($f) {
  if ($f -notlike '*.lnk') { return $false }
  $t = try { (New-Object -ComObject WScript.Shell).CreateShortcut($f).TargetPath } catch { '' }
  if ($t) { gone "`"$t`"" $null } else { $false }
}
function left($e) {
  $l = "$($e.InstallLocation)".Trim().Trim('"')
  if ($l -match '^[a-z]:\\') { return -not (there $l) }
  $f = @(("$($e.DisplayIcon)" -replace ',\s*-?\d+$', ''), "$($e.UninstallString)") | ? { $_ -and $_ -notmatch '(?i)msiexec' }
  @($f).Count -gt 0 -and @($f | ? { -not (gone $_ $null) }).Count -eq 0
}"#;

/// The entries of a PowerShell list that are not leftovers (`gone`: their program file is missing, `GONE`).
pub fn present(v: &Value) -> Vec<Value> {
    ps_items(v).into_iter().filter(|a| a["gone"] != true).collect()
}

// ---------- driver ----------

/// A device of a kind the engine knows (audio, bluetooth, touchpad, camera, display, wifi) as the driver probe reads it.
#[derive(Deserialize, Debug, Clone, Default)]
pub struct Dev {
    pub id: String,
    #[serde(default)]
    pub name: String,
    pub kind: String,
    #[serde(default)]
    pub problem: i64,
    #[serde(default)]
    pub inf: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub provider: String,
    /// DEVPKEY_Device_InstallDate (changes with every driver update), unix seconds.
    #[serde(default)]
    pub installed: Option<i64>,
    /// DEVPKEY_Device_FirstInstallDate (never changes), unix seconds.
    #[serde(default)]
    pub first: Option<i64>,
}

impl Dev {
    /// Its driver was replaced (not the first install) within `days`.
    pub fn changed_within(&self, now: i64, days: i64) -> bool {
        match (self.installed, self.first) {
            (Some(i), Some(f)) => i > f + 60 && now - i <= days * DAY,
            _ => false,
        }
    }
}

/// A driver in the driver store that Windows lists as compatible with a device (SetupDiBuildDriverInfoList).
#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    /// INF file name as installed (`oem12.inf`, `hdaudio.inf`), lower case.
    pub inf: String,
    pub version: String,
    pub provider: String,
    pub description: String,
}

/// DriverVer "a.b.c.d" as a comparable tuple; missing parts are 0.
pub fn version_key(v: &str) -> [u64; 4] {
    let mut k = [0; 4];
    for (i, p) in v.split('.').take(4).enumerate() {
        k[i] = p.trim().parse().unwrap_or(0);
    }
    k
}

/// SP_DRVINFO_DATA.DriverVersion (four 16-bit parts, major first) as "a.b.c.d".
pub fn version_str(v: u64) -> String {
    format!("{}.{}.{}.{}", v >> 48, (v >> 32) & 0xffff, (v >> 16) & 0xffff, v & 0xffff)
}

/// The previous version of the installed driver: same provider (versions of different makers don't compare), lower
/// version, newest of those. None when the driver store holds no older one.
pub fn previous<'a>(cands: &'a [Candidate], cur: &Dev) -> Option<&'a Candidate> {
    let now = version_key(&cur.version);
    cands
        .iter()
        .filter(|c| c.provider.eq_ignore_ascii_case(&cur.provider) && version_key(&c.version) < now)
        .max_by_key(|c| version_key(&c.version))
}

/// Windows' generic fallback drivers: "Microsoft Basic Display Adapter" and "High Definition Audio Device". Bound while
/// the maker's driver sits in the driver store, the device works badly (no brightness, no proper resolution, no mic
/// array). Other inbox drivers (usbvideo, the touchpad's HID drivers) are the normal driver and never "generic".
pub const GENERIC_INFS: [&str; 3] = ["display.inf", "basicdisplay.inf", "hdaudio.inf"];

pub fn is_generic(d: &Dev) -> bool {
    matches!(d.kind.as_str(), "display" | "audio") && GENERIC_INFS.contains(&d.inf.to_ascii_lowercase().as_str())
}

/// The maker's driver for a device that runs on a generic one: a third-party package (oemNN.inf), newest version.
pub fn vendor_driver(cands: &[Candidate]) -> Option<&Candidate> {
    cands.iter().filter(|c| c.inf.starts_with("oem")).max_by_key(|c| version_key(&c.version))
}

/// CM_PROB_DISABLED: switched off in Device Manager. Not a driver fault, and often the user's choice.
pub const DISABLED: i64 = 22;

/// Root cause of the device problems, with the devices it is about. WiFi problems belong to the internet repair. A
/// device switched off in Device Manager is no driver problem (`disabled`), except WiFi (the internet repair's).
pub fn driver_problem(devs: &[Dev], now: i64) -> Option<(&'static str, Vec<Dev>)> {
    let bad: Vec<Dev> = devs.iter().filter(|d| d.problem != 0 && (d.problem != DISABLED || d.kind == "wifi")).cloned().collect();
    let (wifi, other): (Vec<Dev>, Vec<Dev>) = bad.into_iter().partition(|d| d.kind == "wifi");
    if other.is_empty() {
        return (!wifi.is_empty()).then_some(("driver.wifi_problem", wifi));
    }
    let recent: Vec<Dev> = other.iter().filter(|d| d.changed_within(now, DRIVER_RECENT_DAYS)).cloned().collect();
    Some(if recent.is_empty() { ("driver.problem", other) } else { ("driver.recent_broken", recent) })
}

/// A graphics card of its own (NVIDIA GeForce, AMD Radeon RX, Intel Arc A/B), not the processor's built-in graphics
/// ("AMD Radeon(TM) Graphics", "Intel(R) Arc(TM) Graphics"). NVIDIA by its PCI vendor id as well.
pub fn discrete_gpu(d: &Dev) -> bool {
    let n = d.name.to_lowercase().replace("(tm)", "").replace("(r)", "").replace(['™', '®'], "");
    // The text after `prefix` starts with a model number ("radeon rx 6800m"), not a word ("radeon rx vega 10").
    let model = |prefix: &str, letter: fn(&str) -> Option<&str>| n.match_indices(prefix).any(|(i, _)| letter(&n[i + prefix.len()..]).is_some_and(|s| s.starts_with(|c: char| c.is_ascii_digit())));
    let rx = model("radeon rx ", |s| Some(s));
    let pro = model("radeon pro ", |s| Some(s.strip_prefix('w').unwrap_or(s)));
    let arc = model("intel arc ", |s| s.strip_prefix(['a', 'b']));
    d.kind == "display" && (d.id.to_ascii_uppercase().contains("VEN_10DE") || n.contains("nvidia") || rx || pro || arc)
}

/// Devices switched off in Device Manager that Autoheal may switch back on: never network ones (the internet repair
/// owns WiFi; Ethernet may carry the only connection). Graphics cards of their own first.
pub fn disabled(devs: &[Dev]) -> Vec<Dev> {
    let mut v: Vec<Dev> = devs.iter().filter(|d| d.problem == DISABLED && !matches!(d.kind.as_str(), "wifi" | "")).cloned().collect();
    v.sort_by_key(|d| !discrete_gpu(d));
    v
}

// ---------- camera ----------

/// Camera consent values the three Settings switches write (machine master, user's "let apps", user's "desktop
/// apps"): the AutomationId suffix of each switch that is off.
pub fn blocked<'a>(consent: &Value, switches: [&'a str; 3]) -> Vec<&'a str> {
    ["machine", "user", "desktop"].iter().zip(switches).filter(|(k, _)| consent[**k] == "Deny").map(|(_, s)| s).collect()
}

/// PowerShell for the organisation's AppPrivacy value `name` (LetAppsAccessCamera, LetAppsAccessMicrophone): Group
/// Policy first, then MDM (Policy CSP Privacy); "" when neither sets it. 0 user in control, 1 force allow, 2 force deny.
pub fn app_privacy_ps(name: &str) -> String {
    format!(
        r#"$(foreach ($k in 'HKLM:\SOFTWARE\Policies\Microsoft\Windows\AppPrivacy','HKLM:\SOFTWARE\Microsoft\PolicyManager\current\device\Privacy') {{ $x = (Get-ItemProperty $k -EA SilentlyContinue).{name}; if ($null -ne $x) {{ "$x"; break }} }})"#
    )
}

/// The consent read's `policy` (`app_privacy_ps`) denies every app: the organisation's setting, never the user's.
pub fn policy_denies(consent: &Value) -> bool {
    consent["policy"].as_str().map(str::trim) == Some("2") || consent["policy"].as_i64() == Some(2)
}

/// Apps Windows records as using the camera right now (consent store: started, not stopped). `apps` = [{name, start, stop}].
pub fn camera_users(apps: &Value) -> Vec<String> {
    ps_items(apps)
        .iter()
        .filter(|a| a["start"].as_i64().unwrap_or(0) > 0 && a["stop"].as_i64() == Some(0))
        .filter_map(|a| a["name"].as_str().map(app_name))
        .collect()
}

/// "C:#Program Files#Zoom#bin#Zoom.exe" -> "Zoom"; "Microsoft.WindowsCamera_8wekyb3d8bbwe" -> "Microsoft.WindowsCamera".
pub fn app_name(key: &str) -> String {
    let last = key.rsplit(['#', '\\']).next().unwrap_or(key);
    let base = last.strip_suffix(".exe").or_else(|| last.strip_suffix(".EXE")).unwrap_or(last);
    base.split('_').next().unwrap_or(base).to_string()
}

// ---------- display ----------

/// What the display probe reads in the user's session (QueryDisplayConfig), packed into the helper's exit code:
/// bits 0-3 rotation of the built-in screen (DISPLAYCONFIG_ROTATION: 1 normal, 2 = 90, 3 = 180, 4 = 270; 0 none),
/// bits 4-7 active displays, bits 8-11 connected displays, bit 12 a built-in screen is active.
#[derive(Debug, PartialEq, Clone, Copy)]
pub struct Screens {
    pub rotation: u32,
    pub active: u32,
    pub connected: u32,
    pub internal: bool,
}

impl Screens {
    pub fn decode(code: i64) -> Option<Screens> {
        // A task that didn't run reports a large HRESULT-like value, never a packed one.
        let c = u32::try_from(code).ok().filter(|c| *c < 1 << 13)?;
        Some(Screens { rotation: c & 15, active: c >> 4 & 15, connected: c >> 8 & 15, internal: c & 1 << 12 != 0 })
    }
    /// The built-in screen shows the picture sideways or upside down.
    pub fn rotated(&self) -> bool {
        self.internal && self.rotation > 1
    }
    /// A connected display shows nothing (projection set to one screen only).
    pub fn unused_display(&self) -> bool {
        self.active > 0 && self.connected > self.active
    }
}

/// Brightness at or below this (percent) counts as "the screen is very dark".
pub const DARK: i64 = 10;

// ---------- keyboard ----------

/// Accessibility features: registry key under the user's `Control Panel\Accessibility`, plain name.
pub const TOGGLES: [(&str, &str, &str); 5] = [
    ("sticky_keys", "StickyKeys", "Sticky Keys"),
    ("filter_keys", "Keyboard Response", "Filter Keys"),
    ("toggle_keys", "ToggleKeys", "Toggle Keys"),
    ("mouse_keys", "MouseKeys", "Mouse Keys"),
    ("high_contrast", "HighContrast", "High contrast"),
];

/// One accessibility feature that is on, and whether it went on recently (then it is likely an accident).
#[derive(Debug, Clone, PartialEq)]
pub struct OnFeature {
    pub id: String,
    pub name: String,
    pub recent: bool,
}

/// Features that are on. `v` = {toggles: {<id>: {flags: "511", changed: unix}}, narrator/magnifier: {start: unix,
/// at_signin: bool} or null}. Each *KEYS / HIGHCONTRAST struct has its ON bit at 0x1. A screen reader or magnifier set to
/// start at sign-in is never "recent".
pub fn features_on(v: &Value, now: i64) -> Vec<OnFeature> {
    let recent = |t: &Value| t.as_i64().is_some_and(|t| now - t <= RECENT_DAYS * DAY);
    let mut out = vec![];
    for (id, _, name) in TOGGLES {
        let t = &v["toggles"][id];
        let flags: u64 = t["flags"].as_str().and_then(|s| s.trim().parse().ok()).unwrap_or(0);
        if flags & 1 == 1 {
            out.push(OnFeature { id: id.into(), name: name.into(), recent: recent(&t["changed"]) });
        }
    }
    for (id, name) in [("narrator", "Narrator"), ("magnifier", "Magnifier")] {
        let p = &v[id];
        // Running means a start time: PowerShell 5.1 turns "no process" into {} in ConvertTo-Json, not null.
        if p["start"].is_i64() {
            out.push(OnFeature { id: id.into(), name: name.into(), recent: p["at_signin"] != true && recent(&p["start"]) });
        }
    }
    out
}

/// "Sticky Keys", "Sticky Keys and Narrator", "Sticky Keys, Mouse Keys and Narrator".
pub fn names(f: &[OnFeature]) -> String {
    let n: Vec<&str> = f.iter().map(|x| x.name.as_str()).collect();
    match n.as_slice() {
        [] => String::new(),
        [one] => one.to_string(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// The active input language differs from the user's first (usual) keyboard layout. `hkl` = the foreground window's
/// HKL (low word = language id); `klid` = the user's first layout, e.g. "00000410".
// shortcut: compares the language only, so two layouts of one language (Italian vs Italian 142) count as the same;
// compare the layout part too when the layout behind an HKL can be resolved reliably.
pub fn wrong_layout(hkl: u32, klid: &str) -> bool {
    let Ok(k) = u32::from_str_radix(klid.trim(), 16) else { return false };
    hkl != 0 && (hkl & 0xffff) != (k & 0xffff)
}

// ---------- battery ----------

/// GetSystemPowerStatus (SYSTEM_POWER_STATUS, documented): `ac` 0 offline / 1 online / 255 unknown; `flag` bits 1 high,
/// 2 low, 4 critical, 8 charging, or 128 no system battery, 255 unknown; `percent` 0-100 or 255 unknown; `saver` 1 =
/// battery saver on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Power {
    pub ac: u8,
    pub flag: u8,
    pub percent: u8,
    pub saver: u8,
}

impl Power {
    pub fn charging(&self) -> bool {
        self.flag != 255 && self.flag & 8 != 0
    }
}

/// One battery as the battery report (`powercfg /batteryreport /xml`) lists it. Capacities in mWh.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Default)]
pub struct BatteryInfo {
    pub id: String,
    pub manufacturer: String,
    pub chemistry: String,
    pub design: Option<u64>,
    pub full: Option<u64>,
    pub cycles: Option<u64>,
}

impl BatteryInfo {
    /// Full-charge capacity as a share of the design capacity, percent.
    pub fn health_pct(&self) -> Option<u64> {
        match (self.full, self.design) {
            (Some(f), Some(d)) if d > 0 => Some(f * 100 / d),
            _ => None,
        }
    }
}

/// The battery report file as text: powercfg may write UTF-16 (with a BOM) or UTF-8.
pub fn report_text(b: &[u8]) -> String {
    match b {
        [0xFF, 0xFE, rest @ ..] => String::from_utf16_lossy(&rest.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<_>>()),
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        _ => String::from_utf8_lossy(b).into_owned(),
    }
}

/// The text of the first `<tag>…</tag>` in `xml` (None when missing or self-closing), with the XML entities decoded.
fn xml_text(xml: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let start = xml.find(&open)? + open.len();
    let end = start + xml[start..].find(&format!("</{tag}>"))?;
    let t = xml[start..end].trim();
    Some(t.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&"))
}

/// The `<Battery>` entries of a battery report (`<BatteryReport><Batteries><Battery>…`). Machine-written, unlocalized
/// element names; capacities that aren't numbers are None.
pub fn battery_report(xml: &str) -> Vec<BatteryInfo> {
    let num = |b: &str, t: &str| xml_text(b, t).and_then(|s| s.parse::<u64>().ok());
    let Some(list) = xml.find("<Batteries>").map(|i| &xml[i..]) else { return vec![] };
    let list = &list[..list.find("</Batteries>").unwrap_or(list.len())];
    list.split("<Battery>")
        .skip(1)
        .map(|b| {
            let b = &b[..b.find("</Battery>").unwrap_or(b.len())];
            BatteryInfo {
                id: xml_text(b, "Id").unwrap_or_default(),
                manufacturer: xml_text(b, "Manufacturer").unwrap_or_default(),
                chemistry: xml_text(b, "Chemistry").unwrap_or_default(),
                design: num(b, "DesignCapacity"),
                full: num(b, "FullChargeCapacity"),
                cycles: num(b, "CycleCount"),
            }
        })
        .collect()
}

/// The ACPI control-method battery (hardware id PNP0C0A, driver cmbatt): the one device the battery fixes touch. The
/// AC adapter (ACPI0003) and vendor or UPS batteries share the Battery class and are never changed.
pub fn is_cm_battery(id: &str) -> bool {
    id.get(..13).is_some_and(|p| p.eq_ignore_ascii_case(r"ACPI\PNP0C0A\"))
}

/// A battery-class device as the probe reads it (Win32_PnPEntity).
#[derive(Deserialize, Debug, Clone, Default)]
pub struct BatDev {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub problem: i64,
}

#[derive(Debug, PartialEq)]
pub enum BatteryDevice {
    /// No battery and not a laptop (desktop).
    None,
    /// A laptop without any battery Windows can see.
    NotFound,
    /// Switched off in Device Manager (CM_PROB_DISABLED, 22).
    Disabled,
    /// Another problem code: its driver can't start.
    Problem,
    Ok,
}

pub fn battery_device(devs: &[BatDev], mobile: bool, p: Power) -> BatteryDevice {
    let cm: Vec<&BatDev> = devs.iter().filter(|d| is_cm_battery(&d.id)).collect();
    if cm.iter().any(|d| d.problem == 0) {
        BatteryDevice::Ok
    } else if cm.iter().any(|d| d.problem == 22) {
        BatteryDevice::Disabled
    } else if !cm.is_empty() {
        BatteryDevice::Problem
    } else if p.flag != 128 && p.flag != 255 {
        BatteryDevice::Ok // a battery Windows reads through its maker's own driver
    } else if mobile {
        BatteryDevice::NotFound
    } else {
        BatteryDevice::None
    }
}

/// A full-charge capacity below this share of the design capacity (percent): the battery is worn out.
pub const WORN_PCT: u64 = 50;

/// Values a battery that Windows reads properly never reports; each one points to a battery the laptop can't talk to
/// (incompatible controller) or a faulty one.
pub fn implausible(b: &BatteryInfo) -> Vec<&'static str> {
    let mut r = vec![];
    let unknown = |v: Option<u64>| v.is_none_or(|v| v == 0 || v >= 0xFFFF_FFFF);
    if unknown(b.design) {
        r.push("design capacity missing or 0");
    } else if b.design.is_some_and(|d| !(1_000..=200_000).contains(&d)) {
        r.push("design capacity outside any laptop battery's range");
    }
    if unknown(b.full) {
        r.push("full-charge capacity missing or 0");
    } else if let (Some(f), Some(d)) = (b.full, b.design.filter(|d| *d > 0)) {
        // New batteries often hold a few percent more than their design capacity; a third more is not a real reading.
        if f * 100 > d * 130 {
            r.push("full-charge capacity far above the design capacity");
        }
    }
    if b.chemistry.trim().is_empty() || !b.chemistry.trim().chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        r.push("unknown chemistry");
    }
    r
}

#[derive(Debug, PartialEq)]
pub enum BatteryHealth {
    /// Why the values can't be right.
    Unreadable(Vec<String>),
    /// Lowest health percent of the batteries.
    Worn(u64),
    Ok,
}

/// `report`: the battery report's batteries, None when it couldn't be made (then only the power status is judged).
pub fn battery_health(p: Power, report: Option<&[BatteryInfo]>) -> BatteryHealth {
    let mut why: Vec<String> = vec![];
    if p.flag == 255 {
        why.push("Windows can't read the battery's state".into());
    }
    if p.percent == 255 {
        why.push("charge level unknown".into());
    }
    match report {
        Some([]) => why.push("the battery report lists no battery".into()),
        Some(bs) => why.extend(bs.iter().flat_map(implausible).map(String::from)),
        None => {}
    }
    why.dedup();
    if !why.is_empty() {
        return BatteryHealth::Unreadable(why);
    }
    match report.into_iter().flatten().filter_map(BatteryInfo::health_pct).min() {
        Some(h) if h < WORN_PCT => BatteryHealth::Worn(h),
        _ => BatteryHealth::Ok,
    }
}

/// Below this charge (percent), plugged in and not charging is a fault; above it, it may be a charge limit (a maker's
/// battery-care mode stops at 55-80%), which is only reported.
pub const NOT_CHARGING_BELOW: u8 = 50;

#[derive(Debug, PartialEq)]
pub enum Charging {
    NotCharging,
    /// Plugged in, not charging, between NOT_CHARGING_BELOW and 95%: likely a battery-care charge limit.
    MaybeLimit,
    Ok,
}

pub fn charging(p: Power) -> Charging {
    if p.ac != 1 || p.charging() || p.flag == 128 || p.flag == 255 || p.percent > 100 {
        Charging::Ok
    } else if p.percent < NOT_CHARGING_BELOW {
        Charging::NotCharging
    } else if p.percent < 95 {
        Charging::MaybeLimit
    } else {
        Charging::Ok
    }
}

/// Battery saver set to switch on at 100% (always on while on battery), and on right now.
pub fn saver_always(p: Power, threshold: Option<i64>) -> bool {
    p.saver == 1 && threshold == Some(100)
}

// ---------- printer ----------

/// Win32_Printer.ExtendedPrinterStatus 8 = Paused, 7 = Offline; DetectedErrorState 9 = Offline;
/// Attributes 0x400 = PRINTER_ATTRIBUTE_WORK_OFFLINE ("Use printer offline").
const PAUSED: i64 = 8;
const STATUS_OFFLINE: i64 = 7;
const ERROR_OFFLINE: i64 = 9;
const WORK_OFFLINE: i64 = 0x400;

/// "Use printer offline" is on: set by the user, or by Windows itself when a network printer stops answering.
pub fn work_offline(p: &Value) -> bool {
    p["offline"] == true || p["attributes"].as_i64().unwrap_or(0) & WORK_OFFLINE != 0
}

/// Switched off or out of reach: its network address doesn't answer (`reachable` false), or, while "Use printer
/// offline" is off (then the status is the printer's own), Windows reports it offline.
pub fn printer_off(p: &Value) -> bool {
    p["reachable"] == false || (!work_offline(p) && (p["status"] == STATUS_OFFLINE || p["detected"] == ERROR_OFFLINE))
}

/// The printers in use: the user's default and any with documents waiting (`queued`). Only these are judged and
/// changed; another printer (an old one, switched off for months) is never touched.
pub fn printers_in_use<'a>(real: &'a [Value], default: &str, queued: &[String]) -> Vec<&'a Value> {
    real.iter().filter(|p| p["name"].as_str().is_some_and(|n| n == default || queued.iter().any(|q| q == n))).collect()
}

/// The printer check's verdict: (finding id, the printers it is about). A paused printer in use is resumed; a default
/// printer that is switched off is said, never "fixed" by flipping its offline flag; "Use printer offline" is turned
/// off only on a printer in use that isn't known to be off.
pub fn printer_verdict(real: &[Value], default: &str, queued: &[String]) -> (&'static str, Vec<String>) {
    let names = |v: Vec<&Value>| v.iter().filter_map(|p| p["name"].as_str().map(String::from)).collect::<Vec<_>>();
    if real.is_empty() {
        return ("printer.none", vec![]);
    }
    let used = printers_in_use(real, default, queued);
    let paused: Vec<&Value> = used.iter().copied().filter(|p| p["status"] == PAUSED).collect();
    if !paused.is_empty() {
        return ("printer.paused", names(paused));
    }
    if let Some(off) = used.iter().find(|p| p["name"] == default && printer_off(p)) {
        return ("printer.off", names(vec![off]));
    }
    let offline: Vec<&Value> = used.iter().copied().filter(|p| work_offline(p) && p["reachable"] != false).collect();
    if !offline.is_empty() {
        return ("printer.offline", names(offline));
    }
    ("printer.ready", names(used))
}

/// "Which printer do you want to use?": every real printer but one that is switched off (`off`). None when there is
/// nothing to choose: fewer than two printers, or no other one than the printer switched off.
pub fn printer_choices(real: &[String], off: Option<&str>) -> Option<Vec<String>> {
    let left: Vec<String> = real.iter().filter(|n| Some(n.as_str()) != off).cloned().collect();
    let enough = if off.is_some() { 1 } else { 2 };
    (left.len() >= enough).then_some(left)
}

/// "Save as file" and software printers (Microsoft Print to PDF, XPS Document Writer, OneNote, Fax, PDF makers): never
/// counted or offered. By port (fixed names: PORTPROMPT: asks for a file name, nul:, SHRFAX:, FILE:, XPSPort:, the
/// OneNote app's port) or driver (driver names are not translated, printer names are).
pub fn is_virtual(port: &str, driver: &str) -> bool {
    let p = port.to_ascii_uppercase();
    let d = driver.to_ascii_lowercase();
    ["PORTPROMPT:", "NUL:", "SHRFAX:", "FILE:", "XPSPORT:"].contains(&p.as_str())
        || p.starts_with("MICROSOFT.OFFICE.ONENOTE")
        || ["pdf", "xps document writer", "onenote", "fax", "software printer driver"].iter().any(|x| d.contains(x))
}

/// The safe decoy default: "Microsoft Print to PDF", else the XPS Document Writer (by driver: driver names are not
/// translated). A document sent to it by mistake only opens a Save window; nothing prints anywhere.
pub fn safe_decoy(all: &[Value]) -> Option<String> {
    let by = |what: &str| all.iter().find(|p| p["driver"].as_str().is_some_and(|d| d.to_ascii_lowercase().contains(what))).and_then(|p| p["name"].as_str().map(String::from));
    by("print to pdf").or_else(|| by("xps document writer"))
}

/// How Windows picks the default printer (`printer_default_mode`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PrinterMode {
    /// "Let Windows manage my default printer" on: the last printer used (on a laptop, the last one used where it is).
    WindowsManages,
    /// One default printer, which Windows no longer changes.
    Fixed,
    /// A default that never prints by mistake (Print to PDF, or an old unused printer the user names).
    Decoy,
}

impl PrinterMode {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "windows_manages" => Some(Self::WindowsManages),
            "fixed" => Some(Self::Fixed),
            "decoy" => Some(Self::Decoy),
            _ => None,
        }
    }
}

/// The yes/no question before a printer mode changes: one short line (`SHORT_LINE`, translated too), a long printer
/// name cut. `target`: the printer that becomes the default (None: it stays `current`); `virtual_target`: that
/// printer is a "save as file" one. Whole sentences: each is translated as it is.
pub fn printer_mode_question(mode: PrinterMode, target: Option<&str>, current: &str, virtual_target: bool) -> String {
    let short = |n: &str| if n.chars().count() <= 30 { n.to_string() } else { format!("{}…", n.chars().take(29).collect::<String>().trim_end()) };
    match (mode, target) {
        (PrinterMode::WindowsManages, _) => "Let Windows make the last printer you used the default, at each place?".into(),
        (PrinterMode::Fixed, Some(t)) => format!("Make \"{}\" the default printer, and stop Windows changing it?", short(t)),
        (PrinterMode::Fixed, None) => format!("Keep \"{}\" as the default printer, and stop Windows changing it?", short(current)),
        (PrinterMode::Decoy, Some(t)) if virtual_target => format!("Make \"{}\" the default printer? A forgotten choice then only opens a Save window.", short(t)),
        // The honest warning stays in the question: forgotten documents print if that printer is switched on again.
        (PrinterMode::Decoy, t) => format!("Make \"{}\" the default? Forgotten documents queue there and print if it is switched on again.", short(t.unwrap_or(current))),
    }
}

/// What the check does about which printer documents go to, beyond the probes' faults.
#[derive(Debug, PartialEq)]
pub enum PrinterOffer {
    /// Nothing to choose: one real printer (or none).
    None,
    /// The default works and other real printers exist: the result offers "Use a different printer" (these choices).
    Option(Vec<String>),
    /// Ask now: the user asked to pick one (`chosen` is set, not yet the default: "" when they only asked for the
    /// question), or the default isn't one of the real printers.
    Ask(&'static str),
}

/// `real`: the real printers' names; `default`: the user's default; `chosen`: this run's answer to the choice, if any.
pub fn printer_offer(real: &[String], default: &str, chosen: Option<&str>) -> PrinterOffer {
    let Some(choices) = printer_choices(real, None) else { return PrinterOffer::None };
    if !real.iter().any(|n| n == default) {
        return PrinterOffer::Ask("printer.no_default");
    }
    match chosen {
        Some(c) if c != default => PrinterOffer::Ask("printer.choose"),
        _ => PrinterOffer::Option(choices),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const NOW: i64 = 1_800_000_000;

    fn dev(kind: &str, problem: i64, installed: i64) -> Dev {
        Dev { id: format!("{kind}1"), kind: kind.into(), problem, installed: Some(installed), first: Some(NOW - 400 * DAY), version: "6.0.9500.1".into(), provider: "Realtek".into(), ..Dev::default() }
    }

    /// The organisation's AppPrivacy value (Group Policy, then MDM): only force deny (2) is theirs; nothing set, 0 (the
    /// user decides) or 1 (force allow) is not.
    #[test]
    fn app_privacy_policy_force_deny_only() {
        let ps = app_privacy_ps("LetAppsAccessCamera");
        assert!(ps.contains(r"HKLM:\SOFTWARE\Policies\Microsoft\Windows\AppPrivacy") && ps.contains(r"PolicyManager\current\device\Privacy") && ps.contains(".LetAppsAccessCamera;"));
        assert!(ps.find("Policies").unwrap() < ps.find("PolicyManager").unwrap(), "Group Policy first");
        for (v, denies) in [(json!("2"), true), (json!(" 2 "), true), (json!(2), true), (json!("0"), false), (json!("1"), false), (json!(""), false), (Value::Null, false)] {
            assert_eq!(policy_denies(&json!({"policy": v})), denies, "{v}");
        }
    }

    #[test]
    fn batch_runs_each_part_in_its_own_scope() {
        let s = batch_script(&[("svc", "Get-Service a | % { @{n=1} }", true), ("consent", "$x = 1\n@{v=$x}", false)]);
        assert_eq!(s, "@{\nsvc=@(& { try {\nGet-Service a | % { @{n=1} }\n} catch {} })\nconsent=(& { try {\n$x = 1\n@{v=$x}\n} catch { $null } })\n}");
    }

    #[test]
    fn round_runs_every_category_in_its_own_runspace() {
        let s = round_script(&[("audio", "@{\nx=(& { 'it''s' })\n}".into()), ("printer", "@{}".into())], 2500);
        // Each script is one single-quoted PowerShell string (quotes doubled), keyed by its category.
        assert!(s.contains("'audio'='@{\nx=(& { ''it''''s'' })\n}'") && s.contains("'printer'='@{}'"));
        assert!(s.contains("CreateRunspacePool(1, 2)") && s.contains("WaitOne([int][math]::Max(0, 2500 - $clock.ElapsedMilliseconds))"));
        assert!(s.contains("[Environment]::Exit(0)"), "never waits for a category that is still running");
        assert_eq!(s.matches('{').count(), s.matches('}').count());
    }

    #[test]
    fn round_results_keep_what_finished() {
        let v = json!({"audio": {"ms": 300, "at": 900, "v": {"svc": [], "consent": {}}}, "printer": {"at": 2500, "timeout": true}, "slow": {"at": 40, "error": "boom"}, "display": {"ms": 5, "at": 6, "v": null}});
        let r = round_results(&v);
        assert_eq!(r.len(), 2, "timed-out and failed categories read on their own");
        assert_eq!(r["audio"], json!({"svc": [], "consent": null}), "cleaned");
        assert_eq!(r["display"], Value::Null, "printed nothing: still an answer");
        assert!(round_results(&Value::Null).is_empty() && round_results(&json!([])).is_empty());
    }

    #[test]
    fn powershell_nothing_is_null() {
        // PowerShell 5.1: @{narrator=(At ...)} with no process gave {"narrator":{}} (lab laptop, 2026-11-28).
        assert_eq!(ps_clean(json!({"narrator": {}, "toggles": {"sticky_keys": {"flags": "510"}}, "l": [{}, 1]})), json!({"narrator": null, "toggles": {"sticky_keys": {"flags": "510"}}, "l": [null, 1]}));
        assert_eq!(ps_clean(json!({})), Value::Null);
        assert_eq!(ps_clean(json!([])), json!([]), "an empty list stays a list");
        assert_eq!(ps_clean(json!("x")), json!("x"));
        // A device whose dates came from a function that printed nothing parses (it used to fail the whole list).
        let d: Dev = serde_json::from_value(ps_clean(json!({"id": "HDAUDIO\\A", "kind": "audio", "installed": {}, "first": {}}))).unwrap();
        assert_eq!((d.installed, d.first), (None, None));
    }

    #[test]
    fn powershell_lists_in_every_shape() {
        let a = json!({"id": 1});
        assert!(ps_items(&Value::Null).is_empty() && ps_items(&json!({})).is_empty() && ps_items(&json!([])).is_empty());
        assert_eq!(ps_items(&a), [a.clone()], "one object: ConvertTo-Json unrolled the array");
        assert_eq!(ps_items(&json!([a, a])), [a.clone(), a.clone()]);
        assert_eq!(ps_items(&json!("x")), [json!("x")]);
        assert_eq!(ps_items(&json!({"value": [a], "Count": 1})), [a.clone()], "5.1's PSObject-wrapped array");
        assert_eq!(ps_items(&json!({"value": 1, "Count": 1})), [json!({"value": 1, "Count": 1})], "an object that only looks like one");
    }

    #[test]
    fn camera_users_take_every_powershell_shape() {
        let app = json!({"name": "C:#Program Files#Zoom#bin#Zoom.exe", "start": 5, "stop": 0});
        for nothing in [json!({}), Value::Null, json!([])] {
            assert!(camera_users(&nothing).is_empty());
        }
        assert_eq!(camera_users(&app), ["Zoom"], "one app, unrolled");
        assert_eq!(camera_users(&json!([app, {"name": "Microsoft.WindowsCamera_8wekyb3d8bbwe", "start": 5, "stop": 9}])), ["Zoom"]);
    }

    #[test]
    fn versions_compare_numerically() {
        assert!(version_key("10.0.26100.1") > version_key("6.0.9999.1"));
        assert!(version_key("6.0.9500.10") > version_key("6.0.9500.9"));
        assert_eq!(version_str(0x0006_0000_251C_0001), "6.0.9500.1");
        assert_eq!(version_key(&version_str(0x000A_0000_65F4_0001)), [10, 0, 26100, 1]);
    }

    #[test]
    fn previous_is_newest_older_version_of_the_same_maker() {
        let c = |inf: &str, v: &str, p: &str| Candidate { inf: inf.into(), version: v.into(), provider: p.into(), description: String::new() };
        let cands = [c("oem5.inf", "6.0.9500.1", "Realtek"), c("oem7.inf", "6.0.9400.1", "Realtek"), c("oem3.inf", "6.0.9300.1", "Realtek"), c("hdaudio.inf", "10.0.26100.1", "Microsoft")];
        let cur = dev("audio", 0, NOW);
        assert_eq!(previous(&cands, &cur).map(|c| c.inf.as_str()), Some("oem7.inf"));
        let oldest = Dev { version: "6.0.9300.1".into(), ..cur.clone() };
        assert_eq!(previous(&cands, &oldest), None, "nothing older in the store");
        let ms = Dev { provider: "Microsoft".into(), version: "10.0.26100.1".into(), ..cur };
        assert_eq!(previous(&cands, &ms), None, "a lower Realtek version is not an older Microsoft driver");
        assert_eq!(vendor_driver(&cands).map(|c| c.inf.as_str()), Some("oem5.inf"));
    }

    #[test]
    fn driver_problems_split_recent_changes_and_wifi() {
        assert_eq!(driver_problem(&[dev("audio", 0, NOW)], NOW).map(|x| x.0), None);
        let recent = dev("audio", 10, NOW - 2 * DAY);
        let old = dev("camera", 28, NOW - 100 * DAY);
        assert_eq!(driver_problem(&[old.clone()], NOW).map(|x| x.0), Some("driver.problem"));
        let (id, devs) = driver_problem(&[old, recent], NOW).unwrap();
        assert_eq!((id, devs.len(), devs[0].kind.as_str()), ("driver.recent_broken", 1, "audio"));
        assert_eq!(driver_problem(&[dev("wifi", 10, NOW)], NOW).map(|x| x.0), Some("driver.wifi_problem"));
        let first_install = Dev { first: Some(NOW - DAY), installed: Some(NOW - DAY), ..dev("audio", 10, 0) };
        assert!(!first_install.changed_within(NOW, 14), "a new device is not a driver change");
    }

    /// The lab laptop (a gaming laptop, 2026-12-02): the RTX 3070 switched off in Device Manager on purpose, the AMD
    /// processor's graphics drive the screen. Switched off is no driver problem; WiFi stays the internet repair's.
    #[test]
    fn switched_off_devices_are_not_driver_problems() {
        let v = json!({"d": [
            {"id": "PCI\\VEN_10DE&DEV_24DD&SUBSYS_00001234&REV_A1\\4&1A2B3C4&0&0009", "kind": "display", "name": "NVIDIA GeForce RTX 3070 Laptop GPU", "problem": 22, "inf": "oem118.inf", "version": "32.0.16.1060", "provider": "NVIDIA", "installed": 1790696970, "first": 1749905030},
            {"id": "PCI\\VEN_1002&DEV_1638&SUBSYS_00005678&REV_C5\\4&5E6F7A8B&0&0041", "kind": "display", "name": "AMD Radeon(TM) Graphics", "problem": 0, "inf": "", "version": "", "provider": "", "installed": {}, "first": {}},
            {"id": "ACPI\\FAKE0001\\3&9C8D7E6F&0", "kind": "touchpad", "name": "I2C HID Device", "problem": 0, "installed": {}, "first": {}}]});
        let devs: Vec<Dev> = ps_items(&ps_clean(v)["d"]).into_iter().filter_map(|d| serde_json::from_value(d).ok()).collect();
        assert_eq!(devs.len(), 3);
        assert_eq!(driver_problem(&devs, NOW).map(|x| x.0), None, "a recent driver change doesn't make it broken either");
        let off = disabled(&devs);
        assert_eq!(off.iter().map(|d| d.name.as_str()).collect::<Vec<_>>(), ["NVIDIA GeForce RTX 3070 Laptop GPU"]);
        assert!(discrete_gpu(&off[0]) && !discrete_gpu(&devs[1]));
        let wifi = dev("wifi", DISABLED, NOW - 100 * DAY);
        assert!(disabled(&[wifi.clone()]).is_empty(), "never a network device");
        assert_eq!(driver_problem(&[wifi], NOW).map(|x| x.0), Some("driver.wifi_problem"));
        let (cam, gpu) = (dev("camera", DISABLED, NOW - 100 * DAY), Dev { kind: "display".into(), name: "NVIDIA GeForce GTX 1650".into(), ..dev("display", DISABLED, NOW - 100 * DAY) });
        assert_eq!(disabled(&[cam.clone(), gpu]).iter().map(|d| d.kind.as_str()).collect::<Vec<_>>(), ["display", "camera"], "the graphics card first");
        assert_eq!(driver_problem(&[cam, dev("audio", 10, NOW - 100 * DAY)], NOW).map(|x| (x.0, x.1.len())), Some(("driver.problem", 1)), "a real fault next to it");
    }

    #[test]
    fn discrete_gpus_by_maker_and_model() {
        let gpu = |name: &str| discrete_gpu(&Dev { id: "PCI\\VEN_1002&DEV_1".into(), kind: "display".into(), name: name.into(), ..Dev::default() });
        for d in ["NVIDIA GeForce RTX 4060 Laptop GPU", "AMD Radeon RX 6800M", "AMD Radeon(TM) RX 7600S", "AMD Radeon Pro W6600M", "Intel(R) Arc(TM) A770M Graphics", "Intel(R) Arc(TM) B580 Graphics"] {
            assert!(gpu(d), "{d}");
        }
        for d in ["AMD Radeon(TM) Graphics", "AMD Radeon 780M Graphics", "AMD Radeon(TM) RX Vega 10 Graphics", "Intel(R) Arc(TM) Graphics", "Intel(R) UHD Graphics 620", "Microsoft Basic Display Adapter"] {
            assert!(!gpu(d), "{d}");
        }
        assert!(discrete_gpu(&Dev { id: "PCI\\VEN_10DE&DEV_2".into(), kind: "display".into(), name: "Microsoft Basic Display Adapter".into(), ..Dev::default() }), "NVIDIA by vendor id");
        assert!(!discrete_gpu(&Dev { kind: "audio".into(), name: "NVIDIA High Definition Audio".into(), ..Dev::default() }));
    }

    #[test]
    fn generic_drivers_are_display_and_audio_fallbacks_only() {
        let d = |kind: &str, inf: &str| Dev { kind: kind.into(), inf: inf.into(), ..Dev::default() };
        assert!(is_generic(&d("display", "display.inf")) && is_generic(&d("audio", "HDAUDIO.INF")));
        assert!(!is_generic(&d("camera", "usbvideo.inf")) && !is_generic(&d("audio", "oem12.inf")));
    }

    #[test]
    fn camera_consent_and_users() {
        let s = ["M", "U", "D"];
        assert_eq!(blocked(&json!({"machine": "Allow", "user": "Deny", "desktop": "Deny"}), s), ["U", "D"]);
        assert!(blocked(&json!({"machine": "Allow", "user": "", "desktop": "Allow"}), s).is_empty());
        let apps = json!([{"name": "C:#Program Files#Zoom#bin#Zoom.exe", "start": 5, "stop": 0}, {"name": "Microsoft.WindowsCamera_8wekyb3d8bbwe", "start": 5, "stop": 0}, {"name": "C:#x#Teams.exe", "start": 5, "stop": 9}]);
        assert_eq!(camera_users(&apps), ["Zoom", "Microsoft.WindowsCamera"]);
    }

    #[test]
    fn screens_decode() {
        let s = Screens::decode(3 | 1 << 4 | 1 << 8 | 1 << 12).unwrap();
        assert!(s.rotated() && !s.unused_display());
        let ok = Screens::decode(1 | 1 << 4 | 1 << 8 | 1 << 12).unwrap();
        assert!(!ok.rotated() && !ok.unused_display());
        assert!(Screens::decode(1 | 1 << 4 | 2 << 8 | 1 << 12).unwrap().unused_display());
        assert_eq!(Screens::decode(0x41301), None, "task error codes are not screens");
        assert_eq!(Screens::decode(-1), None);
    }

    #[test]
    fn accessibility_features_on_and_recent() {
        let v = json!({"toggles": {"sticky_keys": {"flags": "511", "changed": NOW - DAY}, "filter_keys": {"flags": "126", "changed": NOW}, "high_contrast": {"flags": "127", "changed": NOW - 90 * DAY}},
            "narrator": {"start": NOW - 60, "at_signin": true}, "magnifier": {"start": NOW - 60, "at_signin": false}});
        let f = features_on(&v, NOW);
        let got: Vec<(&str, bool)> = f.iter().map(|x| (x.id.as_str(), x.recent)).collect();
        assert_eq!(got, [("sticky_keys", true), ("high_contrast", false), ("narrator", false), ("magnifier", true)]);
        assert_eq!(names(&f), "Sticky Keys, High contrast, Narrator and Magnifier");
        assert_eq!(names(&f[..1]), "Sticky Keys");
        assert!(features_on(&json!({}), NOW).is_empty());
        // What PowerShell 5.1 sends when neither process runs (lab laptop, 2026-11-28).
        assert!(features_on(&json!({"narrator": {}, "magnifier": {}}), NOW).is_empty());
    }

    const REPORT: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<BatteryReport xmlns="http://schemas.microsoft.com/battery/2012"><ReportInformation><ReportVersion>1</ReportVersion></ReportInformation>
<Batteries><Battery><Id>FAKE 0001</Id><Manufacturer>SMP &amp; Co</Manufacturer><SerialNumber>1</SerialNumber><ManufactureDate/><Chemistry>LION</Chemistry>
<LongTerm>1</LongTerm><RelativeCapacity>0</RelativeCapacity><DesignCapacity>56000</DesignCapacity><FullChargeCapacity>50400</FullChargeCapacity><CycleCount>312</CycleCount></Battery>
<Battery><Id></Id><Manufacturer/><Chemistry>????</Chemistry><DesignCapacity>0</DesignCapacity><FullChargeCapacity>4294967295</FullChargeCapacity><CycleCount/></Battery></Batteries>
<RecentUsage/></BatteryReport>"#;

    #[test]
    fn battery_report_xml_is_parsed() {
        let b = battery_report(REPORT);
        assert_eq!(b.len(), 2);
        assert_eq!(b[0], BatteryInfo { id: "FAKE 0001".into(), manufacturer: "SMP & Co".into(), chemistry: "LION".into(), design: Some(56000), full: Some(50400), cycles: Some(312) });
        assert_eq!((b[1].design, b[1].full, b[1].cycles, b[1].manufacturer.as_str()), (Some(0), Some(4294967295), None, ""));
        assert_eq!(b[0].health_pct(), Some(90));
        assert!(battery_report("<BatteryReport><Batteries/></BatteryReport>").is_empty());
        assert!(battery_report("not xml").is_empty());
        // UTF-16 with a BOM, as powercfg may write it.
        let utf16: Vec<u8> = [0xFF, 0xFE].into_iter().chain(REPORT.encode_utf16().flat_map(u16::to_le_bytes)).collect();
        assert_eq!(battery_report(&report_text(&utf16)), b);
        assert_eq!(report_text(b"\xEF\xBB\xBFabc"), "abc");
    }

    #[test]
    fn implausible_battery_values() {
        let ok = BatteryInfo { chemistry: "LION".into(), design: Some(56000), full: Some(50000), ..Default::default() };
        assert!(implausible(&ok).is_empty());
        assert!(implausible(&BatteryInfo { full: Some(58000), ..ok.clone() }).is_empty(), "a new battery a little above design is fine");
        assert!(implausible(&BatteryInfo { chemistry: "LiP".into(), ..ok.clone() }).is_empty());
        let bad = battery_report(REPORT).remove(1);
        assert_eq!(implausible(&bad), ["design capacity missing or 0", "full-charge capacity missing or 0", "unknown chemistry"]);
        assert_eq!(implausible(&BatteryInfo { full: Some(90000), ..ok.clone() }), ["full-charge capacity far above the design capacity"]);
        assert_eq!(implausible(&BatteryInfo { design: Some(500), full: Some(400), ..ok }), ["design capacity outside any laptop battery's range"]);
    }

    #[test]
    fn battery_health_verdicts() {
        let p = Power { ac: 1, flag: 8, percent: 60, saver: 0 };
        let b = |d: u64, f: u64| BatteryInfo { chemistry: "LION".into(), design: Some(d), full: Some(f), ..Default::default() };
        assert_eq!(battery_health(p, Some(&[b(56000, 50000)])), BatteryHealth::Ok);
        assert_eq!(battery_health(p, Some(&[b(56000, 22400)])), BatteryHealth::Worn(40));
        assert_eq!(battery_health(p, None), BatteryHealth::Ok, "no report: the power status alone looks fine");
        assert!(matches!(battery_health(p, Some(&[])), BatteryHealth::Unreadable(_)));
        assert!(matches!(battery_health(Power { flag: 255, percent: 255, ..p }, None), BatteryHealth::Unreadable(w) if w.len() == 2));
        assert!(matches!(battery_health(p, Some(&battery_report(REPORT))), BatteryHealth::Unreadable(w) if w.contains(&"unknown chemistry".to_string())), "one bad battery is enough");
    }

    #[test]
    fn battery_device_verdicts() {
        let d = |id: &str, problem: i64| BatDev { id: id.into(), name: String::new(), problem };
        let p = Power { ac: 1, flag: 8, percent: 60, saver: 0 };
        let none = Power { flag: 128, percent: 255, ..p };
        let cm = r"ACPI\PNP0C0A\1";
        assert_eq!(battery_device(&[d(cm, 0), d(r"ACPI\ACPI0003\2&DABA3FF&1", 0)], true, p), BatteryDevice::Ok);
        assert_eq!(battery_device(&[d(cm, 22)], true, none), BatteryDevice::Disabled);
        assert_eq!(battery_device(&[d(cm, 10)], true, p), BatteryDevice::Problem);
        assert_eq!(battery_device(&[d(r"ACPI\ACPI0003\2&DABA3FF&1", 0)], true, none), BatteryDevice::NotFound, "an AC adapter is not a battery");
        assert_eq!(battery_device(&[], false, none), BatteryDevice::None);
        assert_eq!(battery_device(&[d(r"ACPI\MSHW0146\0", 0)], true, p), BatteryDevice::Ok, "a maker's own battery driver that Windows reads");
        assert!(is_cm_battery(r"acpi\pnp0c0a\1") && !is_cm_battery(r"ACPI\PNP0C0A") && !is_cm_battery(r"ACPI\PNP0C0AX\1") && !is_cm_battery("ACPI"));
    }

    #[test]
    fn charging_and_saver() {
        let p = |ac: u8, flag: u8, percent: u8| Power { ac, flag, percent, saver: 0 };
        assert_eq!(charging(p(1, 2, 20)), Charging::NotCharging);
        assert_eq!(charging(p(1, 0, 80)), Charging::MaybeLimit);
        assert_eq!(charging(p(1, 1, 100)), Charging::Ok);
        assert_eq!(charging(p(1, 10, 20)), Charging::Ok, "charging");
        assert_eq!(charging(p(0, 2, 20)), Charging::Ok, "on battery");
        assert_eq!(charging(p(1, 255, 255)), Charging::Ok, "unknown is the health probe's finding");
        assert!(saver_always(Power { saver: 1, ..p(0, 0, 80) }, Some(100)));
        assert!(!saver_always(Power { saver: 1, ..p(0, 2, 15) }, Some(20)), "on because the battery is low: normal");
    }

    #[test]
    fn layout_language_mismatch() {
        assert!(!wrong_layout(0x0410_0410, "00000410"));
        assert!(wrong_layout(0x0409_0409, "00000410"));
        assert!(!wrong_layout(0xF002_0409, "00020409"), "US-International is still English");
        assert!(!wrong_layout(0, "00000410") && !wrong_layout(0x0409_0409, "junk"));
    }

    fn printer(name: &str, status: i64, offline: bool, reachable: Value) -> Value {
        json!({"name": name, "status": status, "detected": 0, "attributes": if offline { 0x400 } else { 0 }, "offline": offline, "reachable": reachable})
    }

    /// The real-user case: an old printer, switched off for months, with "Use printer offline" set by Windows, is never
    /// put back online; only the printer in use is judged.
    #[test]
    fn printer_check_leaves_printers_not_in_use_alone() {
        let old = printer("Old HP", 3, true, json!(false));
        let canon = printer("Canon", 3, false, Value::Null);
        assert_eq!(printer_verdict(&[old.clone(), canon.clone()], "Canon", &[]), ("printer.ready", vec!["Canon".to_string()]));
        // Unknown reachability (a WSD port) doesn't make it a target either while it isn't in use.
        let old_wsd = printer("Old HP", 3, true, Value::Null);
        assert_eq!(printer_verdict(&[old_wsd.clone(), canon.clone()], "Canon", &[]).0, "printer.ready");
        // A document waits for it: in use. Not known to be off: "Use printer offline" goes off; known off: left alone.
        assert_eq!(printer_verdict(&[old_wsd, canon.clone()], "Canon", &["Old HP".into()]), ("printer.offline", vec!["Old HP".to_string()]));
        assert_eq!(printer_verdict(&[old.clone(), canon.clone()], "Canon", &["Old HP".into()]).0, "printer.ready");
        // The default is the one switched off: said, not flipped.
        assert_eq!(printer_verdict(&[old.clone(), canon.clone()], "Old HP", &[]), ("printer.off", vec!["Old HP".to_string()]));
        let off_no_flag = json!({"name": "USB", "status": 7, "detected": 9, "attributes": 0, "offline": false, "reachable": null});
        assert_eq!(printer_verdict(&[off_no_flag], "USB", &[]).0, "printer.off");
        // "Use printer offline" on the default, and it answers: turned off.
        let on = printer("Canon", 3, true, json!(true));
        assert_eq!(printer_verdict(&[on, old.clone()], "Canon", &[]), ("printer.offline", vec!["Canon".to_string()]));
        // Paused only matters in use.
        let paused = printer("Lab", 8, false, Value::Null);
        assert_eq!(printer_verdict(&[paused.clone(), canon.clone()], "Canon", &[]).0, "printer.ready");
        assert_eq!(printer_verdict(&[paused, canon], "Lab", &[]).0, "printer.paused");
        assert_eq!(printer_verdict(&[], "", &[]).0, "printer.none");
    }

    #[test]
    fn printer_choice_lists_the_others() {
        let n = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(printer_choices(&n(&["HP", "Canon"]), None), Some(n(&["HP", "Canon"])));
        assert_eq!(printer_choices(&n(&["HP"]), None), None, "one printer: nothing to choose");
        assert_eq!(printer_choices(&n(&["HP", "Canon"]), Some("HP")), Some(n(&["Canon"])), "the one switched off is left out");
        assert_eq!(printer_choices(&n(&["HP"]), Some("HP")), None);
    }

    #[test]
    fn decoy_and_mode_questions() {
        let p = |n: &str, d: &str| json!({"name": n, "driver": d});
        // Printer names are translated by Windows ("Stampa su PDF"), driver names are not.
        let it = [p("Toshiba e-STUDIO 3015", "TOSHIBA Universal Printer 2"), p("Microsoft XPS Document Writer", "Microsoft XPS Document Writer v4"), p("Microsoft Stampa su PDF", "Microsoft Print To PDF")];
        assert_eq!(safe_decoy(&it).as_deref(), Some("Microsoft Stampa su PDF"));
        assert_eq!(safe_decoy(&it[..2]).as_deref(), Some("Microsoft XPS Document Writer"), "XPS when PDF is missing");
        assert_eq!(safe_decoy(&it[..1]), None);
        assert_eq!(PrinterMode::parse("windows_manages"), Some(PrinterMode::WindowsManages));
        assert_eq!(PrinterMode::parse("off"), None);
        let q = printer_mode_question(PrinterMode::Decoy, Some("Microsoft Print to PDF"), "Toshiba", true);
        assert!(q.contains("Save window") && q.ends_with("window."), "{q}");
        let old = printer_mode_question(PrinterMode::Decoy, Some("Samsung ML-2160"), "Toshiba", false);
        assert!(old.contains("\"Samsung ML-2160\"") && old.contains("print if it is switched on again"), "the honest warning: {old}");
        assert!(printer_mode_question(PrinterMode::Fixed, None, "Toshiba e-STUDIO 3015", false).starts_with("Keep \"Toshiba e-STUDIO 3015\""));
        assert!(printer_mode_question(PrinterMode::WindowsManages, None, "x", false).contains("last printer you used"));
        // Every question one short line in each language, a long printer name cut (the Italian test: 210 to 230).
        let long = "HP Color LaserJet Pro MFP M479fdw (Ufficio secondo piano)";
        for (mode, t, v) in [(PrinterMode::WindowsManages, None, false), (PrinterMode::Fixed, Some(long), false), (PrinterMode::Fixed, None, false), (PrinterMode::Decoy, Some(long), true), (PrinterMode::Decoy, Some(long), false)] {
            let q = printer_mode_question(mode, t, long, v);
            assert!(crate::fits_short(&q) && q.ends_with('?') == (mode != PrinterMode::Decoy), "{q}");
            for l in crate::i18n::locales().into_iter().filter(|l| *l != "en") {
                assert_ne!(crate::i18n::tr(&q, l), q, "{l} translates {q}");
            }
        }
    }

    #[test]
    fn virtual_printers() {
        assert!(is_virtual("PORTPROMPT:", "Microsoft Print To PDF"));
        assert!(is_virtual("PORTPROMPT:", "Microsoft XPS Document Writer v4"));
        assert!(is_virtual("nul:", "Microsoft Software Printer Driver"), "OneNote (Desktop)");
        assert!(is_virtual("Microsoft.Office.OneNote_16001.14326.21802.0_x64__8wekyb3d8bbwe_microsoft.onenoteim_S-1-5-21", "Microsoft Software Printer Driver"));
        assert!(is_virtual("SHRFAX:", "Microsoft Shared Fax Driver"));
        assert!(is_virtual("Documents\\*.pdf", "Adobe PDF Converter"));
        assert!(!is_virtual("C:\\autoheal-lab\\labprinter.prn", "Microsoft IPP Class Driver"));
        assert!(!is_virtual("WSD-1234", "HP LaserJet"));
        assert!(!is_virtual("192.168.1.20", "Canon Generic Plus PCL6"));
    }

    /// A Windows printer list as the probe reads it (Win32_Printer), reduced to the real printers' names.
    fn real_names(all: &[Value]) -> Vec<String> {
        all.iter()
            .filter(|p| !is_virtual(p["port"].as_str().unwrap(), p["driver"].as_str().unwrap()))
            .map(|p| p["name"].as_str().unwrap().to_string())
            .collect()
    }

    /// Most PCs have the virtual printers: they never make the check ask. Only a default that is off or missing, or the
    /// user asking for another printer, does.
    #[test]
    fn printer_question_only_when_needed() {
        let p = |name: &str, port: &str, driver: &str, reachable: Value| json!({"name": name, "port": port, "driver": driver, "status": 3, "detected": 0, "attributes": 0, "offline": false, "reachable": reachable});
        let virt = [
            p("Microsoft Print to PDF", "PORTPROMPT:", "Microsoft Print To PDF", Value::Null),
            p("Microsoft XPS Document Writer", "PORTPROMPT:", "Microsoft XPS Document Writer v4", Value::Null),
            p("OneNote (Desktop)", "nul:", "Microsoft Software Printer Driver", Value::Null),
            p("Fax", "SHRFAX:", "Microsoft Shared Fax Driver", Value::Null),
        ];
        let hp = p("HP LaserJet", "192.168.1.20", "HP Universal Printing PCL 6", json!(true));
        let canon = p("Canon", "WSD-77", "Canon Generic Plus PCL6", Value::Null);
        let real_of = |all: &[Value]| all.iter().filter(|x| real_names(all).iter().any(|n| x["name"] == n.as_str())).cloned().collect::<Vec<_>>();

        // Only virtual printers besides the default: healthy, no question and nothing to offer.
        let all = [vec![hp.clone()], virt.to_vec()].concat();
        assert_eq!(printer_verdict(&real_of(&all), "HP LaserJet", &[]).0, "printer.ready");
        assert_eq!(printer_offer(&real_names(&all), "HP LaserJet", None), PrinterOffer::None);

        // The default works and another real printer exists: healthy, with "Use a different printer".
        let all = [vec![hp.clone(), canon.clone()], virt.to_vec()].concat();
        assert_eq!(printer_verdict(&real_of(&all), "HP LaserJet", &[]).0, "printer.ready");
        assert_eq!(printer_offer(&real_names(&all), "HP LaserJet", None), PrinterOffer::Option(vec!["HP LaserJet".into(), "Canon".into()]));
        // ... and the question only once the user asks for it; their pick that is already the default: nothing to do.
        assert_eq!(printer_offer(&real_names(&all), "HP LaserJet", Some("")), PrinterOffer::Ask("printer.choose"));
        assert_eq!(printer_offer(&real_names(&all), "HP LaserJet", Some("Canon")), PrinterOffer::Ask("printer.choose"));
        assert!(matches!(printer_offer(&real_names(&all), "HP LaserJet", Some("HP LaserJet")), PrinterOffer::Option(_)));

        // The default is off and another real printer exists: the question, without the one that is off.
        let off = p("HP LaserJet", "192.168.1.20", "HP Universal Printing PCL 6", json!(false));
        let all = [vec![off, canon.clone()], virt.to_vec()].concat();
        assert_eq!(printer_verdict(&real_of(&all), "HP LaserJet", &[]), ("printer.off", vec!["HP LaserJet".to_string()]));
        assert_eq!(printer_choices(&real_names(&all), Some("HP LaserJet")), Some(vec!["Canon".to_string()]));

        // The default is a virtual printer with two real ones to pick from: asked (with one, it is set by itself).
        let all = [vec![hp, canon], virt.to_vec()].concat();
        assert_eq!(printer_offer(&real_names(&all), "Microsoft Print to PDF", None), PrinterOffer::Ask("printer.no_default"));
    }
}
