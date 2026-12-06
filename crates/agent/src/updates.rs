//! Updates: is this computer behind, and starting them after the user's yes. Reading is read-only and time-bounded
//! on every OS (Windows Update's own dates and an offline search of its cache; apt's simulation and logs; Software
//! Update's preferences and install history, a real check only when the last one is old). The rule `updates.outdated`
//! decides without a model: paused, switched off, updates waiting, or no update installed in about 45 days (unless a
//! check in the last week found nothing waiting). `start_updates` asks first (`repair::offer`), then starts them:
//! Windows Update's scan (resuming paused updates, the service back on), apt (update, upgrade), or Software Update.
//!
//! This file is the part every OS shares and tests run anywhere: the readers' parsers, the rule, the plan and the
//! answers. Reading the system is the machine's (win.rs, linux.rs, macos.rs; sim.rs from a scenario), through `Exec`.

use crate::agent::Os;
use crate::repair::{Exec, Plan, Time, Undo};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::LazyLock;

/// No update installed for this long: behind (Windows has monthly updates; a Mac gets security data more often).
pub const STALE_DAYS: u64 = 45;
/// A check this recent that found nothing waiting beats an old last install (nothing new came out since).
pub const FRESH_CHECK_DAYS: u64 = 7;

pub const OUTDATED: &str = "updates.outdated";
pub const CURRENT: &str = "updates.current";
pub const RESTART: &str = "updates.restart";
pub const UNKNOWN: &str = "updates.unknown";

pub const UP_TO_DATE: &str = "This computer is up to date.";
const RESTART_LINE: &str = "Updates are installed: restart the computer to finish them.";
pub const UNKNOWN_LINE: &str = "The update status of this computer can't be read.";

/// What the system says about its updates. None: it couldn't be read.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    /// windows_update, apt, softwareupdate; empty: no update system Autoheal reads.
    pub manager: String,
    pub last_install_days: Option<u64>,
    pub last_check_days: Option<u64>,
    /// Updates known to wait (the last check's, not a new download).
    pub pending: Option<u64>,
    pub pending_names: Vec<String>,
    pub paused: bool,
    pub paused_until: Option<String>,
    /// Windows: the registry values that pause updates (what resuming removes).
    pub pause_values: Vec<String>,
    /// Automatic updates switched off (the service, a policy, the automatic check, apt's periodic update).
    pub off: bool,
    /// Windows: the Windows Update service is disabled.
    pub service_disabled: bool,
    /// Installed updates wait for a restart.
    pub restart: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    Paused,
    Off,
    Pending,
    Stale,
}

impl Reason {
    pub fn sentence(self) -> &'static str {
        match self {
            Reason::Paused => "Updates are paused.",
            Reason::Off => "Automatic updates are switched off.",
            Reason::Pending => "Updates are waiting to be installed.",
            Reason::Stale => "No update was installed in the last 45 days.",
        }
    }
    fn name(self) -> &'static str {
        match self {
            Reason::Paused => "paused",
            Reason::Off => "off",
            Reason::Pending => "pending",
            Reason::Stale => "stale",
        }
    }
}

/// The rule: `updates.outdated` with its reasons, else current (a known recent install, or a check that found
/// nothing), a restart to finish, or unknown (nothing to go on: never "up to date").
pub fn judge(s: &State) -> (&'static str, Vec<Reason>) {
    let checked_none = |max: u64| s.pending == Some(0) && s.last_check_days.is_some_and(|d| d <= max);
    let mut r = vec![];
    if s.paused {
        r.push(Reason::Paused);
    }
    if s.off {
        r.push(Reason::Off);
    }
    if s.pending.is_some_and(|n| n > 0) {
        r.push(Reason::Pending);
    }
    let stale = match s.last_install_days {
        Some(d) => d > STALE_DAYS,
        None => s.last_check_days.is_some_and(|d| d > STALE_DAYS),
    };
    if stale && !checked_none(FRESH_CHECK_DAYS) {
        r.push(Reason::Stale);
    }
    let id = if !r.is_empty() {
        OUTDATED
    } else if s.restart {
        RESTART
    } else if s.last_install_days.is_some() || checked_none(STALE_DAYS) {
        CURRENT
    } else {
        UNKNOWN
    };
    (id, r)
}

/// `check_updates`' answer: the rule's id, up_to_date (null: unknown), one line, the reasons and what was read.
pub fn report(s: &State) -> Value {
    let (id, reasons) = judge(s);
    let summary = match id {
        OUTDATED => reasons.iter().map(|r| r.sentence()).collect::<Vec<_>>().join(" "),
        CURRENT => UP_TO_DATE.into(),
        RESTART => RESTART_LINE.into(),
        _ => UNKNOWN_LINE.into(),
    };
    let up = match id {
        CURRENT => json!(true),
        OUTDATED | RESTART => json!(false),
        _ => Value::Null,
    };
    json!({"id": id, "up_to_date": up, "summary": summary, "reasons": reasons.iter().map(|r| r.name()).collect::<Vec<_>>(), "evidence": s})
}

fn argv(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

/// Windows' pause values (`PauseUpdatesExpiryTime`...): only such names reach `reg delete`.
static PAUSE_NAME: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"^Pause[A-Za-z]{1,40}$").expect("PAUSE_NAME is valid"));
const UX_KEY: &str = r"HKLM\SOFTWARE\Microsoft\WindowsUpdate\UX\Settings";

/// `start_updates` checked: what the question says (the first reason), what a yes runs. Err: why it can't.
pub fn plan(os: Os, s: &State) -> Result<Plan, String> {
    let (_, reasons) = judge(s);
    let first = reasons.first().copied().unwrap_or(Reason::Pending).sentence();
    let base = Plan {
        tool: "start_updates",
        args: json!({}),
        app: first.into(),
        verb: "Install them now?",
        steps: vec![],
        undo: Undo::No,
        verify_as_user: None,
        verify: None,
        time: Time::Minutes,
        internet: true,
        before: String::new(),
        why: String::new(),
    };
    match os {
        Os::Linux if s.manager == "apt" => Ok(Plan {
            steps: vec![crate::repair::apt_get(&["update"]), crate::repair::apt_get(&["upgrade", "--with-new-pkgs"])],
            verify: Some(argv(&["apt-get", "-q", "check"])),
            time: Time::Hour,
            why: "Autoheal installs every waiting update with apt. Settings files you changed are kept.".into(),
            ..base
        }),
        Os::Linux => Err("Autoheal installs updates on Linux only with apt.".into()),
        Os::Windows => {
            let mut steps: Vec<Vec<String>> = vec![];
            if s.paused {
                steps.extend(s.pause_values.iter().filter(|n| PAUSE_NAME.is_match(n)).map(|n| argv(&["reg.exe", "delete", UX_KEY, "/v", n, "/f"])));
            }
            if s.service_disabled {
                steps.push(argv(&["sc.exe", "config", "wuauserv", "start=", "demand"]));
            }
            // Undocumented by Microsoft, but what Settings' "Check for updates" runs: scan, download, install.
            steps.push(argv(&["UsoClient.exe", "StartInteractiveScan"]));
            Ok(Plan {
                steps,
                why: "Autoheal resumes paused updates, switches the Windows Update service back on if it is off, and starts Windows Update, which installs the updates in the background.".into(),
                ..base
            })
        }
        Os::MacOs => Ok(Plan {
            verb: "Open Software Update to install them?",
            // A forced check as root, then Software Update for the signed-in user: installing macOS needs their password.
            steps: vec![argv(&["/usr/sbin/softwareupdate", "--background"]), argv(&["@open-updates"])],
            undo: Undo::NotNeeded,
            time: Time::Seconds,
            why: "Autoheal starts a check for updates and opens Software Update. Installing macOS updates needs your password.".into(),
            ..base
        }),
    }
}

/// The chat line after the yes (`repair::apply`): what really happened, an install or a start.
pub fn done(p: &Plan, verified: Option<bool>) -> &'static str {
    match p.steps.last().map(|s| s[0].as_str()) {
        Some("UsoClient.exe") => "Windows Update is now looking for updates and installs them.",
        Some("@open-updates") => "Software Update is open: click Update Now to install the updates.",
        _ if verified == Some(false) => "Autoheal installed the updates, but some programs are missing parts they need.",
        _ => "The updates are installed.",
    }
}

/// `start_updates` on any machine: `s` read just now. Up to date, a restart or unknown: nothing to start. Without the
/// user's yes (`agreed`, set only by the service) it asks; with it, it runs the plan (`exec`: as root/SYSTEM; the Mac
/// maps `@open-updates` to the signed-in user).
pub fn start(os: Os, s: &State, args: &Value, exec: &mut Exec) -> Value {
    let (id, _) = judge(s);
    match id {
        CURRENT => return json!({"outcome": "skipped", "summary": UP_TO_DATE}),
        RESTART => return json!({"outcome": "skipped", "summary": RESTART_LINE}),
        UNKNOWN => return json!({"outcome": "refused", "summary": UNKNOWN_LINE}),
        _ => {}
    }
    let p = match plan(os, s) {
        Ok(p) => p,
        Err(e) => return json!({"outcome": "refused", "summary": e}),
    };
    if args["agreed"] != true {
        let mut o = crate::repair::offer(&p, None);
        if let Some(w) = which(s) {
            o["needs_user"]["offer"]["which"] = json!(w);
        }
        return o;
    }
    let d = crate::repair::apply(&p, exec, &mut |_: &[String]| -> Result<String, String> { Err("no check as the user".into()) });
    json!({"outcome": if d.ok { "applied" } else { "failed" }, "summary": d.summary, "details": d.details, "verified": d.verified})
}

/// Room for the names in `which`: the line and the offer after it stay about one short line.
const WHICH_ROOM: usize = 48;

/// "Which?" about the offer (`agent::about_offer`): the waiting updates by name, the first that fit in
/// `WHICH_ROOM` (always one), the rest counted. None: no names were read.
pub fn which(s: &State) -> Option<String> {
    let names: Vec<&str> = s.pending_names.iter().map(|n| n.trim()).filter(|n| !n.is_empty()).collect();
    let mut shown = 1;
    while shown < names.len().min(3) && names[..=shown].iter().map(|n| n.len() + 2).sum::<usize>() <= WHICH_ROOM {
        shown += 1;
    }
    let total = (s.pending.unwrap_or(0) as usize).max(names.len());
    let more = total.checked_sub(shown).filter(|_| !names.is_empty())?;
    // One list value, "A, B and C": each language joins it with its own "and" (`[words]`).
    let (head, last) = (names[..shown - 1].join(", "), names[shown - 1]);
    let list = if more > 0 || head.is_empty() { names[..shown].join(", ") } else { format!("{head} and {last}") };
    Some(if more > 0 { format!("Waiting to install: {list} and {more} more.") } else { format!("Waiting to install: {list}.") })
}

/// The user asks whether to update, or whether the computer is up to date (any language Autoheal speaks). Drivers,
/// firmware and one app's update are other questions.
// shortcut: cue phrases, misses unusual wordings (the claims guard still catches an unchecked "up to date").
pub fn asks(text: &str) -> bool {
    static Q: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(concat!(
            r"(?i)\b(should i update|do i (need|have) to update|needs? (an? )?updat|any (new )?updates|updates? (available|pending|waiting)|up[ -]to[ -]date|check (for )?updates|install (the |all |my )?updates|update (my|the|this) (computer|pc|laptop|mac|macbook|system|windows|macos|ubuntu|linux)|(are|is) there (any )?updates|windows update|software ?update",
            r"|aggiornar\w*|aggiornat[oaie]|aggiornament\w*",
            r"|aktualisier\w*|updaten|auf dem neuesten stand|updates? (installieren|suchen|verfügbar)|softwareaktualisierung)",
            r"|обнов(ить|лять|лени|лён|лен)",
        ))
        .expect("updates question is valid")
    });
    static OTHER: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"(?i)driver|treiber|драйвер|bios|firmware|\bapps?\b|browser|firefox|chrome|edge|zoom|teams|whatsapp|spotify").expect("updates exclusion is valid"));
    Q.is_match(text) && !OTHER.is_match(text)
}

// ---- dates ----

/// Days since 1970-01-01 of a civil date (Howard Hinnant's algorithm).
fn civil_days(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// Days since 1970 of a date that starts YYYY-MM-DD; None if unreadable.
pub fn day(date: &str) -> Option<u64> {
    let d = date.trim().get(..10)?;
    let mut p = d.split('-').map(|x| x.parse::<i64>().ok());
    let (y, m, dd) = (p.next()??, p.next()??, p.next()??);
    if !(1..=12).contains(&m) || !(1..=31).contains(&dd) || y < 1980 {
        return None;
    }
    u64::try_from(civil_days(y, m, dd)).ok()
}

/// Days from a date that starts YYYY-MM-DD (any time after it) to `today` (days since 1970); None if unreadable or
/// in the future.
pub fn days_between(date: &str, today: u64) -> Option<u64> {
    today.checked_sub(day(date)?)
}

/// Days since 1970 now.
pub fn today() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() / 86_400).unwrap_or(0)
}

// ---- Windows ----

/// One JSON line: Windows Update's last install and search (in days), the newest hotfix, pause values and their end,
/// the service and policy, a restart waiting, and an offline search of the cached catalog (no download; 25 s at most).
pub const WINDOWS_SCRIPT: &str = r#"$o = [ordered]@{}
$now = (Get-Date).ToUniversalTime()
function Days($d) { if ($d -and $d.Year -gt 2000) { [int][Math]::Floor(($now - $d.ToUniversalTime()).TotalDays) } else { $null } }
try { $r = (New-Object -ComObject Microsoft.Update.AutoUpdate).Results; $o.install = Days $r.LastInstallationSuccessDate; $o.search = Days $r.LastSearchSuccessDate } catch {}
try { $h = Get-HotFix -ErrorAction SilentlyContinue | Where-Object { $_.InstalledOn } | Sort-Object InstalledOn -Descending | Select-Object -First 1; if ($h) { $o.hotfix = Days $h.InstalledOn } } catch {}
$o.pause_values = @(); $pu = $null
$ux = Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\WindowsUpdate\UX\Settings' -ErrorAction SilentlyContinue
if ($ux) { foreach ($n in @($ux.PSObject.Properties.Name | Where-Object { $_ -like 'Pause*' })) { $o.pause_values += $n; if ($n -like '*End*' -or $n -like '*Expiry*') { try { $t = [datetime]::Parse([string]$ux.$n, [Globalization.CultureInfo]::InvariantCulture).ToUniversalTime(); if ($t -gt $now -and (-not $pu -or $t -gt $pu)) { $pu = $t } } catch {} } } }
if ($pu) { $o.paused_until = $pu.ToString('yyyy-MM-dd') }
$svc = Get-Service wuauserv -ErrorAction SilentlyContinue
$o.service_disabled = [bool]($svc -and "$($svc.StartType)" -eq 'Disabled')
$pol = Get-ItemProperty 'HKLM:\SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate\AU' -ErrorAction SilentlyContinue
$o.policy_off = [bool]($pol -and $pol.NoAutoUpdate -eq 1)
$o.restart = Test-Path 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\WindowsUpdate\Auto Update\RebootRequired'
try {
  $j = Start-Job { $s = (New-Object -ComObject Microsoft.Update.Session).CreateUpdateSearcher(); $s.Online = $false; @($s.Search("IsInstalled=0 and IsHidden=0 and Type='Software'").Updates | Where-Object { -not $_.BrowseOnly } | ForEach-Object { $_.Title }) }
  if ((Wait-Job $j -Timeout 25) -and $j.State -eq 'Completed') { $t = @(Receive-Job $j -ErrorAction SilentlyContinue); $o.pending = $t.Count; $o.titles = @($t | Select-Object -First 5) }
  Remove-Job $j -Force -ErrorAction SilentlyContinue
} catch {}
$o | ConvertTo-Json -Compress"#;

fn strs(v: &Value) -> Vec<String> {
    match v {
        Value::String(s) => vec![s.clone()],
        Value::Array(a) => a.iter().filter_map(Value::as_str).map(String::from).collect(),
        _ => vec![],
    }
}

/// `WINDOWS_SCRIPT`'s line.
pub fn windows_state(v: &Value) -> State {
    let d = |k: &str| v[k].as_u64();
    let disabled = v["service_disabled"] == true;
    State {
        manager: "windows_update".into(),
        last_install_days: [d("install"), d("hotfix")].into_iter().flatten().min(),
        last_check_days: d("search"),
        pending: d("pending"),
        pending_names: strs(&v["titles"]).into_iter().take(5).collect(),
        paused: v["paused_until"].is_string(),
        paused_until: v["paused_until"].as_str().map(String::from),
        pause_values: strs(&v["pause_values"]).into_iter().filter(|n| PAUSE_NAME.is_match(n)).collect(),
        off: disabled || v["policy_off"] == true,
        service_disabled: disabled,
        restart: v["restart"] == true,
    }
}

// ---- Linux (apt) ----

/// apt's summary line, before (`N upgraded, M newly installed, ...`) and since apt 3.0 (`Upgrading: N, Installing: M, ...`).
static APT_SUMMARY: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"(?m)^\s*(?:(\d+) upgraded, (\d+) newly installed|Upgrading: (\d+), Installing: (\d+)),").unwrap());

/// `apt-get -s upgrade`: the packages it would upgrade. None when apt's summary is missing or counts more packages
/// than the `Inst` lines there (the output was cut): a count that can't be trusted is no count.
pub fn apt_pending(sim: &str) -> Option<Vec<String>> {
    let c = APT_SUMMARY.captures(sim)?;
    let total: usize = (1..=4).filter_map(|i| c.get(i)?.as_str().parse::<usize>().ok()).sum();
    let names: Vec<String> = sim.lines().filter_map(|l| l.strip_prefix("Inst ")).filter_map(|l| l.split_whitespace().next()).map(String::from).collect();
    (names.len() >= total && !sim.contains("[output truncated]")).then_some(names)
}

/// A file's text; a rotated log (`.gz`) unpacked.
pub fn read_log(path: &str) -> Option<String> {
    unpack(path, &std::fs::read(path).ok()?)
}

fn unpack(path: &str, bytes: &[u8]) -> Option<String> {
    if !path.ends_with(".gz") {
        return Some(String::from_utf8_lossy(bytes).into_owned());
    }
    let mut out = vec![];
    std::io::Read::read_to_end(&mut flate2::read::GzDecoder::new(bytes), &mut out).ok()?;
    Some(String::from_utf8_lossy(&out).into_owned())
}

/// A log and its rotations, newest first (logrotate keeps 12, the older ones gzipped).
fn rotations(log: &str) -> impl Iterator<Item = String> + '_ {
    [log.to_string(), format!("{log}.1")].into_iter().chain((1..=12).map(move |n| format!("{log}.{n}.gz")))
}

/// /var/log/apt/history.log: the start date of the last run that upgraded something.
pub fn apt_last_upgrade(log: &str) -> Option<String> {
    log.split("\n\n").filter(|e| e.lines().any(|l| l.starts_with("Upgrade:"))).filter_map(|e| e.lines().find_map(|l| l.strip_prefix("Start-Date:")).map(|d| d.trim().to_string())).last()
}

/// /var/log/dpkg.log: the date of the last upgrade line.
pub fn dpkg_last_upgrade(log: &str) -> Option<String> {
    log.lines().filter(|l| l.split_whitespace().nth(2) == Some("upgrade")).last().map(|l| l.chars().take(10).collect())
}

/// `apt-config dump APT::Periodic`: the daily package-list update switched off ("0").
pub fn apt_periodic_off(dump: &str) -> bool {
    dump.lines().any(|l| l.trim_start().starts_with("APT::Periodic::Update-Package-Lists ") && l.contains("\"0\""))
}

/// Reads apt: the simulation (offline, from the package lists already there), the last list update, the last upgrade
/// in apt's or dpkg's logs (rotated ones too; else the newest file in dpkg's package database), the periodic update and
/// a restart waiting. `read`: a file's text (`read_log`); `age`: its age in days (a folder: its newest file's).
/// A simulation that can't be counted reads as nothing: unknown, never "up to date".
pub fn linux_state(exec: &mut Exec, read: &dyn Fn(&str) -> Option<String>, age: &dyn Fn(&str) -> Option<u64>, today: u64) -> State {
    let mut s = State::default();
    let Ok(sim) = exec(&argv(&["apt-get", "-s", "-q", "-o", "Debug::NoLocking=1", "upgrade"])) else { return s };
    s.manager = "apt".into();
    let Some(pending) = apt_pending(&sim) else { return s };
    s.pending = Some(pending.len() as u64);
    s.pending_names = pending.into_iter().take(5).collect();
    s.last_check_days = ["/var/lib/apt/periodic/update-success-stamp", "/var/cache/apt/pkgcache.bin"].iter().find_map(|p| age(p));
    s.last_install_days = rotations("/var/log/apt/history.log")
        .find_map(|p| read(&p).and_then(|t| apt_last_upgrade(&t)))
        .or_else(|| rotations("/var/log/dpkg.log").find_map(|p| read(&p).and_then(|t| dpkg_last_upgrade(&t))))
        .and_then(|d| days_between(&d, today))
        .or_else(|| age("/var/lib/dpkg/info"));
    s.off = exec(&argv(&["apt-config", "dump", "APT::Periodic"])).is_ok_and(|d| apt_periodic_off(&d));
    s.restart = read("/var/run/reboot-required").is_some();
    s
}

// ---- macOS ----

/// A top-level value of `defaults read` output (its keys are indented 4 spaces), unquoted.
pub fn defaults_value(text: &str, key: &str) -> Option<String> {
    text.lines().find_map(|l| l.strip_prefix("    ")?.strip_prefix(key)?.strip_prefix(" = ").map(|v| v.trim_end_matches(';').trim().trim_matches('"').to_string()))
}

/// The lines of a top-level array or dictionary of `defaults read` output.
fn defaults_block<'a>(text: &'a str, key: &str) -> Vec<&'a str> {
    let head = format!("    {key} = ");
    text.lines().skip_while(|l| !l.starts_with(&head)).skip(1).take_while(|l| !(l.starts_with("    )") || l.starts_with("    }"))).collect()
}

/// RecommendedUpdates' names, without a new major macOS (an upgrade the user chooses, not a missed update). None: no
/// such list.
pub fn mac_recommended(prefs: &str) -> Option<Vec<String>> {
    if !prefs.lines().any(|l| l.starts_with("    RecommendedUpdates = ")) {
        return None;
    }
    let (mut out, mut name, mut major) = (vec![], None::<String>, false);
    for l in defaults_block(prefs, "RecommendedUpdates") {
        let t = l.trim();
        if let Some(v) = t.strip_prefix("\"Display Name\" = ") {
            name = Some(v.trim_end_matches(';').trim_matches('"').to_string());
        } else if t.starts_with("Identifier = ") {
            major = t.contains("_major");
        } else if t.starts_with('}') {
            if let Some(n) = name.take().filter(|_| !major) {
                out.push(n);
            }
            major = false;
        }
    }
    Some(out)
}

/// The dates in InstallHistory.plist (as XML) of what Software Update or the macOS installer installed.
pub fn mac_history(xml: &str) -> Vec<String> {
    let tag = |d: &str, key: &str, t: &str| -> Option<String> {
        let rest = &d[d.find(&format!("<key>{key}</key>"))?..];
        let (open, close) = (format!("<{t}>"), format!("</{t}>"));
        let a = rest.find(&open)? + open.len();
        Some(rest[a..a + rest[a..].find(&close)?].to_string())
    };
    xml.split("<dict>")
        .filter(|d| tag(d, "processName", "string").is_some_and(|p| matches!(p.as_str(), "softwareupdated" | "Software Update" | "SoftwareUpdate" | "macOS Installer")))
        .filter_map(|d| tag(d, "date", "date"))
        .collect()
}

const MAC_PREFS: &str = "/Library/Preferences/com.apple.SoftwareUpdate";

/// Reads Software Update: its preferences (last check, what it recommends, the automatic check), a real check first
/// when the last one is over a week old (`softwareupdate --list`: the caller bounds it), and the install history.
pub fn macos_state(exec: &mut Exec, today: u64) -> State {
    let mut prefs = exec(&argv(&["/usr/bin/defaults", "read", MAC_PREFS])).unwrap_or_default();
    let checked = |p: &str| ["LastFullSuccessfulDate", "LastSuccessfulDate"].iter().filter_map(|k| defaults_value(p, k)).filter_map(|d| days_between(&d, today)).min();
    if checked(&prefs).is_none_or(|d| d > FRESH_CHECK_DAYS) && exec(&argv(&["/usr/sbin/softwareupdate", "--list"])).is_ok() {
        prefs = exec(&argv(&["/usr/bin/defaults", "read", MAC_PREFS])).unwrap_or(prefs);
    }
    let recommended = mac_recommended(&prefs);
    let mut installs: Vec<String> = defaults_block(&prefs, "InstallDateDictionary").iter().filter_map(|l| l.split_once(" = ").map(|(_, v)| v.trim_end_matches(';').trim_matches('"').to_string())).collect();
    if let Ok(x) = exec(&argv(&["/usr/bin/plutil", "-convert", "xml1", "-o", "-", "/Library/Receipts/InstallHistory.plist"])) {
        installs.extend(mac_history(&x));
    }
    State {
        manager: "softwareupdate".into(),
        last_install_days: installs.iter().filter_map(|d| days_between(d, today)).min(),
        last_check_days: checked(&prefs),
        pending: recommended.as_ref().map(|v| v.len() as u64).or_else(|| defaults_value(&prefs, "LastRecommendedUpdatesAvailable").and_then(|v| v.parse().ok())),
        pending_names: recommended.unwrap_or_default().into_iter().take(5).collect(),
        off: defaults_value(&prefs, "AutomaticCheckEnabled").as_deref() == Some("0"),
        ..State::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TODAY: u64 = 20_788; // 2026-12-01

    #[test]
    fn dates_count_days() {
        assert_eq!(civil_days(2026, 12, 1), TODAY as i64);
        assert_eq!(days_between("2026-11-30 17:47:50 +0000", TODAY), Some(1));
        assert_eq!(days_between("2026-11-23T13:00:20Z", TODAY), Some(8));
        assert_eq!(days_between("2026-09-01  10:11:12", TODAY), Some(91));
        assert_eq!(days_between("2027-01-01", TODAY), None, "the future");
        assert_eq!(days_between("garbage", TODAY), None);
    }

    fn st(f: impl FnOnce(&mut State)) -> State {
        let mut s = State { manager: "windows_update".into(), ..State::default() };
        f(&mut s);
        s
    }

    /// The rule, case by case.
    #[test]
    fn the_rule_decides_outdated_current_restart_unknown() {
        let outdated = |s: &State| judge(s).0 == OUTDATED;
        assert_eq!(judge(&st(|s| s.last_install_days = Some(90))), (OUTDATED, vec![Reason::Stale]));
        assert_eq!(judge(&st(|s| s.last_install_days = Some(10))).0, CURRENT);
        assert_eq!(judge(&st(|s| (s.last_install_days, s.pending) = (Some(3), Some(2)))), (OUTDATED, vec![Reason::Pending]));
        assert_eq!(judge(&st(|s| (s.last_install_days, s.paused) = (Some(3), true))), (OUTDATED, vec![Reason::Paused]));
        assert!(outdated(&st(|s| (s.last_install_days, s.off) = (Some(3), true))), "switched off");
        // An old install but a fresh check that found nothing: nothing came out since (a Mac between releases).
        assert_eq!(judge(&st(|s| (s.last_install_days, s.last_check_days, s.pending) = (Some(60), Some(2), Some(0)))).0, CURRENT);
        assert!(outdated(&st(|s| (s.last_install_days, s.last_check_days, s.pending) = (Some(60), Some(30), Some(0)))), "that check is too old");
        assert_eq!(judge(&st(|s| (s.last_install_days, s.restart) = (Some(1), true))).0, RESTART);
        // Nothing to go on is never "up to date".
        assert_eq!(judge(&st(|_| {})).0, UNKNOWN);
        assert_eq!(judge(&st(|s| s.pending = Some(0))).0, UNKNOWN, "a count without a check date");
        assert!(outdated(&st(|s| s.last_check_days = Some(200))), "no install known, no check for months");
        let r = report(&st(|s| (s.last_install_days, s.paused) = (Some(90), true)));
        assert_eq!((r["id"].as_str(), r["up_to_date"].as_bool(), r["summary"].as_str()), (Some(OUTDATED), Some(false), Some("Updates are paused. No update was installed in the last 45 days.")));
        assert_eq!(report(&st(|_| {}))["up_to_date"], Value::Null);
    }

    #[test]
    fn windows_line_parses() {
        let v = json!({"install": 70, "search": 1, "hotfix": 75, "pause_values": ["PauseUpdatesExpiryTime", "PauseFeatureUpdatesEndTime", "Evil; rm"], "paused_until": "2026-12-20", "service_disabled": false, "policy_off": false, "restart": false, "pending": 3, "titles": "2026-11 Cumulative Update for Windows 11"});
        let s = windows_state(&v);
        assert_eq!((s.last_install_days, s.last_check_days, s.pending, s.paused), (Some(70), Some(1), Some(3), true));
        assert_eq!(s.pause_values, ["PauseUpdatesExpiryTime", "PauseFeatureUpdatesEndTime"], "only pause value names");
        assert_eq!(s.pending_names, ["2026-11 Cumulative Update for Windows 11"], "one title comes as a string");
        assert_eq!(judge(&s).1, [Reason::Paused, Reason::Pending, Reason::Stale]);
        let off = windows_state(&json!({"install": null, "hotfix": 5, "service_disabled": true}));
        assert_eq!((off.last_install_days, off.off, off.service_disabled), (Some(5), true, true));
    }

    #[test]
    fn windows_plan_resumes_switches_on_and_scans() {
        let s = windows_state(&json!({"install": 90, "pause_values": ["PauseUpdatesExpiryTime"], "paused_until": "2026-12-20", "service_disabled": true}));
        let p = plan(Os::Windows, &s).unwrap();
        assert_eq!(p.steps, [argv(&["reg.exe", "delete", UX_KEY, "/v", "PauseUpdatesExpiryTime", "/f"]), argv(&["sc.exe", "config", "wuauserv", "start=", "demand"]), argv(&["UsoClient.exe", "StartInteractiveScan"])]);
        assert_eq!(crate::repair::question(&p), "Updates are paused. Install them now? A few minutes, needs the internet, can't be undone.");
        // Not paused: the stale values stay.
        let p = plan(Os::Windows, &st(|s| (s.last_install_days, s.pause_values) = (Some(90), vec!["PauseUpdatesExpiryTime".into()]))).unwrap();
        assert_eq!(p.steps, [argv(&["UsoClient.exe", "StartInteractiveScan"])]);
        assert_eq!(done(&p, None), "Windows Update is now looking for updates and installs them.");
    }

    #[test]
    fn start_asks_then_runs_and_never_starts_a_current_computer() {
        let mut ran: Vec<String> = vec![];
        let old = st(|s| s.last_install_days = Some(90));
        let mut exec = |a: &[String]| {
            ran.push(a.join(" "));
            Ok(String::new())
        };
        let ask = start(Os::Windows, &old, &json!({}), &mut exec);
        assert_eq!(ask["needs_user"]["kind"], crate::agent::ACTION_OFFER);
        assert_eq!(ask["needs_user"]["offer"]["tool"], "start_updates");
        let yes = start(Os::Windows, &old, &json!({"agreed": true}), &mut exec);
        assert_eq!((yes["outcome"].as_str(), yes["summary"].as_str()), (Some("applied"), Some("Windows Update is now looking for updates and installs them.")));
        let cur = start(Os::Windows, &st(|s| s.last_install_days = Some(3)), &json!({"agreed": true}), &mut exec);
        assert_eq!((cur["outcome"].as_str(), cur["summary"].as_str()), (Some("skipped"), Some(UP_TO_DATE)));
        assert_eq!(start(Os::Windows, &st(|_| {}), &json!({"agreed": true}), &mut exec)["outcome"], "refused");
        assert_eq!(ran, ["UsoClient.exe StartInteractiveScan"], "only the yes ran it");
    }

    #[test]
    fn apt_is_read_and_planned() {
        let sim = "Reading package lists...\n2 upgraded, 0 newly installed, 0 to remove and 0 not upgraded.\nInst libssl3 [3.0.2-0ubuntu1.15] (3.0.2-0ubuntu1.18 Ubuntu:22.04/jammy-security [arm64])\nInst openssl [3.0.2-0ubuntu1.15] (3.0.2-0ubuntu1.18 Ubuntu:22.04/jammy-security [arm64])\nConf libssl3 (3.0.2-0ubuntu1.18 Ubuntu:22.04/jammy-security [arm64])\n";
        assert_eq!(apt_pending(sim).unwrap(), ["libssl3", "openssl"]);
        let hist = "\nStart-Date: 2026-08-02  10:00:01\nCommandline: apt-get install vlc\nInstall: vlc:arm64 (3.0.16)\nEnd-Date: 2026-08-02  10:00:30\n\nStart-Date: 2026-07-01  09:00:00\nUpgrade: libc6:arm64 (2.35-0ubuntu3.7, 2.35-0ubuntu3.8)\nEnd-Date: 2026-07-01  09:01:00\n\nStart-Date: 2026-09-01  09:00:00\nCommandline: apt-get remove x\nRemove: x:arm64 (1)\n";
        assert_eq!(apt_last_upgrade(hist).as_deref(), Some("2026-07-01  09:00:00"), "an install or a removal is no update");
        assert_eq!(dpkg_last_upgrade("2026-10-01 08:00:00 install vlc:arm64 <none> 3\n2026-10-03 09:00:00 upgrade libc6:arm64 2.35 2.36\n2026-10-04 10:00:00 status installed libc6:arm64 2.36\n").as_deref(), Some("2026-10-03"));
        assert!(apt_periodic_off("APT::Periodic \"\";\nAPT::Periodic::Update-Package-Lists \"0\";\nAPT::Periodic::Unattended-Upgrade \"1\";\n"));
        assert!(!apt_periodic_off("APT::Periodic::Update-Package-Lists \"1\";\n"));
        let mut exec = |a: &[String]| match a[0].as_str() {
            "apt-get" => Ok(sim.to_string()),
            "apt-config" => Ok("APT::Periodic::Update-Package-Lists \"1\";".to_string()),
            _ => Err("no".to_string()),
        };
        let read = |p: &str| (p == "/var/log/apt/history.log").then(|| hist.to_string());
        let s = linux_state(&mut exec, &read, &|p: &str| (p == "/var/lib/apt/periodic/update-success-stamp").then_some(2), TODAY);
        assert_eq!((s.manager.as_str(), s.pending, s.last_check_days, s.last_install_days, s.off, s.restart), ("apt", Some(2), Some(2), Some(153), false, false));
        assert_eq!(judge(&s), (OUTDATED, vec![Reason::Pending, Reason::Stale]));
        let p = plan(Os::Linux, &s).unwrap();
        assert_eq!(p.steps[1][p.steps[1].len() - 2..], ["upgrade", "--with-new-pkgs"]);
        assert_eq!(crate::repair::question(&p), "Updates are waiting to be installed. Install them now? Up to an hour, needs the internet, can't be undone.");
        // No apt: nothing read, nothing planned, never "up to date".
        let none = linux_state(&mut |_: &[String]| Err("not found".to_string()), &|_: &str| None, &|_: &str| None, TODAY);
        assert_eq!((none.manager.as_str(), judge(&none).0), ("", UNKNOWN));
        assert!(plan(Os::Linux, &none).is_err());
    }

    /// The Jetson: 537 upgrades, ~130 KB of simulation, the first `Inst` line past 10 KB. Counted whole, or not at all.
    #[test]
    fn a_long_apt_simulation_is_counted_or_unknown() {
        let names: Vec<String> = (0..3000).map(|i| format!("libpackage-number-{i}")).collect();
        let head = format!("Reading package lists...\nThe following packages will be upgraded:\n  {}\n", names.join(" "));
        let inst: String = names.iter().map(|n| format!("Inst {n} [1.0-1] (1.0-2 Ubuntu:22.04/jammy-updates [arm64])\n")).collect();
        let conf: String = names.iter().map(|n| format!("Conf {n} (1.0-2 Ubuntu:22.04/jammy-updates [arm64])\n")).collect();
        let sim = format!("{head}3000 upgraded, 0 newly installed, 0 to remove and 2 not upgraded.\n{inst}{conf}");
        assert!(sim.find("\nInst ").unwrap() > 10_000);
        assert_eq!(apt_pending(&sim).map(|p| p.len()), Some(3000));
        let apt3 = format!("{head}Summary:\n  Upgrading: 3000, Installing: 0, Removing: 0, Not Upgrading: 2\n{inst}");
        assert_eq!(apt_pending(&apt3).map(|p| p.len()), Some(3000), "apt 3.0's summary");
        // Cut before the first Inst line (the old 4000-char cap), or inside them: unknown, never 0 pending.
        let cut = |n: usize| format!("{}\n[output truncated]", sim.chars().take(n).collect::<String>());
        assert_eq!(apt_pending(&cut(4000)), None);
        assert_eq!(apt_pending(&cut(sim.find("\nInst ").unwrap() + 5000)), None);
        assert_eq!(apt_pending("Reading package lists...\n"), None, "no summary");
        let mut exec = |_: &[String]| Ok(cut(4000));
        let s = linux_state(&mut exec, &|_: &str| Some("Start-Date: 2026-11-30  10:00:00\nUpgrade: x:arm64 (1, 2)\n".into()), &|_: &str| Some(0), TODAY);
        assert_eq!((s.manager.as_str(), s.pending, judge(&s).0), ("apt", None, UNKNOWN));
        assert_eq!(report(&s)["up_to_date"], Value::Null);
    }

    /// Right after logrotate history.log holds no upgrade: the gzipped rotations are read, else dpkg's database age.
    #[test]
    fn rotated_apt_logs_and_the_dpkg_database_date_the_last_upgrade() {
        use std::io::Write;
        let old = "Start-Date: 2026-11-20  09:00:00\nUpgrade: libc6:arm64 (2.35-0ubuntu3.7, 2.35-0ubuntu3.8)\nEnd-Date: 2026-11-20  09:01:00\n";
        let mut gz = flate2::write::GzEncoder::new(vec![], flate2::Compression::default());
        gz.write_all(old.as_bytes()).unwrap();
        let gz = gz.finish().unwrap();
        assert_eq!(unpack("/var/log/apt/history.log.1.gz", &gz).as_deref(), Some(old));
        assert_eq!(unpack("/var/log/apt/history.log", b"plain").as_deref(), Some("plain"));
        assert_eq!(unpack("/var/log/apt/history.log.2.gz", b"not gzip"), None);
        let sim = "0 upgraded, 0 newly installed, 0 to remove and 0 not upgraded.\n";
        let files = |p: &str| match p {
            "/var/log/apt/history.log" => Some(String::new()),
            "/var/log/apt/history.log.1.gz" => unpack(p, &gz),
            _ => None,
        };
        let s = linux_state(&mut |_: &[String]| Ok(sim.to_string()), &files, &|_: &str| None, TODAY);
        assert_eq!((s.pending, s.last_install_days), (Some(0), Some(11)));
        assert_eq!(judge(&s).0, CURRENT);
        let info = |p: &str| (p == "/var/lib/dpkg/info").then_some(60);
        let s = linux_state(&mut |_: &[String]| Ok(sim.to_string()), &|_: &str| None, &info, TODAY);
        assert_eq!(s.last_install_days, Some(60));
        assert_eq!(judge(&s), (OUTDATED, vec![Reason::Stale]));
    }

    /// Trimmed from a real Mac (2026-12-01): a check yesterday, Safari waiting, macOS 27 offered as an upgrade.
    const PREFS: &str = "{\n    AutomaticDownload = 1;\n    InstallDateDictionary =     {\n        25F84 = \"2026-07-13 22:54:22 +0000\";\n        25G342 = \"2026-11-23 12:52:34 +0000\";\n    };\n    LastFullSuccessfulDate = \"2026-11-30 17:47:50 +0000\";\n    LastRecommendedUpdatesAvailable = 1;\n    LastSuccessfulDate = \"2026-11-30 17:47:50 +0000\";\n    RecommendedUpdates =     (\n                {\n            \"Display Name\" = Safari;\n            \"Display Version\" = \"27.2\";\n            Identifier = \"Safari27.2TahoeAuto\";\n            \"Product Key\" = \"142-16640\";\n        },\n                {\n            \"Display Name\" = \"macOS 27.2.1\";\n            \"Display Version\" = \"27.2.1\";\n            Identifier = \"MSU_UPDATE_26B131_full_27.2.1_major\";\n            MobileSoftwareUpdate = 1;\n            \"Product Key\" = \"MSU_UPDATE_26B131_full_27.2.1_major\";\n        }\n    );\n    SplatEnabled = 1;\n}\n";
    const HISTORY: &str = "<array>\n\t<dict>\n\t\t<key>date</key>\n\t\t<date>2026-11-23T13:00:20Z</date>\n\t\t<key>displayName</key>\n\t\t<string>macOS 26.7.3</string>\n\t\t<key>processName</key>\n\t\t<string>softwareupdated</string>\n\t</dict>\n\t<dict>\n\t\t<key>date</key>\n\t\t<date>2026-11-29T08:11:35Z</date>\n\t\t<key>packageIdentifiers</key>\n\t\t<array>\n\t\t\t<string>com.autoheal.pkg</string>\n\t\t</array>\n\t\t<key>processName</key>\n\t\t<string>installer</string>\n\t</dict>\n</array>";

    #[test]
    fn mac_prefs_and_history_parse() {
        assert_eq!(defaults_value(PREFS, "LastSuccessfulDate").as_deref(), Some("2026-11-30 17:47:50 +0000"));
        assert_eq!(defaults_value(PREFS, "LastSuccessful"), None, "whole keys only");
        assert_eq!(mac_recommended(PREFS), Some(vec!["Safari".to_string()]), "a new major macOS is the user's choice");
        assert_eq!(mac_recommended("{\n    AutomaticDownload = 1;\n}\n"), None);
        assert_eq!(mac_history(HISTORY), ["2026-11-23T13:00:20Z"], "a package the user installed is no update");
        let mut asked = vec![];
        let mut exec = |a: &[String]| {
            asked.push(a[0].clone());
            match a[0].as_str() {
                "/usr/bin/defaults" => Ok(PREFS.to_string()),
                "/usr/bin/plutil" => Ok(HISTORY.to_string()),
                _ => Err("not here".to_string()),
            }
        };
        let s = macos_state(&mut exec, TODAY);
        assert_eq!((s.last_check_days, s.last_install_days, s.pending, s.off), (Some(1), Some(8), Some(1), false));
        assert!(!asked.iter().any(|a| a.contains("softwareupdate")), "a check yesterday needs no new one: {asked:?}");
        assert_eq!(judge(&s), (OUTDATED, vec![Reason::Pending]));
        let p = plan(Os::MacOs, &s).unwrap();
        assert_eq!(crate::repair::question(&p), "Updates are waiting to be installed. Open Software Update to install them? A few seconds, needs the internet.");
        // An old check: a real one first, bounded by the caller.
        let mut asked = vec![];
        let old = PREFS.replace("2026-11-30", "2026-10-01");
        let _ = macos_state(
            &mut |a: &[String]| {
                asked.push(a[0].clone());
                Ok(if a[0] == "/usr/bin/defaults" { old.clone() } else { String::new() })
            },
            TODAY,
        );
        assert!(asked.iter().any(|a| a == "/usr/sbin/softwareupdate"), "{asked:?}");
    }

    #[test]
    fn update_questions_in_every_language() {
        for t in ["should I update my computer?", "Is my PC up to date?", "are there any updates?", "devo aggiornare il computer?", "il mio pc è aggiornato?", "Soll ich den Computer aktualisieren?", "Ist mein Laptop auf dem neuesten Stand?", "нужно ли обновить компьютер?"] {
            assert!(asks(t), "{t}");
        }
        for t in ["should I update my graphics driver?", "Firefox says it needs an update", "my sound stopped after the update", "the printer doesn't print"] {
            assert!(!asks(t), "{t}");
        }
    }
}
