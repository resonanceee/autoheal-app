//! Windows probes/fixes. Data comes from Win32 (wlanapi, iphlpapi), the
//! registry and PowerShell *objects* (ConvertTo-Json) — never localized text.

pub mod audio;
pub mod battery;
pub mod bluetooth;
pub mod browser;
pub mod camera;
pub mod categories;
pub mod dispatch;
pub mod display;
pub mod dnswatch;
pub mod driver;
pub mod fixes;
pub mod health;
pub mod keyboard;
pub mod net;
pub mod pointer;
pub mod printer;
pub mod probes;
pub mod recover;
pub mod slow;
pub mod wlan;

use crate::engine::{Engine, Host, Rules};
use crate::journal::{Journal, Undo};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::net::Ipv4Addr;
use std::process::Command;

pub const RULES: &str = include_str!("../../../../rules/internet.toml");

/// Runs a PowerShell script; Err carries stderr (for evidence only, never parsed).
pub fn ps(script: &str) -> Result<String, String> {
    let full = format!(
        "$ErrorActionPreference='Stop';$ProgressPreference='SilentlyContinue';[Console]::OutputEncoding=[Text.Encoding]::UTF8\n{script}"
    );
    let utf16: Vec<u8> = full.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let out = Command::new(powershell_exe())
        .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-EncodedCommand", &base64(&utf16)])
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    } else {
        let err: String = String::from_utf8_lossy(&out.stderr).trim().chars().take(400).collect();
        if std::env::var_os("AUTOHEAL_DEBUG").is_some() {
            eprintln!("powershell failed: {err}\n--- script ---\n{script}");
        }
        Err(err)
    }
}

/// Script must emit exactly one object (use @{...}; arrays inside as @(...)).
pub fn ps_json(script: &str) -> Result<Value, String> {
    let out = ps(&format!("& {{\n{script}\n}} | ConvertTo-Json -Depth 6 -Compress"))?;
    if out.is_empty() { Ok(Value::Null) } else { serde_json::from_str(&out).map(crate::winlogic::ps_clean).map_err(|e| e.to_string()) }
}

/// Runs a PowerShell script of any length (fed on stdin: -EncodedCommand stops at the ~32k-character command line)
/// that answers with one line. Ok = that line, as soon as it is written: the process is then ended, since one that
/// used a runspace pool took seconds more to exit on the lab laptop. Killed after `limit`.
pub fn ps_long(script: &str, limit: std::time::Duration) -> Result<String, String> {
    use std::io::{BufRead, Read, Write};
    use std::process::Stdio;
    // stdin carries base64 (ASCII), so the console's input code page can't garble the script.
    let boot = "$ErrorActionPreference='Stop';$ProgressPreference='SilentlyContinue';[Console]::OutputEncoding=[Text.Encoding]::UTF8\n& ([scriptblock]::Create([Text.Encoding]::UTF8.GetString([Convert]::FromBase64String([Console]::In.ReadToEnd()))))";
    let utf16: Vec<u8> = boot.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let mut child = Command::new(powershell_exe())
        .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-EncodedCommand", &base64(&utf16)])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let (tx, rx) = std::sync::mpsc::channel();
    let stdout = child.stdout.take();
    std::thread::spawn(move || {
        // The first JSON line (a warning PowerShell printed first is skipped); empty at the end of the output.
        let mut lines = stdout.map(|o| std::io::BufReader::new(o).lines());
        let line = std::iter::from_fn(|| lines.as_mut()?.next()?.ok()).find(|l| l.trim_start().starts_with('{'));
        let _ = tx.send(line.unwrap_or_default());
    });
    let stderr = child.stderr.take();
    let err = std::thread::spawn(move || {
        let mut b = Vec::new();
        let _ = stderr.map(|mut e| e.read_to_end(&mut b));
        String::from_utf8_lossy(&b).trim().chars().take(400).collect::<String>()
    });
    let (input, data) = (child.stdin.take(), base64(script.as_bytes()));
    // In a thread too: a PowerShell that never reads its input must not hold up the timeout.
    std::thread::spawn(move || input.map(|mut i| i.write_all(data.as_bytes())));
    let got = rx.recv_timeout(limit);
    let _ = child.kill();
    let _ = child.wait();
    match got {
        Ok(line) if !line.trim().is_empty() => Ok(line.trim().to_string()),
        Ok(_) => Err(err.join().unwrap_or_default()),
        Err(_) => Err(format!("powershell killed after {} ms", limit.as_millis())),
    }
}

pub use crate::q;

/// The active power plan (lowercase GUID without braces, as Win32_PowerPlan's InstanceID has it) and one of its
/// settings on AC and on battery, None where it has none. In-process (powrprof): the WMI power classes take seconds.
pub fn power_setting(subgroup: &str, setting: &str) -> (Option<String>, Option<u32>, Option<u32>) {
    use windows::Win32::Foundation::{ERROR_SUCCESS, HLOCAL, LocalFree};
    use windows::Win32::System::Power::{PowerGetActiveScheme, PowerReadACValueIndex, PowerReadDCValueIndex};
    use windows::core::GUID;
    let (Ok(sub), Ok(set)) = (GUID::try_from(subgroup), GUID::try_from(setting)) else { return (None, None, None) };
    unsafe {
        let mut p: *mut GUID = std::ptr::null_mut();
        if PowerGetActiveScheme(None, &mut p) != ERROR_SUCCESS || p.is_null() {
            return (None, None, None);
        }
        let plan = *p;
        let _ = LocalFree(Some(HLOCAL(p as _)));
        let (mut ac, mut dc) = (0u32, 0u32);
        let ac_ok = PowerReadACValueIndex(None, Some(&plan), Some(&sub), Some(&set), &mut ac) == ERROR_SUCCESS;
        let dc_ok = PowerReadDCValueIndex(None, Some(&plan), Some(&sub), Some(&set), &mut dc) == ERROR_SUCCESS.0;
        (Some(format!("{plan:?}").to_lowercase()), ac_ok.then_some(ac), dc_ok.then_some(dc))
    }
}

/// `%SystemRoot%\System32\<rel>`. Command::new searches this exe's own folder before System32, so a bare
/// "powershell.exe" would run a copy planted next to the service binary.
pub fn sys32(rel: &str) -> std::path::PathBuf {
    std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into())).join("System32").join(rel)
}

pub fn powershell_exe() -> std::path::PathBuf {
    sys32(r"WindowsPowerShell\v1.0\powershell.exe")
}

fn base64(b: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::with_capacity(b.len().div_ceil(3) * 4);
    for c in b.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            s.push(if i <= c.len() { T[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
        }
    }
    s
}

/// Exit code of a System32 tool (pnputil, ipconfig); output ignored on purpose (localized).
pub fn exe(prog: &str, args: &[&str]) -> i32 {
    Command::new(sys32(prog)).args(args).output().ok().and_then(|o| o.status.code()).unwrap_or(-1)
}

#[derive(Deserialize, Debug, Clone)]
pub struct Adapter {
    pub name: String,
    pub if_index: u32,
    pub guid: String,
    pub pnp_id: String,
    pub admin_up: bool,
    pub medium: u32,
}

/// Remembered across runs: lets us find the Wi-Fi device/network after it vanished.
#[derive(Serialize, Deserialize, Default, Debug)]
pub struct State {
    pub last_ssid: Option<String>,
    pub wifi_instance_id: Option<String>,
    pub wifi_hardware_ids: Vec<String>,
}

impl State {
    fn path() -> std::path::PathBuf {
        crate::data_dir().join("state.json")
    }
    pub fn load() -> Self {
        std::fs::read_to_string(Self::path()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }
    pub fn save(&self) {
        let _ = std::fs::create_dir_all(crate::data_dir());
        let _ = std::fs::write(Self::path(), serde_json::to_string_pretty(self).unwrap_or_default());
    }
}

pub struct Ctx {
    /// `--iface`: only this adapter is probed or modified.
    pub iface: Option<String>,
    pub answers: HashMap<String, String>,
    pub state: State,
    pub wifi: Option<Adapter>,
    pub device: Value,
    pub ip: Option<Ipv4Addr>,
    pub gateway: Option<Ipv4Addr>,
    pub resolved: Option<Ipv4Addr>,
    /// SSID the association fixes should act on, chosen by the probe.
    pub target: Option<String>,
    pub auth_failed: bool,
    pub bad: Value,
    /// What the speed check measured in this run (`speed::ASK`): the router check judges the WiFi by it.
    pub speed: Option<crate::speed::Speed>,
}

impl Ctx {
    pub fn new(iface: Option<String>, answers: HashMap<String, String>) -> Self {
        Ctx {
            iface,
            answers,
            state: State::load(),
            wifi: None,
            device: Value::Null,
            ip: None,
            gateway: None,
            resolved: None,
            target: None,
            auth_failed: false,
            bad: Value::Null,
            speed: None,
        }
    }

    /// Re-reads the Wi-Fi adapter; called at the start of every diagnose round.
    pub fn refresh(&mut self) {
        let filter = match &self.iface {
            Some(n) => format!("Get-NetAdapter -Name {} -IncludeHidden -EA SilentlyContinue", q(n)),
            None => "Get-NetAdapter -IncludeHidden -EA SilentlyContinue | ? { $_.NdisPhysicalMedium -eq 9 -and $_.HardwareInterface }".into(),
        };
        let v = ps_json(&format!(
            "{filter} | select -First 1 | % {{ @{{name=$_.Name; if_index=$_.ifIndex; guid=$_.InterfaceGuid; pnp_id=$_.PnPDeviceID; admin_up=($_.AdminStatus -eq 1); medium=$_.NdisPhysicalMedium}} }}"
        ));
        self.wifi = v.ok().and_then(|v| serde_json::from_value(v).ok());
        self.ip = None;
        self.gateway = None;
        self.resolved = None;
        self.target = None;
        self.auth_failed = false;
        self.bad = Value::Null;
    }

    /// The Wi-Fi adapter, but only if it really is 802.11: the guard that keeps
    /// every mutating fix off the Ethernet adapter.
    pub fn wifi(&self) -> Result<&Adapter, String> {
        match &self.wifi {
            Some(a) if a.medium == 9 => Ok(a),
            Some(a) => Err(format!("refusing to touch {}: not a WiFi adapter", a.name)),
            None => Err("WiFi adapter not found".into()),
        }
    }

    pub fn wlan_guid(&self) -> Option<windows::core::GUID> {
        if let Some(g) = self.wifi.as_ref().and_then(|a| wlan::parse_guid(&a.guid)) {
            return Some(g);
        }
        if self.iface.is_some() {
            return None;
        }
        wlan::Wlan::open().ok()?.interfaces().ok()?.first().map(|i| i.guid)
    }
}

impl Host for Ctx {
    fn answer(&self, kind: &str) -> Option<String> {
        self.answers.get(kind).cloned()
    }
    fn answering(&self) -> bool {
        // The speed request is no answer to a question.
        self.answers.keys().any(|k| k != crate::speed::ASK)
    }
    fn undo(&mut self, undo: &Undo) -> Result<(), String> {
        match undo {
            Undo::Ps { script } => ps(script).map(|_| ()),
            Undo::File { path, backup } => std::fs::copy(backup, path).map(|_| ()).map_err(|e| e.to_string()),
            Undo::Radio { iface, on } => {
                let g = wlan::parse_guid(iface).ok_or("bad guid")?;
                wlan::Wlan::open().and_then(|w| w.set_radio(&g, *on)).map_err(|e| format!("win32 error {e}"))
            }
            Undo::Audio { endpoint, muted, volume } => audio::set_endpoint(endpoint, *muted, *volume),
            Undo::Driver { device, inf, version } => driver::restore(device, inf, version),
            Undo::Browser { exe, saved } => browser::undo(exe, saved),
            Undo::Exec { .. } => Err("not a Windows undo record".into()),
            Undo::Ui { .. } => Err("a setting changed in an app is put back through Autoheal's window".into()),
            Undo::UserFile { user, path } => recover::undo_copy(user, path),
            Undo::UserTree { user, path, files, dirs } => recover::undo_tree(user, path, files, dirs),
            Undo::Trash { user, items } => crate::trash::undo(user, items),
            Undo::WlanProfile { iface, name, xml } => {
                let g = wlan::parse_guid(iface).ok_or("bad guid")?;
                let w = wlan::Wlan::open().map_err(|e| format!("win32 error {e}"))?;
                match xml {
                    Some(x) => w.set_profile(&g, x).map_err(|(e, r)| format!("win32 error {e} reason {r}")),
                    None => w.delete_profile(&g, name).map_err(|e| format!("win32 error {e}")),
                }
            }
        }
    }
}

pub fn engine(rules: &Rules) -> Engine<'_, Ctx> {
    Engine { rules, probes: probes::PROBES, fixes: fixes::FIXES }
}

pub fn rules() -> Rules {
    let r = Rules::parse(RULES).expect("rules/internet.toml is embedded and tested");
    r.check(fixes::FIXES).expect("rules reference registered fixes");
    r
}

/// One diagnose (`fix=false`) or diagnose+fix run; the report is saved for `report`/history.
pub fn run(fix: bool, iface: Option<String>, answers: HashMap<String, String>, progress: crate::engine::Progress) -> crate::Report {
    let rules = rules();
    let eng = engine(&rules);
    let mut ctx = Ctx::new(iface, answers);
    let run_id = crate::new_run_id();
    let r = if fix {
        let mut j = Journal::new(&run_id, Some(crate::data_dir().join("journal")));
        eng.fix(&mut ctx, &run_id, &mut j, progress)
    } else {
        eng.report_diagnosis(&mut ctx, &run_id, progress)
    };
    let _ = crate::save_report(&crate::reports_dir(), &r);
    r
}

/// Background heal: a quiet check first, so healthy checks don't fill the history. None = nothing wrong.
pub fn auto_heal(iface: Option<String>) -> Option<crate::Report> {
    let rules = rules();
    let mut ctx = Ctx::new(iface.clone(), HashMap::new());
    let eng = engine(&rules);
    // A state the user may have chosen (WiFi switched off, DNS servers or a proxy they set) is only flagged, never
    // changed in the background.
    if eng.cause(&mut ctx)?.maybe_deliberate {
        return Some(eng.report_diagnosis(&mut ctx, &crate::new_run_id(), &mut |_, _| {}));
    }
    // Nobody to ask in the background: a fix its re-check still flags is undone, never left for a question.
    let run_id = crate::new_run_id();
    let mut j = Journal::new(&run_id, Some(crate::data_dir().join("journal")));
    let r = eng.fix_unattended(&mut Ctx::new(iface, HashMap::new()), &run_id, &mut j, &mut |_, _| {});
    let _ = crate::save_report(&crate::reports_dir(), &r);
    Some(r)
}

/// Undo every applied change of a run, newest first; returns its report with those actions marked rolled_back.
pub fn rollback(run_id: &str) -> Result<crate::Report, String> {
    crate::engine::rollback(&mut Ctx::new(None, HashMap::new()), run_id)
}

/// Saves the Wi-Fi driver package (`pnputil /export-driver`) so it can be
/// reinstalled if Windows loses it. Inbox drivers stay in the DriverStore.
pub fn vault_drivers(iface: Option<String>) -> Value {
    let mut ctx = Ctx::new(iface, HashMap::new());
    ctx.refresh();
    let dev = probes::device_info(&ctx);
    let (Some(id), Some(inf)) = (dev["id"].as_str(), dev["inf"].as_str()) else {
        return serde_json::json!({"status": "failed", "summary": "No WiFi device with a driver found.", "device": dev});
    };
    ctx.state.wifi_instance_id = Some(id.into());
    ctx.state.wifi_hardware_ids = probes::strings(&dev["hwids"]);
    ctx.state.save();
    if !inf.to_ascii_lowercase().starts_with("oem") {
        return serde_json::json!({"status": "skipped", "summary": "WiFi uses a built-in Windows driver; nothing to save.", "inf": inf});
    }
    let dir = crate::data_dir().join("drivers").join(inf.trim_end_matches(".inf"));
    let _ = std::fs::create_dir_all(&dir);
    let code = exe("pnputil.exe", &["/export-driver", inf, &dir.to_string_lossy()]);
    serde_json::json!({
        "status": if code == 0 { "saved" } else { "failed" },
        "summary": if code == 0 { "WiFi driver saved for emergencies." } else { "Could not save the WiFi driver." },
        "inf": inf, "dir": dir, "exit_code": code,
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn base64_matches_reference() {
        assert_eq!(super::base64(b"Man"), "TWFu");
        assert_eq!(super::base64(b"Ma"), "TWE=");
        assert_eq!(super::base64(b"M"), "TQ==");
    }
    #[test]
    fn tools_run_from_system32() {
        assert!(super::powershell_exe().is_absolute() && super::sys32("icacls.exe").ends_with(r"System32\icacls.exe"));
    }
    #[test]
    fn rules_reference_real_fixes() {
        super::rules();
    }
}
